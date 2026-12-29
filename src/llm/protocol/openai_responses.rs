use std::collections::HashSet;

use reqwest::RequestBuilder;
use serde_json::{Map, Value, json};

use crate::{
    domain::{Agent, ChatMessage, ChatRole, ModelProvider, ThinkingLevel},
    error::{AppError, AppResult},
    llm::{
        cache::{
            PromptCacheMode, apply_openai_fields, apply_responses_prompt_cache_breakpoints,
            build_context, effective_capabilities, gpt_version,
        },
        http::StreamLineParser,
        protocol::common::{
            ProtocolAdapter, SseData, bearer_get, bearer_post, default_models, merge_extra_body,
            message_tool_calls, parse_sse_data_line, validate_tool_calls,
        },
        types::{
            ChatCompletionOutput, StreamEvent, ToolCall, ToolCallFunction, ToolDefinition,
            openai_image_url, select_context_messages, thinking_effort_str,
        },
    },
};

#[derive(Clone, Copy)]
pub(crate) struct OpenAiResponsesAdapter;

impl ProtocolAdapter for OpenAiResponsesAdapter {
    fn completion_url(&self, provider: &ModelProvider, _agent: &Agent, _stream: bool) -> String {
        format!("{}/responses", provider.base_url.trim_end_matches('/'))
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
        build_openai_responses_request(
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
        let request = bearer_post(http, url, api_key, body);
        // Match Codex's ChatGPT cache affinity across HTTP requests, including
        // retries and tool turns. Never use the pooled connection as identity.
        if provider.provider_type == crate::domain::ProviderType::ChatGptSubscription
            && let Some(key) = body.get("prompt_cache_key").and_then(Value::as_str)
        {
            return request.header("session-id", key);
        }
        request
    }

    fn authenticated_get(
        &self,
        http: &reqwest::Client,
        url: &str,
        api_key: &str,
    ) -> RequestBuilder {
        bearer_get(http, url, api_key)
    }

    fn parse_response(&self, value: &Value) -> AppResult<ChatCompletionOutput> {
        parse_openai_responses_output(value)
    }

    fn stream_parser(&self) -> Box<dyn StreamLineParser> {
        Box::new(OpenAiResponsesStreamParser::new())
    }

    fn append_models(&self, value: &Value, models: &mut Vec<String>) {
        default_models(value, models);
    }
}

#[allow(clippy::too_many_arguments)]
fn build_openai_responses_request(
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
        "openai_responses",
        system_prompt,
        tools.as_deref(),
    );
    let subscription = provider.provider_type == crate::domain::ProviderType::ChatGptSubscription;
    let capabilities = effective_capabilities(provider);
    let cache_enabled = !matches!(provider.prompt_cache.mode, PromptCacheMode::Disabled)
        && capabilities.automatic_prefix_cache
        && (!matches!(provider.prompt_cache.mode, PromptCacheMode::Explicit)
            || capabilities.explicit_breakpoints);
    // GPT-6.2+ appends top-level instructions after the cacheable input.
    // Send the agent guidance exactly once, before the growing history.
    let cache_instructions = subscription
        && cache_enabled
        && !system_prompt.is_empty()
        && gpt_version(&agent.model_id).is_some_and(|version| version >= (6, 2));
    let mut input = Vec::new();
    if cache_instructions {
        input.push(json!({
            "type": "message",
            "role": "developer",
            "content": [{"type": "input_text", "text": system_prompt}],
        }));
    }
    for message in select_context_messages(messages) {
        match message.role {
            ChatRole::User => {
                let mut content = Vec::new();
                if !message.content.is_empty() || message.attachments.is_empty() {
                    content.push(json!({
                        "type": "input_text",
                        "text": message.content,
                    }));
                }
                content.extend(message.attachments.iter().map(|attachment| {
                    json!({
                        "type": "input_image",
                        "image_url": openai_image_url(attachment),
                    })
                }));
                input.push(json!({
                    "type": "message",
                    "role": "user",
                    "content": content,
                }));
            }
            ChatRole::Assistant => {
                let replayed = message
                    .openai_response_items
                    .iter()
                    .filter_map(responses_replay_item)
                    .collect::<Vec<_>>();
                let has_message = replayed
                    .iter()
                    .any(|item| item["type"].as_str() == Some("message"));
                let has_function_calls = replayed
                    .iter()
                    .any(|item| item["type"].as_str() == Some("function_call"));
                input.extend(replayed);
                if !has_message && !message.content.is_empty() {
                    input.push(json!({
                        "type": "message",
                        "role": "assistant",
                        "content": [{
                            "type": "output_text",
                            "text": message.content,
                        }],
                    }));
                }
                if !has_function_calls {
                    for call in message_tool_calls(message)? {
                        input.push(json!({
                            "type": "function_call",
                            "call_id": call.id,
                            "name": call.function.name,
                            "arguments": call.function.arguments,
                        }));
                    }
                }
            }
            ChatRole::Tool => {
                let call_id = message.tool_call_id.as_deref().ok_or_else(|| {
                    AppError::Llm("stored tool message is missing tool_call_id".to_string())
                })?;
                let output = if message.attachments.is_empty() {
                    json!(message.content)
                } else {
                    let mut content = Vec::with_capacity(message.attachments.len() + 1);
                    if !message.content.is_empty() {
                        content.push(json!({"type": "input_text", "text": message.content}));
                    }
                    content.extend(message.attachments.iter().map(|attachment| {
                        json!({
                            "type": "input_image",
                            "image_url": openai_image_url(attachment),
                            "detail": "original"
                        })
                    }));
                    Value::Array(content)
                };
                input.push(json!({
                    "type": "function_call_output",
                    "call_id": call_id,
                    "output": output,
                }));
            }
        }
    }

