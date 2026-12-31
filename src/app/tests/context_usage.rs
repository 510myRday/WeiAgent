use super::*;

struct WindowClient {
    attempts: AtomicUsize,
    summaries: AtomicUsize,
    failures: usize,
    partial: bool,
}

impl WindowClient {
    fn answer(content: &str) -> ChatCompletionOutput {
        ChatCompletionOutput {
            content: content.into(),
            reasoning_content: String::new(),
            openai_response_items: vec![],
            tool_calls: vec![],
            usage: crate::domain::TokenUsage {
                total_prompt_tokens: 12345,
                input_tokens: 345,
                cache_read_tokens: 12000,
                output_tokens: 12,
                ..Default::default()
            },
        }
    }
}

#[async_trait]
impl ChatClient for WindowClient {
    async fn complete(
        &self,
        _: &Agent,
        _: &ModelProvider,
        messages: &[ChatMessage],
        _: &str,
        options: crate::llm::client::RequestOptions,
        _: Option<Vec<ToolDefinition>>,
    ) -> AppResult<ChatCompletionOutput> {
        if options.is_compaction {
            self.summaries.fetch_add(1, Ordering::SeqCst);
            return Ok(Self::answer(&"summary ".repeat(200)));
        }
        let attempt = self.attempts.fetch_add(1, Ordering::SeqCst);
        if attempt == 0 {
            let mut output = Self::answer("");
            output.tool_calls.push(scripted_tool_call(
                "only-once",
                "execute_terminal",
                json!({"command":"echo once"}),
            ));
            return Ok(output);
        }
        assert!(
            messages
                .iter()
                .any(|message| message.role == ChatRole::User && message.content == "continue")
        );
        assert_eq!(
            messages.last().unwrap().tool_call_id.as_deref(),
            Some("only-once")
        );
        if attempt <= self.failures {
            return Err(AppError::Llm("context_length_exceeded".into()));
        }
        Ok(Self::answer("recovered"))
    }

    async fn stream(
        &self,
        _: &Agent,
        _: &ModelProvider,
        _: &[ChatMessage],
        _: &str,
        _: crate::llm::client::RequestOptions,
        _: Option<Vec<ToolDefinition>>,
    ) -> AppResult<ChatStream> {
        let attempt = self.attempts.fetch_add(1, Ordering::SeqCst);
        let mut events = vec![];
        if self.partial {
            events.push(Ok(StreamEvent::TextDelta("partial".into())));
        }
        if attempt < self.failures {
            events.push(Err(AppError::Llm("prompt is too long".into())));
        } else {
            events.extend([
                Ok(StreamEvent::TextDelta("recovered".into())),
                Ok(StreamEvent::Usage(Self::answer("").usage)),
                Ok(StreamEvent::Finished),
            ]);
        }
        Ok(Box::pin(async_stream::stream! {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(220)).await;
            }
            for event in events {
                yield event;
            }
        }))
    }

    async fn list_models(&self, _: &ModelProvider) -> AppResult<Vec<String>> {
        Ok(vec![])
    }
}

async fn run_window_test(
    streaming: bool,
    failures: usize,
    partial: bool,
) -> (Arc<WindowClient>, String, String) {
    let (_, mut state, conversation, _, _) = scripted_test_app(vec![]).await;
    let client = Arc::new(WindowClient {
        attempts: AtomicUsize::new(0),
        summaries: AtomicUsize::new(0),
        failures,
        partial,
    });
    state.llm_registry = Arc::new(MockLlmRegistry {
        client: client.clone(),
    });
    let old = chat::prepare_chat(
        &state,
        conversation,
        &"old ".repeat(4000),
        &[],
        crate::domain::ThinkingLevel::Off,
        None,
    )
    .await
    .unwrap()
    .user_message;
    state
        .store
        .append_conversation_messages(conversation, &[old])
        .await
        .unwrap();
    let app = build_router(state);
    let id = started_run_id(
        post_message_run(
            &app,
            conversation,
            json!({"content":"continue","stream":streaming}),
        )
        .await,
    )
    .await;
    let status = wait_run_terminal(&app, &id).await;
    let text = run_events_text(&app, &id).await;
    (client, status, text)
}

#[tokio::test]
async fn overflow_retries_only_the_model_and_stops_after_two_recoveries() {
    for failures in [2, 3] {
        let (client, status, text) = run_window_test(false, failures, false).await;
        assert_eq!(status, if failures == 2 { "completed" } else { "failed" });
        assert_eq!(client.attempts.load(Ordering::SeqCst), 4);
        assert_eq!(client.summaries.load(Ordering::SeqCst), 1);
        assert_eq!(text.matches("event: tool_result").count(), 1);
        assert_eq!(text.matches("event: context_compacted").count(), 2);
    }
}

#[tokio::test]
async fn overflow_recovers_before_stream_output_and_publishes_context_snapshots() {
    let (client, status, text) = run_window_test(true, 1, false).await;
    assert_eq!(status, "completed");
    assert_eq!(client.attempts.load(Ordering::SeqCst), 2);
    let usage = sse_event_payloads(&text, "context_usage");
    assert_eq!(usage[0]["estimated"], true);
    assert!(
        usage[1]["total_tokens"].as_u64().unwrap() < usage[0]["total_tokens"].as_u64().unwrap()
    );
    assert_eq!(usage.len(), 4);
    assert_eq!(
        usage[2]["total_tokens"].as_u64().unwrap(),
        usage[1]["total_tokens"].as_u64().unwrap() + 3
    );
    assert_eq!(usage.last().unwrap()["total_tokens"], 12357);
    assert_eq!(usage.last().unwrap()["estimated"], false);
}

#[tokio::test]
async fn partial_stream_output_is_never_replayed_after_an_error() {
    let (client, status, text) = run_window_test(true, 1, true).await;
    assert_eq!(status, "failed");
    assert_eq!(client.attempts.load(Ordering::SeqCst), 1);
    assert!(!text.contains("event: context_compacted"));
}

#[test]
fn only_input_overflows_are_recoverable() {
    use crate::llm::http::is_context_overflow;
    for text in [
        "context_length_exceeded",
        "This model's maximum context length is 272000 tokens",
        "Your input exceeds the context window of this model.",
        "The input token count (20000) exceeds the maximum number of tokens allowed (10000).",
    ] {
        assert!(is_context_overflow(text));
    }
    for text in [
        "max_output_tokens",
        "OpenAI response stopped because the token limit was reached",
        "429 quota exceeded",
        "413 Payload Too Large",
        "tool arguments exceeded the per-call limit",
        "subscription_sharing_usage_limit_exceeded",
    ] {
        assert!(!is_context_overflow(text));
    }
}
