use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

use super::{store::Store, task_schedules as plans};
use crate::{
    domain::{
        scheduling::ExecutionPage, ConversationHeartbeat, ConversationHeartbeatExecution, ScheduledTask,
        ScheduledTaskExecution,
    },
    error::{AppError, AppResult},
};

const HEARTBEAT_MIN_INTERVAL_SECONDS: u64 = 60;
const HEARTBEAT_MAX_INTERVAL_SECONDS: u64 = 30 * 24 * 60 * 60;

pub(super) const SCHEDULING_SCHEMA_VERSION: i64 = 24;

pub(super) fn migrate(conn: &mut Connection) -> AppResult<()> {
    let applied = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM app_schema_migrations WHERE version = ?1)",
        [SCHEDULING_SCHEMA_VERSION],
        |row| row.get::<_, bool>(0),
    )?;
    if applied {
        return Ok(());
    }
    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS scheduled_tasks (
            id TEXT PRIMARY KEY NOT NULL,
            agent_id TEXT NOT NULL,
            source_conversation_id TEXT,
            schedule_expr TEXT NOT NULL,
            timezone_offset TEXT NOT NULL,
            prompt TEXT NOT NULL,
            enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
            next_run_at TEXT NOT NULL,
            last_run_at TEXT,
            last_status TEXT,
            last_error TEXT,
            active_execution_id TEXT,
            latest_execution_conversation_id TEXT,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            FOREIGN KEY(agent_id) REFERENCES agents(id) ON DELETE CASCADE,
            FOREIGN KEY(source_conversation_id) REFERENCES conversations(id) ON DELETE SET NULL
        );
        CREATE INDEX IF NOT EXISTS idx_scheduled_tasks_due
            ON scheduled_tasks(enabled, next_run_at);
        CREATE TABLE IF NOT EXISTS scheduled_task_executions (
            id TEXT PRIMARY KEY NOT NULL,
            task_id TEXT NOT NULL,
            conversation_id TEXT NOT NULL,
            scheduled_at TEXT NOT NULL,
            started_at TEXT,
            finished_at TEXT,
            status TEXT NOT NULL,
            error TEXT,
            trigger_type TEXT NOT NULL DEFAULT 'scheduled',
            agent_name TEXT,
            provider_name TEXT,
            model_id TEXT,
            FOREIGN KEY(task_id) REFERENCES scheduled_tasks(id) ON DELETE CASCADE,
            FOREIGN KEY(conversation_id) REFERENCES conversations(id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS idx_scheduled_task_executions_task
            ON scheduled_task_executions(task_id, scheduled_at DESC);
        CREATE TABLE IF NOT EXISTS conversation_heartbeat_executions (
            id TEXT PRIMARY KEY NOT NULL,
            conversation_id TEXT NOT NULL,
            scheduled_at TEXT NOT NULL,
            started_at TEXT,
            finished_at TEXT,
            status TEXT NOT NULL,
            error TEXT,
            trigger_type TEXT NOT NULL DEFAULT 'scheduled',
            agent_name TEXT,
            provider_name TEXT,
            model_id TEXT,
            output_preview TEXT,
            FOREIGN KEY(conversation_id) REFERENCES conversations(id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS idx_conversation_heartbeat_executions_conversation
            ON conversation_heartbeat_executions(conversation_id, scheduled_at DESC);
        CREATE TABLE IF NOT EXISTS conversation_heartbeats (
            conversation_id TEXT PRIMARY KEY NOT NULL,
            agent_id TEXT NOT NULL,
            interval_seconds INTEGER NOT NULL,
            prompt TEXT NOT NULL,
            enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
            next_fire_at TEXT NOT NULL,
            pending INTEGER NOT NULL DEFAULT 0 CHECK (pending IN (0, 1)),
            last_run_at TEXT,
            last_status TEXT,
            last_error TEXT,
            FOREIGN KEY(conversation_id) REFERENCES conversations(id) ON DELETE CASCADE,
            FOREIGN KEY(agent_id) REFERENCES agents(id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS idx_conversation_heartbeats_due
            ON conversation_heartbeats(enabled, next_fire_at, pending);",
    )?;
    let has_trigger_type: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('scheduled_task_executions') WHERE name = 'trigger_type')",
        [],
        |row| row.get(0),
    )?;
    if !has_trigger_type {
        tx.execute(
            "ALTER TABLE scheduled_task_executions ADD COLUMN trigger_type TEXT NOT NULL DEFAULT 'scheduled'",
            [],
        )?;
    }
    for (column, definition) in [
        ("agent_name", "TEXT"),
        ("provider_name", "TEXT"),
        ("model_id", "TEXT"),
        ("output_preview", "TEXT"),
    ] {
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('scheduled_task_executions') WHERE name = ?1)",
            [column],
            |row| row.get(0),
        )?;
        if !exists {
            tx.execute(
                &format!("ALTER TABLE scheduled_task_executions ADD COLUMN {column} {definition}"),
                [],
            )?;
        }
    }
    tx.execute(
        "INSERT OR IGNORE INTO app_schema_migrations(version, name, applied_at) VALUES (?1, ?2, ?3)",
        params![21, "scheduling_v21", super::sql_util::now_rfc3339()],
    )?;
    tx.execute(
        "INSERT OR IGNORE INTO app_schema_migrations(version, name, applied_at) VALUES (?1, ?2, ?3)",
        params![22, "scheduling_v22", super::sql_util::now_rfc3339()],
    )?;
    tx.execute(
        "INSERT OR IGNORE INTO app_schema_migrations(version, name, applied_at)
         VALUES (?1, ?2, ?3)",
        params![23, "scheduling_v23", super::sql_util::now_rfc3339()],
    )?;
    tx.execute(
        "INSERT OR IGNORE INTO app_schema_migrations(version, name, applied_at) VALUES (?1, ?2, ?3)",
        params![SCHEDULING_SCHEMA_VERSION, "scheduling_v24", super::sql_util::now_rfc3339()],
    )?;
    tx.commit()?;
    Ok(())
}

