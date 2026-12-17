use std::collections::BTreeMap;

use reqwest::RequestBuilder;
use serde_json::Value;

use crate::{
    domain::{Agent, ChatMessage, ModelProvider, ThinkingLevel},
    error::{AppError, AppResult},
    llm::{
        cache::{apply_chat_prompt_cache_breakpoints, apply_openai_fields, build_context},
        http::StreamLineParser,
        protocol::common::{
            ProtocolAdapter, SseData, bearer_get, bearer_post, default_models, merge_extra_body,
            parse_sse_data_line, validate_tool_calls,
        },
        sse::{meaningful_finish_reason, openai_finish_event},
        types::{
            ChatCompletionOutput, ChatCompletionResponse, StreamEvent, ToolDefinition,
            build_chat_request,
        },
    },
};

#[derive(Clone, Copy)]
pub(crate) struct OpenAiChatAdapter;

impl ProtocolAdapter for OpenAiChatAdapter {
    fn completion_url(&self, provider: &ModelProvider, _agent: &Agent, _stream: bool) -> String {
        format!(
            "{}/chat/completions",
            provider.base_url.trim_end_matches('/')
        )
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
        build_openai_chat_request(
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
        _provider: &ModelProvider,
    ) -> RequestBuilder {
        bearer_post(http, url, api_key, body)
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
        parse_openai_chat_output(value)
    }

    fn stream_parser(&self) -> Box<dyn StreamLineParser> {
        Box::new(OpenAiChatStreamParser::new())
    }

    fn append_models(&self, value: &Value, models: &mut Vec<String>) {
        default_models(value, models);
    }
}

#[allow(clippy::too_many_arguments)]
fn build_openai_chat_request(
    agent: &Agent,
    provider: &ModelProvider,
    messages: &[ChatMessage],
    stream: bool,
    system_prompt: &str,
    extra_body: &Value,
    tools: Option<Vec<ToolDefinition>>,
    thinking_level: Option<ThinkingLevel>,
) -> AppResult<Value> {
    let request = build_chat_request(
        agent,
        messages,
        stream,
        system_prompt,
        tools,
        thinking_level,
    );
    let context = build_context(
        provider,
        &agent.model_id,
        agent.id,
        "openai_chat",
        system_prompt,
        request.tools.as_deref(),
    );
    let Value::Object(body) =
        serde_json::to_value(&request).map_err(|error| AppError::Llm(error.to_string()))?
    else {
        return Err(AppError::Llm(
            "chat completion request must serialize to a JSON object".to_string(),
        ));
    };
    // Merge user extra_body first (core request keys protected), then apply the
    // computed cache fields so they keep precedence over user-provided ones.
    let Value::Object(mut body) = merge_extra_body(
        body,
        extra_body,
        &[
            "model",
            "messages",
            "stream",
            "tools",
            "reasoning_effort",
            "stream_options",
        ],
    )?
    else {
        unreachable!("merge_extra_body always returns a JSON object");
    };
    if context.explicit_breakpoints
        && let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut)
    {
        apply_chat_prompt_cache_breakpoints(messages);
    }
    apply_openai_fields(&mut body, provider, &context);
    Ok(Value::Object(body))
}

fn parse_openai_chat_output(value: &Value) -> AppResult<ChatCompletionOutput> {
    let response: ChatCompletionResponse =
        serde_json::from_value(value.clone()).map_err(|error| AppError::Llm(error.to_string()))?;
    let usage = response
        .usage
        .as_ref()
        .map(crate::llm::types::OpenAiUsage::normalized)
        .unwrap_or_default();
    let choice = response
        .choices
        .into_iter()
        .next()
        .ok_or_else(|| AppError::Llm("empty model response".to_string()))?;

    if let Some(reason) = meaningful_finish_reason(choice.finish_reason.as_deref()) {
        openai_finish_event(reason)?;
    }

    if let Some(refusal) = choice
        .message
        .refusal
        .as_deref()
        .filter(|refusal| !refusal.trim().is_empty())
    {
        return Err(AppError::Llm(format!(
            "OpenAI refused the request: {}",
            refusal.trim()
        )));
    }
    let reasoning_content = choice
        .message
        .reasoning_content
        .or(choice.message.reasoning)
        .unwrap_or_default();
    let tool_calls = validate_tool_calls(choice.message.tool_calls.unwrap_or_default())?;
    Ok(ChatCompletionOutput {
        content: choice.message.content.unwrap_or_default(),
        reasoning_content,
        openai_response_items: Vec::new(),
        tool_calls,
        usage,
    })
}

