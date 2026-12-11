use std::{convert::Infallible, time::Duration};

use axum::{
    Json,
    extract::{Path, Query, State},
    response::sse::{Event, Sse},
};
use chrono::Utc;
use futures_util::Stream;
use serde::Deserialize;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::{
    app::{
        AppState,
        agent_executor::{AgentRunEvent, run_agent},
        chat::{
            normalize_attachments_for_llm, prepare_chat, prepare_chat_context, validate_attachments,
        },
        image::run_image,
        run_manager::{SequencedRunEvent, SteerMessage},
        tool_result::sanitize_tool_result_for_llm,
    },
    domain::{
        AgentRun, AgentRunStatus, ChatMessage, ChatMessageStatus, ChatRole, ChatSystemEvent,
        ContextCompactionEvent, ContextCompactionSource, Conversation, ConversationMessagePage,
        ConversationUsage, CreateConversationRequest, GenerationMode, ImageAttachment,
        SendMessageRequest, ThinkingLevel, UpdateConversationRequest,
    },
    error::{AppError, AppResult},
    llm::client::RequestOptions,
};

const MAX_AGENT_RUN_DURATION: Duration = Duration::from_secs(60 * 60);
const CONVERSATION_TITLE_TIMEOUT: Duration = Duration::from_secs(60);
const CONVERSATION_TITLE_CHAR_LIMIT: usize = 15;

fn request_options(
    settings: &crate::domain::AppSettings,
    thinking_level: Option<crate::domain::ThinkingLevel>,
) -> RequestOptions {
    RequestOptions {
        timeout: Duration::from_secs(settings.request_timeout_seconds.max(1)),
        retry_attempts: settings.request_retry_attempts.max(1),
        thinking_level,
        on_retry: None,
        is_compaction: false,
    }
}

pub async fn list_conversations(
    State(state): State<AppState>,
    Path(agent_id): Path<Uuid>,
) -> AppResult<Json<Vec<Conversation>>> {
    Ok(Json(state.store.list_conversations(agent_id).await?))
}

pub async fn list_active_agent_runs(
    State(state): State<AppState>,
    Path(agent_id): Path<Uuid>,
) -> AppResult<Json<Vec<AgentRun>>> {
    let ids = state.store.list_conversation_ids(agent_id).await?;
    Ok(Json(state.run_manager.active_for_conversations(&ids)))
}

pub async fn create_conversation(
    State(state): State<AppState>,
    Path(agent_id): Path<Uuid>,
    Json(request): Json<CreateConversationRequest>,
) -> AppResult<Json<Conversation>> {
    Ok(Json(
        state.store.create_conversation(agent_id, request).await?,
    ))
}

pub async fn delete_conversation(
    State(state): State<AppState>,
    Path(conversation_id): Path<Uuid>,
) -> AppResult<()> {
    if state
        .store
        .group_for_conversation(conversation_id)
        .await?
        .is_some()
    {
        crate::app::groups::stop(&state, conversation_id).await?;
    }
    state
        .run_manager
        .cancel_conversation_and_wait(conversation_id)
        .await?;
    state
        .terminal_manager
        .stop_all_for_conversation(conversation_id)
        .await;
    state.store.delete_conversation(conversation_id).await
}

pub async fn update_conversation(
    State(state): State<AppState>,
    Path(conversation_id): Path<Uuid>,
    Json(request): Json<UpdateConversationRequest>,
) -> AppResult<Json<Conversation>> {
    Ok(Json(
        state
            .store
            .update_conversation(conversation_id, request)
            .await?,
    ))
}

#[derive(Debug, Deserialize)]
pub struct GenerateConversationTitleRequest {
    pub content: String,
    #[serde(default)]
    pub locale: Option<String>,
}

