//! One schedule per inbox task. A legacy binding keeps the original executor
//! (including its outbox and CLI identity) as the sole owner of its timer.
use chrono::{DateTime, Duration, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

use super::{scheduling, tasks::get_task_conn};
use crate::{
    domain::{
        AssistantTask, AssistantTaskStatus, ConversationHeartbeat, ScheduledTask, cron_expression,
        tasks::{TaskRule, TaskSchedule},
    },
    error::{AppError, AppResult},
};

pub(super) fn migrate(conn: &mut Connection) -> AppResult<()> {
    if conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM app_schema_migrations WHERE version=49)",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(());
    }
    let tx = conn.transaction()?;
    tx.execute_batch("CREATE TABLE assistant_task_schedules (
        task_id TEXT PRIMARY KEY REFERENCES assistant_tasks(id) ON DELETE CASCADE,
        config TEXT NOT NULL, next_at TEXT, fired_at TEXT,
        cron_id TEXT UNIQUE REFERENCES scheduled_tasks(id) ON DELETE CASCADE,
        heartbeat_id TEXT UNIQUE REFERENCES conversation_heartbeats(conversation_id) ON DELETE CASCADE
    );
    CREATE INDEX idx_task_timer ON assistant_task_schedules(next_at)
        WHERE cron_id IS NULL AND heartbeat_id IS NULL AND json_extract(config,'$.enabled')=1;
    ALTER TABLE assistant_task_runs ADD COLUMN trigger_type TEXT NOT NULL DEFAULT 'manual';
    CREATE TRIGGER task_executor_removed AFTER UPDATE OF executor_agent_id,executor_group_id ON assistant_tasks
      WHEN NEW.executor_agent_id IS NULL AND NEW.executor_group_id IS NULL BEGIN
        UPDATE assistant_task_schedules SET config=json_set(config,'$.enabled',json('false'),'$.conversation_id',NULL)
          WHERE task_id=NEW.id;
    END;
    CREATE TRIGGER task_conversation_removed BEFORE DELETE ON conversations BEGIN
        UPDATE assistant_task_schedules SET config=json_set(config,'$.enabled',json('false'),'$.conversation_id',NULL)
          WHERE json_extract(config,'$.conversation_id')=OLD.id;
    END;
    CREATE TRIGGER task_channel_removed BEFORE DELETE ON channels BEGIN
        UPDATE assistant_task_schedules SET config=json_set(config,'$.notify_channel_id',NULL)
          WHERE json_extract(config,'$.notify_channel_id')=OLD.id;
    END;")?;
    for cron in scheduling::list_tasks_conn(&tx)? {
        sync_cron(&tx, &cron)?;
    }
    for heart in scheduling::list_heartbeats_conn(&tx)? {
        sync_heartbeat(&tx, &heart)?;
    }
    // Materialize history once, including old outputs before a binding is changed.
    for (table, join) in [
        ("scheduled_task_executions", "s.cron_id=e.task_id"),
        (
            "conversation_heartbeat_executions",
            "s.heartbeat_id=e.conversation_id",
        ),
    ] {
        let select = format!(
            "SELECT e.id,s.task_id,c.agent_id,g.group_id,e.conversation_id,e.status,
            COALESCE(e.started_at,e.scheduled_at),e.finished_at,e.error,e.trigger_type,
            (SELECT substr(m.content,1,4000) FROM conversation_messages m
             WHERE m.conversation_id=e.conversation_id AND m.role='assistant'
             AND m.created_at>=COALESCE(e.started_at,e.scheduled_at)
             AND (e.finished_at IS NULL OR m.created_at<=e.finished_at)
             ORDER BY m.seq DESC LIMIT 1)
            FROM {table} e JOIN assistant_task_schedules s ON {join}
            JOIN conversations c ON c.id=e.conversation_id
            LEFT JOIN group_conversations g ON g.conversation_id=c.id"
        );
        let copy=format!("INSERT INTO assistant_task_runs
            (id,task_id,agent_id,group_id,conversation_id,status,started_at,finished_at,error,trigger_type,output_preview) {select}");
        tx.execute_batch(&format!("{copy};
            CREATE TRIGGER task_capture_{table} AFTER INSERT ON {table} BEGIN
                {copy} WHERE e.id=NEW.id;
            END;
            CREATE TRIGGER task_finish_{table} AFTER UPDATE OF status ON {table} BEGIN
                UPDATE assistant_task_runs SET status=NEW.status,finished_at=NEW.finished_at,error=NEW.error,
                  output_preview=(SELECT substr(m.content,1,4000) FROM conversation_messages m
                    WHERE m.conversation_id=NEW.conversation_id AND m.role='assistant' AND m.created_at>=NEW.started_at
                    ORDER BY m.seq DESC LIMIT 1)
                WHERE id=NEW.id;
            END;"))?;
    }
    tx.execute("INSERT INTO app_schema_migrations(version,name,applied_at) VALUES(49,'task_schedules_v49',?1)",[Utc::now().to_rfc3339()])?;
    tx.commit()?;
    Ok(())
}

// Apply the new rule only once. Future timestamps keep their original cadence.
// Never dispatch a missed occurrence or take timer ownership from Cron/Heartbeat.
pub(super) fn migrate_automatic_plans(conn: &mut Connection) -> AppResult<()> {
    if conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM app_schema_migrations WHERE version=51)",
        [],
        |row| row.get::<_, bool>(0),
    )? {
        return Ok(());
    }
    let tx = conn.transaction()?;
    let now = Utc::now();
    let ids = {
        let mut stmt = tx.prepare(
            "SELECT t.id FROM assistant_tasks t JOIN assistant_task_schedules s ON s.task_id=t.id
             WHERE t.status='open' AND (t.executor_agent_id IS NOT NULL OR t.executor_group_id IS NOT NULL)",
        )?;
        stmt.query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for raw in ids {
        let id = Uuid::parse_str(&raw).map_err(|_| AppError::Database("invalid task id".into()))?;
        let Some(mut plan) = tx.query_row(
            "SELECT config AS schedule, next_at FROM assistant_task_schedules WHERE task_id=?1",
            [&raw],
            from_row,
        )?
        else {
            continue;
        };
        let b = binding(&tx, id)?;
        let next = match plan.rule.next(now) {
            Ok(Some(next)) => next,
            Ok(None) => {
                // Keep expired one-time schedules and their history, without replaying.
                plan.enabled = false;
                plan.next_at = None;
                put(&tx, id, &plan, b.cron, b.heart, None)?;
                tx.execute(
                    "UPDATE assistant_tasks SET status='done',completed_at=?2 WHERE id=?1",
                    params![raw, now.to_rfc3339()],
                )?;
                continue;
            }
            Err(err) => {
                tracing::warn!(%err, task_id=%id, "skipping invalid legacy schedule");
                continue;
            }
        };
        let next = match (&plan.rule, plan.next_at) {
            (TaskRule::Once { .. }, _) => next,
            (_, Some(at)) if at > now => at,
            (TaskRule::Interval { seconds }, Some(at)) => {
                scheduling::next_interval(at, *seconds, now)?
            }
            _ => next,
        };
        plan.enabled = true;
        plan.next_at = Some(next);
        put(&tx, id, &plan, b.cron, b.heart, None)?;
        if let Some(cron) = b.cron {
            tx.execute(
                "UPDATE scheduled_tasks SET enabled=1,next_run_at=?2 WHERE id=?1",
                params![cron.to_string(), next.to_rfc3339()],
            )?;
        }
        if let Some(heart) = b.heart {
            tx.execute(
                "UPDATE conversation_heartbeats SET enabled=1,next_fire_at=?2,pending=0 WHERE conversation_id=?1",
                params![heart.to_string(), next.to_rfc3339()],
            )?;
        }
    }
    tx.execute(
        "INSERT INTO app_schema_migrations(version,name,applied_at) VALUES(51,'automatic_task_plans_v51',?1)",
        [now.to_rfc3339()],
    )?;
    tx.commit()?;
    Ok(())
}

pub(super) fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Option<TaskSchedule>> {
    let Some(config) = row.get::<_, Option<String>>("schedule")? else {
        return Ok(None);
    };
    let mut plan: TaskSchedule =
        serde_json::from_str(&config).map_err(|_| rusqlite::Error::InvalidQuery)?;
    plan.next_at = row
        .get::<_, Option<String>>("next_at")?
        .map(|s| s.parse().map_err(|_| rusqlite::Error::InvalidQuery))
        .transpose()?;
    Ok(Some(plan))
}

fn put(
    conn: &Connection,
    id: Uuid,
    plan: &TaskSchedule,
    cron: Option<Uuid>,
    heartbeat: Option<Uuid>,
    fired: Option<DateTime<Utc>>,
) -> AppResult<()> {
    conn.execute("INSERT INTO assistant_task_schedules(task_id,config,next_at,cron_id,heartbeat_id,fired_at)
        VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(task_id) DO UPDATE SET
        config=excluded.config,next_at=excluded.next_at,cron_id=excluded.cron_id,heartbeat_id=excluded.heartbeat_id,fired_at=excluded.fired_at",
        params![id.to_string(),serde_json::to_string(plan)?,plan.next_at.map(|d|d.to_rfc3339()),cron.map(|v|v.to_string()),heartbeat.map(|v|v.to_string()),fired.map(|d|d.to_rfc3339())])?;
    Ok(())
}

pub(super) fn heartbeat_task(conn: &Connection, conversation: Uuid) -> AppResult<Option<Uuid>> {
    let id: Option<String> = conn
        .query_row(
            "SELECT task_id FROM assistant_task_schedules WHERE heartbeat_id=?1",
            [conversation.to_string()],
            |r| r.get(0),
        )
        .optional()?;
    Ok(id.and_then(|s| s.parse().ok()))
}

pub(super) fn sync_cron(conn: &Connection, c: &ScheduledTask) -> AppResult<()> {
    let group = match c.group_id {
        Some(id) => conn
            .query_row(
                "SELECT 1 FROM chat_groups WHERE id=?1",
                [id.to_string()],
                |_| Ok(id),
            )
            .optional()?,
        None => None,
    };
    import(
        conn,
        c.id,
        &c.prompt,
        c.group_id.is_none().then_some(c.agent_id),
        group,
        c.source_conversation_id,
        c.created_at,
        TaskSchedule {
            rule: TaskRule::Cron {
                expression: c.schedule_expr.clone(),
                timezone: c.timezone_offset.clone(),
            },
            enabled: c.enabled && (c.group_id.is_none() || group.is_some()),
            conversation_id: None,
            notify_channel_id: c.notify_channel_id,
            next_at: Some(c.next_run_at),
        },
    )
}

pub(super) fn sync_heartbeat(conn: &Connection, h: &ConversationHeartbeat) -> AppResult<()> {
    let id = heartbeat_task(conn, h.conversation_id)?.unwrap_or_else(Uuid::new_v4);
    let group: Option<String> = conn
        .query_row(
            "SELECT group_id FROM group_conversations WHERE conversation_id=?1",
            [h.conversation_id.to_string()],
            |r| r.get(0),
        )
        .optional()?;
    import(
        conn,
        id,
        &h.prompt,
        group.is_none().then_some(h.agent_id),
        group.and_then(|s| s.parse().ok()),
        Some(h.conversation_id),
        Utc::now(),
        TaskSchedule {
            rule: TaskRule::Interval {
                seconds: h.interval_seconds,
            },
            enabled: h.enabled,
            conversation_id: Some(h.conversation_id),
            notify_channel_id: None,
            next_at: Some(h.next_fire_at),
        },
    )
}

fn import(
    conn: &Connection,
    id: Uuid,
    prompt: &str,
    agent: Option<Uuid>,
    group: Option<Uuid>,
    source: Option<Uuid>,
    created: DateTime<Utc>,
    plan: TaskSchedule,
) -> AppResult<()> {
    let title = prompt
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(80)
        .collect::<String>();
    let current = conn
        .query_row(
            "SELECT seq FROM assistant_tasks WHERE id=?1",
            [id.to_string()],
            |r| r.get::<_, i64>(0),
        )
        .optional()?;
    let seq = match current {
        Some(seq) => seq,
        None => conn.query_row(
            "UPDATE assistant_task_sequence SET next_seq=next_seq+1 RETURNING next_seq-1",
            [],
            |r| r.get(0),
        )?,
    };
    conn.execute("INSERT INTO assistant_tasks(id,seq,title,source,source_conversation_id,executor_agent_id,executor_group_id,default_instruction,created_at,updated_at)
        VALUES(?1,?2,?3,'api',?4,?5,?6,?7,?8,?9)
        ON CONFLICT(id) DO UPDATE SET executor_agent_id=excluded.executor_agent_id,executor_group_id=excluded.executor_group_id,
        title=CASE WHEN default_instruction<>excluded.default_instruction THEN excluded.title ELSE title END,
        default_instruction=excluded.default_instruction,updated_at=excluded.updated_at,
        status=CASE WHEN ?10 THEN 'open' ELSE status END,completed_at=CASE WHEN ?10 THEN NULL ELSE completed_at END",
        params![id.to_string(),seq,title,source.map(|v|v.to_string()),agent.map(|v|v.to_string()),group.map(|v|v.to_string()),prompt,created.to_rfc3339(),Utc::now().to_rfc3339(),plan.enabled])?;
    put(
        conn,
        id,
        &plan,
        plan.conversation_id.is_none().then_some(id),
        plan.conversation_id,
        None,
    )
}

impl TaskRule {
    fn next(&self, after: DateTime<Utc>) -> AppResult<Option<DateTime<Utc>>> {
        match self {
            Self::Once { at } => Ok((*at > after).then_some(*at)),
            Self::Cron {
                expression,
                timezone,
            } => cron_expression::next_run_at(expression, timezone, after).map(Some),
            Self::Interval { seconds } => {
                scheduling::validate_heartbeat_interval(*seconds)?;
                Ok(after.checked_add_signed(Duration::seconds(*seconds as i64)))
            }
        }
    }
}

#[derive(Default)]
struct Binding {
    cron: Option<Uuid>,
    heart: Option<Uuid>,
    fired: Option<DateTime<Utc>>,
}
fn binding(conn: &Connection, id: Uuid) -> AppResult<Binding> {
    Ok(conn
        .query_row(
            "SELECT cron_id,heartbeat_id,fired_at FROM assistant_task_schedules WHERE task_id=?1",
            [id.to_string()],
            |r| {
                Ok(Binding {
                    cron: r.get::<_, Option<String>>(0)?.and_then(|s| s.parse().ok()),
                    heart: r.get::<_, Option<String>>(1)?.and_then(|s| s.parse().ok()),
                    fired: r.get::<_, Option<String>>(2)?.and_then(|s| s.parse().ok()),
                })
            },
        )
        .optional()?
        .unwrap_or_default())
}

pub(super) fn remove(conn: &Connection, id: Uuid) -> AppResult<()> {
    let b = binding(conn, id)?;
    if conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM assistant_task_runs WHERE task_id=?1 AND status='running'
        UNION ALL SELECT 1 FROM scheduled_tasks WHERE id=?1 AND active_execution_id IS NOT NULL)",
        [id.to_string()],
        |r| r.get::<_, bool>(0),
    )? {
        return Err(AppError::Conflict("task is running".into()));
    }
    conn.execute(
        "DELETE FROM assistant_task_schedules WHERE task_id=?1",
        [id.to_string()],
    )?;
    if let Some(cron) = b.cron {
        scheduling::delete_task_conn(conn, cron)?;
    }
    if let Some(heart) = b.heart {
        scheduling::delete_heartbeat_conn(conn, heart)?;
    }
    Ok(())
}

