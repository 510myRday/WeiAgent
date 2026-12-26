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
        scheduling::ExecutionPage, AgentRunStatus, AssistantTask, AssistantTaskRun,
        AssistantTaskSource, AssistantTaskStatus, AssistantTaskSummary, AssistantTaskView,
        ChatRole, CreateConversationRequest, CreateTaskRequest, NewAssistantTask, RunTaskRequest,
        SendMessageRequest, ThinkingLevel, UpdateTaskRequest,
    },
    error::{AppError, AppResult},
};

#[derive(Debug, Default, Deserialize)]
pub struct ListTasksQuery {
    #[serde(default)]
    view: Option<String>,
    #[serde(default)]
    automatic: bool,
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
                "unknown task view (all, manual, manual_with_runs, manual_without_runs, scheduled, automatic, paused, ended, todo, inbox, done, today)".to_string(),
            )
        })?,
    };
    Ok(Json(
        state
            .store
            .list_filtered_tasks(
                view,
                query.search,
                query.limit.unwrap_or(100).clamp(1, 500),
                query.offset.unwrap_or(0),
                query.automatic,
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
            .create_task_with_schedule(
                NewAssistantTask {
                    title: request.title,
                    notes: request.notes,
                    source,
                    source_conversation_id,
                    source_channel_id: None,
                    executor_agent_id: request.executor_agent_id,
                    executor_group_id: request.executor_group_id,
                    default_instruction: request.default_instruction,
                },
                request.schedule.map(|s| s.into_plan()),
                request.kind,
                request.execution_conversation_id,
                request.notify_channel_id,
            )
            .await?,
    ))
}

