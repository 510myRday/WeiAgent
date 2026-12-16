use axum::{
    Json,
    extract::{Path, Query, State},
};
use chrono::Utc;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    app::{AppState, handlers::conversations::start_message_run},
    domain::{
        AgentRunStatus, AssistantTask, AssistantTaskRun, AssistantTaskSettings,
        AssistantTaskSource, AssistantTaskStatus, AssistantTaskSummary, AssistantTaskView,
        ChatRole, CreateConversationRequest, CreateTaskRequest, NewAssistantTask, RunTaskRequest,
        SendMessageRequest, ThinkingLevel, UpdateTaskRequest, UpdateTaskSettingsRequest,
    },
    error::{AppError, AppResult},
};

const MAX_TASK_RUNS_PER_TASK: usize = 50;

#[derive(Debug, Default, Deserialize)]
pub struct ListTasksQuery {
    #[serde(default)]
    view: Option<String>,
    #[serde(default)]
    search: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    offset: Option<usize>,
}

pub async fn list_tasks(
    State(state): State<AppState>,
    Query(query): Query<ListTasksQuery>,
) -> AppResult<Json<Vec<AssistantTask>>> {
    let view = match query.view.as_deref().map(str::trim).filter(|value| !value.is_empty()) {
        None => AssistantTaskView::Inbox,
        Some(value) => AssistantTaskView::parse(value).ok_or_else(|| {
            AppError::BadRequest(
                "view must be one of today, inbox, done, or all".to_string(),
            )
        })?,
    };
    Ok(Json(
        state
            .store
            .list_tasks(
                view,
                query.search,
                query.limit.unwrap_or(100).clamp(1, 500),
                query.offset.unwrap_or(0),
            )
            .await?,
    ))
}

pub async fn create_task(
    State(state): State<AppState>,
    Json(request): Json<CreateTaskRequest>,
) -> AppResult<Json<AssistantTask>> {
    let (source, source_conversation_id) = match request.source_conversation_id {
        Some(conversation_id) => {
            state.store.get_conversation(conversation_id).await?;
            (AssistantTaskSource::Agent, Some(conversation_id))
        }
        None => (AssistantTaskSource::Web, None),
    };
    Ok(Json(
        state
            .store
            .create_task(NewAssistantTask {
                title: request.title,
                notes: request.notes,
                due_at: request.due_at,
                remind_at: request.remind_at,
                source,
                source_conversation_id,
                source_channel_id: None,
                executor_agent_id: request.executor_agent_id,
                executor_group_id: request.executor_group_id,
                default_instruction: request.default_instruction,
            })
            .await?,
    ))
}

pub async fn task_summary(
    State(state): State<AppState>,
) -> AppResult<Json<AssistantTaskSummary>> {
    Ok(Json(state.store.task_summary().await?))
}

pub async fn read_task_settings(
    State(state): State<AppState>,
) -> AppResult<Json<AssistantTaskSettings>> {
    Ok(Json(state.store.task_settings().await?))
}

pub async fn update_task_settings(
    State(state): State<AppState>,
    Json(request): Json<UpdateTaskSettingsRequest>,
) -> AppResult<Json<AssistantTaskSettings>> {
    if let Some(Some(time)) = request.daily_digest_time.as_deref().map(Some) {
        validate_digest_time(time)?;
    }
    let settings = state.store.update_task_settings(request).await?;
    validate_digest_time(&settings.daily_digest_time)?;
    Ok(Json(settings))
}

fn validate_digest_time(value: &str) -> AppResult<()> {
    let value = value.trim();
    let (hour, minute) = value
        .split_once(':')
        .ok_or_else(|| AppError::BadRequest("daily digest time must use HH:MM".to_string()))?;
    let hour = hour
        .parse::<u32>()
        .map_err(|_| AppError::BadRequest("invalid daily digest hour".to_string()))?;
    let minute = minute
        .parse::<u32>()
        .map_err(|_| AppError::BadRequest("invalid daily digest minute".to_string()))?;
    if hour > 23 || minute > 59 {
        return Err(AppError::BadRequest(
            "daily digest time is out of range".to_string(),
        ));
    }
    Ok(())
}

pub async fn get_task(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
) -> AppResult<Json<AssistantTask>> {
    Ok(Json(state.store.find_task(&task_id).await?))
}

