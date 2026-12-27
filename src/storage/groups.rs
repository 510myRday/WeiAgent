use std::collections::HashSet;

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

use super::{
    Store, conversation_db,
    sql_util::{parse_datetime, text_column},
};
use crate::{
    domain::{
        Conversation, CreateConversationRequest, ImageAttachment,
        groups::{ChatGroup, GroupDispatch, GroupRunContext, SaveGroupRequest},
    },
    error::{AppError, AppResult},
};

pub(super) fn migrate(conn: &mut Connection) -> AppResult<()> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS chat_groups (
        id TEXT PRIMARY KEY NOT NULL, payload TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS group_conversations (
        conversation_id TEXT PRIMARY KEY REFERENCES conversations(id) ON DELETE CASCADE,
        group_id TEXT NOT NULL REFERENCES chat_groups(id) ON DELETE CASCADE);
        CREATE INDEX IF NOT EXISTS idx_group_conversations_group ON group_conversations(group_id);
        CREATE TABLE IF NOT EXISTS group_dispatches (
        id TEXT PRIMARY KEY NOT NULL,
        conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
        child_conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
        payload TEXT NOT NULL);
        CREATE INDEX IF NOT EXISTS idx_group_dispatch_conversation ON group_dispatches(conversation_id);
        CREATE INDEX IF NOT EXISTS idx_group_dispatch_status ON group_dispatches(json_extract(payload,'$.status'));
        CREATE TABLE IF NOT EXISTS group_execution_state (
        conversation_id TEXT PRIMARY KEY REFERENCES conversations(id) ON DELETE CASCADE,
        stopped INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE IF NOT EXISTS group_direct_sessions (
        conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
        agent_id TEXT NOT NULL,
        child_conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
        PRIMARY KEY(conversation_id, agent_id));")?;
    conn.execute("INSERT OR IGNORE INTO app_schema_migrations(version, name, applied_at) VALUES(29, 'group_chat_v1', ?1)", [Utc::now().to_rfc3339()])?;
    ensure_group_membership_sync(conn)?;
    Ok(())
}

const GROUP_MEMBERSHIP_SYNC_SCHEMA_VERSION: i64 = 38;

/// Groups store their members inside a JSON payload, so deleting an agent used
/// to leave stale UUIDs behind. Repair databases written before deletion-time
/// cleanup existed, then mark the migration so this only runs once.
fn ensure_group_membership_sync(conn: &mut Connection) -> AppResult<()> {
    let applied = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM app_schema_migrations WHERE version=?1)",
        [GROUP_MEMBERSHIP_SYNC_SCHEMA_VERSION],
        |row| row.get::<_, bool>(0),
    )?;
    if applied {
        return Ok(());
    }
    let tx = conn.transaction()?;
    tx.execute(
        "DELETE FROM group_direct_sessions WHERE agent_id NOT IN (SELECT id FROM agents)",
        [],
    )?;
    prune_missing_group_members(&tx)?;
    tx.execute(
        "INSERT INTO app_schema_migrations(version, name, applied_at) VALUES(?1, 'group_agent_membership_sync_v38', ?2)",
        params![
            GROUP_MEMBERSHIP_SYNC_SCHEMA_VERSION,
            Utc::now().to_rfc3339()
        ],
    )?;
    tx.commit()?;
    Ok(())
}

fn read_all_groups(conn: &Connection) -> AppResult<Vec<ChatGroup>> {
    let mut statement = conn.prepare("SELECT payload FROM chat_groups")?;
    let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
    rows.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
}

fn write_group(conn: &Connection, group: &ChatGroup) -> AppResult<()> {
    conn.execute(
        "UPDATE chat_groups SET payload=?2 WHERE id=?1",
        params![group.id.to_string(), serde_json::to_string(group)?],
    )?;
    Ok(())
}