pub async fn task_summary(
    State(state): State<AppState>,
) -> AppResult<Json<AssistantTaskSummary>> {
    Ok(Json(state.store.task_summary().await?))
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
    Query(page): Query<ExecutionPage>,
) -> AppResult<Json<Vec<AssistantTaskRun>>> {
    let task = state.store.find_task(&task_id).await?;
    Ok(Json(state.store.task_runs_page(task.id, page).await?))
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
/// Manual executions never consume a schedule.
pub async fn run_task_record(
    state: AppState,
    task: AssistantTask,
    request: RunTaskRequest,
    notify_channel_id: Option<Uuid>,
    fallback_agent_id: Option<Uuid>,
) -> AppResult<AssistantTaskRun> {
    execute_task(
        state,
        task,
        request,
        notify_channel_id,
        fallback_agent_id,
        false,
    )
    .await
}

pub(crate) async fn execute_task(
    state: AppState,
    task: AssistantTask,
    request: RunTaskRequest,
    notify_channel_id: Option<Uuid>,
    fallback_agent_id: Option<Uuid>,
    scheduled: bool,
) -> AppResult<AssistantTaskRun> {
    let notify_channel_id = notify_channel_id
        .or_else(|| task.schedule.as_ref().and_then(|s| s.notify_channel_id))
        .or(task.notify_channel_id);
    if task.kind == crate::domain::tasks::TaskKind::Todo {
        return Err(AppError::BadRequest(
            "convert this to-do to a manual or scheduled task first".into(),
        ));
    }
    if scheduled && task.status == AssistantTaskStatus::Done {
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
    let (group_id, agent_id) = if let Some(group_id) = request.group_id {
        (Some(group_id), None)
    } else if let Some(agent_id) = request.agent_id {
        (None, Some(agent_id))
    } else if let Some(group_id) = task.executor_group_id {
        (Some(group_id), None)
    } else {
        (None, task.executor_agent_id.or(fallback_agent_id))
    };
    let title = format!("任务 · {}", task.title.chars().take(40).collect::<String>());
    let bound = request
        .conversation_id
        .or(task.execution_conversation_id)
        .or_else(|| task.schedule.as_ref().and_then(|p| p.conversation_id));
    let (agent_id, group_id, conversation) = if let Some(cid) = bound {
        let conversation = state.store.get_conversation(cid).await?;
        if state.store.group_for_conversation(cid).await?.map(|g| g.id) != group_id
            || group_id.is_none() && Some(conversation.agent_id) != agent_id
        {
            return Err(AppError::BadRequest(
                "conversation does not belong to executor".into(),
            ));
        }
        if state.run_manager.active_for_conversation(cid).is_some() {
            return Err(AppError::Conflict("conversation is busy".into()));
        }
        (conversation.agent_id, group_id, conversation)
    } else if let Some(group_id) = group_id {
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
    let instruction = task_run_instruction(&task, request.instruction.as_deref());
    let run = AssistantTaskRun {
        id: Uuid::new_v4(),
        task_id: task.id,
        agent_id,
        group_id,
        conversation_id: conversation.id,
        status: "running".to_string(),
        instruction: instruction.clone(),
        trigger_type: if scheduled { "scheduled" } else { "manual" }.into(),
        output_preview: None,
        notify_channel_id,
        started_at: Utc::now(),
        finished_at: None,
        error: None,
    };
    if let Err(error) = state
        .store
        .insert_task_run_checked(run.clone(), Some(task.clone()))
        .await
    {
        if bound.is_none() {
            let _ = state.store.delete_conversation(conversation.id).await;
        }
        return Err(error);
    }

    let background_state = state.clone();
    let task_title = task.title.clone();
    let run_id = run.id;
    let run_started = run.started_at;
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
        let (status, error) =
            wait_for_task_run(&background_state, agent_run.id, conversation_id, group_id).await;
        let output = task_output(&background_state, conversation_id, run_started).await;
        let preview = output.as_ref().map(|s| s.chars().take(4000).collect());
        let _ = background_state
            .store
            .finish_task_run(run_id, &status, error.clone(), preview)
            .await;
        let detail = output.or(error).unwrap_or_default();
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

pub(crate) async fn wait_for_task_run(
    state: &AppState,
    run_id: Uuid,
    conversation_id: Uuid,
    group_id: Option<Uuid>,
) -> (String, Option<String>) {
    let (status, error) = match state.run_manager.wait_for_terminal(run_id).await {
        Ok(run) => (status_name(run.status), run.error),
        Err(error) => ("failed".to_string(), Some(error.to_string())),
    };
    if group_id.is_some() {
        if status == "completed" {
            return wait_for_group_task_completion(state, conversation_id).await;
        }
        let _ = crate::app::groups::stop(state, conversation_id).await;
    }
    (status, error)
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

fn task_run_instruction(task: &AssistantTask, request_instruction: Option<&str>) -> String {
    let mut prompt = String::from(
        "你正在处理 WeiAgent 任务中心的一条执行任务。请完成它，并用简洁的结果说明是否完成、做了什么、以及需要用户确认或补充的事项。\n\n",
    );
    prompt.push_str(&format!("任务：{}\n", task.title));
    if !task.notes.trim().is_empty() {
        prompt.push_str(&format!("\n备注：\n{}\n", task.notes.trim()));
    }
    let extra_guidance = request_instruction
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            let value = task.default_instruction.trim();
            (!value.is_empty()).then_some(value)
        });
    if let Some(guidance) = extra_guidance {
        prompt.push_str(&format!("\n附加要求：\n{guidance}\n"));
    }
    prompt
}

async fn task_output(
    state: &AppState,
    conversation_id: Uuid,
    started_at: chrono::DateTime<Utc>,
) -> Option<String> {
    let (messages, _) = state
        .store
        .read_conversation_context(conversation_id)
        .await
        .ok()?;
    let content = messages
        .into_iter()
        .rev()
        .find(|message| {
            message.role == ChatRole::Assistant
                && message.status == crate::domain::ChatMessageStatus::Done
                && message.system_event.is_none()
                && message.tool_calls.as_ref().is_none_or(|v| v.is_null() || v.as_array().is_some_and(Vec::is_empty))
                && message.created_at >= started_at
                && !message.content.trim().is_empty()
        })?
        .content;
    Some(content)
}

fn task_run_notice(task_title: &str, success: bool, detail: &str) -> String {
    let heading = if success {
        "🤖 AI 执行完成"
    } else {
        "⚠️ AI 执行未完成"
    };
    let title = task_title.trim();
    let mut text = format!("{heading}\n\n标题：{title}\n\n执行结果：");
    let detail = detail.trim();
    if detail.is_empty() {
        text.push_str("无返回内容");
    } else if success {
        text.push_str(detail);
    } else {
        let mut chars = detail.chars();
        text.extend(chars.by_ref().take(1200));
        if chars.next().is_some() {
            text.push('…');
        }
    }
    text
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
    let text = task_run_notice(task_title, success, detail);
    if let Err(error) = state
        .store
        .queue_task_result(channel_id, run_id, text, success)
        .await
    {
        tracing::warn!(%channel_id, %run_id, %error, "task notification not queued");
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use uuid::Uuid;

    use super::*;

    fn task(title: &str, notes: &str, default_instruction: &str) -> AssistantTask {
        let now = Utc::now();
        AssistantTask {
            id: Uuid::new_v4(),
            seq: 1,
            kind: crate::domain::tasks::TaskKind::Manual,
            execution_conversation_id: None,
            notify_channel_id: None,
            last_run: None,
            schedule: None,
            title: title.to_string(),
            notes: notes.to_string(),
            status: AssistantTaskStatus::Open,
            source: AssistantTaskSource::Web,
            source_conversation_id: None,
            source_channel_id: None,
            executor_agent_id: None,
            executor_group_id: None,
            default_instruction: default_instruction.to_string(),
            completed_at: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn task_run_notice_labels_title_and_preserves_the_result() {
        let title = "下载报销文件";
        let report = format!("{}最后一行", "详细结果".repeat(1800));
        assert!(task_run_notice(title, true, &report).ends_with(&report));
        assert_eq!(
            task_run_notice(title, true, "下载报销文件\n\n已保存到下载目录。"),
            "🤖 AI 执行完成\n\n标题：下载报销文件\n\n执行结果：下载报销文件\n\n已保存到下载目录。"
        );
        assert_eq!(
            task_run_notice(title, false, "登录已过期。"),
            "⚠️ AI 执行未完成\n\n标题：下载报销文件\n\n执行结果：登录已过期。"
        );
        assert_eq!(
            task_run_notice(title, true, "  "),
            "🤖 AI 执行完成\n\n标题：下载报销文件\n\n执行结果：无返回内容"
        );
    }

    #[test]
    fn task_instruction_keeps_title_and_notes_with_default_guidance() {
        let task = task("切换账号", "先检查登录状态，再切换并验证。", "只看当前状态");
        let instruction = task_run_instruction(&task, None);

        assert!(instruction.contains("任务：切换账号"));
        assert!(instruction.contains("备注：\n先检查登录状态，再切换并验证。"));
        assert!(instruction.contains("附加要求：\n只看当前状态"));
        assert!(
            instruction.find("任务：切换账号").unwrap() < instruction.find("附加要求：").unwrap()
        );
    }

    #[test]
    fn request_guidance_replaces_default_guidance_without_dropping_task_content() {
        let task = task("整理周报", "汇总本周完成事项。", "默认要求");
        let instruction = task_run_instruction(&task, Some(" 保持简短  "));

        assert!(instruction.contains("任务：整理周报"));
        assert!(instruction.contains("备注：\n汇总本周完成事项。"));
        assert!(instruction.contains("附加要求：\n保持简短"));
        assert!(!instruction.contains("默认要求"));
    }

    #[test]
    fn task_instruction_omits_blank_notes_and_guidance() {
        let task = task("检查备份", "   ", "  ");
        let instruction = task_run_instruction(&task, Some("   "));

        assert!(instruction.contains("任务：检查备份"));
        assert!(!instruction.contains("备注："));
        assert!(!instruction.contains("附加要求："));
    }
}