pub(super) fn validate_conversation(
    conn: &Connection,
    task: &AssistantTask,
    cid: Uuid,
) -> AppResult<()> {
    let valid = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM conversations c LEFT JOIN group_conversations g ON g.conversation_id=c.id
         WHERE c.id=?1 AND ((g.group_id IS NULL AND c.agent_id=?2) OR g.group_id=?3))",
        params![cid.to_string(), task.executor_agent_id.map(|v|v.to_string()), task.executor_group_id.map(|v|v.to_string())],
        |r| r.get::<_,bool>(0),
    )?;
    if !valid {
        return Err(AppError::BadRequest(
            "conversation does not belong to this executor".into(),
        ));
    }
    Ok(())
}

pub(super) fn save(
    conn: &Connection,
    task: &AssistantTask,
    plan: Option<TaskSchedule>,
    enabled: Option<bool>,
) -> AppResult<()> {
    let id = task.id;
    let Some(mut p) = plan else {
        return remove(conn, id);
    };
    let old = task.schedule.as_ref();
    let now = Utc::now();
    let mut b = binding(conn, id)?;
    p.enabled = task.status == AssistantTaskStatus::Open
        && enabled.unwrap_or_else(|| old.is_none_or(|s| s.enabled));
    if p.enabled && task.executor_agent_id.is_none() && task.executor_group_id.is_none() {
        return Err(AppError::BadRequest(
            "select an executor before scheduling a task".into(),
        ));
    }
    if let Some(channel) = p.notify_channel_id
        && old.and_then(|v| v.notify_channel_id) != Some(channel)
    {
        super::channels::notification_channel(conn, channel)?;
    }
    if let Some(cid) = p.conversation_id {
        validate_conversation(conn, task, cid)?;
    }
    p.next_at = match (&p.rule, p.next_at, old) {
        (TaskRule::Interval { seconds }, Some(at), previous)
            if previous.is_none_or(|s| s.rule != p.rule || s.next_at != Some(at)) =>
        {
            scheduling::validate_heartbeat_interval(*seconds)?;
            if at <= now {
                return Err(AppError::BadRequest(
                    "choose a future execution time".into(),
                ));
            }
            b.fired = None;
            Some(at)
        }
        (_, _, Some(previous)) if previous.rule == p.rule && (previous.enabled || !p.enabled) => {
            previous.next_at
        }
        (TaskRule::Interval { seconds }, _, Some(previous)) if previous.rule == p.rule => Some(
            scheduling::next_interval(previous.next_at.unwrap_or(now), *seconds, now)?,
        ),
        _ => {
            b.fired = None;
            p.rule.next(now)?
        }
    };
    // A consumed one-time timer may be edited or retried manually, never fired twice.
    if p.enabled && p.next_at.is_none() && b.fired.is_none() {
        return Err(AppError::BadRequest(
            "choose a future execution time".into(),
        ));
    }
    // A change to a different trigger family retires the old timer atomically.
    let cron = matches!(p.rule, TaskRule::Cron { .. })
        && p.conversation_id.is_none()
        && (task.executor_agent_id.is_some() || task.executor_group_id.is_some());
    let heart = matches!(p.rule, TaskRule::Interval { .. })
        && p.conversation_id == b.heart
        && p.notify_channel_id.is_none();
    if b.cron.is_some() && !cron || b.heart.is_some() && !heart {
        remove(conn, id)?;
        b = Binding::default();
    }
    let prompt = if task.default_instruction.is_empty() {
        &task.title
    } else {
        &task.default_instruction
    };
    if let (
        Some(cron),
        TaskRule::Cron {
            expression,
            timezone,
        },
        Some(at),
    ) = (b.cron, &p.rule, p.next_at)
    {
        let agent = if let Some(g) = task.executor_group_id {
            conn.query_row("SELECT json_extract(payload,'$.coordinator_agent_id') FROM chat_groups WHERE id=?1",[g.to_string()],|r|r.get::<_,String>(0))?
        } else {
            task.executor_agent_id
                .map(|id| id.to_string())
                .unwrap_or_default()
        };
        conn.execute("UPDATE scheduled_tasks SET agent_id=COALESCE(NULLIF(?2,''),agent_id),group_id=?3,
          schedule_expr=?4,timezone_offset=?5,prompt=?6,enabled=?7,next_run_at=?8,notify_channel_id=?9,updated_at=?10 WHERE id=?1",
          params![cron.to_string(),agent,task.executor_group_id.map(|v|v.to_string()),expression,timezone,prompt,p.enabled,at.to_rfc3339(),p.notify_channel_id.map(|v|v.to_string()),now.to_rfc3339()])?;
    }
    if let (Some(cid), TaskRule::Interval { seconds }, Some(at)) = (b.heart, &p.rule, p.next_at) {
        conn.execute("UPDATE conversation_heartbeats SET interval_seconds=?2,prompt=?3,enabled=?4,next_fire_at=?5,pending=0 WHERE conversation_id=?1",
            params![cid.to_string(),seconds,prompt,p.enabled,at.to_rfc3339()])?;
    }
    put(conn, id, &p, b.cron, b.heart, b.fired)
}

