use std::collections::HashMap;

use reqwest::RequestBuilder;
use serde_json::{Map, Value, json};

use crate::{
    domain::{Agent, ChatMessage, ChatRole, ImageSource, ModelProvider, ThinkingLevel, TokenUsage},
    error::{AppError, AppResult},
    llm::{
        cache::{PromptCacheMode, build_context, effective_capabilities},
        http::StreamLineParser,
        protocol::common::{
            ProtocolAdapter, SseData, add_query_parameter, append_role_items, default_models,
            merge_extra_body, message_tool_calls, parse_json_object, parse_sse_data_line,
            unwrap_provider_response_item, validate_tool_calls, wrap_provider_response_item,
        },
        types::{
            ChatCompletionOutput, StreamEvent, ToolCall, ToolCallFunction, ToolDefinition,
            select_context_messages,
        },
    },
};

const ANTHROPIC_VERSION: &str = "2023-06-01";
/// Beta flag that enables the 1M-token context window on models where it is
/// opt-in (Sonnet 4 / 4.5, Opus 4.1). Models that already default to 1M
/// (4.6+ / 5 family) accept the flag as a no-op, so gating purely on the
/// configured context size is safe.
const CONTEXT_1M_BETA: &str = "context-1m-2025-08-07";

#[derive(Clone, Copy)]
pub(crate) struct AnthropicAdapter;

impl ProtocolAdapter for AnthropicAdapter {
    fn completion_url(&self, provider: &ModelProvider, _agent: &Agent, _stream: bool) -> String {
        format!("{}/messages", provider.base_url.trim_end_matches('/'))
    }

    fn build_request(
        &self,
        agent: &Agent,
        provider: &ModelProvider,
        messages: &[ChatMessage],
        stream: bool,
        system_prompt: &str,
        extra_body: &Value,
        tools: Option<Vec<ToolDefinition>>,
        thinking_level: Option<ThinkingLevel>,
    ) -> AppResult<Value> {
        build_anthropic_request(
            agent,
            provider,
            messages,
            stream,
            system_prompt,
            extra_body,
            tools,
            thinking_level,
        )
    }

    fn authenticated_post(
        &self,
        http: &reqwest::Client,
        url: &str,
        api_key: &str,
        body: &Value,
        provider: &ModelProvider,
    ) -> RequestBuilder {
        let mut request = http
            .post(url)
            .json(body)
            .header("anthropic-version", ANTHROPIC_VERSION);
        if !api_key.trim().is_empty() {
            request = request.header("x-api-key", api_key);
        }
        if context_1m_enabled(provider, body["model"].as_str().unwrap_or_default()) {
            request = request.header("anthropic-beta", CONTEXT_1M_BETA);
        }
        request
    }

    fn authenticated_get(
        &self,
        http: &reqwest::Client,
        url: &str,
        api_key: &str,
    ) -> RequestBuilder {
        let request = http.get(url).header("anthropic-version", ANTHROPIC_VERSION);
        if api_key.trim().is_empty() {
            request
        } else {
            request.header("x-api-key", api_key)
        }
    }

    fn parse_response(&self, value: &Value) -> AppResult<ChatCompletionOutput> {
        parse_anthropic_output(value)
    }

    fn stream_parser(&self) -> Box<dyn StreamLineParser> {
        Box::new(AnthropicStreamParser::new())
    }

    fn append_models(&self, value: &Value, models: &mut Vec<String>) {
        default_models(value, models);
    }

    fn next_models_url(
        &self,
        provider: &ModelProvider,
        value: &Value,
        pages: u8,
    ) -> AppResult<Option<String>> {
        if !value["has_more"].as_bool().unwrap_or(false) {
            return Ok(None);
        }
        if pages >= 100 {
            return Err(AppError::Llm(
                "Anthropic model list exceeded 100 pages".to_string(),
            ));
        }
        let cursor = value["last_id"]
            .as_str()
            .filter(|cursor| !cursor.is_empty())
            .ok_or_else(|| {
                AppError::Llm(
                    "Anthropic model list indicated another page without last_id".to_string(),
                )
            })?;
        add_query_parameter(&self.models_url(provider), "after_id", cursor).map(Some)
    }
}