#[derive(Default)]
struct OpenAiToolCallState {
    id: String,
    name: String,
    pending_arguments: String,
    started: bool,
}

impl OpenAiToolCallState {
    fn merge_id(&mut self, id: &str) {
        if id.is_empty() || self.id == id {
            return;
        }
        if self.id.is_empty() || id.starts_with(&self.id) {
            self.id = id.to_string();
        } else if !self.id.starts_with(id) {
            self.id.push_str(id);
        }
    }

    fn merge_name(&mut self, name: &str) {
        if name.is_empty() || self.name == name {
            return;
        }
        if self.name.is_empty() || name.starts_with(&self.name) {
            self.name = name.to_string();
        } else {
            self.name.push_str(name);
        }
    }
}

/// Stateful parser for OpenAI-compatible SSE. Some gateways split a function
/// identifier and name across chunks, so the parser buffers them until the
/// call is ready to start instead of dropping the call.
struct OpenAiChatStreamParser {
    calls: BTreeMap<usize, OpenAiToolCallState>,
    saw_tool_calls: bool,
    finished: bool,
}

impl OpenAiChatStreamParser {
    fn new() -> Self {
        Self {
            calls: BTreeMap::new(),
            saw_tool_calls: false,
            finished: false,
        }
    }

    fn start_call(&mut self, index: usize, events: &mut Vec<AppResult<StreamEvent>>) {
        let Some(state) = self.calls.get_mut(&index) else {
            return;
        };
        if state.started || state.id.is_empty() || state.name.is_empty() {
            return;
        }
        state.started = true;
        events.push(Ok(StreamEvent::ToolCallStart {
            index,
            id: state.id.clone(),
            name: state.name.clone(),
        }));
        if !state.pending_arguments.is_empty() {
            events.push(Ok(StreamEvent::ToolCallArgsDelta {
                index,
                arguments: std::mem::take(&mut state.pending_arguments),
            }));
        }
    }

    fn start_ready_calls_with_arguments(&mut self, events: &mut Vec<AppResult<StreamEvent>>) {
        let indices = self
            .calls
            .iter()
            .filter_map(|(index, state)| {
                (!state.started
                    && !state.id.is_empty()
                    && !state.name.is_empty()
                    && !state.pending_arguments.is_empty())
                .then_some(*index)
            })
            .collect::<Vec<_>>();
        for index in indices {
            self.start_call(index, events);
        }
    }

    fn start_all_pending_calls(&mut self, events: &mut Vec<AppResult<StreamEvent>>) {
        let indices = self.calls.keys().copied().collect::<Vec<_>>();
        for index in indices {
            self.start_call(index, events);
        }
    }

    fn finish(&mut self, complete: bool, events: &mut Vec<AppResult<StreamEvent>>) {
        if self.finished {
            return;
        }
        self.start_all_pending_calls(events);
        self.finished = true;
        if complete {
            events.push(Ok(if self.saw_tool_calls {
                StreamEvent::FinishedWithToolCalls
            } else {
                StreamEvent::Finished
            }));
        }
    }

