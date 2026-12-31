use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

use futures_util::StreamExt;
use reqwest::{RequestBuilder, Response, header::RETRY_AFTER};

use crate::{
    domain::{ModelProvider, TokenUsage},
    error::{AppError, AppResult},
    llm::{
        client::{ChatStream, RequestOptions},
        keys::ApiKeyCycle,
        sse::SseLines,
        types::{MAX_LLM_RESPONSE_BYTES, StreamEvent},
    },
    storage::{
        LlmLogger,
        llm_logs::{
            LlmLogIdentity, LlmLogMetrics, LlmLogPayload, LlmLogRequest, MAX_LOG_FIELD_BYTES,
            elapsed_ms,
        },
    },
};

pub(crate) const DEFAULT_MODEL_LIST_TIMEOUT: Duration = Duration::from_secs(30);
const RETRY_BASE_DELAY_MS: u64 = 1_000;
const RETRY_MAX_DELAY_MS: u64 = 30_000;
const RETRY_JITTER_PERCENT: u64 = 25;
const MAX_RETRY_AFTER_SECONDS: u64 = 30;
pub(crate) const APP_USER_AGENT: &str = "WeiAgent";
pub(crate) const OPENROUTER_APP_REFERER: &str = "http://localhost";
pub(crate) const OPENROUTER_APP_TITLE: &str = "WeiAgent";

pub(crate) fn add_openrouter_attribution(
    request: RequestBuilder,
    provider: &ModelProvider,
) -> RequestBuilder {
    let is_openrouter = reqwest::Url::parse(&provider.base_url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_ascii_lowercase))
        .is_some_and(|host| host == "openrouter.ai" || host.ends_with(".openrouter.ai"));
    if is_openrouter {
        request
            .header("HTTP-Referer", OPENROUTER_APP_REFERER)
            .header("X-OpenRouter-Title", OPENROUTER_APP_TITLE)
    } else {
        request
    }
}

/// LLM traffic can be routed through a per-provider proxy. Clients are cached
/// by their normalized proxy URL so connection pools survive across requests.
const MAX_CACHED_PROXY_CLIENTS: usize = 32;

fn proxy_client_cache() -> &'static Mutex<HashMap<String, reqwest::Client>> {
    static CACHE: OnceLock<Mutex<HashMap<String, reqwest::Client>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Clone)]
pub struct LlmHttp {
    client: reqwest::Client,
    logger: Option<Arc<LlmLogger>>,
}

impl LlmHttp {
    pub fn new() -> Self {
        Self {
            client: crate::http_client::build_reqwest_client(
                crate::http_client::HttpClientConfig::new().user_agent(APP_USER_AGENT),
            )
            .expect("failed to build the WeiAgent LLM HTTP client"),
            logger: None,
        }
    }

    pub fn with_logger(mut self, logger: Arc<LlmLogger>) -> Self {
        self.logger = Some(logger);
        self
    }

    /// Resolve the client for a provider: the shared direct client when no
    /// proxy is configured, otherwise a cached client bound to that proxy.
    pub fn client_for(&self, proxy_url: Option<&str>) -> AppResult<reqwest::Client> {
        let Some(proxy) = proxy_url
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| crate::domain::ip_proxies::proxy_url_with_remote_dns(value).into_owned())
        else {
            return Ok(self.client.clone());
        };

