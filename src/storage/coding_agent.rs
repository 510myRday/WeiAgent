use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

use crate::{
    domain::{
        CodingAgentRuntimeMode, CodingAgentThreadBinding, CodingAgentToolConfig,
        CodingAgentToolOverrides,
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
    if config.provider_instance_id.is_some() != config.model.is_some() {
        return Err(AppError::BadRequest(
            "coding agent provider and model must be selected together".to_string(),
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
