//! Database migration orchestration.
//!
//! Storage modules own their table definitions and migration details. This
//! module owns only startup ordering so the database worker stays focused on
//! connection lifecycle and query dispatch.

use rusqlite::Connection;

use crate::error::AppResult;

const QUERY_INDEXES_SCHEMA_VERSION: i64 = 12;
const TASK_PLANNING_DEFAULT_SCHEMA_VERSION: i64 = 11;
const LLM_STREAM_LOG_CLEANUP_SCHEMA_VERSION: i64 = 26;
#[cfg(test)]
pub(super) const LATEST_SCHEMA_VERSION: i64 = 60;

const STORAGE_INDEXES_SCHEMA_VERSION: i64 = 31;
const STORAGE_INDEXES_MARKER: &str = "storage_query_indexes_v31";

pub(super) fn initialize(conn: &mut Connection) -> AppResult<()> {
    super::db::migrate_base_schema(conn)?;
    cleanup_legacy_stream_payloads(conn)?;
    super::conversation_db::migrate_conversations(conn)?;
    super::agents::migrate_agents(conn)?;
    ensure_schema_marker(
        conn,
        TASK_PLANNING_DEFAULT_SCHEMA_VERSION,
        "tool_settings_task_planning_default_v11",
    )?;
    ensure_query_indexes(conn)?;
    ensure_schema_marker(conn, 13, "skills_groups_v1")?;
    ensure_schema_marker(conn, 14, "skills_groups_v1_compat")?;
    ensure_schema_marker(conn, 15, "skills_groups_v1_ordering")?;
    ensure_schema_marker(conn, 16, "skills_groups_v1_assignments")?;
    ensure_schema_marker(conn, 17, "skills_groups_v1_metadata")?;
    ensure_schema_marker(conn, 18, "skills_groups_v1_legacy")?;
    ensure_schema_marker(conn, 19, "skills_groups_v1_runtime")?;
    ensure_schema_marker(conn, 20, "skills_groups_v1_complete")?;
    super::scheduling::migrate(conn)?;
    super::groups::migrate(conn)?;
    super::channels::migrate(conn)?;
    // The cron backfill reads the current task projection, including optional IDs.
    super::scheduling::migrate_group_executor(conn)?;
    super::scheduling::migrate_notify_channel(conn)?;
    super::scheduling::migrate_cron_semantics(conn)?;
    super::tasks::migrate(conn)?;
    super::tasks::migrate_reminder_channels(conn)?;
    super::tasks::migrate_group_executor(conn)?;
    super::tasks::migrate_sequence(conn)?;
    super::tasks::migrate_status(conn)?;
    super::task_schedules::migrate(conn)?;
    super::tasks::retire_task_reminders(conn)?;
    super::task_schedules::migrate_automatic_plans(conn)?;
    super::tasks::retire_daily_digest(conn)?;
    super::tasks::migrate_kinds(conn)?;
    super::tasks::migrate_manual_notifications(conn)?;
    super::quick_notes::migrate(conn)?;
    ensure_storage_indexes(conn)?;
    super::image_blobs::migrate(conn)?;
    super::conversation_activity::migrate(conn)?;
    migrate_history(conn)?;
    Ok(())
}

fn ensure_storage_indexes(conn: &mut Connection) -> AppResult<()> {
    let applied: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM app_schema_migrations WHERE version = ?1 AND name = ?2)",
        rusqlite::params![STORAGE_INDEXES_SCHEMA_VERSION, STORAGE_INDEXES_MARKER],
        |row| row.get(0),
    )?;
    if applied {
        return Ok(());
    }
    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_conversation_messages_user_seq
             ON conversation_messages(conversation_id, seq) WHERE role = 'user';
         CREATE INDEX IF NOT EXISTS idx_conversation_messages_snapshot_seq
             ON conversation_messages(conversation_id, seq DESC)
             WHERE usage_json IS NOT NULL OR system_event_json IS NOT NULL;
         DROP INDEX IF EXISTS idx_conversation_messages_usage_seq;
         DROP INDEX IF EXISTS idx_llm_requests_created_at_ms;
         CREATE INDEX idx_llm_requests_created_at_ms ON llm_requests(created_at_ms DESC, id DESC);
         CREATE INDEX IF NOT EXISTS idx_conversations_agent_list
             ON conversations(agent_id, is_pinned DESC, updated_at DESC, created_at, id);
         CREATE INDEX IF NOT EXISTS idx_group_dispatch_child
             ON group_dispatches(child_conversation_id);
         CREATE INDEX IF NOT EXISTS idx_group_direct_child
             ON group_direct_sessions(child_conversation_id);
         CREATE INDEX IF NOT EXISTS idx_channel_subscriptions_conversation
             ON channel_subscriptions(conversation_id);
         CREATE INDEX IF NOT EXISTS idx_scheduled_tasks_agent
             ON scheduled_tasks(agent_id);
         CREATE INDEX IF NOT EXISTS idx_scheduled_tasks_source
             ON scheduled_tasks(source_conversation_id);
         CREATE INDEX IF NOT EXISTS idx_scheduled_executions_conversation
             ON scheduled_task_executions(conversation_id);",
    )?;
    // Repair databases created briefly with a conflicting v31 marker by replacing
    // the marker name only after every idempotent index statement has run.
    tx.execute(
        "INSERT INTO app_schema_migrations(version,name,applied_at) VALUES(?1,?2,?3)
         ON CONFLICT(version) DO UPDATE SET name=excluded.name,applied_at=excluded.applied_at",
        rusqlite::params![
            STORAGE_INDEXES_SCHEMA_VERSION,
            STORAGE_INDEXES_MARKER,
            super::sql_util::now_rfc3339()
        ],
    )?;
    tx.commit()?;
    Ok(())
}