        if let Ok(guard) = proxy_client_cache().lock()
            && let Some(client) = guard.get(&proxy)
        {
            return Ok(client.clone());
        }
        let client = crate::http_client::build_reqwest_client(
            crate::http_client::HttpClientConfig::new()
                .user_agent(APP_USER_AGENT)
                .proxy_url(Some(&proxy)),
        )
        .map_err(|error| AppError::Llm(format!("failed to build LLM HTTP client: {error}")))?;
        if let Ok(mut guard) = proxy_client_cache().lock() {
            if guard.len() >= MAX_CACHED_PROXY_CLIENTS {
                guard.clear();
            }
            guard.insert(proxy, client.clone());
        }
        Ok(client)
    }

    /// Fetch provider-returned or user-supplied image URLs without following
    /// redirects. Each redirect target would otherwise need a fresh private-IP
    /// check before it could be requested.
    pub fn client_for_image_fetch(&self, proxy_url: Option<&str>) -> AppResult<reqwest::Client> {
        crate::http_client::build_reqwest_client(
            crate::http_client::HttpClientConfig::new()
                .user_agent(APP_USER_AGENT)
                .no_redirects()
                .proxy_url(proxy_url),
        )
        .map_err(|error| AppError::Llm(format!("failed to build image HTTP client: {error}")))
    }

    pub fn logger(&self) -> Option<Arc<LlmLogger>> {
        self.logger.clone()
    }

    pub fn log_enabled(&self) -> bool {
        self.logger
            .as_ref()
            .is_some_and(|logger| logger.is_enabled())
    }

    /// Send with retries. The configured retry count is the single budget for
    /// every failure class. When several keys are configured, each retry
    /// advances to the next key without increasing that budget.
    pub async fn retry_send<F>(
        &self,
        options: &RequestOptions,
        keys: &mut ApiKeyCycle,
        request: F,
    ) -> AppResult<Response>
    where
        F: Fn(&str) -> RequestBuilder,
    {
        let max_retries = options.retry_attempts.max(1);
        let max_requests = max_retries.saturating_add(1);
        let mut last_error = None;
        for request_number in 1..=max_requests {
            let mut retry_after = None;
            match self.send_once(options, keys, &request).await {
                Ok(response) => {
                    let status = response.status();
                    if !is_retryable_status(status)
                        && !(keys.has_alternatives() && is_rotatable_status(status))
                    {
                        return Ok(response);
                    }
                    let key = keys.current_key().to_string();
                    keys.note_failure();
                    if request_number >= max_requests {
                        // Hand the final response back untouched so callers
                        // keep their upstream status/body error reporting.
                        return Ok(response);
                    }
                    last_error = Some(AppError::Llm(with_key_label(
                        keys,
                        &key,
                        &format!("upstream returned {status}"),
                    )));
                    retry_after = response
                        .headers()
                        .get(RETRY_AFTER)
                        .and_then(parse_retry_after);
                }
                Err(error) => last_error = Some(error),
            }
            wait_before_retry(
                options,
                request_number,
                max_retries,
                max_requests,
                &last_error,
                retry_after,
            )
            .await;
        }
        Err(last_error.unwrap_or_else(|| AppError::Llm("request failed".to_string())))
    }

    /// Send a request and consume its body within the same retry budget.
    /// This covers response-body idle timeouts, which happen after the HTTP
    /// headers have arrived and therefore cannot be retried by `retry_send`.
    pub async fn retry_send_read_body<F>(
        &self,
        options: &RequestOptions,
        keys: &mut ApiKeyCycle,
        request: F,
    ) -> AppResult<(reqwest::StatusCode, String)>
    where
        F: Fn(&str) -> RequestBuilder,
    {
        let max_retries = options.retry_attempts.max(1);
        let max_requests = max_retries.saturating_add(1);
        let mut last_error = None;
        for request_number in 1..=max_requests {
            let mut retry_after = None;
            match self.send_once(options, keys, &request).await {
                Ok(response) => {
                    let status = response.status();
                    retry_after = response
                        .headers()
                        .get(RETRY_AFTER)
                        .and_then(parse_retry_after);
                    match read_response_body_limited(response, options.timeout).await {
                        Ok(body) => {
                            if is_subscription_limit(status, &body)
                                || (!status.is_success() && is_context_overflow(&body))
                                || (!is_retryable_status(status)
                                    && !(keys.has_alternatives() && is_rotatable_status(status)))
                                || request_number >= max_requests
                            {
                                return Ok((status, body));
                            }
                            last_error = Some(AppError::Llm(format!("upstream returned {status}")));
                        }
                        Err(error) => last_error = Some(error),
                    }
                }
                Err(error) => last_error = Some(error),
            }
            wait_before_retry(
                options,
                request_number,
                max_retries,
                max_requests,
                &last_error,
                retry_after,
            )
            .await;
        }
        Err(last_error.unwrap_or_else(|| AppError::Llm("request failed".to_string())))
    }

    /// Execute exactly one HTTP request attempt. Stream consumers use this so
    /// an idle timeout while reading the response can start a fresh attempt
    /// without restarting the whole retry budget.
    pub async fn send_once<F>(
        &self,
        options: &RequestOptions,
        keys: &mut ApiKeyCycle,
        request: F,
    ) -> AppResult<Response>
    where
        F: Fn(&str) -> RequestBuilder,
    {
        let key = keys.next_key().to_string();
        match tokio::time::timeout(options.timeout, request(&key).send()).await {
            Ok(Ok(response)) => Ok(response),
            Ok(Err(error)) => {
                keys.note_failure();
                Err(AppError::Llm(with_key_label(
                    keys,
                    &key,
                    &error.to_string(),
                )))
            }
            Err(_) => {
                keys.note_failure();
                Err(AppError::Llm(with_key_label(
                    keys,
                    &key,
                    &format!("request timed out after {}s", options.timeout.as_secs()),
                )))
            }
        }
    }
}

async fn wait_before_retry(
    options: &RequestOptions,
    request_number: u32,
    max_retries: u32,
    max_requests: u32,
    last_error: &Option<AppError>,
    retry_after: Option<Duration>,
) {
    if request_number >= max_requests {
        return;
    }
    let reason = last_error
        .as_ref()
        .map(|error| error.to_string())
        .unwrap_or_else(|| "request failed".to_string());
    if let Some(on_retry) = options.on_retry.as_ref() {
        on_retry(request_number, max_retries, &reason);
    }
    tokio::time::sleep(retry_delay(request_number, retry_after)).await;
}

/// Match input-window rejections only. Output length stops, HTTP 413 alone,
/// rate limits and subscription quotas do not imply that history is too long.
pub(crate) fn is_context_overflow(message: &str) -> bool {
    let text = message.to_ascii_lowercase();
    [
        "context_length_exceeded",
        "context_window_exceeded",
        "context window exceeded",
        "context length exceeded",
        "prompt_too_long",
        "maximum context length",
        "exceeds the context window",
        "exceeds the model's context window",
        "input exceeds the context",
        "prompt is too long",
        "prompt too long",
        "input_too_long",
        "input token count exceeds",
        "context length limit exceeded",
        "input is too long for the model",
        "上下文长度超限",
        "超出上下文窗口",
    ]
    .iter()
    .any(|pattern| text.contains(pattern))
        || (text.contains("input token count") && text.contains("exceeds the maximum"))
        || (text.contains("input") && text.contains("context window") && text.contains("too long"))
}