    // GPT-5.6+ no longer falls back to the longest common unmarked prefix.
    // Mark stable user content so multi-turn agent loops can still hit cache.
    if cache_enabled && context.explicit_breakpoints {
        apply_responses_prompt_cache_breakpoints(&mut input);
    }
    let replays_reasoning = input.iter().any(|item| {
        item["type"] == "reasoning"
            && item["encrypted_content"]
                .as_str()
                .is_some_and(|content| !content.is_empty())
    });
    let mut body = Map::new();
    let prompt_cache_key = cache_enabled.then(|| {
        if provider.prompt_cache.use_stable_key && capabilities.stable_cache_key {
            context
                .cache_key
                .clone()
                .unwrap_or_else(|| agent.id.to_string())
        } else {
            messages
                .last()
                .map(|message| message.conversation_id.to_string())
                .unwrap_or_else(|| agent.id.to_string())
        }
    });
    body.insert("model".to_string(), json!(agent.model_id));
    if !cache_instructions {
        body.insert("instructions".to_string(), json!(system_prompt));
    }
    body.insert("input".to_string(), Value::Array(input));
    body.insert("stream".to_string(), Value::Bool(stream));
    let effort = thinking_level.and_then(thinking_effort_str);
    if effort.is_some() || replays_reasoning {
        let mut reasoning = Map::new();
        if let Some(effort) = effort {
            reasoning.insert("effort".to_string(), json!(effort));
            reasoning.insert("summary".to_string(), Value::String("auto".to_string()));
        }
        if replays_reasoning {
            reasoning.insert(
                "context".to_string(),
                Value::String("all_turns".to_string()),
            );
        }
        body.insert("reasoning".to_string(), Value::Object(reasoning));
    }
    if let Some(tools) = tools.filter(|tools| !tools.is_empty()) {
        body.insert(
            "tools".to_string(),
            Value::Array(
                tools
                    .into_iter()
                    .map(|tool| {
                        json!({
                            "type": "function",
                            "name": tool.function.name,
                            "description": tool.function.description,
                            "parameters": tool.function.parameters,
                        })
                    })
                    .collect(),
            ),
        );
    }
    apply_openai_fields(&mut body, provider, &context);
    // The app conversation is the session and reuses this key for
    // every turn, independent of optional provider cache settings.
    body.insert(
        "include".to_string(),
        json!(["reasoning.encrypted_content"]),
    );
    if let Some(prompt_cache_key) = prompt_cache_key {
        body.insert("prompt_cache_key".to_string(), json!(prompt_cache_key));
    }
    body.insert("store".to_string(), Value::Bool(false));
    body.insert("tool_choice".to_string(), Value::String("auto".to_string()));
    body.insert("parallel_tool_calls".to_string(), Value::Bool(true));
    if subscription {
        // The plan endpoint supports a subset of Responses. In particular,
        // compaction and arbitrary provider overrides cannot add output limits.
        body.insert("stream".into(), Value::Bool(true));
        body.remove("prompt_cache_retention");
        body.remove("prompt_cache_options");
        if let Some(tools) = body.remove("tools") {
            body.insert(
                "tools".into(),
                json!([{
                    "type":"namespace", "name":"weiagent",
                    "description":"Local WeiAgent tools", "tools": tools
                }]),
            );
        }
        return Ok(Value::Object(body));
    }
    merge_extra_body(
        body,
        extra_body,
        &[
            "model",
            "instructions",
            "input",
            "stream",
            "tools",
            "reasoning",
            "include",
            "prompt_cache_key",
            "prompt_cache_retention",
            "prompt_cache_options",
            "store",
            "tool_choice",
            "parallel_tool_calls",
        ],
    )
}


fn responses_replay_item(item: &Value) -> Option<Value> {
    match item["type"].as_str() {
        Some("reasoning")
            if item["encrypted_content"]
                .as_str()
                .is_some_and(|content| !content.is_empty()) =>
        {
            Some(item.clone())
        }
        Some("message") if item["content"].is_array() => Some(item.clone()),
        Some("function_call")
            if item["call_id"].as_str().is_some_and(|id| !id.is_empty())
                && item["name"].as_str().is_some_and(|name| !name.is_empty()) =>
        {
            Some(item.clone())
        }
        _ => None,
    }
}