pub async fn update_task(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    Json(request): Json<UpdateTaskRequest>,
) -> AppResult<Json<AssistantTask>> {
    let task = state.store.find_task(&task_id).await?;
    Ok(Json(state.store.update_task(task.id, request).await?))
}

pub async fn delete_task(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
) -> AppResult<()> {
    let task = state.store.find_task(&task_id).await?;
    state.store.delete_task(task.id).await
}

pub async fn list_task_runs(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
) -> AppResult<Json<Vec<AssistantTaskRun>>> {
    let task = state.store.find_task(&task_id).await?;
    Ok(Json(state.store.list_task_runs(task.id).await?))
}

pub async fn start_task_run(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    Json(request): Json<RunTaskRequest>,
) -> AppResult<Json<AssistantTaskRun>> {
    let task = state.store.find_task(&task_id).await?;
    Ok(Json(
        run_task_record(state, task, request, None, None).await?,
    ))
}

pub async fn cancel_running_task_run(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
) -> AppResult<Json<AssistantTaskRun>> {
    let task = state.store.find_task(&task_id).await?;
    let run = state
        .store
        .list_task_runs(task.id)
        .await?
        .into_iter()
        .find(|run| run.status == "running")
        .ok_or_else(|| AppError::Conflict("task has no running execution".to_string()))?;
    cancel_task_run_record(state, task.id, run).await
}

pub async fn cancel_task_run(
    State(state): State<AppState>,
    Path((task_id, run_id)): Path<(String, Uuid)>,
) -> AppResult<Json<AssistantTaskRun>> {
    let task = state.store.find_task(&task_id).await?;
    let run = state
        .store
        .list_task_runs(task.id)
        .await?
        .into_iter()
        .find(|run| run.id == run_id)
        .ok_or(AppError::NotFound)?;
    cancel_task_run_record(state, task.id, run).await
}

async fn cancel_task_run_record(
    state: AppState,
    task_id: Uuid,
    run: AssistantTaskRun,
) -> AppResult<Json<AssistantTaskRun>> {
    if run.status == "cancelled" {
        return Ok(Json(run));
    }
    if run.status != "running" {
        return Err(AppError::Conflict(format!(
            "task run is already {}",
            run.status
        )));
    }
    let is_group_run = run.group_id.is_some()
        || state
            .store
            .group_for_conversation(run.conversation_id)
            .await?
            .is_some();
    if is_group_run {
        crate::app::groups::stop(&state, run.conversation_id).await?;
    } else if let Some(active) = state.run_manager.active_for_conversation(run.conversation_id) {
        state.run_manager.cancel_and_wait(active.id).await?;
    }
    // The background task-run waiter records the terminal status after the
    // agent run settles. Wait briefly for that bookkeeping before returning;
    // fall back to recording the cancellation directly if it was interrupted.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        let updated = state
            .store
            .list_task_runs(task_id)
            .await?
            .into_iter()
            .find(|item| item.id == run.id)
            .ok_or(AppError::NotFound)?;
        if updated.status != "running" {
            if updated.status != "completed" {
                state.store.reopen_task_after_failed_run(task_id).await?;
            }
            return Ok(Json(updated));
        }
        if tokio::time::Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    state
        .store
        .finish_task_run(
            run.id,
            "cancelled",
            Some("cancelled by user".to_string()),
            None,
        )
        .await?;
    state.store.reopen_task_after_failed_run(task_id).await?;
    let updated = state
        .store
        .list_task_runs(task_id)
        .await?
        .into_iter()
        .find(|item| item.id == run.id)
        .ok_or(AppError::NotFound)?;
    Ok(Json(updated))
}

