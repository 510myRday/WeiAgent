use std::time::Duration;

use chrono::{DateTime, Duration as ChronoDuration, Local, Timelike, Utc};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::domain::cron_expression::{self, parse_timezone_offset};

use crate::{
    app::{AppState, handlers::conversations::start_message_run},
    domain::{
        AssistantTask, AssistantTaskStatus, AssistantTaskView,
        ConversationHeartbeat, ConversationHeartbeatExecution, CreateConversationRequest,
        ScheduledTask, ScheduledTaskExecution, SendMessageRequest, ThinkingLevel,
    },
    error::{AppError, AppResult},
};

const TICK_SECONDS: u64 = 1;
const MAX_TASKS_PER_TICK: usize = 32;

pub fn start(state: AppState) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(TICK_SECONDS));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            if let Err(error) = tick(&state).await {
                tracing::warn!(%error, "scheduler tick failed");
            }
        }
    })
}

pub async fn tick(state: &AppState) -> AppResult<()> {
    process_heartbeats(state).await?;
    process_cron_tasks(state).await?;
    process_task_reminders(state).await?;
    process_task_daily_digest(state).await?;
    Ok(())
}

fn selected_notification_channels(
    channels: Vec<crate::domain::channels::Channel>,
    selected_ids: &[Uuid],
) -> Vec<crate::domain::channels::Channel> {
    if selected_ids.is_empty() {
        return Vec::new();
    }
    channels
        .into_iter()
        .filter(|channel| {
            channel.enabled
                && !channel.token.is_empty()
                && selected_ids.contains(&channel.id)
        })
        .collect()
}

async fn queue_task_message(
    state: &AppState,
    channel: &crate::domain::channels::Channel,
    key: String,
    text: String,
) -> bool {
    match state
        .store
        .queue_channel_text(
            channel.id,
            key,
            text,
            channel.context_token.clone(),
        )
        .await
    {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(%error, channel_id = %channel.id, "failed to queue task notification");
            false
        }
    }
}