fn parse_openai_responses_output(value: &Value) -> AppResult<ChatCompletionOutput> {
    validate_openai_responses_status(value)?;

    let mut content = String::new();
    let mut reasoning_content = String::new();
    let mut openai_response_items = Vec::new();
    let mut tool_calls = Vec::new();
    for item in value["output"].as_array().into_iter().flatten() {
        match item["type"].as_str() {
            Some("message") => {
                let mut has_text = false;
                for block in item["content"].as_array().into_iter().flatten() {
                    if block["type"] == "output_text"
                        && let Some(text) = block["text"].as_str()
                    {
                        has_text = true;
                        content.push_str(text);
                    }
                    if block["type"] == "refusal"
                        && let Some(refusal) = block["refusal"]
                            .as_str()
                            .filter(|refusal| !refusal.trim().is_empty())
                    {
                        return Err(AppError::Llm(format!(
                            "OpenAI refused the request: {}",
                            refusal.trim()
                        )));
                    }
                }
                if has_text {
                    openai_response_items.push(item.clone());
                }
            }
            Some("function_call") => {
                tool_calls.push(ToolCall {
                    id: item["call_id"]
                        .as_str()
                        .or_else(|| item["id"].as_str())
                        .unwrap_or_default()
                        .to_string(),
                    kind: "function".to_string(),
                    function: ToolCallFunction {
                        name: item["name"].as_str().unwrap_or_default().to_string(),
                        arguments: item["arguments"].as_str().unwrap_or("{}").to_string(),
                    },
                });
                openai_response_items.push(item.clone());
            }
            Some("reasoning") => {
                for summary in item["summary"].as_array().into_iter().flatten() {
                    if let Some(text) = summary["text"].as_str() {
                        reasoning_content.push_str(text);
                    }
                }
                if item["encrypted_content"]
                    .as_str()
                    .is_some_and(|content| !content.is_empty())
                {
                    openai_response_items.push(item.clone());
                }
            }
            _ => {}
        }
    }
    if content.is_empty()
        && let Some(output_text) = value["output_text"].as_str()
    {
        content.push_str(output_text);
    }
    let usage = serde_json::from_value::<crate::llm::types::OpenAiUsage>(value["usage"].clone())
        .map(|usage| usage.normalized())
        .unwrap_or_default();
    validate_tool_calls(tool_calls).map(|tool_calls| ChatCompletionOutput {
        content,
        reasoning_content,
        openai_response_items,
        tool_calls,
        usage,
    })
}

fn validate_openai_responses_status(value: &Value) -> AppResult<()> {
    match value["status"].as_str() {
        None | Some("completed") => Ok(()),
        Some("failed") => {
            let message = value["error"]["message"]
                .as_str()
                .unwrap_or("OpenAI Responses request failed");
            Err(AppError::Llm(message.to_string()))
        }
        Some("incomplete") => {
            let reason = value["incomplete_details"]["reason"]
                .as_str()
                .unwrap_or("unknown reason");
            Err(AppError::Llm(format!(
                "OpenAI Responses request was incomplete: {reason}"
            )))
        }
        Some(status) => Err(AppError::Llm(format!(
            "OpenAI Responses returned unsupported status {status}"
        ))),
    }
}

fn responses_stream_error(event_type: &str, value: &Value) -> AppError {
    let response = &value["response"];
    if event_type == "response.incomplete" {
        let reason = response["incomplete_details"]["reason"]
            .as_str()
            .unwrap_or("unknown reason");
        return AppError::Llm(format!(
            "OpenAI Responses request was incomplete: {reason}"
        ));
    }
    let error = response.get("error").unwrap_or(&value["error"]);
    let message = error["message"]
        .as_str()
        .or_else(|| value["message"].as_str())
        .unwrap_or("OpenAI Responses stream failed");
    let code = error["code"]
        .as_str()
        .or_else(|| value["code"].as_str())
        .filter(|code| !code.trim().is_empty());
    if matches!(
        code,
        Some(
            "subscription_sharing_usage_limit_exceeded" | "subscription_sharing_usage_unavailable"
        )
    ) {
        return AppError::Llm(format!(
            "ChatGPT plan usage unavailable. Manage usage at https://chatgpt.com/settings/usage — {message}"
        ));
    }
    AppError::Llm(code.map_or_else(
        || message.to_string(),
        |code| format!("{message} (code: {code})"),
    ))
}

// Non-streaming callers (titles, model tests and compaction) still use SSE.
// Only the terminal success event contains the authoritative response.
pub(super) fn completed_response(body: &str) -> AppResult<Value> {
    for line in body.lines() {
        if let SseData::Json(mut event) = parse_sse_data_line(line)? {
            match event["type"].as_str() {
                Some("response.completed") => return Ok(event["response"].take()),
                Some(kind @ ("response.failed" | "response.incomplete" | "error")) => {
                    return Err(responses_stream_error(kind, &event));
                }
                _ => {}
            }
        }
    }
    Err(AppError::Llm(
        "ChatGPT stream ended without response.completed".into(),
    ))
}

pub(super) fn subscription_parser() -> Box<dyn StreamLineParser> {
    Box::new(OpenAiResponsesStreamParser {
        strict: true,
        ..OpenAiResponsesStreamParser::new()
    })
}

struct OpenAiResponsesStreamParser {
    strict: bool,
    saw_tool_calls: bool,
    finished: bool,
    started_calls: HashSet<usize>,
    calls_with_arg_deltas: HashSet<usize>,
}

impl OpenAiResponsesStreamParser {
    fn new() -> Self {
        Self {
            strict: false,
            saw_tool_calls: false,
            finished: false,
            started_calls: HashSet::new(),
            calls_with_arg_deltas: HashSet::new(),
        }
    }

