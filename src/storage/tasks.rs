use chrono::{DateTime, Duration, Local, Utc};
use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value};
use uuid::Uuid;

use super::{store::Store, task_schedules as plans};
use crate::{
    domain::{
        AssistantTask, AssistantTaskRun, AssistantTaskSource, AssistantTaskStatus,
        AssistantTaskSummary, AssistantTaskView, NewAssistantTask, UpdateTaskRequest,
        scheduling::ExecutionPage,
        tasks::{TaskKind, TaskRunSummary},
    },
    error::{AppError, AppResult},
};

pub(super) const TASKS_SCHEMA_VERSION: i64 = 40;
pub(super) const TASK_REMINDER_CHANNELS_SCHEMA_VERSION: i64 = 43;
pub(super) const TASK_GROUP_EXECUTOR_SCHEMA_VERSION: i64 = 44;
pub(super) const TASK_SEQUENCE_SCHEMA_VERSION: i64 = 45;
pub(super) const TASK_STATUS_SCHEMA_VERSION: i64 = 46;
const TASK_CREATION_SCHEMA_VERSION: i64 = 50;
const RETIRE_DIGEST_SCHEMA_VERSION: i64 = 52;

pub(super) fn migrate_kinds(conn: &mut Connection) -> AppResult<()> {
    let tx = conn.transaction()?;
    if tx.execute(
        "INSERT OR IGNORE INTO app_schema_migrations(version,name,applied_at)
        VALUES(53,'task_kinds_v53',?1)",
        [Utc::now().to_rfc3339()],
    )? == 0
    {
        return Ok(());
    }
    tx.execute_batch(
        "ALTER TABLE assistant_tasks ADD COLUMN kind TEXT NOT NULL DEFAULT 'todo'
            CHECK(kind IN ('todo','manual','scheduled'));
         ALTER TABLE assistant_tasks ADD COLUMN execution_conversation_id TEXT
            REFERENCES conversations(id) ON DELETE SET NULL;
         UPDATE assistant_tasks SET kind=CASE
            WHEN EXISTS(SELECT 1 FROM assistant_task_schedules WHERE task_id=assistant_tasks.id) THEN 'scheduled'
            WHEN executor_agent_id IS NOT NULL OR executor_group_id IS NOT NULL THEN 'manual'
            ELSE 'todo' END;
         UPDATE assistant_tasks SET status='open',completed_at=NULL WHERE kind='manual';
         UPDATE assistant_tasks SET status='done',completed_at=COALESCE(completed_at,updated_at)
           WHERE id IN (SELECT task_id FROM assistant_task_schedules WHERE next_at IS NULL
             AND fired_at IS NOT NULL AND json_extract(config,'$.rule.kind')='once');
         UPDATE assistant_task_schedules SET config=json_set(config,'$.enabled',json('false'))
           WHERE task_id IN (SELECT id FROM assistant_tasks WHERE status='done');
         CREATE INDEX idx_task_kinds ON assistant_tasks(kind,created_at DESC,seq DESC);
         CREATE TRIGGER task_kind_import AFTER INSERT ON assistant_task_schedules BEGIN
            UPDATE assistant_tasks SET kind='scheduled' WHERE id=NEW.task_id AND kind!='scheduled';
         END;"
    )?;
    tx.commit()?;
    Ok(())
}

pub(super) fn migrate_manual_notifications(conn: &mut Connection) -> AppResult<()> {
    let tx = conn.transaction()?;
    if tx.execute(
        "INSERT OR IGNORE INTO app_schema_migrations(version,name,applied_at)
         VALUES(54,'manual_task_notifications_v54',?1)",
        [Utc::now().to_rfc3339()],
    )? != 0
    {
        tx.execute_batch(
            "ALTER TABLE assistant_tasks ADD COLUMN notify_channel_id TEXT
             REFERENCES channels(id) ON DELETE SET NULL;",
        )?;
    }
    tx.commit()?;
    Ok(())
}

const HAS_RUNS: &str = "EXISTS (SELECT 1 FROM assistant_task_runs r WHERE r.task_id=assistant_tasks.id)";
const ACTIVE: &str = "kind='scheduled' AND status='open' AND EXISTS(
    SELECT 1 FROM assistant_task_schedules s WHERE s.task_id=assistant_tasks.id AND json_extract(s.config,'$.enabled')=1)";

fn task_kind(requested: Option<TaskKind>, scheduled: bool, executor: bool) -> AppResult<TaskKind> {
    let kind = if scheduled {
        TaskKind::Scheduled
    } else if executor {
        TaskKind::Manual
    } else {
        TaskKind::Todo
    };
    if scheduled && !executor {
        return Err(AppError::BadRequest(
            "select an executor before scheduling a task".into(),
        ));
    }
    if requested.is_some_and(|v| v != kind) {
        return Err(AppError::BadRequest(
            "task type does not match its executor and schedule".into(),
        ));
    }
    Ok(kind)
}

const TASK_COLUMNS: &str = "id, kind, execution_conversation_id, notify_channel_id, seq, title, notes, status, source, source_conversation_id, source_channel_id, executor_agent_id, executor_group_id, default_instruction, completed_at, created_at, updated_at,
    (SELECT config FROM assistant_task_schedules WHERE task_id = assistant_tasks.id) AS schedule,
    (SELECT next_at FROM assistant_task_schedules WHERE task_id = assistant_tasks.id) AS next_at";

const RUN_COLUMNS: &str = "id, task_id, agent_id, group_id, conversation_id, status, instruction, output_preview, notify_channel_id, started_at, finished_at, error, trigger_type";

// Keep old nullable values for existing databases, but retire the indexes
// and prevent already queued reminders from being sent after the upgrade.
pub(super) fn retire_task_reminders(conn: &mut Connection) -> AppResult<()> {
    if conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM app_schema_migrations WHERE version=?1)",
        [TASK_CREATION_SCHEMA_VERSION],
        |row| row.get::<_, bool>(0),
    )? {
        return Ok(());
    }
    let tx = conn.transaction()?;
    tx.execute_batch(
        "DROP INDEX IF EXISTS idx_assistant_tasks_status_due;
         DROP INDEX IF EXISTS idx_assistant_tasks_reminders;
         CREATE INDEX IF NOT EXISTS idx_assistant_tasks_created ON assistant_tasks(created_at DESC, seq DESC);
         UPDATE channel_outbox SET status='cancelled'
         WHERE id GLOB 'task-reminder:*' AND status IN ('pending','failed');",
    )?;
    tx.execute(
        "INSERT INTO app_schema_migrations(version,name,applied_at) VALUES(?1,'task_creation_v50',?2)",
        params![TASK_CREATION_SCHEMA_VERSION, Utc::now().to_rfc3339()],
    )?;
    tx.commit()?;
    Ok(())
}