pub async fn generate_conversation_title(
    State(state): State<AppState>,
    Path(conversation_id): Path<Uuid>,
    Json(request): Json<GenerateConversationTitleRequest>,
) -> AppResult<Json<Conversation>> {
    let content = request.content.trim();
    if content.chars().count() > 32_000 {
        return Err(AppError::BadRequest(
            "guidance content is too long".to_string(),
        ));
    }
    if content.is_empty() {
        return Err(AppError::BadRequest(
            "conversation title input cannot be empty".to_string(),
        ));
    }

    let settings = state.store.read_settings().await?;
    let provider_id = settings.conversation_title_provider_id.ok_or_else(|| {
        AppError::BadRequest("conversation title model is not configured".to_string())
    })?;
    let model_id = settings
        .conversation_title_model_id
        .as_deref()
        .filter(|model| !model.trim().is_empty())
        .ok_or_else(|| {
            AppError::BadRequest("conversation title model is not configured".to_string())
        })?
        .trim()
        .to_string();
    let provider = state.store.get_model_provider(provider_id).await?;
    if !provider.models.iter().any(|model| model == &model_id) {
        return Err(AppError::BadRequest(
            "conversation title model is not configured for the selected provider".to_string(),
        ));
    }

    let conversation = state.store.get_conversation(conversation_id).await?;
    let original_agent = state.store.get_agent(conversation.agent_id).await?;
    let title_agent = crate::domain::Agent {
        model_provider_id: provider.id,
        model_id,
        ..original_agent.clone()
    };
    let title_message = ChatMessage {
        id: Uuid::new_v4(),
        agent_id: title_agent.id,
        conversation_id,
        role: ChatRole::User,
        content: content.to_string(),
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
    };
    let language_instruction = match request.locale.as_deref() {
        Some("en") => "Write the title in English.",
        _ => "Write the title in Simplified Chinese (简体中文).",
    };
    let system_prompt = format!(
        "Read the user's message and summarize it as one conversation title no longer than 15 characters. {language_instruction} Output only the title itself. Do not output quotes, punctuation, labels, explanations, markdown, or any other text."
    );
    let client = state.llm_registry.client_for(&provider)?;
    let output = tokio::time::timeout(
        CONVERSATION_TITLE_TIMEOUT,
        client.complete(
            &title_agent,
            &provider,
            &[title_message],
            &system_prompt,
            RequestOptions {
                timeout: CONVERSATION_TITLE_TIMEOUT,
                retry_attempts: 1,
                thinking_level: None,
                on_retry: None,
                is_compaction: false,
            },
            None,
        ),
    )
    .await
    .map_err(|_| AppError::Llm("conversation title request timed out".to_string()))??;
    let title = normalize_generated_title(&output.content)
        .ok_or_else(|| AppError::Llm("conversation title response was empty".to_string()))?;

    Ok(Json(
        state
            .store
            .update_conversation_title(conversation_id, title)
            .await?,
    ))
}

fn normalize_generated_title(content: &str) -> Option<String> {
    let title = content
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?
        .trim_matches(|character| matches!(character, '`' | '*' | '"' | '\''))
        .trim();
    let title = title
        .strip_prefix("标题：")
        .or_else(|| title.strip_prefix("标题:"))
        .or_else(|| title.strip_prefix("Title:"))
        .unwrap_or(title)
        .trim();
    let title = title
        .chars()
        .take(CONVERSATION_TITLE_CHAR_LIMIT)
        .collect::<String>();
    (!title.is_empty()).then_some(title)
}

pub async fn read_conversation_message_page(
    State(state): State<AppState>,
    Path(conversation_id): Path<Uuid>,
    Query(query): Query<ConversationMessagesQuery>,
) -> AppResult<Json<ConversationMessagePage>> {
    Ok(Json(
        state
            .store
            .read_conversation_message_page(
                conversation_id,
                query.before,
                query.limit.unwrap_or(80).clamp(20, 200),
            )
            .await?,
    ))
}

pub async fn read_conversation_usage(
    State(state): State<AppState>,
    Path(conversation_id): Path<Uuid>,
) -> AppResult<Json<ConversationUsage>> {
    Ok(Json(
        state.store.read_conversation_usage(conversation_id).await?,
    ))
}