    fn parse_event(&mut self, value: &Value) -> Vec<AppResult<StreamEvent>> {
        match value["type"].as_str() {
            Some("response.output_text.delta") => value["delta"]
                .as_str()
                .filter(|delta| !delta.is_empty())
                .map(|delta| vec![Ok(StreamEvent::TextDelta(delta.to_string()))])
                .unwrap_or_default(),
            Some("response.reasoning_summary_text.delta" | "response.reasoning_text.delta") => {
                value["delta"]
                    .as_str()
                    .filter(|delta| !delta.is_empty())
                    .map(|delta| vec![Ok(StreamEvent::ReasoningDelta(delta.to_string()))])
                    .unwrap_or_default()
            }
            Some("response.output_item.added") => self.function_item(value, false),
            Some("response.output_item.done") => {
                let item = &value["item"];
                match item["type"].as_str() {
                    Some("reasoning")
                        if item["encrypted_content"]
                            .as_str()
                            .is_some_and(|content| !content.is_empty()) =>
                    {
                        vec![Ok(StreamEvent::OpenAiResponseItem(item.clone()))]
                    }
                    Some("message") => {
                        if let Some(refusal) = item["content"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .find_map(|block| {
                                (block["type"] == "refusal")
                                    .then(|| block["refusal"].as_str())
                                    .flatten()
                            })
                            .filter(|refusal| !refusal.trim().is_empty())
                        {
                            return vec![Err(AppError::Llm(format!(
                                "OpenAI refused the request: {}",
                                refusal.trim()
                            )))];
                        }
                        vec![Ok(StreamEvent::OpenAiResponseItem(item.clone()))]
                    }
                    Some("function_call") => {
                        let mut events = vec![Ok(StreamEvent::OpenAiResponseItem(item.clone()))];
                        events.extend(self.function_item(value, true));
                        events
                    }
                    _ => Vec::new(),
                }
            }
            Some("response.refusal.delta") => {
                let refusal = value["delta"]
                    .as_str()
                    .filter(|refusal| !refusal.trim().is_empty())
                    .unwrap_or("the model declined the request");
                vec![Err(AppError::Llm(format!(
                    "OpenAI refused the request: {}",
                    refusal.trim()
                )))]
            }
            Some("response.function_call_arguments.delta") => {
                let index = value["output_index"].as_u64().unwrap_or(0) as usize;
                let Some(arguments) = value["delta"].as_str().filter(|value| !value.is_empty())
                else {
                    return Vec::new();
                };
                self.saw_tool_calls = true;
                self.calls_with_arg_deltas.insert(index);
                vec![Ok(StreamEvent::ToolCallArgsDelta {
                    index,
                    arguments: arguments.to_string(),
                })]
            }
            Some("response.completed") => {
                let mut events = Vec::new();
                let usage_value = value
                    .get("response")
                    .and_then(|response| response.get("usage"))
                    .or_else(|| value.get("usage"));
                if let Some(usage_value) = usage_value
                    && let Ok(usage) = serde_json::from_value::<crate::llm::types::OpenAiUsage>(
                        usage_value.clone(),
                    )
                {
                    events.push(Ok(StreamEvent::Usage(usage.normalized())));
                }
                events.extend(self.finish());
                events
            }
            Some(event_type @ ("response.failed" | "response.incomplete" | "error")) => {
                vec![Err(responses_stream_error(event_type, value))]
            }
            _ => Vec::new(),
        }
    }

    fn function_item(
        &mut self,
        value: &Value,
        include_arguments_if_missing: bool,
    ) -> Vec<AppResult<StreamEvent>> {
        let item = &value["item"];
        if item["type"] != "function_call" {
            return Vec::new();
        }
        let index = value["output_index"].as_u64().unwrap_or(0) as usize;
        let mut events = Vec::new();
        self.saw_tool_calls = true;
        if self.started_calls.insert(index) {
            events.push(Ok(StreamEvent::ToolCallStart {
                index,
                id: item["call_id"]
                    .as_str()
                    .or_else(|| item["id"].as_str())
                    .unwrap_or_default()
                    .to_string(),
                name: item["name"].as_str().unwrap_or_default().to_string(),
            }));
        }
        if include_arguments_if_missing
            && !self.calls_with_arg_deltas.contains(&index)
            && let Some(arguments) = item["arguments"].as_str().filter(|value| !value.is_empty())
        {
            events.push(Ok(StreamEvent::ToolCallArgsDelta {
                index,
                arguments: arguments.to_string(),
            }));
        }
        events
    }

    fn finish(&mut self) -> Vec<AppResult<StreamEvent>> {
        if self.finished {
            return Vec::new();
        }
        self.finished = true;
        vec![Ok(if self.saw_tool_calls {
            StreamEvent::FinishedWithToolCalls
        } else {
            StreamEvent::Finished
        })]
    }
}

impl StreamLineParser for OpenAiResponsesStreamParser {
    fn end_of_stream(&self) -> AppResult<()> {
        if self.strict && !self.finished {
            return Err(AppError::Llm(
                "ChatGPT stream ended without response.completed".into(),
            ));
        }
        Ok(())
    }

