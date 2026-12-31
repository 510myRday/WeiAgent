use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

use crate::{
    domain::{
        CodingAgentRuntimeMode, CodingAgentThreadBinding, CodingAgentToolConfig,
        CodingAgentToolOverrides, coding_agent::CodingDelegation,
    },
    error::{AppError, AppResult},
};

use super::{sql_util::now_rfc3339, store::Store};

pub(super) fn validate_coding_agent_config(config: &CodingAgentToolConfig) -> AppResult<()> {
    if !(crate::domain::coding_agent::MIN_CODING_AGENT_TIMEOUT_SECONDS
        ..=crate::domain::coding_agent::MAX_CODING_AGENT_TIMEOUT_SECONDS)
        .contains(&config.timeout_seconds)
    {
        return Err(AppError::BadRequest(format!(
            "coding agent timeout_seconds must be between {} and {}",
            crate::domain::coding_agent::MIN_CODING_AGENT_TIMEOUT_SECONDS,
            crate::domain::coding_agent::MAX_CODING_AGENT_TIMEOUT_SECONDS
        )));
    }
    if config.enabled && config.mcp_server_id.is_none() {
        return Err(AppError::BadRequest(
            "coding agent requires a T3 Code MCP connection before it can be enabled".to_string(),
        ));
    }
    if config.runtime_mode == CodingAgentRuntimeMode::FullAccess && !config.allow_full_access {
        return Err(AppError::BadRequest(
            "coding agent full-access mode requires allow_full_access".to_string(),
        ));
    }
    for (label, value) in [
        ("project_id", config.project_id.as_deref()),
        (
            "provider_instance_id",
            config.provider_instance_id.as_deref(),
        ),
        ("model", config.model.as_deref()),
    ] {
        if let Some(value) = value {
            let value = value.trim();
            if value.is_empty()
                || value.chars().count()
                    > crate::domain::coding_agent::MAX_CODING_AGENT_SELECTOR_CHARS
            {
                return Err(AppError::BadRequest(format!(
                    "coding agent {label} must contain 1 to {} characters",
                    crate::domain::coding_agent::MAX_CODING_AGENT_SELECTOR_CHARS
                )));
            }
        }
    }
    Ok(())
}