// Cancel only unsent digests. Execution results use a separate outbox key.
pub(super) fn retire_daily_digest(conn: &mut Connection) -> AppResult<()> {
    let tx = conn.transaction()?;
    let applied = tx.execute(
        "INSERT OR IGNORE INTO app_schema_migrations(version,name,applied_at)
         VALUES(?1,'retire_daily_digest_v52',?2)",
        params![RETIRE_DIGEST_SCHEMA_VERSION, Utc::now().to_rfc3339()],
    )?;
    if applied != 0 {
        tx.execute(
            "UPDATE channel_outbox SET status='cancelled'
             WHERE id GLOB 'task-digest:*' AND status IN ('pending','failed')",
            [],
        )?;
    }
    tx.commit()?;
    Ok(())
}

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
            status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'done')),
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
        let mut stmt =
            tx.prepare("SELECT id FROM assistant_tasks WHERE seq IS NULL ORDER BY created_at, id")?;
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
}

pub(super) fn migrate_status(conn: &mut Connection) -> AppResult<()> {
    let applied = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM app_schema_migrations WHERE version = ?1)",
        [TASK_STATUS_SCHEMA_VERSION],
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
        // Rebuild once for both legacy public_id removal and the two-state CHECK.
        // Keep task UUIDs and disable cascades so execution history survives.
        tx.execute_batch(
            "
            CREATE TABLE assistant_tasks_new (
                id TEXT PRIMARY KEY NOT NULL, seq INTEGER NOT NULL UNIQUE,
                title TEXT NOT NULL, notes TEXT NOT NULL DEFAULT '',
                status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open','done')),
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
            INSERT INTO assistant_tasks_new (
                id, seq, title, notes, status, source, source_conversation_id, source_channel_id,
                due_at, remind_at, reminder_queued_at, executor_agent_id, executor_group_id,
                default_instruction, completed_at, created_at, updated_at
            )
              SELECT id, seq, title, notes, CASE status WHEN 'doing' THEN 'open' ELSE status END,
                     source, source_conversation_id, source_channel_id, due_at, remind_at,
                     reminder_queued_at, executor_agent_id, executor_group_id, default_instruction,
                     completed_at, created_at, updated_at
              FROM assistant_tasks;
            DROP TABLE assistant_tasks;
            ALTER TABLE assistant_tasks_new RENAME TO assistant_tasks;
            CREATE INDEX IF NOT EXISTS idx_assistant_tasks_status_due ON assistant_tasks(status,due_at,created_at);
            CREATE INDEX IF NOT EXISTS idx_assistant_tasks_reminders ON assistant_tasks(status,remind_at,reminder_queued_at);
            CREATE INDEX IF NOT EXISTS idx_assistant_tasks_completed ON assistant_tasks(completed_at DESC);
            CREATE INDEX IF NOT EXISTS idx_assistant_tasks_executor_group ON assistant_tasks(executor_group_id);
            ",
        )?;

        tx.execute(
            "INSERT INTO app_schema_migrations(version,name,applied_at) VALUES(?1,?2,?3)",
            params![
                TASK_STATUS_SCHEMA_VERSION,
                "assistant_tasks_status_v46",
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
        kind: match row.get::<_, String>("kind")?.as_str() {
            "todo" => TaskKind::Todo,
            "manual" => TaskKind::Manual,
            "scheduled" => TaskKind::Scheduled,
            _ => return Err(rusqlite::Error::InvalidQuery),
        },
        execution_conversation_id: parse_optional_uuid(row.get("execution_conversation_id")?)?,
        notify_channel_id: parse_optional_uuid(row.get("notify_channel_id")?)?,
        last_run: None,
        id: Uuid::parse_str(&id).map_err(|_| rusqlite::Error::InvalidQuery)?,
        seq: row.get("seq")?,
        schedule: plans::from_row(row)?,
        title: row.get("title")?,
        notes: row.get("notes")?,
        status: AssistantTaskStatus::parse(&status).ok_or(rusqlite::Error::InvalidQuery)?,
        source: AssistantTaskSource::parse(&source).ok_or(rusqlite::Error::InvalidQuery)?,
        source_conversation_id: parse_optional_uuid(row.get("source_conversation_id")?)?,
        source_channel_id: parse_optional_uuid(row.get("source_channel_id")?)?,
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
        trigger_type: row.get("trigger_type")?,
        output_preview: row.get("output_preview")?,
        notify_channel_id: parse_optional_uuid(row.get("notify_channel_id")?)?,
        started_at: parse_datetime(&row.get::<_, String>("started_at")?, "started_at")?,
        finished_at: parse_optional_datetime(row.get("finished_at")?, "finished_at")?,
        error: row.get("error")?,
    })
}

