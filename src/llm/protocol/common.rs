use std::{sync::Arc, time::Instant};

use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::RequestBuilder;
use serde_json::{Map, Value};

use crate::{
    domain::{Agent, ChatMessage, ModelProvider, ProviderType},
    error::{AppError, AppResult},
    llm::{
        client::{ChatClient, ChatStream, RequestOptions},
        http::{
            DEFAULT_MODEL_LIST_TIMEOUT, LlmHttp, StreamLineParser, StreamLogContext,
            add_openrouter_attribution, is_context_overflow, is_retryable_status,
            is_rotatable_status, is_subscription_limit, log_request, parse_retry_after,
            read_response_body_limited, retry_delay, spawn_log, stream_response,
        },
        keys::ApiKeyCycle,
        types::{ChatCompletionOutput, ToolCall, ToolDefinition, normalize_tool_call_arguments},
    },
    storage::{
        LlmLogger,
        llm_logs::{LlmLogIdentity, LlmLogMetrics, metrics_from_payloads, truncate_log_field},
    },
};

pub(crate) trait ProtocolAdapter: Clone + Send + Sync + 'static {
    fn completion_url(&self, provider: &ModelProvider, agent: &Agent, stream: bool) -> String;

    fn models_url(&self, provider: &ModelProvider) -> String {
        format!("{}/models", provider.base_url.trim_end_matches('/'))
    }

    #[allow(clippy::too_many_arguments)]
    fn build_request(
        &self,
        agent: &Agent,
        provider: &ModelProvider,
        messages: &[ChatMessage],
        stream: bool,
        system_prompt: &str,
        extra_body: &Value,
        tools: Option<Vec<ToolDefinition>>,
        thinking_level: Option<crate::domain::ThinkingLevel>,
    ) -> AppResult<Value>;

    fn authenticated_post(
        &self,
        http: &reqwest::Client,
        url: &str,
        api_key: &str,
        body: &Value,
        provider: &ModelProvider,
    ) -> RequestBuilder;

    fn authenticated_get(&self, http: &reqwest::Client, url: &str, api_key: &str)
    -> RequestBuilder;

    fn parse_response(&self, value: &Value) -> AppResult<ChatCompletionOutput>;

    fn stream_parser(&self) -> Box<dyn StreamLineParser>;

    fn append_models(&self, value: &Value, models: &mut Vec<String>);

    fn next_models_url(
        &self,
        _provider: &ModelProvider,
        _value: &Value,
        _pages: u8,
    ) -> AppResult<Option<String>> {
        Ok(None)
    }
}

#[derive(Clone)]
pub(crate) struct ProtocolClient<A> {
    adapter: A,
    http: LlmHttp,
    pub(crate) chatgpt: Option<Arc<crate::llm::chatgpt::ChatGptAuth>>,
}

impl<A: ProtocolAdapter> ProtocolClient<A> {
    pub(crate) fn new(adapter: A) -> Self {
        Self {
            adapter,
            http: LlmHttp::new(),
            chatgpt: None,
        }
    }

    async fn credentials(&self, provider: &ModelProvider, model_id: &str) -> AppResult<ApiKeyCycle> {
        if provider.provider_type != ProviderType::ChatGptSubscription {
            return ApiKeyCycle::new(provider);
        }
        if provider.base_url != crate::llm::chatgpt::RESOURCE || provider.id.is_nil() {
            return Err(AppError::BadRequest("Invalid ChatGPT provider".into()));
        }
        if !provider.models.iter().any(|id| id == model_id) {
            return Err(AppError::BadRequest("ChatGPT model is not enabled".into()));
        }
        let auth = self
            .chatgpt
            .as_ref()
            .ok_or_else(|| AppError::Llm("ChatGPT sign-in unavailable".into()))?;
        let token = auth.access_token(provider).await?;
        ApiKeyCycle::from_parts(provider.id, &[token], Default::default(), None)
    }

    pub(crate) fn with_logger(mut self, logger: Arc<LlmLogger>) -> Self {
        self.http = self.http.with_logger(logger);
        self
    }
}

fn request_log_identity(
    agent: &Agent,
    provider: &ModelProvider,
    conversation_id: Option<String>,
    is_compaction: bool,
) -> LlmLogIdentity {
    LlmLogIdentity {
        agent_name: agent.name.clone(),
        agent_id: Some(agent.id.to_string()),
        conversation_id,
        is_compaction,
        model_id: agent.model_id.clone(),
        provider_name: provider.name.clone(),
    }
}