#[allow(clippy::too_many_arguments)]
fn build_anthropic_request(
    agent: &Agent,
    provider: &ModelProvider,
    messages: &[ChatMessage],
    stream: bool,
    system_prompt: &str,
    extra_body: &Value,
    tools: Option<Vec<ToolDefinition>>,
    thinking_level: Option<ThinkingLevel>,
) -> AppResult<Value> {
    let context = build_context(
        provider,
        &agent.model_id,
        agent.id,
        "anthropic_messages",
        system_prompt,
        tools.as_deref(),
    );
    let mut anthropic_messages: Vec<Value> = Vec::new();
    for message in select_context_messages(messages) {
        let (role, blocks) = match message.role {
            ChatRole::User => {
                let mut blocks = Vec::new();
                if !message.content.is_empty() {
                    blocks.push(json!({"type": "text", "text": message.content}));
                }
                blocks.extend(message.attachments.iter().map(
                    |attachment| match &attachment.source {
                        ImageSource::Base64 { data } => json!({
                            "type": "image",
                            "source": {
                                "type": "base64",
                                "media_type": attachment.media_type,
                                "data": data,
                            }
                        }),
                        ImageSource::Url { url } => json!({
                            "type": "image",
                            "source": {
                                "type": "url",
                                "url": url,
                            }
                        }),
                        ImageSource::Local { path } => json!({
                            "type": "image",
                            "source": { "type": "url", "url": path },
                        }),
                    },
                ));
                ("user", blocks)
            }
            ChatRole::Assistant => {
                let mut blocks = Vec::new();
                let replayed_thinking = message
                    .openai_response_items
                    .iter()
                    .filter_map(|item| unwrap_provider_response_item(item, "anthropic"))
                    .cloned()
                    .collect::<Vec<_>>();
                blocks.extend(replayed_thinking);
                if !message.content.is_empty() {
                    blocks.push(json!({"type": "text", "text": message.content}));
                }
                for call in message_tool_calls(message)? {
                    let input =
                        parse_json_object(&call.function.arguments, "stored tool call arguments")?;
                    blocks.push(json!({
                        "type": "tool_use",
                        "id": call.id,
                        "name": call.function.name,
                        "input": input,
                    }));
                }
                ("assistant", blocks)
            }
            ChatRole::Tool => {
                let call_id = message.tool_call_id.as_deref().ok_or_else(|| {
                    AppError::Llm("stored tool message is missing tool_call_id".to_string())
                })?;
                let content = if message.attachments.is_empty() {
                    json!(message.content)
                } else {
                    let mut content = Vec::with_capacity(message.attachments.len() + 1);
                    if !message.content.is_empty() {
                        content.push(json!({"type": "text", "text": message.content}));
                    }
                    content.extend(message.attachments.iter().map(|attachment| match &attachment.source {
                        ImageSource::Base64 { data } => json!({
                            "type": "image",
                            "source": {"type": "base64", "media_type": attachment.media_type, "data": data}
                        }),
                        ImageSource::Url { url } | ImageSource::Local { path: url } => json!({
                            "type": "image",
                            "source": {"type": "url", "url": url}
                        }),
                    }));
                    Value::Array(content)
                };
                ("user", vec![json!({
                    "type": "tool_result",
                    "tool_use_id": call_id,
                    "content": content,
                })])
            }
        };
        if blocks.is_empty() {
            continue;
        }
        append_role_items(&mut anthropic_messages, role, "content", blocks);
    }

    let mut body = Map::new();
    body.insert("model".to_string(), json!(agent.model_id));
    body.insert(
        "max_tokens".to_string(),
        json!(
            if thinking_level.is_some_and(|level| level != ThinkingLevel::Off) {
                32768
            } else {
                4096
            }
        ),
    );
    let capabilities = effective_capabilities(provider);
    let cache_enabled = match provider.prompt_cache.mode {
        PromptCacheMode::Disabled => false,
        PromptCacheMode::Automatic => capabilities.automatic_prefix_cache,
        PromptCacheMode::Explicit => capabilities.explicit_breakpoints,
    };
    if cache_enabled {
        let mut block = json!({"type": "text", "text": system_prompt});
        block["cache_control"] = provider.prompt_cache.anthropic_ttl.as_ref().map_or_else(
            || json!({"type": "ephemeral"}),
            |ttl| json!({"type": "ephemeral", "ttl": ttl}),
        );
        body.insert("system".to_string(), json!([block]));
    } else {
        body.insert("system".to_string(), json!(system_prompt));
    }
    body.insert("messages".to_string(), Value::Array(anthropic_messages));
    body.insert("stream".to_string(), Value::Bool(stream));
    if let Some(level) = thinking_level.filter(|level| *level != ThinkingLevel::Off) {
        if supports_adaptive_thinking(&agent.model_id) {
            body.insert("thinking".to_string(), json!({"type": "adaptive"}));
            body.insert(
                "output_config".to_string(),
                json!({
                    "effort": match level {
                        ThinkingLevel::Low => "low",
                        ThinkingLevel::Medium => "medium",
                        ThinkingLevel::High => "high",
                        ThinkingLevel::XHigh => "xhigh",
                        ThinkingLevel::Max => "max",
                        ThinkingLevel::Off => unreachable!(),
                    }
                }),
            );
        } else {
            body.insert(
                "thinking".to_string(),
                json!({
                    "type": "enabled",
                    "budget_tokens": match level {
                        ThinkingLevel::Low => 1024,
                        ThinkingLevel::Medium => 4096,
                        ThinkingLevel::High => 8192,
                        ThinkingLevel::XHigh => 16384,
                        ThinkingLevel::Max => 24576,
                        ThinkingLevel::Off => unreachable!(),
                    }
                }),
            );
        }
    }
    if let Some(tools) = tools.filter(|tools| !tools.is_empty()) {
        body.insert(
            "tools".to_string(),
            Value::Array(
                tools
                    .into_iter()
                    .map(|tool| {
                        json!({
                            "name": tool.function.name,
                            "description": tool.function.description,
                            "input_schema": tool.function.parameters,
                        })
                    })
                    .collect(),
            ),
        );
    }
    if cache_enabled
        && context.explicit_breakpoints
        && let Some(last) = body["tools"]
            .as_array_mut()
            .and_then(|tools| tools.last_mut())
    {
        last["cache_control"] = json!({"type": "ephemeral"});
    }
    merge_extra_body(
        body,
        extra_body,
        &[
            "model",
            "system",
            "messages",
            "stream",
            "tools",
            "thinking",
            "output_config",
        ],
    )
}