pub(super) fn get_task_conn(conn: &Connection, task_id: Uuid) -> AppResult<AssistantTask> {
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

/// Record interrupted runs and retire their consumed one-shot timers together.
pub(crate) fn recover_interrupted_task_runs_conn(conn: &mut Connection) -> AppResult<()> {
    let tx = conn.transaction()?;
    let interrupted = tx
        .prepare(
            "UPDATE assistant_task_runs
         SET status = 'failed', finished_at = ?1,
             error = COALESCE(error, 'interrupted by previous process shutdown')
         WHERE status = 'running' AND finished_at IS NULL RETURNING id,trigger_type",
        )?
        .query_map([Utc::now().to_rfc3339()], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, trigger) in interrupted {
        if trigger == "scheduled" {
            plans::finish(
                &tx,
                Uuid::parse_str(&id)
                    .map_err(|_| AppError::Database("invalid task run id".into()))?,
            )?;
        }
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
        self.create_task_with_schedule(task, None, None, None, None).await
    }

    pub async fn create_task_with_schedule(
        &self,
        task: NewAssistantTask,
        schedule: Option<crate::domain::tasks::TaskSchedule>,
        requested: Option<TaskKind>,
        conversation: Option<Uuid>,
        notify_channel_id: Option<Uuid>,
    ) -> AppResult<AssistantTask> {
        let kind = task_kind(
            requested,
            schedule.is_some(),
            task.executor_agent_id.is_some() || task.executor_group_id.is_some(),
        )?;
        if conversation.is_some() && kind != TaskKind::Manual {
            return Err(AppError::BadRequest(
                "execution_conversation_id requires a manual task".into(),
            ));
        }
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
                if let Some(channel) = notify_channel_id {
                    if kind != TaskKind::Manual {
                        return Err(AppError::BadRequest("notify_channel_id requires a manual task".into()));
                    }
                    super::channels::notification_channel(&tx, channel)?;
                }
                let seq: i64 = tx.query_row("UPDATE assistant_task_sequence SET next_seq = next_seq + 1 RETURNING next_seq - 1", [], |row| row.get(0))?;
                tx.execute(
                    "INSERT INTO assistant_tasks (
                        id, seq, title, notes, status, source,
                        source_conversation_id, source_channel_id, executor_agent_id, executor_group_id,
                        default_instruction, completed_at, created_at, updated_at, kind, execution_conversation_id, notify_channel_id
                     ) VALUES (?1, ?2, ?3, ?4, 'open', ?5, ?6, ?7, ?8, ?9, ?10, NULL, ?11, ?11, ?12, ?13, ?14)",
                    params![
                        id.to_string(), seq,
                        title,
                        notes,
                        source,
                        source_conversation_id,
                        source_channel_id,
                        executor_agent_id,
                        executor_group_id,
                        default_instruction,
                        now.to_rfc3339(), kind.as_str(), conversation.map(|v| v.to_string()),
                        notify_channel_id.map(|v| v.to_string()),
                    ],
                )?;
                if let Some(cid) = conversation {
                    plans::validate_conversation(&tx, &get_task_conn(&tx, id)?, cid)?;
                }
                if let Some(schedule) = schedule {
                    let enabled = schedule.enabled;
                    plans::save(&tx, &get_task_conn(&tx, id)?, Some(schedule), Some(enabled))?;
                }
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
        self.list_filtered_tasks(view, search, limit, offset, false)
            .await
    }

    pub async fn list_filtered_tasks(
        &self,
        view: AssistantTaskView,
        search: Option<String>,
        limit: usize,
        offset: usize,
        automatic: bool,
    ) -> AppResult<Vec<AssistantTask>> {
        let (start, end) = local_day_bounds(Utc::now());
        self.database
            .call(move |conn| {
                let mut clauses: Vec<String> = Vec::new();
                let mut values: Vec<Value> = Vec::new();
                let view = if automatic { AssistantTaskView::Automatic } else { view };
                match view {
                    AssistantTaskView::Manual | AssistantTaskView::ManualWithRuns | AssistantTaskView::ManualWithoutRuns => {
                        clauses.push("kind='manual'".into());
                        if view != AssistantTaskView::Manual {
                            let negate = if view == AssistantTaskView::ManualWithoutRuns { "NOT " } else { "" };
                            clauses.push(format!("{negate}{HAS_RUNS}"));
                        }
                    }
                    AssistantTaskView::Scheduled => clauses.push("kind='scheduled'".into()),
                    AssistantTaskView::Automatic => clauses.push(ACTIVE.into()),
                    AssistantTaskView::Paused => clauses.push(format!("kind='scheduled' AND status='open' AND NOT ({ACTIVE})")),
                    AssistantTaskView::Ended => clauses.push("kind='scheduled' AND status='done'".into()),
                    AssistantTaskView::Todo => clauses.push("kind='todo'".into()),
                    AssistantTaskView::Inbox => clauses.push("kind='todo' AND status='open'".into()),
                    AssistantTaskView::Today => {
                        clauses.push(
                            "(status != 'done' AND ((created_at >= ? AND created_at < ?)
                              OR EXISTS(SELECT 1 FROM assistant_task_schedules s WHERE s.task_id=assistant_tasks.id
                              AND json_extract(s.config,'$.enabled')=1 AND s.next_at>=? AND s.next_at<?)))"
                                .to_string(),
                        );
                        values.push(Value::Text(start.to_rfc3339()));
                        values.push(Value::Text(end.to_rfc3339()));
                        values.push(Value::Text(start.to_rfc3339()));
                        values.push(Value::Text(end.to_rfc3339()));
                    }
                    AssistantTaskView::Done => clauses.push("kind='todo' AND status='done'".into()),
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
                    _ => "created_at DESC, seq DESC",
                };
                values.push(Value::Integer(limit.clamp(1, 500) as i64));
                values.push(Value::Integer(offset as i64));
                let sql = format!(
                    "SELECT {TASK_COLUMNS},
                     (SELECT json_object('status',r.status,'started_at',r.started_at) FROM assistant_task_runs r
                      WHERE r.task_id=assistant_tasks.id ORDER BY r.started_at DESC LIMIT 1) AS last_run
                     FROM assistant_tasks{where_sql} ORDER BY {order} LIMIT ? OFFSET ?"
                );
                let mut statement = conn.prepare(&sql)?;
                let rows = statement.query_map(params_from_iter(values.iter()), |row| {
                    let mut task = task_from_row(row)?;
                    task.last_run = row.get::<_,Option<String>>("last_run")?
                        .map(|raw| serde_json::from_str::<TaskRunSummary>(&raw).map_err(|_| rusqlite::Error::InvalidQuery))
                        .transpose()?;
                    Ok(task)
                })?;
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

    // Only the run insert consumes a timer. A busy context can defer its
    // occurrence without making another copy or losing its original due time.
    pub(crate) async fn due_task_runs(&self, now: DateTime<Utc>) -> AppResult<Vec<AssistantTask>> {
        self.database.read(move |conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {TASK_COLUMNS} FROM assistant_tasks
                 WHERE kind='scheduled' AND status='open' AND (executor_agent_id IS NOT NULL OR executor_group_id IS NOT NULL)
                 AND id IN (SELECT task_id FROM assistant_task_schedules
                     WHERE cron_id IS NULL AND heartbeat_id IS NULL
                     AND json_extract(config,'$.enabled')=1 AND next_at<=?1)
                 AND NOT EXISTS(SELECT 1 FROM assistant_task_runs r
                     WHERE r.task_id=assistant_tasks.id AND r.status='running')
                 ORDER BY next_at"
            ))?;
            let rows = stmt.query_map([now.to_rfc3339()], task_from_row)?;
            rows.map(|row| row.map_err(AppError::from)).collect()
        }).await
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
                let tx = conn.transaction()?;
                let conn = &tx;
                let existing = get_task_conn(conn, task_id)?;
                let (executor_agent_id, executor_group_id) =
                    match (request.executor_agent_id, request.executor_group_id) {
                        (Some(Some(agent_id)), _) => (Some(agent_id), None),
                        (_, Some(Some(group_id))) => (None, Some(group_id)),
                        (agent_patch, group_patch) => (
                            agent_patch.unwrap_or(existing.executor_agent_id),
                            group_patch.unwrap_or(existing.executor_group_id),
                        ),
                    };
                let explicit_plan = matches!(request.schedule, Some(Some(_)));
                let changes_kind = request.schedule.is_some() || request.executor_agent_id.is_some()
                    || request.executor_group_id.is_some() || request.kind.is_some();
                let enabled = request.schedule_enabled.or_else(|| request.schedule.as_ref().and_then(|plan| plan.as_ref()?.enabled));
                let mut plan = match request.schedule {
                    Some(input) => input.map(|s| s.into_plan()),
                    None => existing.schedule.clone(),
                };
                let mut executor = (executor_agent_id, executor_group_id);
                if request.kind == Some(TaskKind::Todo) {
                    if matches!(request.executor_agent_id, Some(Some(_))) || matches!(request.executor_group_id, Some(Some(_))) {
                        return Err(AppError::BadRequest("to-dos cannot have an executor".into()));
                    }
                    executor = (None, None);
                }
                if matches!(request.kind, Some(TaskKind::Manual | TaskKind::Todo)) && !explicit_plan {
                    plan = None;
                }
                let (executor_agent_id, executor_group_id) = executor;
                let kind = if changes_kind {
                    task_kind(request.kind, plan.is_some(), executor_agent_id.is_some() || executor_group_id.is_some())?
                } else {
                    existing.kind
                };
                let converting = kind != existing.kind;
                if converting && conn.query_row("SELECT EXISTS(SELECT 1 FROM assistant_task_runs WHERE task_id=?1 AND status='running')",
                    [task_id.to_string()], |row|row.get::<_,bool>(0))? {
                    return Err(AppError::Conflict("task is running".into()));
                }
                if request.complete_occurrence || (request.status.is_some() && kind != TaskKind::Todo) {
                    return Err(AppError::BadRequest("only to-dos can be checked off".into()));
                }
                if !converting && existing.kind == TaskKind::Scheduled && existing.status == AssistantTaskStatus::Done
                    && plan.as_ref().map(|p| &p.rule) != existing.schedule.as_ref().map(|p| &p.rule) {
                    return Err(AppError::BadRequest("convert an ended task before assigning a new rule".into()));
                }
                let status = request.status.unwrap_or(if converting { AssistantTaskStatus::Open } else { existing.status });
                if enabled.is_some() && (kind != TaskKind::Scheduled || (status == AssistantTaskStatus::Done && enabled == Some(true))) {
                    return Err(AppError::BadRequest("only an unfinished schedule can be paused or resumed".into()));
                }
                let completed_at = match status {
                    AssistantTaskStatus::Done => Some(existing.completed_at.unwrap_or_else(Utc::now)),
                    AssistantTaskStatus::Open => None,
                };
                let conversation = request.execution_conversation_id.unwrap_or_else(|| {
                    if kind == TaskKind::Manual && executor == (existing.executor_agent_id, existing.executor_group_id) {
                        existing.execution_conversation_id.or_else(|| existing.schedule.as_ref().and_then(|s| s.conversation_id))
                    } else { None }
                });
                if conversation.is_some() && kind != TaskKind::Manual {
                    return Err(AppError::BadRequest("execution_conversation_id requires a manual task".into()));
                }
                let notify_channel_id = request.notify_channel_id.unwrap_or_else(|| {
                    if kind == TaskKind::Manual {
                        existing.notify_channel_id.or_else(|| existing.schedule.as_ref().and_then(|s| s.notify_channel_id))
                    } else {
                        None
                    }
                });
                if let Some(channel) = notify_channel_id {
                    if kind != TaskKind::Manual {
                        return Err(AppError::BadRequest("notify_channel_id requires a manual task".into()));
                    }
                    if Some(channel) != existing.notify_channel_id {
                        super::channels::notification_channel(conn, channel)?;
                    }
                }
                conn.execute(
                    "UPDATE assistant_tasks SET
                        title = ?2, notes = ?3, status = ?4,
                        executor_agent_id = ?5, executor_group_id = ?6, default_instruction = ?7,
                        completed_at = ?8, updated_at = ?9, kind=?10, execution_conversation_id=?11, notify_channel_id=?12
                     WHERE id = ?1",
                    params![
                        task_id.to_string(),
                        title.unwrap_or(existing.title),
                        notes.unwrap_or(existing.notes),
                        status.as_str(),
                        executor_agent_id.map(|value| value.to_string()),
                        executor_group_id.map(|value| value.to_string()),
                        default_instruction.unwrap_or(existing.default_instruction),
                        completed_at.map(|value| value.to_rfc3339()),
                        Utc::now().to_rfc3339(), kind.as_str(), conversation.map(|v|v.to_string()),
                        notify_channel_id.map(|v| v.to_string()),
                    ],
                )?;
                let updated = get_task_conn(conn, task_id)?;
                if let Some(cid) = conversation {
                    plans::validate_conversation(conn, &updated, cid)?;
                }
                if plan.is_some() || updated.schedule.is_some() {
                    plans::save(conn, &updated, plan, enabled)?;
                }
                let result = get_task_conn(conn, task_id)?;
                tx.commit()?;
                Ok(result)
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
                schedule: None,
                title: None,
                notes: None,
                status: Some(status),
                executor_agent_id: None,
                executor_group_id: None,
                default_instruction: None,
                ..Default::default()
            },
        )
        .await
    }

    pub async fn delete_task(&self, task_id: Uuid) -> AppResult<()> {
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                plans::remove(&tx, task_id)?;
                let changed = tx.execute(
                    "DELETE FROM assistant_tasks WHERE id = ?1",
                    [task_id.to_string()],
                )?;
                if changed == 0 {
                    return Err(AppError::NotFound);
                }
                tx.commit()?;
                Ok(())
            })
            .await
    }

    pub async fn task_summary(&self) -> AppResult<AssistantTaskSummary> {
        let (start, end) = local_day_bounds(Utc::now());
        self.database
            .call(move |conn| {
                let sql = format!(
                    "SELECT COUNT(*) AS total,
                        (SELECT COUNT(*) FROM quick_notes) AS quick_notes,
                        COUNT(*) FILTER (WHERE kind='manual') AS manual,
                        COUNT(*) FILTER (WHERE kind='manual' AND {HAS_RUNS}) AS manual_with_runs,
                        COUNT(*) FILTER (WHERE kind='scheduled') AS scheduled,
                        COUNT(*) FILTER (WHERE {ACTIVE}) AS automatic,
                        COUNT(*) FILTER (WHERE kind='scheduled' AND status='done') AS ended,
                        COUNT(*) FILTER (WHERE kind='todo') AS todo,
                        COUNT(*) FILTER (WHERE kind='todo' AND status='done') AS done,
                        COUNT(*) FILTER (WHERE status!='done' AND (
                            (created_at>=?1 AND created_at<?2)
                            OR EXISTS(SELECT 1 FROM assistant_task_schedules s WHERE s.task_id=assistant_tasks.id
                                AND json_extract(s.config,'$.enabled')=1 AND s.next_at>=?1 AND s.next_at<?2)
                        )) AS today,
                        COUNT(*) FILTER (WHERE created_at>=?1 AND created_at<?2) AS added_today,
                        COUNT(*) FILTER (WHERE kind='todo' AND status='done'
                            AND completed_at>=?1 AND completed_at<?2) AS completed_today
                     FROM assistant_tasks"
                );
                let summary = conn.query_row(&sql, params![start.to_rfc3339(), end.to_rfc3339()], |row| {
                    let manual = row.get("manual")?;
                    let manual_with_runs = row.get("manual_with_runs")?;
                    let scheduled = row.get("scheduled")?;
                    let automatic = row.get("automatic")?;
                    let ended = row.get("ended")?;
                    let todo = row.get("todo")?;
                    let done = row.get("done")?;
                    Ok(AssistantTaskSummary {
                        quick_notes: row.get("quick_notes")?,
                        manual,
                        manual_with_runs,
                        manual_without_runs: manual - manual_with_runs,
                        scheduled,
                        automatic,
                        paused: scheduled - automatic - ended,
                        ended,
                        todo,
                        open: todo - done,
                        done,
                        total: row.get("total")?,
                        today: row.get("today")?,
                        added_today: row.get("added_today")?,
                        completed_today: row.get("completed_today")?,
                    })
                })?;
                Ok(summary)
            })
            .await
    }

    pub async fn list_task_runs(&self, task_id: Uuid) -> AppResult<Vec<AssistantTaskRun>> {
        self.task_runs_page(task_id, ExecutionPage::default()).await
    }

    pub async fn task_runs_page(
        &self,
        task_id: Uuid,
        page: ExecutionPage,
    ) -> AppResult<Vec<AssistantTaskRun>> {
        self.database
            .call(move |conn| {
                let mut statement = conn.prepare(&format!(
                    "SELECT {RUN_COLUMNS} FROM assistant_task_runs
                     WHERE task_id = ?1 AND (?2 IS NULL OR (started_at, id) < (
                         SELECT started_at, id FROM assistant_task_runs WHERE task_id = ?1 AND id = ?2
                     ))
                     ORDER BY started_at DESC, id DESC LIMIT ?3"
                ))?;
                let rows = statement.query_map(
                    params![task_id.to_string(), page.before.map(|id| id.to_string()), page.bounded_limit(100)],
                    run_from_row,
                )?;
                rows.map(|row| row.map_err(AppError::from)).collect()
            })
            .await
    }

    #[cfg(test)]
    pub async fn insert_task_run(&self, run: AssistantTaskRun) -> AppResult<AssistantTaskRun> {
        self.insert_task_run_checked(run, None).await
    }

    pub(crate) async fn insert_task_run_checked(
        &self,
        run: AssistantTaskRun,
        snapshot: Option<AssistantTask>,
    ) -> AppResult<AssistantTaskRun> {
        let stored = run.clone();
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                if let Some(snapshot) = snapshot {
                    if stored.trigger_type == "scheduled" {
                        plans::claim(&tx, &snapshot)?;
                    } else if get_task_conn(&tx, stored.task_id)? != snapshot {
                        return Err(AppError::Conflict("task changed before execution".into()));
                    }
                }
                let already_running = tx.query_row(
                    "SELECT EXISTS(
                        SELECT 1 FROM assistant_task_runs
                        WHERE task_id = ?1 AND status = 'running' AND finished_at IS NULL
                        UNION ALL SELECT 1 FROM scheduled_tasks WHERE id=?1 AND active_execution_id IS NOT NULL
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
                        output_preview, notify_channel_id, started_at, finished_at, error, trigger_type
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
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
                        stored.trigger_type,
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
                let tx=conn.transaction()?;
                let changed=tx.execute(
                    "UPDATE assistant_task_runs SET status = ?2, error = ?3, output_preview = ?4, finished_at = ?5 WHERE id = ?1 AND status='running'",
                    params![
                        run_id.to_string(),
                        status,
                        error,
                        output_preview,
                        Utc::now().to_rfc3339(),
                    ],
                )?;
                if changed>0 {plans::finish(&tx,run_id)?;}
                tx.commit()?;
                Ok(())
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
            trigger_type: "manual".into(),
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

    #[tokio::test]
    async fn run_pages_continue_past_the_default_limit_even_for_tied_timestamps() {
        let (_root, store, task, agent, cid) = fixture().await;
        let mut run = running_run(task.id, agent, cid);
        run.status = "completed".into();
        run.finished_at = Some(run.started_at);
        for i in 1..=103 {
            run.id = Uuid::from_u128(i);
            store.insert_task_run(run.clone()).await.unwrap();
        }
        let first = store.list_task_runs(task.id).await.unwrap();
        assert_eq!(first.len(), 100);
        let before = first.last().map(|r| r.id);
        run.id = Uuid::new_v4();
        run.started_at += Duration::seconds(1);
        run.finished_at = Some(run.started_at);
        store.insert_task_run(run).await.unwrap();
        let page = store
            .task_runs_page(task.id, ExecutionPage { before, limit: Some(2) })
            .await
            .unwrap();
        assert_eq!(page.iter().map(|r| r.id.as_u128()).collect::<Vec<_>>(), [3, 2]);
    }

    #[tokio::test]
    async fn migration_classifies_legacy_rows_once_and_preserves_history() {
        let (_root, store, task, agent, cid) = fixture().await;
        let run = running_run(task.id, agent, cid);
        store.insert_task_run(run.clone()).await.unwrap();
        store
            .finish_task_run(run.id, "completed", None, None)
            .await
            .unwrap();
        store.database.call(move |conn| {
            conn.execute_batch("DROP TRIGGER task_kind_import;
                DROP INDEX idx_task_kinds;
                ALTER TABLE assistant_tasks DROP COLUMN kind;
                ALTER TABLE assistant_tasks DROP COLUMN execution_conversation_id;
                DELETE FROM app_schema_migrations WHERE version=53;")?;
            conn.execute("UPDATE assistant_tasks SET executor_agent_id=?1", [agent.to_string()])?;
            let seq = task.seq;
            for (offset, title) in [(1, "Done"), (2,"Expired")] {
                let id = Uuid::new_v4().to_string();
                conn.execute("INSERT INTO assistant_tasks(id,seq,title,status,created_at,updated_at,completed_at)
                    VALUES(?1,?2,?3,'done',?4,?4,?4)",params![id,seq+offset,title,Utc::now().to_rfc3339()])?;
                if offset == 2 {
                    let plan=serde_json::json!({"rule":{"kind":"once","at":"2025-01-01T00:00:00Z"},"enabled":false});
                    conn.execute("INSERT INTO assistant_task_schedules(task_id,config) VALUES(?1,?2)", params![id,plan.to_string()])?;
                }
            }
            migrate_kinds(conn)?;
            migrate_kinds(conn)?;
            Ok(())
        }).await.unwrap();
        let counts = store.task_summary().await.unwrap();
        assert_eq!(
            (counts.manual, counts.scheduled, counts.todo, counts.done),
            (1, 1, 1, 1)
        );
        let rows = store
            .list_tasks(AssistantTaskView::Manual, None, 1, 0)
            .await
            .unwrap();
        assert_eq!(rows[0].id, task.id);
        assert_eq!(rows[0].last_run.as_ref().unwrap().status, "completed");
        assert_eq!((counts.manual_with_runs, counts.manual_without_runs), (1, 0));
        assert_eq!((counts.automatic, counts.paused, counts.ended), (0, 0, 1));
        assert_eq!(store.list_task_runs(task.id).await.unwrap()[0].id, run.id);
        assert_eq!(
            store
                .list_tasks(AssistantTaskView::Ended, None, 1, 0)
                .await
                .unwrap()[0]
                .title,
            "Expired"
        );
    }

    #[tokio::test]
    async fn old_plans_enable_once_and_skip_missed_occurrences() {
        let (_root, store, task, agent, _) = fixture().await;
        let now = Utc::now();
        let future = now + Duration::hours(1);
        let past = now - Duration::minutes(25);
        let id = task.id;
        store.database.call(move |conn| {
            conn.execute("UPDATE assistant_tasks SET executor_agent_id=?1", [agent.to_string()])?;
            let install = |conn: &mut Connection, rule: serde_json::Value, at: DateTime<Utc>| -> AppResult<()> {
                let config = serde_json::json!({"rule":rule,"enabled":false,"auto_complete":false});
                conn.execute(
                    "INSERT OR REPLACE INTO assistant_task_schedules(task_id,config,next_at) VALUES(?1,?2,?3)",
                    params![id.to_string(), config.to_string(), at.to_rfc3339()],
                )?;
                conn.execute("DELETE FROM app_schema_migrations WHERE version=51", [])?;
                plans::migrate_automatic_plans(conn)?;
                plans::migrate_automatic_plans(conn)
            };
            install(conn, serde_json::json!({"kind":"once","at":future}), future)?;
            let plan = get_task_conn(conn, id)?.schedule.unwrap();
            assert!(plan.enabled);
            assert_eq!(plan.next_at, Some(future));

            install(conn, serde_json::json!({"kind":"once","at":past}), past)?;
            let missed = get_task_conn(conn, id)?;
            assert!(!missed.schedule.unwrap().enabled);
            assert_eq!(missed.status, AssistantTaskStatus::Done);
            conn.execute("UPDATE assistant_tasks SET status='open',completed_at=NULL", [])?;

            install(conn, serde_json::json!({"kind":"interval","seconds":600}), past)?;
            let plan = get_task_conn(conn, id)?.schedule.unwrap();
            assert!(plan.enabled);
            assert_eq!(plan.next_at, Some(now + Duration::minutes(5)));
            Ok(())
        }).await.unwrap();
        assert!(store.due_task_runs(now).await.unwrap().is_empty());
        assert_eq!(store.task_summary().await.unwrap().automatic, 1);
    }

    #[tokio::test]
    async fn scheduled_repeat_advances_only_once_and_stays_open() {
        let (_root, store, task, agent, conversation) = fixture().await;
        let request = serde_json::from_value(serde_json::json!({
            "executor_agent_id":agent, "schedule":{"rule":{"kind":"interval","seconds":600}}
        }))
        .unwrap();
        store.update_task(task.id, request).await.unwrap();
        let due = Utc::now() - Duration::seconds(1);
        store
            .database
            .call(move |conn| {
                conn.execute(
                    "UPDATE assistant_task_schedules SET next_at=?1 WHERE task_id=?2",
                    params![due.to_rfc3339(), task.id.to_string()],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let snapshot = store
            .due_task_runs(Utc::now())
            .await
            .unwrap()
            .pop()
            .unwrap();
        let mut run = running_run(task.id, agent, conversation);
        run.trigger_type = "scheduled".into();
        store
            .insert_task_run_checked(run.clone(), Some(snapshot))
            .await
            .unwrap();
        let reference = task.seq.to_string();
        let claimed = store.find_task(&reference).await.unwrap();
        let plan = claimed.schedule.unwrap();
        assert!(plan.enabled && plan.next_at.unwrap() > Utc::now());
        store
            .finish_task_run(run.id, "completed", None, None)
            .await
            .unwrap();
        let after = store.find_task(&reference).await.unwrap();
        assert_eq!(after.status, AssistantTaskStatus::Open);
        assert_eq!(after.schedule, Some(plan));
        assert!(store.due_task_runs(Utc::now()).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn missing_a_paused_time_does_not_replay_or_reclassify_the_task() {
        let (_root, store, task, agent, _) = fixture().await;
        let patch = |value| serde_json::from_value::<UpdateTaskRequest>(value).unwrap();
        let saved = store.update_task(task.id,patch(serde_json::json!({
            "executor_agent_id":agent,"schedule":{"rule":{"kind":"interval","seconds":600},"enabled":false}
        }))).await.unwrap();
        assert_eq!(saved.kind, TaskKind::Scheduled);
        assert!(!saved.schedule.unwrap().enabled);
        assert!(
            store
                .due_task_runs(Utc::now() + Duration::days(2))
                .await
                .unwrap()
                .is_empty()
        );
        let saved = store
            .update_task(
                task.id,
                patch(serde_json::json!({
                    "schedule":{"rule":{"kind":"interval","seconds":3600}}
                })),
            )
            .await
            .unwrap();
        assert!(!saved.schedule.unwrap().enabled);
        let counts = store.task_summary().await.unwrap();
        assert_eq!((counts.automatic, counts.paused, counts.ended), (0, 1, 0));
        let resumed = store
            .update_task(task.id, patch(serde_json::json!({"schedule_enabled":true})))
            .await
            .unwrap();
        assert!(resumed.schedule.unwrap().next_at.unwrap() > Utc::now() + Duration::minutes(59));
        let todo = store
            .update_task(task.id, patch(serde_json::json!({"kind":"todo"})))
            .await
            .unwrap();
        assert!(todo.schedule.is_none() && todo.executor_agent_id.is_none());
        assert!(
            store
                .due_task_runs(Utc::now() + Duration::days(2))
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn scheduled_failure_ends_a_one_shot_and_history_survives_conversion() {
        let (_root, store, task, agent, conversation) = fixture().await;
        let patch = |value| serde_json::from_value::<UpdateTaskRequest>(value).unwrap();
        store.update_task(task.id,patch(serde_json::json!({
            "executor_agent_id":agent, "schedule":{"rule":{"kind":"once","at":Utc::now()+Duration::hours(1)}}
        }))).await.unwrap();
        let at = Utc::now() - Duration::seconds(1);
        store.database.call(move |conn| {
            conn.execute("UPDATE assistant_task_schedules SET next_at=?1, config=json_set(config,'$.rule.at',?1) WHERE task_id=?2",
                params![at.to_rfc3339(),task.id.to_string()])?;
            Ok(())
        }).await.unwrap();
        let snapshot = store
            .due_task_runs(Utc::now())
            .await
            .unwrap()
            .pop()
            .unwrap();
        let mut run = running_run(task.id, agent, conversation);
        run.trigger_type = "scheduled".into();
        store
            .insert_task_run_checked(run.clone(), Some(snapshot))
            .await
            .unwrap();
        store
            .finish_task_run(run.id, "failed", Some("test".into()), None)
            .await
            .unwrap();
        let ended = store
            .list_tasks(AssistantTaskView::Ended, None, 10, 0)
            .await
            .unwrap();
        assert_eq!(ended.len(), 1);
        assert_eq!(ended[0].last_run.as_ref().unwrap().status, "failed");
        assert_eq!(store.task_summary().await.unwrap().done, 0);
        store
            .update_task(task.id, patch(serde_json::json!({"kind":"todo"})))
            .await
            .unwrap();
        assert_eq!(store.list_task_runs(task.id).await.unwrap()[0].id, run.id);
    }

    #[tokio::test]
    async fn manual_runs_never_consume_a_timer() {
        let (_root, store, task, agent, conversation) = fixture().await;
        let reference = task.seq.to_string();
        for rule in [
            serde_json::json!({"kind":"interval","seconds":600}),
            serde_json::json!({"kind":"once","at":Utc::now() + Duration::hours(1)}),
        ] {
            let request = serde_json::from_value(serde_json::json!({
                "executor_agent_id":agent, "schedule":{"rule":rule}
            }))
            .unwrap();
            let before = store.update_task(task.id, request).await.unwrap();
            let plan = before.schedule.unwrap();
            assert!(plan.enabled);
            for status in ["failed", "cancelled", "completed"] {
                let run = running_run(task.id, agent, conversation);
                store.insert_task_run(run.clone()).await.unwrap();
                store
                    .finish_task_run(run.id, status, None, None)
                    .await
                    .unwrap();
                let after = store.find_task(&reference).await.unwrap();
                assert_eq!(after.status, AssistantTaskStatus::Open);
                assert_eq!(after.schedule.as_ref(), Some(&plan));
            }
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
    async fn manual_filters_track_run_history() {
        let (_root, store, task, agent, conversation) = fixture().await;
        let with_runs = AssistantTaskView::parse("manual_with_runs").unwrap();
        let without_runs = AssistantTaskView::parse("manual_without_runs").unwrap();
        assert!(store.list_tasks(without_runs, None, 1, 0).await.unwrap().is_empty());
        let request = serde_json::from_value(serde_json::json!({
            "kind": "manual", "executor_agent_id": agent
        })).unwrap();
        store.update_task(task.id, request).await.unwrap();
        let counts = store.task_summary().await.unwrap();
        assert_eq!((counts.manual_with_runs, counts.manual_without_runs), (0, 1));
        assert_eq!(store.list_tasks(without_runs, None, 1, 0).await.unwrap()[0].id, task.id);
        assert!(store.list_tasks(with_runs, None, 1, 0).await.unwrap().is_empty());
        store.insert_task_run(running_run(task.id, agent, conversation)).await.unwrap();
        assert!(store.list_tasks(without_runs, None, 1, 0).await.unwrap().is_empty());
        assert_eq!(store.list_tasks(with_runs, None, 1, 0).await.unwrap()[0].id, task.id);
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

        let updated = store
            .update_task(
                task.id,
                UpdateTaskRequest {
                    title: Some("Updated".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(updated.created_at, task.created_at);
        assert_eq!(updated.source, task.source);
    }

    #[tokio::test]
    async fn task_summary_counts_match_each_list_view() {
        let (_root, store, _task, _, _) = fixture().await;
        let new_task = |title: &str| NewAssistantTask {
            title: title.to_string(),
            notes: String::new(),
            source: AssistantTaskSource::Web,
            source_conversation_id: None,
            source_channel_id: None,
            executor_agent_id: None,
            executor_group_id: None,
            default_instruction: String::new(),
        };

        store.create_task(new_task("New task")).await.unwrap();
        let done = store.create_task(new_task("Finished task")).await.unwrap();
        store
            .update_task(
                done.id,
                UpdateTaskRequest {
                    schedule: None,
                    title: None,
                    notes: None,
                    status: Some(AssistantTaskStatus::Done),
                    executor_agent_id: None,
                    executor_group_id: None,
                    default_instruction: None,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let old = store.create_task(new_task("Older task")).await.unwrap();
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
        assert_eq!(summary.done, 1);
        assert_eq!(summary.total, 4);
        assert_eq!(summary.today, 2);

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
        assert_eq!(inbox_tasks.len(), summary.open);
        assert_eq!(done_tasks.len(), summary.done);
        assert_eq!(all_tasks.len(), summary.total);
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
    async fn startup_recovery_only_fails_interrupted_runs() {
        let (root, store, task, agent_id, conversation_id) = fixture().await;
        store
            .insert_task_run(running_run(task.id, agent_id, conversation_id))
            .await
            .unwrap();
        let completed = store
            .set_task_status(task.id, AssistantTaskStatus::Done)
            .await
            .unwrap();
        drop(store);

        let reopened = Store::new(root.path()).await.unwrap();
        let task = reopened.find_task(&task.seq.to_string()).await.unwrap();
        assert_eq!(task, completed);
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
    async fn status_migration_preserves_tasks_and_run_history() {
        let (_root, store, task, agent_id, conversation_id) = fixture().await;
        let run = running_run(task.id, agent_id, conversation_id);
        store.insert_task_run(run.clone()).await.unwrap();
        store
            .database
            .call(|conn| {
                conn.execute(
                    "DELETE FROM app_schema_migrations WHERE version = ?1",
                    [TASK_STATUS_SCHEMA_VERSION],
                )?;
                conn.execute_batch("DROP TRIGGER task_kind_import; DELETE FROM app_schema_migrations WHERE version IN (53,54);")?;
                // Simulate an existing v45 row in the test database.
                conn.execute_batch(
                    "PRAGMA ignore_check_constraints = ON;
                     UPDATE assistant_tasks SET status = 'doing';
                     PRAGMA ignore_check_constraints = OFF;",
                )?;
                migrate_status(conn)?;
                migrate_status(conn)?;
                migrate_kinds(conn)?;
                migrate_manual_notifications(conn)?;
                migrate_manual_notifications(conn)?;
                assert!(
                    conn.execute("UPDATE assistant_tasks SET status = 'doing'", [])
                        .is_err()
                );
                assert!(conn.query_row("PRAGMA foreign_keys", [], |row| row.get::<_, bool>(0))?);
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(store.find_task(&task.seq.to_string()).await.unwrap(), task);
        assert_eq!(store.list_task_runs(task.id).await.unwrap(), vec![run]);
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
    async fn retiring_reminders_and_digests_preserves_tasks_and_run_notifications() {
        let (_root, store, task, _, conversation_id) = fixture().await;
        let channel = store
            .insert_channel(test_channel(conversation_id, "Digest"))
            .await
            .unwrap();
        for key in ["task-reminder:old:time", "task-run:recent", "task-digest:today"] {
            store
                .queue_channel_text(channel.id, key.into(), key.into(), "context".into())
                .await
                .unwrap();
        }
        store
            .database
            .call(|conn| {
                conn.execute(
                    "DELETE FROM app_schema_migrations WHERE version=?1",
                    [TASK_CREATION_SCHEMA_VERSION],
                )?;
                conn.execute(
                    "UPDATE assistant_tasks SET due_at='2020-01-01', remind_at='2020-01-01'",
                    [],
                )?;
                retire_task_reminders(conn)?;
                retire_task_reminders(conn)?;
                conn.execute(
                    "DELETE FROM app_schema_migrations WHERE version=?1",
                    [RETIRE_DIGEST_SCHEMA_VERSION],
                )?;
                retire_daily_digest(conn)?;
                retire_daily_digest(conn)?;
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(store.find_task(&task.seq.to_string()).await.unwrap(), task);
        let delivery = store.next_channel_delivery(channel.id).await.unwrap().unwrap();
        assert_eq!(delivery.text, "task-run:recent");
        store.finish_channel_delivery(channel.id, delivery.id, true).await.unwrap();
        assert_eq!(store.channel_queue_counts(channel.id).await.unwrap(), (0, 0));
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
                    coordinator_agent_id: None,
                    member_ids: vec![member.id],
                },
            )
            .await
            .unwrap();
        let new_task = |executor_agent_id, executor_group_id| NewAssistantTask {
            title: "Group executor".to_string(),
            notes: String::new(),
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
                    schedule: None,
                    title: None,
                    notes: None,
                    status: None,
                    executor_agent_id: Some(Some(member.id)),
                    executor_group_id: None,
                    default_instruction: None,
                    ..Default::default()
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
                    schedule: None,
                    title: None,
                    notes: None,
                    status: None,
                    executor_agent_id: None,
                    executor_group_id: Some(Some(group.id)),
                    default_instruction: None,
                    ..Default::default()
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
                trigger_type: "manual".into(),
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

        let run = &runs[0];
        store
            .finish_task_run(run.id, "completed", None, None)
            .await
            .unwrap();
        let cleared = store
            .update_task(
                task.id,
                UpdateTaskRequest {
                    schedule: None,
                    title: None,
                    notes: None,
                    status: None,
                    executor_agent_id: Some(None),
                    executor_group_id: Some(None),
                    default_instruction: None,
                    ..Default::default()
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
                ('task-b', 'bbbbbb', 'Second', '2026-12-15T00:00:00Z', '2026-12-15T00:00:00Z');
            UPDATE assistant_tasks SET status = 'doing' WHERE id = 'task-b';
            UPDATE assistant_tasks SET status = 'done', completed_at = updated_at WHERE id = 'task-c';",
        )
        .unwrap();

        migrate_sequence(&mut conn).unwrap();
        migrate_status(&mut conn).unwrap();

        let mut stmt = conn
            .prepare("SELECT id, seq, status, completed_at IS NOT NULL FROM assistant_tasks ORDER BY seq")
            .unwrap();
        let rows: Vec<(String, i64, String, bool)> = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(
            rows,
            vec![
                ("task-a".to_string(), 1, "open".to_string(), false),
                ("task-b".to_string(), 2, "open".to_string(), false),
                ("task-c".to_string(), 3, "done".to_string(), true),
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