pub(super) fn migrate_group_executor(conn: &mut Connection) -> AppResult<()> {
    const VERSION: i64 = 47;
    if conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM app_schema_migrations WHERE version = ?1)",
        [VERSION],
        |row| row.get::<_, bool>(0),
    )? {
        return Ok(());
    }
    let tx = conn.transaction()?;
    // Keep the missing group ID so deleting a group can never turn a schedule
    // into a private chat with its coordinator. The user can reassign it.
    if !super::sql_util::column_exists(&tx, "scheduled_tasks", "group_id")? {
        tx.execute("ALTER TABLE scheduled_tasks ADD COLUMN group_id TEXT", [])?;
    }
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_scheduled_tasks_group ON scheduled_tasks(group_id);
         CREATE TRIGGER IF NOT EXISTS pause_schedules_on_group_delete
         AFTER DELETE ON chat_groups BEGIN
             UPDATE scheduled_tasks SET enabled = 0 WHERE group_id = OLD.id;
         END;",
    )?;
    tx.execute(
        "INSERT INTO app_schema_migrations(version, name, applied_at) VALUES (?1, ?2, ?3)",
        params![VERSION, "cron_group_executor_v47", super::sql_util::now_rfc3339()],
    )?;
    tx.commit()?;
    Ok(())
}

pub(super) fn migrate_notify_channel(conn: &mut Connection) -> AppResult<()> {
    let tx = conn.transaction()?;
    if !super::sql_util::column_exists(&tx, "scheduled_tasks", "notify_channel_id")? {
        tx.execute(
            "ALTER TABLE scheduled_tasks ADD COLUMN notify_channel_id TEXT
             REFERENCES channels(id) ON DELETE SET NULL",
            [],
        )?;
    }
    tx.execute(
        "INSERT OR IGNORE INTO app_schema_migrations(version, name, applied_at)
         VALUES (48, 'cron_notify_channel_v48', ?1)",
        [super::sql_util::now_rfc3339()],
    )?;
    tx.commit()?;
    Ok(())
}

// Rebuild the cached next occurrence once when switching from the cron crate's
// weekday/intersection semantics to the public crontab semantics.
pub(super) fn migrate_cron_semantics(conn: &mut Connection) -> AppResult<()> {
    const VERSION: i64 = 42;
    let applied: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM app_schema_migrations WHERE version = ?1)",
        [VERSION],
        |row| row.get(0),
    )?;
    if applied {
        return Ok(());
    }
    let tx = conn.transaction()?;
    for task in list_tasks_conn(&tx)? {
        let anchor = task
            .last_run_at
            .unwrap_or(task.created_at)
            .max(task.updated_at);
        match crate::domain::cron_expression::next_run_at(
            &task.schedule_expr,
            &task.timezone_offset,
            anchor,
        ) {
            Ok(next) => {
                tx.execute(
                    "UPDATE scheduled_tasks SET next_run_at = ?2 WHERE id = ?1",
                    params![task.id.to_string(), next.to_rfc3339()],
                )?;
            }
            Err(error) => {
                tracing::warn!(task_id = %task.id, %error, "could not refresh legacy cron next occurrence")
            }
        }
    }
    tx.execute(
        "INSERT INTO app_schema_migrations(version, name, applied_at) VALUES (?1, ?2, ?3)",
        params![
            VERSION,
            "standard_cron_semantics_v42",
            super::sql_util::now_rfc3339()
        ],
    )?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn validate_heartbeat_interval(seconds: u64) -> AppResult<()> {
    if !(HEARTBEAT_MIN_INTERVAL_SECONDS..=HEARTBEAT_MAX_INTERVAL_SECONDS).contains(&seconds) {
        return Err(AppError::BadRequest(format!(
            "heartbeat interval must be between {HEARTBEAT_MIN_INTERVAL_SECONDS} and {HEARTBEAT_MAX_INTERVAL_SECONDS} seconds"
        )));
    }
    Ok(())
}

/// Keep the planned cadence even if a worker starts late or skips several periods.
pub(super) fn next_interval(
    anchor: DateTime<Utc>,
    seconds: u64,
    now: DateTime<Utc>,
) -> AppResult<DateTime<Utc>> {
    validate_heartbeat_interval(seconds)?;
    if anchor > now {
        return Ok(anchor);
    }
    let period = seconds as i64;
    let periods = (now - anchor).num_seconds() / period + 1;
    anchor
        .checked_add_signed(chrono::Duration::seconds(periods * period))
        .ok_or_else(|| AppError::BadRequest("invalid interval date".into()))
}

fn optional_uuid(row: &rusqlite::Row<'_>, column: &str) -> rusqlite::Result<Option<Uuid>> {
    row.get::<_, Option<String>>(column)?
        .map(|id| Uuid::parse_str(&id).map_err(|_| rusqlite::Error::InvalidQuery))
        .transpose()
}

fn task_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ScheduledTask> {
    let id: String = row.get("id")?;
    let agent_id: String = row.get("agent_id")?;
    let source_conversation_id: Option<String> = row.get("source_conversation_id")?;
    let active_execution_id: Option<String> = row.get("active_execution_id")?;
    let latest_execution_conversation_id: Option<String> =
        row.get("latest_execution_conversation_id")?;
    let next_run_at: String = row.get("next_run_at")?;
    let last_run_at: Option<String> = row.get("last_run_at")?;
    let created_at: String = row.get("created_at")?;
    let updated_at: String = row.get("updated_at")?;
    Ok(ScheduledTask {
        id: Uuid::parse_str(&id).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                0,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        agent_id: Uuid::parse_str(&agent_id).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                1,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        group_id: optional_uuid(row, "group_id")?,
        notify_channel_id: optional_uuid(row, "notify_channel_id")?,
        source_conversation_id: source_conversation_id
            .and_then(|value| Uuid::parse_str(&value).ok()),
        schedule_expr: row.get("schedule_expr")?,
        timezone_offset: row.get("timezone_offset")?,
        prompt: row.get("prompt")?,
        enabled: row.get::<_, i64>("enabled")? != 0,
        next_run_at: crate::storage::sql_util::parse_datetime(&next_run_at, "next_run_at")
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        last_run_at: last_run_at
            .and_then(|value| crate::storage::sql_util::parse_datetime(&value, "last_run_at").ok()),
        last_status: row.get("last_status")?,
        last_error: row.get("last_error")?,
        active_execution_id: active_execution_id.and_then(|value| Uuid::parse_str(&value).ok()),
        latest_execution_conversation_id: latest_execution_conversation_id
            .and_then(|value| Uuid::parse_str(&value).ok()),
        created_at: crate::storage::sql_util::parse_datetime(&created_at, "created_at")
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        updated_at: crate::storage::sql_util::parse_datetime(&updated_at, "updated_at")
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
    })
}