fn format_task_due(task: &AssistantTask) -> String {
    task.due_at
        .map(|value| {
            value
                .with_timezone(&Local)
                .format("%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

async fn process_task_reminders(state: &AppState) -> AppResult<()> {
    let settings = state.store.task_settings().await?;
    if settings.reminder_channel_ids.is_empty() {
        return Ok(());
    }
    let channels = selected_notification_channels(
        state.store.list_channels().await?,
        &settings.reminder_channel_ids,
    );
    if channels.is_empty() {
        return Ok(());
    }
    let tasks = state
        .store
        .claim_due_task_reminders(Utc::now(), 32)
        .await?;
    for task in tasks {
        let mut text = format!("⏰ 任务提醒 · #{}
{}", task.seq, task.title);
        if let Some(due_at) = task.due_at {
            text.push_str(&format!(
                "
截止：{}",
                due_at.with_timezone(&Local).format("%m-%d %H:%M")
            ));
        }
        if !task.notes.trim().is_empty() {
            let notes = task.notes.trim().chars().take(300).collect::<String>();
            text.push_str(&format!("

{notes}"));
        }
        text.push_str("

回复「/done」任务编号可标记完成。");
        let remind_key = task
            .remind_at
            .map(|value| value.to_rfc3339())
            .unwrap_or_default();
        for channel in &channels {
            queue_task_message(
                state,
                channel,
                format!("task-reminder:{}:{}", task.id, remind_key),
                text.clone(),
            )
            .await;
        }
    }
    Ok(())
}

async fn process_task_daily_digest(state: &AppState) -> AppResult<()> {
    let settings = state.store.task_settings().await?;
    if !settings.daily_digest_enabled {
        return Ok(());
    }
    let now = Utc::now();
    if settings.reminder_channel_ids.is_empty() {
        return Ok(());
    }
    let channels = selected_notification_channels(
        state.store.list_channels().await?,
        &settings.reminder_channel_ids,
    );
    if channels.is_empty() {
        return Ok(());
    }
    for channel in &channels {
        state
            .store
            .retry_failed_task_digest_deliveries(channel.id)
            .await?;
    }
    let Some((hour, minute)) = parse_digest_time(&settings.daily_digest_time) else {
        return Ok(());
    };
    let local_now = now.with_timezone(&Local);
    if local_now.hour() < hour || (local_now.hour() == hour && local_now.minute() < minute) {
        return Ok(());
    }
    let date_key = crate::storage::local_date_key(now);
    if settings.last_digest_date.as_deref() == Some(date_key.as_str()) {
        return Ok(());
    }
    let summary = state.store.task_summary().await?;
    let inbox = state
        .store
        .list_tasks(AssistantTaskView::Inbox, None, 200, 0)
        .await?;
    let open = inbox
        .iter()
        .filter(|task| task.status != AssistantTaskStatus::Done)
        .count();
    let overdue = inbox
        .iter()
        .filter(|task| task.due_at.is_some_and(|due| due < now))
        .count();
    let (_, today_end) = crate::storage::local_day_bounds(now);
    let tomorrow_start = today_end;
    let tomorrow_end = today_end + ChronoDuration::days(1);
    let tomorrow_due = inbox
        .iter()
        .filter(|task| {
            task.due_at
                .is_some_and(|due| due >= tomorrow_start && due < tomorrow_end)
        })
        .count();
    let mut text = format!(
        "🗓 任务日报 · {}

今日新增 {} · 今日完成 {} · 未完成 {} · 逾期 {} · 明日到期 {}",
        local_now.format("%Y-%m-%d"),
        summary.added_today,
        summary.completed_today,
        open,
        overdue,
        tomorrow_due
    );
    let upcoming = inbox
        .iter()
        .filter(|task| task.status != AssistantTaskStatus::Done)
        .take(5)
        .collect::<Vec<_>>();
    if !upcoming.is_empty() {
        text.push_str("

待办：");
        for task in upcoming {
            let due = format_task_due(task);
            if due.is_empty() {
                text.push_str(&format!("
• #{} {}", task.seq, task.title));
            } else {
                text.push_str(&format!("
• #{} {}（{}）", task.seq, task.title, due));
            }
        }
    }
    text.push_str("

发送「/tasks」查看任务列表。");
    let digest_key = format!("task-digest:{date_key}");
    let mut queued = true;
    for channel in &channels {
        queued &= queue_task_message(
            state,
            channel,
            digest_key.clone(),
            text.clone(),
        )
        .await;
    }
    if !queued {
        return Ok(());
    }
    let mut complete = true;
    for channel in &channels {
        complete &= state
            .store
            .channel_delivery_complete(channel.id, digest_key.clone())
            .await?;
    }
    if complete {
        state.store.mark_daily_digest(&date_key).await?;
    }
    Ok(())
}

fn parse_digest_time(value: &str) -> Option<(u32, u32)> {
    let (hour, minute) = value.trim().split_once(':')?;
    let hour = hour.parse::<u32>().ok()?;
    let minute = minute.parse::<u32>().ok()?;
    (hour <= 23 && minute <= 59).then_some((hour, minute))
}

pub fn normalize_schedule(expression: &str) -> AppResult<String> {
    cron_expression::parse(expression)?;
    Ok(expression.split_whitespace().collect::<Vec<_>>().join(" "))
}

pub fn local_timezone_offset() -> String {
    let seconds = Local::now().offset().local_minus_utc();
    format_offset(seconds)
}

pub fn normalize_timezone_offset(value: Option<&str>) -> AppResult<String> {
    let value = value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(local_timezone_offset);
    parse_timezone_offset(&value)?;
    Ok(value)
}

pub fn next_run_at(
    expression: &str,
    timezone_offset: &str,
    after: DateTime<Utc>,
) -> AppResult<DateTime<Utc>> {
    cron_expression::next_run_at(expression, timezone_offset, after)
}

fn format_offset(seconds: i32) -> String {
    let sign = if seconds < 0 { '-' } else { '+' };
    let absolute = seconds.unsigned_abs();
    format!("{sign}{:02}:{:02}", absolute / 3600, (absolute % 3600) / 60)
}

async fn process_heartbeats(state: &AppState) -> AppResult<()> {
    let due = state.store.claim_due_heartbeats(Utc::now()).await?;
    for heartbeat in due {
        let state = state.clone();
        tokio::spawn(async move {
            if let Err(error) = execute_heartbeat(&state, heartbeat).await {
                tracing::warn!(%error, "heartbeat execution failed");
            }
        });
    }
    Ok(())
}

async fn execute_heartbeat(state: &AppState, heartbeat: ConversationHeartbeat) -> AppResult<()> {
    let execution_id = Uuid::new_v4();
    let scheduled_at =
        heartbeat.next_fire_at - chrono::Duration::seconds(heartbeat.interval_seconds as i64);
    let started_at = Utc::now();
    let conversation = state
        .store
        .get_conversation(heartbeat.conversation_id)
        .await?;
    let agent = state.store.get_agent(conversation.agent_id).await?;
    let provider = state
        .store
        .get_model_provider(agent.model_provider_id)
        .await?;
    state
        .store
        .insert_conversation_heartbeat_execution(ConversationHeartbeatExecution {
            id: execution_id,
            conversation_id: heartbeat.conversation_id,
            scheduled_at,
            started_at: Some(started_at),
            finished_at: None,
            status: "running".to_string(),
            error: None,
            trigger_type: "scheduled".to_string(),
            agent_name: Some(agent.name),
            provider_name: Some(provider.name),
            model_id: Some(agent.model_id),
            output_preview: None,
        })
        .await?;
    if state
        .run_manager
        .active_for_conversation(heartbeat.conversation_id)
        .is_some()
    {
        state
            .store
            .mark_heartbeat_pending(heartbeat.conversation_id)
            .await?;
        state
            .store
            .finish_conversation_heartbeat_execution(
                execution_id,
                heartbeat.conversation_id,
                "pending",
                None,
            )
            .await?;
        return Ok(());
    }
    let request = SendMessageRequest {
        mention_agent_id: None,
        mention_agent_ids: Vec::new(),
        content: heartbeat.prompt.clone(),
        attachments: Vec::new(),
        thinking_level: ThinkingLevel::default(),
        stream: false,
        restart_from_message_id: None,
        shortcut_actions: Vec::new(),
        plan_mode: false,
        goal_mode: None,
    };
    let result = start_message_run(state.clone(), heartbeat.conversation_id, request).await;
    match result {
        Ok(run) => {
            let terminal = state.run_manager.wait_for_terminal(run.id).await?;
            state
                .store
                .finish_conversation_heartbeat_execution(
                    execution_id,
                    heartbeat.conversation_id,
                    &status_name(terminal.status),
                    terminal.error,
                )
                .await?;
        }
        Err(AppError::Conflict(_)) => {
            state
                .store
                .mark_heartbeat_pending(heartbeat.conversation_id)
                .await?;
            state
                .store
                .finish_conversation_heartbeat_execution(
                    execution_id,
                    heartbeat.conversation_id,
                    "pending",
                    None,
                )
                .await?;
        }
        Err(error) => {
            let message = error.to_string();
            state
                .store
                .finish_conversation_heartbeat_execution(
                    execution_id,
                    heartbeat.conversation_id,
                    "failed",
                    Some(message),
                )
                .await?;
        }
    }
    Ok(())
}

async fn process_cron_tasks(state: &AppState) -> AppResult<()> {
    for _ in 0..MAX_TASKS_PER_TICK {
        let execution_id = Uuid::new_v4();
        let Some(task) = state
            .store
            .claim_scheduled_task(Utc::now(), execution_id)
            .await?
        else {
            break;
        };
        let state = state.clone();
        let scheduled_at = task.next_run_at;
        tokio::spawn(async move {
            if let Err(error) =
                execute_cron_task(&state, task, execution_id, "scheduled", scheduled_at).await
            {
                tracing::warn!(%error, "cron execution failed");
            }
        });
    }
    Ok(())
}

pub async fn run_cron_task_now(state: AppState, task_id: Uuid) -> AppResult<ScheduledTask> {
    let now = Utc::now();
    let execution_id = Uuid::new_v4();
    let task = state
        .store
        .claim_scheduled_task_now(task_id, now, execution_id)
        .await?
        .ok_or_else(|| AppError::Conflict("scheduled task is already running".to_string()))?;
    let background_state = state.clone();
    let background_task = task.clone();
    tokio::spawn(async move {
        if let Err(error) = execute_cron_task(
            &background_state,
            background_task,
            execution_id,
            "manual",
            now,
        )
        .await
        {
            tracing::warn!(%error, "manual cron execution failed");
        }
    });
    Ok(task)
}

async fn execute_cron_task(
    state: &AppState,
    task: ScheduledTask,
    execution_id: Uuid,
    trigger_type: &str,
    scheduled_at: DateTime<Utc>,
) -> AppResult<()> {
    let now = Utc::now();
    let next_run_at = next_run_at(&task.schedule_expr, &task.timezone_offset, now)
        .unwrap_or_else(|_| now + chrono::Duration::minutes(1));
    let agent = match state.store.get_agent(task.agent_id).await {
        Ok(agent) => agent,
        Err(error) => {
            state
                .store
                .fail_claimed_scheduled_task(task.id, execution_id, next_run_at, error.to_string())
                .await?;
            return Err(error);
        }
    };
    let provider = match state
        .store
        .get_model_provider(agent.model_provider_id)
        .await
    {
        Ok(provider) => provider,
        Err(error) => {
            state
                .store
                .fail_claimed_scheduled_task(task.id, execution_id, next_run_at, error.to_string())
                .await?;
            return Err(error);
        }
    };
    let title = format!(
        "[Cron] {}",
        task.prompt.chars().take(42).collect::<String>()
    );
    let request = CreateConversationRequest { title: Some(title) };
    let created = match task.group_id {
        Some(id) => state.store.create_group_conversation(id, request).await,
        None => state.store.create_conversation(task.agent_id, request).await,
    };
    let conversation = match created {
        Ok(conversation) => conversation,
        Err(error) => {
            state
                .store
                .fail_claimed_scheduled_task(task.id, execution_id, next_run_at, error.to_string())
                .await?;
            return Err(error);
        }
    };
    let execution = ScheduledTaskExecution {
        id: execution_id,
        task_id: task.id,
        agent_id: conversation.agent_id,
        group_id: task.group_id,
        conversation_id: conversation.id,
        scheduled_at,
        started_at: Some(now),
        finished_at: None,
        status: "running".to_string(),
        error: None,
        trigger_type: trigger_type.to_string(),
        agent_name: Some(agent.name),
        provider_name: Some(provider.name),
        model_id: Some(agent.model_id),
        output_preview: None,
    };
    if let Err(error) = state.store.insert_scheduled_task_execution(execution).await {
        state
            .store
            .fail_claimed_scheduled_task(task.id, execution_id, next_run_at, error.to_string())
            .await?;
        return Err(error);
    }
    let request = SendMessageRequest {
        mention_agent_id: None,
        mention_agent_ids: Vec::new(),
        content: task.prompt.clone(),
        attachments: Vec::new(),
        thinking_level: ThinkingLevel::default(),
        stream: false,
        restart_from_message_id: None,
        shortcut_actions: Vec::new(),
        plan_mode: false,
        goal_mode: None,
    };
    let run = match start_message_run(state.clone(), conversation.id, request).await {
        Ok(run) => run,
        Err(error) => {
            state
                .store
                .finish_scheduled_task_execution(
                    execution_id,
                    task.id,
                    conversation.id,
                    next_run_at,
                    "failed",
                    Some(error.to_string()),
                )
                .await?;
            return Err(error);
        }
    };
    let (status, error) = crate::app::handlers::tasks::wait_for_task_run(
        state, run.id, conversation.id, task.group_id,
    ).await;
    state
        .store
        .finish_scheduled_task_execution(
            execution_id,
            task.id,
            conversation.id,
            next_run_at,
            &status,
            error,
        )
        .await?;
    Ok(())
}

fn status_name(status: crate::domain::AgentRunStatus) -> String {
    match status {
        crate::domain::AgentRunStatus::Running => "running",
        crate::domain::AgentRunStatus::Completed => "completed",
        crate::domain::AgentRunStatus::Failed => "failed",
        crate::domain::AgentRunStatus::Cancelled => "cancelled",
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notification_channel(name: &str, enabled: bool, token: &str) -> crate::domain::channels::Channel {
        serde_json::from_value(serde_json::json!({
            "id": Uuid::new_v4(),
            "name": name,
            "group_id": Uuid::new_v4(),
            "conversation_id": Uuid::new_v4(),
            "enabled": enabled,
            "status": "connected",
            "last_error": null,
            "created_at": "2026-12-15T00:00:00Z",
            "updated_at": "2026-12-15T00:00:00Z",
            "token": token,
            "owner_id": "owner",
            "bot_id": "bot",
            "context_token": "context"
        }))
        .unwrap()
    }

    #[test]
    fn task_notifications_use_only_selected_sendable_channels() {
        let selected = notification_channel("family", true, "token");
        let unselected = notification_channel("work", true, "token");
        let paused = notification_channel("paused", false, "token");
        let unconnected = notification_channel("unconnected", true, "");

        let selected_ids = vec![selected.id, paused.id, unconnected.id, Uuid::new_v4()];
        let channels = selected_notification_channels(
            vec![
                selected.clone(),
                unselected,
                paused,
                unconnected,
            ],
            &selected_ids,
        );
        assert_eq!(channels.len(), 1);
        assert_eq!(channels[0].id, selected.id);

        assert!(selected_notification_channels(vec![selected.clone()], &[]).is_empty());
        assert!(
            selected_notification_channels(vec![selected], &[Uuid::new_v4()]).is_empty(),
            "removed or unknown channel ids must not fall back to broadcasting"
        );
    }

    #[test]
    fn accepts_five_field_cron_and_rejects_six_field_cron() {
        assert_eq!(normalize_schedule("0 9 * * *").unwrap(), "0 9 * * *");
        assert!(normalize_schedule("0 0 9 * * *").is_err());
    }

    #[test]
    fn rejects_invalid_timezone_offsets_without_panicking() {
        for value in ["+中:0", "+0é:0", "+-1:00", "+08:-1", "+24:00", "+08:60"] {
            assert!(normalize_timezone_offset(Some(value)).is_err(), "{value}");
        }
    }

    #[test]
    fn standard_cron_weekdays_and_day_field_union() {
        let after = DateTime::parse_from_rfc3339("2026-12-15T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        for (expression, expected) in [
            ("0 9 * * 1", "2026-12-21T01:00:00+00:00"),
            ("0 9 * * 0", "2026-12-20T01:00:00+00:00"),
            ("0 9 * * 7", "2026-12-20T01:00:00+00:00"),
            ("0 9 * * MON-FRI", "2026-12-15T01:00:00+00:00"),
            ("0 9 1 * 1", "2026-12-21T01:00:00+00:00"),
            ("0 9 16 * 1", "2026-12-16T01:00:00+00:00"),
        ] {
            assert_eq!(
                next_run_at(expression, "+08:00", after)
                    .unwrap()
                    .to_rfc3339(),
                expected,
                "{expression}"
            );
        }
    }

    #[test]
    fn computes_next_run_with_fixed_offset() {
        let after = DateTime::parse_from_rfc3339("2026-08-22T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let next = next_run_at("0 9 * * *", "+08:00", after).unwrap();
        assert_eq!(next.to_rfc3339(), "2026-08-22T01:00:00+00:00");
    }
}