pub(super) fn read_coding_agent_config_conn(conn: &Connection) -> AppResult<CodingAgentToolConfig> {
    let config_json: Option<String> = conn
        .query_row(
            "SELECT config_json FROM coding_agent_tool_settings
             WHERE scope_type = 'default' AND scope_id = 'default'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    let Some(config_json) = config_json else {
        return Ok(CodingAgentToolConfig::default());
    };
    let config = serde_json::from_str(&config_json)
        .map_err(|error| AppError::Database(format!("invalid coding agent config: {error}")))?;
    validate_coding_agent_config(&config)?;
    Ok(config)
}

pub(super) fn read_coding_agent_overrides_conn(
    conn: &Connection,
    agent_id: Uuid,
) -> AppResult<CodingAgentToolOverrides> {
    let config_json: Option<String> = conn
        .query_row(
            "SELECT config_json FROM coding_agent_tool_settings
             WHERE scope_type = 'agent' AND scope_id = ?1",
            [agent_id.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    let Some(config_json) = config_json else {
        return Ok(CodingAgentToolOverrides::default());
    };
    serde_json::from_str(&config_json).map_err(|error| {
        AppError::Database(format!("invalid coding agent agent overrides: {error}"))
    })
}

pub(super) fn write_coding_agent_config_conn(
    conn: &Connection,
    config: &CodingAgentToolConfig,
) -> AppResult<()> {
    validate_coding_agent_config(config)?;
    write_coding_agent_row(conn, "default", "default", &serde_json::to_string(config)?)
}

pub(super) fn write_coding_agent_overrides_conn(
    conn: &Connection,
    agent_id: Uuid,
    overrides: &CodingAgentToolOverrides,
) -> AppResult<()> {
    write_coding_agent_row(
        conn,
        "agent",
        &agent_id.to_string(),
        &serde_json::to_string(overrides)?,
    )
}

fn write_coding_agent_row(
    conn: &Connection,
    scope_type: &str,
    scope_id: &str,
    config_json: &str,
) -> AppResult<()> {
    conn.execute(
        "INSERT INTO coding_agent_tool_settings(scope_type, scope_id, config_json, updated_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(scope_type, scope_id) DO UPDATE SET
             config_json = excluded.config_json,
             updated_at = excluded.updated_at",
        params![scope_type, scope_id, config_json, now_rfc3339()],
    )?;
    Ok(())
}

impl Store {
    pub(crate) async fn clear_removed_coding_project(
        &self,
        server_id: Uuid,
        project_id: &str,
    ) -> AppResult<()> {
        let _guard = self.tool_settings_lock.lock().await;
        let project_id = project_id.to_owned();
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                let default_server = read_coding_agent_config_conn(&tx)?
                    .mcp_server_id
                    .map(|id| id.to_string());
                // An explicit null selects automatic mode instead of inheriting a different project.
                tx.execute(
                    "UPDATE coding_agent_tool_settings
                     SET config_json = json_set(config_json, '$.project_id', NULL), updated_at = ?1
                     WHERE json_extract(config_json, '$.project_id') = ?2
                       AND COALESCE(json_extract(config_json, '$.mcp_server_id'), ?3) = ?4",
                    params![
                        now_rfc3339(),
                        project_id,
                        default_server,
                        server_id.to_string()
                    ],
                )?;
                tx.execute(
                    "DELETE FROM coding_agent_threads WHERE mcp_server_id = ?1 AND project_id = ?2",
                    params![server_id.to_string(), project_id],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await
    }

    pub async fn read_coding_agent_thread(
        &self,
        conversation_id: Uuid,
        mcp_server_id: Uuid,
        project_id: &str,
    ) -> AppResult<Option<CodingAgentThreadBinding>> {
        let project_id = project_id.to_string();
        self.database
            .call(move |conn| {
                conn.query_row(
                    "SELECT project_id, thread_id, title, last_run_id, last_status
                     FROM coding_agent_threads
                     WHERE conversation_id = ?1 AND mcp_server_id = ?2 AND project_id = ?3",
                    params![
                        conversation_id.to_string(),
                        mcp_server_id.to_string(),
                        project_id
                    ],
                    |row| {
                        Ok(CodingAgentThreadBinding {
                            conversation_id,
                            mcp_server_id,
                            project_id: row.get(0)?,
                            thread_id: row.get(1)?,
                            title: row.get(2)?,
                            last_run_id: row.get(3)?,
                            last_status: row.get(4)?,
                        })
                    },
                )
                .optional()
                .map_err(AppError::from)
            })
            .await
    }

    pub async fn upsert_coding_agent_thread(
        &self,
        binding: &CodingAgentThreadBinding,
    ) -> AppResult<()> {
        let binding = binding.clone();
        self.database
            .call(move |conn| {
                let now = Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO coding_agent_threads (
                        conversation_id, mcp_server_id, project_id, thread_id, title,
                        last_run_id, last_status, created_at, updated_at
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)
                     ON CONFLICT(conversation_id, mcp_server_id, project_id) DO UPDATE SET
                        thread_id = excluded.thread_id,
                        title = excluded.title,
                        last_run_id = excluded.last_run_id,
                        last_status = excluded.last_status,
                        updated_at = excluded.updated_at",
                    params![
                        binding.conversation_id.to_string(),
                        binding.mcp_server_id.to_string(),
                        binding.project_id,
                        binding.thread_id,
                        binding.title,
                        binding.last_run_id,
                        binding.last_status,
                        now,
                    ],
                )?;
                Ok(())
            })
            .await
    }

    #[cfg(test)]
    pub async fn delete_coding_agent_thread(
        &self,
        conversation_id: Uuid,
        mcp_server_id: Uuid,
        project_id: &str,
    ) -> AppResult<bool> {
        let project_id = project_id.to_string();
        self.database
            .call(move |conn| {
                let changed = conn.execute(
                    "DELETE FROM coding_agent_threads
                     WHERE conversation_id = ?1 AND mcp_server_id = ?2 AND project_id = ?3",
                    params![
                        conversation_id.to_string(),
                        mcp_server_id.to_string(),
                        project_id
                    ],
                )?;
                Ok(changed > 0)
            })
            .await
    }
}

impl Store {
    pub(crate) async fn delegation_attachments(
        &self,
        conversation: Uuid,
        message: Uuid,
    ) -> AppResult<Vec<crate::domain::ImageAttachment>> {
        self.database.read(move |conn| {
            let raw: String = conn.query_row(
                "SELECT attachments_json FROM conversation_messages WHERE conversation_id=?1 AND id=?2 AND role='user'",
                params![conversation.to_string(), message.to_string()], |row| row.get(0),
            ).optional()?.ok_or(AppError::NotFound)?;
            super::image_blobs::read_images(conn, &message.to_string(), &raw)
        }).await
    }

    pub async fn enqueue_delegation(
        &self,
        mut job: CodingDelegation,
    ) -> AppResult<CodingDelegation> {
        self.database.call(move |conn| {
            let tx = conn.transaction()?;
            let message = job.message_id.to_string();
            let previous: Option<String> = tx.query_row(
                "SELECT data FROM coding_delegations WHERE message_id=?1 AND conversation_id=?2",
                params![message,job.conversation_id.to_string()], |row| row.get(0),
            ).optional()?;
            if let Some(value) = &previous {
                let prior: CodingDelegation = serde_json::from_str(value)?;
                if !prior.can_retry_attachments() || prior.agent_id != job.agent_id {
                    return Ok(prior);
                }
                // No launch/send was attempted. Reuse the message's slot but
                // invalidate any stale worker snapshot of the failed attempt.
                job.id = prior.id;
                job.revision = prior.revision + 1;
            }
            if let Some(thread) = &job.thread_id && !job.queued_turn {
                let busy: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM coding_delegations WHERE pending=1 AND id<>?3
                     AND json_extract(data,'$.server_id')=?1 AND json_extract(data,'$.thread_id')=?2)",
                    params![job.server_id.to_string(), thread, job.id.to_string()], |row| row.get(0),
                )?;
                if busy {
                    return Err(AppError::Conflict("Wait for the previous task on this thread".into()));
                }
            }
            tx.execute(
                if previous.is_some() {
                    "UPDATE coding_delegations SET pending=1,data=?4,created_at=?5
                     WHERE id=?1 AND conversation_id=?2 AND message_id=?3"
                } else {
                    "INSERT INTO coding_delegations(id,conversation_id,message_id,pending,data,created_at)
                     VALUES(?1,?2,?3,1,?4,?5)"
                },
                params![job.id.to_string(), job.conversation_id.to_string(), message,
                    serde_json::to_string(&job)?,job.created_at.to_rfc3339()],
            )?;
            tx.commit()?;
            Ok(job)
        }).await
    }

    pub async fn delegation(&self, conversation: Uuid, id: Uuid) -> AppResult<CodingDelegation> {
        self.database
            .call(move |conn| {
                let data: String = conn
                    .query_row(
                        "SELECT data FROM coding_delegations WHERE conversation_id=?1 AND id=?2",
                        params![conversation.to_string(), id.to_string()],
                        |r| r.get(0),
                    )
                    .optional()?
                    .ok_or(AppError::NotFound)?;
                Ok(serde_json::from_str(&data)?)
            })
            .await
    }

    pub async fn delegations(
        &self,
        conversation: Option<Uuid>,
        pending: bool,
    ) -> AppResult<Vec<CodingDelegation>> {
        self.database.call(move |conn| {
            let sql = if pending {
                "SELECT data FROM coding_delegations WHERE pending=1 ORDER BY created_at"
            } else if conversation.is_some() {
                "SELECT data FROM coding_delegations WHERE conversation_id=?1 ORDER BY created_at DESC LIMIT 100"
            } else {
                "SELECT data FROM coding_delegations ORDER BY created_at DESC LIMIT 20"
            };
            let mut stmt = conn.prepare(sql)?;
            let filter = conversation.filter(|_| !pending).map(|id| id.to_string());
            let mut rows = stmt.query(rusqlite::params_from_iter(filter))?;
            let mut jobs = Vec::new();
            while let Some(row) = rows.next()? {
                jobs.push(serde_json::from_str(&row.get::<_, String>(0)?)?);
            }
            Ok(jobs)
        }).await
    }

    /// The worker owns T3 communication. Wait for its durable result without
    /// polling the database or requesting another model turn.
    pub(crate) async fn wait_for_delegation(
        &self,
        conversation: Uuid,
        id: Uuid,
    ) -> AppResult<CodingDelegation> {
        loop {
            // Register before reading so a completion during the read cannot be lost.
            let finished = self.delegation_finished.notified();
            let job = self.delegation(conversation, id).await?;
            if job.terminal() {
                return Ok(job);
            }
            finished.await;
        }
    }

    // A late poll must never overwrite an answer or cancellation.
    pub async fn save_delegation(&self, job: &mut CodingDelegation) -> AppResult<()> {
        let finished = self.delegation_finished.clone();
        let rev = job.revision;
        let mut next = job.clone();
        next.revision += 1;
        next.updated_at = Utc::now();
        *job = self
            .database
            .call(move |conn| {
                let changed = conn.execute(
                    "UPDATE coding_delegations SET data=?1,pending=?2
                 WHERE id=?3 AND json_extract(data,'$.revision')=?4",
                    params![
                        serde_json::to_string(&next)?,
                        !next.notified,
                        next.id.to_string(),
                        rev
                    ],
                )?;
                if changed != 1 {
                    return Err(AppError::Conflict(
                        "Delegation has changed. Refresh to continue.".into(),
                    ));
                }
                if next.terminal() && !next.notified {
                    finished.notify_waiters();
                }
                Ok(next)
            })
            .await?;
        Ok(())
    }
}