fn execution_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ScheduledTaskExecution> {
    let id: String = row.get("id")?;
    let task_id: String = row.get("task_id")?;
    let conversation_id: String = row.get("conversation_id")?;
    let scheduled_at: String = row.get("scheduled_at")?;
    let started_at: Option<String> = row.get("started_at")?;
    let finished_at: Option<String> = row.get("finished_at")?;
    Ok(ScheduledTaskExecution {
        id: Uuid::parse_str(&id).map_err(|_| rusqlite::Error::InvalidQuery)?,
        task_id: Uuid::parse_str(&task_id).map_err(|_| rusqlite::Error::InvalidQuery)?,
        agent_id: Uuid::parse_str(&row.get::<_, String>("agent_id")?)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        group_id: optional_uuid(row, "group_id")?,
        conversation_id: Uuid::parse_str(&conversation_id)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        scheduled_at: crate::storage::sql_util::parse_datetime(&scheduled_at, "scheduled_at")
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        started_at: started_at
            .and_then(|value| crate::storage::sql_util::parse_datetime(&value, "started_at").ok()),
        finished_at: finished_at
            .and_then(|value| crate::storage::sql_util::parse_datetime(&value, "finished_at").ok()),
        status: row.get("status")?,
        error: row.get("error")?,
        trigger_type: row.get("trigger_type")?,
        agent_name: row.get("agent_name")?,
        provider_name: row.get("provider_name")?,
        model_id: row.get("model_id")?,
        output_preview: row.get("output_preview")?,
    })
}

fn heartbeat_execution_from_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<ConversationHeartbeatExecution> {
    let id: String = row.get("id")?;
    let conversation_id: String = row.get("conversation_id")?;
    let scheduled_at: String = row.get("scheduled_at")?;
    let started_at: Option<String> = row.get("started_at")?;
    let finished_at: Option<String> = row.get("finished_at")?;
    Ok(ConversationHeartbeatExecution {
        id: Uuid::parse_str(&id).map_err(|_| rusqlite::Error::InvalidQuery)?,
        conversation_id: Uuid::parse_str(&conversation_id)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        scheduled_at: crate::storage::sql_util::parse_datetime(&scheduled_at, "scheduled_at")
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        started_at: started_at
            .and_then(|value| crate::storage::sql_util::parse_datetime(&value, "started_at").ok()),
        finished_at: finished_at
            .and_then(|value| crate::storage::sql_util::parse_datetime(&value, "finished_at").ok()),
        status: row.get("status")?,
        error: row.get("error")?,
        trigger_type: row.get("trigger_type")?,
        agent_name: row.get("agent_name")?,
        provider_name: row.get("provider_name")?,
        model_id: row.get("model_id")?,
        output_preview: row.get("output_preview")?,
    })
}

fn heartbeat_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ConversationHeartbeat> {
    let conversation_id: String = row.get("conversation_id")?;
    let agent_id: String = row.get("agent_id")?;
    let next_fire_at: String = row.get("next_fire_at")?;
    let last_run_at: Option<String> = row.get("last_run_at")?;
    Ok(ConversationHeartbeat {
        conversation_id: Uuid::parse_str(&conversation_id)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        agent_id: Uuid::parse_str(&agent_id).map_err(|_| rusqlite::Error::InvalidQuery)?,
        interval_seconds: row.get::<_, i64>("interval_seconds")? as u64,
        prompt: row.get("prompt")?,
        enabled: row.get::<_, i64>("enabled")? != 0,
        next_fire_at: crate::storage::sql_util::parse_datetime(&next_fire_at, "next_fire_at")
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        pending: row.get::<_, i64>("pending")? != 0,
        last_run_at: last_run_at
            .and_then(|value| crate::storage::sql_util::parse_datetime(&value, "last_run_at").ok()),
        last_status: row.get("last_status")?,
        last_error: row.get("last_error")?,
    })
}

const TASK_COLUMNS: &str = "id, agent_id, group_id, notify_channel_id, source_conversation_id, schedule_expr, timezone_offset, prompt, enabled, next_run_at, last_run_at, last_status, last_error, active_execution_id, latest_execution_conversation_id, created_at, updated_at";
const EXECUTION_COLUMNS: &str = "e.id, e.task_id, c.agent_id, gc.group_id, e.conversation_id, e.scheduled_at, e.started_at, e.finished_at, e.status, e.error, e.trigger_type, e.agent_name, e.provider_name, e.model_id,
    (SELECT CASE WHEN length(cm.content) > 360
        THEN substr(cm.content, 1, 180) || '...' || substr(cm.content, -180)
        ELSE cm.content END
     FROM conversation_messages cm
     WHERE cm.conversation_id = e.conversation_id AND cm.role = 'assistant'
       AND cm.created_at >= COALESCE(e.started_at,e.scheduled_at)
       AND cm.created_at <= COALESCE(e.finished_at,'9999')
     ORDER BY cm.created_at DESC, cm.seq DESC LIMIT 1) AS output_preview";
const HEARTBEAT_COLUMNS: &str = "conversation_id, agent_id, interval_seconds, prompt, enabled, next_fire_at, pending, last_run_at, last_status, last_error";
const HEARTBEAT_EXECUTION_COLUMNS: &str = "e.id, e.conversation_id, e.scheduled_at, e.started_at, e.finished_at, e.status, e.error, e.trigger_type, e.agent_name, e.provider_name, e.model_id,
    (SELECT CASE WHEN length(cm.content) > 360
        THEN substr(cm.content, 1, 180) || '...' || substr(cm.content, -180)
        ELSE cm.content END
     FROM conversation_messages cm
     WHERE cm.conversation_id = e.conversation_id AND cm.role = 'assistant'
       AND cm.created_at >= COALESCE(e.started_at,e.scheduled_at)
       AND cm.created_at <= COALESCE(e.finished_at,'9999')
     ORDER BY cm.created_at DESC, cm.seq DESC LIMIT 1) AS output_preview";

pub(crate) fn list_tasks_conn(conn: &Connection) -> AppResult<Vec<ScheduledTask>> {
    let mut statement = conn.prepare(&format!("SELECT {TASK_COLUMNS} FROM scheduled_tasks ORDER BY enabled DESC, next_run_at ASC, created_at DESC"))?;
    let rows = statement.query_map([], task_from_row)?;
    rows.map(|row| row.map_err(AppError::from)).collect()
}

