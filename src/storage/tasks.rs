use chrono::{DateTime, Datelike, Duration, Local, Utc};
use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value};
use uuid::Uuid;

use super::store::Store;
use crate::{
    domain::{
        AssistantTask, AssistantTaskRun, AssistantTaskSettings, AssistantTaskSource,
        AssistantTaskStatus, AssistantTaskSummary, AssistantTaskView, NewAssistantTask,
        UpdateTaskRequest, UpdateTaskSettingsRequest,
    },
    error::{AppError, AppResult},
};

pub(super) const TASKS_SCHEMA_VERSION: i64 = 40;
pub(super) const TASK_REMINDER_CHANNELS_SCHEMA_VERSION: i64 = 43;
pub(super) const TASK_GROUP_EXECUTOR_SCHEMA_VERSION: i64 = 44;
pub(super) const TASK_SEQUENCE_SCHEMA_VERSION: i64 = 45;

const TASK_COLUMNS: &str = "id, seq, title, notes, status, source, source_conversation_id, source_channel_id, due_at, remind_at, reminder_queued_at, executor_agent_id, executor_group_id, default_instruction, completed_at, created_at, updated_at";

const RUN_COLUMNS: &str = "id, task_id, agent_id, group_id, conversation_id, status, instruction, output_preview, notify_channel_id, started_at, finished_at, error";

pub(super) fn migrate(conn: &mut Connection) -> AppResult<()> {
    let applied = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM app_schema_migrations WHERE version = ?1)",
        [TASKS_SCHEMA_VERSION],
        |row| row.get::<_, bool>(0),
    )?;
    if applied {
        return Ok(());
    }
    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS assistant_tasks (
            id TEXT PRIMARY KEY NOT NULL,
            seq INTEGER NOT NULL UNIQUE,
            title TEXT NOT NULL,
            notes TEXT NOT NULL DEFAULT '',
            status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'doing', 'done')),
            source TEXT NOT NULL DEFAULT 'web' CHECK (source IN ('web', 'wechat', 'agent', 'api')),
            source_conversation_id TEXT,
            source_channel_id TEXT,
            due_at TEXT,
            remind_at TEXT,
            reminder_queued_at TEXT,
            executor_agent_id TEXT,
            executor_group_id TEXT,
            default_instruction TEXT NOT NULL DEFAULT '',
            completed_at TEXT,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            FOREIGN KEY(source_conversation_id) REFERENCES conversations(id) ON DELETE SET NULL,
            FOREIGN KEY(source_channel_id) REFERENCES channels(id) ON DELETE SET NULL,
            FOREIGN KEY(executor_agent_id) REFERENCES agents(id) ON DELETE SET NULL,
            FOREIGN KEY(executor_group_id) REFERENCES chat_groups(id) ON DELETE SET NULL
        );
        CREATE INDEX IF NOT EXISTS idx_assistant_tasks_status_due
            ON assistant_tasks(status, due_at, created_at);
        CREATE INDEX IF NOT EXISTS idx_assistant_tasks_reminders
            ON assistant_tasks(status, remind_at, reminder_queued_at);
        CREATE INDEX IF NOT EXISTS idx_assistant_tasks_completed
            ON assistant_tasks(completed_at DESC);

        CREATE TABLE IF NOT EXISTS assistant_task_runs (
            id TEXT PRIMARY KEY NOT NULL,
            task_id TEXT NOT NULL,
            agent_id TEXT NOT NULL,
            group_id TEXT,
            conversation_id TEXT NOT NULL,
            status TEXT NOT NULL,
            instruction TEXT NOT NULL DEFAULT '',
            output_preview TEXT,
            notify_channel_id TEXT,
            started_at TEXT NOT NULL,
            finished_at TEXT,
            error TEXT,
            FOREIGN KEY(task_id) REFERENCES assistant_tasks(id) ON DELETE CASCADE,
            FOREIGN KEY(agent_id) REFERENCES agents(id) ON DELETE CASCADE,
            FOREIGN KEY(group_id) REFERENCES chat_groups(id) ON DELETE SET NULL,
            FOREIGN KEY(conversation_id) REFERENCES conversations(id) ON DELETE CASCADE,
            FOREIGN KEY(notify_channel_id) REFERENCES channels(id) ON DELETE SET NULL
        );
        CREATE INDEX IF NOT EXISTS idx_assistant_task_runs_task
            ON assistant_task_runs(task_id, started_at DESC);

        CREATE TABLE IF NOT EXISTS assistant_task_settings (
            id INTEGER PRIMARY KEY NOT NULL CHECK (id = 1),
            daily_digest_enabled INTEGER NOT NULL DEFAULT 1 CHECK (daily_digest_enabled IN (0, 1)),
            daily_digest_time TEXT NOT NULL DEFAULT '21:30',
            reminder_channel_ids TEXT NOT NULL DEFAULT '[]',
            last_digest_date TEXT,
            updated_at TEXT NOT NULL
        );
        INSERT OR IGNORE INTO assistant_task_settings (
            id, daily_digest_enabled, daily_digest_time, reminder_channel_ids,
            last_digest_date, updated_at
        ) VALUES (1, 1, '21:30', '[]', NULL, '1970-01-01T00:00:00+00:00');",
    )?;
    tx.execute(
        "INSERT INTO app_schema_migrations(version, name, applied_at) VALUES (?1, ?2, ?3)",
        params![
            TASKS_SCHEMA_VERSION,
            "assistant_tasks_v1",
            Utc::now().to_rfc3339()
        ],
    )?;
    tx.commit()?;
    Ok(())
}

pub(super) fn migrate_reminder_channels(conn: &mut Connection) -> AppResult<()> {
    let applied = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM app_schema_migrations WHERE version = ?1)",
        [TASK_REMINDER_CHANNELS_SCHEMA_VERSION],
        |row| row.get::<_, bool>(0),
    )?;
    if applied {
        return Ok(());
    }
    let tx = conn.transaction()?;
    let has_column = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('assistant_task_settings') WHERE name = 'reminder_channel_ids')",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    if !has_column {
        tx.execute(
            "ALTER TABLE assistant_task_settings ADD COLUMN reminder_channel_ids TEXT NOT NULL DEFAULT '[]'",
            [],
        )?;
    }
    tx.execute(
        "INSERT INTO app_schema_migrations(version, name, applied_at) VALUES (?1, ?2, ?3)",
        params![
            TASK_REMINDER_CHANNELS_SCHEMA_VERSION,
            "task_reminder_channels_v43",
            Utc::now().to_rfc3339()
        ],
    )?;
    tx.commit()?;
    Ok(())
}

pub(super) fn migrate_group_executor(conn: &mut Connection) -> AppResult<()> {
    let applied = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM app_schema_migrations WHERE version = ?1)",
        [TASK_GROUP_EXECUTOR_SCHEMA_VERSION],
        |row| row.get::<_, bool>(0),
    )?;
    if applied {
        return Ok(());
    }
    let tx = conn.transaction()?;
    let task_has_column = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('assistant_tasks') WHERE name = 'executor_group_id')",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    if !task_has_column {
        tx.execute(
            "ALTER TABLE assistant_tasks ADD COLUMN executor_group_id TEXT REFERENCES chat_groups(id) ON DELETE SET NULL",
            [],
        )?;
    }
    let run_has_column = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('assistant_task_runs') WHERE name = 'group_id')",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    if !run_has_column {
        tx.execute(
            "ALTER TABLE assistant_task_runs ADD COLUMN group_id TEXT REFERENCES chat_groups(id) ON DELETE SET NULL",
            [],
        )?;
    }
    tx.execute(
        "CREATE INDEX IF NOT EXISTS idx_assistant_tasks_executor_group ON assistant_tasks(executor_group_id)",
        [],
    )?;
    tx.execute(
        "INSERT INTO app_schema_migrations(version, name, applied_at) VALUES (?1, ?2, ?3)",
        params![
            TASK_GROUP_EXECUTOR_SCHEMA_VERSION,
            "task_group_executor_v44",
            Utc::now().to_rfc3339()
        ],
    )?;
    tx.commit()?;
    Ok(())
}