/// True when the user configured this model with a 1M-or-larger context
/// window, which requires the `context-1m-2025-08-07` beta on the wire.
fn context_1m_enabled(provider: &ModelProvider, model_id: &str) -> bool {
    provider
        .model_configs
        .iter()
        .find(|config| config.model_id == model_id)
        .is_some_and(|config| config.context_size >= 1_000_000)
}

fn supports_adaptive_thinking(model_id: &str) -> bool {
    let normalized = model_id.to_ascii_lowercase();
    let Some(after_claude) = normalized.split_once("claude-").map(|(_, value)| value) else {
        return normalized.contains("4-6") || normalized.contains("4.6");
    };
    let mut numbers = after_claude.split(['-', '.']).filter_map(|part| {
        let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
        (!digits.is_empty())
            .then(|| digits.parse::<u32>().ok())
            .flatten()
    });
    let Some(major) = numbers.next() else {
        return false;
    };
    // Date snapshots such as `claude-sonnet-4-20250514` are not minor versions.
    let minor = numbers.next().filter(|minor| *minor < 100).unwrap_or(0);
    major > 4 || (major == 4 && minor >= 6)
}

fn parse_anthropic_output(value: &Value) -> AppResult<ChatCompletionOutput> {
    validate_anthropic_stop_reason(value["stop_reason"].as_str())?;

    let mut content = String::new();
    let mut reasoning_content = String::new();
    let mut response_items = Vec::new();
    let mut tool_calls = Vec::new();
    for block in value["content"].as_array().into_iter().flatten() {
        if matches!(
            block["type"].as_str(),
            Some("thinking" | "redacted_thinking")
        ) {
            response_items.push(wrap_provider_response_item("anthropic", block.clone()));
        }
        match block["type"].as_str() {
            Some("text") => {
                if let Some(text) = block["text"].as_str() {
                    content.push_str(text);
                }
            }
            Some("tool_use") => tool_calls.push(ToolCall {
                id: block["id"].as_str().unwrap_or_default().to_string(),
                kind: "function".to_string(),
                function: ToolCallFunction {
                    name: block["name"].as_str().unwrap_or_default().to_string(),
                    arguments: serde_json::to_string(&block["input"])
                        .unwrap_or_else(|_| "{}".to_string()),
                },
            }),
            Some("thinking") => {
                if let Some(thinking) = block["thinking"].as_str() {
                    reasoning_content.push_str(thinking);
                }
            }
            _ => {}
        }
    }
    validate_tool_calls(tool_calls).map(|tool_calls| ChatCompletionOutput {
        content,
        reasoning_content,
        openai_response_items: response_items,
        tool_calls,
        usage: parse_anthropic_usage(&value["usage"]),
    })
}

fn parse_anthropic_usage(value: &Value) -> TokenUsage {
    let mut usage = TokenUsage::default();
    merge_anthropic_usage(value, &mut usage);
    usage
}