fn cleanup_legacy_stream_payloads(conn: &mut Connection) -> AppResult<()> {
    let applied = conn.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM app_schema_migrations WHERE version = ?1
        )",
        [LLM_STREAM_LOG_CLEANUP_SCHEMA_VERSION],
        |row| row.get::<_, bool>(0),
    )?;
    if applied {
        return Ok(());
    }

    let tx = conn.transaction()?;
    let removed_stream_payloads = tx.execute(
        "DELETE FROM llm_payloads
         WHERE raw_response IS NOT NULL
           AND (
               raw_response GLOB 'data:*'
               OR raw_response GLOB '*\ndata:*'
               OR raw_response GLOB 'event:*'
               OR raw_response GLOB '*\nevent:*'
               OR instr(raw_response, '[DONE]') > 0
               OR instr(raw_response, 'LLM stream log middle truncated') > 0
           )",
        [],
    )?;
    tx.execute(
        "DELETE FROM llm_payloads
         WHERE raw_request = '' AND raw_response IS NULL",
        [],
    )?;
    tx.execute(
        "UPDATE llm_requests
         SET has_payload = CASE WHEN EXISTS(
             SELECT 1 FROM llm_payloads p
             WHERE p.request_id = llm_requests.id
               AND (trim(p.raw_request) <> '' OR trim(coalesce(p.raw_response, '')) <> '')
         ) THEN 1 ELSE 0 END",
        [],
    )?;
    tx.execute(
        "INSERT INTO app_schema_migrations (version, name, applied_at)
         VALUES (?1, ?2, ?3)",
        rusqlite::params![
            LLM_STREAM_LOG_CLEANUP_SCHEMA_VERSION,
            "llm_stream_payload_cleanup_v26",
            super::sql_util::now_rfc3339()
        ],
    )?;
    tx.commit()?;

    if removed_stream_payloads > 0 {
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM;")?;
    }
    Ok(())
}

fn ensure_schema_marker(conn: &Connection, version: i64, name: &str) -> AppResult<()> {
    conn.execute(
        "INSERT OR IGNORE INTO app_schema_migrations (version, name, applied_at)
         VALUES (?1, ?2, ?3)",
        rusqlite::params![version, name, super::sql_util::now_rfc3339()],
    )?;
    Ok(())
}

fn ensure_query_indexes(conn: &mut Connection) -> AppResult<()> {
    let applied = conn.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM app_schema_migrations WHERE version = ?1
        )",
        [QUERY_INDEXES_SCHEMA_VERSION],
        |row| row.get::<_, bool>(0),
    )?;
    if applied {
        return Ok(());
    }

    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_llm_requests_conversation_created
             ON llm_requests(conversation_id, created_at_ms DESC);
         CREATE INDEX IF NOT EXISTS idx_conversation_messages_usage_seq
             ON conversation_messages(conversation_id, seq DESC)
             WHERE usage_json IS NOT NULL;
         CREATE INDEX IF NOT EXISTS idx_conversation_messages_status_seq
             ON conversation_messages(conversation_id, status, seq);
         CREATE INDEX IF NOT EXISTS idx_model_providers_name
             ON model_providers(name COLLATE NOCASE);",
    )?;
    tx.execute(
        "INSERT INTO app_schema_migrations (version, name, applied_at)
         VALUES (?1, ?2, ?3)",
        rusqlite::params![
            QUERY_INDEXES_SCHEMA_VERSION,
            "query_indexes_v12",
            super::sql_util::now_rfc3339()
        ],
    )?;
    tx.commit()?;
    Ok(())
}

fn migrate_history(conn: &mut Connection) -> AppResult<()> {
    let tx = conn.transaction()?;
    if tx.execute(
        "INSERT OR IGNORE INTO app_schema_migrations(version,name,applied_at)
        VALUES(60,'incremental_history_v60',?1)",
        [super::sql_util::now_rfc3339()],
    )? != 0
    {
        tx.execute_batch(super::conversation_db::REPAIR_SCHEMA)?;
        tx.execute_batch("
            DROP INDEX IF EXISTS idx_assistant_task_runs_task;
            CREATE INDEX idx_assistant_task_runs_task ON assistant_task_runs(task_id, started_at DESC, id DESC);
            CREATE INDEX idx_task_runs_running ON assistant_task_runs(task_id) WHERE status='running';
            CREATE INDEX idx_task_runs_conversation ON assistant_task_runs(conversation_id);
            DROP INDEX IF EXISTS idx_scheduled_task_executions_task;
            CREATE INDEX idx_scheduled_task_executions_task ON scheduled_task_executions(task_id,scheduled_at DESC,id DESC);
            DROP INDEX IF EXISTS idx_conversation_heartbeat_executions_conversation;
            CREATE INDEX idx_conversation_heartbeat_executions_conversation
                ON conversation_heartbeat_executions(conversation_id,scheduled_at DESC,id DESC);
            CREATE INDEX idx_assistant_message_time ON conversation_messages(conversation_id,created_at DESC,seq DESC)
                WHERE role='assistant';")?;
    }
    tx.commit()?;
    Ok(())
}