pub(super) fn migrate_sequence(conn: &mut Connection) -> AppResult<()> {
    let applied = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM app_schema_migrations WHERE version = ?1)",
        [TASK_SEQUENCE_SCHEMA_VERSION],
        |row| row.get::<_, bool>(0),
    )?;
    if applied {
        return Ok(());
    }

    let foreign_keys_enabled =
        conn.query_row("PRAGMA foreign_keys", [], |row| row.get::<_, bool>(0))?;
    if foreign_keys_enabled {
        conn.execute_batch("PRAGMA foreign_keys=OFF")?;
    }

    let migration_result: AppResult<()> = (|| {
        let tx = conn.transaction()?;
        let has_seq = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('assistant_tasks') WHERE name = 'seq')",
            [],
            |row| row.get::<_, bool>(0),
        )?;
        if !has_seq {
            tx.execute("ALTER TABLE assistant_tasks ADD COLUMN seq INTEGER", [])?;
        }

        // Backfill in Rust rather than with a self-referencing UPDATE: once a
        // unique index exists on seq, updating rows while selecting from the
        // same table can change the window ordering and assign duplicate values.
        let mut max_seq: i64 = tx.query_row(
            "SELECT COALESCE(MAX(seq), 0) FROM assistant_tasks",
            [],
            |row| row.get(0),
        )?;
        let missing_seq_ids: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT id FROM assistant_tasks WHERE seq IS NULL ORDER BY created_at, id",
            )?;
            let rows = stmt.query_map([], |row| row.get(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for id in missing_seq_ids {
            max_seq += 1;
            tx.execute(
                "UPDATE assistant_tasks SET seq = ?1 WHERE id = ?2",
                params![max_seq, id],
            )?;
        }

        tx.execute(
            "CREATE UNIQUE INDEX IF NOT EXISTS idx_assistant_tasks_seq ON assistant_tasks(seq)",
            [],
        )?;
        tx.execute(
            "CREATE TABLE IF NOT EXISTS assistant_task_sequence (
                id INTEGER PRIMARY KEY CHECK(id = 1),
                next_seq INTEGER NOT NULL
            )",
            [],
        )?;
        let next_seq: i64 = tx.query_row(
            "SELECT COALESCE(MAX(seq), 0) + 1 FROM assistant_tasks",
            [],
            |row| row.get(0),
        )?;
        tx.execute(
            "INSERT INTO assistant_task_sequence(id, next_seq) VALUES(1, ?1)
             ON CONFLICT(id) DO UPDATE SET next_seq = MAX(next_seq, excluded.next_seq)",
            [next_seq],
        )?;

        let has_public_id = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('assistant_tasks') WHERE name = 'public_id')",
            [],
            |row| row.get::<_, bool>(0),
        )?;
        if has_public_id {
            // Older SQLite versions cannot drop a UNIQUE column directly. Rebuild the
            // table inside this migration while preserving the internal UUID key used
            // by task runs and all task data. Foreign keys are restored immediately.
            tx.execute_batch(
                "
                CREATE TABLE assistant_tasks_new (
                    id TEXT PRIMARY KEY NOT NULL, seq INTEGER NOT NULL UNIQUE,
                    title TEXT NOT NULL, notes TEXT NOT NULL DEFAULT '',
                    status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open','doing','done')),
                    source TEXT NOT NULL DEFAULT 'web' CHECK (source IN ('web','wechat','agent','api')),
                    source_conversation_id TEXT, source_channel_id TEXT, due_at TEXT,
                    remind_at TEXT, reminder_queued_at TEXT, executor_agent_id TEXT,
                    executor_group_id TEXT, default_instruction TEXT NOT NULL DEFAULT '',
                    completed_at TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
                    FOREIGN KEY(source_conversation_id) REFERENCES conversations(id) ON DELETE SET NULL,
                    FOREIGN KEY(source_channel_id) REFERENCES channels(id) ON DELETE SET NULL,
                    FOREIGN KEY(executor_agent_id) REFERENCES agents(id) ON DELETE SET NULL,
                    FOREIGN KEY(executor_group_id) REFERENCES chat_groups(id) ON DELETE SET NULL
                );
                INSERT INTO assistant_tasks_new (id,seq,title,notes,status,source,source_conversation_id,source_channel_id,due_at,remind_at,reminder_queued_at,executor_agent_id,executor_group_id,default_instruction,completed_at,created_at,updated_at)
                  SELECT id,seq,title,notes,status,source,source_conversation_id,source_channel_id,due_at,remind_at,reminder_queued_at,executor_agent_id,executor_group_id,default_instruction,completed_at,created_at,updated_at FROM assistant_tasks;
                DROP TABLE assistant_tasks;
                ALTER TABLE assistant_tasks_new RENAME TO assistant_tasks;
                CREATE INDEX IF NOT EXISTS idx_assistant_tasks_status_due ON assistant_tasks(status,due_at,created_at);
                CREATE INDEX IF NOT EXISTS idx_assistant_tasks_reminders ON assistant_tasks(status,remind_at,reminder_queued_at);
                CREATE INDEX IF NOT EXISTS idx_assistant_tasks_completed ON assistant_tasks(completed_at DESC);
                CREATE INDEX IF NOT EXISTS idx_assistant_tasks_executor_group ON assistant_tasks(executor_group_id);
                ",
            )?;
        }

        tx.execute(
            "INSERT INTO app_schema_migrations(version,name,applied_at) VALUES(?1,?2,?3)",
            params![
                TASK_SEQUENCE_SCHEMA_VERSION,
                "assistant_tasks_sequence_v45",
                Utc::now().to_rfc3339()
            ],
        )?;
        tx.commit()?;
        Ok(())
    })();

    let restore_result: AppResult<()> = if foreign_keys_enabled {
        conn.execute_batch("PRAGMA foreign_keys=ON")
            .map_err(AppError::from)
    } else {
        Ok(())
    };
    migration_result.and(restore_result)
}

fn parse_datetime(value: &str, field: &str) -> rusqlite::Result<DateTime<Utc>> {
    crate::storage::sql_util::parse_datetime(value, field)
        .map_err(|_| rusqlite::Error::InvalidQuery)
}

fn parse_optional_datetime(
    value: Option<String>,
    field: &str,
) -> rusqlite::Result<Option<DateTime<Utc>>> {
    value
        .as_deref()
        .map(|value| parse_datetime(value, field))
        .transpose()
}

fn parse_optional_uuid(value: Option<String>) -> rusqlite::Result<Option<Uuid>> {
    value
        .as_deref()
        .map(|value| Uuid::parse_str(value).map_err(|_| rusqlite::Error::InvalidQuery))
        .transpose()
}

