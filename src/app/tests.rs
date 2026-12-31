use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use futures_util::stream;
use serde_json::json;
use tower::ServiceExt;
use uuid::Uuid;

use super::*;
use crate::{
    domain::{
        Agent, ChatMessage, ChatRole, CreateAgentRequest, CreateConversationRequest,
        CreateModelProviderRequest, ModelConfig, ModelProvider, ProviderType, UpdateAgentRequest,
    },
    error::{AppError, AppResult},
    llm::{
        client::{ChatClient, ChatStream, DynChatClient},
        registry::LlmRegistry,
        types::{ChatCompletionOutput, StreamEvent, ToolDefinition},
    },
    storage::{LlmLogger, Store},
    tools::{
        approval::ApprovalManager, coding_agent_runtime::CodingAgentRuntimeManager,
        mcp::McpManager, registry::ToolRegistry, runtime::EnvironmentRuntimeManager,
        terminal::TerminalManager,
    },
};

fn test_environment_runtime(root: &std::path::Path) -> Arc<EnvironmentRuntimeManager> {
    Arc::new(EnvironmentRuntimeManager::new(root).unwrap())
}

fn test_coding_agent_runtime(root: &std::path::Path) -> Arc<CodingAgentRuntimeManager> {
    Arc::new(CodingAgentRuntimeManager::new(root).unwrap())
}

struct MockChatClient;

#[async_trait]
impl ChatClient for MockChatClient {
    async fn complete(
        &self,
        agent: &Agent,
        provider: &ModelProvider,
        _messages: &[ChatMessage],
        _system_prompt: &str,
        _options: crate::llm::client::RequestOptions,
        _tools: Option<Vec<ToolDefinition>>,
    ) -> AppResult<ChatCompletionOutput> {
        Ok(ChatCompletionOutput {
            content: format!("{} via {}", agent.model_id, provider.name),
            reasoning_content: String::new(),
            openai_response_items: Vec::new(),
            usage: Default::default(),
            tool_calls: Vec::new(),
        })
    }

    async fn stream(
        &self,
        _agent: &Agent,
        _provider: &ModelProvider,
        _messages: &[ChatMessage],
        _system_prompt: &str,
        _options: crate::llm::client::RequestOptions,
        _tools: Option<Vec<ToolDefinition>>,
    ) -> AppResult<ChatStream> {
        Ok(Box::pin(stream::iter(vec![
            Ok(StreamEvent::TextDelta("mock\n\n".to_string())),
            Ok(StreamEvent::TextDelta("stream".to_string())),
            Ok(StreamEvent::Finished),
        ])))
    }

    async fn list_models(&self, _provider: &ModelProvider) -> AppResult<Vec<String>> {
        Ok(vec!["mock-model-a".to_string(), "mock-model-b".to_string()])
    }
}

struct GatedChatClient {
    started: tokio::sync::Notify,
    release: tokio::sync::Notify,
    calls: AtomicUsize,
    received: Mutex<Vec<Vec<ChatMessage>>>,
}

#[async_trait]
impl ChatClient for GatedChatClient {
    async fn complete(
        &self,
        _agent: &Agent,
        _provider: &ModelProvider,
        messages: &[ChatMessage],
        _system_prompt: &str,
        _options: crate::llm::client::RequestOptions,
        _tools: Option<Vec<ToolDefinition>>,
    ) -> AppResult<ChatCompletionOutput> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        self.received.lock().unwrap().push(messages.to_vec());
        if call == 0 {
            self.started.notify_one();
            self.release.notified().await;
        }
        Ok(ChatCompletionOutput {
            content: format!("turn {}", call + 1),
            reasoning_content: String::new(),
            openai_response_items: Vec::new(),
            usage: Default::default(),
            tool_calls: Vec::new(),
        })
    }

    async fn stream(
        &self,
        _agent: &Agent,
        _provider: &ModelProvider,
        _messages: &[ChatMessage],
        _system_prompt: &str,
        _options: crate::llm::client::RequestOptions,
        _tools: Option<Vec<ToolDefinition>>,
    ) -> AppResult<ChatStream> {
        Err(AppError::BadRequest(
            "streaming is not used in this test".to_string(),
        ))
    }

    async fn list_models(&self, _provider: &ModelProvider) -> AppResult<Vec<String>> {
        Ok(vec!["test-model".to_string()])
    }
}

struct MockLlmRegistry {
    client: DynChatClient,
}

fn png_bytes() -> Vec<u8> {
    let image = ::image::RgbaImage::from_pixel(1, 1, ::image::Rgba([255, 0, 0, 255]));
    let mut bytes = std::io::Cursor::new(Vec::new());
    ::image::DynamicImage::ImageRgba8(image)
        .write_to(&mut bytes, ::image::ImageFormat::Png)
        .expect("test PNG should encode");
    bytes.into_inner()
}

impl LlmRegistry for MockLlmRegistry {
    fn client_for(&self, _provider: &ModelProvider) -> AppResult<DynChatClient> {
        Ok(self.client.clone())
    }

    fn image_client_for(
        &self,
        _provider: &ModelProvider,
    ) -> AppResult<crate::llm::image::DynImageClient> {
        Err(AppError::BadRequest(
            "image client is not configured in test".to_string(),
        ))
    }
}

async fn test_app() -> (Router, Uuid, Uuid, Uuid) {
    test_app_with_client(Arc::new(MockChatClient), false).await
}

async fn test_app_with_client(
    client: DynChatClient,
    multimodal: bool,
) -> (Router, Uuid, Uuid, Uuid) {
    let temp_dir = tempfile::tempdir().unwrap().keep();
    let store = Arc::new(Store::new(&temp_dir).await.unwrap());
    let provider = store
        .create_model_provider(CreateModelProviderRequest {
            provider_type: ProviderType::OpenAiCompatible,
            name: "Test Provider".to_string(),
            base_url: "https://example.test/v1".to_string(),
            api_keys: vec!["test-key".to_string()],
            api_key_labels: vec![],
            key_strategy: Default::default(),
            models: vec!["test-model".to_string(), "other-model".to_string()],
            model_configs: if multimodal {
                vec![ModelConfig {
                    model_id: "test-model".to_string(),
                    multimodal: true,
                    thinking: false,
                    context_size: 128_000,
                    input_price: None,
                    output_price: None,
                    cache_write_price: None,
                    cache_read_price: None,
                    image_options: None,
                }]
            } else {
                Vec::new()
            },
            extra_body: serde_json::Value::Null,
            prompt_cache: Default::default(),
            cache_capabilities: None,
            proxy_url: None,
            image_generation_url: None,
            image_edit_url: None,
        })
        .await
        .unwrap();
    let agent = store
        .create_agent(CreateAgentRequest {
            name: "Test Agent".to_string(),
            description: "Handles test conversations.".to_string(),
            model_provider_id: provider.id,
            model_id: "test-model".to_string(),
            avatar_icon: Some("bot".to_string()),
            avatar_color: Some("#22c55e".to_string()),
        })
        .await
        .unwrap();
    let conversation = store
        .create_conversation(agent.id, CreateConversationRequest { title: None })
        .await
        .unwrap();
    let environment_runtime = test_environment_runtime(&temp_dir);
    let mcp_manager = Arc::new(McpManager::new(store.clone(), environment_runtime.clone()));
    let skill_manager = Arc::new(
        crate::skills::SkillManager::new(store.clone())
            .await
            .unwrap(),
    );
    let app = build_router(AppState {
        api_security: ApiSecurity::disabled_for_tests(),
        store,
        llm_registry: Arc::new(MockLlmRegistry { client }),
        llm_logger: Arc::new(LlmLogger::new(tempfile::tempdir().unwrap().path(), false).unwrap()),
        terminal_manager: TerminalManager::new_for_tests(),
        approval_manager: Arc::new(ApprovalManager::new()),
        environment_runtime,
        coding_agent_runtime: test_coding_agent_runtime(&temp_dir),
        tool_registry: Arc::new(ToolRegistry::with_builtin_tools()),
        mcp_manager,
        skill_manager,
        run_manager: Arc::new(crate::app::run_manager::RunManager::new()),
    });
    (app, agent.id, provider.id, conversation.id)
}

async fn json_api_request(
    app: &Router,
    method: &str,
    uri: &str,
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(body.map_or_else(Body::empty, |value| Body::from(value.to_string())))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let value = if bytes.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, value)
}