/// A ChatGPT plan limit needs user action or a reset, not an immediate retry.
pub(crate) fn is_subscription_limit(status: reqwest::StatusCode, body: &str) -> bool {
    status == reqwest::StatusCode::TOO_MANY_REQUESTS
        && body.contains("subscription_sharing_usage_limit_exceeded")
}

/// These statuses generally indicate a transient upstream condition and are
/// retried even when the provider has only one configured key.
pub(crate) fn is_retryable_status(status: reqwest::StatusCode) -> bool {
    status.is_server_error() || matches!(status.as_u16(), 408 | 409 | 425 | 429)
}

/// With several keys configured, explicit key rejections are worth retrying
/// on another key. Transient statuses are included for key failover too.
pub(crate) fn is_rotatable_status(status: reqwest::StatusCode) -> bool {
    is_retryable_status(status) || matches!(status.as_u16(), 401..=403)
}

pub(crate) fn parse_retry_after(value: &reqwest::header::HeaderValue) -> Option<Duration> {
    value
        .to_str()
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()
        .map(|seconds| Duration::from_secs(seconds.min(MAX_RETRY_AFTER_SECONDS)))
}

pub(crate) fn retry_delay(attempt: u32, retry_after: Option<Duration>) -> Duration {
    let exponent = u64::from(attempt.saturating_sub(1).min(5));
    let base = RETRY_BASE_DELAY_MS.saturating_mul(1_u64 << exponent);
    let capped = base.min(RETRY_MAX_DELAY_MS);
    let random = uuid::Uuid::new_v4().as_u128() as u64;
    let jitter = 100 - RETRY_JITTER_PERCENT + random % (RETRY_JITTER_PERCENT * 2 + 1);
    let fallback = Duration::from_millis(capped.saturating_mul(jitter) / 100)
        .min(Duration::from_millis(RETRY_MAX_DELAY_MS));

    // A missing, zero, or very small Retry-After should not collapse the
    // backoff loop into a burst of requests. Longer server values still win.
    retry_after.map_or(fallback, |server_delay| {
        server_delay
            .max(fallback)
            .min(Duration::from_secs(MAX_RETRY_AFTER_SECONDS))
    })
}

/// Retry reasons name the key (masked) when the pool has several, so users can
/// tell which key failed from the chat retry bubble.
fn with_key_label(keys: &ApiKeyCycle, key: &str, reason: &str) -> String {
    if keys.has_alternatives() {
        format!("key {}: {reason}", crate::domain::tools::mask_api_key(key))
    } else {
        reason.to_string()
    }
}

pub(crate) fn spawn_log(logger: &Option<Arc<LlmLogger>>, request: LlmLogRequest) {
    if let Some(logger) = logger {
        let logger = logger.clone();
        logger.begin_pending_write();
        tokio::spawn(async move {
            let result = logger.write_log(request).await;
            logger.finish_pending_write(&result);
        });
    }
}

pub(crate) fn log_request(
    identity: LlmLogIdentity,
    raw_request: &str,
    raw_response: Option<&str>,
    raw_status: Option<u16>,
    error: Option<&str>,
    metrics: LlmLogMetrics,
    include_payload: bool,
) -> LlmLogRequest {
    LlmLogRequest {
        identity,
        payload: LlmLogPayload {
            raw_request: raw_request.to_string(),
            raw_response: raw_response.map(ToString::to_string),
            raw_status,
            error: error.map(ToString::to_string),
        },
        metrics,
        include_payload,
    }
}

pub async fn read_response_body_limited(
    response: Response,
    idle_timeout: Duration,
) -> AppResult<String> {
    let body = read_response_body_limited_to(
        response,
        idle_timeout,
        MAX_LLM_RESPONSE_BYTES,
        "LLM response",
    )
    .await?;
    String::from_utf8(body)
        .map_err(|error| AppError::Llm(format!("LLM response was not valid UTF-8: {error}")))
}

