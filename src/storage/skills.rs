use std::collections::HashMap;

use rusqlite::{Connection, params};
use uuid::Uuid;

use crate::{
    domain::{SkillOverride, SkillOverrides},
    error::{AppError, AppResult},
};

use super::{
    sql_util::now_rfc3339,
    store::Store,
};

const SKILLS_SCHEMA_VERSION: i64 = 18;
const SKILL_GROUPS_SCHEMA_VERSION: i64 = 20;
const SKILL_PROXY_SCHEMA_VERSION: i64 = 21;

pub const BUILTIN_SKILL_GROUP_ID: &str = "builtin";
pub const BUILTIN_SKILL_GROUP_NAME: &str = "内置";
pub const BUILTIN_WEIAGENT_CLI_SKILL_NAME: &str = "weiagentcli";

#[derive(Debug, Clone)]
pub struct SkillGroupRecord {
    pub id: String,
    pub name: String,
    pub sort_order: i64,
}

#[derive(Debug, Clone)]
pub struct SkillGroupAssignment {
    pub skill_name: String,
    pub group_id: Option<String>,
    pub sort_order: i64,
}

impl Store {
    pub(super) async fn initialize_skill_settings(&self) -> AppResult<()> {
        self.database.call(|conn| {
            conn.execute_batch("CREATE TABLE IF NOT EXISTS app_schema_migrations (version INTEGER PRIMARY KEY NOT NULL, name TEXT NOT NULL, applied_at TEXT NOT NULL);")?;
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS skill_agent_overrides (
                    agent_id TEXT NOT NULL,
                    skill_name TEXT NOT NULL,
                    enabled INTEGER NOT NULL CHECK (enabled IN (0, 1)),
                    PRIMARY KEY (agent_id, skill_name)
                 ) WITHOUT ROWID;
                 CREATE TABLE IF NOT EXISTS skill_icons (
                    skill_name TEXT PRIMARY KEY NOT NULL,
                    icon_url TEXT NOT NULL
                 ) WITHOUT ROWID;
                 CREATE TABLE IF NOT EXISTS skill_sources (
                    skill_name TEXT PRIMARY KEY NOT NULL,
                    source_url TEXT NOT NULL
                 ) WITHOUT ROWID;
                 CREATE TABLE IF NOT EXISTS skill_proxy_settings (
                    skill_name TEXT PRIMARY KEY NOT NULL,
                    icon_proxy_url TEXT,
                    update_proxy_url TEXT
                 ) WITHOUT ROWID;
                 CREATE TABLE IF NOT EXISTS skill_groups (
                    id TEXT PRIMARY KEY NOT NULL,
                    name TEXT NOT NULL COLLATE NOCASE UNIQUE,
                    sort_order INTEGER NOT NULL,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL
                 ) WITHOUT ROWID;
                 CREATE TABLE IF NOT EXISTS skill_group_assignments (
                    skill_name TEXT PRIMARY KEY NOT NULL,
                    group_id TEXT,
                    sort_order INTEGER NOT NULL,
                    FOREIGN KEY (group_id) REFERENCES skill_groups(id) ON DELETE SET NULL
                 ) WITHOUT ROWID;
                 CREATE INDEX IF NOT EXISTS idx_skill_agent_overrides_agent ON skill_agent_overrides(agent_id);
                 CREATE INDEX IF NOT EXISTS idx_skill_group_assignments_group ON skill_group_assignments(group_id, sort_order);",
            )?;
            let now = now_rfc3339();
            conn.execute(
                "INSERT OR IGNORE INTO app_schema_migrations(version, name, applied_at) VALUES (?1, ?2, ?3)",
                params![17_i64, "skills_v1", now.clone()],
            )?;
            conn.execute(
                "INSERT OR IGNORE INTO app_schema_migrations(version, name, applied_at) VALUES (?1, ?2, ?3)",
                params![SKILLS_SCHEMA_VERSION, "skills_v2", now],
            )?;
            conn.execute(
                "INSERT OR IGNORE INTO app_schema_migrations(version, name, applied_at) VALUES (?1, ?2, ?3)",
                params![SKILL_GROUPS_SCHEMA_VERSION, "skills_groups_v1", now_rfc3339()],
            )?;
            conn.execute(
                "INSERT OR IGNORE INTO app_schema_migrations(version, name, applied_at) VALUES (?1, ?2, ?3)",
                params![SKILL_PROXY_SCHEMA_VERSION, "skills_proxy_v1", now_rfc3339()],
            )?;
            Ok(())
        }).await
    }

    pub async fn list_skill_groups(&self) -> AppResult<Vec<SkillGroupRecord>> {
        let _guard = self.skill_lock.lock().await;
        self.database.call(|conn| {
            let mut stmt = conn.prepare("SELECT id, name, sort_order FROM skill_groups ORDER BY sort_order, name COLLATE NOCASE")?;
            let rows = stmt.query_map([], |row| Ok(SkillGroupRecord {
                id: row.get(0)?, name: row.get(1)?, sort_order: row.get(2)?,
            }))?.collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        }).await
    }

    pub async fn ensure_builtin_skill_group(&self) -> AppResult<()> {
        let _guard = self.skill_lock.lock().await;
        self.database
            .call(|conn| {
                let tx = conn.transaction()?;
                let now = now_rfc3339();
                tx.execute(
                    "INSERT OR IGNORE INTO skill_groups(id, name, sort_order, created_at, updated_at) VALUES (?1, ?2, 0, ?3, ?3)",
                    params![BUILTIN_SKILL_GROUP_ID, BUILTIN_SKILL_GROUP_NAME, now],
                )?;
                tx.execute(
                    "UPDATE skill_groups SET name = ?1, sort_order = 0, updated_at = ?2 WHERE id = ?3",
                    params![BUILTIN_SKILL_GROUP_NAME, now_rfc3339(), BUILTIN_SKILL_GROUP_ID],
                )?;
                let mut statement = tx.prepare(
                    "SELECT id FROM skill_groups WHERE id <> ?1 ORDER BY sort_order, name COLLATE NOCASE",
                )?;
                let ids = statement
                    .query_map([BUILTIN_SKILL_GROUP_ID], |row| row.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                drop(statement);
                for (index, id) in ids.iter().enumerate() {
                    tx.execute(
                        "UPDATE skill_groups SET sort_order = ?1, updated_at = ?2 WHERE id = ?3",
                        params![(index + 1) as i64, now_rfc3339(), id],
                    )?;
                }
                tx.commit()?;
                Ok(())
            })
            .await
    }

    pub async fn create_skill_group(&self, name: &str) -> AppResult<SkillGroupRecord> {
        let _guard = self.skill_lock.lock().await;
        let name = name.trim().to_string();
        let id = Uuid::new_v4().to_string();
        self.database.call(move |conn| {
            if name.is_empty() { return Err(AppError::BadRequest("group name is required".to_string())); }
            let exists: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM skill_groups WHERE name = ?1 COLLATE NOCASE)", [&name], |row| row.get(0))?;
            if exists { return Err(AppError::Conflict("a group with this name already exists".to_string())); }
            let next_order: i64 = conn.query_row("SELECT COALESCE(MAX(sort_order), -1) + 1 FROM skill_groups", [], |row| row.get(0))?;
            let now = now_rfc3339();
            conn.execute("INSERT INTO skill_groups(id, name, sort_order, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)", params![id, name, next_order, now])?;
            Ok(SkillGroupRecord { id, name, sort_order: next_order })
        }).await
    }

    pub async fn rename_skill_group(&self, id: &str, name: &str) -> AppResult<()> {
        let _guard = self.skill_lock.lock().await;
        let id = id.trim().to_string();
        let name = name.trim().to_string();
        self.database.call(move |conn| {
            if id == BUILTIN_SKILL_GROUP_ID {
                return Err(AppError::BadRequest("the built-in Skill group cannot be renamed".to_string()));
            }
            if name.is_empty() { return Err(AppError::BadRequest("group name is required".to_string())); }
            let exists: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM skill_groups WHERE name = ?1 COLLATE NOCASE AND id <> ?2)", params![name, id], |row| row.get(0))?;
            if exists { return Err(AppError::Conflict("a group with this name already exists".to_string())); }
            let changed = conn.execute("UPDATE skill_groups SET name = ?1, updated_at = ?2 WHERE id = ?3", params![name, now_rfc3339(), id])?;
            if changed == 0 { return Err(rusqlite::Error::QueryReturnedNoRows.into()); }
            Ok(())
        }).await
    }

    pub async fn delete_skill_group(&self, id: &str) -> AppResult<()> {
        let _guard = self.skill_lock.lock().await;
        let id = id.trim().to_string();
        self.database.call(move |conn| {
            if id == BUILTIN_SKILL_GROUP_ID {
                return Err(AppError::BadRequest("the built-in Skill group cannot be deleted".to_string()));
            }
            let tx = conn.transaction()?;
            tx.execute("UPDATE skill_group_assignments SET group_id = NULL, sort_order = 0 WHERE group_id = ?1", [&id])?;
            let changed = tx.execute("DELETE FROM skill_groups WHERE id = ?1", [&id])?;
            if changed == 0 { return Err(rusqlite::Error::QueryReturnedNoRows.into()); }
            tx.commit()?;
            Ok(())
        }).await
    }

    pub async fn reorder_skill_groups(&self, ids: &[String]) -> AppResult<()> {
        let _guard = self.skill_lock.lock().await;
        let ids = ids.to_vec();
        self.database
            .call(move |conn| {
                if ids.first().map(String::as_str) != Some(BUILTIN_SKILL_GROUP_ID) {
                    return Err(AppError::BadRequest(
                        "the built-in Skill group must remain first".to_string(),
                    ));
                }
                let tx = conn.transaction()?;
                for (index, id) in ids.iter().enumerate() {
                    tx.execute(
                        "UPDATE skill_groups SET sort_order = ?1, updated_at = ?2 WHERE id = ?3",
                        params![index as i64, now_rfc3339(), id],
                    )?;
                }
                tx.commit()?;
                Ok(())
            })
            .await
    }

    pub async fn read_skill_group_assignments(&self) -> AppResult<Vec<SkillGroupAssignment>> {
        let _guard = self.skill_lock.lock().await;
        self.database.call(|conn| {
            let mut stmt = conn.prepare("SELECT skill_name, group_id, sort_order FROM skill_group_assignments ORDER BY sort_order, skill_name COLLATE NOCASE")?;
            let rows = stmt.query_map([], |row| Ok(SkillGroupAssignment {
                skill_name: row.get(0)?, group_id: row.get(1)?, sort_order: row.get(2)?,
            }))?.collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        }).await
    }

    pub async fn ensure_skill_group_assignments(&self, skill_names: &[String]) -> AppResult<()> {
        let _guard = self.skill_lock.lock().await;
        let skill_names = skill_names.to_vec();
        self.database.call(move |conn| {
            let tx = conn.transaction()?;
            for name in skill_names {
                tx.execute(
                    "INSERT OR IGNORE INTO skill_group_assignments(skill_name, group_id, sort_order) VALUES (?1, NULL, 0)",
                    [name.trim().to_ascii_lowercase()],
                )?;
            }
            tx.commit()?;
            Ok(())
        }).await
    }

    pub async fn set_skill_group(&self, skill_name: &str, group_id: Option<&str>) -> AppResult<()> {
        self.set_skill_group_with_attachments(skill_name, group_id, &[])
            .await
    }

    pub(crate) async fn set_skill_group_with_attachments(
        &self,
        skill_name: &str,
        group_id: Option<&str>,
        attached: &[String],
    ) -> AppResult<()> {
        let skill_name = skill_name.trim().to_ascii_lowercase();
        if skill_name == BUILTIN_WEIAGENT_CLI_SKILL_NAME && group_id != Some(BUILTIN_SKILL_GROUP_ID)
        {
            return Err(AppError::BadRequest(
                "the built-in weiagentcli Skill must remain in the built-in group".to_string(),
            ));
        }
        if group_id == Some(BUILTIN_SKILL_GROUP_ID)
            && (skill_name != BUILTIN_WEIAGENT_CLI_SKILL_NAME || !attached.is_empty())
        {
            return Err(AppError::BadRequest(
                "only the built-in weiagentcli Skill can belong to the built-in group".to_string(),
            ));
        }
        let group_id = group_id.map(str::to_string);
        let mut attached = attached
            .iter()
            .map(|name| name.trim().to_ascii_lowercase())
            .filter(|name| name != BUILTIN_WEIAGENT_CLI_SKILL_NAME && name != &skill_name)
            .collect::<Vec<_>>();
        attached.sort_unstable();
        attached.dedup();
        let _guard = self.skill_lock.lock().await;
        self.database.call(move |conn| {
            let tx = conn.transaction()?;
            let mut next_order = 0_i64;
            if let Some(id) = group_id.as_deref() {
                let exists: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM skill_groups WHERE id = ?1)",
                    [id], |row| row.get(0),
                )?;
                if !exists {
                    return Err(AppError::NotFound);
                }
                next_order = tx.query_row(
                    "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM skill_group_assignments WHERE group_id = ?1",
                    [id], |row| row.get(0),
                )?;
            }
            // Keep the current position on updates. A new import appends its source first.
            next_order += tx.execute(
                "INSERT INTO skill_group_assignments(skill_name, group_id, sort_order) VALUES (?1, ?2, ?3)
                 ON CONFLICT(skill_name) DO UPDATE SET group_id = excluded.group_id, sort_order = excluded.sort_order
                 WHERE skill_group_assignments.group_id IS NOT excluded.group_id",
                params![skill_name, group_id, next_order],
            )? as i64;
            if let Some(id) = group_id.as_deref() {
                // A catalog refresh may already have created an ungrouped row.
                // Never move an attachment out of a user-selected group.
                let mut assign = tx.prepare(
                    "INSERT INTO skill_group_assignments(skill_name, group_id, sort_order) VALUES (?1, ?2, ?3)
                     ON CONFLICT(skill_name) DO UPDATE SET group_id = excluded.group_id, sort_order = excluded.sort_order
                     WHERE skill_group_assignments.group_id IS NULL",
                )?;
                for name in attached {
                    next_order += assign.execute(params![name, id, next_order])? as i64;
                }
            }
            tx.commit()?;
            Ok(())
        }).await
    }

    pub async fn reorder_skill_group_items(
        &self,
        group_id: Option<&str>,
        skill_names: &[String],
    ) -> AppResult<()> {
        let _guard = self.skill_lock.lock().await;
        let group_id = group_id.map(str::to_string);
        let skill_names = skill_names.to_vec();
        self.database.call(move |conn| {
            if group_id.as_deref() == Some(BUILTIN_SKILL_GROUP_ID) {
                return Err(AppError::BadRequest("the built-in Skill group order cannot be changed".to_string()));
            }
            let tx = conn.transaction()?;
            for (index, name) in skill_names.iter().enumerate() {
                let normalized_name = name.trim().to_ascii_lowercase();
                if normalized_name == BUILTIN_WEIAGENT_CLI_SKILL_NAME
                    && group_id.as_deref() != Some(BUILTIN_SKILL_GROUP_ID)
                {
                    return Err(AppError::BadRequest("the built-in weiagentcli Skill must remain in the built-in group".to_string()));
                }
                if group_id.as_deref() == Some(BUILTIN_SKILL_GROUP_ID)
                    && normalized_name != BUILTIN_WEIAGENT_CLI_SKILL_NAME
                {
                    return Err(AppError::BadRequest("only the built-in weiagentcli Skill can belong to the built-in group".to_string()));
                }
                tx.execute("INSERT INTO skill_group_assignments(skill_name, group_id, sort_order) VALUES (?1, ?2, ?3) ON CONFLICT(skill_name) DO UPDATE SET group_id = excluded.group_id, sort_order = excluded.sort_order", params![normalized_name, group_id, index as i64])?;
            }
            tx.commit()?;
            Ok(())
        }).await
    }

    pub async fn read_skill_icons(&self) -> AppResult<HashMap<String, String>> {
        let _guard = self.skill_lock.lock().await;
        self.database
            .call(|conn| {
                let mut statement = conn.prepare("SELECT skill_name, icon_url FROM skill_icons")?;
                let rows = statement
                    .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                    .collect::<Result<HashMap<String, String>, _>>()?;
                Ok(rows)
            })
            .await
    }

    pub async fn update_skill_icon(&self, name: &str, icon_url: Option<String>) -> AppResult<()> {
        let _guard = self.skill_lock.lock().await;
        let name = name.trim().to_ascii_lowercase();
        self.database
            .call(move |conn| {
                if let Some(icon_url) = icon_url.filter(|value| !value.trim().is_empty()) {
                    conn.execute(
                        "INSERT INTO skill_icons(skill_name, icon_url) VALUES (?1, ?2)
                         ON CONFLICT(skill_name) DO UPDATE SET icon_url = excluded.icon_url",
                        params![name, icon_url.trim()],
                    )?;
                } else {
                    conn.execute("DELETE FROM skill_icons WHERE skill_name = ?1", [name])?;
                }
                Ok(())
            })
            .await
    }

    pub async fn read_skill_sources(&self) -> AppResult<HashMap<String, String>> {
        let _guard = self.skill_lock.lock().await;
        self.database
            .call(|conn| {
                let mut statement =
                    conn.prepare("SELECT skill_name, source_url FROM skill_sources")?;
                let rows = statement
                    .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                    .collect::<Result<HashMap<String, String>, _>>()?;
                Ok(rows)
            })
            .await
    }

    pub async fn update_skill_source(
        &self,
        name: &str,
        source_url: Option<String>,
    ) -> AppResult<()> {
        let _guard = self.skill_lock.lock().await;
        let name = name.trim().to_ascii_lowercase();
        self.database
            .call(move |conn| {
                if let Some(source_url) = source_url.filter(|value| !value.trim().is_empty()) {
                    conn.execute(
                        "INSERT INTO skill_sources(skill_name, source_url) VALUES (?1, ?2)
                         ON CONFLICT(skill_name) DO UPDATE SET source_url = excluded.source_url",
                        params![name, source_url.trim()],
                    )?;
                } else {
                    conn.execute("DELETE FROM skill_sources WHERE skill_name = ?1", [name])?;
                }
                Ok(())
            })
            .await
    }

    pub async fn read_skill_proxies(
        &self,
    ) -> AppResult<HashMap<String, (Option<String>, Option<String>)>> {
        let _guard = self.skill_lock.lock().await;
        self.database
            .call(|conn| {
                let mut statement = conn.prepare(
                    "SELECT skill_name, icon_proxy_url, update_proxy_url FROM skill_proxy_settings",
                )?;
                let rows = statement
                    .query_map([], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            (
                                row.get::<_, Option<String>>(1)?,
                                row.get::<_, Option<String>>(2)?,
                            ),
                        ))
                    })?
                    .collect::<Result<HashMap<String, (Option<String>, Option<String>)>, _>>()?;
                Ok(rows)
            })
            .await
    }

    pub async fn update_skill_proxies(
        &self,
        name: &str,
        icon_proxy_url: Option<String>,
        update_proxy_url: Option<String>,
    ) -> AppResult<()> {
        let _guard = self.skill_lock.lock().await;
        let name = name.trim().to_ascii_lowercase();
        self.database
            .call(move |conn| {
                if icon_proxy_url.is_some() || update_proxy_url.is_some() {
                    conn.execute(
                        "INSERT INTO skill_proxy_settings(skill_name, icon_proxy_url, update_proxy_url) VALUES (?1, ?2, ?3)
                         ON CONFLICT(skill_name) DO UPDATE SET icon_proxy_url = excluded.icon_proxy_url, update_proxy_url = excluded.update_proxy_url",
                        params![name, icon_proxy_url, update_proxy_url],
                    )?;
                } else {
                    conn.execute("DELETE FROM skill_proxy_settings WHERE skill_name = ?1", [&name])?;
                }
                Ok(())
            })
            .await
    }

    pub async fn delete_skill_metadata(&self, name: &str) -> AppResult<()> {
        let _guard = self.skill_lock.lock().await;
        let name = name.trim().to_ascii_lowercase();
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                tx.execute(
                    "DELETE FROM skill_agent_overrides WHERE skill_name = ?1",
                    [&name],
                )?;
                tx.execute("DELETE FROM skill_icons WHERE skill_name = ?1", [&name])?;
                tx.execute(
                    "DELETE FROM skill_proxy_settings WHERE skill_name = ?1",
                    [&name],
                )?;
                tx.execute("DELETE FROM skill_sources WHERE skill_name = ?1", [&name])?;
                tx.execute(
                    "DELETE FROM skill_group_assignments WHERE skill_name = ?1",
                    [&name],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await
    }

    pub async fn read_skill_agent_overrides(&self, agent_id: Uuid) -> AppResult<SkillOverrides> {
        let _guard = self.skill_lock.lock().await;
        self.database
            .call(move |conn| read_agent_overrides_conn(conn, agent_id))
            .await
    }

    pub async fn update_skill_agent_overrides(
        &self,
        agent_id: Uuid,
        overrides: SkillOverrides,
    ) -> AppResult<()> {
        let _guard = self.skill_lock.lock().await;
        self.database.call(move |conn| {
            let tx = conn.transaction()?;
            tx.execute("DELETE FROM skill_agent_overrides WHERE agent_id = ?1", [agent_id.to_string()])?;
            for item in overrides.skills {
                let name = item.name.trim().to_ascii_lowercase();
                if name == BUILTIN_WEIAGENT_CLI_SKILL_NAME || item.enabled != Some(true) {
                    continue;
                }
                tx.execute(
                    "INSERT INTO skill_agent_overrides(agent_id, skill_name, enabled) VALUES (?1, ?2, 1)",
                    params![agent_id.to_string(), name],
                )?;
            }
            tx.commit()?;
            Ok(())
        }).await
    }

    pub async fn cleanup_skill_orphans(&self, names: &[String]) -> AppResult<()> {
        let _guard = self.skill_lock.lock().await;
        let names = names.to_vec();
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                for name in names {
                    tx.execute(
                        "DELETE FROM skill_agent_overrides WHERE skill_name = ?1",
                        [name],
                    )?;
                }
                tx.commit()?;
                Ok(())
            })
            .await
    }
}

fn read_agent_overrides_conn(conn: &Connection, agent_id: Uuid) -> AppResult<SkillOverrides> {
    let agent_id = agent_id.to_string();
    let mut skills = Vec::new();
    let mut stmt = conn.prepare("SELECT skill_name, enabled FROM skill_agent_overrides WHERE agent_id = ?1 ORDER BY skill_name")?;
    for row in stmt.query_map([agent_id], |row| {
        Ok(SkillOverride {
            name: row.get(0)?,
            enabled: Some(row.get::<_, bool>(1)?),
        })
    })? {
        skills.push(row?);
    }
    Ok(SkillOverrides { skills })
}