/// Stream usage fields are cumulative. `message_start` seeds the input and
/// cache counters, while `message_delta` normally advances output tokens and
/// may omit unchanged input counters. Merge only fields present as numbers.
fn merge_anthropic_usage(value: &Value, usage: &mut TokenUsage) {
    let update = |field: &str, target: &mut u64| {
        if let Some(value) = value[field].as_u64() {
            *target = value;
        }
    };
    update("input_tokens", &mut usage.input_tokens);
    update("output_tokens", &mut usage.output_tokens);
    update("cache_creation_input_tokens", &mut usage.cache_write_tokens);
    update("cache_read_input_tokens", &mut usage.cache_read_tokens);
    usage.uncached_input_tokens = usage.input_tokens;
    usage.total_prompt_tokens = usage
        .input_tokens
        .saturating_add(usage.cache_write_tokens)
        .saturating_add(usage.cache_read_tokens);
    usage.cache_hit_ratio = if usage.input_tokens.saturating_add(usage.cache_read_tokens) == 0 {
        0.0
    } else {
        usage.cache_read_tokens as f64
            / usage.input_tokens.saturating_add(usage.cache_read_tokens) as f64
    };
}

fn validate_anthropic_stop_reason(reason: Option<&str>) -> AppResult<()> {
    match reason {
        None | Some("end_turn" | "tool_use" | "stop_sequence") => Ok(()),
        Some("max_tokens") => Err(AppError::Llm(
            "Anthropic response stopped because the token limit was reached".to_string(),
        )),
        Some("pause_turn") => Err(AppError::Llm(
            "Anthropic response paused and requires a continuation turn".to_string(),
        )),
        Some("refusal") => Err(AppError::Llm(
            "Anthropic response was stopped by a refusal".to_string(),
        )),
        Some("model_context_window_exceeded") => Err(AppError::Llm(
            "Anthropic response exceeded the model context window".to_string(),
        )),
        Some(other) => Err(AppError::Llm(format!(
            "Anthropic response ended with unsupported stop_reason {other}"
        ))),
    }
}

struct AnthropicStreamParser {
    saw_tool_calls: bool,
    finished: bool,
    stop_reason: Option<String>,
    usage: TokenUsage,
    thinking_blocks: HashMap<usize, Value>,
}

impl AnthropicStreamParser {
    fn new() -> Self {
        Self {
            saw_tool_calls: false,
            finished: false,
            stop_reason: None,
            usage: TokenUsage::default(),
            thinking_blocks: HashMap::new(),
        }
    }