fn notify_retry(options: &RequestOptions, retry_number: u32, max_retries: u32, error: &AppError) {
    if let Some(on_retry) = options.on_retry.as_ref() {
        on_retry(retry_number, max_retries, &error.to_string());
    }
}

fn is_retryable_stream_error(error: &AppError) -> bool {
    matches!(error, AppError::Llm(message) if {
        let message = message.to_ascii_lowercase();
        message.contains("idle timeout")
            || message.contains("error decoding response body")
            || message.contains("connection reset")
            || message.contains("connection closed")
            || message.contains("broken pipe")
            || message.contains("incomplete message")
            || message.contains("unexpected eof")
    })
}

fn log_stream_open_error(context: &StreamLogContext, error: &AppError) {
    spawn_log(
        &context.logger,
        log_request(
            context.identity(),
            &context.request_json,
            None,
            None,
            Some(&error.to_string()),
            LlmLogMetrics::timed(context.started),
            context.enabled,
        ),
    );
}

fn upstream_error_body(
    provider_type: &ProviderType,
    status: reqwest::StatusCode,
    body: String,
) -> String {
    // Retain a safe machine-readable error through subscription redaction.
    if is_context_overflow(&body) {
        return "context_length_exceeded".to_string();
    }
    if *provider_type != ProviderType::ChatGptSubscription {
        return body;
    }
    // Avoid retaining OAuth diagnostics or any rejected bearer credentials.
    if is_subscription_limit(status, &body) {
        return "ChatGPT usage limit reached. Manage usage at https://chatgpt.com/settings/usage"
            .into();
    }
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return "Check your ChatGPT authorization in provider settings".into();
    }
    if body.contains("subscription_sharing_user_not_eligible") {
        return "ChatGPT plan usage is unavailable for this account or workspace".into();
    }
    if status.is_server_error() {
        return "ChatGPT is temporarily unavailable. Try again later.".into();
    }
    "ChatGPT rejected this request. Check the selected model and supported tools.".into()
}

fn log_stream_status_error(context: &StreamLogContext, body: &str, status: u16, error: &AppError) {
    spawn_log(
        &context.logger,
        log_request(
            context.identity(),
            &context.request_json,
            Some(body),
            Some(status),
            Some(&error.to_string()),
            LlmLogMetrics::timed(context.started),
            context.enabled,
        ),
    );
}