/// Shared execution entry used by the HTTP API and channel commands.
///
/// A completed agent run leaves the task in `doing`: the user confirms the
/// result. A failed or cancelled run returns the task to `open` so it does not
/// get stuck.
pub async fn run_task_record(
    state: AppState,
    task: AssistantTask,
    request: RunTaskRequest,
    notify_channel_id: Option<Uuid>,
    fallback_agent_id: Option<Uuid>,
) -> AppResult<AssistantTaskRun> {
    if task.status == AssistantTaskStatus::Done {
        return Err(AppError::Conflict(
            "task is already completed; reopen it before running".to_string(),
        ));
    }
    if request.agent_id.is_some() && request.group_id.is_some() {
        return Err(AppError::BadRequest(
            "provide either agent_id or group_id, not both".to_string(),
        ));
    }
    let existing = state.store.list_task_runs(task.id).await?;
    if existing.iter().any(|run| run.status == "running") {
        return Err(AppError::Conflict("task is already running".to_string()));
    }
    if existing.iter().filter(|run| run.status != "running").count() >= MAX_TASK_RUNS_PER_TASK {
        return Err(AppError::Conflict(format!(
            "task has reached the maximum of {MAX_TASK_RUNS_PER_TASK} runs"
        )));
    }
    let (group_id, agent_id) = if let Some(group_id) = request.group_id {
        (Some(group_id), None)
    } else if let Some(agent_id) = request.agent_id {
        (None, Some(agent_id))
    } else if let Some(group_id) = task.executor_group_id {
        (Some(group_id), None)
    } else {
        (None, task.executor_agent_id.or(fallback_agent_id))
    };
    let title = format!(
        "任务 · {}",
        task.title.chars().take(40).collect::<String>()
    );
    let (agent_id, group_id, conversation) = if let Some(group_id) = group_id {
        let group = state.store.get_group(group_id).await?;
        let conversation = state
            .store
            .create_group_conversation(
                group.id,
                CreateConversationRequest { title: Some(title) },
            )
            .await?;
        (group.coordinator_agent_id, Some(group.id), conversation)
    } else {
        let agent_id = agent_id.ok_or_else(|| {
            AppError::BadRequest(
                "no execution agent or group is configured; pick one or set a default executor for the task"
                    .to_string(),
            )
        })?;
        let agent = state.store.get_agent(agent_id).await?;
        let conversation = state
            .store
            .create_conversation(
                agent.id,
                CreateConversationRequest { title: Some(title) },
            )
            .await?;
        (agent.id, None, conversation)
    };
    let instruction = request
        .instruction
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| {
            let value = task.default_instruction.trim();
            (!value.is_empty()).then(|| value.to_string())
        })
        .unwrap_or_else(|| default_run_instruction(&task));
    let run = AssistantTaskRun {
        id: Uuid::new_v4(),
        task_id: task.id,
        agent_id,
        group_id,
        conversation_id: conversation.id,
        status: "running".to_string(),
        instruction: instruction.clone(),
        output_preview: None,
        notify_channel_id,
        started_at: Utc::now(),
        finished_at: None,
        error: None,
    };
    if let Err(error) = state.store.insert_task_run(run.clone()).await {
        let _ = state.store.delete_conversation(conversation.id).await;
        return Err(error);
    }
    state
        .store
        .set_task_status(task.id, AssistantTaskStatus::Doing)
        .await?;

    let background_state = state.clone();
    let task_id = task.id;
    let task_title = task.title.clone();
    let run_id = run.id;
    let conversation_id = conversation.id;
    let request = SendMessageRequest {
        mention_agent_id: None,
        mention_agent_ids: Vec::new(),
        content: instruction,
        attachments: Vec::new(),
        thinking_level: ThinkingLevel::default(),
        stream: false,
        restart_from_message_id: None,
        shortcut_actions: Vec::new(),
        plan_mode: false,
        goal_mode: None,
    };
    // Register the underlying Agent run before returning the task run so a
    // caller can inspect or cancel it immediately without racing startup.
    let agent_run = match start_message_run(background_state.clone(), conversation_id, request).await {
        Ok(started) => started,
        Err(error) => {
            let message = error.to_string();
            let _ = background_state
                .store
                .finish_task_run(run_id, "failed", Some(message.clone()), None)
                .await;
            let _ = background_state
                .store
                .reopen_task_after_failed_run(task_id)
                .await;
            notify_run_result(
                &background_state,
                notify_channel_id,
                run_id,
                &task_title,
                false,
                &message,
            )
            .await;
            return Err(error);
        }
    };
    tokio::spawn(async move {
        let terminal = background_state.run_manager.wait_for_terminal(agent_run.id).await;
        let (mut status, mut error) = match terminal {
            Ok(agent_run) => (status_name(agent_run.status), agent_run.error),
            Err(error) => ("failed".to_string(), Some(error.to_string())),
        };
        if status == "completed" {
            if group_id.is_some() {
                let (group_status, group_error) =
                    wait_for_group_task_completion(&background_state, conversation_id).await;
                status = group_status;
                error = group_error;
            }
        } else if group_id.is_some() {
            let _ = crate::app::groups::stop(&background_state, conversation_id).await;
        }
        let preview = task_output_preview(&background_state, conversation_id).await;
        let _ = background_state
            .store
            .finish_task_run(run_id, &status, error.clone(), preview.clone())
            .await;
        if status != "completed" {
            let _ = background_state
                .store
                .reopen_task_after_failed_run(task_id)
                .await;
        }
        let detail = preview
            .clone()
            .or_else(|| error.clone())
            .unwrap_or_default();
        notify_run_result(
            &background_state,
            notify_channel_id,
            run_id,
            &task_title,
            status == "completed",
            &detail,
        )
        .await;
    });
    Ok(run)
}