fn task_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AssistantTask> {
    let id: String = row.get("id")?;
    let status: String = row.get("status")?;
    let source: String = row.get("source")?;
    Ok(AssistantTask {
        id: Uuid::parse_str(&id).map_err(|_| rusqlite::Error::InvalidQuery)?,
        seq: row.get("seq")?,
        title: row.get("title")?,
        notes: row.get("notes")?,
        status: AssistantTaskStatus::parse(&status).ok_or(rusqlite::Error::InvalidQuery)?,
        source: AssistantTaskSource::parse(&source).ok_or(rusqlite::Error::InvalidQuery)?,
        source_conversation_id: parse_optional_uuid(row.get("source_conversation_id")?)?,
        source_channel_id: parse_optional_uuid(row.get("source_channel_id")?)?,
        due_at: parse_optional_datetime(row.get("due_at")?, "due_at")?,
        remind_at: parse_optional_datetime(row.get("remind_at")?, "remind_at")?,
        reminder_queued_at: parse_optional_datetime(
            row.get("reminder_queued_at")?,
            "reminder_queued_at",
        )?,
        executor_agent_id: parse_optional_uuid(row.get("executor_agent_id")?)?,
        executor_group_id: parse_optional_uuid(row.get("executor_group_id")?)?,
        default_instruction: row.get("default_instruction")?,
        completed_at: parse_optional_datetime(row.get("completed_at")?, "completed_at")?,
        created_at: parse_datetime(&row.get::<_, String>("created_at")?, "created_at")?,
        updated_at: parse_datetime(&row.get::<_, String>("updated_at")?, "updated_at")?,
    })
}

fn run_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AssistantTaskRun> {
    let id: String = row.get("id")?;
    let task_id: String = row.get("task_id")?;
    let agent_id: String = row.get("agent_id")?;
    let conversation_id: String = row.get("conversation_id")?;
    Ok(AssistantTaskRun {
        id: Uuid::parse_str(&id).map_err(|_| rusqlite::Error::InvalidQuery)?,
        task_id: Uuid::parse_str(&task_id).map_err(|_| rusqlite::Error::InvalidQuery)?,
        agent_id: Uuid::parse_str(&agent_id).map_err(|_| rusqlite::Error::InvalidQuery)?,
        group_id: parse_optional_uuid(row.get("group_id")?)?,
        conversation_id: Uuid::parse_str(&conversation_id)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        status: row.get("status")?,
        instruction: row.get("instruction")?,
        output_preview: row.get("output_preview")?,
        notify_channel_id: parse_optional_uuid(row.get("notify_channel_id")?)?,
        started_at: parse_datetime(&row.get::<_, String>("started_at")?, "started_at")?,
        finished_at: parse_optional_datetime(row.get("finished_at")?, "finished_at")?,
        error: row.get("error")?,
    })
}

fn settings_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AssistantTaskSettings> {
    let reminder_channel_ids: String = row.get("reminder_channel_ids")?;
    Ok(AssistantTaskSettings {
        daily_digest_enabled: row.get::<_, i64>("daily_digest_enabled")? != 0,
        daily_digest_time: row.get("daily_digest_time")?,
        reminder_channel_ids: serde_json::from_str(&reminder_channel_ids)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        last_digest_date: row.get("last_digest_date")?,
    })
}

fn get_task_conn(conn: &Connection, task_id: Uuid) -> AppResult<AssistantTask> {
    conn.query_row(
        &format!("SELECT {TASK_COLUMNS} FROM assistant_tasks WHERE id = ?1"),
        [task_id.to_string()],
        task_from_row,
    )
    .optional()?
    .ok_or(AppError::NotFound)
}

fn find_task_conn(conn: &Connection, reference: &str) -> AppResult<AssistantTask> {
    let reference = reference
        .trim()
        .trim_start_matches('#')
        .trim_start_matches('＃')
        .to_ascii_lowercase();
    let seq = reference.parse::<i64>().map_err(|_| AppError::BadRequest("task sequence must be a positive integer".to_string()))?;
    if seq <= 0 { return Err(AppError::BadRequest("task sequence must be a positive integer".to_string())); }
    conn.query_row(
        &format!("SELECT {TASK_COLUMNS} FROM assistant_tasks WHERE seq = ?1"),
        [seq], task_from_row,
    )
    .optional()?
    .ok_or(AppError::NotFound)
}

fn validate_title(value: &str) -> AppResult<String> {
    let value = value.trim();
    if value.is_empty() {
        return Err(AppError::BadRequest("task title cannot be empty".to_string()));
    }
    if value.chars().count() > crate::domain::tasks::MAX_TASK_TITLE_CHARS {
        return Err(AppError::BadRequest("task title is too long".to_string()));
    }
    Ok(value.to_string())
}

fn validate_notes(value: &str) -> AppResult<String> {
    if value.chars().count() > crate::domain::tasks::MAX_TASK_NOTES_CHARS {
        return Err(AppError::BadRequest("task notes are too long".to_string()));
    }
    Ok(value.to_string())
}

fn validate_instruction(value: &str) -> AppResult<String> {
    if value.chars().count() > crate::domain::tasks::MAX_TASK_INSTRUCTION_CHARS {
        return Err(AppError::BadRequest(
            "task instruction is too long".to_string(),
        ));
    }
    Ok(value.trim().to_string())
}

/// Local calendar-day bounds represented in UTC.
pub(crate) fn local_day_bounds(now: DateTime<Utc>) -> (DateTime<Utc>, DateTime<Utc>) {
    let offset_seconds = Local::now().offset().local_minus_utc() as i64;
    let local_now = now + Duration::seconds(offset_seconds);
    let date = local_now.date_naive();
    let start_naive = date
        .and_hms_opt(0, 0, 0)
        .expect("midnight is a valid time");
    let start = DateTime::<Utc>::from_naive_utc_and_offset(start_naive, Utc)
        - Duration::seconds(offset_seconds);
    (start, start + Duration::days(1))
}

pub(crate) fn local_date_key(now: DateTime<Utc>) -> String {
    let offset_seconds = Local::now().offset().local_minus_utc() as i64;
    let local = now + Duration::seconds(offset_seconds);
    format!(
        "{:04}-{:02}-{:02}",
        local.year(),
        local.month(),
        local.day()
    )
}