#[async_trait]
impl<A: ProtocolAdapter> ChatClient for ProtocolClient<A> {
    async fn complete(
        &self,
        agent: &Agent,
        provider: &ModelProvider,
        messages: &[ChatMessage],
        system_prompt: &str,
        options: RequestOptions,
        tools: Option<Vec<ToolDefinition>>,
    ) -> AppResult<ChatCompletionOutput> {
        let subscription = provider.provider_type == ProviderType::ChatGptSubscription;
        let request = self.adapter.build_request(
            agent,
            provider,
            messages,
            subscription,
            system_prompt,
            &provider.extra_body,
            tools,
            options.thinking_level,
        )?;
        let conversation_id = messages
            .last()
            .map(|message| message.conversation_id.to_string());
        // Keep the same upstream key for a conversation so provider-side
        // prompt caches stay warm across multi-turn / tool-loop requests.
        let mut api_keys = self
            .credentials(provider, &agent.model_id)
            .await?
            .with_affinity(conversation_id.as_deref());
        let url = self.adapter.completion_url(provider, agent, subscription);
        let client = self.http.client_for(provider.proxy_url.as_deref())?;
        let log_enabled = self.http.log_enabled();
        // Redacting + pretty-printing the full request (which can embed large
        // base64 images) is only worth it when payload logging is on.
        let request_json = if log_enabled {
            request_json_for_log(&request)
        } else {
            String::new()
        };
        let started = Instant::now();

        let (status, body) = match self
            .http
            .retry_send_read_body(&options, &mut api_keys, |api_key| {
                add_openrouter_attribution(
                    self.adapter
                        .authenticated_post(&client, &url, api_key, &request, provider),
                    provider,
                )
            })
            .await
        {
            Ok(result) => result,
            Err(error) => {
                spawn_log(
                    &self.http.logger(),
                    log_request(
                        request_log_identity(
                            agent,
                            provider,
                            conversation_id.clone(),
                            options.is_compaction,
                        ),
                        &request_json,
                        None,
                        None,
                        Some(&error.to_string()),
                        LlmLogMetrics::timed(started),
                        log_enabled,
                    ),
                );
                return Err(error);
            }
        };

        if !status.is_success() {
            let body = upstream_error_body(&provider.provider_type, status, body);
            let error = format!("upstream returned {status}: {body}");
            spawn_log(
                &self.http.logger(),
                log_request(
                    request_log_identity(
                        agent,
                        provider,
                        conversation_id.clone(),
                        options.is_compaction,
                    ),
                    &request_json,
                    Some(&body),
                    Some(status.as_u16()),
                    Some(&error),
                    LlmLogMetrics::timed(started),
                    log_enabled,
                ),
            );
            return Err(AppError::Llm(error));
        }

        let mut metrics = LlmLogMetrics::timed(started);
        let payload = if subscription {
            super::openai_responses::completed_response(&body)
        } else {
            serde_json::from_str::<Value>(&body)
                .map_err(|error| AppError::Llm(format!("invalid upstream JSON: {error}")))
        };
        let parsed = payload
            .and_then(|value| {
                metrics.merge_missing(&metrics_from_payloads(std::slice::from_ref(&value)));
                if let Some(error) = value.get("error")
                    && is_context_overflow(&error.to_string())
                {
                    return Err(AppError::Llm("context_length_exceeded".into()));
                }
                self.adapter.parse_response(&value)
            })
            .and_then(|output| {
                if output.content.is_empty()
                    && output.reasoning_content.is_empty()
                    && output.tool_calls.is_empty()
                {
                    Err(AppError::Llm("empty model response".to_string()))
                } else {
                    Ok(output)
                }
            });
        let error = parsed.as_ref().err().map(ToString::to_string);
        let mut log = log_request(
            request_log_identity(agent, provider, conversation_id, options.is_compaction),
            &request_json,
            None,
            Some(status.as_u16()),
            error.as_deref(),
            metrics,
            log_enabled,
        );
        // Preserve malformed SSE diagnostics for the legacy response normalizer.
        if log_enabled || parsed.is_err() {
            log.payload.raw_response = Some(body);
        }
        spawn_log(&self.http.logger(), log);
        parsed
    }