pub(crate) fn get_task_conn(conn: &Connection, task_id: Uuid) -> AppResult<ScheduledTask> {
    conn.query_row(
        &format!("SELECT {TASK_COLUMNS} FROM scheduled_tasks WHERE id = ?1"),
        [task_id.to_string()],
        task_from_row,
    )
    .optional()?
    .ok_or(AppError::NotFound)
}

fn ensure_group_available(conn: &Connection, group_id: Option<Uuid>) -> AppResult<()> {
    if let Some(id) = group_id {
        conn.query_row("SELECT 1 FROM chat_groups WHERE id = ?1", [id.to_string()], |_| Ok(()))
            .optional()?
            .ok_or_else(|| AppError::BadRequest("scheduled group is unavailable".into()))?;
    }
    Ok(())
}

pub(crate) fn insert_task_conn(conn: &Connection, task: &ScheduledTask) -> AppResult<()> {
    ensure_group_available(conn, task.group_id)?;
    if let Some(id) = task.notify_channel_id {
        super::channels::notification_channel(conn, id)?;
    }
    conn.execute(
        "INSERT INTO scheduled_tasks (id, agent_id, source_conversation_id, schedule_expr, timezone_offset, prompt, enabled, next_run_at, created_at, updated_at, group_id, notify_channel_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            task.id.to_string(), task.agent_id.to_string(), task.source_conversation_id.map(|id| id.to_string()),
            task.schedule_expr, task.timezone_offset, task.prompt, i64::from(task.enabled),
            task.next_run_at.to_rfc3339(), task.created_at.to_rfc3339(), task.updated_at.to_rfc3339(),
            task.group_id.map(|id| id.to_string()),
            task.notify_channel_id.map(|id| id.to_string())
        ],
    )?;
    Ok(())
}

pub(crate) fn update_task_conn(
    conn: &Connection,
    task_id: Uuid,
    executor: Option<(Uuid, Option<Uuid>)>,
    schedule_expr: Option<String>,
    timezone_offset: Option<String>,
    prompt: Option<String>,
    next_run_at: Option<DateTime<Utc>>,
    notify_channel_id: Option<Option<Uuid>>,
) -> AppResult<ScheduledTask> {
    let existing = get_task_conn(conn, task_id)?;
    let (agent_id, group_id) = executor.unwrap_or((existing.agent_id, existing.group_id));
    ensure_group_available(conn, group_id)?;
    let channel_id = notify_channel_id.unwrap_or(existing.notify_channel_id);
    if let Some(id) = channel_id && channel_id != existing.notify_channel_id {
        super::channels::notification_channel(conn, id)?;
    }
    let next = next_run_at.unwrap_or(existing.next_run_at);
    let updated_at = Utc::now();
    conn.execute(
        "UPDATE scheduled_tasks SET agent_id = ?2, schedule_expr = ?3, timezone_offset = ?4, prompt = ?5, next_run_at = ?6, updated_at = ?7, group_id = ?8, notify_channel_id = ?9 WHERE id = ?1",
        params![
            task_id.to_string(), agent_id.to_string(),
            schedule_expr.unwrap_or(existing.schedule_expr), timezone_offset.unwrap_or(existing.timezone_offset),
            prompt.unwrap_or(existing.prompt), next.to_rfc3339(), updated_at.to_rfc3339(),
            group_id.map(|id| id.to_string()),
            channel_id.map(|id| id.to_string())
        ],
    )?;
    get_task_conn(conn, task_id)
}

pub(crate) fn set_task_enabled_conn(
    conn: &Connection,
    task_id: Uuid,
    enabled: bool,
) -> AppResult<ScheduledTask> {
    if enabled {
        ensure_group_available(conn, get_task_conn(conn, task_id)?.group_id)?;
    }
    let changed = conn.execute(
        "UPDATE scheduled_tasks SET enabled = ?2, updated_at = ?3 WHERE id = ?1",
        params![
            task_id.to_string(),
            i64::from(enabled),
            Utc::now().to_rfc3339()
        ],
    )?;
    if changed == 0 {
        return Err(AppError::NotFound);
    }
    get_task_conn(conn, task_id)
}

pub(crate) fn delete_task_conn(conn: &Connection, task_id: Uuid) -> AppResult<()> {
    let changed = conn.execute(
        "DELETE FROM scheduled_tasks WHERE id = ?1",
        [task_id.to_string()],
    )?;
    if changed == 0 {
        return Err(AppError::NotFound);
    }
    Ok(())
}

pub(crate) fn list_executions_conn(
    conn: &Connection,
    task_id: Uuid,
    page: ExecutionPage,
) -> AppResult<Vec<ScheduledTaskExecution>> {
    // Route historical runs by their conversation even after the executor changes.
    let cursor = if page.before.is_some() {
        "AND (e.scheduled_at, e.id) < (
             SELECT scheduled_at, id FROM scheduled_task_executions WHERE task_id = ?1 AND id = ?2
         )"
    } else {
        ""
    };
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {EXECUTION_COLUMNS} FROM scheduled_task_executions e
         JOIN conversations c ON c.id = e.conversation_id
         LEFT JOIN group_conversations gc ON gc.conversation_id = e.conversation_id
         WHERE e.task_id = ?1 {cursor}
         ORDER BY e.scheduled_at DESC, e.id DESC LIMIT ?3"
    ))?;
    let rows = statement.query_map(
        params![
            task_id.to_string(),
            page.before.map(|id| id.to_string()),
            page.bounded_limit(200)
        ],
        execution_from_row,
    )?;
    rows.map(|row| row.map_err(AppError::from)).collect()
}

pub(crate) fn list_heartbeat_executions_conn(
    conn: &Connection,
    conversation_id: Uuid,
    page: ExecutionPage,
) -> AppResult<Vec<ConversationHeartbeatExecution>> {
    let cursor = if page.before.is_some() {
        "AND (e.scheduled_at, e.id) < (
             SELECT scheduled_at, id FROM conversation_heartbeat_executions WHERE conversation_id = ?1 AND id = ?2
         )"
    } else { "" };
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {HEARTBEAT_EXECUTION_COLUMNS} FROM conversation_heartbeat_executions e
         WHERE e.conversation_id = ?1 {cursor}
         ORDER BY e.scheduled_at DESC, e.id DESC LIMIT ?3"
    ))?;
    let rows = statement.query_map(
        params![
            conversation_id.to_string(),
            page.before.map(|id| id.to_string()),
            page.bounded_limit(200)
        ],
        heartbeat_execution_from_row,
    )?;
    rows.map(|row| row.map_err(AppError::from)).collect()
}