pub async fn compress_conversation_context(
    State(state): State<AppState>,
    Path(conversation_id): Path<Uuid>,
) -> AppResult<Json<ContextCompactionEvent>> {
    // Manual compaction needs the same conversation-level exclusion as an
    // agent run, but it is not itself an AgentRun. Creating a run record here
    // leaves an entry stuck in `running` because this request has no run loop
    // that can call `RunManager::finish`; the frontend then resumes that ghost
    // run and keeps showing the Stop button forever.
    let _conversation_lock = state.run_manager.try_start(conversation_id)?;
    let settings = state.store.read_settings().await?;
    let prepared = prepare_chat_context(&state, conversation_id, ThinkingLevel::Off).await?;
    let history = state
        .store
        .read_conversation_messages(conversation_id)
        .await?;
    let config = crate::app::context_compress::CompactionConfig::from_agent_provider_and_threshold(
        &prepared.agent,
        &prepared.provider,
        settings.context_compress_threshold_percent,
        Some(ThinkingLevel::Off),
    );
    let options = request_options(&settings, Some(ThinkingLevel::Off));
    let outcome = crate::app::context_compress::force_compact::<()>(
        &state.llm_registry.client_for(&prepared.provider)?,
        &prepared.agent,
        &prepared.provider,
        &config,
        &prepared.system_prompt,
        &options,
        None,
        None,
        history,
        state.store.read_context_checkpoint(conversation_id).await?,
        None,
    )
    .await?;
    if !outcome.did_compact {
        return Err(AppError::BadRequest(
            "conversation has no context that can be compacted".to_string(),
        ));
    }
    if let Some(checkpoint) = outcome.checkpoint {
        state
            .store
            .write_context_checkpoint(conversation_id, checkpoint)
            .await?;
    }
    let event = ContextCompactionEvent {
        source: ContextCompactionSource::Manual,
        threshold_percent: config.threshold_percent,
        before_tokens: outcome.estimated_tokens_before,
        after_tokens: outcome.estimated_tokens_after,
        created_at: Utc::now(),
    };
    let marker = ChatMessage {
        id: Uuid::new_v4(),
        agent_id: prepared.agent.id,
        conversation_id,
        role: ChatRole::Assistant,
        content: String::new(),
        reasoning_content: None,
        openai_response_items: Vec::new(),
        status: ChatMessageStatus::Done,
        created_at: Utc::now(),
        tool_calls: None,
        tool_call_id: None,
        attachments: Vec::new(),
        usage: None,
        shortcut_actions: Vec::new(),
        system_event: Some(ChatSystemEvent::ContextCompacted(event.clone())),
    };
    state
        .store
        .append_conversation_messages(conversation_id, &[marker])
        .await?;
    Ok(Json(event))
}

pub async fn read_task_plan(
    State(state): State<AppState>,
    Path(conversation_id): Path<Uuid>,
) -> AppResult<Json<Option<crate::domain::TaskPlan>>> {
    state.store.get_conversation(conversation_id).await?;
    Ok(Json(state.store.read_task_plan(conversation_id).await?))
}

pub async fn read_task_plans(
    State(state): State<AppState>,
    Path(conversation_id): Path<Uuid>,
) -> AppResult<Json<Vec<crate::domain::TaskPlan>>> {
    state.store.get_conversation(conversation_id).await?;
    Ok(Json(state.store.read_task_plans(conversation_id).await?))
}