    async fn stream(
        &self,
        agent: &Agent,
        provider: &ModelProvider,
        messages: &[ChatMessage],
        system_prompt: &str,
        options: RequestOptions,
        tools: Option<Vec<ToolDefinition>>,
    ) -> AppResult<ChatStream> {
        let request = self.adapter.build_request(
            agent,
            provider,
            messages,
            true,
            system_prompt,
            &provider.extra_body,
            tools,
            options.thinking_level,
        )?;
        let conversation_id = messages
            .last()
            .map(|message| message.conversation_id.to_string());
        let api_keys = self
            .credentials(provider, &agent.model_id)
            .await?
            .with_affinity(conversation_id.as_deref());
        let url = self.adapter.completion_url(provider, agent, true);
        let client = self.http.client_for(provider.proxy_url.as_deref())?;
        let log_enabled = self.http.log_enabled();
        let request_json = if log_enabled {
            request_json_for_log(&request)
        } else {
            String::new()
        };
        let started = Instant::now();
        let agent_id = agent.id.to_string();

        let max_retries = options.retry_attempts.max(1);
        let max_requests = max_retries.saturating_add(1);
        let adapter = self.adapter.clone();
        let http = self.http.clone();
        let provider = provider.clone();
        let agent_name = agent.name.clone();
        let model_id = agent.model_id.clone();
        let logger = self.http.logger();
        let stream_options = options.clone();
        let stream_context = StreamLogContext {
            logger,
            enabled: log_enabled,
            agent_name,
            agent_id: Some(agent_id),
            conversation_id,
            is_compaction: options.is_compaction,
            model_id,
            provider_name: provider.name.clone(),
            request_json: request_json.into(),
            status: 200,
            started,
        };

        let stream = async_stream::stream! {
            let mut api_keys = api_keys;
            let mut request = request;
            for request_number in 1..=max_requests {
                let response = match http.send_once(&stream_options, &mut api_keys, |api_key| {
                    add_openrouter_attribution(
                        adapter.authenticated_post(&client, &url, api_key, &request, &provider),
                        &provider,
                    )
                }).await {
                    Ok(response) => response,
                    Err(error) => {
                        if request_number < max_requests {
                            notify_retry(&stream_options, request_number, max_retries, &error);
                            tokio::time::sleep(retry_delay(request_number, None)).await;
                            continue;
                        }
                        log_stream_open_error(&stream_context, &error);
                        yield Err(error);
                        return;
                    }
                };

                let status = response.status();
                if !status.is_success() {
                    let retry_after = response
                        .headers()
                        .get(reqwest::header::RETRY_AFTER)
                        .and_then(parse_retry_after);
                    let body = read_response_body_limited(response, stream_options.timeout)
                        .await
                        .unwrap_or_else(|_| "failed to read error body".to_string());
                    let limit = is_subscription_limit(status, &body);
                    let body = upstream_error_body(&provider.provider_type, status, body);
                    let error = AppError::Llm(format!("upstream returned {status}: {body}"));
                    if request_number < max_requests && !limit && !is_context_overflow(&body)
                        && (is_retryable_status(status)
                            || (api_keys.has_alternatives() && is_rotatable_status(status)))
                    {
                        api_keys.note_failure();
                        notify_retry(&stream_options, request_number, max_retries, &error);
                        tokio::time::sleep(retry_delay(request_number, retry_after)).await;
                        continue;
                    }
                    log_stream_status_error(&stream_context, &body, status.as_u16(), &error);
                    yield Err(error);
                    return;
                }

                let subscription = provider.provider_type == ProviderType::ChatGptSubscription;
                let parser = if subscription {
                    super::openai_responses::subscription_parser()
                } else {
                    adapter.stream_parser()
                };
                let mut upstream = stream_response(
                    response,
                    parser,
                    stream_options.clone(),
                    StreamLogContext { status: status.as_u16(), ..stream_context.clone() },
                );
                let mut saw_event = false;
                let mut retry_stream = false;
                while let Some(event) = upstream.next().await {
                    match event {
                        Ok(event) => {
                            if !saw_event {
                                // A stream is never retried once the first event is delivered.
                                // Release large multimodal inputs while generation continues.
                                request = Value::Null;
                                saw_event = true;
                            }
                            yield Ok(event);
                        }
                        Err(error) => {
                            if !saw_event && request_number < max_requests && is_retryable_stream_error(&error) {
                                notify_retry(&stream_options, request_number, max_retries, &error);
                                tokio::time::sleep(retry_delay(request_number, None)).await;
                                retry_stream = true;
                            } else {
                                yield Err(error);
                            }
                            break;
                        }
                    }
                }
                if retry_stream {
                    continue;
                }
                return;
            }
        };
        Ok(Box::pin(stream))
    }

    async fn list_models(&self, provider: &ModelProvider) -> AppResult<Vec<String>> {
        if provider.provider_type == ProviderType::ChatGptSubscription {
            let auth = self
                .chatgpt
                .as_ref()
                .ok_or_else(|| AppError::Llm("ChatGPT sign-in unavailable".into()))?;
            return Ok(auth
                .catalog(provider)
                .await?
                .into_iter()
                .map(|m| m.slug)
                .collect());
        }
        let api_key = ApiKeyCycle::new(provider)?.next_key().to_string();
        let client = self.http.client_for(provider.proxy_url.as_deref())?;
        let mut url = self.adapter.models_url(provider);
        let mut models = Vec::new();
        let mut pages = 0_u8;

        loop {
            pages += 1;
            let response = tokio::time::timeout(
                DEFAULT_MODEL_LIST_TIMEOUT,
                add_openrouter_attribution(
                    self.adapter.authenticated_get(&client, &url, &api_key),
                    provider,
                )
                .send(),
            )
            .await
            .map_err(|_| AppError::Llm("model list request timed out after 30s".to_string()))?
            .map_err(|error| AppError::Llm(error.to_string()))?;
            let status = response.status();
            let body = read_response_body_limited(response, DEFAULT_MODEL_LIST_TIMEOUT).await?;
            if !status.is_success() {
                return Err(AppError::Llm(format!("upstream returned {status}: {body}")));
            }
            let value: Value = serde_json::from_str(&body)
                .map_err(|error| AppError::Llm(format!("invalid model list JSON: {error}")))?;
            self.adapter.append_models(&value, &mut models);

            let Some(next_url) = self.adapter.next_models_url(provider, &value, pages)? else {
                break;
            };
            url = next_url;
        }

        models.sort();
        models.dedup();
        Ok(models)
    }
}