pub(crate) fn insert_heartbeat_execution_conn(
    conn: &Connection,
    execution: &ConversationHeartbeatExecution,
) -> AppResult<()> {
    conn.execute(
        "INSERT INTO conversation_heartbeat_executions (id, conversation_id, scheduled_at, started_at, finished_at, status, error, trigger_type, agent_name, provider_name, model_id, output_preview) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![execution.id.to_string(), execution.conversation_id.to_string(), execution.scheduled_at.to_rfc3339(), execution.started_at.map(|value| value.to_rfc3339()), execution.finished_at.map(|value| value.to_rfc3339()), execution.status, execution.error, execution.trigger_type, execution.agent_name, execution.provider_name, execution.model_id, execution.output_preview],
    )?;
    Ok(())
}

pub(crate) fn finish_heartbeat_execution_conn(
    conn: &mut Connection,
    execution_id: Uuid,
    conversation_id: Uuid,
    status: &str,
    error: Option<String>,
) -> AppResult<()> {
    let now = Utc::now();
    let tx = conn.transaction()?;
    tx.execute(
        "UPDATE conversation_heartbeat_executions SET finished_at = ?2, status = ?3, error = ?4 WHERE id = ?1",
        params![execution_id.to_string(), now.to_rfc3339(), status, error],
    )?;
    tx.execute(
        "UPDATE conversation_heartbeats SET last_run_at = ?2, last_status = ?3, last_error = ?4 WHERE conversation_id = ?1",
        params![conversation_id.to_string(), now.to_rfc3339(), status, error],
    )?;
    if status == "completed" {
        plans::finish(&tx, execution_id)?;
    }
    tx.commit()?;
    Ok(())
}

pub(crate) fn claim_task_conn(
    conn: &mut Connection,
    now: DateTime<Utc>,
    execution_id: Uuid,
) -> AppResult<Option<ScheduledTask>> {
    let tx = conn.transaction()?;
    let task_id: Option<String> = tx.query_row(
        "SELECT id FROM scheduled_tasks WHERE enabled = 1 AND next_run_at <= ?1 AND active_execution_id IS NULL
         AND NOT EXISTS(SELECT 1 FROM assistant_task_runs r WHERE r.task_id=scheduled_tasks.id AND r.status='running') ORDER BY next_run_at ASC LIMIT 1",
        [now.to_rfc3339()], |row| row.get(0)
    ).optional()?;
    let Some(task_id) = task_id else {
        tx.commit()?;
        return Ok(None);
    };
    tx.execute(
        "UPDATE scheduled_tasks SET active_execution_id = ?2, last_status = 'claimed', last_error = NULL, updated_at = ?3 WHERE id = ?1 AND active_execution_id IS NULL
            AND NOT EXISTS(SELECT 1 FROM assistant_task_runs r WHERE r.task_id=?1 AND r.status='running')",
        params![task_id, execution_id.to_string(), now.to_rfc3339()],
    )?;
    let task = tx.query_row(
        &format!("SELECT {TASK_COLUMNS} FROM scheduled_tasks WHERE id = ?1"),
        [&task_id],
        task_from_row,
    )?;
    tx.commit()?;
    Ok(Some(task))
}