    fn parse_event(&mut self, value: &Value) -> Vec<AppResult<StreamEvent>> {
        match value["type"].as_str() {
            Some("message_start") => {
                self.usage = TokenUsage::default();
                merge_anthropic_usage(&value["message"]["usage"], &mut self.usage);
                Vec::new()
            }
            Some("content_block_start") => {
                let block = &value["content_block"];
                let index = value["index"].as_u64().unwrap_or(0) as usize;
                if matches!(
                    block["type"].as_str(),
                    Some("thinking" | "redacted_thinking")
                ) {
                    self.thinking_blocks.insert(index, block.clone());
                }
                match block["type"].as_str() {
                    Some("text") => block["text"]
                        .as_str()
                        .filter(|text| !text.is_empty())
                        .map(|text| vec![Ok(StreamEvent::TextDelta(text.to_string()))])
                        .unwrap_or_default(),
                    Some("thinking") => block["thinking"]
                        .as_str()
                        .filter(|thinking| !thinking.is_empty())
                        .map(|thinking| vec![Ok(StreamEvent::ReasoningDelta(thinking.to_string()))])
                        .unwrap_or_default(),
                    Some("tool_use") => {
                        self.saw_tool_calls = true;
                        let mut events = vec![Ok(StreamEvent::ToolCallStart {
                            index,
                            id: block["id"].as_str().unwrap_or_default().to_string(),
                            name: block["name"].as_str().unwrap_or_default().to_string(),
                        })];
                        if block["input"]
                            .as_object()
                            .is_some_and(|input| !input.is_empty())
                        {
                            events.push(Ok(StreamEvent::ToolCallArgsDelta {
                                index,
                                arguments: block["input"].to_string(),
                            }));
                        }
                        events
                    }
                    _ => Vec::new(),
                }
            }
            Some("content_block_delta") => match value["delta"]["type"].as_str() {
                Some("text_delta") => value["delta"]["text"]
                    .as_str()
                    .filter(|text| !text.is_empty())
                    .map(|text| vec![Ok(StreamEvent::TextDelta(text.to_string()))])
                    .unwrap_or_default(),
                Some("thinking_delta") => {
                    let index = value["index"].as_u64().unwrap_or(0) as usize;
                    if let Some(block) = self.thinking_blocks.get_mut(&index)
                        && let Some(thinking) = value["delta"]["thinking"].as_str()
                    {
                        block["thinking"] = Value::String(
                            block["thinking"].as_str().unwrap_or_default().to_string() + thinking,
                        );
                    }
                    value["delta"]["thinking"]
                        .as_str()
                        .filter(|thinking| !thinking.is_empty())
                        .map(|thinking| vec![Ok(StreamEvent::ReasoningDelta(thinking.to_string()))])
                        .unwrap_or_default()
                }
                Some("signature_delta") => {
                    let index = value["index"].as_u64().unwrap_or(0) as usize;
                    if let Some(block) = self.thinking_blocks.get_mut(&index)
                        && let Some(signature) = value["delta"]["signature"].as_str()
                    {
                        block["signature"] = Value::String(
                            block["signature"].as_str().unwrap_or_default().to_string() + signature,
                        );
                    }
                    Vec::new()
                }
                Some("input_json_delta") => {
                    let index = value["index"].as_u64().unwrap_or(0) as usize;
                    let Some(arguments) = value["delta"]["partial_json"]
                        .as_str()
                        .filter(|value| !value.is_empty())
                    else {
                        return Vec::new();
                    };
                    self.saw_tool_calls = true;
                    vec![Ok(StreamEvent::ToolCallArgsDelta {
                        index,
                        arguments: arguments.to_string(),
                    })]
                }
                _ => Vec::new(),
            },
            Some("content_block_stop") => {
                let index = value["index"].as_u64().unwrap_or(0) as usize;
                self.thinking_blocks
                    .remove(&index)
                    .map(|block| {
                        vec![Ok(StreamEvent::OpenAiResponseItem(
                            wrap_provider_response_item("anthropic", block),
                        ))]
                    })
                    .unwrap_or_default()
            }
            Some("message_delta") => {
                if let Some(reason) = value["delta"]["stop_reason"].as_str() {
                    self.stop_reason = Some(reason.to_string());
                }
                merge_anthropic_usage(&value["usage"], &mut self.usage);
                Vec::new()
            }
            Some("message_stop") => self.finish(),
            Some("error") => {
                let message = value["error"]["message"]
                    .as_str()
                    .unwrap_or("Anthropic Messages stream failed");
                vec![Err(AppError::Llm(message.to_string()))]
            }
            _ => Vec::new(),
        }
    }

    fn finish(&mut self) -> Vec<AppResult<StreamEvent>> {
        if self.finished {
            return Vec::new();
        }
        self.finished = true;
        if let Err(error) = validate_anthropic_stop_reason(self.stop_reason.as_deref()) {
            return vec![Err(error)];
        }
        vec![
            Ok(StreamEvent::Usage(self.usage.clone())),
            Ok(if self.saw_tool_calls {
                StreamEvent::FinishedWithToolCalls
            } else {
                StreamEvent::Finished
            }),
        ]
    }
}

