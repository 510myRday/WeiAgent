//! O(agents + groups + active runs) idle polling, independent of history size.
//! Tokens change in the transaction that changes the corresponding list.
use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension};
use uuid::Uuid;

use super::{
    Store,
    sql_util::{now_rfc3339, parse_datetime},
};
use crate::error::{AppError, AppResult};

pub(super) fn migrate(conn: &mut Connection) -> AppResult<()> {
    let tx = conn.transaction()?;
    tx.execute_batch("
        CREATE TABLE IF NOT EXISTS conversation_revisions(
            scope TEXT PRIMARY KEY NOT NULL, revision TEXT NOT NULL
        ) WITHOUT ROWID;
        CREATE TRIGGER IF NOT EXISTS conversation_created AFTER INSERT ON conversations BEGIN
          INSERT INTO conversation_revisions VALUES(NEW.agent_id, hex(randomblob(16)))
          ON CONFLICT(scope) DO UPDATE SET revision=excluded.revision;
        END;
        CREATE TRIGGER IF NOT EXISTS conversation_changed AFTER UPDATE ON conversations BEGIN
          INSERT INTO conversation_revisions VALUES(
            COALESCE((SELECT 'group:'||group_id FROM group_conversations WHERE conversation_id=NEW.id), NEW.agent_id),
            hex(randomblob(16)))
          ON CONFLICT(scope) DO UPDATE SET revision=excluded.revision;
        END;
        CREATE TRIGGER IF NOT EXISTS conversation_removed AFTER DELETE ON conversations BEGIN
          INSERT INTO conversation_revisions VALUES(OLD.agent_id, hex(randomblob(16)))
          ON CONFLICT(scope) DO UPDATE SET revision=excluded.revision;
        END;
        CREATE TRIGGER IF NOT EXISTS group_topic_created AFTER INSERT ON group_conversations BEGIN
          INSERT INTO conversation_revisions VALUES('group:'||NEW.group_id, hex(randomblob(16)))
          ON CONFLICT(scope) DO UPDATE SET revision=excluded.revision;
        END;
        CREATE TRIGGER IF NOT EXISTS group_topic_removed AFTER DELETE ON group_conversations BEGIN
          INSERT INTO conversation_revisions VALUES('group:'||OLD.group_id, hex(randomblob(16)))
          ON CONFLICT(scope) DO UPDATE SET revision=excluded.revision;
        END;
        CREATE TRIGGER IF NOT EXISTS release_agent_revision AFTER DELETE ON agents BEGIN
          DELETE FROM conversation_revisions WHERE scope=OLD.id;
        END;
        CREATE TRIGGER IF NOT EXISTS release_group_revision AFTER DELETE ON chat_groups BEGIN
          DELETE FROM conversation_revisions WHERE scope='group:'||OLD.id;
        END;")?;
    for (event, row) in [("INSERT", "NEW"), ("UPDATE", "NEW"), ("DELETE", "OLD")] {
        tx.execute_batch(&format!(
            "CREATE TRIGGER IF NOT EXISTS dispatch_revision_{event}
            AFTER {event} ON group_dispatches BEGIN
              INSERT INTO conversation_revisions
              SELECT 'group:'||group_id, hex(randomblob(16)) FROM group_conversations
              WHERE conversation_id={row}.conversation_id
              ON CONFLICT(scope) DO UPDATE SET revision=excluded.revision;
            END;"
        ))?;
    }
    tx.execute(
        "INSERT OR IGNORE INTO app_schema_migrations(version,name,applied_at)
                VALUES(59,'conversation_revisions_v59',?1)",
        [now_rfc3339()],
    )?;
    tx.commit()?;
    Ok(())
}

impl Store {
    pub(crate) async fn group_sync_state(
        &self,
        id: Uuid,
    ) -> AppResult<(chrono::DateTime<chrono::Utc>, usize, String)> {
        self.database
            .read(move |conn| {
                let (updated, count, revision) = conn
                    .prepare_cached(
                        "SELECT c.updated_at, c.message_count, COALESCE(r.revision,'0')
                         FROM conversations c JOIN group_conversations g ON g.conversation_id=c.id
                         LEFT JOIN conversation_revisions r ON r.scope='group:'||g.group_id
                         WHERE c.id=?1",
                    )?
                    .query_row([id.to_string()], |row| {
                        Ok((row.get::<_, String>(0)?, row.get(1)?, row.get(2)?))
                    })
                    .optional()?
                    .ok_or(AppError::NotFound)?;
                Ok((parse_datetime(&updated, "updated_at")?, count, revision))
            })
            .await
    }

    pub(crate) async fn conversation_revisions(
        &self,
        mut active: Vec<(Uuid, Uuid)>,
    ) -> AppResult<HashMap<String, String>> {
        self.database
            .read(move |conn| {
                let mut stmt = conn.prepare_cached(
                    "SELECT a.id, COALESCE(r.revision,'0') FROM agents a
                     LEFT JOIN conversation_revisions r ON r.scope=a.id
                     UNION ALL
                     SELECT 'group:'||g.id, COALESCE(r.revision,'0') FROM chat_groups g
                     LEFT JOIN conversation_revisions r ON r.scope='group:'||g.id",
                )?;
                let mut revisions = stmt
                    .query_map([], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })?
                    .collect::<Result<HashMap<_, _>, _>>()?;
                // A run can start/stop without changing a message (e.g. cancellation).
                active.sort_unstable();
                let mut scope = conn.prepare_cached(
                    "SELECT COALESCE('group:'||g.group_id, c.agent_id) FROM conversations c
                     LEFT JOIN group_conversations g ON g.conversation_id=c.id WHERE c.id=?1",
                )?;
                for (conversation, run) in active {
                    let id = scope
                        .query_row([conversation.to_string()], |row| row.get::<_, String>(0))
                        .optional()?;
                    if let Some(token) = id.and_then(|key| revisions.get_mut(&key)) {
                        token.push(':');
                        token.push_str(&run.to_string());
                    }
                }
                Ok(revisions)
            })
            .await
    }
}
