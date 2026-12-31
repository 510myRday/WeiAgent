use serde::{Deserialize, Serialize};

use crate::domain::{
    Agent, ChatMessage, ChatRole, ImageAttachment, ImageSource, ThinkingLevel, TokenUsage,
};

// A long tool loop can exceed 200 short messages well before the token budget.
// Keep a defensive count bound alongside the independent payload byte limit.
pub(crate) const MAX_CONTEXT_MESSAGES: usize = 2_048;
const MAX_CONTEXT_MESSAGE_BYTES: usize = 44 * 1024 * 1024;

// File tools accept up to 2 MiB of file content. Leave room for JSON escaping
// and operation metadata, while bounding the entire batch independently.
pub(crate) const MAX_TOOL_ARGUMENT_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const MAX_TOTAL_TOOL_ARGUMENT_BYTES: usize = 8 * 1024 * 1024;
// Tool arguments are JSON strings inside the provider's JSON envelope. The
// transport must accommodate escaping, multiple calls, and ordinary text.
pub(crate) const MAX_LLM_RESPONSE_BYTES: usize =
    2 * MAX_TOTAL_TOOL_ARGUMENT_BYTES + 4 * 1024 * 1024;

// ─── Tool Calling Types ───

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolDefinition {
    #[serde(rename = "type")]
    pub kind: String,
    pub function: FunctionDefinition,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FunctionDefinition {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolCall {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub function: ToolCallFunction,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolCallFunction {
    pub name: String,
    pub arguments: String,
}

pub(crate) fn normalize_tool_call_arguments(tool_calls: &mut [ToolCall]) {
    for call in tool_calls {
        if !serde_json::from_str::<serde_json::Value>(&call.function.arguments)
            .ok()
            .is_some_and(|value| value.is_object())
        {
            call.function.arguments = "{}".to_string();
        }
    }
}

#[derive(Debug, Clone)]
pub struct ChatCompletionOutput {
    pub content: String,
    pub reasoning_content: String,
    pub openai_response_items: Vec<serde_json::Value>,
    pub tool_calls: Vec<ToolCall>,
    pub usage: TokenUsage,
}

// ─── Structured Stream Events ───

#[derive(Debug, Clone)]
pub enum StreamEvent {
    TextDelta(String),
    ReasoningDelta(String),
    OpenAiResponseItem(serde_json::Value),
    ToolCallStart {
        index: usize,
        id: String,
        name: String,
    },
    ToolCallArgsDelta {
        index: usize,
        arguments: String,
    },
    Usage(TokenUsage),
    FinishedWithToolCalls,
    Finished,
}

// ─── Request / Response Types ───

#[derive(Debug, Serialize)]
pub struct ChatCompletionRequest {
    pub model: String,
    pub messages: Vec<OpenAiMessage>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<ToolDefinition>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream_options: Option<serde_json::Value>,
}

#[derive(Debug, Serialize)]
pub struct OpenAiMessage {
    pub role: String,
    pub content: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

pub fn build_chat_request(
    agent: &Agent,
    messages: &[ChatMessage],
    stream: bool,
    system_prompt: &str,
    tools: Option<Vec<ToolDefinition>>,
    thinking_level: Option<ThinkingLevel>,
) -> ChatCompletionRequest {
    let mut request_messages = Vec::with_capacity(messages.len() + 1);
    request_messages.push(OpenAiMessage {
        role: "system".to_string(),
        content: serde_json::Value::String(system_prompt.to_string()),
        tool_calls: None,
        tool_call_id: None,
    });
    for message in select_context_messages(messages) {
        request_messages.push(OpenAiMessage {
            role: message.role.as_openai_role().to_string(),
            content: if message.role == ChatRole::Tool && !message.attachments.is_empty() {
                // The tool result remains as the protocol acknowledgement.
                // The visual payload is replayed immediately below as a user
                // message so image-capable models treat it as user context.
                serde_json::Value::String(String::new())
            } else {
                openai_message_content(message)
            },
            tool_calls: message.tool_calls.as_ref().map(strip_tool_call_ui_fields),
            tool_call_id: if message.role.as_openai_role() == "tool" {
                message.tool_call_id.clone()
            } else {
                None
            },
        });
        if message.role == ChatRole::Tool && !message.attachments.is_empty() {
            request_messages.push(OpenAiMessage {
                role: "user".to_string(),
                content: openai_message_content(message),
                tool_calls: None,
                tool_call_id: None,
            });
        }
    }

    ChatCompletionRequest {
        model: agent.model_id.clone(),
        messages: request_messages,
        stream,
        tools,
        reasoning_effort: thinking_level
            .and_then(thinking_effort_str)
            .map(ToString::to_string),
        stream_options: stream.then(|| serde_json::json!({"include_usage": true})),
    }
}

/// OpenAI-style reasoning `effort` string; `None` when thinking is off.
pub(crate) fn thinking_effort_str(level: ThinkingLevel) -> Option<&'static str> {
    match level {
        ThinkingLevel::Off => None,
        ThinkingLevel::Low => Some("low"),
        ThinkingLevel::Medium => Some("medium"),
        ThinkingLevel::High => Some("high"),
        ThinkingLevel::XHigh => Some("xhigh"),
        ThinkingLevel::Max => Some("max"),
    }
}

/// Strip UI-only fields (e.g. permission_mode) before sending tool_calls to the model.
/// DB/history may keep them for the frontend; the model request must stay clean for
/// prompt-cache stability and protocol compatibility.
pub(crate) fn strip_tool_call_ui_fields(tool_calls: &serde_json::Value) -> serde_json::Value {
    let Some(calls) = tool_calls.as_array() else {
        return tool_calls.clone();
    };
    let cleaned = calls
        .iter()
        .map(|call| {
            let Some(obj) = call.as_object() else {
                return call.clone();
            };
            let mut cleaned = obj.clone();
            cleaned.remove("permission_mode");
            if let Some(function) = cleaned
                .get_mut("function")
                .and_then(serde_json::Value::as_object_mut)
                && let Some(arguments) = function
                    .get("arguments")
                    .and_then(serde_json::Value::as_str)
                && !serde_json::from_str::<serde_json::Value>(arguments)
                    .ok()
                    .is_some_and(|value| value.is_object())
            {
                function.insert(
                    "arguments".to_string(),
                    serde_json::Value::String("{}".to_string()),
                );
            }
            serde_json::Value::Object(cleaned)
        })
        .collect();
    serde_json::Value::Array(cleaned)
}

fn openai_message_content(message: &ChatMessage) -> serde_json::Value {
    if !matches!(message.role, ChatRole::User | ChatRole::Tool) || message.attachments.is_empty() {
        return serde_json::Value::String(message.content.clone());
    }
    let mut content = Vec::new();
    if !message.content.is_empty() {
        content.push(serde_json::json!({
            "type": "text",
            "text": message.content,
        }));
    }
    content.extend(message.attachments.iter().map(|attachment| {
        serde_json::json!({
            "type": "image_url",
            "image_url": {
                "url": openai_image_url(attachment),
            },
        })
    }));
    serde_json::Value::Array(content)
}

pub(crate) fn openai_image_url(attachment: &ImageAttachment) -> String {
    match &attachment.source {
        ImageSource::Base64 { data } => {
            format!("data:{};base64,{data}", attachment.media_type)
        }
        ImageSource::Url { url } => url.clone(),
        ImageSource::Local { path } => path.clone(),
    }
}

pub(crate) fn select_context_messages(messages: &[ChatMessage]) -> Vec<&ChatMessage> {
    // Walk only the active suffix, pairing each tool batch with its owner.
    let mut selected = Vec::with_capacity(messages.len().min(MAX_CONTEXT_MESSAGES));
    let mut bytes = 0;
    let mut end = messages.len();
    while end > 0 && selected.len() < MAX_CONTEXT_MESSAGES {
        let mut start = end - 1;
        while messages[start].role == ChatRole::Tool && start > 0 {
            start -= 1;
        }
        let owner = &messages[start];
        if owner.role == ChatRole::Tool {
            break;
        }
        let group = if owner.role == ChatRole::Assistant && owner.tool_calls.is_some() {
            &messages[start..end]
        } else {
            // Ignore orphaned tool replies, as required by the model protocol.
            std::slice::from_ref(owner)
        };
        if selected.len() + group.len() > MAX_CONTEXT_MESSAGES {
            break;
        }
        bytes += group.iter().map(context_message_bytes).sum::<usize>();
        if bytes > MAX_CONTEXT_MESSAGE_BYTES {
            break;
        }
        selected.extend(group.iter().rev());
        end = start;
    }
    if let Some(first_user) = selected
        .iter()
        .rposition(|message| message.role == ChatRole::User)
    {
        selected.truncate(first_user + 1);
    }
    selected.reverse();
    selected
}

/// Count escaped JSON bytes without materializing another copy of potentially
/// multi-megabyte tool arguments or response items.
pub(crate) fn json_bytes(value: &serde_json::Value) -> usize {
    struct Counter(usize);
    impl std::io::Write for Counter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0 += buf.len();
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut counter = Counter(0);
    serde_json::to_writer(&mut counter, value)
        .expect("writing JSON values to a byte counter cannot fail");
    counter.0
}

fn context_message_bytes(message: &ChatMessage) -> usize {
    message.content.len()
        + message
            .openai_response_items
            .iter()
            .map(json_bytes)
            .sum::<usize>()
        + message
            .attachments
            .iter()
            .map(|attachment| match &attachment.source {
                ImageSource::Base64 { data } => data.len(),
                ImageSource::Url { url } => url.len(),
                ImageSource::Local { path } => path.len(),
            })
            .sum::<usize>()
        + message
            .tool_call_id
            .as_ref()
            .map_or(0, |tool_call_id| tool_call_id.len())
        + message.tool_calls.as_ref().map_or(0, json_bytes)
}

#[derive(Debug, Deserialize)]
pub struct ChatCompletionResponse {
    pub choices: Vec<ChatCompletionChoice>,
    #[serde(default)]
    pub usage: Option<OpenAiUsage>,
}

#[derive(Debug, Deserialize)]
pub struct ChatCompletionChoice {
    pub message: ChatCompletionMessage,
    #[serde(default)]
    pub finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ChatCompletionMessage {
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub reasoning_content: Option<String>,
    /// Compatibility alias emitted by some OpenAI-compatible gateways.
    #[serde(default)]
    pub reasoning: Option<String>,
    #[serde(default)]
    pub refusal: Option<String>,
    #[serde(default)]
    pub tool_calls: Option<Vec<ToolCall>>,
}

#[derive(Debug, Deserialize)]
pub struct StreamChunk {
    #[serde(default)]
    pub choices: Vec<StreamChoice>,
    #[serde(default)]
    pub usage: Option<OpenAiUsage>,
}

#[derive(Debug, Deserialize)]
pub struct StreamChoice {
    pub delta: StreamDelta,
    #[serde(default)]
    pub finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct StreamDelta {
    pub content: Option<String>,
    #[serde(default)]
    pub reasoning_content: Option<String>,
    /// Compatibility alias emitted by some OpenAI-compatible gateways.
    #[serde(default)]
    pub reasoning: Option<String>,
    #[serde(default)]
    pub refusal: Option<String>,
    pub tool_calls: Option<Vec<StreamToolCallDelta>>,
}

#[derive(Debug, Deserialize)]
pub struct StreamToolCallDelta {
    pub index: usize,
    pub id: Option<String>,
    pub function: Option<StreamFunctionDelta>,
}

#[derive(Debug, Deserialize)]
pub struct StreamFunctionDelta {
    pub name: Option<String>,
    pub arguments: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct OpenAiUsage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub prompt_cache_miss_tokens: u64,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
}

impl<'de> Deserialize<'de> for OpenAiUsage {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        // Some OpenAI-compatible gateways mix Chat Completions names with
        // Responses API names in the same usage object. Deserializing aliases
        // directly makes Serde report a duplicate field, so normalize from a
        // generic object and tolerate duplicate JSON keys as well.
        let value = serde_json::Value::deserialize(deserializer)?;
        let fields = value
            .as_object()
            .ok_or_else(|| serde::de::Error::custom("usage must be a JSON object"))?;
        let number = |name: &str| {
            fields
                .get(name)
                .and_then(serde_json::Value::as_u64)
                .unwrap_or_default()
        };
        let detail = |name: &str| {
            ["prompt_tokens_details", "input_tokens_details"]
                .iter()
                .filter_map(|key| fields.get(*key)?.get(name)?.as_u64())
                .max()
        };
        let cache_read_tokens = [
            "prompt_cache_hit_tokens",
            "cache_hit_tokens",
            "cache_read_tokens",
            "cached_tokens",
        ]
        .iter()
        .filter_map(|name| fields.get(*name)?.as_u64())
        .chain(detail("cached_tokens"))
        .max();
        let cache_write_tokens = detail("cache_write_tokens").max(
            fields
                .get("cache_write_tokens")
                .and_then(serde_json::Value::as_u64),
        );

        Ok(Self {
            prompt_tokens: number("prompt_tokens").max(number("input_tokens")),
            completion_tokens: number("completion_tokens").max(number("output_tokens")),
            prompt_cache_miss_tokens: number("prompt_cache_miss_tokens"),
            cache_read_tokens,
            cache_write_tokens,
        })
    }
}

impl OpenAiUsage {
    pub fn normalized(&self) -> TokenUsage {
        let cached = self.cache_read_tokens.unwrap_or_default();
        let written = self.cache_write_tokens.unwrap_or_default();
        // Responses includes both cache hits and writes in input_tokens.
        let missed = if self.prompt_cache_miss_tokens > 0 {
            self.prompt_cache_miss_tokens
        } else {
            self.prompt_tokens.saturating_sub(cached)
        };
        let uncached = missed.saturating_sub(written);
        TokenUsage {
            input_tokens: uncached,
            uncached_input_tokens: uncached,
            total_prompt_tokens: self.prompt_tokens.max(missed.saturating_add(cached)),
            output_tokens: self.completion_tokens,
            cache_write_tokens: written,
            cache_read_tokens: cached,
            cache_hit_ratio: ratio(cached, missed),
            cache_read_unreported: self.cache_read_tokens.is_none(),
            cache_write_unreported: self.cache_write_tokens.is_none(),
        }
    }
}

fn ratio(hit: u64, uncached: u64) -> f64 {
    let denominator = hit.saturating_add(uncached);
    if denominator == 0 {
        0.0
    } else {
        hit as f64 / denominator as f64
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use serde_json::json;
    use uuid::Uuid;

    use super::*;
    use crate::domain::{Agent, ChatMessageStatus, ChatRole};

    #[test]
    fn reasoning_effort_maps_all_supported_levels() {
        assert_eq!(thinking_effort_str(ThinkingLevel::Off), None);
        assert_eq!(thinking_effort_str(ThinkingLevel::Low), Some("low"));
        assert_eq!(thinking_effort_str(ThinkingLevel::Medium), Some("medium"));
        assert_eq!(thinking_effort_str(ThinkingLevel::High), Some("high"));
        assert_eq!(thinking_effort_str(ThinkingLevel::XHigh), Some("xhigh"));
        assert_eq!(thinking_effort_str(ThinkingLevel::Max), Some("max"));
    }

    #[test]
    fn deepseek_cache_usage_normalizes_hit_and_miss_tokens() {
        let usage: OpenAiUsage = serde_json::from_value(serde_json::json!({
            "prompt_tokens": 1800,
            "completion_tokens": 20,
            "prompt_cache_hit_tokens": 1200,
            "prompt_cache_miss_tokens": 600
        }))
        .unwrap();
        let normalized = usage.normalized();
        assert_eq!(normalized.input_tokens, 600);
        assert_eq!(normalized.cache_read_tokens, 1200);
        assert_eq!(normalized.total_prompt_tokens, 1800);
        assert!((normalized.cache_hit_ratio - (2.0 / 3.0)).abs() < f64::EPSILON);
    }

    #[test]
    fn usage_accepts_chat_and_responses_field_names_together() {
        let usage: OpenAiUsage = serde_json::from_str(
            r#"{
                "prompt_tokens": 1800,
                "input_tokens": 1800,
                "completion_tokens": 20,
                "output_tokens": 20,
                "prompt_tokens_details": {"cached_tokens": 1100},
                "input_tokens_details": {"cached_tokens": 1200},
                "prompt_cache_hit_tokens": 1200,
                "cache_hit_tokens": 1200
            }"#,
        )
        .unwrap();

        let normalized = usage.normalized();
        assert_eq!(normalized.input_tokens, 600);
        assert_eq!(normalized.output_tokens, 20);
        assert_eq!(normalized.cache_read_tokens, 1200);
        assert_eq!(normalized.total_prompt_tokens, 1800);
    }

    #[test]
    fn responses_cache_writes_are_not_counted_twice() {
        let usage: OpenAiUsage = serde_json::from_value(json!({
            "input_tokens": 7200, "output_tokens": 44,
            "input_tokens_details": {"cached_tokens": 4096, "cache_write_tokens": 2048}
        }))
        .unwrap();
        let tokens = usage.normalized();
        assert_eq!(tokens.input_tokens, 1056);
        assert_eq!(tokens.cache_read_tokens, 4096);
        assert_eq!(tokens.cache_write_tokens, 2048);
        assert_eq!(tokens.total_prompt_tokens, 7200);
        assert_eq!(tokens.total_tokens(), 7244);
        assert_eq!(tokens.cache_hit_ratio, 4096.0 / 7200.0);
    }

    #[test]
    fn usage_accepts_repeated_json_keys() {
        let usage: OpenAiUsage = serde_json::from_str(
            r#"{"prompt_tokens":1700,"prompt_tokens":1800,"completion_tokens":20}"#,
        )
        .unwrap();

        let normalized = usage.normalized();
        assert_eq!(normalized.input_tokens, 1800);
        assert_eq!(normalized.output_tokens, 20);
    }

    fn message(role: ChatRole, content: impl Into<String>) -> ChatMessage {
        ChatMessage {
            id: Uuid::new_v4(),
            agent_id: Uuid::new_v4(),
            conversation_id: Uuid::new_v4(),
            role,
            content: content.into(),
            reasoning_content: None,
            openai_response_items: Vec::new(),
            status: ChatMessageStatus::Done,
            created_at: Utc::now(),
            tool_calls: None,
            tool_call_id: None,
            attachments: Vec::new(),
            usage: None,
            shortcut_actions: Vec::new(),
            system_event: None,
        }
    }

    #[test]
    fn long_tool_loops_keep_the_initial_user_message() {
        let mut history = vec![message(ChatRole::User, "goal")];
        for i in 0..120 {
            let mut assistant = message(ChatRole::Assistant, "");
            assistant.tool_calls = Some(json!([{"id":i.to_string()}]));
            let mut tool = message(ChatRole::Tool, "done");
            tool.tool_call_id = Some(i.to_string());
            history.extend([assistant, tool]);
        }
        let selected = select_context_messages(&history);
        assert_eq!(selected.len(), history.len());
        assert_eq!(selected.first().unwrap().content, "goal");
    }

    #[test]
    fn context_skips_orphans_and_does_not_split_a_group_at_the_count_limit() {
        let mut owner = message(ChatRole::Assistant, "");
        owner.tool_calls = Some(json!([{"id":"1"}]));
        let mut messages = vec![owner, message(ChatRole::Tool, "answer")];
        messages.extend((0..MAX_CONTEXT_MESSAGES - 1).map(|_| message(ChatRole::User, "newer")));
        messages.push(message(ChatRole::Tool, "orphan"));
        let selected = select_context_messages(&messages);
        assert_eq!(selected.len(), MAX_CONTEXT_MESSAGES - 1);
        assert_eq!(selected[0].id, messages[2].id);
        let escaped = json!({"键":["\n", "\"", "\\"]});
        assert_eq!(json_bytes(&escaped), escaped.to_string().len());
    }

    #[test]
    fn context_budget_counts_tool_calls_and_keeps_valid_start() {
        let user = message(ChatRole::User, "old request");
        let mut assistant = message(ChatRole::Assistant, "");
        assistant.tool_calls = Some(json!([{
            "id": "call-1",
            "type": "function",
            "function": {
                "name": "run",
                "arguments": "x".repeat(MAX_CONTEXT_MESSAGE_BYTES)
            }
        }]));
        let mut tool = message(ChatRole::Tool, "ok");
        tool.tool_call_id = Some("call-1".to_string());
        let latest = message(ChatRole::User, "latest request");

        let messages = vec![user.clone(), assistant, tool, latest.clone()];
        let selected = select_context_messages(&messages);

        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].id, latest.id);
    }

    #[test]
    fn context_selection_keeps_assistant_tool_group_together() {
        let user = message(ChatRole::User, "run it");
        let mut assistant = message(ChatRole::Assistant, "");
        assistant.tool_calls = Some(json!([{
            "id": "call-1",
            "type": "function",
            "function": {"name": "run", "arguments": "{}"}
        }]));
        let mut tool = message(ChatRole::Tool, "ok");
        tool.tool_call_id = Some("call-1".to_string());

        let messages = vec![user.clone(), assistant.clone(), tool.clone()];
        let selected = select_context_messages(&messages);

        assert_eq!(selected.len(), 3);
        assert_eq!(selected[0].id, user.id);
        assert_eq!(selected[1].id, assistant.id);
        assert_eq!(selected[2].id, tool.id);
    }

    #[test]
    fn strips_permission_mode_from_tool_calls_sent_to_model() {
        let user = message(ChatRole::User, "run it");
        let mut assistant = message(ChatRole::Assistant, "");
        assistant.tool_calls = Some(json!([{
            "id": "call-1",
            "type": "function",
            "permission_mode": "request_approval",
            "function": {"name": "execute_terminal", "arguments": "{}"}
        }]));
        let mut tool = message(ChatRole::Tool, "ok");
        tool.tool_call_id = Some("call-1".to_string());
        let agent = Agent {
            id: Uuid::new_v4(),
            name: "a".into(),
            description: "d".into(),
            model_provider_id: Uuid::new_v4(),
            model_id: "m".into(),
            is_builtin: false,
            avatar_icon: "bot".into(),
            avatar_color: "#000".into(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        let request = build_chat_request(
            &agent,
            &[user, assistant, tool],
            false,
            "system",
            None,
            None,
        );
        let tool_calls = request.messages[2].tool_calls.as_ref().unwrap();
        assert!(tool_calls[0].get("permission_mode").is_none());
        assert_eq!(tool_calls[0]["id"], "call-1");
        assert_eq!(tool_calls[0]["function"]["name"], "execute_terminal");
    }

    #[test]
    fn normalizes_invalid_tool_arguments_in_openai_history() {
        let user = message(ChatRole::User, "run it");
        let mut assistant = message(ChatRole::Assistant, "");
        assistant.tool_calls = Some(json!([{
            "id": "call-1",
            "type": "function",
            "function": {"name": "run", "arguments": "{command:"}
        }]));
        let mut tool = message(ChatRole::Tool, "invalid arguments");
        tool.tool_call_id = Some("call-1".to_string());
        let agent = Agent {
            id: Uuid::new_v4(),
            name: "a".into(),
            description: "d".into(),
            model_provider_id: Uuid::new_v4(),
            model_id: "m".into(),
            is_builtin: false,
            avatar_icon: "bot".into(),
            avatar_color: "#000".into(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };

        let request = build_chat_request(
            &agent,
            &[user, assistant, tool],
            false,
            "system",
            None,
            None,
        );
        assert_eq!(
            request.messages[2].tool_calls.as_ref().unwrap()[0]["function"]["arguments"],
            "{}"
        );
    }

    #[test]
    fn strip_tool_call_ui_fields_preserves_core_shape() {
        let cleaned = strip_tool_call_ui_fields(&json!([{
            "id": "c",
            "type": "function",
            "permission_mode": "full_access",
            "function": {"name": "web_search", "arguments": "{\"query\":\"x\"}"}
        }]));
        assert_eq!(
            cleaned,
            json!([{
                "id": "c",
                "type": "function",
                "function": {"name": "web_search", "arguments": "{\"query\":\"x\"}"}
            }])
        );
    }
}