    fn parse_line(&mut self, line: &str) -> Vec<AppResult<StreamEvent>> {
        match parse_sse_data_line(line) {
            Ok(SseData::Skip) => Vec::new(),
            Ok(SseData::Done) if self.strict => Vec::new(),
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
                role: ChatRole::User,
                content: "run it".to_string(),
                reasoning_content: None,
                openai_response_items: Vec::new(),
                status: ChatMessageStatus::Done,
                created_at: now,
                tool_calls: None,
                tool_call_id: None,
                attachments: vec![crate::domain::ImageAttachment {
                    id: "image-1".to_string(),
                    name: "sample.png".to_string(),
                    media_type: "image/png".to_string(),
                    is_mask: false,
                    source: crate::domain::ImageSource::Url {
                        url: "https://example.test/sample.png".to_string(),
                    },
                }],
                usage: None,
                shortcut_actions: Vec::new(),
                system_event: None,
            },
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
            provider_type: crate::domain::ProviderType::OpenAiResponses,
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
    fn subscription_namespaces_local_tools_and_requires_completed_sse() {
        let (agent, messages) = fixture();
        let mut provider = test_provider();
        provider.provider_type = crate::domain::ProviderType::ChatGptSubscription;
        let tool = serde_json::from_value(json!({
            "type":"function","function":{"name":"local","description":"Local test","parameters":{"type":"object"}}
        })).unwrap();
        let body = build_openai_responses_request(
            &agent,
            &provider,
            &messages,
            false,
            "hello",
            &json!({"temperature":1,"max_output_tokens":128}),
            Some(vec![tool]),
            None,
        )
        .unwrap();
        assert_eq!(body["stream"], true);
        assert_eq!(body["store"], false);
        assert_eq!(body["tools"][0]["type"], "namespace");
        assert_eq!(body["tools"][0]["tools"][0]["name"], "local");
        assert!(body.get("temperature").is_none() && body.get("max_output_tokens").is_none());
        let mut parser = subscription_parser();
        assert!(parser.parse_line("data: [DONE]").is_empty());
        assert!(parser.end_of_stream().is_err());
        let event = r#"data: {"type":"response.completed","response":{"output_text":"hello"}}"#;
        assert!(parser.parse_line(event).first().unwrap().is_ok());
        assert!(parser.end_of_stream().is_ok());
        assert_eq!(completed_response(event).unwrap()["output_text"], "hello");
        assert!(completed_response("data: [DONE]").is_err());
        let failed = r#"data: {"type":"response.failed","response":{"error":{"code":"subscription_sharing_usage_limit_exceeded"}}}"#;
        assert!(
            completed_response(failed)
                .unwrap_err()
                .to_string()
                .contains("settings/usage")
        );
    }

    #[test]
    fn subscription_reports_the_same_cache_usage_for_stream_and_complete() {
        let event = r#"data: {"type":"response.completed","response":{"output_text":"ok","usage":{"input_tokens":7826,"output_tokens":12,"input_tokens_details":{"cached_tokens":7296,"cache_write_tokens":512}}}}"#;
        let payload = completed_response(event).unwrap();
        let completed = crate::storage::llm_logs::metrics_from_payloads(&[payload]);
        let events = subscription_parser().parse_line(event);
        let Ok(StreamEvent::Usage(usage)) = &events[0] else {
            panic!("missing usage in completed SSE");
        };
        let stream = crate::llm::http::stream_metrics(std::time::Instant::now(), None, Some(usage));
        for metrics in [completed, stream] {
            assert_eq!(metrics.cache_read_tokens, Some(7296));
            assert_eq!(metrics.cache_write_tokens, Some(512));
            assert_eq!(metrics.input_tokens, Some(18));
            assert_eq!(metrics.output_tokens, Some(12));
        }
    }

    #[test]
    fn subscription_preserves_agent_guidance_and_plan_history_as_a_prefix() {
        let (mut agent, mut messages) = fixture();
        let mut provider = test_provider();
        let guidance = "Use task_planning to create a plan and keep the returned planning_id.";
        messages[1].openai_response_items = vec![json!({
            "type":"function_call", "namespace":"weiagent", "name":"task_planning",
            "arguments":"{}", "call_id":"call-1"
        })];
        messages[2].content = r#"{"planning_id":"plan-1"}"#.into();
        let build = |agent: &Agent, provider: &ModelProvider, history: &[ChatMessage]| {
            let plan_tool = serde_json::from_value(json!({
                "type":"function", "function":{"name":"task_planning",
                "description":"Manage a plan","parameters":{"type":"object"}}
            }))
            .unwrap();
            build_openai_responses_request(
                agent,
                provider,
                history,
                true,
                guidance,
                &Value::Null,
                Some(vec![plan_tool]),
                None,
            )
            .unwrap()
        };
        agent.model_id = "gpt-6.2-sol".into();
        let api = build(&agent, &provider, &messages);
        assert_eq!(api["instructions"], guidance);
        assert_eq!(api["input"][0]["role"], "user");
        provider.provider_type = crate::domain::ProviderType::ChatGptSubscription;
        for model in ["gpt-6.2-sol", "gpt-6.3-astra"] {
            agent.model_id = model.into();
            let first = build(&agent, &provider, &messages[..1]);
            let next = build(&agent, &provider, &messages);
            assert!(next.get("instructions").is_none());
            assert_eq!(next["input"][0]["role"], "developer");
            assert_eq!(next["input"][0]["content"][0]["text"], guidance);
            assert_eq!(next["input"][1]["role"], "user");
            assert_eq!(next["input"][2]["name"], "task_planning");
            assert_eq!(next["input"][3]["output"], messages[2].content);
            assert!(
                next["input"]
                    .as_array()
                    .unwrap()
                    .starts_with(first["input"].as_array().unwrap())
            );
            assert_eq!(next["tools"], first["tools"]);
            assert_eq!(next["prompt_cache_key"], first["prompt_cache_key"]);
        }
        provider.prompt_cache.mode = PromptCacheMode::Disabled;
        assert_eq!(
            build(&agent, &provider, &messages)["instructions"],
            guidance
        );
        provider.prompt_cache.mode = PromptCacheMode::Automatic;
        agent.model_id = "gpt-6-luna".into();
        assert_eq!(
            build(&agent, &provider, &messages)["instructions"],
            guidance
        );
    }

    #[test]
    fn subscription_cache_affinity_follows_the_conversation_across_tool_turns() {
        let (mut agent, mut messages) = fixture();
        agent.model_id = "gpt-6-luna".into();
        let mut provider = test_provider();
        provider.provider_type = crate::domain::ProviderType::ChatGptSubscription;
        let http = reqwest::Client::new();
        let build = |provider: &ModelProvider, history: &[ChatMessage], stream| {
            let body = build_openai_responses_request(
                &agent,
                provider,
                history,
                stream,
                "same",
                &Value::Null,
                None,
                Some(ThinkingLevel::High),
            )
            .unwrap();
            let request = OpenAiResponsesAdapter
                .authenticated_post(
                    &http,
                    "https://example.invalid/responses",
                    "",
                    &body,
                    provider,
                )
                .build()
                .unwrap();
            let session = request
                .headers()
                .get("session-id")
                .map(|value| value.to_str().unwrap().to_owned());
            (body, session)
        };
        let id = messages[0].conversation_id.to_string();
        for stream in [false, true] {
            for history in [&messages[..1], &messages[..]] {
                let (body, session) = build(&provider, history, stream);
                assert_eq!(body["prompt_cache_key"], id);
                assert_eq!(session.as_deref(), Some(id.as_str()));
                assert!(body.get("prompt_cache_retention").is_none());
            }
        }
        let other = Uuid::new_v4();
        for message in &mut messages {
            message.conversation_id = other;
        }
        assert_eq!(build(&provider, &messages, true).1, Some(other.to_string()));
        let (api, session) = build(&test_provider(), &messages, true);
        assert_eq!(api["prompt_cache_key"], other.to_string());
        assert!(session.is_none());
        provider.prompt_cache.mode = PromptCacheMode::Disabled;
        let (disabled, session) = build(&provider, &messages, true);
        assert!(disabled.get("prompt_cache_key").is_none());
        assert!(session.is_none());
    }

    #[test]
    fn request_maps_tool_history() {
        let (agent, mut messages) = fixture();
        let provider = test_provider();
        messages[1].reasoning_content = Some("saved-reasoning-must-not-be-sent".to_string());
        let encrypted_reasoning = json!({
            "id": "rs-test",
            "type": "reasoning",
            "summary": [],
            "encrypted_content": "opaque-state"
        });
        messages[1].openai_response_items = vec![encrypted_reasoning.clone()];
        let request = build_openai_responses_request(
            &agent,
            &provider,
            &messages,
            true,
            "system",
            &Value::Null,
            None,
            Some(ThinkingLevel::XHigh),
        )
        .unwrap();
        assert_eq!(request["model"], "test-model");
        assert_eq!(request["stream"], true);
        assert_eq!(request["reasoning"]["effort"], "xhigh");
        assert_eq!(request["reasoning"]["summary"], "auto");
        assert_eq!(request["reasoning"]["context"], "all_turns");
        assert_eq!(request["include"], json!(["reasoning.encrypted_content"]));
        assert_eq!(
            request["prompt_cache_key"],
            messages[0].conversation_id.to_string()
        );
        assert_eq!(request["store"], false);
        assert_eq!(request["tool_choice"], "auto");
        assert_eq!(request["parallel_tool_calls"], true);
        assert!(request["input"].as_array().unwrap().iter().any(|item| {
            item["type"] == "message"
                && item["role"] == "user"
                && item["content"].as_array().is_some_and(|blocks| {
                    blocks
                        .iter()
                        .any(|block| block["type"] == "input_text" && block["text"] == "run it")
                })
        }));
        assert!(request["input"].as_array().unwrap().iter().any(|item| {
            item["content"].as_array().is_some_and(|blocks| {
                blocks.iter().any(|block| {
                    block["type"] == "input_image"
                        && block["image_url"] == "https://example.test/sample.png"
                })
            })
        }));
        assert!(
            request["input"].as_array().unwrap().iter().any(|item| {
                item["type"] == "function_call_output" && item["call_id"] == "call-1"
            })
        );
        let input = request["input"].as_array().unwrap();
        let reasoning_index = input
            .iter()
            .position(|item| item == &encrypted_reasoning)
            .unwrap();
        let function_index = input
            .iter()
            .position(|item| item["type"] == "function_call")
            .unwrap();
        assert!(reasoning_index < function_index);
        assert!(
            !request
                .to_string()
                .contains("saved-reasoning-must-not-be-sent")
        );
    }

    #[test]
    fn prompt_cache_key_tracks_the_conversation() {
        let (agent, messages) = fixture();
        let provider = test_provider();
        let first = build_openai_responses_request(
            &agent,
            &provider,
            &messages,
            false,
            "system",
            &Value::Null,
            None,
            None,
        )
        .unwrap();
        let repeated = build_openai_responses_request(
            &agent,
            &provider,
            &messages,
            true,
            "system",
            &Value::Null,
            None,
            Some(ThinkingLevel::High),
        )
        .unwrap();
        assert_eq!(first["prompt_cache_key"], repeated["prompt_cache_key"]);

        let mut other_conversation = messages.clone();
        let other_id = Uuid::new_v4();
        for message in &mut other_conversation {
            message.conversation_id = other_id;
        }
        let other = build_openai_responses_request(
            &agent,
            &provider,
            &other_conversation,
            false,
            "system",
            &Value::Null,
            None,
            None,
        )
        .unwrap();
        assert_ne!(first["prompt_cache_key"], other["prompt_cache_key"]);
        assert_eq!(other["prompt_cache_key"], other_id.to_string());
    }

    #[test]
    fn stable_key_is_used_only_when_enabled_and_supported() {
        let (agent, messages) = fixture();
        let mut provider = test_provider();
        provider.prompt_cache.use_stable_key = true;

        let request = build_openai_responses_request(
            &agent,
            &provider,
            &messages,
            false,
            "system",
            &Value::Null,
            None,
            None,
        )
        .unwrap();
        assert_ne!(
            request["prompt_cache_key"],
            messages[0].conversation_id.to_string()
        );
        assert!(
            request["prompt_cache_key"]
                .as_str()
                .unwrap()
                .starts_with("weiagent:")
        );

        provider.prompt_cache.mode = PromptCacheMode::Disabled;
        let disabled = build_openai_responses_request(
            &agent,
            &provider,
            &messages,
            false,
            "system",
            &Value::Null,
            None,
            None,
        )
        .unwrap();
        assert!(disabled.get("prompt_cache_key").is_none());

        provider.prompt_cache.mode = PromptCacheMode::Explicit;
        let explicit = build_openai_responses_request(
            &agent,
            &provider,
            &messages,
            false,
            "system",
            &Value::Null,
            None,
            None,
        )
        .unwrap();
        assert!(explicit.get("prompt_cache_key").is_none());
        // Explicit mode stays disabled until the provider declares support.
        assert!(explicit.get("prompt_cache_options").is_none());
        assert!(
            explicit["input"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|item| item.get("content").and_then(|c| c.as_array()))
                .flatten()
                .all(|block| block.get("prompt_cache_breakpoint").is_none())
        );

        provider.cache_capabilities = Some(crate::llm::cache::ProviderCacheCapabilities {
            automatic_prefix_cache: true,
            explicit_breakpoints: true,
            stable_cache_key: true,
            supports_cache_retention: false,
        });
        let explicit = build_openai_responses_request(
            &agent,
            &provider,
            &messages,
            false,
            "system",
            &Value::Null,
            None,
            None,
        )
        .unwrap();
        assert!(explicit.get("prompt_cache_key").is_some());
    }

    #[test]
    fn gpt56_requests_mark_explicit_breakpoints_and_options() {
        let (mut agent, messages) = fixture();
        agent.model_id = "gpt-5.6".to_string();
        let mut provider = test_provider();
        provider.prompt_cache.retention = Some("24h".to_string());
        provider.cache_capabilities = Some(crate::llm::cache::ProviderCacheCapabilities {
            automatic_prefix_cache: true,
            explicit_breakpoints: true,
            stable_cache_key: true,
            supports_cache_retention: true,
        });
        let request = build_openai_responses_request(
            &agent,
            &provider,
            &messages,
            false,
            "system",
            &Value::Null,
            None,
            None,
        )
        .unwrap();
        assert_eq!(request["prompt_cache_options"]["mode"], "explicit");
        assert_eq!(request["prompt_cache_retention"], "24h");
        let user_blocks = request["input"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["type"] == "message" && item["role"] == "user")
            .flat_map(|item| item["content"].as_array().into_iter().flatten())
            .collect::<Vec<_>>();
        assert!(
            user_blocks.iter().any(|block| {
                block.get("prompt_cache_breakpoint") == Some(&json!({ "mode": "explicit" }))
            }),
            "expected at least one user content breakpoint: {user_blocks:?}"
        );
    }

    #[test]
    fn omits_reasoning_when_thinking_is_off() {
        let (agent, messages) = fixture();
        let provider = test_provider();
        let request = build_openai_responses_request(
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
        assert!(request.get("reasoning").is_none());

        let request = build_openai_responses_request(
            &agent,
            &provider,
            &messages,
            false,
            "system",
            &Value::Null,
            None,
            None,
        )
        .unwrap();
        assert!(request.get("reasoning").is_none());
    }

    #[test]
    fn parses_output_and_stream_events() {
        let output = parse_openai_responses_output(&json!({
            "usage": {
                "input_tokens": 120,
                "output_tokens": 30,
                "input_tokens_details": {"cached_tokens": 20}
            },
            "output": [
                {
                    "id":"rs-output",
                    "type":"reasoning",
                    "summary":[{"type":"summary_text","text":"considering"}],
                    "encrypted_content":"opaque-output"
                },
                {"type":"message","content":[{"type":"output_text","text":"hello"}]},
                {"type":"function_call","call_id":"call-r","name":"run","arguments":"{}"}
            ]
        }))
        .unwrap();
        assert_eq!(output.content, "hello");
        assert_eq!(output.reasoning_content, "considering");
        assert_eq!(output.openai_response_items.len(), 3);
        assert_eq!(output.openai_response_items[0]["type"], "reasoning");
        assert_eq!(output.openai_response_items[1]["type"], "message");
        assert_eq!(output.openai_response_items[2]["type"], "function_call");
        assert_eq!(
            output.openai_response_items[0]["encrypted_content"],
            "opaque-output"
        );
        assert_eq!(output.tool_calls[0].id, "call-r");
        assert_eq!(output.usage.input_tokens, 100);
        assert_eq!(output.usage.cache_read_tokens, 20);

        let mut parser = OpenAiResponsesStreamParser::new();
        let events =
            parser.parse_line(r#"data: {"type":"response.output_text.delta","delta":"hello"}"#);
        assert!(matches!(
            events.into_iter().next().unwrap().unwrap(),
            StreamEvent::TextDelta(text) if text == "hello"
        ));

        let events = parser
            .parse_line(r#"data: {"type":"response.reasoning_summary_text.delta","delta":"plan"}"#);
        assert!(matches!(
            events.into_iter().next().unwrap().unwrap(),
            StreamEvent::ReasoningDelta(text) if text == "plan"
        ));

        let events = parser.parse_line(
            r#"data: {"type":"response.output_item.done","item":{"id":"rs-stream","type":"reasoning","summary":[],"encrypted_content":"opaque-stream"}}"#,
        );
        assert!(matches!(
            events.into_iter().next().unwrap().unwrap(),
            StreamEvent::OpenAiResponseItem(item)
                if item["encrypted_content"] == "opaque-stream"
        ));
    }

    #[test]
    fn replays_phased_messages_and_calls_in_original_order_without_duplicates() {
        let (agent, mut messages) = fixture();
        let items = vec![
            json!({
                "id": "rs-1",
                "type": "reasoning",
                "summary": [],
                "encrypted_content": "opaque"
            }),
            json!({
                "id": "msg-commentary",
                "type": "message",
                "role": "assistant",
                "status": "completed",
                "phase": "commentary",
                "content": [{"type": "output_text", "text": "checking"}]
            }),
            json!({
                "id": "msg-final",
                "type": "message",
                "role": "assistant",
                "status": "completed",
                "phase": "final_answer",
                "content": [{"type": "output_text", "text": "done"}]
            }),
            json!({
                "id": "fc-1",
                "type": "function_call",
                "call_id": "call-1",
                "name": "run",
                "arguments": "{}"
            }),
        ];
        messages[1].content = "done".to_string();
        messages[1].openai_response_items = items.clone();
        let request = build_openai_responses_request(
            &agent,
            &test_provider(),
            &messages,
            true,
            "system",
            &Value::Null,
            None,
            None,
        )
        .unwrap();
        let input = request["input"].as_array().unwrap();
        let positions = items
            .iter()
            .map(|item| input.iter().position(|value| value == item).unwrap())
            .collect::<Vec<_>>();
        assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(input[positions[1]]["phase"], "commentary");
        assert_eq!(input[positions[2]]["phase"], "final_answer");
        assert_eq!(
            input
                .iter()
                .filter(|item| item["type"] == "function_call" && item["call_id"] == "call-1")
                .count(),
            1
        );
    }

    #[test]
    fn embeds_tool_images_in_function_call_output() {
        let (agent, mut messages) = fixture();
        messages[2].attachments.push(crate::domain::ImageAttachment {
            id: "tool-image".to_string(),
            name: "result.png".to_string(),
            media_type: "image/png".to_string(),
            is_mask: false,
            source: crate::domain::ImageSource::Base64 {
                data: "aGVsbG8=".to_string(),
            },
        });
        let request = build_openai_responses_request(
            &agent,
            &test_provider(),
            &messages,
            true,
            "system",
            &Value::Null,
            None,
            None,
        )
        .unwrap();
        let output = request["input"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["type"] == "function_call_output")
            .unwrap()["output"]
            .as_array()
            .unwrap();
        assert!(output.iter().any(|block| block["type"] == "input_text"));
        assert!(output.iter().any(|block| block["type"] == "input_image"));
    }

    #[test]
    fn stream_surfaces_provider_failure_details_and_refusals() {
        let mut parser = OpenAiResponsesStreamParser::new();
        let events = parser.parse_line(
            r#"data: {"type":"response.failed","response":{"error":{"code":"server_error","message":"boom"}}}"#,
        );
        let error = events.into_iter().next().unwrap().unwrap_err();
        assert!(error.to_string().contains("boom"));
        assert!(error.to_string().contains("server_error"));

        let events = parser.parse_line(
            r#"data: {"type":"response.incomplete","response":{"incomplete_details":{"reason":"max_output_tokens"}}}"#,
        );
        assert!(events.into_iter().next().unwrap().unwrap_err().to_string().contains("max_output_tokens"));

        let events = parser.parse_line(r#"data: {"type":"response.refusal.delta","delta":"cannot comply"}"#);
        assert!(events.into_iter().next().unwrap().unwrap_err().to_string().contains("cannot comply"));
    }

    #[test]
    fn incomplete_response_is_an_error() {
        let error = parse_openai_responses_output(&json!({
            "status": "incomplete",
            "incomplete_details": {"reason": "max_output_tokens"}
        }))
        .unwrap_err();
        assert!(error.to_string().contains("incomplete"));
    }
}