pub(crate) fn claim_task_now_conn(
    conn: &mut Connection,
    task_id: Uuid,
    now: DateTime<Utc>,
    execution_id: Uuid,
) -> AppResult<Option<ScheduledTask>> {
    let tx = conn.transaction()?;
    ensure_group_available(&tx, get_task_conn(&tx, task_id)?.group_id)?;
    let task_id = task_id.to_string();
    let exists: Option<String> = tx
        .query_row(
            "SELECT id FROM scheduled_tasks WHERE id = ?1 AND active_execution_id IS NULL
            AND NOT EXISTS(SELECT 1 FROM assistant_task_runs r WHERE r.task_id=?1 AND r.status='running')",
            [&task_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(task_id) = exists else {
        tx.commit()?;
        return Ok(None);
    };
    tx.execute(
        "UPDATE scheduled_tasks SET active_execution_id = ?2, last_status = 'claimed', last_error = NULL, updated_at = ?3 WHERE id = ?1 AND active_execution_id IS NULL
            AND NOT EXISTS(SELECT 1 FROM assistant_task_runs r WHERE r.task_id=?1 AND r.status='running')",
        params![task_id, execution_id.to_string(), now.to_rfc3339()],
    )?;
    let task = tx.query_row(
        &format!("SELECT {TASK_COLUMNS} FROM scheduled_tasks WHERE id = ?1"),
        [&task_id],
        task_from_row,
    )?;
    tx.commit()?;
    Ok(Some(task))
}

pub(crate) fn insert_execution_conn(
    conn: &Connection,
    execution: &ScheduledTaskExecution,
) -> AppResult<()> {
    conn.execute(
        "INSERT INTO scheduled_task_executions (id, task_id, conversation_id, scheduled_at, started_at, finished_at, status, error, trigger_type, agent_name, provider_name, model_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![execution.id.to_string(), execution.task_id.to_string(), execution.conversation_id.to_string(), execution.scheduled_at.to_rfc3339(), execution.started_at.map(|value| value.to_rfc3339()), execution.finished_at.map(|value| value.to_rfc3339()), execution.status, execution.error, execution.trigger_type, execution.agent_name, execution.provider_name, execution.model_id],
    )?;
    Ok(())
}

pub(crate) fn recover_interrupted_executions_conn(conn: &mut Connection) -> AppResult<()> {
    let now = Utc::now().to_rfc3339();
    let tx = conn.transaction()?;
    tx.execute(
        "UPDATE scheduled_task_executions
         SET finished_at = ?1, status = 'failed',
             error = COALESCE(error, 'interrupted by previous process shutdown')
         WHERE status IN ('claimed', 'running') AND finished_at IS NULL",
        [&now],
    )?;
    tx.execute(
        "UPDATE scheduled_tasks
         SET active_execution_id = NULL,
             last_run_at = ?1,
             last_status = 'failed',
             last_error = 'interrupted by previous process shutdown',
             next_run_at = CASE WHEN next_run_at > ?1 THEN next_run_at ELSE ?1 END,
             updated_at = ?1
         WHERE active_execution_id IS NOT NULL",
        [&now],
    )?;
    tx.execute(
        "UPDATE conversation_heartbeat_executions
         SET finished_at = ?1, status = 'failed',
             error = COALESCE(error, 'interrupted by previous process shutdown')
         WHERE status = 'running' AND finished_at IS NULL",
        [&now],
    )?;
    tx.execute(
        "UPDATE conversation_heartbeats
         SET pending = 1, last_status = 'failed',
             last_error = 'interrupted by previous process shutdown'
         WHERE EXISTS (
             SELECT 1 FROM conversation_heartbeat_executions e
             WHERE e.conversation_id = conversation_heartbeats.conversation_id
               AND e.status = 'failed'
               AND e.error = 'interrupted by previous process shutdown'
               AND e.finished_at = ?1
         )",
        [&now],
    )?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn get_heartbeat_conn(
    conn: &Connection,
    conversation_id: Uuid,
) -> AppResult<ConversationHeartbeat> {
    conn.query_row(
        &format!(
            "SELECT {HEARTBEAT_COLUMNS} FROM conversation_heartbeats WHERE conversation_id = ?1"
        ),
        [conversation_id.to_string()],
        heartbeat_from_row,
    )
    .optional()?
    .ok_or(AppError::NotFound)
}

pub(crate) fn list_heartbeats_conn(conn: &Connection) -> AppResult<Vec<ConversationHeartbeat>> {
    let mut statement = conn.prepare(&format!("SELECT {HEARTBEAT_COLUMNS} FROM conversation_heartbeats ORDER BY enabled DESC, next_fire_at ASC"))?;
    let rows = statement.query_map([], heartbeat_from_row)?;
    rows.map(|row| row.map_err(AppError::from)).collect()
}

pub(crate) fn upsert_heartbeat_conn(
    conn: &Connection,
    heartbeat: &ConversationHeartbeat,
) -> AppResult<ConversationHeartbeat> {
    conn.execute(
        "INSERT INTO conversation_heartbeats (conversation_id, agent_id, interval_seconds, prompt, enabled, next_fire_at, pending, last_run_at, last_status, last_error) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(conversation_id) DO UPDATE SET agent_id = excluded.agent_id, interval_seconds = excluded.interval_seconds, prompt = excluded.prompt, enabled = excluded.enabled, next_fire_at = excluded.next_fire_at, pending = excluded.pending, last_run_at = excluded.last_run_at, last_status = excluded.last_status, last_error = excluded.last_error",
        params![heartbeat.conversation_id.to_string(), heartbeat.agent_id.to_string(), heartbeat.interval_seconds as i64, heartbeat.prompt, i64::from(heartbeat.enabled), heartbeat.next_fire_at.to_rfc3339(), i64::from(heartbeat.pending), heartbeat.last_run_at.map(|value| value.to_rfc3339()), heartbeat.last_status, heartbeat.last_error],
    )?;
    get_heartbeat_conn(conn, heartbeat.conversation_id)
}

pub(crate) fn move_heartbeat_conn(
    conn: &mut Connection,
    from_conversation_id: Uuid,
    heartbeat: &ConversationHeartbeat,
) -> AppResult<ConversationHeartbeat> {
    let tx = conn.transaction()?;
    let previous = plans::heartbeat_task(&tx, from_conversation_id)?;
    if from_conversation_id != heartbeat.conversation_id {
        if plans::heartbeat_task(&tx, heartbeat.conversation_id)?.is_some() {
            return Err(AppError::Conflict("target already has a heartbeat".into()));
        }
        upsert_heartbeat_conn(&tx, heartbeat)?;
        if let Some(id) = previous {
            tx.execute(
                "UPDATE assistant_task_schedules SET heartbeat_id=?1 WHERE task_id=?2",
                params![heartbeat.conversation_id.to_string(), id.to_string()],
            )?;
        }
        let deleted = tx.execute(
            "DELETE FROM conversation_heartbeats WHERE conversation_id = ?1",
            [from_conversation_id.to_string()],
        )?;
        if deleted == 0 {
            return Err(AppError::NotFound);
        }
    } else {
        upsert_heartbeat_conn(&tx, heartbeat)?;
    }
    plans::sync_heartbeat(&tx, heartbeat)?;
    let result = get_heartbeat_conn(&tx, heartbeat.conversation_id)?;
    tx.commit()?;
    Ok(result)
}

pub(crate) fn set_heartbeat_enabled_conn(
    conn: &Connection,
    conversation_id: Uuid,
    enabled: bool,
) -> AppResult<ConversationHeartbeat> {
    let changed = conn.execute(
        "UPDATE conversation_heartbeats SET enabled = ?2 WHERE conversation_id = ?1",
        params![conversation_id.to_string(), i64::from(enabled)],
    )?;
    if changed == 0 {
        return Err(AppError::NotFound);
    }
    get_heartbeat_conn(conn, conversation_id)
}

pub(crate) fn delete_heartbeat_conn(conn: &Connection, conversation_id: Uuid) -> AppResult<()> {
    let changed = conn.execute(
        "DELETE FROM conversation_heartbeats WHERE conversation_id = ?1",
        [conversation_id.to_string()],
    )?;
    if changed == 0 {
        return Err(AppError::NotFound);
    }
    Ok(())
}

pub(crate) fn claim_heartbeats_conn(
    conn: &Connection,
    now: DateTime<Utc>,
) -> AppResult<Vec<ConversationHeartbeat>> {
    let mut statement = conn.prepare(&format!("SELECT {HEARTBEAT_COLUMNS} FROM conversation_heartbeats
        WHERE enabled=1 AND (next_fire_at<=?1 OR pending=1)
        AND NOT EXISTS(SELECT 1 FROM assistant_task_schedules s JOIN assistant_task_runs r ON r.task_id=s.task_id
            WHERE s.heartbeat_id=conversation_heartbeats.conversation_id AND r.status='running')
        ORDER BY next_fire_at ASC"))?;
    let rows = statement.query_map([now.to_rfc3339()], heartbeat_from_row)?;
    let mut due = Vec::new();
    for row in rows {
        let heartbeat = row?;
        let next = next_interval(heartbeat.next_fire_at, heartbeat.interval_seconds, now)?;
        conn.execute(
            "UPDATE conversation_heartbeats SET next_fire_at = ?2, pending = 0 WHERE conversation_id = ?1",
            params![heartbeat.conversation_id.to_string(), next.to_rfc3339()],
        )?;
        conn.execute(
            "UPDATE assistant_task_schedules SET fired_at=next_at,next_at=?2 WHERE heartbeat_id=?1",
            params![heartbeat.conversation_id.to_string(), next.to_rfc3339()],
        )?;
        due.push(heartbeat);
    }
    Ok(due)
}

pub(crate) fn mark_heartbeat_pending_conn(
    conn: &Connection,
    conversation_id: Uuid,
) -> AppResult<()> {
    conn.execute("UPDATE conversation_heartbeats SET pending = 1, last_status = 'pending' WHERE conversation_id = ?1", [conversation_id.to_string()])?;
    Ok(())
}

impl Store {
    pub async fn recover_interrupted_executions(&self) -> AppResult<()> {
        self.database
            .call(recover_interrupted_executions_conn)
            .await
    }
    pub async fn list_scheduled_tasks(&self) -> AppResult<Vec<ScheduledTask>> {
        self.database.read(list_tasks_conn).await
    }

    pub async fn get_scheduled_task(&self, task_id: Uuid) -> AppResult<ScheduledTask> {
        self.database
            .read(move |conn| get_task_conn(conn, task_id))
            .await
    }

    pub async fn insert_scheduled_task(&self, task: ScheduledTask) -> AppResult<ScheduledTask> {
        self.get_agent(task.agent_id).await?;
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                insert_task_conn(&tx, &task)?;
                plans::sync_cron(&tx, &task)?;
                tx.commit()?;
                Ok(task)
            })
            .await
    }

    pub async fn update_scheduled_task(
        &self,
        task_id: Uuid,
        executor: Option<(Uuid, Option<Uuid>)>,
        schedule_expr: Option<String>,
        timezone_offset: Option<String>,
        prompt: Option<String>,
        next_run_at: Option<DateTime<Utc>>,
        notify_channel_id: Option<Option<Uuid>>,
    ) -> AppResult<ScheduledTask> {
        if let Some((agent_id, _)) = executor {
            self.get_agent(agent_id).await?;
        }
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                let updated = update_task_conn(
                    &tx,
                    task_id,
                    executor,
                    schedule_expr,
                    timezone_offset,
                    prompt,
                    next_run_at,
                    notify_channel_id,
                )?;
                plans::sync_cron(&tx, &updated)?;
                tx.commit()?;
                Ok(updated)
            })
            .await
    }

    pub async fn set_scheduled_task_enabled(
        &self,
        task_id: Uuid,
        enabled: bool,
    ) -> AppResult<ScheduledTask> {
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                let c = set_task_enabled_conn(&tx, task_id, enabled)?;
                plans::sync_cron(&tx, &c)?;
                tx.commit()?;
                Ok(c)
            })
            .await
    }

    pub async fn delete_scheduled_task(&self, task_id: Uuid) -> AppResult<()> {
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                delete_task_conn(&tx, task_id)?;
                tx.execute(
                    "DELETE FROM assistant_tasks WHERE id=?1",
                    [task_id.to_string()],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await
    }

    pub async fn list_scheduled_task_executions(
        &self,
        task_id: Uuid,
        page: ExecutionPage,
    ) -> AppResult<Vec<ScheduledTaskExecution>> {
        self.get_scheduled_task(task_id).await?;
        self.database
            .read(move |conn| list_executions_conn(conn, task_id, page))
            .await
    }

    pub async fn list_conversation_heartbeat_executions(
        &self,
        conversation_id: Uuid,
        page: ExecutionPage,
    ) -> AppResult<Vec<ConversationHeartbeatExecution>> {
        self.get_conversation_heartbeat(conversation_id).await?;
        self.database
            .read(move |conn| list_heartbeat_executions_conn(conn, conversation_id, page))
            .await
    }

    pub async fn insert_conversation_heartbeat_execution(
        &self,
        execution: ConversationHeartbeatExecution,
    ) -> AppResult<()> {
        self.database
            .call(move |conn| insert_heartbeat_execution_conn(conn, &execution))
            .await
    }

    pub async fn finish_conversation_heartbeat_execution(
        &self,
        execution_id: Uuid,
        conversation_id: Uuid,
        status: &str,
        error: Option<String>,
    ) -> AppResult<()> {
        let status = status.to_string();
        self.database
            .call(move |conn| {
                finish_heartbeat_execution_conn(conn, execution_id, conversation_id, &status, error)
            })
            .await
    }

    pub async fn claim_scheduled_task(
        &self,
        now: DateTime<Utc>,
        execution_id: Uuid,
    ) -> AppResult<Option<ScheduledTask>> {
        self.database
            .call(move |conn| claim_task_conn(conn, now, execution_id))
            .await
    }

    pub async fn claim_scheduled_task_now(
        &self,
        task_id: Uuid,
        now: DateTime<Utc>,
        execution_id: Uuid,
    ) -> AppResult<Option<ScheduledTask>> {
        self.database
            .call(move |conn| claim_task_now_conn(conn, task_id, now, execution_id))
            .await
    }

    pub async fn insert_scheduled_task_execution(
        &self,
        execution: ScheduledTaskExecution,
    ) -> AppResult<()> {
        self.database
            .call(move |conn| insert_execution_conn(conn, &execution))
            .await
    }

    pub async fn finish_scheduled_task_execution(
        &self,
        execution_id: Uuid,
        task: &ScheduledTask,
        conversation_id: Option<Uuid>,
        next_run_at: DateTime<Utc>,
        status: &str,
        error: Option<String>,
    ) -> AppResult<()> {
        let status = status.to_string();
        let task_id = task.id;
        let original_next = task.next_run_at.to_rfc3339();
        let selected = task.notify_channel_id;
        let workspace = self.terminal_workspace_dir.clone();
        let attachments = self.attachments_dir.clone();
        self.database
            .call(move |conn| {
                let now = Utc::now().to_rfc3339();
                let mut tx = conn.transaction()?;
                if conversation_id.is_some() {
                    tx.execute(
                        "UPDATE scheduled_task_executions SET finished_at = ?2, status = ?3, error = ?4 WHERE id = ?1",
                        params![execution_id.to_string(), now, status, error],
                    )?;
                }
                // Keep the previous conversation when setup failed before creating an execution.
                let current = tx.query_row(
                    "UPDATE scheduled_tasks SET active_execution_id = NULL, last_run_at = ?2,
                     last_status = ?3, last_error = ?4,
                     next_run_at = CASE WHEN next_run_at=?8 THEN ?5 ELSE next_run_at END,
                     latest_execution_conversation_id = COALESCE(?6, latest_execution_conversation_id),
                     updated_at = ?2 WHERE id = ?1 AND active_execution_id = ?7
                     RETURNING notify_channel_id",
                    params![task_id.to_string(), now, status, error, next_run_at.to_rfc3339(),
                            conversation_id.map(|id| id.to_string()), execution_id.to_string(), original_next],
                    |row| optional_uuid(row, "notify_channel_id"),
                ).optional()?.flatten();
                tx.execute("UPDATE assistant_task_schedules SET fired_at=next_at,next_at=?2 WHERE cron_id=?1 AND next_at=?3",
                    params![task_id.to_string(),next_run_at.to_rfc3339(),original_next])?;
                if status=="completed"{plans::finish(&tx,execution_id)?;}
                // Never redirect in-flight output. Outbox failure must not leave the task claimed.
                if let Some(channel_id) = selected.filter(|id| Some(*id) == current) {
                    let savepoint = tx.savepoint()?;
                    match super::channels::queue_cron_result(
                        &savepoint, channel_id, execution_id, &status, &workspace, &attachments,
                    ) {
                        Ok(()) => savepoint.commit()?,
                        Err(error) => {
                            tracing::warn!(%error, %task_id, %channel_id, "failed to queue cron notification");
                        }
                    }
                }
                tx.commit()?;
                Ok(())
            })
            .await
    }

    pub async fn fail_claimed_scheduled_task(
        &self,
        task: &ScheduledTask,
        execution_id: Uuid,
        next_run_at: DateTime<Utc>,
        error: String,
    ) -> AppResult<()> {
        self.finish_scheduled_task_execution(
            execution_id, task, None, next_run_at, "failed", Some(error),
        ).await
    }

    pub async fn get_conversation_heartbeat(
        &self,
        conversation_id: Uuid,
    ) -> AppResult<ConversationHeartbeat> {
        self.database
            .read(move |conn| get_heartbeat_conn(conn, conversation_id))
            .await
    }

    pub async fn list_conversation_heartbeats(&self) -> AppResult<Vec<ConversationHeartbeat>> {
        self.database.read(list_heartbeats_conn).await
    }

    pub async fn upsert_conversation_heartbeat(
        &self,
        heartbeat: ConversationHeartbeat,
    ) -> AppResult<ConversationHeartbeat> {
        self.get_conversation(heartbeat.conversation_id).await?;
        validate_heartbeat_interval(heartbeat.interval_seconds)?;
        self.database
            .call(move |conn| move_heartbeat_conn(conn, heartbeat.conversation_id, &heartbeat))
            .await
    }

    pub async fn move_conversation_heartbeat(
        &self,
        from_conversation_id: Uuid,
        heartbeat: ConversationHeartbeat,
    ) -> AppResult<ConversationHeartbeat> {
        self.get_conversation(heartbeat.conversation_id).await?;
        validate_heartbeat_interval(heartbeat.interval_seconds)?;
        self.database
            .call(move |conn| move_heartbeat_conn(conn, from_conversation_id, &heartbeat))
            .await
    }

    pub async fn set_conversation_heartbeat_enabled(
        &self,
        conversation_id: Uuid,
        enabled: bool,
    ) -> AppResult<ConversationHeartbeat> {
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                let h = set_heartbeat_enabled_conn(&tx, conversation_id, enabled)?;
                plans::sync_heartbeat(&tx, &h)?;
                tx.commit()?;
                Ok(h)
            })
            .await
    }

    pub async fn delete_conversation_heartbeat(&self, conversation_id: Uuid) -> AppResult<()> {
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                let id = plans::heartbeat_task(&tx, conversation_id)?;
                delete_heartbeat_conn(&tx, conversation_id)?;
                if let Some(id) = id {
                    tx.execute("DELETE FROM assistant_tasks WHERE id=?1", [id.to_string()])?;
                }
                tx.commit()?;
                Ok(())
            })
            .await
    }

    pub async fn claim_due_heartbeats(
        &self,
        now: DateTime<Utc>,
    ) -> AppResult<Vec<ConversationHeartbeat>> {
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                let due = claim_heartbeats_conn(&tx, now)?;
                tx.commit()?;
                Ok(due)
            })
            .await
    }

    pub async fn mark_heartbeat_pending(&self, conversation_id: Uuid) -> AppResult<()> {
        self.database
            .call(move |conn| mark_heartbeat_pending_conn(conn, conversation_id))
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cron_semantics_migration_repairs_cached_dates_once() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::new(root.path()).await.unwrap();
        let agent_id = store.list_agents().await.unwrap()[0].id;
        let task_id = Uuid::new_v4();
        store.database.call(move |conn| {
            conn.execute("DELETE FROM app_schema_migrations WHERE version = 42", [])?;
            conn.execute(
                "INSERT INTO scheduled_tasks(id, agent_id, schedule_expr, timezone_offset, prompt, enabled, next_run_at, created_at, updated_at)
                 VALUES (?1, ?2, '0 9 * * 1', '+08:00', 'legacy task', 1, '2026-12-20T01:00:00+00:00', '2026-12-15T00:00:00+00:00', '2026-12-15T00:00:00+00:00')",
                params![task_id.to_string(), agent_id.to_string()],
            )?;
            let edited_id = Uuid::new_v4();
            conn.execute(
                "INSERT INTO scheduled_tasks(id, agent_id, schedule_expr, timezone_offset, prompt, enabled, next_run_at, created_at, updated_at)
                 VALUES (?1, ?2, '0 9 * * 1', '+08:00', 'edited task', 1, '2026-12-27T01:00:00+00:00', '2026-12-01T00:00:00+00:00', '2026-12-22T00:00:00+00:00')",
                params![edited_id.to_string(), agent_id.to_string()],
            )?;
            migrate_cron_semantics(conn)?;
            assert_eq!(get_task_conn(conn, edited_id)?.next_run_at.to_rfc3339(), "2026-12-28T01:00:00+00:00");
            let task = get_task_conn(conn, task_id)?;
            assert_eq!(task.next_run_at.to_rfc3339(), "2026-12-21T01:00:00+00:00");
            assert_eq!(task.prompt, "legacy task");
            assert!(task.enabled);
            // Subsequent startups must preserve times already advanced by runtime/manual execution.
            conn.execute("UPDATE scheduled_tasks SET next_run_at = '2026-12-28T01:00:00+00:00' WHERE id = ?1", [task_id.to_string()])?;
            migrate_cron_semantics(conn)?;
            assert_eq!(get_task_conn(conn, task_id)?.next_run_at.to_rfc3339(), "2026-12-28T01:00:00+00:00");
            Ok(())
        }).await.unwrap();
    }
}