#[derive(Debug, Deserialize)]
pub struct ConversationMessagesQuery {
    before: Option<Uuid>,
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub struct RunEventsQuery {
    #[serde(default)]
    after: u64,
}

pub async fn create_message_run(
    State(state): State<AppState>,
    Path(conversation_id): Path<Uuid>,
    Json(request): Json<SendMessageRequest>,
) -> AppResult<Json<AgentRun>> {
    Ok(Json(
        start_message_run(state, conversation_id, request).await?,
    ))
}

#[derive(Debug, Deserialize)]
pub struct SteerRunRequest {
    pub content: String,
    #[serde(default)]
    pub attachments: Vec<ImageAttachment>,
}

pub async fn steer_run(
    State(state): State<AppState>,
    Path(run_id): Path<Uuid>,
    Json(request): Json<SteerRunRequest>,
) -> AppResult<()> {
    let content = request.content.trim();
    validate_steer_payload(content, &request.attachments)?;
    let proxy = state.run_manager.get(run_id)?;
    let direct = if state
        .store
        .group_for_conversation(proxy.conversation_id)
        .await?
        .is_some()
    {
        state
            .store
            .list_group_dispatches(Some(proxy.conversation_id))
            .await?
            .into_iter()
            .find(|task| {
                task.direct && task.coordinator_run_id == Some(run_id) && task.status == "running"
            })
    } else {
        None
    };
    let target_run_id = if let Some(task) = &direct {
        task.run_id
            .ok_or_else(|| AppError::Conflict("the mentioned member is still queued".into()))?
    } else {
        run_id
    };
    let run = state.run_manager.get(target_run_id)?;
    let conversation = state.store.get_conversation(run.conversation_id).await?;
    let agent = state.store.get_agent(conversation.agent_id).await?;
    let mut llm_attachments = request.attachments.clone();
    if !llm_attachments.is_empty() {
        let provider = state
            .store
            .get_model_provider(agent.model_provider_id)
            .await?;
        if !provider
            .model_configs
            .iter()
            .any(|config| config.model_id == agent.model_id && config.multimodal)
        {
            return Err(AppError::BadRequest(
                "the selected model is not configured for multimodal image input".to_string(),
            ));
        }
        normalize_attachments_for_llm(&mut llm_attachments).await?;
    }
    let message = ChatMessage {
        id: Uuid::new_v4(),
        agent_id: agent.id,
        conversation_id: run.conversation_id,
        role: ChatRole::User,
        content: content.to_string(),
        reasoning_content: None,
        openai_response_items: Vec::new(),
        status: ChatMessageStatus::Done,
        created_at: Utc::now(),
        tool_calls: None,
        tool_call_id: None,
        attachments: request.attachments.clone(),
        usage: None,
        shortcut_actions: Vec::new(),
        system_event: None,
    };
    state
        .run_manager
        .steer(
            target_run_id,
            SteerMessage {
                message: message.clone(),
                llm_attachments,
            },
            state.store.append_conversation_messages(
                message.conversation_id,
                std::slice::from_ref(&message),
            ),
        )
        .await?;
    if let Some(task) = direct {
        let agent = state.store.get_agent(task.agent_id).await?;
        let mut message = crate::app::groups::message(
            proxy.conversation_id,
            task.agent_id,
            ChatRole::User,
            format!("@{} {}", agent.name, content),
        );
        message.attachments = request.attachments;
        state
            .store
            .append_conversation_messages(proxy.conversation_id, &[message.clone()])
            .await?;
        state
            .run_manager
            .record_event(run_id, AgentRunEvent::User(message));
    } else {
        // The executor also emits this message when it consumes guidance at the
        // next safe model turn. Emitting it on admission makes the running web
        // conversation show the guidance immediately; the durable message id
        // lets the client deduplicate the later consumption event.
        state
            .run_manager
            .record_event(run_id, AgentRunEvent::User(message));
    }
    Ok(())
}

fn validate_steer_payload(content: &str, attachments: &[ImageAttachment]) -> AppResult<()> {
    if content.is_empty() && attachments.is_empty() {
        return Err(AppError::BadRequest(
            "guidance content and attachments cannot both be empty".to_string(),
        ));
    }
    if content.chars().count() > 100_000 {
        return Err(AppError::BadRequest(
            "guidance content is too long".to_string(),
        ));
    }
    validate_attachments(attachments)
}

pub async fn start_message_run(
    state: AppState,
    conversation_id: Uuid,
    request: SendMessageRequest,
) -> AppResult<AgentRun> {
    validate_message_request(&request)?;
    let mut mention_agent_ids = request.mention_agent_ids.clone();
    if let Some(agent_id) = request.mention_agent_id {
        mention_agent_ids.push(agent_id);
    }
    let mut unique_mentions = Vec::new();
    for agent_id in mention_agent_ids {
        if !unique_mentions.contains(&agent_id) {
            unique_mentions.push(agent_id);
        }
    }
    if !unique_mentions.is_empty() {
        if request.restart_from_message_id.is_some() {
            return Err(AppError::BadRequest(
                "restart is unavailable for direct group mentions".into(),
            ));
        }
        return crate::app::groups::start_direct(state, conversation_id, request, unique_mentions)
            .await;
    }
    let group = state.store.group_for_conversation(conversation_id).await?;
    let run = start_agent_run(state.clone(), conversation_id, request, None).await?;
    if group.is_some() {
        state
            .store
            .set_group_stopped(conversation_id, false)
            .await?;
    }
    Ok(run)
}

pub(crate) async fn start_agent_run(
    state: AppState,
    conversation_id: Uuid,
    request: SendMessageRequest,
    trigger: Option<ChatMessage>,
) -> AppResult<AgentRun> {
    validate_message_request(&request)?;
    // Image runs intentionally bypass prepare_chat and run_agent: image models
    // receive only the prompt and reference images, never chat history or tools.
    if request.generation_mode == GenerationMode::Image {
        return create_image_run(state, conversation_id, request).await;
    }
    if let Some(goal_mode) = request.goal_mode {
        state
            .store
            .set_conversation_goal_mode(conversation_id, goal_mode)
            .await?;
    }
    let settings = state.store.read_settings().await?;
    let mut registration = state.run_manager.create(conversation_id)?;
    let steer_receiver = state.run_manager.take_steer_receiver(&mut registration);
    let run_id = registration.info.id;
    let mut prepared = match if request.plan_mode {
        crate::app::chat::prepare_chat_plan_mode(
            &state,
            conversation_id,
            &request.content,
            &request.attachments,
            request.thinking_level,
            request.restart_from_message_id,
        )
        .await
    } else {
        prepare_chat(
            &state,
            conversation_id,
            &request.content,
            &request.attachments,
            request.thinking_level,
            request.restart_from_message_id,
        )
        .await
    } {
        Ok(prepared) => prepared,
        Err(error) => {
            state
                .run_manager
                .finish(run_id, AgentRunStatus::Failed, Some(error.to_string()));
            return Err(error);
        }
    };
    state.run_manager.set_responder(run_id, prepared.agent.id);
    prepared.user_message.shortcut_actions = request.shortcut_actions;
    if let Some(trigger) = trigger {
        prepared.user_message = trigger;
    }
    state
        .run_manager
        .set_user_message(run_id, prepared.user_message.id);
    let info = state.run_manager.get(run_id)?;
    let options = request_options(&settings, prepared.thinking_level);
    let use_streaming_llm = request.stream;
    let manager = state.run_manager.clone();
    let terminal_manager = state.terminal_manager.clone();
    let store = state.store.clone();
    let mut cancel = registration.cancel.clone();
    let (event_sender, mut event_receiver) = mpsc::channel(256);
    let event_manager = manager.clone();
    let forwarding = tokio::spawn(async move {
        let mut pending_delta = String::new();
        let mut pending_reasoning_delta = String::new();
        let flush_pending = |pending_delta: &mut String, pending_reasoning_delta: &mut String| {
            if !pending_reasoning_delta.is_empty() {
                event_manager.record_event(
                    run_id,
                    AgentRunEvent::ReasoningDelta(std::mem::take(pending_reasoning_delta)),
                );
            }
            if !pending_delta.is_empty() {
                event_manager
                    .record_event(run_id, AgentRunEvent::Delta(std::mem::take(pending_delta)));
            }
        };
        let mut flush_interval = tokio::time::interval(Duration::from_millis(32));
        flush_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = flush_interval.tick(), if !pending_delta.is_empty() || !pending_reasoning_delta.is_empty() => {
                    flush_pending(&mut pending_delta, &mut pending_reasoning_delta);
                }
                event = event_receiver.recv() => {
                    let Some(event) = event else {
                        flush_pending(&mut pending_delta, &mut pending_reasoning_delta);
                        break;
                    };
                    match event {
                        AgentRunEvent::Delta(delta) => {
                            pending_delta.push_str(&delta);
                            if pending_delta.len() >= 8 * 1024 {
                                event_manager.record_event(
                                    run_id,
                                    AgentRunEvent::Delta(std::mem::take(&mut pending_delta)),
                                );
                            }
                        }
                        AgentRunEvent::ReasoningDelta(delta) => {
                            pending_reasoning_delta.push_str(&delta);
                            if pending_reasoning_delta.len() >= 8 * 1024 {
                                event_manager.record_event(
                                    run_id,
                                    AgentRunEvent::ReasoningDelta(std::mem::take(&mut pending_reasoning_delta)),
                                );
                            }
                        }
                        event => {
                            flush_pending(&mut pending_delta, &mut pending_reasoning_delta);
                            event_manager.record_event(run_id, event);
                        }
                    }
                }
            }
        }
    });

    tokio::spawn(async move {
        let _registration = registration;
        let run = run_agent(
            state,
            prepared,
            options,
            use_streaming_llm,
            Some(event_sender.clone()),
            steer_receiver,
        );
        let outcome = tokio::select! {
            result = tokio::time::timeout(MAX_AGENT_RUN_DURATION, run) => {
                match result {
                    Ok(Ok(_)) => (AgentRunStatus::Completed, None, None),
                    Ok(Err(error)) => {
                        let message = error.to_string();
                        (AgentRunStatus::Failed, Some(message.clone()), Some(AgentRunEvent::Error(message)))
                    }
                    Err(_) => {
                        terminal_manager.stop_for_conversation(conversation_id).await;
                        let message = "agent run exceeded the 60 minute deadline".to_string();
                        (AgentRunStatus::Failed, Some(message.clone()), Some(AgentRunEvent::Error(message)))
                    }
                }
            }
            _ = cancel.changed() => {
                terminal_manager.stop_for_conversation(conversation_id).await;
                let _ = store.fail_streaming_messages(conversation_id).await;
                (AgentRunStatus::Cancelled, None, Some(AgentRunEvent::Cancelled))
            }
        };
        // A failed or cancelled run can leave an assistant tool call persisted
        // just before its result. Keep the conversation protocol-complete even
        // when the run future ended before its own cleanup could run.
        let _ = store.repair_incomplete_tool_calls(conversation_id).await;
        if let Some(event) = outcome.2 {
            let _ = event_sender.send(event).await;
        }
        drop(event_sender);
        let _ = forwarding.await;
        manager.finish(run_id, outcome.0, outcome.1);
    });

    Ok(info)
}