/// A group task is complete only once delegated member work and any follow-up
/// coordinator turns have settled, not merely when the first coordinator run
/// returns.
async fn wait_for_group_task_completion(state: &AppState, conversation_id: Uuid) -> (String, Option<String>) {
    loop {
        if state.store.group_stopped(conversation_id).await.unwrap_or(false) {
            return ("cancelled".to_string(), None);
        }
        let dispatches = match state.store.list_group_dispatches(Some(conversation_id)).await {
            Ok(dispatches) => dispatches,
            Err(error) => return ("failed".to_string(), Some(error.to_string())),
        };
        let has_active_dispatch = dispatches
            .iter()
            .any(|dispatch| !matches!(dispatch.status.as_str(), "done" | "cancelled"));
        let has_active_run = state.run_manager.active_for_conversation(conversation_id).is_some();
        if !has_active_dispatch && !has_active_run {
            if let Some(dispatch) = dispatches.iter().find(|dispatch| {
                matches!(
                    dispatch.outcome.as_deref(),
                    Some("failed" | "cancelled" | "blocked")
                )
            }) {
                return (
                    "failed".to_string(),
                    dispatch.report.clone().or_else(|| {
                        Some("a group member could not complete its assigned task".to_string())
                    }),
                );
            }
            if let Some(dispatch) = dispatches.iter().find(|dispatch| dispatch.coordinator_error.is_some()) {
                return ("failed".to_string(), dispatch.coordinator_error.clone());
            }
            return ("completed".to_string(), None);
        }
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    }
}

fn status_name(status: AgentRunStatus) -> String {
    match status {
        AgentRunStatus::Running => "running",
        AgentRunStatus::Completed => "completed",
        AgentRunStatus::Failed => "failed",
        AgentRunStatus::Cancelled => "cancelled",
    }
    .to_string()
}

fn default_run_instruction(task: &AssistantTask) -> String {
    let mut prompt = String::from(
        "你正在处理 WeiAgent 任务中心的一条待办任务。请完成它，并用简洁的结果说明是否完成、做了什么、以及需要用户确认或补充的事项。\n\n",
    );
    prompt.push_str(&format!("任务：{}\n", task.title));
    if !task.notes.trim().is_empty() {
        prompt.push_str(&format!("\n备注：\n{}\n", task.notes.trim()));
    }
    if let Some(due_at) = task.due_at {
        prompt.push_str(&format!("\n截止时间：{}\n", due_at.to_rfc3339()));
    }
    prompt
}

async fn task_output_preview(state: &AppState, conversation_id: Uuid) -> Option<String> {
    let (messages, _) = state
        .store
        .read_conversation_context(conversation_id)
        .await
        .ok()?;
    let content = messages
        .into_iter()
        .rev()
        .find(|message| message.role == ChatRole::Assistant && !message.content.trim().is_empty())?
        .content;
    Some(content.chars().take(4000).collect())
}

async fn notify_run_result(
    state: &AppState,
    channel_id: Option<Uuid>,
    run_id: Uuid,
    task_title: &str,
    success: bool,
    detail: &str,
) {
    let Some(channel_id) = channel_id else {
        return;
    };
    let Ok(channel) = state.store.get_channel(channel_id).await else {
        return;
    };
    let detail = detail.trim();
    let detail = if detail.chars().count() > 1200 {
        format!("{}…", detail.chars().take(1200).collect::<String>())
    } else {
        detail.to_string()
    };
    let text = if success {
        format!(
            "🤖 任务执行完成 · 待你确认\n\n{task_title}\n\n{detail}\n\n确认完成可发送「/done」任务编号；需要修改可直接回复。"
        )
    } else {
        format!("⚠️ 任务执行未完成\n\n{task_title}\n\n{detail}")
    };
    let _ = state
        .store
        .queue_channel_text(
            channel.id,
            format!("task-run:{run_id}"),
            text,
            channel.context_token.clone(),
        )
        .await;
}