pub async fn read_response_body_limited_to(
    response: Response,
    idle_timeout: Duration,
    max_bytes: usize,
    label: &str,
) -> AppResult<Vec<u8>> {
    let mut stream = response.bytes_stream();
    let mut body = Vec::new();
    loop {
        let next = tokio::time::timeout(idle_timeout, stream.next())
            .await
            .map_err(|_| {
                AppError::Llm(format!(
                    "LLM response body idle timeout after {}s",
                    idle_timeout.as_secs()
                ))
            })?;
        let Some(chunk) = next else {
            break;
        };
        let chunk = chunk.map_err(|error| AppError::Llm(error.to_string()))?;
        if body.len().saturating_add(chunk.len()) > max_bytes {
            return Err(AppError::Llm(format!("{label} exceeded {max_bytes} bytes")));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

pub trait StreamLineParser: Send {
    fn end_of_stream(&self) -> AppResult<()> {
        Ok(())
    }
    fn parse_line(&mut self, line: &str) -> Vec<AppResult<StreamEvent>>;
}

#[derive(Clone)]
pub struct StreamLogContext {
    pub logger: Option<Arc<LlmLogger>>,
    pub enabled: bool,
    pub agent_name: String,
    pub agent_id: Option<String>,
    pub conversation_id: Option<String>,
    pub is_compaction: bool,
    pub model_id: String,
    pub provider_name: String,
    pub request_json: Arc<str>,
    pub status: u16,
    pub started: Instant,
}

impl StreamLogContext {
    pub fn identity(&self) -> LlmLogIdentity {
        LlmLogIdentity {
            agent_name: self.agent_name.clone(),
            agent_id: self.agent_id.clone(),
            conversation_id: self.conversation_id.clone(),
            is_compaction: self.is_compaction,
            model_id: self.model_id.clone(),
            provider_name: self.provider_name.clone(),
        }
    }
}

fn is_first_token_event(event: &StreamEvent) -> bool {
    matches!(
        event,
        StreamEvent::TextDelta(_)
            | StreamEvent::ReasoningDelta(_)
            | StreamEvent::ToolCallStart { .. }
    )
}

pub(crate) fn stream_metrics(
    started: Instant,
    first_token_ms: Option<u64>,
    usage: Option<&TokenUsage>,
) -> LlmLogMetrics {
    let mut metrics = LlmLogMetrics::timed(started).with_first_token(first_token_ms);
    if let Some(usage) =
        usage.filter(|usage| usage.total_tokens() > 0 || usage.total_prompt_tokens > 0)
    {
        metrics.input_tokens = Some(usage.input_tokens);
        metrics.output_tokens = Some(usage.output_tokens);
        metrics.cache_read_tokens =
            (!usage.cache_read_unreported).then_some(usage.cache_read_tokens);
        metrics.cache_write_tokens =
            (!usage.cache_write_unreported).then_some(usage.cache_write_tokens);
    }
    metrics
}

#[derive(Default)]
struct StreamLogToolCall {
    id: String,
    name: String,
    arguments: String,
}

fn build_stream_log_response(
    model_id: &str,
    content: &str,
    reasoning: &str,
    tool_calls: &BTreeMap<usize, StreamLogToolCall>,
    usage: Option<&TokenUsage>,
    error: Option<&str>,
    truncated: bool,
) -> String {
    let mut message = serde_json::json!({
        "role": "assistant",
        "content": content,
    });
    if !reasoning.is_empty() {
        message["reasoning_content"] = serde_json::Value::String(reasoning.to_string());
    }
    if !tool_calls.is_empty() {
        message["tool_calls"] = serde_json::Value::Array(
            tool_calls
                .iter()
                .map(|(index, call)| {
                    serde_json::json!({
                        "index": index,
                        "id": call.id,
                        "type": "function",
                        "function": {
                            "name": call.name,
                            "arguments": call.arguments,
                        }
                    })
                })
                .collect(),
        );
    }

    let finish_reason = if error.is_some() {
        "error"
    } else if tool_calls.is_empty() {
        "stop"
    } else {
        "tool_calls"
    };
    let mut response = serde_json::json!({
        "object": "chat.completion",
        "model": model_id,
        "choices": [{
            "index": 0,
            "message": message,
            "finish_reason": finish_reason,
        }],
        "usage": usage,
    });
    // The storage layer also extracts missing metrics from this assembled
    // payload. Do not reintroduce zeros for counters absent on the wire.
    if let Some(usage) = usage {
        if usage.cache_read_unreported {
            response["usage"]["cache_read_tokens"] = serde_json::Value::Null;
            response["usage"]["cache_hit_ratio"] = serde_json::Value::Null;
        }
        if usage.cache_write_unreported {
            response["usage"]["cache_write_tokens"] = serde_json::Value::Null;
        }
    }
    if truncated {
        response["truncated"] = serde_json::Value::Bool(true);
    }
    serde_json::to_string(&response).unwrap_or_else(|_| "{}".to_string())
}

/// Mutable per-stream logging state. Writes exactly one log record: either via
/// `finish` on the normal completion / error paths, or — if the stream is
/// dropped before completing (consumer cancelled, connection dropped) — via
/// `Drop`, which records a cancellation entry with whatever was captured.
struct StreamLogState {
    context: StreamLogContext,
    content: String,
    reasoning: String,
    tool_calls: BTreeMap<usize, StreamLogToolCall>,
    first_token_ms: Option<u64>,
    usage: Option<TokenUsage>,
    completed: bool,
    captured: usize,
    truncated: bool,
}

impl StreamLogState {
    fn new(context: StreamLogContext) -> Self {
        Self {
            context,
            content: String::new(),
            reasoning: String::new(),
            tool_calls: BTreeMap::new(),
            first_token_ms: None,
            usage: None,
            completed: false,
            captured: 0,
            truncated: false,
        }
    }

    fn checked<T>(&mut self, result: AppResult<T>) -> AppResult<T> {
        result.inspect_err(|error| self.finish(Some(&error.to_string())))
    }

    fn accept(&mut self, event: AppResult<StreamEvent>) -> AppResult<StreamEvent> {
        let event = self.checked(event)?;
        self.note_event(&event);
        Ok(event)
    }

    fn note_event(&mut self, event: &StreamEvent) {
        if let StreamEvent::Usage(value) = event {
            self.usage = Some(value.clone());
        }
        if self.first_token_ms.is_none() && is_first_token_event(event) {
            self.first_token_ms = Some(elapsed_ms(self.context.started));
        }
        if !self.context.enabled || self.truncated {
            return;
        }
        // Charge new entries too, so streams with many empty tool fragments
        // cannot grow the map indefinitely. Metrics above remain independent.
        let (target, text) = match event {
            StreamEvent::TextDelta(value) => (&mut self.content, value),
            StreamEvent::ReasoningDelta(value) => (&mut self.reasoning, value),
            StreamEvent::ToolCallStart { index, id, name } => {
                self.captured += size_of::<StreamLogToolCall>() + id.len() + name.len();
                if self.captured > MAX_LOG_FIELD_BYTES {
                    self.truncated = true;
                    return;
                }
                let call = self.tool_calls.entry(*index).or_default();
                call.id.clone_from(id);
                call.name.clone_from(name);
                return;
            }
            StreamEvent::ToolCallArgsDelta { index, arguments } => {
                let call = self.tool_calls.entry(*index).or_insert_with(|| {
                    self.captured += size_of::<StreamLogToolCall>();
                    StreamLogToolCall::default()
                });
                (&mut call.arguments, arguments)
            }
            _ => return,
        };
        let available = MAX_LOG_FIELD_BYTES.saturating_sub(self.captured);
        let take = text.floor_char_boundary(available.min(text.len()));
        target.push_str(&text[..take]);
        self.captured += take;
        self.truncated = take < text.len() || self.captured >= MAX_LOG_FIELD_BYTES;
    }

    fn finish(&mut self, error: Option<&str>) {
        self.completed = true;
        let context = &self.context;
        if context.logger.is_none() {
            return;
        }
        let response = context.enabled.then(|| {
            build_stream_log_response(
                &context.model_id,
                &self.content,
                &self.reasoning,
                &self.tool_calls,
                self.usage.as_ref(),
                error,
                self.truncated,
            )
        });
        spawn_log(
            &context.logger,
            LlmLogRequest {
                identity: context.identity(),
                payload: LlmLogPayload {
                    raw_request: context.request_json.to_string(),
                    raw_response: response,
                    raw_status: Some(context.status),
                    error: error.map(str::to_owned),
                },
                metrics: stream_metrics(context.started, self.first_token_ms, self.usage.as_ref()),
                include_payload: context.enabled,
            },
        );
    }
}

impl Drop for StreamLogState {
    fn drop(&mut self) {
        if !self.completed {
            self.finish(Some("stream cancelled or connection dropped"));
        }
    }
}

pub fn stream_response(
    response: Response,
    mut parser: Box<dyn StreamLineParser>,
    options: RequestOptions,
    context: StreamLogContext,
) -> ChatStream {
    let stream = async_stream::try_stream! {
        let mut state = StreamLogState::new(context);
        let mut bytes = response.bytes_stream();
        let mut decoder = SseLines::default();

        loop {
            let next = tokio::time::timeout(options.timeout, bytes.next()).await
                .map_err(|_| AppError::Llm(format!(
                    "LLM stream idle timeout after {}s", options.timeout.as_secs()
                )));
            let Some(chunk) = state.checked(next)? else { break };
            let chunk = state.checked(chunk.map_err(|error| AppError::Llm(error.to_string())))?;
            for line in decoder.decode(&chunk) {
                let line = state.checked(line)?;
                for event in parser.parse_line(&line) {
                    yield state.accept(event)?;
                }
            }
        }
        if let Some(line) = state.checked(decoder.finish())? {
            for event in parser.parse_line(line) {
                yield state.accept(event)?;
            }
        }
        state.checked(parser.end_of_stream())?;
        state.finish(None);
    };
    Box::pin(stream)
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use uuid::Uuid;

    use super::*;

    #[test]
    fn sse_accepts_a_large_complete_tool_argument_event() {
        let arguments = serde_json::json!({"content": "x".repeat(2 * 1024 * 1024)}).to_string();
        let line = format!(
            "data: {}",
            serde_json::json!({
                "type": "response.function_call_arguments.done", "arguments": arguments,
            })
        );
        assert!(line.len() > 1024 * 1024);
        let bytes = format!("{line}\n");
        let mut decoder = SseLines::default();
        let decoded = decoder.decode(bytes.as_bytes()).next().unwrap().unwrap();
        assert!(matches!(decoded, std::borrow::Cow::Borrowed(_)));
        assert_eq!(decoded, line);
    }

    #[test]
    fn sse_rejects_oversized_lines_even_when_newline_arrives_in_the_same_chunk() {
        let mut buffer = vec![b'x'; MAX_LLM_RESPONSE_BYTES + 1];
        buffer.push(b'\n');
        let mut decoder = SseLines::default();
        let error = decoder.decode(&buffer).next().unwrap().unwrap_err();
        assert!(error.to_string().contains("SSE line exceeded"));
        assert!(decoder.decode(&buffer[..2]).next().is_none());
        assert!(
            decoder
                .decode(&buffer[2..buffer.len() - 1])
                .next()
                .unwrap()
                .is_err()
        );
    }

    #[tokio::test]
    async fn llm_clients_identify_the_app() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 2048];
            let read = socket.read(&mut request).await.unwrap();
            let request = String::from_utf8_lossy(&request[..read]).to_ascii_lowercase();
            assert!(request.contains("user-agent: weiagent"), "{request}");
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .await
                .unwrap();
        });

        LlmHttp::new()
            .client_for(None)
            .unwrap()
            .get(format!("http://{address}"))
            .send()
            .await
            .unwrap();
        server.await.unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 2048];
            let read = socket.read(&mut request).await.unwrap();
            let request = String::from_utf8_lossy(&request[..read]).to_ascii_lowercase();
            assert!(request.contains("user-agent: weiagent"), "{request}");
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .await
                .unwrap();
        });

        LlmHttp::new()
            .client_for(Some(&format!("http://{proxy_address}")))
            .unwrap()
            .get("http://example.test")
            .send()
            .await
            .unwrap();
        server.await.unwrap();
    }

    #[test]
    fn openrouter_attribution_headers_are_provider_specific() {
        let provider = |base_url: &str| ModelProvider {
            id: Uuid::new_v4(),
            provider_type: crate::domain::ProviderType::OpenAiCompatible,
            name: "Provider".to_string(),
            base_url: base_url.to_string(),
            image_generation_url: None,
            image_edit_url: None,
            api_keys: vec!["key".to_string()],
            api_key_labels: vec![],
            key_strategy: Default::default(),
            models: vec!["model".to_string()],
            model_configs: Vec::new(),
            extra_body: serde_json::Value::Null,
            prompt_cache: Default::default(),
            cache_capabilities: None,
            proxy_url: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };

        let openrouter = add_openrouter_attribution(
            reqwest::Client::new().get("https://openrouter.ai/api/v1/models"),
            &provider("https://openrouter.ai/api/v1"),
        )
        .build()
        .unwrap();
        assert_eq!(
            openrouter
                .headers()
                .get("HTTP-Referer")
                .unwrap()
                .to_str()
                .unwrap(),
            OPENROUTER_APP_REFERER
        );
        assert_eq!(
            openrouter
                .headers()
                .get("X-OpenRouter-Title")
                .unwrap()
                .to_str()
                .unwrap(),
            OPENROUTER_APP_TITLE
        );

        let other = add_openrouter_attribution(
            reqwest::Client::new().get("https://api.openai.com/v1/models"),
            &provider("https://api.openai.com/v1"),
        )
        .build()
        .unwrap();
        assert!(other.headers().get("HTTP-Referer").is_none());
        assert!(other.headers().get("X-OpenRouter-Title").is_none());
    }

    #[tokio::test]
    async fn response_body_has_an_idle_timeout() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 1024];
            let _ = socket.read(&mut request).await;
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\nx")
                .await
                .unwrap();
            socket.flush().await.unwrap();
            tokio::time::sleep(Duration::from_millis(200)).await;
        });

        let response = reqwest::Client::new()
            .get(format!("http://{address}"))
            .send()
            .await
            .unwrap();
        let error = read_response_body_limited(response, Duration::from_millis(20))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("idle timeout"));
        server.abort();
    }

    #[test]
    fn stream_log_capture_is_bounded_across_fields_without_losing_usage() {
        let mut state = StreamLogState::new(StreamLogContext {
            logger: None,
            enabled: false,
            agent_name: String::new(),
            agent_id: None,
            conversation_id: None,
            is_compaction: false,
            model_id: String::new(),
            provider_name: String::new(),
            request_json: "".into(),
            status: 200,
            started: Instant::now(),
        });
        state.note_event(&StreamEvent::TextDelta("not logged".into()));
        assert!(state.content.is_empty());
        state.context.enabled = true;
        state.note_event(&StreamEvent::ReasoningDelta(
            "a".repeat(MAX_LOG_FIELD_BYTES - 4),
        ));
        state.note_event(&StreamEvent::TextDelta("中文".into()));
        state.note_event(&StreamEvent::ToolCallArgsDelta {
            index: 1,
            arguments: "ignored".into(),
        });
        state.note_event(&StreamEvent::Usage(TokenUsage {
            output_tokens: 42,
            ..Default::default()
        }));
        assert_eq!(state.content, "中");
        assert!(state.truncated && state.tool_calls.is_empty());
        assert_eq!(state.usage.as_ref().unwrap().output_tokens, 42);
    }

    #[test]
    fn stream_metrics_keep_usage_after_payload_capture_is_truncated() {
        let usage = TokenUsage {
            input_tokens: 120,
            output_tokens: 240,
            cache_read_tokens: 360,
            cache_write_tokens: 12,
            ..TokenUsage::default()
        };
        let metrics = stream_metrics(Instant::now(), Some(17), Some(&usage));
        assert_eq!(metrics.first_token_ms, Some(17));
        assert_eq!(metrics.input_tokens, Some(120));
        assert_eq!(metrics.output_tokens, Some(240));
        assert_eq!(metrics.cache_read_tokens, Some(360));
        assert_eq!(metrics.cache_write_tokens, Some(12));
    }

    #[test]
    fn responses_stream_logs_distinguish_missing_and_zero_cache_counts() {
        for (details, read, write) in [
            (serde_json::json!({}), None, None),
            (serde_json::json!({"cached_tokens": 0}), Some(0), None),
            (
                serde_json::json!({"cached_tokens": 200, "cache_write_tokens": 0}),
                Some(200),
                Some(0),
            ),
            (
                serde_json::json!({"cache_write_tokens": 1200}),
                None,
                Some(1200),
            ),
        ] {
            let raw = serde_json::json!({"input_tokens": 1600, "input_tokens_details": details});
            let usage = serde_json::from_value::<crate::llm::types::OpenAiUsage>(raw.clone())
                .unwrap()
                .normalized();
            let mut metrics = stream_metrics(Instant::now(), None, Some(&usage));
            let assembled = build_stream_log_response(
                "model",
                "ok",
                "",
                &BTreeMap::new(),
                Some(&usage),
                None,
                false,
            );
            let native = serde_json::json!({"usage": raw});
            let extract = crate::storage::llm_logs::metrics_from_payloads;
            let original = extract(&[native]);
            metrics.merge_missing(&extract(&[serde_json::from_str(&assembled).unwrap()]));
            for result in [original, metrics] {
                assert_eq!(result.cache_read_tokens, read);
                assert_eq!(result.cache_write_tokens, write);
                assert_eq!(
                    result.input_tokens,
                    Some(1600 - read.unwrap_or(0) - write.unwrap_or(0))
                );
            }
        }
    }

    #[test]
    fn stream_log_response_is_non_streaming_and_aggregated() {
        let mut calls = BTreeMap::new();
        calls.insert(
            0,
            StreamLogToolCall {
                id: "call-1".to_string(),
                name: "run".to_string(),
                arguments: r#"{"command":"echo hi"}"#.to_string(),
            },
        );
        let response = build_stream_log_response(
            "model",
            "answer",
            "thinking",
            &calls,
            Some(&TokenUsage {
                input_tokens: 2,
                output_tokens: 3,
                ..TokenUsage::default()
            }),
            None,
            false,
        );
        let value: serde_json::Value = serde_json::from_str(&response).unwrap();
        assert_eq!(value["object"], "chat.completion");
        assert_eq!(value["choices"][0]["message"]["content"], "answer");
        assert_eq!(
            value["choices"][0]["message"]["reasoning_content"],
            "thinking"
        );
        assert_eq!(
            value["choices"][0]["message"]["tool_calls"][0]["function"]["name"],
            "run"
        );
        assert!(!response.contains("data:"));
        assert!(!response.contains("[DONE]"));
    }

    fn cycle(keys: &[&str]) -> ApiKeyCycle {
        ApiKeyCycle::from_parts(
            uuid::Uuid::new_v4(),
            &keys.iter().map(ToString::to_string).collect::<Vec<_>>(),
            crate::domain::ApiKeyStrategy::Failover,
            None,
        )
        .unwrap()
    }

    fn retry_test_options(retries: u32, reasons: Arc<Mutex<Vec<String>>>) -> RequestOptions {
        RequestOptions {
            timeout: Duration::from_secs(5),
            retry_attempts: retries,
            thinking_level: None,
            on_retry: Some(Arc::new(move |_, _, reason: &str| {
                if let Ok(mut guard) = reasons.lock() {
                    guard.push(reason.to_string());
                }
            })),
            is_compaction: false,
        }
    }

    #[test]
    fn retry_delay_uses_exponential_backoff_with_bounded_jitter() {
        let first = retry_delay(1, None).as_millis();
        let second = retry_delay(2, None).as_millis();
        let third = retry_delay(3, None).as_millis();
        let capped = retry_delay(20, None).as_millis();

        assert!((750..=1_250).contains(&first), "first delay: {first}ms");
        assert!(
            (1_500..=2_500).contains(&second),
            "second delay: {second}ms"
        );
        assert!((3_000..=5_000).contains(&third), "third delay: {third}ms");
        assert!(
            (22_500..=30_000).contains(&capped),
            "capped delay: {capped}ms"
        );
        assert_eq!(
            retry_delay(3, Some(Duration::from_secs(12))),
            Duration::from_secs(12)
        );
        assert!(retry_delay(1, Some(Duration::ZERO)) >= Duration::from_millis(750));
    }

    /// Answer one request: 200 when it carries the good bearer key, else 401.
    async fn serve_key_check(
        listener: &tokio::net::TcpListener,
        good_key: &str,
        hits: Option<&std::sync::atomic::AtomicUsize>,
    ) {
        let (mut socket, _) = listener.accept().await.unwrap();
        // Count on accept so the total is visible before the client ever
        // sees the response bytes.
        if let Some(hits) = hits {
            hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        let mut request = [0_u8; 2048];
        let read = socket.read(&mut request).await.unwrap();
        let request = String::from_utf8_lossy(&request[..read]).to_lowercase();
        let response: &[u8] = if request.contains(&format!("bearer {good_key}")) {
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
        } else {
            b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 3\r\nConnection: close\r\n\r\nbad"
        };
        socket.write_all(response).await.unwrap();
        socket.flush().await.unwrap();
    }

    #[tokio::test]
    async fn retry_send_rotates_to_the_next_key_on_rejection() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            serve_key_check(&listener, "good-key", None).await;
            serve_key_check(&listener, "good-key", None).await;
        });

        let reasons = Arc::new(Mutex::new(Vec::new()));
        let options = retry_test_options(2, reasons.clone());
        let mut keys = cycle(&["dead-key", "good-key"]);
        let client = reqwest::Client::new();
        let response = LlmHttp::new()
            .retry_send(&options, &mut keys, |key| {
                client.post(format!("http://{address}")).bearer_auth(key)
            })
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::OK);

        let reasons = reasons.lock().unwrap();
        assert_eq!(reasons.len(), 1);
        assert!(reasons[0].contains("****-key"), "{}", reasons[0]);
        assert!(reasons[0].contains("401"), "{}", reasons[0]);
        server.abort();
    }

    #[tokio::test]
    async fn retry_send_returns_bad_statuses_untouched_for_single_key_pools() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let server_hits = hits.clone();
        let server = tokio::spawn(async move {
            loop {
                serve_key_check(&listener, "another-key", Some(&server_hits)).await;
            }
        });

        let reasons = Arc::new(Mutex::new(Vec::new()));
        let options = retry_test_options(3, reasons.clone());
        let mut keys = cycle(&["only-key"]);
        let client = reqwest::Client::new();
        let response = LlmHttp::new()
            .retry_send(&options, &mut keys, |key| {
                client.post(format!("http://{address}")).bearer_auth(key)
            })
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::UNAUTHORIZED);
        assert_eq!(response.text().await.unwrap(), "bad");
        assert!(reasons.lock().unwrap().is_empty());
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
        server.abort();
    }

    #[tokio::test]
    async fn retry_send_respects_the_configured_budget_with_key_pools() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let server_hits = hits.clone();
        let server = tokio::spawn(async move {
            loop {
                serve_key_check(&listener, "no-such-key", Some(&server_hits)).await;
            }
        });

        let reasons = Arc::new(Mutex::new(Vec::new()));
        let options = retry_test_options(3, reasons.clone());
        let mut keys = cycle(&["k-one", "k-two", "k-three"]);
        let client = reqwest::Client::new();
        let response = LlmHttp::new()
            .retry_send(&options, &mut keys, |key| {
                client.post(format!("http://{address}")).bearer_auth(key)
            })
            .await
            .unwrap();
        // The final rejection is handed back untouched so callers keep their
        // own "upstream returned {status}: {body}" reporting path.
        assert_eq!(response.status(), reqwest::StatusCode::UNAUTHORIZED);
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 4);
        assert_eq!(reasons.lock().unwrap().len(), 3);
        server.abort();
    }

    #[tokio::test]
    async fn retry_send_retries_transient_server_errors_with_one_key() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let server_hits = hits.clone();
        let server = tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = [0_u8; 2048];
                let _ = socket.read(&mut request).await.unwrap();
                let response: &[u8] = if server_hits
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                    == 0
                {
                    b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 7\r\nConnection: close\r\n\r\ntry-again"
                } else {
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
                };
                socket.write_all(response).await.unwrap();
                socket.flush().await.unwrap();
            }
        });

        let reasons = Arc::new(Mutex::new(Vec::new()));
        let options = retry_test_options(2, reasons.clone());
        let mut keys = cycle(&["only-key"]);
        let client = reqwest::Client::new();
        let response = LlmHttp::new()
            .retry_send(&options, &mut keys, |key| {
                client.post(format!("http://{address}")).bearer_auth(key)
            })
            .await
            .unwrap();

        assert_eq!(response.status(), reqwest::StatusCode::OK);
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 2);
        let reasons = reasons.lock().unwrap();
        assert_eq!(reasons.len(), 1);
        assert!(reasons[0].contains("503"), "{}", reasons[0]);
        server.abort();
    }

    #[tokio::test]
    async fn subscription_usage_limit_is_not_retried() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            socket.read(&mut buf).await.unwrap();
            socket.write_all(b"HTTP/1.1 429 Too Many Requests\r\nConnection: close\r\n\r\n{\"error\":{\"code\":\"subscription_sharing_usage_limit_exceeded\"}}").await.unwrap();
        });
        let reasons = Arc::new(Mutex::new(Vec::new()));
        let options = retry_test_options(2, reasons.clone());
        let mut keys = cycle(&["only-key"]);
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let (status, _) = LlmHttp::new()
            .retry_send_read_body(&options, &mut keys, |_| {
                client.post(format!("http://{address}"))
            })
            .await
            .unwrap();
        assert_eq!(status, reqwest::StatusCode::TOO_MANY_REQUESTS);
        assert!(reasons.lock().unwrap().is_empty());
        server.await.unwrap();
    }

    #[tokio::test]
    async fn retry_send_read_body_retries_after_response_body_idle_timeout() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let server_hits = hits.clone();
        let server = tokio::spawn(async move {
            for index in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                server_hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut request = [0_u8; 2048];
                let _ = socket.read(&mut request).await.unwrap();
                if index == 0 {
                    socket
                        .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n")
                        .await
                        .unwrap();
                    socket.flush().await.unwrap();
                    tokio::time::sleep(Duration::from_millis(80)).await;
                } else {
                    socket
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                        )
                        .await
                        .unwrap();
                    socket.flush().await.unwrap();
                }
            }
        });

        let reasons = Arc::new(Mutex::new(Vec::new()));
        let mut options = retry_test_options(2, reasons.clone());
        options.timeout = Duration::from_millis(20);
        let mut keys = cycle(&["only-key"]);
        let client = reqwest::Client::new();
        let result = LlmHttp::new()
            .retry_send_read_body(&options, &mut keys, |key| {
                client.post(format!("http://{address}")).bearer_auth(key)
            })
            .await
            .unwrap();

        assert_eq!(result.0, reqwest::StatusCode::OK);
        assert_eq!(result.1, "ok");
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(reasons.lock().unwrap().len(), 1);
        server.abort();
    }
}