async fn post_message_run(
    app: &Router,
    conversation_id: Uuid,
    body: serde_json::Value,
) -> axum::http::Response<Body> {
    app.clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/conversations/{conversation_id}/runs"))
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn started_run_id(response: axum::http::Response<Body>) -> String {
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let run: serde_json::Value = serde_json::from_slice(&body).unwrap();
    run["id"].as_str().expect("run id").to_string()
}

async fn wait_run_terminal(app: &Router, run_id: &str) -> String {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/runs/{run_id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let run: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let status = run["status"].as_str().unwrap_or_default().to_string();
        if matches!(status.as_str(), "completed" | "failed" | "cancelled") {
            return status;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "run {run_id} did not reach a terminal status in time (last status: {status})"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn run_events_text(app: &Router, run_id: &str) -> String {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/runs/{run_id}/events?after=0"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    String::from_utf8(body.to_vec()).unwrap()
}

fn sse_event_payloads(text: &str, event: &str) -> Vec<serde_json::Value> {
    let mut payloads = Vec::new();
    for block in text.split("\n\n") {
        let mut is_match = false;
        let mut data = None;
        for line in block.lines() {
            if let Some(name) = line.strip_prefix("event: ") {
                is_match = name.trim() == event;
            } else if let Some(payload) = line.strip_prefix("data: ") {
                data = Some(payload.to_string());
            }
        }
        if !is_match {
            continue;
        }
        if let Some(data) = data
            && let Ok(value) = serde_json::from_str(&data)
        {
            payloads.push(value);
        }
    }
    payloads
}

/// Posts a message run, waits for it to complete, and rebuilds the
/// `{"user": ..., "assistant": ...}` JSON shape the old synchronous
/// complete endpoint returned (last user/assistant event payloads).
async fn run_message(
    app: &Router,
    conversation_id: Uuid,
    body: serde_json::Value,
) -> serde_json::Value {
    let response = post_message_run(app, conversation_id, body).await;
    let run_id = started_run_id(response).await;
    let status = wait_run_terminal(app, &run_id).await;
    assert_eq!(status, "completed", "run {run_id} finished as {status}");
    let text = run_events_text(app, &run_id).await;
    let user = sse_event_payloads(&text, "user")
        .pop()
        .expect("run replay should contain a user event");
    let assistant = sse_event_payloads(&text, "assistant")
        .pop()
        .expect("run replay should contain an assistant event");
    json!({ "user": user, "assistant": assistant })
}

#[tokio::test]
async fn sends_non_streaming_message_and_persists_chat() {
    let (app, _, _, conversation_id) = test_app().await;
    let value = run_message(
        &app,
        conversation_id,
        json!({ "content": "hello", "stream": false }),
    )
    .await;
    assert_eq!(
        value["assistant"]["content"],
        "test-model via Test Provider"
    );
    assert_eq!(
        value["assistant"]["conversation_id"],
        conversation_id.to_string()
    );
}

fn test_png_base64() -> String {
    use base64::Engine as _;

    base64::engine::general_purpose::STANDARD.encode(png_bytes())
}

#[tokio::test]
async fn steering_an_active_run_persists_attachments_and_sends_them_to_the_model() {
    let client = Arc::new(GatedChatClient {
        started: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
        calls: AtomicUsize::new(0),
        received: Mutex::new(Vec::new()),
    });
    let (app, _, _, conversation_id) = test_app_with_client(client.clone(), true).await;

    let response = post_message_run(
        &app,
        conversation_id,
        json!({ "content": "start", "stream": false }),
    )
    .await;
    let run_id = started_run_id(response).await;
    tokio::time::timeout(Duration::from_secs(30), client.started.notified())
        .await
        .expect("the first model turn should start");

    let steer_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/runs/{run_id}/steer"))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "content": "",
                        "attachments": [{
                            "id": "steer-image",
                            "name": "steer.png",
                            "media_type": "image/png",
                            "source_type": "base64",
                            "data": test_png_base64(),
                        }]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(steer_response.status(), StatusCode::OK);

    client.release.notify_one();
    let status = wait_run_terminal(&app, &run_id).await;
    assert_eq!(status, "completed");

    let text = run_events_text(&app, &run_id).await;
    let users = sse_event_payloads(&text, "user");
    let mut unique_users: Vec<serde_json::Value> = Vec::new();
    for user in users {
        if !unique_users
            .iter()
            .any(|existing| existing["id"] == user["id"])
        {
            unique_users.push(user);
        }
    }
    assert_eq!(
        unique_users.len(),
        2,
        "the run should replay the original and guided turns"
    );
    assert_eq!(unique_users[1]["content"], "");
    assert_eq!(
        unique_users[1]["attachments"].as_array().map(Vec::len),
        Some(1)
    );

    let calls = client.received.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert!(
        calls[1]
            .iter()
            .any(|message| message.role == ChatRole::User && message.attachments.len() == 1),
        "the guided image should be part of the next model request"
    );
}

#[tokio::test]
async fn streamed_tool_call_count_is_rejected_before_any_tool_runs() {
    let events = (0..9)
        .map(|index| StreamEvent::ToolCallStart {
            index,
            id: format!("call-{index}"),
            name: "execute_terminal".into(),
        })
        .collect();
    let (app, store, conversation) = streaming_test_app(vec![events]).await;
    let run = started_run_id(
        post_message_run(
            &app,
            conversation,
            json!({"content":"start", "stream":true}),
        )
        .await,
    )
    .await;
    assert_eq!(wait_run_terminal(&app, &run).await, "failed");
    assert!(
        run_events_text(&app, &run)
            .await
            .contains("tool call limit")
    );
    assert!(
        store
            .read_conversation_messages(conversation)
            .await
            .unwrap()
            .iter()
            .all(|message| message.role != ChatRole::Tool)
    );
}

#[tokio::test]
async fn streamed_file_tool_arguments_over_64k_are_written_without_truncation() {
    let content = "<section>课程内容 \"quoted\" \\ path</section>\n".repeat(4096);
    let arguments =
        json!({"operations":[{"type":"create", "path":"large-page.html", "content":content}]})
            .to_string();
    assert!(arguments.len() > 64 * 1024);
    let mut events = vec![StreamEvent::ToolCallStart {
        index: 0,
        id: "large-file".into(),
        name: "multi_file_operation".into(),
    }];
    let chars = arguments.chars().collect::<Vec<_>>();
    events.extend(
        chars
            .chunks(4096)
            .map(|chunk| StreamEvent::ToolCallArgsDelta {
                index: 0,
                arguments: chunk.iter().collect(),
            }),
    );
    events.push(StreamEvent::FinishedWithToolCalls);
    let (app, store, conversation) = streaming_test_app(vec![
        events,
        vec![
            StreamEvent::TextDelta("file created".into()),
            StreamEvent::Finished,
        ],
    ])
    .await;
    let run = started_run_id(
        post_message_run(
            &app,
            conversation,
            json!({"content":"create page", "stream":true}),
        )
        .await,
    )
    .await;
    assert_eq!(wait_run_terminal(&app, &run).await, "completed");
    let written =
        std::fs::read_to_string(store.terminal_workspace_dir.join("large-page.html")).unwrap();
    assert_eq!(written, content);
    let messages = store
        .read_conversation_messages(conversation)
        .await
        .unwrap();
    let persisted_call = messages
        .iter()
        .find_map(|message| message.tool_calls.as_ref())
        .unwrap();
    assert_eq!(persisted_call[0]["function"]["arguments"], arguments);
    assert!(
        messages
            .iter()
            .any(|message| message.role == ChatRole::Tool)
    );
}

#[tokio::test]
async fn non_streaming_file_tool_arguments_over_64k_are_written_without_truncation() {
    let content = "<main>课程内容 \"quoted\" \\ path</main>\n".repeat(4096);
    let arguments =
        json!({"operations":[{"type":"create", "path":"large-page.html", "content":content}]});
    assert!(arguments.to_string().len() > 64 * 1024);
    let (app, state, conversation, _, _) = scripted_test_app(vec![
        ChatCompletionOutput {
            content: String::new(),
            reasoning_content: String::new(),
            openai_response_items: Vec::new(),
            usage: Default::default(),
            tool_calls: vec![scripted_tool_call(
                "large-file",
                "multi_file_operation",
                arguments.clone(),
            )],
        },
        ChatCompletionOutput {
            content: "file created".into(),
            reasoning_content: String::new(),
            openai_response_items: Vec::new(),
            usage: Default::default(),
            tool_calls: Vec::new(),
        },
    ])
    .await;
    let run = started_run_id(
        post_message_run(
            &app,
            conversation,
            json!({"content":"create page", "stream":false}),
        )
        .await,
    )
    .await;
    assert_eq!(wait_run_terminal(&app, &run).await, "completed");
    assert_eq!(
        std::fs::read_to_string(state.store.terminal_workspace_dir.join("large-page.html"))
            .unwrap(),
        content
    );
    let messages = state
        .store
        .read_conversation_messages(conversation)
        .await
        .unwrap();
    let persisted_call = messages
        .iter()
        .find_map(|message| message.tool_calls.as_ref())
        .unwrap();
    assert_eq!(
        persisted_call[0]["function"]["arguments"],
        arguments.to_string()
    );
}

#[tokio::test]
async fn streamed_tool_arguments_are_bounded_before_execution() {
    let (app, store, conversation) = streaming_test_app(vec![vec![
        StreamEvent::ToolCallStart {
            index: 0,
            id: "call".into(),
            name: "execute_terminal".into(),
        },
        StreamEvent::ToolCallArgsDelta {
            index: 0,
            arguments: "x".repeat(crate::llm::types::MAX_TOOL_ARGUMENT_BYTES + 1),
        },
    ]])
    .await;
    let run = started_run_id(
        post_message_run(
            &app,
            conversation,
            json!({"content":"start", "stream":true}),
        )
        .await,
    )
    .await;
    assert_eq!(wait_run_terminal(&app, &run).await, "failed");
    assert!(
        run_events_text(&app, &run)
            .await
            .contains("tool arguments exceeded")
    );
    assert!(
        store
            .read_conversation_messages(conversation)
            .await
            .unwrap()
            .iter()
            .all(|message| message.role != ChatRole::Tool)
    );
}

#[tokio::test]
async fn streamed_response_items_have_an_aggregate_budget() {
    let events = (0..65)
        .map(|index| {
            StreamEvent::OpenAiResponseItem(json!({
                "id": format!("reasoning-{index}"), "type": "reasoning",
            }))
        })
        .collect();
    let (app, _, conversation) = streaming_test_app(vec![events]).await;
    let run = started_run_id(
        post_message_run(
            &app,
            conversation,
            json!({"content":"start", "stream":true}),
        )
        .await,
    )
    .await;
    assert_eq!(wait_run_terminal(&app, &run).await, "failed");
    assert!(
        run_events_text(&app, &run)
            .await
            .contains("response items exceeded")
    );
}

#[tokio::test]
async fn restarting_from_user_message_replaces_it_and_following_history() {
    let (app, _, _, conversation_id) = test_app().await;
    let kept = run_message(
        &app,
        conversation_id,
        json!({ "content": "keep this", "stream": false }),
    )
    .await;
    let kept_user_id = kept["user"]["id"].as_str().unwrap();
    let kept_assistant_id = kept["assistant"]["id"].as_str().unwrap();

    let first = run_message(
        &app,
        conversation_id,
        json!({ "content": "original", "stream": false }),
    )
    .await;
    let original_user_id = first["user"]["id"].as_str().unwrap();
    let original_assistant_id = first["assistant"]["id"].as_str().unwrap();

    run_message(
        &app,
        conversation_id,
        json!({
            "content": "edited",
            "stream": false,
            "restart_from_message_id": original_user_id,
        }),
    )
    .await;

    let history_response = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!(
                    "/api/conversations/{conversation_id}/messages/page?limit=200"
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(history_response.status(), StatusCode::OK);
    let history_body = to_bytes(history_response.into_body(), usize::MAX)
        .await
        .unwrap();
    let page: serde_json::Value = serde_json::from_slice(&history_body).unwrap();
    let history = page["messages"].as_array().unwrap();

    assert_eq!(history.len(), 4);
    assert_eq!(history[0]["role"], "user");
    assert_eq!(history[0]["content"], "keep this");
    assert_eq!(history[1]["role"], "assistant");
    assert_eq!(history[2]["role"], "user");
    assert_eq!(history[2]["content"], "edited");
    assert_eq!(history[3]["role"], "assistant");
    assert_eq!(history[0]["id"], kept_user_id);
    assert_eq!(history[1]["id"], kept_assistant_id);
    assert!(
        history
            .iter()
            .all(|message| message["id"] != original_user_id)
    );
    assert!(
        history
            .iter()
            .all(|message| message["id"] != original_assistant_id)
    );
}

#[tokio::test]
async fn quick_notes_are_searchable_versioned_and_independent_of_tasks() {
    let (app, _, _, _) = test_app().await;
    let root = "/api/quick-notes";
    let (_, before) = json_api_request(&app, "GET", "/api/tasks/summary", None).await;
    let (status, _) = json_api_request(&app, "POST", root, Some(json!({"content": "  "}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let content = format!("{}\n100%_折扣", "文".repeat(125_000));
    let (status, first) = json_api_request(&app, "POST", root, Some(json!({"content": content}))).await;
    assert_eq!(status, StatusCode::OK);
    assert!(first.get("status").is_none());
    let path = format!("{root}/{}", first["id"].as_str().unwrap());
    let (_, second) = json_api_request(&app, "POST", root, Some(json!({"title": "Ideas"}))).await;
    let (_, summary) = json_api_request(&app, "GET", "/api/tasks/summary", None).await;
    assert_eq!(summary["quick_notes"], 2);
    for key in ["total", "manual", "scheduled", "added_today"] {
        assert_eq!(summary[key], before[key]);
    }
    let (_, results) = json_api_request(&app, "GET", "/api/quick-notes?search=%25_", None).await;
    assert_eq!(results.as_array().unwrap().len(), 1);
    assert_eq!(results[0]["content"].as_str().unwrap().chars().count(), 400);
    let (_, loaded) = json_api_request(&app, "GET", &path, None).await;
    assert_eq!(loaded["content"], content);
    let original = format!("{path}?version=1");
    let title = "标题".repeat(120);
    let edit = json!({"title": title, "content": "first\nsecond"});
    let (status, changed) = json_api_request(&app, "PUT", &original, Some(edit.clone())).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(changed["version"], 2);
    assert_eq!(changed["title"], title);
    assert_eq!(changed["created_at"], first["created_at"]);
    let (_, page) = json_api_request(&app, "GET", "/api/quick-notes?limit=1&offset=1", None).await;
    assert_eq!(page[0]["id"], second["id"]);
    let (status, _) = json_api_request(&app, "PUT", &original, Some(edit)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = json_api_request(&app, "DELETE", &original, None).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = json_api_request(&app, "DELETE", &format!("{path}?version=2"), None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = json_api_request(&app, "GET", &path, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn task_creation_requires_executor_and_execution_preserves_source() {
    let (app, agent_id, _, conversation_id) = test_app().await;
    let (status, created) = json_api_request(
        &app,
        "POST",
        "/api/tasks",
        Some(json!({
            "title": "Prepare the release checklist",
            "executor_agent_id": agent_id,
            "notes": "Include rollback steps",
            "source_conversation_id": conversation_id
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(created["source"], "agent");
    assert!(created["created_at"].is_string());
    for field in ["due_at", "remind_at", "reminder_queued_at"] {
        assert!(created.get(field).is_none());
    }
    assert_eq!(created["source_conversation_id"], json!(conversation_id));
    let seq = created["seq"].as_i64().unwrap().to_string();

    let (status, tasks) = json_api_request(&app, "GET", "/api/tasks", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(tasks.as_array().unwrap().len(), 1);

    let path = format!("/api/tasks/{seq}");
    let (status, _) =
        json_api_request(&app, "POST", "/api/tasks", Some(json!({"title":"Memo"}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(created["kind"], "manual");
    let (status, run) = json_api_request(
        &app,
        "POST",
        &format!("/api/tasks/{seq}/runs"),
        Some(json!({"agent_id": agent_id})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(run["status"], "running");
    assert_ne!(run["conversation_id"], json!(conversation_id));

    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let run_status = loop {
        let (status, runs) =
            json_api_request(&app, "GET", &format!("/api/tasks/{seq}/runs"), None).await;
        assert_eq!(status, StatusCode::OK);
        let current = runs[0]["status"].as_str().unwrap_or_default().to_string();
        if current != "running" {
            break current;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "task run did not finish"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert_eq!(run_status, "completed");

    let (_, task) = json_api_request(&app, "GET", &format!("/api/tasks/{seq}"), None).await;
    assert_eq!(
        task, created,
        "a finished run must leave the task unchanged"
    );

    let (status, _) = json_api_request(
        &app,
        "PATCH",
        &path,
        Some(json!({"executor_agent_id":null})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    for view in ["inbox", "todo", "done"] {
        let (status, _) =
            json_api_request(&app, "GET", &format!("/api/tasks?view={view}"), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
}

#[tokio::test]
async fn manual_task_run_reuses_only_a_conversation_owned_by_the_executor() {
    let (app, agent_id, _, conversation_id) = test_app().await;
    let (status, task) = json_api_request(
        &app,
        "POST",
        "/api/tasks",
        Some(json!({"title": "Continue review", "executor_agent_id": agent_id, "execution_conversation_id":conversation_id})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(task["schedule"].is_null());
    let path = format!("/api/tasks/{}/runs", task["seq"]);
    let (status, _) = json_api_request(
        &app,
        "POST",
        &path,
        Some(json!({"agent_id": Uuid::new_v4(), "conversation_id": conversation_id})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, run) = json_api_request(&app, "POST", &path, Some(json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{run}");
    assert_eq!(run["conversation_id"], json!(conversation_id));
    assert_eq!(run["trigger_type"], "manual");
}

#[tokio::test]
async fn manual_tasks_reject_checkoff_and_allow_cancellation() {
    let client = Arc::new(GatedChatClient {
        started: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
        calls: AtomicUsize::new(0),
        received: Mutex::new(Vec::new()),
    });
    let (app, agent_id, _, _) = test_app_with_client(client.clone(), false).await;
    let (status, created) = json_api_request(
        &app,
        "POST",
        "/api/tasks",
        Some(json!({
            "title": "Run and cancel",
            "executor_agent_id": agent_id
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let task_id = created["seq"].as_i64().unwrap().to_string();

    let (status, run) = json_api_request(
        &app,
        "POST",
        &format!("/api/tasks/{task_id}/runs"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(run["status"], "running");
    let run_id = run["id"].as_str().unwrap().to_string();
    let (_, task) = json_api_request(&app, "GET", &format!("/api/tasks/{task_id}"), None).await;
    assert_eq!(task, created);
    let (status, _) = json_api_request(
        &app,
        "PATCH",
        &format!("/api/tasks/{task_id}"),
        Some(json!({"status": "done"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    tokio::time::timeout(Duration::from_secs(5), client.started.notified())
        .await
        .unwrap();
    let (status, cancelled) =
        json_api_request(&app, "POST", &format!("/api/tasks/{task_id}/cancel"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cancelled["id"], run_id);
    assert_eq!(cancelled["status"], "cancelled");

    let (_, task) = json_api_request(&app, "GET", &format!("/api/tasks/{task_id}"), None).await;
    assert_eq!(task, created);
    let (_, runs) =
        json_api_request(&app, "GET", &format!("/api/tasks/{task_id}/runs"), None).await;
    assert_eq!(runs[0]["status"], "cancelled");
    let (status, again) = json_api_request(
        &app,
        "POST",
        &format!("/api/tasks/{task_id}/runs/{run_id}/cancel"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(again["status"], "cancelled");
    let (status, _) =
        json_api_request(&app, "POST", &format!("/api/tasks/{task_id}/cancel"), None).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn task_run_with_group_executor_uses_group_conversation() {
    let (app, coordinator_id, _, _) = test_app().await;
    let (_, agents) = json_api_request(&app, "GET", "/api/agents", None).await;
    let builtin = agents
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["is_builtin"] == true)
        .unwrap();
    let (status, group) = json_api_request(
        &app,
        "POST",
        "/api/groups",
        Some(json!({
            "name": "Ops group",
            "coordinator_agent_id": coordinator_id,
            "member_ids": [builtin["id"]]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(group["coordinator_agent_id"], json!(coordinator_id));
    let group_id = group["id"].as_str().unwrap().to_string();

    let (status, created) = json_api_request(
        &app,
        "POST",
        "/api/tasks",
        Some(json!({
            "title": "Prepare the handoff",
            "executor_group_id": group_id
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(created["executor_group_id"], json!(group_id));
    assert!(created["executor_agent_id"].is_null());
    let task_id = created["seq"].as_i64().unwrap().to_string();

    let (status, run) = json_api_request(
        &app,
        "POST",
        &format!("/api/tasks/{task_id}/runs"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(run["group_id"], json!(group_id));
    assert_eq!(run["agent_id"], json!(coordinator_id));
    let conversation_id = run["conversation_id"].as_str().unwrap().to_string();

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let run_status = loop {
        let (status, runs) =
            json_api_request(&app, "GET", &format!("/api/tasks/{task_id}/runs"), None).await;
        assert_eq!(status, StatusCode::OK);
        let current = runs[0]["status"].as_str().unwrap_or_default().to_string();
        if current != "running" {
            break current;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "group task run did not finish"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert_eq!(run_status, "completed");
    let (status, conversations) = json_api_request(
        &app,
        "GET",
        &format!("/api/groups/{group_id}/conversations"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let conversations = conversations.as_array().unwrap();
    assert_eq!(conversations.len(), 1);
    assert_eq!(conversations[0]["id"], json!(conversation_id));

    let (_, task) = json_api_request(&app, "GET", &format!("/api/tasks/{task_id}"), None).await;
    assert_eq!(task, created);
}

#[tokio::test]
async fn task_cancel_stops_group_execution_without_changing_task() {
    let client = Arc::new(GatedChatClient {
        started: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
        calls: AtomicUsize::new(0),
        received: Mutex::new(Vec::new()),
    });
    let (app, agent_id, provider_id, _) = test_app_with_client(client.clone(), false).await;
    let (status, group) = json_api_request(
        &app,
        "POST",
        "/api/groups",
        Some(json!({"name": "Ops group", "member_ids": [agent_id]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let group_id = group["id"].as_str().unwrap().to_string();
    let coordinator_id = group["coordinator_agent_id"].as_str().unwrap().to_string();
    let (status, _) = json_api_request(
        &app,
        "PUT",
        &format!("/api/agents/{coordinator_id}"),
        Some(json!({"model_provider_id": provider_id, "model_id": "test-model"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, created) = json_api_request(
        &app,
        "POST",
        "/api/tasks",
        Some(json!({
            "title": "Run with group and cancel",
            "executor_group_id": group_id
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let task_id = created["seq"].as_i64().unwrap().to_string();

    let (status, run) = json_api_request(
        &app,
        "POST",
        &format!("/api/tasks/{task_id}/runs"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(run["group_id"], json!(group_id));
    tokio::time::timeout(Duration::from_secs(5), client.started.notified())
        .await
        .unwrap();
    let (status, cancelled) =
        json_api_request(&app, "POST", &format!("/api/tasks/{task_id}/cancel"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cancelled["status"], "cancelled");
    assert_eq!(cancelled["group_id"], json!(group_id));

    let (_, task) = json_api_request(&app, "GET", &format!("/api/tasks/{task_id}"), None).await;
    assert_eq!(task, created);
}

#[tokio::test]
async fn chatgpt_keeps_disabled_models_and_their_preferences() {
    let (app, _, api_id, _) = test_app().await;
    let payload = json!({
        "provider_type": "chatgpt_subscription", "name": "subscription",
        "base_url": "https://api.openai.com/v1", "models": ["a", "b"],
        "model_configs": [{"model_id": "b", "thinking": true}]
    });
    let (status, saved) =
        json_api_request(&app, "POST", "/api/model-providers", Some(payload)).await;
    assert_eq!(status, StatusCode::OK);
    let path = format!("/api/model-providers/{}", saved["id"].as_str().unwrap());
    for ids in [json!(["a"]), json!([]), json!(["b"])] {
        let update = json!({"models": ids});
        let (status, _) = json_api_request(&app, "PUT", &path, Some(update)).await;
        assert_eq!(status, StatusCode::OK);
        let (status, current) = json_api_request(&app, "GET", &path, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(current["models"], ids);
        assert_eq!(current["model_configs"], saved["model_configs"]);
        assert_eq!(current["model_configs"][1]["thinking"], true);
    }

    let api_path = format!("/api/model-providers/{api_id}");
    let empty = json!({"models": []});
    let (status, _) = json_api_request(&app, "PUT", &api_path, Some(empty)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn chatgpt_provider_authorization_is_scoped_and_handles_denial() {
    let (app, _, api_id, _) = test_app().await;
    let (status, _) = json_api_request(
        &app,
        "POST",
        &format!("/api/model-providers/{api_id}/chatgpt"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let payload = json!({"provider_type":"chatgpt_subscription","base_url":"https://api.openai.com/v1","name":"subscription","models":[]});
    let (status, saved) =
        json_api_request(&app, "POST", "/api/model-providers", Some(payload)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved["has_api_key"], false);
    let path = format!("/api/model-providers/{}", saved["id"].as_str().unwrap());
    for bad in [
        json!({"base_url":"https://example.org"}),
        json!({"api_keys":["key"]}),
        json!({"provider_type":"openai_compatible"}),
    ] {
        assert_eq!(
            json_api_request(&app, "PUT", &path, Some(bad)).await.0,
            StatusCode::BAD_REQUEST
        );
    }
    let auth = format!("{path}/chatgpt");
    let (status, start) = json_api_request(&app, "POST", &auth, None).await;
    assert_eq!(status, StatusCode::OK);
    let url = reqwest::Url::parse(start["url"].as_str().unwrap()).unwrap();
    assert_eq!(url.host_str(), Some("auth.openai.com"));
    let fields: std::collections::HashMap<_, _> = url.query_pairs().collect();
    let redirect = &fields["redirect_uri"];
    assert!(redirect.starts_with("http://127.0.0.1:"));
    let http = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap();
    let wrong = http
        .get(format!("{redirect}?state=wrong&error=access_denied"))
        .send()
        .await
        .unwrap();
    assert_eq!(wrong.status(), StatusCode::BAD_REQUEST);
    let state = &fields["state"];
    let denied = http
        .get(format!("{redirect}?state={state}&error=access_denied"))
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::OK);
    drop(http);
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let (_, current) = json_api_request(&app, "GET", &auth, None).await;
            if current["pending"] == false {
                assert_eq!(current["signed_in"], false);
                assert!(current["error"].as_str().unwrap().contains("declined"));
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        json_api_request(&app, "POST", &auth, None).await.0,
        StatusCode::OK
    );
    assert_eq!(
        json_api_request(&app, "POST", &format!("{auth}/cancel"), None)
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        json_api_request(&app, "GET", &auth, None).await.1["pending"],
        false
    );
}

#[tokio::test]
async fn lists_model_providers_without_secret() {
    let (app, _, provider_id, _) = test_app().await;
    let response = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/model-providers")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let provider = value
        .as_array()
        .unwrap()
        .iter()
        .find(|provider| provider["id"] == provider_id.to_string())
        .unwrap();
    assert_eq!(provider["provider_type"], "openai_compatible");
    assert_eq!(provider["has_api_key"], true);
    assert!(provider["api_key"].is_null());
}

#[tokio::test]
async fn lists_provider_models_through_registry() {
    let (app, _, provider_id, _) = test_app().await;
    let response = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/api/model-providers/{provider_id}/models"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(value, json!(["mock-model-a", "mock-model-b"]));
}

#[tokio::test]
async fn fetches_models_from_provider_draft() {
    let (app, _, _, _) = test_app().await;
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/model-providers/models")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "provider_type": "openai_compatible",
                        "base_url": "https://example.test/v1",
                        "api_key": "draft-key"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(value, json!(["mock-model-a", "mock-model-b"]));
}

#[tokio::test]
async fn streams_message_chunks_as_sse() {
    let (app, _, _, conversation_id) = test_app().await;
    let response = post_message_run(&app, conversation_id, json!({ "content": "hello" })).await;
    let run_id = started_run_id(response).await;
    assert_eq!(wait_run_terminal(&app, &run_id).await, "completed");

    let text = run_events_text(&app, &run_id).await;
    assert!(text.contains("event: assistant"));
    assert!(text.contains(r#"data: {"text":"mock\n\n"}"#));
    assert!(text.contains(r#""content":"mock\n\nstream""#));
    assert!(text.contains("event: done"));
}

#[tokio::test]
async fn message_run_completes_and_replays_events_without_an_initial_subscriber() {
    let (app, _, _, conversation_id) = test_app().await;
    let response = post_message_run(
        &app,
        conversation_id,
        json!({ "content": "keep running", "stream": true }),
    )
    .await;
    let run_id = started_run_id(response).await;
    assert_eq!(wait_run_terminal(&app, &run_id).await, "completed");

    let text = run_events_text(&app, &run_id).await;
    assert!(text.contains("event: delta"));
    assert!(text.contains(r#"data: {"text":"mock\n\n"}"#));
    assert!(text.contains(r#""content":"mock\n\nstream""#));
    assert!(text.contains("event: done"));
    assert!(text.contains("id: "));
}

pub(super) struct ScriptedChatClient {
    planning_requests: Mutex<Vec<Vec<ChatMessage>>>,
    outputs: std::sync::Mutex<std::collections::VecDeque<ChatCompletionOutput>>,
    complete_calls: std::sync::atomic::AtomicUsize,
}

impl ScriptedChatClient {
    fn new(outputs: Vec<ChatCompletionOutput>) -> Self {
        Self {
            planning_requests: Mutex::new(Vec::new()),
            outputs: std::sync::Mutex::new(outputs.into()),
            complete_calls: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}

#[async_trait]
impl ChatClient for ScriptedChatClient {
    async fn complete(
        &self,
        _agent: &Agent,
        _provider: &ModelProvider,
        messages: &[ChatMessage],
        _system_prompt: &str,
        _options: crate::llm::client::RequestOptions,
        tools: Option<Vec<ToolDefinition>>,
    ) -> AppResult<ChatCompletionOutput> {
        if let Some(list) = &tools {
            if list
                .iter()
                .any(|tool| tool.function.name == "task_planning")
            {
                self.planning_requests
                    .lock()
                    .unwrap()
                    .push(messages.to_vec());
            } else {
                // Three terminal tools, three web-search tools, and one Skill tool.
                assert_eq!(list.len(), 7);
            }
        }
        self.complete_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.outputs
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| crate::error::AppError::Llm("script exhausted".to_string()))
    }

    async fn stream(
        &self,
        _agent: &Agent,
        _provider: &ModelProvider,
        _messages: &[ChatMessage],
        _system_prompt: &str,
        _options: crate::llm::client::RequestOptions,
        _tools: Option<Vec<ToolDefinition>>,
    ) -> AppResult<ChatStream> {
        Ok(Box::pin(stream::iter(vec![Ok(StreamEvent::Finished)])))
    }

    async fn list_models(&self, _provider: &ModelProvider) -> AppResult<Vec<String>> {
        Ok(Vec::new())
    }
}

fn scripted_tool_call(
    id: &str,
    name: &str,
    arguments: serde_json::Value,
) -> crate::llm::types::ToolCall {
    crate::llm::types::ToolCall {
        id: id.to_string(),
        kind: "function".to_string(),
        function: crate::llm::types::ToolCallFunction {
            name: name.to_string(),
            arguments: arguments.to_string(),
        },
    }
}

pub(super) async fn scripted_test_app(
    outputs: Vec<ChatCompletionOutput>,
) -> (
    Router,
    AppState,
    Uuid,
    std::path::PathBuf,
    Arc<ScriptedChatClient>,
) {
    let root = tempfile::tempdir().unwrap().keep();
    let store = Arc::new(Store::new(&root).await.unwrap());
    let provider = store
        .create_model_provider(CreateModelProviderRequest {
            provider_type: ProviderType::OpenAiCompatible,
            name: "Scripted Provider".to_string(),
            base_url: "https://example.test/v1".to_string(),
            api_keys: vec!["test-key".to_string()],
            api_key_labels: vec![],
            key_strategy: Default::default(),
            models: vec!["test-model".to_string()],
            model_configs: Vec::new(),
            extra_body: serde_json::Value::Null,
            prompt_cache: Default::default(),
            cache_capabilities: None,
            proxy_url: None,
            image_generation_url: None,
            image_edit_url: None,
        })
        .await
        .unwrap();
    let agent = store
        .create_agent(CreateAgentRequest {
            name: "Tool Agent".to_string(),
            description: "Runs tools in tests.".to_string(),
            model_provider_id: provider.id,
            model_id: "test-model".to_string(),
            avatar_icon: Some("bot".to_string()),
            avatar_color: Some("#22c55e".to_string()),
        })
        .await
        .unwrap();
    let conversation = store
        .create_conversation(agent.id, CreateConversationRequest { title: None })
        .await
        .unwrap();
    let mut tools_config = crate::domain::AgentToolsConfig::default();
    tools_config.terminal.enabled = true;
    // These tests exercise terminal behavior independently of planning.
    tools_config.task_planning.enabled = false;
    tools_config.terminal.permission_mode = crate::domain::TerminalPermissionMode::FullAccess;
    tools_config.terminal.allowed_cwd_roots = vec![root.to_string_lossy().to_string()];
    store
        .update_agent_tools_config(agent.id, tools_config)
        .await
        .unwrap();

    let client = Arc::new(ScriptedChatClient::new(outputs));
    let environment_runtime = test_environment_runtime(&root);
    let mcp_manager = Arc::new(McpManager::new(store.clone(), environment_runtime.clone()));
    let skill_manager = Arc::new(
        crate::skills::SkillManager::new(store.clone())
            .await
            .unwrap(),
    );
    let state = AppState {
        api_security: ApiSecurity::disabled_for_tests(),
        store,
        llm_registry: Arc::new(MockLlmRegistry {
            client: client.clone(),
        }),
        llm_logger: Arc::new(LlmLogger::new(&root, false).unwrap()),
        terminal_manager: TerminalManager::new_for_tests(),
        approval_manager: Arc::new(ApprovalManager::new()),
        environment_runtime,
        coding_agent_runtime: test_coding_agent_runtime(&root),
        tool_registry: Arc::new(ToolRegistry::with_builtin_tools()),
        mcp_manager,
        skill_manager,
        run_manager: Arc::new(crate::app::run_manager::RunManager::new()),
    };
    (
        build_router(state.clone()),
        state,
        conversation.id,
        root,
        client,
    )
}

#[tokio::test]
async fn existing_conversation_reads_latest_agent_tools_config_on_next_run() {
    let (_, state, conversation_id, _, _) = scripted_test_app(Vec::new()).await;
    let agent_id = state
        .store
        .get_conversation(conversation_id)
        .await
        .unwrap()
        .agent_id;

    let mut config = state.store.read_agent_tools_config(agent_id).await.unwrap();
    config.terminal.enabled = false;
    state
        .store
        .update_agent_tools_config(agent_id, config)
        .await
        .unwrap();
    let first = crate::app::chat::prepare_chat(
        &state,
        conversation_id,
        "first turn",
        &[],
        crate::domain::ThinkingLevel::Off,
        None,
    )
    .await
    .unwrap();
    assert!(!first.tools_config.terminal.enabled);

    let mut config = state.store.read_agent_tools_config(agent_id).await.unwrap();
    config.terminal.enabled = true;
    state
        .store
        .update_agent_tools_config(agent_id, config)
        .await
        .unwrap();
    let second = crate::app::chat::prepare_chat(
        &state,
        conversation_id,
        "second turn",
        &[],
        crate::domain::ThinkingLevel::Off,
        None,
    )
    .await
    .unwrap();
    assert!(second.tools_config.terminal.enabled);
}

#[tokio::test]
async fn manual_compaction_uses_the_checkpoint_tail_without_a_synthetic_user_turn() {
    let (_, state, id, _, _) = scripted_test_app(Vec::new()).await;
    let prepared = chat::prepare_chat(
        &state,
        id,
        "covered",
        &[],
        crate::domain::ThinkingLevel::Off,
        None,
    )
    .await
    .unwrap();
    let covered = prepared.user_message;
    let tail = ChatMessage {
        id: Uuid::new_v4(),
        content: "recent".into(),
        ..covered.clone()
    };
    let checkpoint = crate::domain::ContextCheckpoint {
        summary: "archived summary".into(),
        covers_until_message_id: covered.id,
        created_at: chrono::Utc::now(),
        generation: 1,
        source_tokens_estimate: 50,
        task_plan_snapshot: None,
    };
    state
        .store
        .append_conversation_messages(id, &[covered, tail])
        .await
        .unwrap();
    state
        .store
        .write_context_checkpoint(id, checkpoint.clone())
        .await
        .unwrap();
    let prepared = chat::prepare_chat_context(&state, id, crate::domain::ThinkingLevel::Off)
        .await
        .unwrap();
    assert_eq!(prepared.checkpoint, Some(checkpoint));
    assert_eq!(prepared.messages_for_llm.len(), 2);
    assert!(
        prepared.messages_for_llm[0]
            .content
            .contains("archived summary")
    );
    assert_eq!(prepared.messages_for_llm[1].content, "recent");
}

#[tokio::test]
async fn skill_bodies_stay_out_of_default_system_prompt() {
    let (_, state, conversation_id, _, _) = scripted_test_app(Vec::new()).await;
    let prepared = crate::app::chat::prepare_chat(
        &state,
        conversation_id,
        "inspect the service",
        &[],
        crate::domain::ThinkingLevel::Off,
        None,
    )
    .await
    .unwrap();

    assert!(
        prepared
            .skill_snapshot
            .iter()
            .any(|skill| skill.name == "weiagentcli" && skill.is_builtin)
    );
    assert!(prepared.system_prompt.contains("<available_skills>"));
    assert!(prepared.system_prompt.contains("weiagentcli"));
    assert!(prepared.system_prompt.contains("WeiAgent Service Context"));
    assert!(
        prepared
            .system_prompt
            .contains("service-first installation workflow")
    );
    assert!(
        prepared
            .system_prompt
            .contains("weiagent skill install SOURCE")
    );
    assert!(
        prepared
            .system_prompt
            .contains("weiagent mcp add --file FILE")
    );
    assert!(
        prepared
            .system_prompt
            .contains("completion means the resource is installed")
    );
    assert!(
        !prepared
            .system_prompt
            .contains(include_str!("../skills/builtin/weiagentcli/SKILL.md"))
    );
    assert!(!prepared.system_prompt.contains("weiagent agent list"));
    assert!(
        !prepared
            .system_prompt
            .contains("WeiAgent Service Operations (Preloaded Skill)")
    );
}

#[tokio::test]
async fn builtin_skill_and_service_prompt_follow_terminal_setting() {
    let (_, state, conversation_id, _, _) = scripted_test_app(Vec::new()).await;
    let agent_id = state
        .store
        .get_conversation(conversation_id)
        .await
        .unwrap()
        .agent_id;

    let mut config = state.store.read_agent_tools_config(agent_id).await.unwrap();
    config.terminal.enabled = false;
    state
        .store
        .update_agent_tools_config(agent_id, config)
        .await
        .unwrap();

    let prepared = crate::app::chat::prepare_chat(
        &state,
        conversation_id,
        "inspect the service",
        &[],
        crate::domain::ThinkingLevel::Off,
        None,
    )
    .await
    .unwrap();
    assert!(
        !prepared
            .skill_snapshot
            .iter()
            .any(|skill| skill.name == "weiagentcli")
    );
    assert!(!prepared.system_prompt.contains("WeiAgent Service Context"));
    let error = match crate::app::chat::prepare_chat(
        &state,
        conversation_id,
        "/weiagentcli list agents",
        &[],
        crate::domain::ThinkingLevel::Off,
        None,
    )
    .await
    {
        Ok(_) => panic!("expected disabled built-in Skill command to be rejected"),
        Err(error) => error,
    };
    assert!(error.to_string().contains("not enabled for this Agent"));

    let mut config = state.store.read_agent_tools_config(agent_id).await.unwrap();
    config.terminal.enabled = true;
    state
        .store
        .update_agent_tools_config(agent_id, config)
        .await
        .unwrap();
    let prepared = crate::app::chat::prepare_chat(
        &state,
        conversation_id,
        "inspect the service",
        &[],
        crate::domain::ThinkingLevel::Off,
        None,
    )
    .await
    .unwrap();
    assert!(
        prepared
            .skill_snapshot
            .iter()
            .any(|skill| skill.name == "weiagentcli" && skill.is_builtin)
    );
    assert!(prepared.system_prompt.contains("WeiAgent Service Context"));
}

#[tokio::test]
async fn plan_mode_adds_a_non_execution_workflow_to_the_system_prompt() {
    let (_, state, conversation_id, _, _) = scripted_test_app(Vec::new()).await;
    let prepared = crate::app::chat::prepare_chat_plan_mode(
        &state,
        conversation_id,
        "design a migration",
        &[],
        crate::domain::ThinkingLevel::Off,
        None,
    )
    .await
    .unwrap();

    assert!(prepared.system_prompt.contains("## Plan Mode"));
    assert!(
        prepared
            .system_prompt
            .contains("MUST ask at least two focused clarification questions")
    );
    assert!(
        prepared
            .system_prompt
            .contains("Wait for the user's explicit approval")
    );
    assert!(
        prepared
            .system_prompt
            .contains("Execution begins only after")
    );
    assert!(!prepared.tools_config.task_planning.enabled);
    assert!(!prepared.system_prompt.contains("## Task Planning Policy"));
    assert!(prepared.system_prompt.contains("plan_mode_interaction"));
    assert!(prepared.tools_config.terminal.enabled);
    assert!(prepared.tools_config.web_search.enabled);
}

#[tokio::test]
async fn explicit_skill_command_loads_body_for_current_task_only() {
    let (_, state, conversation_id, _, _) = scripted_test_app(Vec::new()).await;
    let prepared = crate::app::chat::prepare_chat(
        &state,
        conversation_id,
        "/weiagentcli list agents",
        &[],
        crate::domain::ThinkingLevel::Off,
        None,
    )
    .await
    .unwrap();

    assert!(
        !prepared
            .system_prompt
            .contains(include_str!("../skills/builtin/weiagentcli/SKILL.md"))
    );
    assert!(prepared.messages_for_llm.iter().any(|message| {
        message.role == crate::domain::ChatRole::User
            && message
                .content
                .contains(include_str!("../skills/builtin/weiagentcli/SKILL.md"))
            && message.content.contains("Current task:\nlist agents")
    }));
}

fn delayed_echo_command() -> String {
    if cfg!(windows) {
        "ping -n 2 127.0.0.1 >NUL && echo background-finished".to_string()
    } else {
        "sleep 0.2; echo background-finished".to_string()
    }
}

#[tokio::test]
async fn planning_updates_after_compaction_only_append_to_the_model_request() {
    use crate::domain::{TaskPlanItem, TaskPlanItemStatus, ThinkingLevel};
    use crate::llm::protocol::{common::ProtocolAdapter, openai_responses::OpenAiResponsesAdapter};

    let answer = ChatCompletionOutput {
        content: "summary".into(),
        reasoning_content: String::new(),
        openai_response_items: Vec::new(),
        usage: Default::default(),
        tool_calls: Vec::new(),
    };
    let (app, state, id, _, client) = scripted_test_app(vec![answer.clone()]).await;
    let covered = chat::prepare_chat(&state, id, "start", &[], ThinkingLevel::Off, None)
        .await
        .unwrap()
        .user_message;
    let agent = covered.agent_id;
    state
        .store
        .append_conversation_messages(id, &[covered])
        .await
        .unwrap();
    let mut config = state.store.read_agent_tools_config(agent).await.unwrap();
    config.task_planning.enabled = true;
    state
        .store
        .update_agent_tools_config(agent, config)
        .await
        .unwrap();
    let plan = state
        .store
        .create_task_plan(
            id,
            Some("check both steps".into()),
            vec![
                TaskPlanItem {
                    step: "first".into(),
                    status: TaskPlanItemStatus::InProgress,
                },
                TaskPlanItem {
                    step: "second".into(),
                    status: TaskPlanItemStatus::Pending,
                },
            ],
        )
        .await
        .unwrap();
    let (status, _) = json_api_request(
        &app,
        "POST",
        &format!("/api/conversations/{id}/context-compress"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let call = |call_id, args| ChatCompletionOutput {
        content: String::new(),
        tool_calls: vec![scripted_tool_call(call_id, "task_planning", args)],
        ..answer.clone()
    };
    let complete = |item| {
        json!({
            "action": "set_status", "planning_id": plan.public_id(),
            "item": item, "status": "completed"
        })
    };
    client.outputs.lock().unwrap().extend([
        call("update", complete(1)),
        call("finish", complete(2)),
        call(
            "create",
            json!({
                "action": "create", "explanation": "new task",
                "plan": [{"step": "third", "status": "in_progress"}]
            }),
        ),
        answer.clone(),
    ]);
    run_message(&app, id, json!({"content":"continue","stream":false})).await;
    let mut replay = chat::prepare_chat(&state, id, "next", &[], ThinkingLevel::Off, None)
        .await
        .unwrap();

    // Project both live history and the reloaded turn through the same wire
    // format as a subscription request, including its developer message.
    replay.agent.model_id = "gpt-6.3-astra".into();
    replay.provider.provider_type = ProviderType::ChatGptSubscription;
    let wire_input = |messages: &[ChatMessage]| {
        OpenAiResponsesAdapter
            .build_request(
                &replay.agent,
                &replay.provider,
                messages,
                true,
                &replay.system_prompt,
                &serde_json::Value::Null,
                state.tool_registry.definitions(&replay.tools_config),
                None,
            )
            .unwrap()["input"]
            .as_array()
            .unwrap()
            .clone()
    };
    let requests = client.planning_requests.lock().unwrap();
    let inputs: Vec<_> = requests
        .iter()
        .map(|messages| wire_input(messages))
        .collect();
    assert_eq!(inputs.len(), 4);
    assert!(
        inputs[0][1]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("current_step: first")
    );
    for (pair, active) in inputs.windows(2).zip([true, false, true]) {
        assert_eq!(pair[1].len(), pair[0].len() + 2);
        assert!(pair[1].starts_with(&pair[0]));
        let tool = pair[1].last().unwrap();
        assert_eq!(tool["type"], "function_call_output");
        let result: serde_json::Value =
            serde_json::from_str(tool["output"].as_str().unwrap()).unwrap();
        let stdout: serde_json::Value =
            serde_json::from_str(result["stdout"].as_str().unwrap()).unwrap();
        assert_eq!(stdout["active"], active);
    }
    assert!(wire_input(&replay.messages_for_llm).starts_with(&inputs[3]));
}

#[tokio::test]
async fn complete_endpoint_runs_multiple_tool_rounds() {
    let outputs = vec![
        ChatCompletionOutput {
            content: String::new(),
            reasoning_content: String::new(),
            openai_response_items: Vec::new(),
            usage: Default::default(),
            tool_calls: vec![scripted_tool_call(
                "call-1",
                "execute_terminal",
                json!({"command": "echo first"}),
            )],
        },
        ChatCompletionOutput {
            content: String::new(),
            reasoning_content: String::new(),
            openai_response_items: Vec::new(),
            usage: Default::default(),
            tool_calls: vec![scripted_tool_call(
                "call-2",
                "execute_terminal",
                json!({"command": "echo second"}),
            )],
        },
        ChatCompletionOutput {
            content: "all tool rounds completed".to_string(),
            reasoning_content: String::new(),
            openai_response_items: Vec::new(),
            usage: Default::default(),
            tool_calls: Vec::new(),
        },
    ];
    let (app, state, conversation_id, _, client) = scripted_test_app(outputs).await;
    let value = run_message(
        &app,
        conversation_id,
        json!({"content": "run tools", "stream": false}),
    )
    .await;
    assert_eq!(value["assistant"]["content"], "all tool rounds completed");
    assert_eq!(
        client
            .complete_calls
            .load(std::sync::atomic::Ordering::SeqCst),
        3
    );
    let messages = state
        .store
        .read_conversation_messages(conversation_id)
        .await
        .unwrap();
    assert_eq!(messages.len(), 6);
    assert_eq!(
        messages
            .iter()
            .filter(|message| message.role == crate::domain::ChatRole::Tool)
            .count(),
        2
    );
}

#[tokio::test]
async fn llm_error_after_tool_result_is_persisted_as_failed_assistant_message() {
    let outputs = vec![ChatCompletionOutput {
        content: String::new(),
        reasoning_content: String::new(),
        openai_response_items: Vec::new(),
        usage: Default::default(),
        tool_calls: vec![scripted_tool_call(
            "call-before-error",
            "execute_terminal",
            json!({"command": "echo before-error"}),
        )],
    }];
    let (app, state, conversation_id, _, _) = scripted_test_app(outputs).await;

    let response = post_message_run(
        &app,
        conversation_id,
        json!({"content": "run then fail", "stream": false}),
    )
    .await;
    let run_id = started_run_id(response).await;
    assert_eq!(wait_run_terminal(&app, &run_id).await, "failed");
    let text = run_events_text(&app, &run_id).await;
    assert!(text.contains("event: assistant"));
    assert!(text.contains("\"status\":\"failed\""));
    assert!(text.contains("Agent run stopped"));
    assert!(text.contains("event: error"));

    let messages = state
        .store
        .read_conversation_messages(conversation_id)
        .await
        .unwrap();
    let failure = messages.last().unwrap();
    assert_eq!(failure.role, crate::domain::ChatRole::Assistant);
    assert_eq!(failure.status, crate::domain::ChatMessageStatus::Failed);
    assert!(failure.content.contains("script exhausted"));
}

#[tokio::test]
async fn invalid_tool_arguments_still_emit_a_tool_card_and_result() {
    let outputs = vec![
        ChatCompletionOutput {
            content: String::new(),
            reasoning_content: String::new(),
            openai_response_items: Vec::new(),
            usage: Default::default(),
            tool_calls: vec![crate::llm::types::ToolCall {
                id: "invalid-args-call".to_string(),
                kind: "function".to_string(),
                function: crate::llm::types::ToolCallFunction {
                    name: "execute_terminal".to_string(),
                    arguments: "{\"command\":".to_string(),
                },
            }],
        },
        ChatCompletionOutput {
            content: "handled invalid arguments".to_string(),
            reasoning_content: String::new(),
            openai_response_items: Vec::new(),
            usage: Default::default(),
            tool_calls: Vec::new(),
        },
    ];
    let (app, _, conversation_id, _, _) = scripted_test_app(outputs).await;
    let response = post_message_run(
        &app,
        conversation_id,
        json!({"content": "run invalid tool", "stream": false}),
    )
    .await;
    let run_id = started_run_id(response).await;
    assert_eq!(wait_run_terminal(&app, &run_id).await, "completed");
    let text = run_events_text(&app, &run_id).await;
    assert!(text.contains("event: tool_call"));
    assert!(text.contains("invalid-args-call"));
    assert!(text.contains("event: tool_result"));
    assert!(text.contains("Invalid tool arguments"));
    assert!(text.contains("event: done"));
}

#[tokio::test]
async fn timeout_moves_process_to_background_and_captures_output() {
    let outputs = vec![
        ChatCompletionOutput {
            content: String::new(),
            reasoning_content: String::new(),
            openai_response_items: Vec::new(),
            usage: Default::default(),
            tool_calls: vec![scripted_tool_call(
                "call-background",
                "execute_terminal",
                json!({"command": delayed_echo_command(), "timeout_ms": 10}),
            )],
        },
        ChatCompletionOutput {
            content: "background process started".to_string(),
            reasoning_content: String::new(),
            openai_response_items: Vec::new(),
            usage: Default::default(),
            tool_calls: Vec::new(),
        },
    ];
    let (app, state, conversation_id, _, _) = scripted_test_app(outputs).await;
    run_message(
        &app,
        conversation_id,
        json!({"content": "start background", "stream": false}),
    )
    .await;
    let messages = state
        .store
        .read_conversation_messages(conversation_id)
        .await
        .unwrap();
    let tool_message = messages
        .iter()
        .find(|message| message.role == crate::domain::ChatRole::Tool)
        .unwrap();
    let result: serde_json::Value = serde_json::from_str(&tool_message.content).unwrap();
    assert_eq!(result["status"], "running");
    let process_id = result["process_id"].as_str().unwrap();
    let agent_id = state
        .store
        .get_conversation(conversation_id)
        .await
        .unwrap()
        .agent_id;

    let mut process = None;
    for _ in 0..40 {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/tools/processes/{process_id}?agent_id={agent_id}"
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
        if value["status"] != "running" {
            process = Some(value);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let process = process.expect("background process did not finish");
    assert_eq!(process["status"], "completed");
    assert!(
        process["stdout"]
            .as_str()
            .unwrap()
            .contains("background-finished")
    );
}

#[tokio::test]
async fn always_approve_persists_and_skips_future_approval() {
    let command = "echo approve-me";
    let outputs = vec![
        ChatCompletionOutput {
            content: String::new(),
            reasoning_content: String::new(),
            openai_response_items: Vec::new(),
            usage: Default::default(),
            tool_calls: vec![scripted_tool_call(
                "call-approval-1",
                "execute_terminal",
                json!({
                    "command": command,
                    "sandbox_permissions": "require_escalated",
                    "justification": "test full host access"
                }),
            )],
        },
        ChatCompletionOutput {
            content: "approved once".to_string(),
            reasoning_content: String::new(),
            openai_response_items: Vec::new(),
            usage: Default::default(),
            tool_calls: Vec::new(),
        },
        ChatCompletionOutput {
            content: String::new(),
            reasoning_content: String::new(),
            openai_response_items: Vec::new(),
            usage: Default::default(),
            tool_calls: vec![scripted_tool_call(
                "call-approval-2",
                "execute_terminal",
                json!({
                    "command": command,
                    "sandbox_permissions": "require_escalated",
                    "justification": "test remembered full host access"
                }),
            )],
        },
        ChatCompletionOutput {
            content: "approved permanently".to_string(),
            reasoning_content: String::new(),
            openai_response_items: Vec::new(),
            usage: Default::default(),
            tool_calls: Vec::new(),
        },
    ];
    let (app, state, conversation_id, _, _) = scripted_test_app(outputs).await;
    let agent_id = state
        .store
        .get_conversation(conversation_id)
        .await
        .unwrap()
        .agent_id;
    let mut config = state.store.read_agent_tools_config(agent_id).await.unwrap();
    config.terminal.enabled = true;
    config
        .terminal
        .approval_grants
        .retain(|grant| grant.command != command);
    config.terminal.permission_mode = crate::domain::TerminalPermissionMode::RequestApproval;
    state
        .store
        .update_agent_tools_config(agent_id, config)
        .await
        .unwrap();

    let first_run = post_message_run(
        &app,
        conversation_id,
        json!({"content": "approve", "stream": false}),
    )
    .await;
    let first_run_id = started_run_id(first_run).await;
    for _ in 0..3000 {
        if state.approval_manager.pending_count() == 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(state.approval_manager.pending_count(), 1);
    let approval_id = state
        .approval_manager
        .resolve_for_test_id()
        .expect("missing approval id");
    let duplicate_approval_id = approval_id.clone();
    let approval_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/tools/approve")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "approval_id": approval_id,
                        "agent_id": agent_id,
                        "decision": "always_approve"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(approval_response.status(), StatusCode::OK);
    let duplicate_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/tools/approve")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "approval_id": duplicate_approval_id,
                        "agent_id": agent_id,
                        "decision": "always_approve"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(duplicate_response.status(), StatusCode::OK);
    let duplicate_body = to_bytes(duplicate_response.into_body(), usize::MAX)
        .await
        .unwrap();
    let duplicate_value: serde_json::Value = serde_json::from_slice(&duplicate_body).unwrap();
    assert_eq!(duplicate_value["status"], "always_approved");
    assert_eq!(wait_run_terminal(&app, &first_run_id).await, "completed");
    let first_text = run_events_text(&app, &first_run_id).await;
    assert!(first_text.contains("event: approval_required"));
    assert!(first_text.contains("event: done"));

    let stored = state.store.read_agent_tools_config(agent_id).await.unwrap();
    assert!(stored.terminal.approval_grants.iter().any(|grant| {
        grant.command == command
            && grant.permission_mode == crate::domain::TerminalPermissionMode::RequestApproval
    }));

    let second_run = post_message_run(
        &app,
        conversation_id,
        json!({"content": "again", "stream": false}),
    )
    .await;
    let second_run_id = started_run_id(second_run).await;
    assert_eq!(wait_run_terminal(&app, &second_run_id).await, "completed");
    let second_text = run_events_text(&app, &second_run_id).await;
    assert!(!second_text.contains("event: approval_required"));
    assert!(second_text.contains("event: done"));
}
#[tokio::test]
async fn permission_mode_switch_does_not_change_active_run() {
    let command = "echo frozen-permission";
    let outputs = vec![
        ChatCompletionOutput {
            content: String::new(),
            reasoning_content: String::new(),
            openai_response_items: Vec::new(),
            usage: Default::default(),
            tool_calls: vec![scripted_tool_call(
                "call-frozen-1",
                "execute_terminal",
                json!({
                    "command": command,
                    "sandbox_permissions": "require_escalated",
                    "justification": "needs full host access"
                }),
            )],
        },
        ChatCompletionOutput {
            content: String::new(),
            reasoning_content: String::new(),
            openai_response_items: Vec::new(),
            usage: Default::default(),
            tool_calls: vec![scripted_tool_call(
                "call-frozen-2",
                "execute_terminal",
                json!({
                    "command": command,
                    "sandbox_permissions": "require_escalated",
                    "justification": "still needs full host access"
                }),
            )],
        },
        ChatCompletionOutput {
            content: "frozen config applied".to_string(),
            reasoning_content: String::new(),
            openai_response_items: Vec::new(),
            usage: Default::default(),
            tool_calls: Vec::new(),
        },
    ];
    let (app, state, conversation_id, _, _) = scripted_test_app(outputs).await;
    let agent_id = state
        .store
        .get_conversation(conversation_id)
        .await
        .unwrap()
        .agent_id;
    let mut config = state.store.read_agent_tools_config(agent_id).await.unwrap();
    config.terminal.enabled = true;
    config.terminal.permission_mode = crate::domain::TerminalPermissionMode::RequestApproval;
    state
        .store
        .update_agent_tools_config(agent_id, config)
        .await
        .unwrap();

    let run_response = post_message_run(
        &app,
        conversation_id,
        json!({"content": "frozen config", "stream": false}),
    )
    .await;
    let run_id = started_run_id(run_response).await;

    for _ in 0..3000 {
        if state.approval_manager.pending_count() == 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(state.approval_manager.pending_count(), 1);

    let mut config = state.store.read_agent_tools_config(agent_id).await.unwrap();
    config.terminal.permission_mode = crate::domain::TerminalPermissionMode::FullAccess;
    state
        .store
        .update_agent_tools_config(agent_id, config)
        .await
        .unwrap();

    tokio::time::sleep(std::time::Duration::from_millis(350)).await;
    assert_eq!(state.approval_manager.pending_count(), 1);
    let approval_id = state.approval_manager.resolve_for_test_id().unwrap();
    assert!(matches!(
        state.approval_manager.resolve(
            &approval_id,
            agent_id,
            crate::domain::ApprovalDecision::Approve,
        ),
        crate::tools::approval::ApprovalResolution::Resolved(_)
    ));

    for _ in 0..3000 {
        if state.approval_manager.pending_count() == 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(state.approval_manager.pending_count(), 1);
    let approval_id = state.approval_manager.resolve_for_test_id().unwrap();
    assert!(matches!(
        state.approval_manager.resolve(
            &approval_id,
            agent_id,
            crate::domain::ApprovalDecision::Approve,
        ),
        crate::tools::approval::ApprovalResolution::Resolved(_)
    ));

    assert_eq!(wait_run_terminal(&app, &run_id).await, "completed");
    let text = run_events_text(&app, &run_id).await;
    assert!(text.contains("event: approval_required"));
    assert!(text.contains("event: done"));
    assert!(text.contains("frozen config applied"));
    assert_eq!(
        text.matches("event: approval_required").count(),
        2,
        "expected both tool calls to use the original approval mode: {text}"
    );
    assert_eq!(state.approval_manager.pending_count(), 0);
}

#[tokio::test]
async fn invalid_escalation_is_reported_without_starting_a_process() {
    let outputs = vec![
        ChatCompletionOutput {
            content: String::new(),
            reasoning_content: String::new(),
            openai_response_items: Vec::new(),
            usage: Default::default(),
            tool_calls: vec![scripted_tool_call(
                "call-blocked",
                "execute_terminal",
                json!({
                    "command": "echo invalid",
                    "sandbox_permissions": "require_escalated"
                }),
            )],
        },
        ChatCompletionOutput {
            content: "invalid escalation rejected".to_string(),
            reasoning_content: String::new(),
            openai_response_items: Vec::new(),
            usage: Default::default(),
            tool_calls: Vec::new(),
        },
    ];
    let (app, state, conversation_id, _, _) = scripted_test_app(outputs).await;
    let agent_id = state
        .store
        .get_conversation(conversation_id)
        .await
        .unwrap()
        .agent_id;
    let mut config = state.store.read_agent_tools_config(agent_id).await.unwrap();
    config.terminal.enabled = true;
    config.terminal.permission_mode = crate::domain::TerminalPermissionMode::RequestApproval;
    state
        .store
        .update_agent_tools_config(agent_id, config)
        .await
        .unwrap();
    let response = post_message_run(
        &app,
        conversation_id,
        json!({"content": "unsafe", "stream": false}),
    )
    .await;
    let run_id = started_run_id(response).await;
    assert_eq!(wait_run_terminal(&app, &run_id).await, "completed");
    let text = run_events_text(&app, &run_id).await;
    assert!(text.contains("event: tool_result"));
    assert!(text.contains("justification is required"));
    assert!(state.terminal_manager.list(None).await.is_empty());
}

#[tokio::test]
async fn model_can_start_and_stop_an_explicit_background_process() {
    let command = if cfg!(windows) {
        "ping -n 10 127.0.0.1 >NUL".to_string()
    } else {
        "sleep 5".to_string()
    };
    let outputs = vec![
        ChatCompletionOutput {
            content: String::new(),
            reasoning_content: String::new(),
            openai_response_items: Vec::new(),
            usage: Default::default(),
            tool_calls: vec![scripted_tool_call(
                "call-explicit-background",
                "execute_terminal",
                json!({"command": command, "background": true, "timeout_ms": 5000}),
            )],
        },
        ChatCompletionOutput {
            content: "service started".to_string(),
            reasoning_content: String::new(),
            openai_response_items: Vec::new(),
            usage: Default::default(),
            tool_calls: Vec::new(),
        },
    ];
    let (app, state, conversation_id, _, _) = scripted_test_app(outputs).await;
    run_message(
        &app,
        conversation_id,
        json!({"content": "start service", "stream": false}),
    )
    .await;
    let messages = state
        .store
        .read_conversation_messages(conversation_id)
        .await
        .unwrap();
    let result: serde_json::Value = serde_json::from_str(
        &messages
            .iter()
            .find(|message| message.role == crate::domain::ChatRole::Tool)
            .unwrap()
            .content,
    )
    .unwrap();
    let process_id = result["process_id"].as_str().unwrap();
    let agent_id = state
        .store
        .get_conversation(conversation_id)
        .await
        .unwrap()
        .agent_id;
    let stop_response = app
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!(
                    "/api/tools/processes/{process_id}?agent_id={agent_id}"
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(stop_response.status(), StatusCode::OK);
    let body = to_bytes(stop_response.into_body(), usize::MAX)
        .await
        .unwrap();
    let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_ne!(value["status"], "running");
}
struct StreamingToolClient {
    streams: std::sync::Mutex<std::collections::VecDeque<Vec<StreamEvent>>>,
}

#[async_trait]
impl ChatClient for StreamingToolClient {
    async fn complete(
        &self,
        _agent: &Agent,
        _provider: &ModelProvider,
        _messages: &[ChatMessage],
        _system_prompt: &str,
        _options: crate::llm::client::RequestOptions,
        _tools: Option<Vec<ToolDefinition>>,
    ) -> AppResult<ChatCompletionOutput> {
        Err(crate::error::AppError::Llm(
            "complete was not expected".to_string(),
        ))
    }

    async fn stream(
        &self,
        _agent: &Agent,
        _provider: &ModelProvider,
        _messages: &[ChatMessage],
        _system_prompt: &str,
        _options: crate::llm::client::RequestOptions,
        tools: Option<Vec<ToolDefinition>>,
    ) -> AppResult<ChatStream> {
        // Three terminal tools, three web-search tools, and one Skill tool.
        assert_eq!(tools.as_ref().map(Vec::len), Some(7));
        let events =
            self.streams.lock().unwrap().pop_front().ok_or_else(|| {
                crate::error::AppError::Llm("stream script exhausted".to_string())
            })?;
        Ok(Box::pin(stream::iter(events.into_iter().map(Ok))))
    }

    async fn list_models(&self, _provider: &ModelProvider) -> AppResult<Vec<String>> {
        Ok(Vec::new())
    }
}

async fn streaming_test_app(streams: Vec<Vec<StreamEvent>>) -> (Router, Arc<Store>, Uuid) {
    let root = tempfile::tempdir().unwrap().keep();
    let store = Arc::new(Store::new(&root).await.unwrap());
    let provider = store
        .create_model_provider(CreateModelProviderRequest {
            provider_type: ProviderType::OpenAiCompatible,
            name: "Streaming Provider".to_string(),
            base_url: "https://example.test/v1".to_string(),
            api_keys: vec!["test-key".to_string()],
            api_key_labels: vec![],
            key_strategy: Default::default(),
            models: vec!["test-model".to_string()],
            model_configs: Vec::new(),
            extra_body: serde_json::Value::Null,
            prompt_cache: Default::default(),
            cache_capabilities: None,
            proxy_url: None,
            image_generation_url: None,
            image_edit_url: None,
        })
        .await
        .unwrap();
    let agent = store
        .create_agent(CreateAgentRequest {
            name: "Streaming Tool Agent".to_string(),
            description: "Runs streaming tool tests.".to_string(),
            model_provider_id: provider.id,
            model_id: "test-model".to_string(),
            avatar_icon: Some("bot".to_string()),
            avatar_color: Some("#22c55e".to_string()),
        })
        .await
        .unwrap();
    let conversation = store
        .create_conversation(agent.id, CreateConversationRequest { title: None })
        .await
        .unwrap();
    let mut tools_config = crate::domain::AgentToolsConfig::default();
    tools_config.terminal.enabled = true;
    // These tests exercise streaming terminal behavior independently of planning.
    tools_config.task_planning.enabled = false;
    tools_config.terminal.permission_mode = crate::domain::TerminalPermissionMode::FullAccess;
    tools_config.terminal.allowed_cwd_roots = vec![root.to_string_lossy().to_string()];
    store
        .update_agent_tools_config(agent.id, tools_config)
        .await
        .unwrap();
    let client = Arc::new(StreamingToolClient {
        streams: std::sync::Mutex::new(streams.into()),
    });
    let environment_runtime = test_environment_runtime(&root);
    let mcp_manager = Arc::new(McpManager::new(store.clone(), environment_runtime.clone()));
    let skill_manager = Arc::new(
        crate::skills::SkillManager::new(store.clone())
            .await
            .unwrap(),
    );
    let state = AppState {
        api_security: ApiSecurity::disabled_for_tests(),
        store: store.clone(),
        llm_registry: Arc::new(MockLlmRegistry { client }),
        llm_logger: Arc::new(LlmLogger::new(&root, false).unwrap()),
        terminal_manager: TerminalManager::new_for_tests(),
        approval_manager: Arc::new(ApprovalManager::new()),
        environment_runtime,
        coding_agent_runtime: test_coding_agent_runtime(&root),
        tool_registry: Arc::new(ToolRegistry::with_builtin_tools()),
        mcp_manager,
        skill_manager,
        run_manager: Arc::new(crate::app::run_manager::RunManager::new()),
    };
    (build_router(state), store, conversation.id)
}

#[tokio::test]
async fn tool_budget_triggers_final_summary_without_tools() {
    let outputs = vec![
        ChatCompletionOutput {
            content: String::new(),
            reasoning_content: String::new(),
            openai_response_items: Vec::new(),
            usage: Default::default(),
            tool_calls: vec![scripted_tool_call(
                "call-budget-1",
                "execute_terminal",
                json!({"command": "echo one"}),
            )],
        },
        ChatCompletionOutput {
            content: String::new(),
            reasoning_content: String::new(),
            openai_response_items: Vec::new(),
            usage: Default::default(),
            tool_calls: vec![scripted_tool_call(
                "call-budget-2",
                "execute_terminal",
                json!({"command": "echo two"}),
            )],
        },
        ChatCompletionOutput {
            content: "budget summary ready".to_string(),
            reasoning_content: String::new(),
            openai_response_items: Vec::new(),
            usage: Default::default(),
            tool_calls: Vec::new(),
        },
    ];
    let (app, state, conversation_id, _, client) = scripted_test_app(outputs).await;
    let agent_id = state
        .store
        .get_conversation(conversation_id)
        .await
        .unwrap()
        .agent_id;
    let mut config = state.store.read_agent_tools_config(agent_id).await.unwrap();
    config.max_llm_iterations = 2;
    state
        .store
        .update_agent_tools_config(agent_id, config)
        .await
        .unwrap();

    let value = run_message(
        &app,
        conversation_id,
        json!({"content": "hit budget", "stream": false}),
    )
    .await;
    assert_eq!(value["assistant"]["content"], "budget summary ready");
    assert_eq!(
        client
            .complete_calls
            .load(std::sync::atomic::Ordering::SeqCst),
        3
    );
    let messages = state
        .store
        .read_conversation_messages(conversation_id)
        .await
        .unwrap();
    assert_eq!(
        messages
            .iter()
            .filter(|message| message.role == crate::domain::ChatRole::Tool)
            .count(),
        2
    );
    assert_eq!(messages.last().unwrap().content, "budget summary ready");
}

#[tokio::test]
async fn streaming_function_call_runs_tool_and_streams_final_answer() {
    let arguments = json!({"command": "echo streamed-tool"}).to_string();
    let (app, store, conversation_id) = streaming_test_app(vec![
        vec![
            StreamEvent::ToolCallStart {
                index: 0,
                id: "stream-call".to_string(),
                name: "execute_terminal".to_string(),
            },
            StreamEvent::ToolCallArgsDelta {
                index: 0,
                arguments,
            },
            StreamEvent::FinishedWithToolCalls,
        ],
        vec![
            StreamEvent::TextDelta("streamed ".to_string()),
            StreamEvent::TextDelta("final".to_string()),
            StreamEvent::Finished,
        ],
    ])
    .await;
    let response = post_message_run(
        &app,
        conversation_id,
        json!({"content": "stream a tool", "stream": true}),
    )
    .await;
    let run_id = started_run_id(response).await;
    assert_eq!(wait_run_terminal(&app, &run_id).await, "completed");
    let text = run_events_text(&app, &run_id).await;
    assert!(text.contains("event: phase"));
    assert!(text.contains("\"phase\":\"waiting_for_model\""));
    assert!(text.contains("\"phase\":\"executing_tool\""));
    assert!(text.contains("event: tool_call"));
    assert!(text.contains("event: tool_result"));
    assert!(text.contains("streamed final"));
    assert!(text.contains("event: done"));
    let messages = store
        .read_conversation_messages(conversation_id)
        .await
        .unwrap();
    assert_eq!(
        messages
            .iter()
            .filter(|message| message.role == crate::domain::ChatRole::Tool)
            .count(),
        1
    );
    assert_eq!(messages.last().unwrap().content, "streamed final");
}

#[tokio::test]
async fn streaming_response_preserves_opaque_reasoning_items() {
    let reasoning_item = json!({
        "id": "rs-stream",
        "type": "reasoning",
        "summary": [],
        "encrypted_content": "opaque-stream-state"
    });
    let (app, store, conversation_id) = streaming_test_app(vec![vec![
        StreamEvent::OpenAiResponseItem(reasoning_item.clone()),
        StreamEvent::TextDelta("final answer".to_string()),
        StreamEvent::Finished,
    ]])
    .await;
    let response = post_message_run(
        &app,
        conversation_id,
        json!({"content": "keep reasoning", "stream": true}),
    )
    .await;
    let run_id = started_run_id(response).await;
    assert_eq!(wait_run_terminal(&app, &run_id).await, "completed");
    let event_text = run_events_text(&app, &run_id).await;
    assert!(!event_text.contains("opaque-stream-state"));

    let messages = store
        .read_conversation_messages(conversation_id)
        .await
        .unwrap();
    let assistant = messages.last().unwrap();
    assert_eq!(assistant.content, "final answer");
    assert_eq!(assistant.openai_response_items, vec![reasoning_item]);
}

#[tokio::test]
async fn incomplete_llm_stream_is_reported_as_an_error_not_normal_completion() {
    let (app, store, conversation_id) = streaming_test_app(vec![vec![StreamEvent::TextDelta(
        "partial response".to_string(),
    )]])
    .await;
    let response = post_message_run(
        &app,
        conversation_id,
        json!({"content": "drop the stream", "stream": true}),
    )
    .await;
    let run_id = started_run_id(response).await;
    assert_eq!(wait_run_terminal(&app, &run_id).await, "failed");
    let text = run_events_text(&app, &run_id).await;
    assert!(text.contains("partial response"));
    assert!(text.contains("event: error"));
    assert!(text.contains("ended before a completion event"));
    assert!(!text.contains("event: done"));

    let messages = store
        .read_conversation_messages(conversation_id)
        .await
        .unwrap();
    assert!(messages.iter().any(|message| {
        message.status == crate::domain::ChatMessageStatus::Failed
            && message.content == "partial response"
    }));
}

// Group integration tests use a deterministic local model; no provider/network
// access is needed to exercise delegation, tool visibility, and reply ordering.
struct GroupTestClient {
    members: Vec<Uuid>,
    seen: Mutex<Vec<(Uuid, Vec<String>)>>,
    coordinator_active: AtomicUsize,
    coordinator_peak: AtomicUsize,
    member_active: AtomicUsize,
    member_peak: AtomicUsize,
    member_barrier: tokio::sync::Barrier,
}

#[async_trait]
impl ChatClient for GroupTestClient {
    async fn complete(
        &self,
        agent: &Agent,
        _provider: &ModelProvider,
        messages: &[ChatMessage],
        system: &str,
        _options: crate::llm::client::RequestOptions,
        tools: Option<Vec<ToolDefinition>>,
    ) -> AppResult<ChatCompletionOutput> {
        let names = tools
            .unwrap_or_default()
            .into_iter()
            .map(|t| t.function.name)
            .collect::<Vec<_>>();
        self.seen.lock().unwrap().push((agent.id, names));
        let mut output = ChatCompletionOutput {
            content: String::new(),
            reasoning_content: String::new(),
            openai_response_items: vec![],
            tool_calls: vec![],
            usage: Default::default(),
        };
        let last = messages.last().map(|m| m.content.as_str()).unwrap_or("");
        if system.contains("## Group task") {
            let current = self.member_active.fetch_add(1, Ordering::SeqCst) + 1;
            self.member_peak.fetch_max(current, Ordering::SeqCst);
            self.member_barrier.wait().await;
            self.member_active.fetch_sub(1, Ordering::SeqCst);
            output.tool_calls.push(scripted_tool_call(
                "member-report",
                "group_reply",
                json!({"content":format!("result from {}",agent.name),"status":"completed"}),
            ));
        } else if system.contains("## Group coordination")
            && last.starts_with("A delegated group task")
        {
            let current = self.coordinator_active.fetch_add(1, Ordering::SeqCst) + 1;
            self.coordinator_peak.fetch_max(current, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(350)).await;
            output.content = format!("coordinator processed {}", last);
            self.coordinator_active.fetch_sub(1, Ordering::SeqCst);
        } else if system.contains("## Group coordination")
            && last.lines().last() == Some("collaborate")
        {
            output.tool_calls = self
                .members
                .iter()
                .enumerate()
                .map(|(i, id)| {
                    scripted_tool_call(
                        &format!("delegate-{i}"),
                        "group_delegate",
                        json!({"agent_id":id,"prompt":format!("task-{i}")}),
                    )
                })
                .collect();
        } else {
            output.content = format!("reply by {}", agent.name);
        }
        Ok(output)
    }
    async fn stream(
        &self,
        agent: &Agent,
        provider: &ModelProvider,
        messages: &[ChatMessage],
        system: &str,
        options: crate::llm::client::RequestOptions,
        tools: Option<Vec<ToolDefinition>>,
    ) -> AppResult<ChatStream> {
        let output = self
            .complete(agent, provider, messages, system, options, tools)
            .await?;
        let mut events = Vec::new();
        if !output.content.is_empty() {
            events.push(Ok(StreamEvent::TextDelta(output.content)));
        }
        for (index, call) in output.tool_calls.iter().enumerate() {
            events.push(Ok(StreamEvent::ToolCallStart {
                index,
                id: call.id.clone(),
                name: call.function.name.clone(),
            }));
            events.push(Ok(StreamEvent::ToolCallArgsDelta {
                index,
                arguments: call.function.arguments.clone(),
            }));
        }
        events.push(Ok(if output.tool_calls.is_empty() {
            StreamEvent::Finished
        } else {
            StreamEvent::FinishedWithToolCalls
        }));
        Ok(Box::pin(stream::iter(events)))
    }
    async fn list_models(&self, _provider: &ModelProvider) -> AppResult<Vec<String>> {
        Ok(vec![])
    }
}

async fn group_test_state() -> (
    AppState,
    crate::domain::groups::ChatGroup,
    Arc<GroupTestClient>,
) {
    let (_, mut state, child_conv, _, _) = scripted_test_app(vec![]).await;
    let member_id = state
        .store
        .get_conversation(child_conv)
        .await
        .unwrap()
        .agent_id;
    let member = state.store.get_agent(member_id).await.unwrap();
    let second = state
        .store
        .create_agent(CreateAgentRequest {
            name: "Second member".into(),
            description: "Second specialist".into(),
            model_provider_id: member.model_provider_id,
            model_id: member.model_id.clone(),
            avatar_icon: Some("star".into()),
            avatar_color: Some("#123456".into()),
        })
        .await
        .unwrap();
    let coordinator = state
        .store
        .list_agents()
        .await
        .unwrap()
        .into_iter()
        .find(|a| a.is_builtin)
        .unwrap();
    state
        .store
        .update_agent(
            coordinator.id,
            serde_json::from_value(
                json!({"model_provider_id":member.model_provider_id,"model_id":member.model_id}),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let config = state
        .store
        .read_agent_tools_config(member.id)
        .await
        .unwrap();
    state
        .store
        .update_agent_tools_config(coordinator.id, config.clone())
        .await
        .unwrap();
    state
        .store
        .update_agent_tools_config(second.id, config)
        .await
        .unwrap();
    let group = state
        .store
        .save_group(
            None,
            crate::domain::groups::SaveGroupRequest {
                name: "Collaboration".into(),
                coordinator_agent_id: Some(coordinator.id),
                member_ids: vec![member.id, second.id],
            },
        )
        .await
        .unwrap();
    let client = Arc::new(GroupTestClient {
        members: group.member_ids.clone(),
        seen: Mutex::new(vec![]),
        coordinator_active: AtomicUsize::new(0),
        coordinator_peak: AtomicUsize::new(0),
        member_active: AtomicUsize::new(0),
        member_peak: AtomicUsize::new(0),
        member_barrier: tokio::sync::Barrier::new(2),
    });
    state.llm_registry = Arc::new(MockLlmRegistry {
        client: client.clone(),
    });
    (state, group, client)
}

#[tokio::test]
async fn task_run_with_group_executor_waits_for_delegated_members() {
    let (state, group, _) = group_test_state().await;
    let task = state
        .store
        .create_task(crate::domain::NewAssistantTask {
            title: "Collaborate on the release".to_string(),
            notes: String::new(),
            source: crate::domain::AssistantTaskSource::Web,
            source_conversation_id: None,
            source_channel_id: None,
            executor_agent_id: None,
            executor_group_id: Some(group.id),
            default_instruction: "collaborate".to_string(),
        })
        .await
        .unwrap();
    let worker = crate::app::groups::start(state.clone());
    let run = crate::app::handlers::tasks::run_task_record(
        state.clone(),
        task.clone(),
        crate::domain::RunTaskRequest::default(),
        None,
        None,
    )
    .await
    .unwrap();
    assert_eq!(run.group_id, Some(group.id));
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let status = loop {
        let runs = state.store.list_task_runs(task.id).await.unwrap();
        let current = runs[0].status.clone();
        if current != "running" {
            break current;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "group task run did not finish"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    worker.abort();
    let _ = worker.await;
    assert_eq!(status, "completed");
    let runs = state.store.list_task_runs(task.id).await.unwrap();
    assert_eq!(runs[0].group_id, Some(group.id));
    assert!(
        runs[0]
            .instruction
            .contains("任务：Collaborate on the release")
    );
    assert!(runs[0].instruction.contains("附加要求：\ncollaborate"));
    assert!(
        runs[0]
            .output_preview
            .as_deref()
            .unwrap_or_default()
            .contains("coordinator processed")
    );
    let dispatches = state
        .store
        .list_group_dispatches(Some(run.conversation_id))
        .await
        .unwrap();
    assert_eq!(dispatches.len(), 2);
    assert!(dispatches.iter().all(|dispatch| {
        dispatch.status == "done" && dispatch.outcome.as_deref() == Some("completed")
    }));
    let stored = state.store.find_task(&task.seq.to_string()).await.unwrap();
    assert_eq!(stored, task);
}

#[tokio::test]
async fn group_delegation_keeps_histories_tools_and_serializes_member_replies() {
    let (state, group, client) = group_test_state().await;
    let conv = state
        .store
        .create_group_conversation(group.id, CreateConversationRequest { title: None })
        .await
        .unwrap();
    let other = state
        .store
        .create_group_conversation(
            group.id,
            CreateConversationRequest {
                title: Some("Other subject".into()),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        state
            .store
            .list_group_conversations(group.id)
            .await
            .unwrap()
            .len(),
        2
    );
    assert!(
        state
            .store
            .list_conversations(group.coordinator_agent_id)
            .await
            .unwrap()
            .iter()
            .all(|c| c.id != conv.id && c.id != other.id)
    );
    let config_before = state
        .store
        .read_agent_tools_config(group.coordinator_agent_id)
        .await
        .unwrap();
    let skills_before = state
        .skill_manager
        .settings(Some(group.coordinator_agent_id))
        .await
        .unwrap();
    let worker = crate::app::groups::start(state.clone());
    let mut input = crate::app::groups::request("collaborate".into());
    input.stream = false;
    let run = crate::app::handlers::conversations::start_message_run(state.clone(), conv.id, input)
        .await
        .unwrap();
    state.run_manager.wait_for_terminal(run.id).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let tasks = state
                .store
                .list_group_dispatches(Some(conv.id))
                .await
                .unwrap();
            if tasks.len() == 2 && tasks.iter().all(|d| d.status == "done") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    worker.abort();
    let tasks = state
        .store
        .list_group_dispatches(Some(conv.id))
        .await
        .unwrap();
    let history = state
        .store
        .read_conversation_messages(conv.id)
        .await
        .unwrap();
    for d in &tasks {
        assert_eq!(d.outcome.as_deref(), Some("completed"));
        assert!(
            history
                .iter()
                .any(|m| m.id == d.id && m.agent_id == d.agent_id)
        );
        assert!(
            state
                .store
                .list_conversations(d.agent_id)
                .await
                .unwrap()
                .iter()
                .any(|c| c.id == d.child_conversation_id)
        );
        let child_history = state
            .store
            .read_conversation_messages(d.child_conversation_id)
            .await
            .unwrap();
        assert!(
            child_history
                .iter()
                .any(|m| m.content.contains("result from"))
        );
    }
    assert_eq!(client.coordinator_peak.load(Ordering::SeqCst), 1);
    assert_eq!(
        client.member_peak.load(Ordering::SeqCst),
        2,
        "members must execute concurrently"
    );
    assert_eq!(
        history
            .iter()
            .filter(|m| m.agent_id == group.coordinator_agent_id
                && m.content.starts_with("coordinator processed"))
            .count(),
        2
    );
    assert_eq!(
        history.iter().filter(|m| m.role == ChatRole::User).count(),
        1,
        "notifications must not impersonate the user"
    );
    assert!(
        state
            .store
            .read_conversation_messages(other.id)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        serde_json::to_value(config_before).unwrap(),
        serde_json::to_value(
            state
                .store
                .read_agent_tools_config(group.coordinator_agent_id)
                .await
                .unwrap()
        )
        .unwrap()
    );
    assert_eq!(
        serde_json::to_value(skills_before).unwrap(),
        serde_json::to_value(
            state
                .skill_manager
                .settings(Some(group.coordinator_agent_id))
                .await
                .unwrap()
        )
        .unwrap()
    );
    let seen = client.seen.lock().unwrap();
    assert!(
        seen.iter()
            .any(|(id, names)| *id == group.coordinator_agent_id
                && names.contains(&"group_delegate".into())
                && names.contains(&"execute_terminal".into()))
    );
    assert!(seen.iter().any(|(id, names)| group.member_ids.contains(id)
        && names.contains(&"group_reply".into())
        && names.contains(&"execute_terminal".into())
        && !names.contains(&"group_delegate".into())));
}

#[tokio::test]
async fn group_coordinator_prompt_routes_by_member_name_and_prefers_doing_work_directly() {
    let (state, group, _) = group_test_state().await;
    let conv = state
        .store
        .create_group_conversation(group.id, CreateConversationRequest { title: None })
        .await
        .unwrap();
    let context = crate::domain::groups::GroupRunContext {
        group: group.clone(),
        conversation_id: conv.id,
        dispatch_id: None,
    };
    let prompt = crate::app::groups::prompt(&state, &context, &[])
        .await
        .unwrap();

    for member_id in &group.member_ids {
        let member = state.store.get_agent(*member_id).await.unwrap();
        assert!(prompt.contains(&member.name));
        assert!(prompt.contains(&member.description));
    }
    assert!(prompt.contains("names and descriptions are routing hints only"));
    assert!(prompt.contains("Match the concrete task against member names first"));
    assert!(prompt.contains("If no member is a clear fit"));
    assert!(prompt.contains("handle it yourself"));
    assert!(prompt.contains("Keep user-facing replies concise"));
}

#[tokio::test]
async fn group_direct_mentions_reuse_member_history_without_waking_coordinator() {
    let (state, group, client) = group_test_state().await;
    let conv = state
        .store
        .create_group_conversation(group.id, CreateConversationRequest { title: None })
        .await
        .unwrap();
    for text in ["direct one", "direct two"] {
        let mut input = crate::app::groups::request(text.into());
        input.mention_agent_id = Some(group.member_ids[0]);
        let run =
            crate::app::handlers::conversations::start_message_run(state.clone(), conv.id, input)
                .await
                .unwrap();
        assert_eq!(
            state
                .run_manager
                .wait_for_terminal(run.id)
                .await
                .unwrap()
                .status,
            crate::domain::AgentRunStatus::Completed
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let tasks = state
        .store
        .list_group_dispatches(Some(conv.id))
        .await
        .unwrap();
    assert_eq!(tasks.len(), 2);
    assert!(tasks.iter().all(|d| d.direct && d.status == "done"));
    assert_eq!(
        tasks[0].child_conversation_id,
        tasks[1].child_conversation_id
    );
    {
        let seen = client.seen.lock().unwrap();
        assert!(seen.iter().all(|(id, names)| *id == group.member_ids[0]
            && !names.iter().any(|n| n.starts_with("group_"))));
    }
    let ordinary = state
        .store
        .create_conversation(
            group.coordinator_agent_id,
            CreateConversationRequest { title: None },
        )
        .await
        .unwrap();
    let prepared = crate::app::chat::prepare_chat(
        &state,
        ordinary.id,
        "normal",
        &[],
        crate::domain::ThinkingLevel::Off,
        None,
    )
    .await
    .unwrap();
    assert!(prepared.group_context.is_none());
}

#[tokio::test]
async fn group_direct_mentions_target_multiple_members_concurrently() {
    let (state, group, client) = group_test_state().await;
    let conv = state
        .store
        .create_group_conversation(group.id, CreateConversationRequest { title: None })
        .await
        .unwrap();
    let prompt = "shared multi-member brief";
    let mut input = crate::app::groups::request(prompt.into());
    input.mention_agent_ids = group.member_ids.clone();

    let run = crate::app::handlers::conversations::start_message_run(state.clone(), conv.id, input)
        .await
        .unwrap();
    assert_eq!(
        state
            .run_manager
            .wait_for_terminal(run.id)
            .await
            .unwrap()
            .status,
        crate::domain::AgentRunStatus::Completed
    );

    let tasks = state
        .store
        .list_group_dispatches(Some(conv.id))
        .await
        .unwrap();
    assert_eq!(tasks.len(), 2);
    assert!(tasks.iter().all(|d| d.direct && d.status == "done"));
    assert!(tasks.iter().all(|d| d.prompt == prompt));
    let mut task_agents = tasks.iter().map(|d| d.agent_id).collect::<Vec<_>>();
    task_agents.sort();
    let mut expected_agents = group.member_ids.clone();
    expected_agents.sort();
    assert_eq!(task_agents, expected_agents);
    assert_ne!(
        tasks[0].child_conversation_id,
        tasks[1].child_conversation_id
    );
    assert!(tasks.iter().all(|d| {
        d.report
            .as_deref()
            .is_some_and(|report| !report.trim().is_empty())
    }));

    let transcript = state
        .store
        .read_conversation_messages(conv.id)
        .await
        .unwrap();
    let users = transcript
        .iter()
        .filter(|m| m.role == ChatRole::User)
        .collect::<Vec<_>>();
    let assistants = transcript
        .iter()
        .filter(|m| m.role == ChatRole::Assistant)
        .collect::<Vec<_>>();
    assert_eq!(users.len(), 2);
    assert_eq!(assistants.len(), 2);
    assert!(users.iter().all(|m| m.content.ends_with(prompt)));

    let seen = client.seen.lock().unwrap();
    assert!(group.member_ids.iter().all(|member_id| {
        seen.iter()
            .any(|(id, names)| id == member_id && !names.iter().any(|n| n.starts_with("group_")))
    }));
}

#[tokio::test]
async fn stopping_group_cancels_queued_work_and_prevents_late_wakeups() {
    let (state, group, client) = group_test_state().await;
    let conv = state
        .store
        .create_group_conversation(group.id, CreateConversationRequest { title: None })
        .await
        .unwrap();
    let prepared = crate::app::chat::prepare_chat(
        &state,
        conv.id,
        "assign",
        &[],
        crate::domain::ThinkingLevel::Off,
        None,
    )
    .await
    .unwrap();
    let result = crate::app::groups::execute(
        &state,
        &prepared,
        "group_delegate",
        json!({"agent_id":group.member_ids[0],"prompt":"pending work"}),
    )
    .await;
    assert!(matches!(
        result,
        crate::domain::ToolResult::Completed { .. }
    ));
    crate::app::groups::stop(&state, conv.id).await.unwrap();
    let worker = crate::app::groups::start(state.clone());
    tokio::time::sleep(Duration::from_millis(550)).await;
    worker.abort();
    let tasks = state
        .store
        .list_group_dispatches(Some(conv.id))
        .await
        .unwrap();
    assert_eq!(tasks[0].status, "cancelled");
    assert!(client.seen.lock().unwrap().is_empty());
    assert!(
        state
            .store
            .read_conversation_messages(tasks[0].child_conversation_id)
            .await
            .unwrap()
            .is_empty()
    );
    let result = crate::app::groups::execute(
        &state,
        &prepared,
        "group_delegate",
        json!({"agent_id":group.member_ids[0],"prompt":"must not run"}),
    )
    .await;
    assert!(matches!(result, crate::domain::ToolResult::Error { .. }));
}

#[tokio::test]
async fn group_restart_reports_interrupted_children_without_replaying_claimed_coordinator_work() {
    let (state, group, client) = group_test_state().await;
    let conv = state
        .store
        .create_group_conversation(group.id, CreateConversationRequest { title: None })
        .await
        .unwrap();
    let prepared = crate::app::chat::prepare_chat(
        &state,
        conv.id,
        "assign",
        &[],
        crate::domain::ThinkingLevel::Off,
        None,
    )
    .await
    .unwrap();
    for id in &group.member_ids {
        crate::app::groups::execute(
            &state,
            &prepared,
            "group_delegate",
            json!({"agent_id":id,"prompt":"interrupted"}),
        )
        .await;
    }
    let tasks = state
        .store
        .list_group_dispatches(Some(conv.id))
        .await
        .unwrap();
    state
        .store
        .update_group_dispatch(tasks[0].id, |d| d.status = "running".into())
        .await
        .unwrap();
    state
        .store
        .update_group_dispatch(tasks[1].id, |d| {
            d.status = "processing".into();
            d.report = Some("already delivered".into());
            d.outcome = Some("completed".into());
        })
        .await
        .unwrap();
    let worker = crate::app::groups::start(state.clone());
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let current = state.store.get_group_dispatch(tasks[0].id).await.unwrap();
            if current.status == "done" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    worker.abort();
    let first = state.store.get_group_dispatch(tasks[0].id).await.unwrap();
    assert_eq!(first.outcome.as_deref(), Some("failed"));
    assert!(first.report.unwrap().contains("restart"));
    let second = state.store.get_group_dispatch(tasks[1].id).await.unwrap();
    assert_eq!(second.status, "done");
    assert!(second.coordinator_error.is_some());
    assert_eq!(
        client
            .seen
            .lock()
            .unwrap()
            .iter()
            .filter(|(id, _)| *id == group.coordinator_agent_id)
            .count(),
        1
    );
    assert!(
        client
            .seen
            .lock()
            .unwrap()
            .iter()
            .all(|(id, _)| *id == group.coordinator_agent_id)
    );
    crate::app::handlers::groups::retry_coordinator(
        axum::extract::State(state.clone()),
        axum::extract::Path((conv.id, tasks[1].id)),
    )
    .await
    .unwrap();
    let retry_worker = crate::app::groups::start(state.clone());
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if state
                .store
                .get_group_dispatch(tasks[1].id)
                .await
                .unwrap()
                .status
                == "done"
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    retry_worker.abort();
    let retried = state.store.get_group_dispatch(tasks[1].id).await.unwrap();
    assert!(retried.coordinator_error.is_none());
    assert_eq!(
        client.seen.lock().unwrap().len(),
        2,
        "retry only wakes the coordinator; it must not rerun member side effects"
    );
}

#[tokio::test]
async fn cancelling_one_group_task_notifies_coordinator_without_starting_the_member() {
    let (state, group, client) = group_test_state().await;
    let conv = state
        .store
        .create_group_conversation(group.id, CreateConversationRequest { title: None })
        .await
        .unwrap();
    let prepared = crate::app::chat::prepare_chat(
        &state,
        conv.id,
        "assign",
        &[],
        crate::domain::ThinkingLevel::Off,
        None,
    )
    .await
    .unwrap();
    crate::app::groups::execute(
        &state,
        &prepared,
        "group_delegate",
        json!({"agent_id":group.member_ids[0],"prompt":"cancel this"}),
    )
    .await;
    let task = state
        .store
        .list_group_dispatches(Some(conv.id))
        .await
        .unwrap()
        .remove(0);
    crate::app::groups::cancel_dispatch(&state, task.id)
        .await
        .unwrap();
    let worker = crate::app::groups::start(state.clone());
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if state
                .store
                .get_group_dispatch(task.id)
                .await
                .unwrap()
                .status
                == "done"
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    worker.abort();
    let task = state.store.get_group_dispatch(task.id).await.unwrap();
    assert_eq!(task.outcome.as_deref(), Some("cancelled"));
    assert!(
        client
            .seen
            .lock()
            .unwrap()
            .iter()
            .all(|(id, _)| *id == group.coordinator_agent_id)
    );
    assert!(!client.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn group_delegate_materializes_workspace_images_for_chat_members() {
    let (_, state, child_conversation_id, _, _) = scripted_test_app(vec![]).await;
    let member_id = state
        .store
        .get_conversation(child_conversation_id)
        .await
        .unwrap()
        .agent_id;
    let member = state.store.get_agent(member_id).await.unwrap();
    let coordinator = state
        .store
        .list_agents()
        .await
        .unwrap()
        .into_iter()
        .find(|agent| agent.is_builtin)
        .unwrap();
    state
        .store
        .update_agent(
            coordinator.id,
            UpdateAgentRequest {
                name: None,
                description: None,
                model_provider_id: Some(member.model_provider_id),
                model_id: Some(member.model_id.clone()),
                avatar_icon: None,
                avatar_color: None,
            },
        )
        .await
        .unwrap();
    let image_provider = state
        .store
        .create_model_provider(CreateModelProviderRequest {
            provider_type: ProviderType::OpenAiImages,
            name: "Image Provider".into(),
            base_url: "https://example.test/v1".into(),
            api_keys: vec!["test-key".into()],
            api_key_labels: vec![],
            key_strategy: Default::default(),
            models: vec!["image-model".into()],
            model_configs: vec![],
            extra_body: serde_json::Value::Null,
            prompt_cache: Default::default(),
            cache_capabilities: None,
            proxy_url: None,
            image_generation_url: None,
            image_edit_url: None,
        })
        .await
        .unwrap();
    let mut tools_config = state
        .store
        .read_agent_tools_config(member_id)
        .await
        .unwrap();
    tools_config.image_generation.enabled = true;
    tools_config.image_generation.provider_id = Some(image_provider.id);
    tools_config.image_generation.model_id = Some("image-model".into());
    state
        .store
        .update_agent_tools_config(member_id, tools_config.clone())
        .await
        .unwrap();
    state
        .store
        .update_agent_tools_config(coordinator.id, tools_config)
        .await
        .unwrap();
    let group = state
        .store
        .save_group(
            None,
            crate::domain::groups::SaveGroupRequest {
                name: "Image group".into(),
                coordinator_agent_id: Some(coordinator.id),
                member_ids: vec![member_id],
            },
        )
        .await
        .unwrap();
    let conversation = state
        .store
        .create_group_conversation(group.id, CreateConversationRequest { title: None })
        .await
        .unwrap();
    let image_path = state.store.terminal_workspace_dir.join("poster-v1.png");
    let expected_bytes = png_bytes();
    tokio::fs::write(&image_path, &expected_bytes)
        .await
        .unwrap();
    let prepared = crate::app::chat::prepare_chat(
        &state,
        conversation.id,
        "Refine the existing poster",
        &[],
        crate::domain::ThinkingLevel::Off,
        None,
    )
    .await
    .unwrap();
    let result = crate::app::groups::execute(
        &state,
        &prepared,
        "group_delegate",
        json!({
            "agent_id": member_id,
            "prompt": "Refine the existing poster",
            "images": [image_path],
        }),
    )
    .await;
    assert!(
        matches!(result, crate::domain::ToolResult::Completed { .. }),
        "delegation failed: {result:?}"
    );

    let dispatch = state
        .store
        .list_group_dispatches(Some(conversation.id))
        .await
        .unwrap()
        .remove(0);
    assert_eq!(dispatch.attachments.len(), 1);
    assert_eq!(dispatch.attachments[0].name, "poster-v1.png");
    assert!(matches!(
        dispatch.attachments[0].source,
        crate::domain::ImageSource::Local { .. }
    ));

    assert_eq!(expected_bytes, tokio::fs::read(&image_path).await.unwrap());
}

fn completed_call(
    index: usize,
) -> (
    usize,
    crate::llm::types::ToolCall,
    crate::domain::ToolResult,
) {
    (
        index,
        crate::llm::types::ToolCall {
            id: format!("call-{index}"),
            kind: "function".into(),
            function: crate::llm::types::ToolCallFunction {
                name: "mcp_test".into(),
                arguments: "{}".into(),
            },
        },
        crate::domain::ToolResult::Completed {
            stdout: format!("finished-{index}"),
            stderr: String::new(),
            exit_code: 0,
            duration_ms: 0,
            runtime: None,
            cwd: None,
            output_cursor: 0,
            structured_content: None,
            is_error: false,
        },
    )
}

#[tokio::test]
async fn cancelling_a_parallel_batch_keeps_its_already_completed_result() {
    use futures_util::StreamExt;
    let (state, group, _) = group_test_state().await;
    let conversation = state
        .store
        .create_conversation(
            group.member_ids[0],
            CreateConversationRequest { title: None },
        )
        .await
        .unwrap();
    let prepared = chat::prepare_chat(
        &state,
        conversation.id,
        "test",
        &[],
        crate::domain::ThinkingLevel::Off,
        None,
    )
    .await
    .unwrap();
    let mut assistant = prepared.user_message.clone();
    assistant.id = Uuid::new_v4();
    assistant.role = ChatRole::Assistant;
    assistant.tool_calls = Some(json!([completed_call(0).1, completed_call(1).1]));
    state
        .store
        .append_conversation_messages(conversation.id, &[assistant])
        .await
        .unwrap();
    let (sender, mut receiver) = tokio::sync::mpsc::channel(4);
    let worker_state = state.clone();
    let worker = tokio::spawn(async move {
        let completions = stream::iter([completed_call(0)]).chain(stream::pending());
        agent_executor::persist_parallel_results(
            &worker_state,
            &prepared,
            &mut Vec::new(),
            completions,
            &Some(sender),
            false,
            2,
        )
        .await
    });
    let event = tokio::time::timeout(Duration::from_secs(5), receiver.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        event,
        agent_executor::AgentRunEvent::ToolResult { .. }
    ));
    assert!(
        !worker.is_finished(),
        "the second tool should still be pending"
    );
    worker.abort();
    let _ = worker.await;
    state
        .store
        .repair_incomplete_tool_calls(conversation.id)
        .await
        .unwrap();
    let messages = state
        .store
        .read_conversation_messages(conversation.id)
        .await
        .unwrap();
    let finished = messages
        .iter()
        .find(|message| message.tool_call_id.as_deref() == Some("call-0"))
        .unwrap();
    assert!(finished.content.contains("finished-0"));
    assert!(!finished.content.contains("interrupted"));
    let unfinished = messages
        .iter()
        .find(|message| message.tool_call_id.as_deref() == Some("call-1"))
        .unwrap();
    assert!(unfinished.content.contains("interrupted"));
}

#[tokio::test]
async fn parallel_completion_order_does_not_change_the_next_model_context_order() {
    let (state, group, _) = group_test_state().await;
    let conversation = state
        .store
        .create_conversation(
            group.member_ids[0],
            CreateConversationRequest { title: None },
        )
        .await
        .unwrap();
    let prepared = chat::prepare_chat(
        &state,
        conversation.id,
        "test",
        &[],
        crate::domain::ThinkingLevel::Off,
        None,
    )
    .await
    .unwrap();
    let mut context = Vec::new();
    agent_executor::persist_parallel_results(
        &state,
        &prepared,
        &mut context,
        stream::iter([completed_call(1), completed_call(0)]),
        &None,
        false,
        2,
    )
    .await
    .unwrap();
    assert_eq!(
        context
            .iter()
            .map(|message| message.tool_call_id.as_deref().unwrap())
            .collect::<Vec<_>>(),
        vec!["call-0", "call-1"]
    );
    let saved = state
        .store
        .read_conversation_messages(conversation.id)
        .await
        .unwrap();
    assert_eq!(saved[0].tool_call_id.as_deref(), Some("call-1"));
}

#[tokio::test]
async fn covered_missing_images_do_not_block_the_next_turn_or_disappear_from_storage() {
    let (state, group, _) = group_test_state().await;
    let conversation = state
        .store
        .create_conversation(
            group.member_ids[0],
            CreateConversationRequest { title: None },
        )
        .await
        .unwrap();
    let mut old: ChatMessage = serde_json::from_value(json!({
        "id":Uuid::new_v4(), "agent_id":group.member_ids[0], "conversation_id":conversation.id,
        "role":"user", "content":"old image", "created_at":chrono::Utc::now(),
    }))
    .unwrap();
    old.attachments.push(crate::domain::ImageAttachment {
        id: "old".into(),
        name: "old.png".into(),
        media_type: "image/png".into(),
        is_mask: false,
        source: crate::domain::ImageSource::Local {
            path: state
                .store
                .data_dir
                .join("missing.png")
                .to_string_lossy()
                .into_owned(),
        },
    });
    state
        .store
        .append_conversation_messages(conversation.id, std::slice::from_ref(&old))
        .await
        .unwrap();
    state
        .store
        .write_context_checkpoint(
            conversation.id,
            crate::domain::ContextCheckpoint {
                summary: "The old image has already been summarized".into(),
                covers_until_message_id: old.id,
                created_at: chrono::Utc::now(),
                generation: 1,
                source_tokens_estimate: 100,
                task_plan_snapshot: None,
            },
        )
        .await
        .unwrap();
    let prepared = chat::prepare_chat(
        &state,
        conversation.id,
        "continue",
        &[],
        crate::domain::ThinkingLevel::Off,
        None,
    )
    .await
    .unwrap();
    assert!(
        prepared.messages_for_llm[0]
            .content
            .contains("already been summarized")
    );
    assert!(
        prepared
            .messages_for_llm
            .iter()
            .all(|message| message.attachments.is_empty())
    );
    assert_eq!(
        state
            .store
            .read_conversation_messages(conversation.id)
            .await
            .unwrap()[0]
            .attachments
            .len(),
        1
    );
}

#[tokio::test]
async fn accepted_guidance_is_saved_even_if_the_run_is_cancelled_before_consuming_it() {
    let client = Arc::new(GatedChatClient {
        started: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
        calls: AtomicUsize::new(0),
        received: Mutex::new(Vec::new()),
    });
    let (app, _, _, conversation) = test_app_with_client(client.clone(), false).await;
    let run = started_run_id(
        post_message_run(
            &app,
            conversation,
            json!({"content":"start", "stream":false}),
        )
        .await,
    )
    .await;
    tokio::time::timeout(Duration::from_secs(5), client.started.notified())
        .await
        .unwrap();
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/runs/{run}/steer"))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"content":"keep this guidance"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/runs/{run}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(wait_run_terminal(&app, &run).await, "cancelled");
    let response = app
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/conversations/{conversation}/messages/page?limit=50"
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let page: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        page["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|message| message["content"] == "keep this guidance")
            .count(),
        1
    );
}

#[tokio::test]
async fn cron_group_execution_waits_for_members_and_preserves_history_after_rebinding() {
    let (state, group, channel) = channels::channel_test_state().await;
    let app = build_router(state.clone());
    let (status, task) = json_api_request(
        &app,
        "POST",
        "/api/cron",
        Some(
            json!({"group_id": group.id, "schedule": "35 8 1,15,31 * *", "prompt": "collaborate", "notify_channel_id": channel.id}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(task["agent_id"], json!(group.coordinator_agent_id));
    assert_eq!(task["group_id"], json!(group.id));
    let id = Uuid::parse_str(task["id"].as_str().unwrap()).unwrap();
    let path = format!("/api/cron/{id}");
    let (status, updated) = json_api_request(
        &app,
        "PATCH",
        &path,
        Some(json!({"timezone_offset": "+08:00"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["group_id"], json!(group.id));
    assert_eq!(updated["notify_channel_id"], json!(channel.id));
    let worker = crate::app::groups::start(state.clone());
    state
        .store
        .update_scheduled_task(id, None, None, None, None, Some(chrono::Utc::now()), None)
        .await
        .unwrap();
    scheduler::tick(&state).await.unwrap();
    let run = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let runs = state
                .store
                .list_scheduled_task_executions(id, Default::default())
                .await
                .unwrap();
            if let Some(run) = runs.into_iter().find(|run| run.status != "running") {
                break run;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    worker.abort();
    assert_eq!(run.status, "completed");
    assert_eq!(run.trigger_type, "scheduled");
    assert_eq!(run.group_id, Some(group.id));
    assert!(
        run.output_preview
            .unwrap()
            .contains("coordinator processed")
    );
    let delivery = state.store.next_channel_delivery(channel.id).await.unwrap().unwrap();
    assert_eq!(delivery.id, format!("cron:{}:0", run.id));
    assert!(delivery.text.contains("coordinator processed"));
    assert_eq!(state.store.channel_queue_counts(channel.id).await.unwrap(), (1, 0));
    let dispatches = state
        .store
        .list_group_dispatches(Some(run.conversation_id))
        .await
        .unwrap();
    assert_eq!(dispatches.len(), 2);
    assert!(dispatches.iter().all(|item| item.status == "done"));

    let (status, saved) = json_api_request(
        &app,
        "PATCH",
        &path,
        Some(json!({"agent_id": group.member_ids[0]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(saved["group_id"].is_null());
    assert_eq!(saved["agent_id"], json!(group.member_ids[0]));
    let (_, history) = json_api_request(&app, "GET", &format!("{path}/executions"), None).await;
    assert_eq!(history[0]["group_id"], json!(group.id));
    assert_eq!(history[0]["agent_id"], json!(group.coordinator_agent_id));
}

#[tokio::test]
async fn cron_group_executor_is_exclusive_and_group_deletion_pauses_the_schedule() {
    let (state, group, _) = group_test_state().await;
    let app = build_router(state.clone());
    let agent = group.coordinator_agent_id;
    for invalid in [json!({"agent_id": agent, "group_id": group.id}), json!({})] {
        let mut body = invalid;
        body["prompt"] = json!("test");
        body["schedule"] = json!("0 9 * * *");
        let (status, _) = json_api_request(&app, "POST", "/api/cron", Some(body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    let (_, task) = json_api_request(
        &app,
        "POST",
        "/api/cron",
        Some(json!({"agent_id": agent, "schedule": "0 9 * * *", "prompt": "test"})),
    )
    .await;
    let path = format!("/api/cron/{}", task["id"].as_str().unwrap());
    let (status, saved) =
        json_api_request(&app, "PATCH", &path, Some(json!({"group_id": group.id}))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved["group_id"], json!(group.id));
    state.store.delete_group(group.id).await.unwrap();
    let (_, saved) = json_api_request(&app, "GET", &path, None).await;
    assert_eq!(saved["enabled"], false);
    assert_eq!(saved["group_id"], json!(group.id));
    for action in ["run", "resume"] {
        let (status, _) = json_api_request(&app, "POST", &format!("{path}/{action}"), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
}

#[tokio::test]
async fn cron_rebinding_cannot_invalidate_its_source_conversation() {
    let (app, agent_id, provider_id, conversation_id) = test_app().await;
    let (status, task) = json_api_request(
        &app,
        "POST",
        "/api/cron",
        Some(json!({
            "agent_id": agent_id, "source_conversation_id": conversation_id,
            "schedule": "0 9 * * 1", "timezone_offset": "+08:00", "prompt": "test"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, other) = json_api_request(
        &app,
        "POST",
        "/api/agents",
        Some(json!({
            "name": "Other", "description": "test", "model_provider_id": provider_id,
            "model_id": "test-model", "avatar_icon": "star", "avatar_color": "#123456"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let path = format!("/api/cron/{}", task["id"].as_str().unwrap());
    let (status, _) =
        json_api_request(&app, "PATCH", &path, Some(json!({"agent_id": other["id"]}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, saved) = json_api_request(&app, "GET", &path, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved["agent_id"], agent_id.to_string());
}

mod channels;
mod context_usage;
pub(super) use channels::channel_test_state;

#[tokio::test]
async fn automatic_task_claims_once_and_reuses_only_the_selected_conversation() {
    let (app, state, cid, _, _) = scripted_test_app(vec![ChatCompletionOutput {
        content: "Weekly report".into(),
        reasoning_content: String::new(),
        openai_response_items: Vec::new(),
        usage: Default::default(),
        tool_calls: vec![],
    }])
    .await;
    let agent = state.store.get_conversation(cid).await.unwrap().agent_id;
    let at = chrono::Utc::now() + chrono::Duration::milliseconds(500);
    let (status, task) = json_api_request(
        &app,
        "POST",
        "/api/tasks",
        Some(json!({
            "title":"Prepare report", "executor_agent_id":agent,
            "schedule":{"rule":{"kind":"once","at":at},"conversation_id":cid}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{task}");
    let seq = task["seq"].as_i64().unwrap().to_string();
    let (_, filtered) = json_api_request(&app, "GET", "/api/tasks?automatic=true", None).await;
    assert_eq!(filtered.as_array().unwrap().len(), 1);
    tokio::time::sleep(Duration::from_millis(520)).await;
    scheduler::tick(&state).await.unwrap();
    scheduler::tick(&state).await.unwrap();
    let task = state.store.find_task(&seq).await.unwrap();
    let runs = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let runs = state.store.list_task_runs(task.id).await.unwrap();
            if runs.first().is_some_and(|r| r.status != "running") {
                break runs;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].conversation_id, cid);
    assert_eq!(runs[0].trigger_type, "scheduled");
    assert_eq!(runs[0].output_preview.as_deref(), Some("Weekly report"));
    let saved = state.store.find_task(&seq).await.unwrap();
    assert_eq!(saved.status.as_str(), "done");
    assert!(!saved.schedule.unwrap().enabled);
    assert!(
        state
            .store
            .due_task_runs(chrono::Utc::now())
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn scheduled_tasks_pause_resume_and_convert_atomically() {
    let (app, agent, _, cid) = test_app().await;
    let (status,task)=json_api_request(&app,"POST","/api/tasks",Some(json!({
        "title":"Weekly review","executor_agent_id":agent, "kind":"scheduled",
        "schedule":{"rule":{"kind":"cron","expression":"0 16 * * 5","timezone":"+08:00"},"conversation_id":cid}
    }))).await;
    assert_eq!(status, StatusCode::OK, "{task}");
    let path = format!("/api/tasks/{}", task["seq"]);
    for invalid in [
        json!({"status":"done"}),
        json!({"complete_occurrence":true}),
        json!({"title":"Do not commit","schedule":{"rule":{"kind":"interval","seconds":10}}}),
        json!({"kind":"manual","executor_agent_id":null}),
    ] {
        let (status, _) = json_api_request(&app, "PATCH", &path, Some(invalid)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    for (patch, enabled) in [
        (json!({"schedule_enabled":false}), false),
        (json!({"notes":"Updated"}), false),
        (json!({"schedule_enabled":true}), true),
    ] {
        let (status, saved) = json_api_request(&app, "PATCH", &path, Some(patch)).await;
        assert_eq!(status, StatusCode::OK, "{saved}");
        assert_eq!(saved["title"], "Weekly review");
        assert_eq!(saved["schedule"]["enabled"], enabled);
        for (view, count) in [
            ("paused", usize::from(!enabled)),
            ("automatic", usize::from(enabled)),
            ("scheduled", 1),
            ("manual", 0),
        ] {
            let (_, list) =
                json_api_request(&app, "GET", &format!("/api/tasks?view={view}"), None).await;
            assert_eq!(list.as_array().unwrap().len(), count);
        }
    }
    let (_, manual) = json_api_request(&app, "PATCH", &path, Some(json!({"kind":"manual"}))).await;
    assert!(manual["schedule"].is_null());
    assert_eq!(manual["execution_conversation_id"], json!(cid));
    let (status, _) =
        json_api_request(&app, "PATCH", &path, Some(json!({"kind":"scheduled"}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(manual["notes"], "Updated");
}

#[tokio::test]
async fn task_categories_partition_the_full_list_when_timers_change() {
    let (app, agent_id, _, _) = test_app().await;
    let mut ids = Vec::new();
    for title in ["Manual", "Automatic"] {
        let (status, task) = json_api_request(
            &app,
            "POST",
            "/api/tasks",
            Some(json!({"title": title, "executor_agent_id": agent_id})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        ids.push(task["seq"].as_i64().unwrap());
    }
    let path = format!("/api/tasks/{}", ids[1]);
    for (patch, expected) in [
        (
            json!({"schedule":{"rule":{"kind":"interval","seconds":600}}}),
            [1, 1],
        ),
        (json!({"schedule_enabled":false}), [1, 1]),
        (json!({"schedule":null}), [2, 0]),
    ] {
        let (status, _) = json_api_request(&app, "PATCH", &path, Some(patch)).await;
        assert_eq!(status, StatusCode::OK);
        let (_, summary) = json_api_request(&app, "GET", "/api/tasks/summary", None).await;
        let mut union = Vec::new();
        for (view, count) in ["manual", "scheduled"].into_iter().zip(expected) {
            let (_, list) =
                json_api_request(&app, "GET", &format!("/api/tasks?view={view}"), None).await;
            let rows = list.as_array().unwrap();
            assert_eq!(rows.len(), count);
            assert_eq!(summary[view], count);
            union.extend(rows.iter().map(|row| row["seq"].as_i64().unwrap()));
        }
        union.sort_unstable();
        assert_eq!(union, ids);
        assert_eq!(summary["total"], union.len());
    }
}

#[tokio::test]
async fn memo_group_order_persists_and_rejects_stale_or_duplicate_ids() {
    let (app, _, _, _) = test_app().await;
    let groups = "/api/quick-notes/groups";
    let order = "/api/quick-notes/groups/order";
    let (_, first) = json_api_request(&app, "POST", groups, Some(json!({"name":"Work"}))).await;
    let (_, second) = json_api_request(&app, "POST", groups, Some(json!({"name":"Ideas"}))).await;
    let a = first["id"].as_str().unwrap();
    let b = second["id"].as_str().unwrap();
    let (_, initial) = json_api_request(&app, "GET", groups, None).await;
    assert_eq!(initial["groups"], json!([first, second]));
    let (status, _) = json_api_request(&app, "PUT", order, Some(json!({"ids":[b,a]}))).await;
    assert_eq!(status, StatusCode::OK);
    for ids in [json!([a]), json!([a,a]), json!([a,uuid::Uuid::new_v4()])] {
        let (status, _) = json_api_request(&app, "PUT", order, Some(json!({"ids":ids}))).await;
        assert_eq!(status, StatusCode::CONFLICT);
    }
    let (_, renamed) = json_api_request(
        &app,
        "PUT",
        &format!("{groups}/{b}"),
        Some(json!({"name":"Zebra"})),
    )
    .await;
    let (_, third) = json_api_request(&app, "POST", groups, Some(json!({"name":"Books"}))).await;
    let (_, saved) = json_api_request(&app, "GET", groups, None).await;
    assert_eq!(saved["groups"], json!([renamed, first, third]));
}

#[tokio::test]
async fn memo_group_filters_moves_and_safe_removal() {
    let (app, _, _, _) = test_app().await;
    let root = "/api/quick-notes";
    let groups = "/api/quick-notes/groups";
    let (_, group) = json_api_request(&app, "POST", groups, Some(json!({"name":"Ideas"}))).await;
    let id = group["id"].as_str().unwrap();
    let (status, _) = json_api_request(&app, "POST", groups, Some(json!({"name":" ideas "}))).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (_, note) = json_api_request(
        &app,
        "POST",
        root,
        Some(json!({"content":"Book","group_id":id})),
    )
    .await;
    let path = format!("{root}/{}", note["id"].as_str().unwrap());
    let (_, saved) = json_api_request(
        &app,
        "PUT",
        &format!("{path}?version=1"),
        Some(json!({"content":"Link"})),
    )
    .await;
    assert_eq!(saved["group_id"], id);
    let (_, list) = json_api_request(
        &app,
        "GET",
        &format!("{root}?group_id={id}&search=link"),
        None,
    )
    .await;
    assert_eq!(list[0]["id"], note["id"]);
    let (_, moved) = json_api_request(
        &app,
        "PUT",
        &format!("{path}?version=2"),
        Some(json!({"content":"Link","group_id":null})),
    )
    .await;
    assert!(moved["group_id"].is_null());
    let (_, _) = json_api_request(
        &app,
        "PUT",
        &format!("{path}?version=3"),
        Some(json!({"content":"Link","group_id":id})),
    )
    .await;
    let (_, changed) = json_api_request(
        &app,
        "PUT",
        &format!("{groups}/{id}"),
        Some(json!({"name":"Reading"})),
    )
    .await;
    assert_eq!(changed["count"], 1);
    let (_, all) = json_api_request(&app, "GET", groups, None).await;
    assert_eq!(all["groups"][0]["name"], "Reading");
    assert_eq!(all["ungrouped"], 0);
    let (status, _) = json_api_request(&app, "DELETE", &format!("{groups}/{id}"), None).await;
    assert_eq!(status, StatusCode::OK);
    let (_, left) = json_api_request(&app, "GET", &format!("{root}?ungrouped=true"), None).await;
    assert_eq!(left[0]["content"], "Link");
    assert_eq!(left[0]["version"], 5);
    assert!(left[0]["group_id"].is_null());
    let (status, _) = json_api_request(
        &app,
        "POST",
        root,
        Some(json!({"title":"Lost","group_id":id})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn memo_cli_preserves_full_text_when_moving_and_respects_versions() {
    use crate::cli::Cli;
    use clap::Parser;

    let (app, _, _, _) = test_app().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let router = app.clone();
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let cli = |args: &[&str]| {
        Cli::try_parse_from(
            [
                "weiagent",
                "--no-start",
                "--server",
                &url,
                "--token",
                "test",
                "--quiet",
            ]
            .into_iter()
            .chain(args.iter().copied()),
        )
        .unwrap()
        .run()
    };
    cli(&["memo", "group", "create", "--name", "Work"])
        .await
        .unwrap();
    let (_, catalog) = json_api_request(&app, "GET", "/api/quick-notes/groups", None).await;
    let group = catalog["groups"][0]["id"].as_str().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("memo.json");
    let body = "资料".repeat(500);
    std::fs::write(&file, json!({"content":body}).to_string()).unwrap();
    cli(&["note", "create", "--file", file.to_str().unwrap()])
        .await
        .unwrap();
    let (_, notes) = json_api_request(&app, "GET", "/api/quick-notes?ungrouped=true", None).await;
    let id = notes[0]["id"].as_str().unwrap();
    cli(&["memo", "move", id, "--version", "1", "--group", group])
        .await
        .unwrap();
    cli(&["memo", "list", "--group", group]).await.unwrap();
    assert!(
        cli(&["memo", "move", id, "--version", "1", "--ungrouped"])
            .await
            .is_err()
    );
    let (_, memo) = json_api_request(&app, "GET", &format!("/api/quick-notes/{id}"), None).await;
    assert_eq!(memo["group_id"], group);
    assert_eq!(memo["content"], body);
    cli(&["memo", "group", "rename", group, "--name", "Archive"])
        .await
        .unwrap();
    cli(&["memo", "group", "delete", group]).await.unwrap();
    cli(&["memo", "delete", id, "--version", "3"])
        .await
        .unwrap();
    server.abort();
}

#[tokio::test]
async fn history_can_defer_both_legacy_and_deduplicated_tool_images() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let (app, store, conversation) = streaming_test_app(vec![]).await;
    let agent = store.get_conversation(conversation).await.unwrap().agent_id;
    let mut large = png_bytes();
    large.resize(512_000, 0);
    let message: ChatMessage = serde_json::from_value(json!({
        "id":Uuid::new_v4(),"agent_id":agent,"conversation_id":conversation,
        "created_at":chrono::Utc::now(),"role":"tool","content":"{}",
        "attachments":[
            {"id":"small","name":"old.png","media_type":"image/png","source_type":"base64","data":test_png_base64()},
            {"id":"big","name":"new.png","media_type":"image/png","source_type":"base64","data":STANDARD.encode(&large)}
        ]
    })).unwrap();
    store
        .append_conversation_messages(conversation, std::slice::from_ref(&message))
        .await
        .unwrap();
    let get = |uri: String| {
        app.clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
    };
    let page = format!("/api/conversations/{conversation}/messages/page");
    let response = get(format!("{page}?lazy_tool_images=true")).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
    let lazy: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    for (index, expected) in [png_bytes(), large].into_iter().enumerate() {
        let image = &lazy["messages"][0]["attachments"][index];
        assert!(image.get("data").is_none());
        let url = image["url"].as_str().unwrap();
        let response = get(format!("{url}?max_edge=1600")).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["content-type"], "image/png");
        assert_eq!(
            to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap()
                .as_ref(),
            expected
        );
        assert_eq!(
            get(url.replace(&conversation.to_string(), &Uuid::new_v4().to_string()))
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
    }
    let raw = to_bytes(get(page).await.unwrap().into_body(), usize::MAX)
        .await
        .unwrap();
    let full: serde_json::Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(
        full["messages"][0]["attachments"],
        json!(message.attachments)
    );
    assert_eq!(
        store
            .read_conversation_context(conversation)
            .await
            .unwrap()
            .0[0]
            .attachments,
        message.attachments
    );
}

#[tokio::test]
async fn group_sync_reports_membership_and_transcript_changes_without_listing_history() {
    let (state, group, _) = group_test_state().await;
    let store = state.store.clone();
    let app = build_router(state);
    let topic = store
        .create_group_conversation(group.id, CreateConversationRequest { title: None })
        .await
        .unwrap();
    let path = format!("/api/conversations/{}/group-sync", topic.id);
    let (status, first) = json_api_request(&app, "GET", &path, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(first["message_count"], 0);
    assert_eq!(first["updated_at"], json!(topic.updated_at));
    assert!(first["run"].is_null());
    let (_, revisions) = json_api_request(&app, "GET", "/api/conversations/revisions", None).await;
    let scope = format!("group:{}", group.id);
    assert_eq!(revisions[&scope], first["revision"]);
    let (_, topics) = json_api_request(
        &app,
        "GET",
        &format!("/api/groups/{}/conversations", group.id),
        None,
    )
    .await;
    assert_eq!(topics[0]["active_task_count"], 0);
    store
        .update_conversation_title(topic.id, "changed".into())
        .await
        .unwrap();
    let (_, second) = json_api_request(&app, "GET", &path, None).await;
    assert_ne!(first["revision"], second["revision"]);
    store.delete_conversation(topic.id).await.unwrap();
    let (_, after) = json_api_request(&app, "GET", "/api/conversations/revisions", None).await;
    assert_ne!(second["revision"], after[&scope]);
}