    fn parse_chunk(&mut self, value: &Value) -> Vec<AppResult<StreamEvent>> {
        let chunk = match serde_json::from_value::<crate::llm::types::StreamChunk>(value.clone()) {
            Ok(chunk) => chunk,
            Err(error) => return vec![Err(AppError::Llm(error.to_string()))],
        };
        let mut events = Vec::new();
        if let Some(usage) = chunk.usage {
            events.push(Ok(StreamEvent::Usage(usage.normalized())));
        }
        for choice in chunk.choices {
            let reasoning = choice
                .delta
                .reasoning_content
                .as_deref()
                .or(choice.delta.reasoning.as_deref());
            if let Some(reasoning) = reasoning.filter(|value| !value.is_empty()) {
                events.push(Ok(StreamEvent::ReasoningDelta(reasoning.to_string())));
            }
            if let Some(content) = choice.delta.content.filter(|value| !value.is_empty()) {
                events.push(Ok(StreamEvent::TextDelta(content)));
            }
            if let Some(refusal) = choice
                .delta
                .refusal
                .as_deref()
                .filter(|refusal| !refusal.trim().is_empty())
            {
                return vec![Err(AppError::Llm(format!(
                    "OpenAI refused the request: {}",
                    refusal.trim()
                )))];
            }
            for delta in choice.delta.tool_calls.into_iter().flatten() {
                self.saw_tool_calls = true;
                let state = self.calls.entry(delta.index).or_default();
                if let Some(id) = delta.id.as_deref() {
                    state.merge_id(id);
                }
                if let Some(name) = delta
                    .function
                    .as_ref()
                    .and_then(|function| function.name.as_deref())
                {
                    state.merge_name(name);
                }
                if let Some(arguments) = delta
                    .function
                    .and_then(|function| function.arguments)
                    .filter(|arguments| !arguments.is_empty())
                {
                    if state.started {
                        events.push(Ok(StreamEvent::ToolCallArgsDelta {
                            index: delta.index,
                            arguments,
                        }));
                    } else {
                        state.pending_arguments.push_str(&arguments);
                    }
                }
            }
            self.start_ready_calls_with_arguments(&mut events);
            if let Some(reason) = meaningful_finish_reason(choice.finish_reason.as_deref()) {
                self.start_all_pending_calls(&mut events);
                self.finished = true;
                events.push(openai_finish_event(reason));
            }
        }
        events
    }
}

impl StreamLineParser for OpenAiChatStreamParser {
    fn parse_line(&mut self, line: &str) -> Vec<AppResult<StreamEvent>> {
        match parse_sse_data_line(line) {
            Ok(SseData::Skip) => Vec::new(),
            Ok(SseData::Done) => {
                let mut events = Vec::new();
                self.finish(true, &mut events);
                events
            }
            Ok(SseData::Json(value)) => self.parse_chunk(&value),
            Err(error) => vec![Err(error)],
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use uuid::Uuid;

    use super::*;
    use crate::domain::{ChatMessageStatus, ChatRole};

    #[test]
    fn builds_openai_chat_completion_request() {
        let now = Utc::now();
        let agent = Agent {
            id: Uuid::new_v4(),
            name: "Coder".to_string(),
            description: "Writes and reviews code.".to_string(),
            model_provider_id: Uuid::new_v4(),
            model_id: "gpt-4o-mini".to_string(),
            is_builtin: false,
            avatar_icon: "bot".to_string(),
            avatar_color: "#22c55e".to_string(),
            created_at: now,
            updated_at: now,
        };
        let messages = vec![ChatMessage {
            id: Uuid::new_v4(),
            agent_id: agent.id,
            conversation_id: Uuid::new_v4(),
            role: ChatRole::User,
            content: "hello".to_string(),
            reasoning_content: Some("saved-reasoning-must-not-be-sent".to_string()),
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
                source: crate::domain::ImageSource::Base64 {
                    data: "aGVsbG8=".to_string(),
                },
            }],
            usage: None,
            shortcut_actions: Vec::new(),
            system_event: None,
        }];

        let request = build_chat_request(
            &agent,
            &messages,
            true,
            "You write Rust.",
            None,
            Some(crate::domain::ThinkingLevel::High),
        );

        assert_eq!(request.model, "gpt-4o-mini");
        assert!(request.stream);
        assert_eq!(request.messages[0].role, "system");
        assert_eq!(request.messages[1].role, "user");
        assert_eq!(request.reasoning_effort.as_deref(), Some("high"));
        assert_eq!(
            request.messages[1].content[1]["image_url"]["url"],
            "data:image/png;base64,aGVsbG8="
        );
        assert_eq!(
            request.stream_options.as_ref().unwrap()["include_usage"],
            true
        );
        assert!(
            !serde_json::to_string(&request)
                .unwrap()
                .contains("saved-reasoning-must-not-be-sent")
        );
    }