fn validate_message_request(request: &SendMessageRequest) -> AppResult<()> {
    if request.content.chars().count() > 100_000 {
        return Err(AppError::BadRequest(
            "message content is too long".to_string(),
        ));
    }
    if request.shortcut_actions.len() > 64 {
        return Err(AppError::BadRequest(
            "too many shortcut actions".to_string(),
        ));
    }
    Ok(())
}

async fn create_image_run(
    state: AppState,
    conversation_id: Uuid,
    request: SendMessageRequest,
) -> AppResult<AgentRun> {
    let settings = state.store.read_settings().await?;
    let conversation = state.store.get_conversation(conversation_id).await?;
    let agent = state.store.get_agent(conversation.agent_id).await?;
    let provider = state
        .store
        .get_model_provider(agent.model_provider_id)
        .await?;
    let registration = state.run_manager.create(conversation_id)?;
    let run_id = registration.info.id;
    let info = registration.info.clone();
    let user_message_id = Uuid::new_v4();
    state.run_manager.set_user_message(run_id, user_message_id);
    let manager = state.run_manager.clone();
    let mut cancel = registration.cancel.clone();
    let (event_sender, mut event_receiver) = mpsc::channel(64);
    let event_manager = manager.clone();
    let forwarding = tokio::spawn(async move {
        while let Some(event) = event_receiver.recv().await {
            event_manager.record_event(run_id, event);
        }
    });
    let options = request_options(&settings, None);
    tokio::spawn(async move {
        let _registration = registration;
        let run = run_image(
            state,
            conversation_id,
            user_message_id,
            agent,
            provider,
            request.content,
            request.attachments,
            request.restart_from_message_id,
            options,
            Some(event_sender.clone()),
        );
        let outcome = tokio::select! {
            result = tokio::time::timeout(MAX_AGENT_RUN_DURATION, run) => {
                match result {
                    Ok(Ok(())) => (AgentRunStatus::Completed, None, None),
                    Ok(Err(error)) => {
                        let message = error.to_string();
                        (AgentRunStatus::Failed, Some(message.clone()), Some(AgentRunEvent::Error(message)))
                    }
                    Err(_) => {
                        let message = "image run exceeded the 60 minute deadline".to_string();
                        (AgentRunStatus::Failed, Some(message.clone()), Some(AgentRunEvent::Error(message)))
                    }
                }
            }
            _ = cancel.changed() => (AgentRunStatus::Cancelled, None, Some(AgentRunEvent::Cancelled)),
        };
        if let Some(event) = outcome.2 {
            let _ = event_sender.send(event).await;
        }
        drop(event_sender);
        let _ = forwarding.await;
        manager.finish(run_id, outcome.0, outcome.1);
    });
    Ok(info)
}