pub(super) fn claim(conn: &Connection, snapshot: &AssistantTask) -> AppResult<()> {
    let task = get_task_conn(conn, snapshot.id)?;
    let Some(mut p) = task.schedule.clone() else {
        return Err(AppError::Conflict("schedule was removed".into()));
    };
    let now = Utc::now();
    let b = binding(conn, task.id)?;
    if &task != snapshot
        || !p.enabled
        || task.status != AssistantTaskStatus::Open
        || b.cron.is_some()
        || b.heart.is_some()
        || !p.next_at.is_some_and(|at| at <= now)
    {
        return Err(AppError::Conflict("task schedule changed".into()));
    }
    let fired = p.next_at;
    p.next_at = match (&p.rule, fired) {
        (TaskRule::Interval { seconds }, Some(at)) => {
            Some(scheduling::next_interval(at, *seconds, now)?)
        }
        _ => p.rule.next(now)?,
    };
    put(conn, task.id, &p, None, None, fired)
}

// Manual runs never consume a timer. A claimed one-shot ends even on failure or cancellation.
pub(super) fn finish(conn: &Connection, run: Uuid) -> AppResult<()> {
    let id: Option<String> = conn
        .query_row(
            "SELECT t.id FROM assistant_task_runs r
             JOIN assistant_tasks t ON r.task_id=t.id
             JOIN assistant_task_schedules s ON s.task_id=t.id
             WHERE r.id=?1 AND r.trigger_type='scheduled' AND t.status='open'
               AND json_extract(s.config,'$.rule.kind')='once'
               AND s.fired_at IS NOT NULL AND s.next_at IS NULL",
            [run.to_string()],
            |r| r.get(0),
        )
        .optional()?;
    let Some(id) = id else { return Ok(()) };
    conn.execute(
        "UPDATE assistant_tasks SET status='done',completed_at=?1,updated_at=?1 WHERE id=?2",
        params![Utc::now().to_rfc3339(), id],
    )?;
    conn.execute(
        "UPDATE assistant_task_schedules SET next_at=NULL, fired_at=NULL,
         config=json_set(config,'$.enabled',json('false'),'$.next_at',NULL) WHERE task_id=?1",
        [id],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{AssistantTaskView, CreateConversationRequest, UpdateTaskRequest};
    use crate::storage::Store;

    #[tokio::test]
    async fn legacy_timers_migrate_once_and_keep_history_and_a_single_dispatcher() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::new(temp.path()).await.unwrap();
        let agent = store.list_agents().await.unwrap()[0].id;
        let cid = store
            .create_conversation(agent, CreateConversationRequest { title: None })
            .await
            .unwrap()
            .id;
        let cron = Uuid::new_v4();
        store.database.call(move|conn|{
            conn.execute_batch("DELETE FROM app_schema_migrations WHERE version IN (49,53);
                DROP TRIGGER task_kind_import;
                DROP INDEX idx_task_kinds;
                ALTER TABLE assistant_tasks DROP COLUMN kind;
                ALTER TABLE assistant_tasks DROP COLUMN execution_conversation_id;
                DROP TRIGGER task_executor_removed;
                DROP TRIGGER task_conversation_removed;
                DROP TRIGGER task_channel_removed;
                DROP TRIGGER task_capture_scheduled_task_executions;
                DROP TRIGGER task_capture_conversation_heartbeat_executions;
                DROP TRIGGER task_finish_scheduled_task_executions;
                DROP TRIGGER task_finish_conversation_heartbeat_executions;
                DROP TABLE assistant_task_schedules;
                ALTER TABLE assistant_task_runs DROP COLUMN trigger_type;")?;
            let now=Utc::now().to_rfc3339();
            conn.execute("INSERT INTO scheduled_tasks(id,agent_id,schedule_expr,timezone_offset,prompt,enabled,next_run_at,created_at,updated_at)
                VALUES(?1,?2,'0 9 * * *','+08:00','Daily summary',1,?3,?3,?3)",
                params![cron.to_string(),agent.to_string(),now])?;
            conn.execute("INSERT INTO scheduled_task_executions(id,task_id,conversation_id,scheduled_at,started_at,finished_at,status)
                VALUES(?1,?2,?3,?4,?4,?4,'completed')",
                params![Uuid::new_v4().to_string(),cron.to_string(),cid.to_string(),now])?;
            conn.execute("INSERT INTO conversation_heartbeats(conversation_id,agent_id,interval_seconds,prompt,enabled,next_fire_at)
                VALUES(?1,?2,600,'Monitor',0,?3)",params![cid.to_string(),agent.to_string(),now])?;
            migrate(conn)?;
            migrate(conn)?;
            super::super::tasks::migrate_kinds(conn)
        }).await.unwrap();
        let tasks = store
            .list_tasks(AssistantTaskView::All, None, 20, 0)
            .await
            .unwrap();
        assert_eq!(tasks.len(), 2);
        assert!(store.due_task_runs(Utc::now()).await.unwrap().is_empty());
        let hb = tasks.iter().find(|t| t.id != cron).unwrap();
        assert_eq!(hb.schedule.as_ref().unwrap().conversation_id, Some(cid));
        assert!(!hb.schedule.as_ref().unwrap().enabled);
        let before = Utc::now();
        store
            .database
            .call(|conn| {
                conn.execute("DELETE FROM app_schema_migrations WHERE version=51", [])?;
                migrate_automatic_plans(conn)
            })
            .await
            .unwrap();
        let timers = store.list_scheduled_tasks().await.unwrap();
        let hearts = store.list_conversation_heartbeats().await.unwrap();
        assert!(timers[0].enabled && timers[0].next_run_at > before);
        assert!(hearts[0].enabled && hearts[0].next_fire_at > before);
        let due = hearts[0].next_fire_at;
        let claimed = store
            .claim_due_heartbeats(due + Duration::seconds(607))
            .await
            .unwrap();
        assert_eq!(claimed[0].next_fire_at, due);
        let next = due + Duration::seconds(1200);
        assert_eq!(
            store.list_conversation_heartbeats().await.unwrap()[0].next_fire_at,
            next
        );
        let updated = store.find_task(&hb.seq.to_string()).await.unwrap();
        assert_eq!(updated.schedule.unwrap().next_at, Some(next));
        assert_eq!(store.task_summary().await.unwrap().automatic, 2);
        assert!(
            store
                .due_task_runs(before + Duration::days(2))
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(store.list_task_runs(cron).await.unwrap().len(), 1);
        let request: UpdateTaskRequest = serde_json::from_value(serde_json::json!({
            "schedule":{"rule":{"kind":"interval","seconds":900},"enabled":true}
        }))
        .unwrap();
        store.update_task(cron, request).await.unwrap();
        assert!(store.list_scheduled_tasks().await.unwrap().is_empty());
        assert_eq!(store.list_task_runs(cron).await.unwrap().len(), 1);
        store.delete_task(hb.id).await.unwrap();
        assert!(
            store
                .list_conversation_heartbeats()
                .await
                .unwrap()
                .is_empty()
        );
    }
}