    #[test]
    fn omits_reasoning_effort_when_thinking_is_off() {
        let now = Utc::now();
        let agent = Agent {
            id: Uuid::new_v4(),
            name: "Coder".to_string(),
            description: "Writes and reviews code.".to_string(),
            model_provider_id: Uuid::new_v4(),
            model_id: "gpt-4o-mini".to_string(),
            is_builtin: false,
            avatar_icon: "bot".to_string(),
            avatar_color: "#22c55e".to_string(),
            created_at: now,
            updated_at: now,
        };
        let messages = vec![ChatMessage {
            id: Uuid::new_v4(),
            agent_id: agent.id,
            conversation_id: Uuid::new_v4(),
            role: ChatRole::User,
            content: "hello".to_string(),
            reasoning_content: None,
            openai_response_items: Vec::new(),
            status: ChatMessageStatus::Done,
            created_at: now,
            tool_calls: None,
            tool_call_id: None,
            attachments: Vec::new(),
            usage: None,
            shortcut_actions: Vec::new(),
            system_event: None,
        }];

        let off_request = build_chat_request(
            &agent,
            &messages,
            false,
            "You write Rust.",
            None,
            Some(crate::domain::ThinkingLevel::Off),
        );
        assert!(off_request.reasoning_effort.is_none());
        let serialized = serde_json::to_string(&off_request).unwrap();
        assert!(!serialized.contains("reasoning_effort"));

        let none_request =
            build_chat_request(&agent, &messages, false, "You write Rust.", None, None);
        assert!(none_request.reasoning_effort.is_none());
        let serialized = serde_json::to_string(&none_request).unwrap();
        assert!(!serialized.contains("reasoning_effort"));
    }

    #[test]
    fn parses_nullable_content_for_tool_calls() {
        let parsed: ChatCompletionResponse = serde_json::from_str(
            r#"{
                "choices": [{
                    "finish_reason": "tool_calls",
                    "message": {
                        "role": "assistant",
                        "content": null,
                        "tool_calls": [{
                            "id": "call-1",
                            "type": "function",
                            "function": {"name": "run", "arguments": "{}"}
                        }]
                    }
                }]
            }"#,
        )
        .unwrap();