pub async fn active_conversation_run(
    State(state): State<AppState>,
    Path(conversation_id): Path<Uuid>,
) -> Json<Option<AgentRun>> {
    Json(state.run_manager.active_for_conversation(conversation_id))
}

pub async fn cancel_run(
    State(state): State<AppState>,
    Path(run_id): Path<Uuid>,
) -> AppResult<Json<AgentRun>> {
    Ok(Json(state.run_manager.cancel_and_wait(run_id).await?))
}

pub async fn read_run(
    State(state): State<AppState>,
    Path(run_id): Path<Uuid>,
) -> AppResult<Json<AgentRun>> {
    Ok(Json(state.run_manager.get(run_id)?))
}

pub async fn stream_run_events(
    State(state): State<AppState>,
    Path(run_id): Path<Uuid>,
    Query(query): Query<RunEventsQuery>,
) -> AppResult<Sse<impl Stream<Item = Result<Event, Infallible>>>> {
    let manager = state.run_manager.clone();
    let subscription = manager.subscribe(run_id, query.after)?;
    let stream = async_stream::stream! {
        let mut cursor = query.after;
        let mut replay = subscription.replay;
        let mut receiver = subscription.receiver;
        let mut terminal = subscription.terminal;
        loop {
            for event in replay.drain(..) {
                if event.sequence <= cursor {
                    continue;
                }
                cursor = event.sequence;
                let done = run_event_is_terminal(&event.event);
                yield Ok(sequenced_event_to_sse(event));
                if done {
                    return;
                }
            }
            if terminal {
                return;
            }
            match receiver.recv().await {
                Ok(event) => {
                    if event.sequence <= cursor {
                        continue;
                    }
                    cursor = event.sequence;
                    let done = run_event_is_terminal(&event.event);
                    yield Ok(sequenced_event_to_sse(event));
                    if done {
                        return;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    match manager.subscribe(run_id, cursor) {
                        Ok(next) => {
                            replay = next.replay;
                            receiver = next.receiver;
                            terminal = next.terminal;
                        }
                        Err(_) => return,
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            }
        }
    };
    Ok(Sse::new(stream).keep_alive(
        axum::response::sse::KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keep-alive"),
    ))
}

fn agent_event_to_sse(event: AgentRunEvent) -> Event {
    match event {
        AgentRunEvent::User(message) => json_event("user", &message),
        AgentRunEvent::Assistant(message) => json_event("assistant", &message),
        AgentRunEvent::Usage(usage) => json_event("usage", &usage),
        AgentRunEvent::ContextCompacted(event) => json_event("context_compacted", &event),
        AgentRunEvent::Delta(delta) => json_event("delta", &serde_json::json!({ "text": delta })),
        AgentRunEvent::ReasoningDelta(delta) => {
            json_event("reasoning_delta", &serde_json::json!({ "text": delta }))
        }
        AgentRunEvent::Phase {
            phase,
            iteration,
            call_id,
        } => {
            let mut data = serde_json::json!({
                "phase": phase,
                "iteration": iteration,
            });
            if let Some(call_id) = call_id {
                data["call_id"] = serde_json::Value::String(call_id);
            }
            json_event("phase", &data)
        }
        AgentRunEvent::Retry {
            attempt,
            max_attempts,
            reason,
        } => json_event(
            "retry",
            &serde_json::json!({
                "attempt": attempt,
                "max_attempts": max_attempts,
                "reason": reason,
            }),
        ),
        AgentRunEvent::ToolCall {
            call_id,
            name,
            arguments,
            permission_mode,
        } => json_event(
            "tool_call",
            &serde_json::json!({
                "call_id": call_id,
                "name": name,
                "arguments": arguments,
                "permission_mode": permission_mode,
            }),
        ),
        AgentRunEvent::ToolCallStarted {
            call_id,
            name,
            permission_mode,
        } => json_event(
            "tool_call_started",
            &serde_json::json!({
                "call_id": call_id,
                "name": name,
                "permission_mode": permission_mode,
            }),
        ),
        AgentRunEvent::ToolCallArgsDelta { call_id, arguments } => json_event(
            "tool_call_args_delta",
            &serde_json::json!({
                "call_id": call_id,
                "arguments": arguments,
            }),
        ),
        AgentRunEvent::ToolResult { call_id, result } => json_event(
            "tool_result",
            &serde_json::json!({
                "call_id": call_id,
                "result": sanitize_tool_result_for_llm(&result),
            }),
        ),
        AgentRunEvent::PlanModeInteraction { call_id, arguments } => json_event(
            "plan_mode_interaction",
            &serde_json::json!({ "call_id": call_id, "arguments": arguments }),
        ),
        AgentRunEvent::ApprovalRequired {
            call_id,
            agent_id,
            command,
            approval_id,
            cwd,
            runtime,
            permission,
            justification,
            background,
        } => {
            let mut data = serde_json::json!({
                "call_id": call_id,
                "agent_id": agent_id,
                "command": command,
                "approval_id": approval_id,
                "runtime": runtime,
                "permission": permission,
                "background": background,
            });
            if let Some(cwd) = cwd {
                data["cwd"] = serde_json::Value::String(cwd);
            }
            if let Some(justification) = justification {
                data["justification"] = serde_json::Value::String(justification);
            }
            json_event("approval_required", &data)
        }
        AgentRunEvent::Done => Event::default().event("done").data("ok"),
        AgentRunEvent::Cancelled => Event::default().event("cancelled").data("ok"),
        AgentRunEvent::Error(error) => Event::default().event("error").data(error),
    }
}

fn run_event_is_terminal(event: &AgentRunEvent) -> bool {
    matches!(
        event,
        AgentRunEvent::Done | AgentRunEvent::Cancelled | AgentRunEvent::Error(_)
    )
}

fn sequenced_event_to_sse(event: SequencedRunEvent) -> Event {
    agent_event_to_sse(event.event).id(event.sequence.to_string())
}

fn json_event<T: serde::Serialize>(name: &'static str, value: &T) -> Event {
    Event::default()
        .event(name)
        .json_data(value)
        .unwrap_or_else(|error| {
            Event::default()
                .event("error")
                .data(format!("failed to serialize {name} event: {error}"))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image_attachment() -> ImageAttachment {
        ImageAttachment {
            id: "steer-image".to_string(),
            name: "steer.png".to_string(),
            media_type: "image/png".to_string(),
            is_mask: false,
            source: crate::domain::ImageSource::Base64 {
                data: "iVBORw0KGgo=".to_string(),
            },
        }
    }

    #[test]
    fn steer_request_accepts_images_without_text() {
        let request: SteerRunRequest = serde_json::from_value(serde_json::json!({
            "content": "",
            "attachments": [{
                "id": "steer-image",
                "name": "steer.png",
                "media_type": "image/png",
                "source_type": "base64",
                "data": "iVBORw0KGgo="
            }]
        }))
        .expect("steer payload with attachments should deserialize");

        assert!(request.content.is_empty());
        assert_eq!(request.attachments.len(), 1);
        assert!(validate_steer_payload("", &request.attachments).is_ok());
    }

    #[test]
    fn steer_request_rejects_empty_text_and_images() {
        let error = validate_steer_payload("", &[]).expect_err("steer needs text or an image");
        assert!(error.to_string().contains("cannot both be empty"));
    }

    #[test]
    fn steer_request_validates_attachments() {
        let mut attachment = image_attachment();
        attachment.media_type = "image/bmp".to_string();
        let error = validate_steer_payload("look", &[attachment])
            .expect_err("unsupported image types should be rejected");
        assert!(error.to_string().contains("unsupported image type"));
    }
}