fn ensure_not_coordinator(conn: &Connection, agent_id: Uuid) -> AppResult<()> {
    let group: Option<String> = conn
        .query_row(
            "SELECT json_extract(payload, '$.name') FROM chat_groups
             WHERE json_extract(payload, '$.coordinator_agent_id') = ?1 LIMIT 1",
            [agent_id.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(name) = group {
        return Err(AppError::Conflict(format!(
            "change the group coordinator before deleting this agent: {name}"
        )));
    }
    Ok(())
}

/// Remove an agent from every group payload and drop its cached direct
/// sessions. Called inside the same transaction that deletes the agent so a
/// group can never reference a member that no longer exists.
pub(super) fn remove_agent_from_groups_conn(conn: &Connection, agent_id: Uuid) -> AppResult<()> {
    ensure_not_coordinator(conn, agent_id)?;
    conn.execute(
        "DELETE FROM group_direct_sessions WHERE agent_id=?1",
        [agent_id.to_string()],
    )?;
    for mut group in read_all_groups(conn)? {
        let before = group.member_ids.len();
        group.member_ids.retain(|member| *member != agent_id);
        if group.member_ids.len() != before {
            group.updated_at = Utc::now();
            write_group(conn, &group)?;
        }
    }
    Ok(())
}

fn prune_missing_group_members(conn: &Connection) -> AppResult<()> {
    let existing: HashSet<String> = {
        let mut statement = conn.prepare("SELECT id FROM agents")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        rows.collect::<Result<HashSet<_>, _>>()?
    };
    for mut group in read_all_groups(conn)? {
        let before = group.member_ids.len();
        group
            .member_ids
            .retain(|member| existing.contains(&member.to_string()));
        if group.member_ids.len() != before {
            group.updated_at = Utc::now();
            write_group(conn, &group)?;
        }
    }
    Ok(())
}

pub(super) fn read_group(conn: &Connection, id: Uuid) -> AppResult<ChatGroup> {
    let json: String = conn
        .query_row(
            "SELECT payload FROM chat_groups WHERE id=?1",
            [id.to_string()],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(AppError::NotFound)?;
    Ok(serde_json::from_str(&json)?)
}

fn read_dispatch(conn: &Connection, id: Uuid) -> AppResult<GroupDispatch> {
    let json: String = conn
        .query_row(
            "SELECT payload FROM group_dispatches WHERE id=?1",
            [id.to_string()],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(AppError::NotFound)?;
    Ok(serde_json::from_str(&json)?)
}

/// Older dispatches may lack a user message id. Preserve their original
/// whole-session fallback, but never use a boundary from a different session.
fn dispatch_start(conn: &Connection, id: Uuid, start: Option<Uuid>) -> AppResult<i64> {
    conversation_db::ensure_conversation_exists(conn, id)?;
    let Some(start) = start else {
        return Ok(i64::MIN);
    };
    Ok(conn
        .query_row(
            "SELECT seq FROM conversation_messages WHERE conversation_id = ?1 AND id = ?2",
            params![id.to_string(), start.to_string()],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(i64::MIN))
}

impl Store {
    pub(crate) async fn dispatch_images(
        &self,
        id: Uuid,
        start: Option<Uuid>,
    ) -> AppResult<Vec<ImageAttachment>> {
        self.database
            .read(move |conn| {
                let start = dispatch_start(conn, id, start)?;
                let mut stmt = conn.prepare_cached(
                    "SELECT attachments_json,id FROM conversation_messages WHERE conversation_id = ?1
                 AND seq >= ?2 AND role = 'assistant' AND attachments_json <> '[]' ORDER BY seq",
                )?;
                let mut rows = stmt.query(params![id.to_string(), start])?;
                let mut images = Vec::new();
                while let Some(row) = rows.next()? {
                    let json = text_column(row, 0)?;
                    images.extend(super::image_blobs::read_images(conn, text_column(row, 1)?, json)?);
                }
                Ok(images)
            })
            .await
    }

    pub(crate) async fn dispatch_reply(
        &self,
        id: Uuid,
        start: Option<Uuid>,
    ) -> AppResult<(Option<String>, Option<DateTime<Utc>>)> {
        self.database
            .read(move |conn| {
                let start = dispatch_start(conn, id, start)?;
                let mut stmt = conn.prepare_cached(
                    "SELECT created_at, CASE WHEN tool_calls_json IS NULL THEN content END
                 FROM conversation_messages WHERE conversation_id = ?1 AND seq >= ?2
                 AND role = 'assistant' ORDER BY seq DESC",
                )?;
                let mut rows = stmt.query(params![id.to_string(), start])?;
                let mut timestamp = None;
                while let Some(row) = rows.next()? {
                    if timestamp.is_none() {
                        timestamp = Some(parse_datetime(text_column(row, 0)?, "created_at")?);
                    }
                    if let Some(content) = row.get::<_, Option<String>>(1)?
                        && !content.trim().is_empty()
                    {
                        return Ok((Some(content), timestamp));
                    }
                }
                Ok((None, timestamp))
            })
            .await
    }

    pub async fn list_groups(&self) -> AppResult<Vec<ChatGroup>> {
        self.database.read(|conn| {
            let mut stmt = conn.prepare("SELECT payload FROM chat_groups ORDER BY json_extract(payload, '$.updated_at') DESC")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
        }).await
    }

    pub async fn get_group(&self, id: Uuid) -> AppResult<ChatGroup> {
        self.database.read(move |conn| read_group(conn, id)).await
    }

    pub(crate) async fn ensure_not_group_coordinator(&self, id: Uuid) -> AppResult<()> {
        self.database
            .read(move |conn| ensure_not_coordinator(conn, id))
            .await
    }

    pub async fn save_group(
        &self,
        id: Option<Uuid>,
        request: SaveGroupRequest,
    ) -> AppResult<ChatGroup> {
        let name = request.name.trim();
        if name.is_empty() || name.chars().count() > 80 || request.member_ids.is_empty() {
            return Err(AppError::BadRequest(
                "group requires a name (1-80 characters) and at least one subagent".into(),
            ));
        }
        let name = name.to_owned();
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                let previous = id.map(|id| read_group(&tx, id)).transpose()?;
                let agents = super::agents::read_agents_conn(&tx)?;
                let coordinator_agent_id = request
                    .coordinator_agent_id
                    .or_else(|| previous.as_ref().map(|group| group.coordinator_agent_id))
                    .or_else(|| {
                        agents
                            .iter()
                            .find(|agent| agent.is_builtin)
                            .map(|agent| agent.id)
                    })
                    .ok_or(AppError::NotFound)?;
                let agent_ids: HashSet<_> = agents.iter().map(|agent| agent.id).collect();
                if !agent_ids.contains(&coordinator_agent_id) {
                    return Err(AppError::BadRequest(
                        "group coordinator must be an existing agent".into(),
                    ));
                }
                let mut seen = HashSet::new();
                let mut member_ids = Vec::new();
                for member in request.member_ids {
                    if member == coordinator_agent_id || !agent_ids.contains(&member) {
                        return Err(AppError::BadRequest(
                            "group member must be an existing non-coordinator agent".into(),
                        ));
                    }
                    if seen.insert(member) {
                        member_ids.push(member);
                    }
                }

                let now = Utc::now();
                let group = ChatGroup {
                    id: id.unwrap_or_else(Uuid::new_v4),
                    name,
                    coordinator_agent_id,
                    member_ids,
                    created_at: previous.as_ref().map_or(now, |group| group.created_at),
                    updated_at: now,
                };
                if previous.is_some_and(|old| old.coordinator_agent_id != coordinator_agent_id) {
                    // Future turns use the new agent. Keep message authors and execution history intact.
                    let ids = params![coordinator_agent_id.to_string(), group.id.to_string()];
                    tx.execute(
                        "UPDATE conversations SET agent_id=?1 WHERE id IN
                     (SELECT conversation_id FROM group_conversations WHERE group_id=?2)",
                        ids,
                    )?;
                    tx.execute(
                        "UPDATE conversation_heartbeats SET agent_id=?1 WHERE conversation_id IN
                     (SELECT conversation_id FROM group_conversations WHERE group_id=?2)",
                        ids,
                    )?;
                    tx.execute(
                        "UPDATE scheduled_tasks SET agent_id=?1 WHERE group_id=?2",
                        ids,
                    )?;
                }
                tx.execute(
                    "INSERT INTO chat_groups(id,payload) VALUES(?1,?2)
                 ON CONFLICT(id) DO UPDATE SET payload=excluded.payload",
                    params![group.id.to_string(), serde_json::to_string(&group)?],
                )?;
                tx.commit()?;
                Ok(group)
            })
            .await
    }

    pub async fn group_for_conversation(
        &self,
        conversation_id: Uuid,
    ) -> AppResult<Option<ChatGroup>> {
        self.database
            .read(move |conn| {
                let id: Option<String> = conn
                    .query_row(
                        "SELECT group_id FROM group_conversations WHERE conversation_id=?1",
                        [conversation_id.to_string()],
                        |r| r.get(0),
                    )
                    .optional()?;
                id.map(|id| {
                    read_group(
                        conn,
                        Uuid::parse_str(&id).map_err(|e| AppError::Database(e.to_string()))?,
                    )
                })
                .transpose()
            })
            .await
    }

    pub async fn group_run_context(
        &self,
        conversation_id: Uuid,
    ) -> AppResult<Option<GroupRunContext>> {
        if let Some(group) = self.group_for_conversation(conversation_id).await? {
            return Ok(Some(GroupRunContext {
                group,
                conversation_id,
                dispatch_id: None,
            }));
        }
        let dispatch = self.database.read(move |conn| {
            let json: Option<String> = conn.query_row("SELECT payload FROM group_dispatches WHERE child_conversation_id=?1 AND json_extract(payload,'$.status')='running' AND json_extract(payload,'$.direct')=0 ORDER BY rowid DESC LIMIT 1", [conversation_id.to_string()], |r| r.get(0)).optional()?;
            json.map(|json| serde_json::from_str::<GroupDispatch>(&json).map_err(AppError::from)).transpose()
        }).await?;
        if let Some(d) = dispatch {
            return Ok(Some(GroupRunContext {
                group: self.get_group(d.group_id).await?,
                conversation_id: d.conversation_id,
                dispatch_id: Some(d.id),
            }));
        }
        Ok(None)
    }

    pub async fn create_group_conversation(
        &self,
        group_id: Uuid,
        request: CreateConversationRequest,
    ) -> AppResult<Conversation> {
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                let group = read_group(&tx, group_id)?;
                let now = Utc::now();
                let conversation = Conversation {
                    id: Uuid::new_v4(),
                    agent_id: group.coordinator_agent_id,
                    title: request
                        .title
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| "New Conversation".into()),
                    message_count: 0,
                    is_pinned: false,
                    goal_mode: false,
                    context_checkpoint: None,
                    created_at: now,
                    updated_at: now,
                };
                conversation_db::create_conversation_conn(&tx, &conversation)?;
                tx.execute(
                    "INSERT INTO group_conversations(conversation_id,group_id) VALUES(?1,?2)",
                    params![conversation.id.to_string(), group_id.to_string()],
                )?;
                tx.commit()?;
                Ok(conversation)
            })
            .await
    }

    pub async fn list_group_conversations(&self, group_id: Uuid) -> AppResult<Vec<Conversation>> {
        self.database
            .read(move |conn| conversation_db::list_conversations_conn(conn, group_id, true))
            .await
    }

    pub async fn active_dispatch_counts(
        &self,
        by_group: bool,
    ) -> AppResult<std::collections::HashMap<Uuid, usize>> {
        self.database
            .read(move |conn| {
                let key = if by_group { "g.group_id" } else { "d.conversation_id" };
                let mut stmt = conn.prepare_cached(&format!(
                    "SELECT {key}, COUNT(*) FROM group_dispatches d
                     JOIN group_conversations g ON g.conversation_id=d.conversation_id
                     WHERE json_extract(d.payload,'$.status') IN ('queued','running','replied','processing')
                     GROUP BY {key}"
                ))?;
                let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, usize>(1)?)))?;
                rows.map(|row| {
                    let (key, count) = row?;
                    Ok((super::sql_util::parse_uuid(&key, "scope")?, count))
                }).collect()
            })
            .await
    }

    pub async fn insert_group_dispatch(&self, dispatch: GroupDispatch) -> AppResult<()> {
        self.database.call(move |conn| {
            conn.execute("INSERT INTO group_dispatches(id,conversation_id,child_conversation_id,payload) VALUES(?1,?2,?3,?4)", params![dispatch.id.to_string(),dispatch.conversation_id.to_string(),dispatch.child_conversation_id.to_string(),serde_json::to_string(&dispatch)?])?;
            Ok(())
        }).await
    }

    pub async fn get_group_dispatch(&self, id: Uuid) -> AppResult<GroupDispatch> {
        self.database
            .read(move |conn| read_dispatch(conn, id))
            .await
    }

    pub async fn list_group_dispatches(
        &self,
        conversation_id: Option<Uuid>,
    ) -> AppResult<Vec<GroupDispatch>> {
        self.database
            .read(move |conn| {
                let sql = if conversation_id.is_some() {
                    "SELECT payload FROM group_dispatches WHERE conversation_id=?1 ORDER BY rowid"
                } else {
                    "SELECT payload FROM group_dispatches ORDER BY rowid"
                };
                let mut stmt = conn.prepare_cached(sql)?;
                let rows = stmt.query_map(
                    rusqlite::params_from_iter(conversation_id.map(|id| id.to_string())),
                    |r| r.get::<_, String>(0),
                )?;
                rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
            })
            .await
    }

    pub async fn latest_group_dispatch_child(
        &self,
        conversation_id: Uuid,
        agent_id: Uuid,
    ) -> AppResult<Option<Uuid>> {
        self.database
            .read(move |conn| {
                let child: Option<String> = conn
                    .query_row(
                        "SELECT child_conversation_id
                         FROM group_dispatches
                         WHERE conversation_id = ?1
                           AND json_extract(payload,'$.agent_id') = ?2
                           AND json_extract(payload,'$.direct') = 0
                         ORDER BY json_extract(payload,'$.created_at') DESC, rowid DESC
                         LIMIT 1",
                        params![conversation_id.to_string(), agent_id.to_string()],
                        |row| row.get(0),
                    )
                    .optional()?;
                child
                    .map(|child| super::sql_util::parse_uuid(&child, "child_conversation_id"))
                    .transpose()
            })
            .await
    }

    pub async fn group_dispatch_for_child(
        &self,
        conversation_id: Uuid,
        child_conversation_id: Uuid,
    ) -> AppResult<Option<GroupDispatch>> {
        self.database
            .read(move |conn| {
                let payload: Option<String> = conn
                    .query_row(
                        "SELECT payload
                         FROM group_dispatches
                         WHERE conversation_id = ?1 AND child_conversation_id = ?2
                         ORDER BY rowid DESC
                         LIMIT 1",
                        params![
                            conversation_id.to_string(),
                            child_conversation_id.to_string()
                        ],
                        |row| row.get(0),
                    )
                    .optional()?;
                payload
                    .map(|payload| serde_json::from_str(&payload).map_err(AppError::from))
                    .transpose()
            })
            .await
    }

    pub async fn active_group_dispatches(&self) -> AppResult<Vec<GroupDispatch>> {
        self.database.read(|conn| {
            let mut stmt = conn.prepare("SELECT payload FROM group_dispatches WHERE json_extract(payload,'$.status') IN ('queued','running','replied','processing') ORDER BY rowid")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
        }).await
    }

    /// Compare-and-update under the database worker lock: report/cancel/poll races
    /// must never resurrect a cancelled dispatch or enqueue its result twice.
    pub async fn update_group_dispatch<F>(&self, id: Uuid, update: F) -> AppResult<GroupDispatch>
    where
        F: FnOnce(&mut GroupDispatch) + Send + 'static,
    {
        self.database
            .call(move |conn| {
                let mut dispatch = read_dispatch(conn, id)?;
                update(&mut dispatch);
                dispatch.updated_at = Utc::now();
                conn.execute(
                    "UPDATE group_dispatches SET payload=?2 WHERE id=?1",
                    params![id.to_string(), serde_json::to_string(&dispatch)?],
                )?;
                Ok(dispatch)
            })
            .await
    }

    pub async fn direct_group_session(
        &self,
        conversation_id: Uuid,
        agent_id: Uuid,
    ) -> AppResult<Uuid> {
        self.database.call(move |conn| {
            // Lookup and creation share a transaction: concurrent requests
            // must return one child without leaving unused conversations.
            let tx = conn.transaction()?;
            let existing: Option<String> = tx.query_row(
                "SELECT child_conversation_id FROM group_direct_sessions WHERE conversation_id=?1 AND agent_id=?2",
                params![conversation_id.to_string(), agent_id.to_string()],
                |row| row.get(0),
            ).optional()?;
            if let Some(id) = existing {
                return super::sql_util::parse_uuid(&id, "child_conversation_id");
            }
            let group_id: String = tx.query_row(
                "SELECT group_id FROM group_conversations WHERE conversation_id=?1",
                [conversation_id.to_string()],
                |row| row.get(0),
            ).optional()?.ok_or(AppError::NotFound)?;
            let group = read_group(&tx, super::sql_util::parse_uuid(&group_id, "group_id")?)?;
            super::agents::get_agent_conn(&tx, agent_id)?;
            let now = Utc::now();
            let child = Conversation {
                id: Uuid::new_v4(),
                agent_id,
                title: format!("[{}] @", group.name),
                message_count: 0,
                is_pinned: false,
                goal_mode: false,
                context_checkpoint: None,
                created_at: now,
                updated_at: now,
            };
            conversation_db::create_conversation_conn(&tx, &child)?;
            tx.execute(
                "INSERT INTO group_direct_sessions(conversation_id,agent_id,child_conversation_id) VALUES(?1,?2,?3)",
                params![conversation_id.to_string(), agent_id.to_string(), child.id.to_string()],
            )?;
            tx.commit()?;
            Ok(child.id)
        }).await
    }

    pub async fn set_group_stopped(&self, id: Uuid, stopped: bool) -> AppResult<()> {
        self.database.call(move |conn| {
            conn.execute("INSERT INTO group_execution_state(conversation_id,stopped) VALUES(?1,?2) ON CONFLICT(conversation_id) DO UPDATE SET stopped=excluded.stopped", params![id.to_string(),stopped])?;
            Ok(())
        }).await
    }

    pub async fn group_stopped(&self, id: Uuid) -> AppResult<bool> {
        self.database
            .read(move |conn| {
                Ok(conn
                    .query_row(
                        "SELECT stopped FROM group_execution_state WHERE conversation_id=?1",
                        [id.to_string()],
                        |r| r.get(0),
                    )
                    .optional()?
                    .unwrap_or(false))
            })
            .await
    }

    pub async fn delete_group(&self, id: Uuid) -> AppResult<()> {
        let conversations = self.list_group_conversations(id).await?;
        for conversation in conversations {
            self.delete_conversation(conversation.id).await?;
        }
        self.database
            .call(move |conn| {
                conn.execute("DELETE FROM chat_groups WHERE id=?1", [id.to_string()])?;
                Ok(())
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn concurrent_direct_session_creation_leaves_one_child() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path()).await.unwrap();
        let provider = store
            .create_model_provider(crate::test_support::provider_request("test", "test-model"))
            .await
            .unwrap();
        let agent = store
            .create_agent(crate::domain::CreateAgentRequest {
                name: "Member".into(),
                description: "Handles group tasks".into(),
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
                    name: "Team".into(),
                    coordinator_agent_id: None,
                    member_ids: vec![agent.id],
                },
            )
            .await
            .unwrap();
        let conversation = store
            .create_group_conversation(group.id, CreateConversationRequest { title: None })
            .await
            .unwrap();
        let results = futures_util::future::join_all(
            (0..16).map(|_| store.direct_group_session(conversation.id, agent.id)),
        )
        .await;
        let child = results[0].as_ref().unwrap();
        assert!(
            results
                .iter()
                .all(|result| result.as_ref().unwrap() == child)
        );
        let children = store.list_conversations(agent.id).await.unwrap();
        assert_eq!(children.len(), 1);
        assert_eq!(children[0].id, *child);
        store
            .database
            .read(|conn| {
                let mut statement = conn.prepare("PRAGMA foreign_key_check")?;
                assert!(statement.query([])?.next()?.is_none());
                Ok(())
            })
            .await
            .unwrap();
    }

    async fn test_agent(
        store: &Store,
        provider_id: Uuid,
        name: &str,
        avatar_icon: &str,
        avatar_color: &str,
    ) -> Uuid {
        store
            .create_agent(crate::domain::CreateAgentRequest {
                name: name.into(),
                description: "Group member".into(),
                model_provider_id: provider_id,
                model_id: "test-model".into(),
                avatar_icon: Some(avatar_icon.into()),
                avatar_color: Some(avatar_color.into()),
            })
            .await
            .unwrap()
            .id
    }

    #[tokio::test]
    async fn group_preserves_more_than_32_distinct_subagents() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path()).await.unwrap();
        let provider = store
            .create_model_provider(crate::test_support::provider_request("test", "test-model"))
            .await
            .unwrap();
        let mut members = Vec::new();
        for i in 0..33 {
            let name = format!("Member {i}");
            let color = format!("#{i:06x}");
            members.push(test_agent(&store, provider.id, &name, "bot", &color).await);
        }
        let mut member_ids = members.clone();
        member_ids.push(members[0]);
        let group = store
            .save_group(
                None,
                SaveGroupRequest {
                    name: "Large team".into(),
                    coordinator_agent_id: None,
                    member_ids,
                },
            )
            .await
            .unwrap();
        assert_eq!(store.get_group(group.id).await.unwrap().member_ids, members);
    }

    #[tokio::test]
    async fn changing_coordinator_reassigns_group_conversations_and_protects_the_new_lead() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path()).await.unwrap();
        let provider = store
            .create_model_provider(crate::test_support::provider_request("test", "test-model"))
            .await
            .unwrap();
        let first = test_agent(&store, provider.id, "First", "sparkles", "#3b82f6").await;
        let second = test_agent(&store, provider.id, "Second", "bot", "#22c55e").await;
        let request = |coordinator_agent_id, member| SaveGroupRequest {
            name: "Team".into(),
            coordinator_agent_id,
            member_ids: vec![member],
        };
        let group = store
            .save_group(None, request(Some(first), second))
            .await
            .unwrap();
        let conversation = store
            .create_group_conversation(group.id, CreateConversationRequest { title: None })
            .await
            .unwrap();
        assert_eq!(conversation.agent_id, first);
        for invalid in [second, Uuid::new_v4()] {
            assert!(matches!(
                store
                    .save_group(Some(group.id), request(Some(invalid), second))
                    .await,
                Err(AppError::BadRequest(_))
            ));
        }
        let unchanged = store
            .save_group(Some(group.id), request(None, second))
            .await
            .unwrap();
        assert_eq!(unchanged.coordinator_agent_id, first);
        store
            .save_group(Some(group.id), request(Some(second), first))
            .await
            .unwrap();
        assert!(matches!(
            store.delete_agent(second).await,
            Err(AppError::Conflict(_))
        ));
        store.delete_agent(first).await.unwrap();
        assert_eq!(
            store
                .get_conversation(conversation.id)
                .await
                .unwrap()
                .agent_id,
            second
        );
        assert_eq!(
            store
                .get_group(group.id)
                .await
                .unwrap()
                .coordinator_agent_id,
            second
        );
    }

    #[tokio::test]
    async fn deleting_agent_prunes_group_membership() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path()).await.unwrap();
        let provider = store
            .create_model_provider(crate::test_support::provider_request("test", "test-model"))
            .await
            .unwrap();
        let removed = test_agent(&store, provider.id, "Removed", "sparkles", "#3b82f6").await;
        let kept = test_agent(&store, provider.id, "Kept", "bot", "#22c55e").await;
        let group = store
            .save_group(
                None,
                SaveGroupRequest {
                    name: "Team".into(),
                    coordinator_agent_id: None,
                    member_ids: vec![removed, kept],
                },
            )
            .await
            .unwrap();

        store.delete_agent(removed).await.unwrap();

        let groups = store.list_groups().await.unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].member_ids, vec![kept]);
        // The settings dialog must be able to save the cleaned membership.
        store
            .save_group(
                Some(group.id),
                SaveGroupRequest {
                    name: groups[0].name.clone(),
                    coordinator_agent_id: None,
                    member_ids: groups[0].member_ids.clone(),
                },
            )
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn startup_repairs_groups_with_stale_members() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path()).await.unwrap();
        let provider = store
            .create_model_provider(crate::test_support::provider_request("test", "test-model"))
            .await
            .unwrap();
        let kept = test_agent(&store, provider.id, "Kept", "bot", "#22c55e").await;
        let group = store
            .save_group(
                None,
                SaveGroupRequest {
                    name: "Team".into(),
                    coordinator_agent_id: None,
                    member_ids: vec![kept],
                },
            )
            .await
            .unwrap();
        let mut stale = group.clone();
        stale.member_ids.push(Uuid::new_v4());
        store
            .database
            .call(move |conn| {
                conn.execute(
                    "UPDATE chat_groups SET payload=?2 WHERE id=?1",
                    params![stale.id.to_string(), serde_json::to_string(&stale)?],
                )?;
                conn.execute(
                    "DELETE FROM app_schema_migrations WHERE version=?1",
                    [GROUP_MEMBERSHIP_SYNC_SCHEMA_VERSION],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        drop(store);

        let reopened = Store::new(directory.path()).await.unwrap();
        let groups = reopened.list_groups().await.unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].member_ids, vec![kept]);
    }
}