        let choice = parsed.choices.into_iter().next().unwrap();
        assert_eq!(choice.message.content.unwrap_or_default(), "");
        assert_eq!(choice.message.tool_calls.unwrap()[0].id, "call-1");
    }

    #[test]
    fn adapter_request_matches_hand_built_request() {
        let now = Utc::now();
        let agent = Agent {
            id: Uuid::new_v4(),
            name: "Coder".to_string(),
            description: "Writes code".to_string(),
            model_provider_id: Uuid::new_v4(),
            model_id: "gpt-4o-mini".to_string(),
            is_builtin: false,
            avatar_icon: "bot".to_string(),
            avatar_color: "#22c55e".to_string(),
            created_at: now,
            updated_at: now,
        };
        let provider = ModelProvider {
            id: Uuid::new_v4(),
            provider_type: crate::domain::ProviderType::OpenAiCompatible,
            name: "test".into(),
            base_url: "http://localhost/v1".into(),
            api_keys: vec!["key".into()],
            api_key_labels: vec![],
            key_strategy: Default::default(),
            models: vec!["gpt-4o-mini".into()],
            model_configs: vec![],
            extra_body: serde_json::json!({"temperature": 0.2}),
            prompt_cache: Default::default(),
            cache_capabilities: None,
            proxy_url: None,
            image_generation_url: None,
            image_edit_url: None,
            created_at: now,
            updated_at: now,
        };
        let messages = vec![ChatMessage {
            id: Uuid::new_v4(),
            agent_id: agent.id,
            conversation_id: Uuid::new_v4(),
            role: ChatRole::User,
            content: "hello".to_string(),
            reasoning_content: None,
            openai_response_items: Vec::new(),
            status: ChatMessageStatus::Done,
            created_at: now,
            tool_calls: None,
            tool_call_id: None,
            attachments: Vec::new(),
            usage: None,
            shortcut_actions: Vec::new(),
            system_event: None,
        }];

        let request = build_openai_chat_request(
            &agent,
            &provider,
            &messages,
            true,
            "You write Rust.",
            &provider.extra_body,
            None,
            Some(crate::domain::ThinkingLevel::High),
        )
        .unwrap();
        assert_eq!(request["model"], "gpt-4o-mini");
        assert_eq!(request["stream"], true);
        assert_eq!(request["reasoning_effort"], "high");
        assert_eq!(request["temperature"], 0.2);
        assert_eq!(request["stream_options"]["include_usage"], true);
        assert_eq!(
            OpenAiChatAdapter.completion_url(&provider, &agent, true),
            "http://localhost/v1/chat/completions"
        );
    }

    #[test]
    fn gpt56_chat_requests_mark_explicit_prompt_cache_breakpoints() {
        let now = Utc::now();
        let agent = Agent {
            id: Uuid::new_v4(),
            name: "Coder".to_string(),
            description: "Writes code".to_string(),
            model_provider_id: Uuid::new_v4(),
            model_id: "gpt-5.6".to_string(),
            is_builtin: false,
            avatar_icon: "bot".to_string(),
            avatar_color: "#22c55e".to_string(),
            created_at: now,
            updated_at: now,
        };
        let mut provider = ModelProvider {
            id: Uuid::new_v4(),
            provider_type: crate::domain::ProviderType::OpenAiCompatible,
            name: "test".into(),
            base_url: "http://localhost/v1".into(),
            api_keys: vec!["key".into()],
            api_key_labels: vec![],
            key_strategy: Default::default(),
            models: vec!["gpt-5.6".into()],
            model_configs: vec![],
            extra_body: Value::Null,
            prompt_cache: crate::llm::cache::PromptCacheConfig {
                mode: crate::llm::cache::PromptCacheMode::Explicit,
                ..Default::default()
            },
            cache_capabilities: Some(crate::llm::cache::ProviderCacheCapabilities {
                automatic_prefix_cache: true,
                explicit_breakpoints: true,
                stable_cache_key: true,
                supports_cache_retention: false,
            }),
            proxy_url: None,
            image_generation_url: None,
            image_edit_url: None,
            created_at: now,
            updated_at: now,
        };
        let messages = vec![ChatMessage {
            id: Uuid::new_v4(),
            agent_id: agent.id,
            conversation_id: Uuid::new_v4(),
            role: ChatRole::User,
            content: "hello".to_string(),
            reasoning_content: None,
            openai_response_items: Vec::new(),
            status: ChatMessageStatus::Done,
            created_at: now,
            tool_calls: None,
            tool_call_id: None,
            attachments: Vec::new(),
            usage: None,
            shortcut_actions: Vec::new(),
            system_event: None,
        }];

        let request = build_openai_chat_request(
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
        let user = request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| message["role"] == "user")
            .unwrap();
        assert_eq!(
            user["content"][0]["prompt_cache_breakpoint"]["mode"],
            "explicit"
        );

        provider.cache_capabilities = None;
        let request = build_openai_chat_request(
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
        assert!(request.get("prompt_cache_options").is_none());
        assert!(request["messages"][1]["content"].is_string());
    }

    #[test]
    fn parses_reasoning_alias_and_reports_refusals() {
        let output = parse_openai_chat_output(&serde_json::json!({
            "choices": [{
                "finish_reason": "stop",
                "message": {"role": "assistant", "content": "answer", "reasoning": "thinking"}
            }]
        }))
        .unwrap();
        assert_eq!(output.reasoning_content, "thinking");

        let error = parse_openai_chat_output(&serde_json::json!({
            "choices": [{
                "finish_reason": "stop",
                "message": {"role": "assistant", "content": null, "refusal": "I cannot help with that."}
            }]
        }))
        .unwrap_err();
        assert!(error.to_string().contains("I cannot help with that"));
    }

    #[test]
    fn stream_buffers_split_tool_names_until_the_call_can_start() {
        let mut parser = OpenAiChatStreamParser::new();
        let first = parser.parse_line(
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"run"}}]}}]}"#,
        );
        assert!(first.is_empty());

        let second = parser.parse_line(
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"","function":{"name":"_tool","arguments":"{\"x\":1}"}}]}}]}"#,
        );
        let events = second
            .into_iter()
            .map(Result::unwrap)
            .collect::<Vec<_>>();
        assert!(matches!(
            &events[0],
            StreamEvent::ToolCallStart { index: 0, id, name }
                if id == "call-1" && name == "run_tool"
        ));
        assert!(matches!(
            &events[1],
            StreamEvent::ToolCallArgsDelta { index: 0, arguments } if arguments == "{\"x\":1}"
        ));

        let finished = parser
            .parse_line(r#"data: {"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#)
            .into_iter()
            .map(Result::unwrap)
            .collect::<Vec<_>>();
        assert!(matches!(
            finished.last(),
            Some(StreamEvent::FinishedWithToolCalls)
        ));
    }

    #[test]
    fn stream_parses_reasoning_aliases_and_done_without_a_space() {
        let mut parser = OpenAiChatStreamParser::new();
        let reasoning = parser.parse_line(
            r#"data: {"choices":[{"delta":{"reasoning":"plan"}}]}"#,
        );
        let text = parser.parse_line(
            r#"data: {"choices":[{"delta":{"content":"answer"}}]}"#,
        );
        let done = parser.parse_line("data:[DONE]");

        assert!(matches!(
            reasoning.as_slice(),
            [Ok(StreamEvent::ReasoningDelta(value))] if value == "plan"
        ));
        assert!(matches!(
            text.as_slice(),
            [Ok(StreamEvent::TextDelta(value))] if value == "answer"
        ));
        assert!(matches!(
            done.as_slice(),
            [Ok(StreamEvent::Finished)]
        ));
    }

    #[test]
    fn stream_keeps_arguments_with_finish_reason_and_rejects_bad_finishes() {
        let mut parser = OpenAiChatStreamParser::new();
        let start = parser.parse_line(
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"run"}}]}}]}"#,
        );
        assert!(start.is_empty());

        let final_arguments = parser
            .parse_line(
                r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"}"}}]},"finish_reason":"tool_calls"}]}"#,
            )
            .into_iter()
            .map(Result::unwrap)
            .collect::<Vec<_>>();
        assert!(matches!(
            final_arguments.as_slice(),
            [
                StreamEvent::ToolCallStart { id, name, .. },
                StreamEvent::ToolCallArgsDelta { arguments, .. },
                StreamEvent::FinishedWithToolCalls,
            ] if id == "call-1" && name == "run" && arguments == "}"
        ));

        let mut empty_reason = OpenAiChatStreamParser::new();
        assert!(empty_reason
            .parse_line(
                r#"data: {"choices":[{"delta":{},"finish_reason":""}]}"#,
            )
            .is_empty());
        let mut abnormal = OpenAiChatStreamParser::new();
        let events = abnormal.parse_line(
            r#"data: {"choices":[{"delta":{},"finish_reason":"length"}]}"#,
        );
        assert!(events.into_iter().next().unwrap().is_err());
    }

    #[test]
    fn parse_output_keeps_reasoning_and_rejects_abnormal_finish() {
        let output = parse_openai_chat_output(&serde_json::json!({
            "choices": [{
                "finish_reason": "stop",
                "message": {"role": "assistant", "content": "", "reasoning_content": "thinking"}
            }],
            "usage": {"prompt_tokens": 10, "completion_tokens": 5}
        }))
        .unwrap();
        assert_eq!(output.reasoning_content, "thinking");
        assert_eq!(output.usage.input_tokens, 10);

        let error = parse_openai_chat_output(&serde_json::json!({
            "choices": [{
                "finish_reason": "length",
                "message": {"role": "assistant", "content": "cut"}
            }]
        }))
        .unwrap_err();
        assert!(error.to_string().contains("token limit"));

        let error = parse_openai_chat_output(&serde_json::json!({"choices": []})).unwrap_err();
        assert!(error.to_string().contains("empty model response"));
    }
}