impl StreamLineParser for AnthropicStreamParser {
    fn parse_line(&mut self, line: &str) -> Vec<AppResult<StreamEvent>> {
        match parse_sse_data_line(line) {
            Ok(SseData::Skip) => Vec::new(),
            Ok(SseData::Done) => self.finish(),
            Ok(SseData::Json(value)) => self.parse_event(&value),
            Err(error) => vec![Err(error)],
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use uuid::Uuid;

    use super::*;
    use crate::domain::ChatMessageStatus;

    fn fixture() -> (Agent, Vec<ChatMessage>) {
        let now = Utc::now();
        let agent = Agent {
            id: Uuid::new_v4(),
            name: "Coder".to_string(),
            description: "Writes code".to_string(),
            model_provider_id: Uuid::new_v4(),
            model_id: "test-model".to_string(),
            is_builtin: false,
            avatar_icon: "bot".to_string(),
            avatar_color: "#22c55e".to_string(),
            created_at: now,
            updated_at: now,
        };
        let conversation_id = Uuid::new_v4();
        let messages = vec![
            ChatMessage {
                id: Uuid::new_v4(),
                agent_id: agent.id,
                conversation_id,
                role: ChatRole::Assistant,
                content: String::new(),
                reasoning_content: None,
                openai_response_items: Vec::new(),
                status: ChatMessageStatus::Done,
                created_at: now,
                tool_calls: Some(json!([{
                    "id": "call-1",
                    "type": "function",
                    "function": {"name": "run", "arguments": "{}"}
                }])),
                tool_call_id: None,
                attachments: Vec::new(),
                usage: None,
                shortcut_actions: Vec::new(),
                system_event: None,
            },
            ChatMessage {
                id: Uuid::new_v4(),
                agent_id: agent.id,
                conversation_id,
                role: ChatRole::Tool,
                content: "ok".to_string(),
                reasoning_content: None,
                openai_response_items: Vec::new(),
                status: ChatMessageStatus::Done,
                created_at: now,
                tool_calls: None,
                tool_call_id: Some("call-1".to_string()),
                attachments: Vec::new(),
                usage: None,
                shortcut_actions: Vec::new(),
                system_event: None,
            },
        ];
        (agent, messages)
    }

    fn test_provider() -> ModelProvider {
        ModelProvider {
            id: Uuid::new_v4(),
            provider_type: crate::domain::ProviderType::AnthropicMessages,
            name: "test".into(),
            base_url: "http://localhost".into(),
            api_keys: vec!["key".into()],
            api_key_labels: vec![],
            key_strategy: Default::default(),
            models: vec!["test-model".into()],
            model_configs: vec![],
            extra_body: Value::Null,
            prompt_cache: Default::default(),
            cache_capabilities: None,
            proxy_url: None,
            image_generation_url: None,
            image_edit_url: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn context_1m_beta_header_follows_configured_context_size() {
        let mut provider = test_provider();
        provider.model_configs = vec![crate::domain::ModelConfig {
            model_id: "test-model".to_string(),
            multimodal: false,
            thinking: false,
            context_size: 1_000_000,
            input_price: None,
            output_price: None,
            cache_write_price: None,
            cache_read_price: None,
            image_options: None,
        }];
        let client = reqwest::Client::new();
        let url = "http://localhost/v1/messages";
        let body = json!({"model": "test-model"});

        let request = AnthropicAdapter
            .authenticated_post(&client, url, "key", &body, &provider)
            .build()
            .unwrap();
        assert_eq!(
            request.headers().get("anthropic-beta").unwrap(),
            "context-1m-2025-08-07"
        );
        assert_eq!(
            request.headers().get("anthropic-version").unwrap(),
            ANTHROPIC_VERSION
        );

        provider.model_configs[0].context_size = 200_000;
        let request = AnthropicAdapter
            .authenticated_post(&client, url, "key", &body, &provider)
            .build()
            .unwrap();
        assert!(request.headers().get("anthropic-beta").is_none());

        provider.model_configs[0].context_size = 1_000_000;
        let request = AnthropicAdapter
            .authenticated_post(
                &client,
                url,
                "key",
                &json!({"model": "other-model"}),
                &provider,
            )
            .build()
            .unwrap();
        assert!(request.headers().get("anthropic-beta").is_none());
    }

    #[test]
    fn request_maps_tools_and_allows_max_tokens_override() {
        let (agent, mut messages) = fixture();
        let provider = test_provider();
        messages[0].reasoning_content = Some("saved-reasoning-must-not-be-sent".to_string());
        messages.insert(
            0,
            ChatMessage {
                id: Uuid::new_v4(),
                agent_id: agent.id,
                conversation_id: messages[0].conversation_id,
                role: ChatRole::User,
                content: "inspect".to_string(),
                reasoning_content: None,
                openai_response_items: Vec::new(),
                status: ChatMessageStatus::Done,
                created_at: Utc::now(),
                tool_calls: None,
                tool_call_id: None,
                attachments: vec![crate::domain::ImageAttachment {
                    id: "image-1".to_string(),
                    name: "sample.png".to_string(),
                    media_type: "image/png".to_string(),
                    is_mask: false,
                    source: ImageSource::Base64 {
                        data: "aGVsbG8=".to_string(),
                    },
                }],
                usage: None,
                shortcut_actions: Vec::new(),
                system_event: None,
            },
        );
        let request = build_anthropic_request(
            &agent,
            &provider,
            &messages,
            false,
            "system",
            &json!({"max_tokens": 8192}),
            None,
            Some(ThinkingLevel::High),
        )
        .unwrap();
        assert_eq!(request["max_tokens"], 8192);
        assert_eq!(request["thinking"]["type"], "enabled");
        assert_eq!(request["thinking"]["budget_tokens"], 8192);
        assert!(
            !request
                .to_string()
                .contains("saved-reasoning-must-not-be-sent")
        );
        assert!(
            request["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|message| {
                    message["content"].as_array().unwrap().iter().any(|block| {
                        block["type"] == "image" && block["source"]["type"] == "base64"
                    })
                })
        );
        assert!(
            request["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|message| message["content"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|block| block["type"] == "tool_result"))
        );
    }

    #[test]
    fn omits_thinking_when_level_is_off() {
        let (agent, messages) = fixture();
        let provider = test_provider();
        let request = build_anthropic_request(
            &agent,
            &provider,
            &messages,
            false,
            "system",
            &Value::Null,
            None,
            Some(ThinkingLevel::Off),
        )
        .unwrap();
        assert!(request.get("thinking").is_none());
    }

    #[test]
    fn parses_output_and_stream_events() {
        let output = parse_anthropic_output(&json!({
            "usage": {
                "input_tokens": 100,
                "output_tokens": 30,
                "cache_creation_input_tokens": 10,
                "cache_read_input_tokens": 20
            },
            "content": [
                {"type":"thinking","thinking":"considering"},
                {"type":"text","text":"hi"},
                {"type":"tool_use","id":"call-a","name":"run","input":{"x":1}}
            ]
        }))
        .unwrap();
        assert_eq!(output.content, "hi");
        assert_eq!(output.reasoning_content, "considering");
        assert_eq!(output.tool_calls[0].function.arguments, "{\"x\":1}");
        assert_eq!(output.usage.total_tokens(), 160);

        let mut parser = AnthropicStreamParser::new();
        let events = parser.parse_line(
            r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"x\":"}}"#,
        );
        assert!(matches!(
            events.into_iter().next().unwrap().unwrap(),
            StreamEvent::ToolCallArgsDelta { index: 0, .. }
        ));

        let events = parser.parse_line(
            r#"data: {"type":"content_block_delta","index":1,"delta":{"type":"thinking_delta","thinking":"plan"}}"#,
        );
        assert!(matches!(
            events.into_iter().next().unwrap().unwrap(),
            StreamEvent::ReasoningDelta(text) if text == "plan"
        ));
    }

    #[test]
    fn replays_thinking_and_redacted_thinking_blocks_with_signatures() {
        let provider = test_provider();
        let (agent, mut messages) = fixture();
        let output = parse_anthropic_output(&json!({
            "content": [
                {"type":"thinking","thinking":"plan","signature":"SIG-1"},
                {"type":"redacted_thinking","data":"opaque","signature":"SIG-2"},
                {"type":"text","text":"done"}
            ]
        }))
        .unwrap();
        messages[0].content = output.content;
        messages[0].reasoning_content = Some(output.reasoning_content);
        messages[0].openai_response_items = output.openai_response_items;

        let request = build_anthropic_request(
            &agent,
            &provider,
            &messages,
            false,
            "system",
            &Value::Null,
            None,
            Some(ThinkingLevel::High),
        )
        .unwrap();
        let blocks = request["messages"][0]["content"].as_array().unwrap();
        assert_eq!(blocks[0]["type"], "thinking");
        assert_eq!(blocks[0]["signature"], "SIG-1");
        assert_eq!(blocks[1]["type"], "redacted_thinking");
        assert_eq!(blocks[1]["signature"], "SIG-2");
        assert_eq!(blocks[2]["type"], "text");
    }

    #[test]
    fn max_tokens_stop_reason_is_an_error() {
        let error = parse_anthropic_output(&json!({
            "stop_reason": "max_tokens",
            "content": [{"type":"text","text":"partial"}]
        }))
        .unwrap_err();
        assert!(error.to_string().contains("token limit"));

        let mut parser = AnthropicStreamParser::new();
        assert!(
            parser
                .parse_line(
                    r#"data: {"type":"message_delta","delta":{"stop_reason":"max_tokens"}}"#
                )
                .is_empty()
        );
        let events = parser.parse_line(r#"data: {"type":"message_stop"}"#);
        assert!(events.into_iter().next().unwrap().is_err());
    }

    #[test]
    fn adaptive_thinking_covers_current_claude_families_and_effort_names() {
        for model in [
            "claude-sonnet-4-6",
            "claude-sonnet-4-6@20260205",
            "claude-sonnet-4-6-v1:0",
            "claude-opus-4-7",
            "claude-opus-4-8",
            "claude-sonnet-5",
            "claude-haiku-5-5",
        ] {
            assert!(supports_adaptive_thinking(model), "{model}");
        }
        for model in [
            "claude-sonnet-4-5",
            "claude-sonnet-4-20250514",
            "claude-opus-4-20250514",
            "claude-sonnet-4-5-20250929",
        ] {
            assert!(!supports_adaptive_thinking(model), "{model}");
        }

        let (mut agent, messages) = fixture();
        agent.model_id = "claude-opus-5-5".to_string();
        let request = build_anthropic_request(
            &agent,
            &test_provider(),
            &messages,
            true,
            "system",
            &Value::Null,
            None,
            Some(ThinkingLevel::XHigh),
        )
        .unwrap();
        assert_eq!(request["thinking"]["type"], "adaptive");
        assert_eq!(request["output_config"]["effort"], "xhigh");

        let request = build_anthropic_request(
            &agent,
            &test_provider(),
            &messages,
            true,
            "system",
            &Value::Null,
            None,
            Some(ThinkingLevel::Max),
        )
        .unwrap();
        assert_eq!(request["output_config"]["effort"], "max");

        agent.model_id = "claude-sonnet-4-5".to_string();
        let request = build_anthropic_request(
            &agent,
            &test_provider(),
            &messages,
            true,
            "system",
            &Value::Null,
            None,
            Some(ThinkingLevel::Medium),
        )
        .unwrap();
        assert_eq!(request["thinking"]["type"], "enabled");
        assert_eq!(request["thinking"]["budget_tokens"], 4096);
    }

    #[test]
    fn stream_usage_merges_cumulative_message_delta_fields() {
        let mut parser = AnthropicStreamParser::new();
        parser.parse_line(
            r#"data: {"type":"message_start","message":{"usage":{"input_tokens":100,"cache_creation_input_tokens":10,"cache_read_input_tokens":20,"output_tokens":1}}}"#,
        );
        parser.parse_line(
            r#"data: {"type":"message_delta","usage":{"input_tokens":null,"cache_creation_input_tokens":null,"cache_read_input_tokens":25,"output_tokens":30}}"#,
        );
        let events = parser.parse_line(r#"data: {"type":"message_stop"}"#);
        let usage = events
            .into_iter()
            .filter_map(Result::ok)
            .find_map(|event| match event {
                StreamEvent::Usage(usage) => Some(usage),
                _ => None,
            })
            .unwrap();
        assert_eq!(usage.input_tokens, 100);
        assert_eq!(usage.cache_write_tokens, 10);
        assert_eq!(usage.cache_read_tokens, 25);
        assert_eq!(usage.total_prompt_tokens, 135);
        assert_eq!(usage.output_tokens, 30);
    }

    #[test]
    fn embeds_tool_result_images_inside_the_tool_result_block() {
        let (agent, mut messages) = fixture();
        messages[1].attachments.push(crate::domain::ImageAttachment {
            id: "tool-image".to_string(),
            name: "result.png".to_string(),
            media_type: "image/png".to_string(),
            is_mask: false,
            source: ImageSource::Base64 {
                data: "aGVsbG8=".to_string(),
            },
        });
        let request = build_anthropic_request(
            &agent,
            &test_provider(),
            &messages,
            false,
            "system",
            &Value::Null,
            None,
            Some(ThinkingLevel::High),
        )
        .unwrap();
        let tool_result = request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|message| message["content"].as_array().into_iter().flatten())
            .find(|block| block["type"] == "tool_result")
            .unwrap();
        let content = tool_result["content"].as_array().unwrap();
        assert!(content.iter().any(|block| block["type"] == "text"));
        assert!(content.iter().any(|block| {
            block["type"] == "image" && block["source"]["type"] == "base64"
        }));
    }

    #[test]
    fn model_list_follows_anthropic_cursor_pagination() {
        let provider = ModelProvider {
            id: Uuid::new_v4(),
            provider_type: crate::domain::ProviderType::AnthropicMessages,
            name: "Anthropic".to_string(),
            base_url: "https://api.anthropic.com/v1".to_string(),
            api_keys: vec!["test-key".to_string()],
            api_key_labels: vec![],
            key_strategy: Default::default(),
            models: Vec::new(),
            model_configs: Vec::new(),
            extra_body: Value::Null,
            prompt_cache: Default::default(),
            cache_capabilities: None,
            proxy_url: None,
            image_generation_url: None,
            image_edit_url: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        let adapter = AnthropicAdapter;

        let next = adapter
            .next_models_url(
                &provider,
                &json!({
                    "data": [{"id": "claude-a"}],
                    "has_more": true,
                    "last_id": "claude/a"
                }),
                1,
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            next,
            "https://api.anthropic.com/v1/models?after_id=claude%2Fa"
        );
        assert!(
            adapter
                .next_models_url(
                    &provider,
                    &json!({"data": [], "has_more": false, "last_id": null}),
                    2,
                )
                .unwrap()
                .is_none()
        );
        assert!(
            adapter
                .next_models_url(
                    &provider,
                    &json!({"data": [], "has_more": true, "last_id": null}),
                    2,
                )
                .is_err()
        );
    }
}