/// Task executions are tied to in-process agent runs. After a process restart
/// no such run can still be alive, so their records must be finalized and the
/// owning tasks made runnable again.
pub(crate) fn recover_interrupted_task_runs_conn(conn: &mut Connection) -> AppResult<()> {
    let now = Utc::now().to_rfc3339();
    let tx = conn.transaction()?;
    let interrupted_tasks = {
        let mut statement = tx.prepare(
            "SELECT DISTINCT task_id FROM assistant_task_runs
             WHERE status = 'running' AND finished_at IS NULL",
        )?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    tx.execute(
        "UPDATE assistant_task_runs
         SET status = 'failed', finished_at = ?1,
             error = COALESCE(error, 'interrupted by previous process shutdown')
         WHERE status = 'running' AND finished_at IS NULL",
        [&now],
    )?;
    for task_id in interrupted_tasks {
        tx.execute(
            "UPDATE assistant_tasks
             SET status = 'open', completed_at = NULL, updated_at = ?2
             WHERE id = ?1 AND status = 'doing'",
            params![task_id, now],
        )?;
    }
    tx.commit()?;
    Ok(())
}

fn escape_like(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

impl Store {
    pub async fn create_task(&self, task: NewAssistantTask) -> AppResult<AssistantTask> {
        let title = validate_title(&task.title)?;
        let notes = validate_notes(&task.notes)?;
        let default_instruction = validate_instruction(&task.default_instruction)?;
        if task.executor_agent_id.is_some() && task.executor_group_id.is_some() {
            return Err(AppError::BadRequest(
                "a task can only have one executor".to_string(),
            ));
        }
        if let Some(agent_id) = task.executor_agent_id {
            self.get_agent(agent_id).await?;
        }
        if let Some(group_id) = task.executor_group_id {
            self.get_group(group_id).await?;
        }
        let id = Uuid::new_v4();
        let now = Utc::now();
        let source = task.source.as_str().to_string();
        let source_conversation_id = task.source_conversation_id.map(|value| value.to_string());
        let source_channel_id = task.source_channel_id.map(|value| value.to_string());
        let executor_agent_id = task.executor_agent_id.map(|value| value.to_string());
        let executor_group_id = task.executor_group_id.map(|value| value.to_string());
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                let seq: i64 = tx.query_row("UPDATE assistant_task_sequence SET next_seq = next_seq + 1 RETURNING next_seq - 1", [], |row| row.get(0))?;
                tx.execute(
                    "INSERT INTO assistant_tasks (
                        id, seq, title, notes, status, source,
                        source_conversation_id, source_channel_id, due_at, remind_at,
                        reminder_queued_at, executor_agent_id, executor_group_id,
                        default_instruction, completed_at, created_at, updated_at
                     ) VALUES (?1, ?2, ?3, ?4, 'open', ?5, ?6, ?7, ?8, ?9, NULL, ?10, ?11, ?12, NULL, ?13, ?13)",
                    params![
                        id.to_string(), seq,
                        title,
                        notes,
                        source,
                        source_conversation_id,
                        source_channel_id,
                        task.due_at.map(|value| value.to_rfc3339()),
                        task.remind_at.map(|value| value.to_rfc3339()),
                        executor_agent_id,
                        executor_group_id,
                        default_instruction,
                        now.to_rfc3339(),
                    ],
                )?;
                let result = get_task_conn(&tx, id)?;
                tx.commit()?;
                Ok(result)
            })
            .await
    }

    pub async fn list_tasks(
        &self,
        view: AssistantTaskView,
        search: Option<String>,
        limit: usize,
        offset: usize,
    ) -> AppResult<Vec<AssistantTask>> {
        let (start, end) = local_day_bounds(Utc::now());
        self.database
            .call(move |conn| {
                let mut clauses: Vec<String> = Vec::new();
                let mut values: Vec<Value> = Vec::new();
                match view {
                    AssistantTaskView::Today => {
                        clauses.push(
                            "(status != 'done' AND ((due_at IS NOT NULL AND due_at < ?)
                              OR (created_at >= ? AND created_at < ?)
                              OR status = 'doing'))"
                                .to_string(),
                        );
                        values.push(Value::Text(end.to_rfc3339()));
                        values.push(Value::Text(start.to_rfc3339()));
                        values.push(Value::Text(end.to_rfc3339()));
                    }
                    AssistantTaskView::Inbox => clauses.push("status != 'done'".to_string()),
                    AssistantTaskView::Done => clauses.push("status = 'done'".to_string()),
                    AssistantTaskView::All => {}
                }
                if let Some(search) = search.map(|value| value.trim().to_string()).filter(|value| !value.is_empty()) {
                    let pattern = format!("%{}%", escape_like(&search));
                    clauses.push("(title LIKE ? ESCAPE '\\' OR notes LIKE ? ESCAPE '\\')".to_string());
                    values.push(Value::Text(pattern.clone()));
                    values.push(Value::Text(pattern));
                }
                let where_sql = if clauses.is_empty() {
                    String::new()
                } else {
                    format!(" WHERE {}", clauses.join(" AND "))
                };
                let order = match view {
                    AssistantTaskView::Done => "completed_at DESC, created_at DESC",
                    _ => "CASE WHEN due_at IS NULL THEN 1 ELSE 0 END, due_at ASC, created_at DESC",
                };
                values.push(Value::Integer(limit.clamp(1, 500) as i64));
                values.push(Value::Integer(offset as i64));
                let sql = format!(
                    "SELECT {TASK_COLUMNS} FROM assistant_tasks{where_sql} ORDER BY {order} LIMIT ? OFFSET ?"
                );
                let mut statement = conn.prepare(&sql)?;
                let rows = statement.query_map(params_from_iter(values.iter()), task_from_row)?;
                let mut tasks = Vec::new();
                for row in rows {
                    tasks.push(row?);
                }
                Ok(tasks)
            })
            .await
    }

    pub async fn find_task(&self, reference: &str) -> AppResult<AssistantTask> {
        let reference = reference.to_string();
        self.database
            .read(move |conn| find_task_conn(conn, &reference))
            .await
    }

    pub async fn recover_interrupted_task_runs(&self) -> AppResult<()> {
        self.database
            .call(recover_interrupted_task_runs_conn)
            .await
    }

    pub async fn update_task(
        &self,
        task_id: Uuid,
        request: UpdateTaskRequest,
    ) -> AppResult<AssistantTask> {
        let title = request.title.as_deref().map(validate_title).transpose()?;
        let notes = request.notes.as_deref().map(validate_notes).transpose()?;
        let default_instruction = request
            .default_instruction
            .as_deref()
            .map(validate_instruction)
            .transpose()?;
        if let (Some(Some(_)), Some(Some(_))) = (request.executor_agent_id, request.executor_group_id) {
            return Err(AppError::BadRequest(
                "a task can only have one executor".to_string(),
            ));
        }
        if let Some(Some(agent_id)) = request.executor_agent_id {
            self.get_agent(agent_id).await?;
        }
        if let Some(Some(group_id)) = request.executor_group_id {
            self.get_group(group_id).await?;
        }
        self.database
            .call(move |conn| {
                let existing = get_task_conn(conn, task_id)?;
                let status = request.status.unwrap_or(existing.status);
                let completed_at = match (status, existing.completed_at) {
                    (AssistantTaskStatus::Done, value) => Some(value.unwrap_or_else(Utc::now)),
                    (_, _) if existing.status == AssistantTaskStatus::Done => None,
                    (_, value) => value,
                };
                let due_at = match request.due_at {
                    Some(value) => value,
                    None => existing.due_at,
                };
                let remind_at = match request.remind_at {
                    Some(value) => value,
                    None => existing.remind_at,
                };
                let (executor_agent_id, executor_group_id) =
                    match (request.executor_agent_id, request.executor_group_id) {
                        (Some(Some(agent_id)), _) => (Some(agent_id), None),
                        (_, Some(Some(group_id))) => (None, Some(group_id)),
                        (agent_patch, group_patch) => (
                            agent_patch.unwrap_or(existing.executor_agent_id),
                            group_patch.unwrap_or(existing.executor_group_id),
                        ),
                    };
                // Changing the reminder time must re-arm delivery.
                let reminder_queued_at = if request.remind_at.is_some() {
                    None
                } else {
                    existing.reminder_queued_at
                };
                conn.execute(
                    "UPDATE assistant_tasks SET
                        title = ?2, notes = ?3, status = ?4, due_at = ?5, remind_at = ?6,
                        executor_agent_id = ?7, executor_group_id = ?8, default_instruction = ?9,
                        completed_at = ?10, reminder_queued_at = ?11, updated_at = ?12
                     WHERE id = ?1",
                    params![
                        task_id.to_string(),
                        title.unwrap_or(existing.title),
                        notes.unwrap_or(existing.notes),
                        status.as_str(),
                        due_at.map(|value| value.to_rfc3339()),
                        remind_at.map(|value| value.to_rfc3339()),
                        executor_agent_id.map(|value| value.to_string()),
                        executor_group_id.map(|value| value.to_string()),
                        default_instruction.unwrap_or(existing.default_instruction),
                        completed_at.map(|value| value.to_rfc3339()),
                        reminder_queued_at.map(|value| value.to_rfc3339()),
                        Utc::now().to_rfc3339(),
                    ],
                )?;
                get_task_conn(conn, task_id)
            })
            .await
    }

    /// Restore only a task that is still marked as executing. A failed
    /// background run must never reopen a task the user already confirmed done.
    pub async fn reopen_task_after_failed_run(&self, task_id: Uuid) -> AppResult<()> {
        self.database
            .call(move |conn| {
                conn.execute(
                    "UPDATE assistant_tasks
                     SET status = 'open', completed_at = NULL, updated_at = ?2
                     WHERE id = ?1 AND status = 'doing'",
                    params![task_id.to_string(), Utc::now().to_rfc3339()],
                )?;
                Ok(())
            })
            .await
    }

    pub async fn set_task_status(
        &self,
        task_id: Uuid,
        status: AssistantTaskStatus,
    ) -> AppResult<AssistantTask> {
        self.update_task(
            task_id,
            UpdateTaskRequest {
                title: None,
                notes: None,
                status: Some(status),
                due_at: None,
                remind_at: None,
                executor_agent_id: None,
                executor_group_id: None,
                default_instruction: None,
            },
        )
        .await
    }

    pub async fn delete_task(&self, task_id: Uuid) -> AppResult<()> {
        self.database
            .call(move |conn| {
                let changed = conn.execute(
                    "DELETE FROM assistant_tasks WHERE id = ?1",
                    [task_id.to_string()],
                )?;
                if changed == 0 {
                    return Err(AppError::NotFound);
                }
                Ok(())
            })
            .await
    }

    pub async fn task_summary(&self) -> AppResult<AssistantTaskSummary> {
        let now = Utc::now();
        let (start, end) = local_day_bounds(now);
        self.database
            .call(move |conn| {
                let open: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM assistant_tasks WHERE status = 'open'",
                    [],
                    |row| row.get(0),
                )?;
                let doing: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM assistant_tasks WHERE status = 'doing'",
                    [],
                    |row| row.get(0),
                )?;
                let done: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM assistant_tasks WHERE status = 'done'",
                    [],
                    |row| row.get(0),
                )?;
                let total: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM assistant_tasks",
                    [],
                    |row| row.get(0),
                )?;
                let today: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM assistant_tasks
                     WHERE status != 'done' AND (
                        (due_at IS NOT NULL AND due_at < ?1)
                        OR (created_at >= ?2 AND created_at < ?1)
                        OR status = 'doing'
                     )",
                    params![end.to_rfc3339(), start.to_rfc3339()],
                    |row| row.get(0),
                )?;
                let overdue: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM assistant_tasks WHERE status != 'done' AND due_at IS NOT NULL AND due_at < ?1",
                    [now.to_rfc3339()],
                    |row| row.get(0),
                )?;
                let due_today: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM assistant_tasks WHERE status != 'done' AND due_at >= ?1 AND due_at < ?2",
                    params![start.to_rfc3339(), end.to_rfc3339()],
                    |row| row.get(0),
                )?;
                let added_today: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM assistant_tasks WHERE created_at >= ?1 AND created_at < ?2",
                    params![start.to_rfc3339(), end.to_rfc3339()],
                    |row| row.get(0),
                )?;
                let completed_today: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM assistant_tasks WHERE status = 'done' AND completed_at >= ?1 AND completed_at < ?2",
                    params![start.to_rfc3339(), end.to_rfc3339()],
                    |row| row.get(0),
                )?;
                let next_due_at: Option<String> = conn.query_row(
                    "SELECT MIN(due_at) FROM assistant_tasks WHERE status != 'done' AND due_at >= ?1",
                    [now.to_rfc3339()],
                    |row| row.get(0),
                )?;
                Ok(AssistantTaskSummary {
                    open: open.max(0) as usize,
                    doing: doing.max(0) as usize,
                    done: done.max(0) as usize,
                    total: total.max(0) as usize,
                    today: today.max(0) as usize,
                    overdue: overdue.max(0) as usize,
                    due_today: due_today.max(0) as usize,
                    added_today: added_today.max(0) as usize,
                    completed_today: completed_today.max(0) as usize,
                    next_due_at: next_due_at
                        .as_deref()
                        .map(|value| crate::storage::sql_util::parse_datetime(value, "next_due_at"))
                        .transpose()?,
                })
            })
            .await
    }

    pub async fn list_task_runs(&self, task_id: Uuid) -> AppResult<Vec<AssistantTaskRun>> {
        self.database
            .call(move |conn| {
                let mut statement = conn.prepare(&format!(
                    "SELECT {RUN_COLUMNS} FROM assistant_task_runs WHERE task_id = ?1 ORDER BY started_at DESC LIMIT 100"
                ))?;
                let rows = statement.query_map([task_id.to_string()], run_from_row)?;
                let mut runs = Vec::new();
                for row in rows {
                    runs.push(row?);
                }
                Ok(runs)
            })
            .await
    }

    pub async fn insert_task_run(&self, run: AssistantTaskRun) -> AppResult<AssistantTaskRun> {
        let stored = run.clone();
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                let already_running = tx.query_row(
                    "SELECT EXISTS(
                        SELECT 1 FROM assistant_task_runs
                        WHERE task_id = ?1 AND status = 'running' AND finished_at IS NULL
                     )",
                    [stored.task_id.to_string()],
                    |row| row.get::<_, bool>(0),
                )?;
                if already_running {
                    return Err(AppError::Conflict("task is already running".to_string()));
                }
                tx.execute(
                    "INSERT INTO assistant_task_runs (
                        id, task_id, agent_id, group_id, conversation_id, status, instruction,
                        output_preview, notify_channel_id, started_at, finished_at, error
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                    params![
                        stored.id.to_string(),
                        stored.task_id.to_string(),
                        stored.agent_id.to_string(),
                        stored.group_id.map(|value| value.to_string()),
                        stored.conversation_id.to_string(),
                        stored.status,
                        stored.instruction,
                        stored.output_preview,
                        stored.notify_channel_id.map(|value| value.to_string()),
                        stored.started_at.to_rfc3339(),
                        stored.finished_at.map(|value| value.to_rfc3339()),
                        stored.error,
                    ],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;
        Ok(run)
    }

    pub async fn finish_task_run(
        &self,
        run_id: Uuid,
        status: &str,
        error: Option<String>,
        output_preview: Option<String>,
    ) -> AppResult<()> {
        let status = status.to_string();
        self.database
            .call(move |conn| {
                conn.execute(
                    "UPDATE assistant_task_runs SET status = ?2, error = ?3, output_preview = ?4, finished_at = ?5 WHERE id = ?1",
                    params![
                        run_id.to_string(),
                        status,
                        error,
                        output_preview,
                        Utc::now().to_rfc3339(),
                    ],
                )?;
                Ok(())
            })
            .await
    }

    pub async fn task_settings(&self) -> AppResult<AssistantTaskSettings> {
        self.database
            .read(|conn| {
                conn.query_row(
                    "SELECT daily_digest_enabled, daily_digest_time, reminder_channel_ids, last_digest_date
                     FROM assistant_task_settings WHERE id = 1",
                    [],
                    settings_from_row,
                )
                .optional()?
                .ok_or_else(|| AppError::Database("task settings row is missing".to_string()))
            })
            .await
    }

    pub async fn update_task_settings(
        &self,
        mut request: UpdateTaskSettingsRequest,
    ) -> AppResult<AssistantTaskSettings> {
        if let Some(channel_ids) = request.reminder_channel_ids.take() {
            let mut unique = Vec::with_capacity(channel_ids.len());
            for channel_id in channel_ids {
                if unique.contains(&channel_id) {
                    continue;
                }
                self.get_channel(channel_id).await?;
                unique.push(channel_id);
            }
            request.reminder_channel_ids = Some(unique);
        }
        self.database
            .call(move |conn| {
                let existing: AssistantTaskSettings = conn.query_row(
                    "SELECT daily_digest_enabled, daily_digest_time, reminder_channel_ids, last_digest_date
                     FROM assistant_task_settings WHERE id = 1",
                    [],
                    settings_from_row,
                )?;
                let daily_digest_enabled = request
                    .daily_digest_enabled
                    .unwrap_or(existing.daily_digest_enabled);
                let daily_digest_time = request
                    .daily_digest_time
                    .unwrap_or(existing.daily_digest_time);
                let reminder_channel_ids = request
                    .reminder_channel_ids
                    .unwrap_or(existing.reminder_channel_ids);
                conn.execute(
                    "UPDATE assistant_task_settings SET
                        daily_digest_enabled = ?1, daily_digest_time = ?2,
                        reminder_channel_ids = ?3, updated_at = ?4
                     WHERE id = 1",
                    params![
                        i64::from(daily_digest_enabled),
                        daily_digest_time,
                        serde_json::to_string(&reminder_channel_ids)?,
                        Utc::now().to_rfc3339(),
                    ],
                )?;
                conn.query_row(
                    "SELECT daily_digest_enabled, daily_digest_time, reminder_channel_ids, last_digest_date
                     FROM assistant_task_settings WHERE id = 1",
                    [],
                    settings_from_row,
                )
                .map_err(AppError::from)
            })
            .await
    }

    pub async fn mark_daily_digest(&self, date_key: &str) -> AppResult<()> {
        let date_key = date_key.to_string();
        self.database
            .call(move |conn| {
                conn.execute(
                    "UPDATE assistant_task_settings SET last_digest_date = ?1, updated_at = ?2 WHERE id = 1",
                    params![date_key, Utc::now().to_rfc3339()],
                )?;
                Ok(())
            })
            .await
    }

    pub async fn claim_due_task_reminders(
        &self,
        now: DateTime<Utc>,
        limit: usize,
    ) -> AppResult<Vec<AssistantTask>> {
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                let mut statement = tx.prepare(&format!(
                    "SELECT {TASK_COLUMNS} FROM assistant_tasks
                     WHERE status != 'done' AND remind_at IS NOT NULL
                       AND remind_at <= ?1 AND reminder_queued_at IS NULL
                     ORDER BY remind_at ASC LIMIT ?2"
                ))?;
                let rows = statement.query_map(
                    params![now.to_rfc3339(), limit.clamp(1, 500) as i64],
                    task_from_row,
                )?;
                let mut tasks = Vec::new();
                for row in rows {
                    tasks.push(row?);
                }
                drop(statement);
                for task in &tasks {
                    tx.execute(
                        "UPDATE assistant_tasks SET reminder_queued_at = ?2, updated_at = ?2
                         WHERE id = ?1 AND reminder_queued_at IS NULL",
                        params![task.id.to_string(), now.to_rfc3339()],
                    )?;
                }
                tx.commit()?;
                Ok(tasks)
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{
        AssistantTaskRun, AssistantTaskSource, CreateAgentRequest, CreateConversationRequest,
        NewAssistantTask,
        groups::SaveGroupRequest,
    };

    async fn fixture() -> (tempfile::TempDir, Store, AssistantTask, Uuid, Uuid) {
        let root = tempfile::tempdir().unwrap();
        let store = Store::new(root.path()).await.unwrap();
        let agent = store.list_agents().await.unwrap().into_iter().next().unwrap();
        let conversation = store
            .create_conversation(agent.id, CreateConversationRequest { title: None })
            .await
            .unwrap();
        let task = store
            .create_task(NewAssistantTask {
                title: "Review the weekly plan".to_string(),
                notes: "Include the 50% milestone".to_string(),
                due_at: None,
                remind_at: None,
                source: AssistantTaskSource::Web,
                source_conversation_id: None,
                source_channel_id: None,
                executor_agent_id: None,
                executor_group_id: None,
                default_instruction: String::new(),
            })
            .await
            .unwrap();
        (root, store, task, agent.id, conversation.id)
    }

    fn running_run(task_id: Uuid, agent_id: Uuid, conversation_id: Uuid) -> AssistantTaskRun {
        AssistantTaskRun {
            id: Uuid::new_v4(),
            task_id,
            agent_id,
            group_id: None,
            conversation_id,
            status: "running".to_string(),
            instruction: "do it".to_string(),
            output_preview: None,
            notify_channel_id: None,
            started_at: Utc::now(),
            finished_at: None,
            error: None,
        }
    }

    #[test]
    fn escape_like_handles_wildcards() {
        assert_eq!(escape_like("50%_done\\"), "50\\%\\_done\\\\");
    }

    #[test]
    fn local_day_bounds_are_ordered() {
        let now = Utc::now();
        let (start, end) = local_day_bounds(now);
        assert!(start < end);
        assert_eq!(end - start, Duration::days(1));
        assert!(start <= now && now < end);
    }

    #[tokio::test]
    async fn task_crud_and_search_round_trip() {
        let (_root, store, task, _, _) = fixture().await;
        let by_seq = store.find_task(&format!("#{}", task.seq)).await.unwrap();
        assert_eq!(by_seq.id, task.id);

        let found = store
            .list_tasks(AssistantTaskView::Inbox, Some("50%".to_string()), 20, 0)
            .await
            .unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, task.id);

        let cleared_reminder = store
            .update_task(
                task.id,
                UpdateTaskRequest {
                    title: None,
                    notes: None,
                    status: None,
                    due_at: None,
                    remind_at: Some(None),
                    executor_agent_id: None,
                    executor_group_id: None,
                    default_instruction: None,
                },
            )
            .await
            .unwrap();
        assert!(cleared_reminder.remind_at.is_none());
    }

    #[tokio::test]
    async fn task_summary_counts_match_each_list_view() {
        let (_root, store, _task, _, _) = fixture().await;
        let new_task = |title: &str, due_at: Option<DateTime<Utc>>| NewAssistantTask {
            title: title.to_string(),
            notes: String::new(),
            due_at,
            remind_at: None,
            source: AssistantTaskSource::Web,
            source_conversation_id: None,
            source_channel_id: None,
            executor_agent_id: None,
            executor_group_id: None,
            default_instruction: String::new(),
        };

        let overdue = store
            .create_task(new_task(
                "Overdue task",
                Some(Utc::now() - Duration::days(2)),
            ))
            .await
            .unwrap();
        let doing = store.create_task(new_task("Executing task", None)).await.unwrap();
        store
            .update_task(
                doing.id,
                UpdateTaskRequest {
                    title: None,
                    notes: None,
                    status: Some(AssistantTaskStatus::Doing),
                    due_at: None,
                    remind_at: None,
                    executor_agent_id: None,
                    executor_group_id: None,
                    default_instruction: None,
                },
            )
            .await
            .unwrap();
        let done = store.create_task(new_task("Finished task", None)).await.unwrap();
        store
            .update_task(
                done.id,
                UpdateTaskRequest {
                    title: None,
                    notes: None,
                    status: Some(AssistantTaskStatus::Done),
                    due_at: None,
                    remind_at: None,
                    executor_agent_id: None,
                    executor_group_id: None,
                    default_instruction: None,
                },
            )
            .await
            .unwrap();
        let old = store.create_task(new_task("Older task", None)).await.unwrap();
        let old_created_at = (Utc::now() - Duration::days(3)).to_rfc3339();
        let old_id = old.id.to_string();
        store
            .database
            .call(move |conn| {
                conn.execute(
                    "UPDATE assistant_tasks SET created_at = ?1 WHERE id = ?2",
                    params![old_created_at, old_id],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let summary = store.task_summary().await.unwrap();
        assert_eq!(summary.open, 3);
        assert_eq!(summary.doing, 1);
        assert_eq!(summary.done, 1);
        assert_eq!(summary.total, 5);
        assert_eq!(summary.today, 3);

        let today_tasks = store
            .list_tasks(AssistantTaskView::Today, None, 100, 0)
            .await
            .unwrap();
        let inbox_tasks = store
            .list_tasks(AssistantTaskView::Inbox, None, 100, 0)
            .await
            .unwrap();
        let done_tasks = store
            .list_tasks(AssistantTaskView::Done, None, 100, 0)
            .await
            .unwrap();
        let all_tasks = store
            .list_tasks(AssistantTaskView::All, None, 100, 0)
            .await
            .unwrap();
        assert_eq!(today_tasks.len(), summary.today);
        assert_eq!(inbox_tasks.len(), summary.open + summary.doing);
        assert_eq!(done_tasks.len(), summary.done);
        assert_eq!(all_tasks.len(), summary.total);
        assert_eq!(summary.overdue, 1);
        assert_eq!(overdue.status, AssistantTaskStatus::Open);
    }

    #[tokio::test]
    async fn a_task_cannot_have_two_active_runs() {
        let (_root, store, task, agent_id, conversation_id) = fixture().await;
        store
            .insert_task_run(running_run(task.id, agent_id, conversation_id))
            .await
            .unwrap();
        let error = store
            .insert_task_run(running_run(task.id, agent_id, conversation_id))
            .await
            .unwrap_err();
        assert!(matches!(error, AppError::Conflict(_)));
    }

    #[tokio::test]
    async fn startup_recovery_returns_interrupted_runs_to_the_inbox() {
        let (root, store, task, agent_id, conversation_id) = fixture().await;
        store
            .set_task_status(task.id, AssistantTaskStatus::Doing)
            .await
            .unwrap();
        store
            .insert_task_run(running_run(task.id, agent_id, conversation_id))
            .await
            .unwrap();
        drop(store);

        let reopened = Store::new(root.path()).await.unwrap();
        let task = reopened.find_task(&task.seq.to_string()).await.unwrap();
        assert_eq!(task.status, AssistantTaskStatus::Open);
        let runs = reopened.list_task_runs(task.id).await.unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].status, "failed");
        assert!(runs[0]
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("interrupted"));
    }

    #[tokio::test]
    async fn failed_run_cleanup_never_reopens_a_completed_task() {
        let (_root, store, task, _, _) = fixture().await;
        store
            .set_task_status(task.id, AssistantTaskStatus::Done)
            .await
            .unwrap();
        store.reopen_task_after_failed_run(task.id).await.unwrap();
        let task = store.find_task(&task.seq.to_string()).await.unwrap();
        assert_eq!(task.status, AssistantTaskStatus::Done);
    }

    fn test_channel(conversation_id: Uuid, name: &str) -> crate::domain::channels::Channel {
        serde_json::from_value(serde_json::json!({
            "id": Uuid::new_v4(),
            "name": name,
            "group_id": Uuid::new_v4(),
            "conversation_id": conversation_id,
            "enabled": true,
            "status": "connected",
            "last_error": null,
            "created_at": "2026-12-15T00:00:00Z",
            "updated_at": "2026-12-15T00:00:00Z",
            "token": "token",
            "owner_id": "owner",
            "bot_id": "bot",
            "context_token": "context"
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn task_settings_store_selected_channels_and_preserve_omitted_fields() {
        let (_root, store, _, _, conversation_id) = fixture().await;
        let channel = store
            .insert_channel(test_channel(conversation_id, "Family group"))
            .await
            .unwrap();

        let updated = store
            .update_task_settings(UpdateTaskSettingsRequest {
                daily_digest_enabled: Some(false),
                daily_digest_time: Some("22:15".to_string()),
                reminder_channel_ids: Some(vec![channel.id, channel.id]),
            })
            .await
            .unwrap();
        assert!(!updated.daily_digest_enabled);
        assert_eq!(updated.daily_digest_time, "22:15");
        assert_eq!(updated.reminder_channel_ids, vec![channel.id]);

        let unchanged = store
            .update_task_settings(UpdateTaskSettingsRequest {
                daily_digest_enabled: None,
                daily_digest_time: None,
                reminder_channel_ids: None,
            })
            .await
            .unwrap();
        assert_eq!(unchanged, updated);

        let missing = store
            .update_task_settings(UpdateTaskSettingsRequest {
                daily_digest_enabled: None,
                daily_digest_time: None,
                reminder_channel_ids: Some(vec![Uuid::new_v4()]),
            })
            .await
            .unwrap_err();
        assert!(matches!(missing, AppError::NotFound));

        let cleared = store
            .update_task_settings(UpdateTaskSettingsRequest {
                daily_digest_enabled: None,
                daily_digest_time: None,
                reminder_channel_ids: Some(Vec::new()),
            })
            .await
            .unwrap();
        assert!(cleared.reminder_channel_ids.is_empty());
    }

    #[tokio::test]
    async fn legacy_settings_gain_empty_reminder_channels_without_losing_digest_values() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::new(root.path()).await.unwrap();
        store
            .update_task_settings(UpdateTaskSettingsRequest {
                daily_digest_enabled: Some(false),
                daily_digest_time: Some("22:15".to_string()),
                reminder_channel_ids: Some(Vec::new()),
            })
            .await
            .unwrap();
        let db_path = store.database.path().to_path_buf();
        drop(store);

        let conn = Connection::open(&db_path).unwrap();
        conn.execute(
            "ALTER TABLE assistant_task_settings DROP COLUMN reminder_channel_ids",
            [],
        )
        .unwrap();
        conn.execute(
            "DELETE FROM app_schema_migrations WHERE version = ?1",
            [TASK_REMINDER_CHANNELS_SCHEMA_VERSION],
        )
        .unwrap();
        drop(conn);

        let reopened = Store::new(root.path()).await.unwrap();
        let settings = reopened.task_settings().await.unwrap();
        assert!(!settings.daily_digest_enabled);
        assert_eq!(settings.daily_digest_time, "22:15");
        assert!(settings.reminder_channel_ids.is_empty());
        let applied = reopened
            .database
            .read(|conn| {
                Ok(conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM app_schema_migrations WHERE version = ?1)",
                    [TASK_REMINDER_CHANNELS_SCHEMA_VERSION],
                    |row| row.get::<_, bool>(0),
                )?)
            })
            .await
            .unwrap();
        assert!(applied);
    }

    #[tokio::test]
    async fn task_executor_can_be_switched_between_agent_and_group() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::new(root.path()).await.unwrap();
        let provider = store
            .create_model_provider(crate::test_support::provider_request("test", "test-model"))
            .await
            .unwrap();
        let member = store
            .create_agent(CreateAgentRequest {
                name: "Member".into(),
                description: "Group member".into(),
                model_provider_id: provider.id,
                model_id: "test-model".into(),
                avatar_icon: Some("sparkles".into()),
                avatar_color: Some("#3b82f6".into()),
            })
            .await
            .unwrap();
        let group = store
            .save_group(
                None,
                SaveGroupRequest {
                    name: "Study group".into(),
                    member_ids: vec![member.id],
                },
            )
            .await
            .unwrap();
        let new_task = |executor_agent_id, executor_group_id| NewAssistantTask {
            title: "Group executor".to_string(),
            notes: String::new(),
            due_at: None,
            remind_at: None,
            source: AssistantTaskSource::Web,
            source_conversation_id: None,
            source_channel_id: None,
            executor_agent_id,
            executor_group_id,
            default_instruction: String::new(),
        };

        let task = store
            .create_task(new_task(None, Some(group.id)))
            .await
            .unwrap();
        assert_eq!(task.executor_group_id, Some(group.id));
        assert!(task.executor_agent_id.is_none());

        let agent_task = store
            .update_task(
                task.id,
                UpdateTaskRequest {
                    title: None,
                    notes: None,
                    status: None,
                    due_at: None,
                    remind_at: None,
                    executor_agent_id: Some(Some(member.id)),
                    executor_group_id: None,
                    default_instruction: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(agent_task.executor_agent_id, Some(member.id));
        assert!(agent_task.executor_group_id.is_none());

        let group_task = store
            .update_task(
                task.id,
                UpdateTaskRequest {
                    title: None,
                    notes: None,
                    status: None,
                    due_at: None,
                    remind_at: None,
                    executor_agent_id: None,
                    executor_group_id: Some(Some(group.id)),
                    default_instruction: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(group_task.executor_group_id, Some(group.id));
        assert!(group_task.executor_agent_id.is_none());

        let conversation = store
            .create_group_conversation(group.id, CreateConversationRequest { title: None })
            .await
            .unwrap();
        store
            .insert_task_run(AssistantTaskRun {
                id: Uuid::new_v4(),
                task_id: task.id,
                agent_id: group.coordinator_agent_id,
                group_id: Some(group.id),
                conversation_id: conversation.id,
                status: "running".to_string(),
                instruction: "coordinate".to_string(),
                output_preview: None,
                notify_channel_id: None,
                started_at: Utc::now(),
                finished_at: None,
                error: None,
            })
            .await
            .unwrap();
        let runs = store.list_task_runs(task.id).await.unwrap();
        assert_eq!(runs[0].group_id, Some(group.id));

        let cleared = store
            .update_task(
                task.id,
                UpdateTaskRequest {
                    title: None,
                    notes: None,
                    status: None,
                    due_at: None,
                    remind_at: None,
                    executor_agent_id: Some(None),
                    executor_group_id: Some(None),
                    default_instruction: None,
                },
            )
            .await
            .unwrap();
        assert!(cleared.executor_agent_id.is_none());
        assert!(cleared.executor_group_id.is_none());

        let invalid = store
            .create_task(new_task(Some(member.id), Some(group.id)))
            .await;
        assert!(matches!(invalid, Err(AppError::BadRequest(_))));
    }

    #[tokio::test]
    async fn task_group_executor_migration_adds_columns_and_marks_version() {
        let (_root, store, _task, _, _) = fixture().await;
        let columns = store
            .database
            .read(|conn| {
                let task_has_column = conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM pragma_table_info('assistant_tasks') WHERE name = 'executor_group_id')",
                    [],
                    |row| row.get::<_, bool>(0),
                )?;
                let run_has_column = conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM pragma_table_info('assistant_task_runs') WHERE name = 'group_id')",
                    [],
                    |row| row.get::<_, bool>(0),
                )?;
                Ok((task_has_column, run_has_column))
            })
            .await
            .unwrap();
        assert_eq!(columns, (true, true));
        let applied = store
            .database
            .read(|conn| {
                Ok(conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM app_schema_migrations WHERE version = ?1)",
                    [TASK_GROUP_EXECUTOR_SCHEMA_VERSION],
                    |row| row.get::<_, bool>(0),
                )?)
            })
            .await
            .unwrap();
        assert!(applied);
    }
    #[test]
    fn task_sequence_migration_backfills_legacy_tasks_with_unique_sequences() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE app_schema_migrations (
                version INTEGER PRIMARY KEY NOT NULL,
                name TEXT NOT NULL,
                applied_at TEXT NOT NULL
            );
            CREATE TABLE assistant_tasks (
                id TEXT PRIMARY KEY NOT NULL,
                public_id TEXT NOT NULL UNIQUE,
                title TEXT NOT NULL,
                notes TEXT NOT NULL DEFAULT '',
                status TEXT NOT NULL DEFAULT 'open',
                source TEXT NOT NULL DEFAULT 'web',
                source_conversation_id TEXT,
                source_channel_id TEXT,
                due_at TEXT,
                remind_at TEXT,
                reminder_queued_at TEXT,
                executor_agent_id TEXT,
                executor_group_id TEXT,
                default_instruction TEXT NOT NULL DEFAULT '',
                completed_at TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            INSERT INTO assistant_tasks (id, public_id, title, created_at, updated_at) VALUES
                ('task-c', 'cccccc', 'Third', '2026-12-17T00:00:00Z', '2026-12-17T00:00:00Z'),
                ('task-a', 'aaaaaa', 'First', '2026-12-15T00:00:00Z', '2026-12-15T00:00:00Z'),
                ('task-b', 'bbbbbb', 'Second', '2026-12-15T00:00:00Z', '2026-12-15T00:00:00Z');",
        )
        .unwrap();

        migrate_sequence(&mut conn).unwrap();

        let mut stmt = conn
            .prepare("SELECT id, seq FROM assistant_tasks ORDER BY seq")
            .unwrap();
        let rows: Vec<(String, i64)> = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(
            rows,
            vec![
                ("task-a".to_string(), 1),
                ("task-b".to_string(), 2),
                ("task-c".to_string(), 3),
            ]
        );
        let next_seq: i64 = conn
            .query_row("SELECT next_seq FROM assistant_task_sequence WHERE id = 1", [], |row| row.get(0))
            .unwrap();
        assert_eq!(next_seq, 4);
        let has_public_id: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('assistant_tasks') WHERE name = 'public_id')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!has_public_id);
        let applied: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM app_schema_migrations WHERE version = ?1)",
                [TASK_SEQUENCE_SCHEMA_VERSION],
                |row| row.get(0),
            )
            .unwrap();
        assert!(applied);
    }
}