/// One SSE `data:` line, decoded far enough for a protocol stream parser.
pub(crate) enum SseData {
    /// Terminal `[DONE]` sentinel.
    Done,
    /// Not a data line, or an empty payload — nothing to parse.
    Skip,
    Json(Value),
}

pub(crate) fn parse_sse_data_line(line: &str) -> AppResult<SseData> {
    let Some(data) = line.strip_prefix("data:") else {
        return Ok(SseData::Skip);
    };
    let data = data.strip_prefix(' ').unwrap_or(data).trim();
    if data.is_empty() {
        return Ok(SseData::Skip);
    }
    if data == "[DONE]" {
        return Ok(SseData::Done);
    }
    let value: Value = serde_json::from_str(data)
        .map_err(|error| AppError::Llm(format!("invalid SSE JSON: {error}")))?;
    if let Some(error) = value
        .get("error")
        .or_else(|| value.pointer("/response/error"))
        && !error.is_null()
        && is_context_overflow(&error.to_string())
    {
        return Err(AppError::Llm("context_length_exceeded".into()));
    }
    Ok(SseData::Json(value))
}

pub(crate) fn message_tool_calls(message: &ChatMessage) -> AppResult<Vec<ToolCall>> {
    message
        .tool_calls
        .as_ref()
        .map(|calls| {
            serde_json::from_value::<Vec<ToolCall>>(calls.clone())
                .map(|mut calls| {
                    normalize_tool_call_arguments(&mut calls);
                    calls
                })
                .map_err(|error| AppError::Llm(format!("stored tool calls are invalid: {error}")))
        })
        .transpose()
        .map(Option::unwrap_or_default)
}

pub(crate) fn wrap_provider_response_item(provider: &str, item: Value) -> Value {
    serde_json::json!({
        "_weiagent_provider": provider,
        "item": item,
    })
}

pub(crate) fn unwrap_provider_response_item<'a>(
    value: &'a Value,
    provider: &str,
) -> Option<&'a Value> {
    (value["_weiagent_provider"].as_str() == Some(provider)).then(|| &value["item"])
}

pub(crate) fn parse_json_object(value: &str, label: &str) -> AppResult<Value> {
    match serde_json::from_str::<Value>(value) {
        Ok(Value::Object(map)) => Ok(Value::Object(map)),
        Ok(_) => Err(AppError::Llm(format!("{label} must be a JSON object"))),
        Err(error) => Err(AppError::Llm(format!("{label} are invalid: {error}"))),
    }
}

pub(crate) fn validate_tool_calls(tool_calls: Vec<ToolCall>) -> AppResult<Vec<ToolCall>> {
    if let Some(call) = tool_calls
        .iter()
        .find(|call| call.id.is_empty() || call.function.name.is_empty())
    {
        return Err(AppError::Llm(format!(
            "upstream returned an invalid tool call: id={:?}, name={:?}",
            call.id, call.function.name
        )));
    }
    Ok(tool_calls)
}

pub(crate) fn append_role_items(
    items: &mut Vec<Value>,
    role: &str,
    field: &str,
    values: Vec<Value>,
) {
    if let Some(last) = items.last_mut()
        && last["role"] == role
        && let Some(existing) = last[field].as_array_mut()
    {
        existing.extend(values);
        return;
    }
    items.push(serde_json::json!({"role": role, field: values}));
}

pub(crate) fn merge_extra_body(
    mut body: Map<String, Value>,
    extra_body: &Value,
    reserved: &[&str],
) -> AppResult<Value> {
    match extra_body {
        Value::Null => {}
        Value::Object(extra) => {
            for (key, value) in extra {
                if !reserved.contains(&key.as_str()) {
                    body.insert(key.clone(), value.clone());
                }
            }
        }
        _ => {
            return Err(AppError::BadRequest(
                "extra_body must be a JSON object".to_string(),
            ));
        }
    }
    Ok(Value::Object(body))
}

pub(crate) fn encode_path_segment(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

pub(crate) fn add_query_parameter(base: &str, key: &str, value: &str) -> AppResult<String> {
    let mut url = reqwest::Url::parse(base).map_err(|error| AppError::Llm(error.to_string()))?;
    url.query_pairs_mut().append_pair(key, value);
    Ok(url.to_string())
}

pub(crate) fn default_models(value: &Value, models: &mut Vec<String>) {
    models.extend(
        value["data"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| entry["id"].as_str())
            .filter(|id| !id.trim().is_empty())
            .map(ToString::to_string),
    );
}

pub(crate) fn bearer_post(
    http: &reqwest::Client,
    url: &str,
    api_key: &str,
    body: &Value,
) -> RequestBuilder {
    let request = http.post(url).json(body);
    if api_key.trim().is_empty() {
        request
    } else {
        request.bearer_auth(api_key)
    }
}

pub(crate) fn bearer_get(http: &reqwest::Client, url: &str, api_key: &str) -> RequestBuilder {
    let request = http.get(url);
    if api_key.trim().is_empty() {
        request
    } else {
        request.bearer_auth(api_key)
    }
}

pub(crate) fn request_json_for_log(request: &Value) -> String {
    let json = serde_json::to_string_pretty(&LogValue(request)).unwrap_or_default();
    if json.len() > crate::storage::llm_logs::MAX_LOG_FIELD_BYTES {
        truncate_log_field(&json)
    } else {
        json
    }
}

/// Redact during serialization, without cloning the request or its inline images.
struct LogValue<'a>(&'a Value);

impl serde::Serialize for LogValue<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        match self.0 {
            Value::Object(map) => {
                let mut output = serializer.serialize_map(Some(map.len()))?;
                for (key, value) in map {
                    match (key.as_str(), value.as_str()) {
                        ("encrypted_content", Some(text)) => output.serialize_entry(
                            key,
                            &format!("[encrypted reasoning omitted: {} chars]", text.len()),
                        )?,
                        ("data", Some(text)) if text.len() > 256 => output.serialize_entry(
                            key,
                            &format!("[base64 image omitted: {} chars]", text.len()),
                        )?,
                        _ => output.serialize_entry(key, &LogValue(value))?,
                    }
                }
                output.end()
            }
            Value::Array(values) => serializer.collect_seq(values.iter().map(LogValue)),
            Value::String(text) if text.starts_with("data:image/") && text.len() > 256 => {
                serializer.serialize_str(&format!("[data URL image omitted: {} chars]", text.len()))
            }
            value => value.serialize(serializer),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subscription_redaction_and_sse_preserve_only_the_overflow_signal() {
        let body = r#"{"error":{"code":"context_length_exceeded","message":"private details"}}"#;
        let sanitized = upstream_error_body(
            &ProviderType::ChatGptSubscription,
            reqwest::StatusCode::BAD_REQUEST,
            body.into(),
        );
        assert_eq!(sanitized, "context_length_exceeded");
        let line = format!(r#"data: {{"type":"response.failed","response":{body}}}"#);
        assert!(
            matches!(parse_sse_data_line(&line),Err(AppError::Llm(message)) if message == sanitized)
        );
        assert!(
            parse_sse_data_line(
                r#"data: {"type":"response.output_text.delta","delta":"context_length_exceeded"}"#
            )
            .is_ok()
        );
    }

    #[test]
    fn request_log_omits_nested_images_and_caps_multibyte_text() {
        let data = "a".repeat(512);
        let input = serde_json::json!({"items": [{"data": data}, format!("data:image/png;base64,{data}"), {"data":"short"}]});
        let log = request_json_for_log(&input);
        assert!(!log.contains(&data));
        assert!(log.contains("short"));
        assert!(log.contains("base64 image omitted"));
        assert!(log.contains("data URL image omitted"));
        assert_eq!(input["items"][0]["data"], data);
        let log = request_json_for_log(&serde_json::json!({"text": "字".repeat(100_000)}));
        assert!(log.len() <= crate::storage::llm_logs::MAX_LOG_FIELD_BYTES);
        assert!(log.contains("middle truncated"));
    }

    #[test]
    fn request_logs_redact_encrypted_reasoning() {
        let logged = request_json_for_log(&serde_json::json!({
            "input": [{
                "type": "reasoning",
                "encrypted_content": "opaque-state"
            }]
        }));
        assert!(!logged.contains("opaque-state"));
        assert!(logged.contains("encrypted reasoning omitted: 12 chars"));
    }
}
