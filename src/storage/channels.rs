use super::Store;
use crate::{
    domain::channels::{Channel, ChannelDelivery, ChannelInput},
    error::{AppError, AppResult},
};
use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

/// Fields needed for delivery without decoding attachments or model payloads.
struct ChannelReply {
    seq: i64,
    id: String,
    agent_id: String,
    role: String,
    status: String,
    content: String,
    tools_json: Option<String>,
    event_json: Option<String>,
}

pub(super) fn migrate(conn: &mut Connection) -> AppResult<()> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS channels (
        id TEXT PRIMARY KEY NOT NULL, payload TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS channel_inbox (
        channel_id TEXT NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
        message_key TEXT NOT NULL, payload TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'pending',
        PRIMARY KEY(channel_id,message_key));
        CREATE TABLE IF NOT EXISTS channel_subscriptions (
        channel_id TEXT NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
        conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
        cursor INTEGER NOT NULL, PRIMARY KEY(channel_id,conversation_id));
        CREATE TABLE IF NOT EXISTS channel_outbox (
        channel_id TEXT NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
        id TEXT NOT NULL, text TEXT NOT NULL, context_token TEXT NOT NULL,
        status TEXT NOT NULL DEFAULT 'pending', attempts INTEGER NOT NULL DEFAULT 0,
        retry_at INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(channel_id,id));
        CREATE INDEX IF NOT EXISTS idx_channel_outbox_pending ON channel_outbox(channel_id,status,retry_at);
        CREATE INDEX IF NOT EXISTS idx_channel_inbox_pending ON channel_inbox(channel_id,status);
        CREATE UNIQUE INDEX IF NOT EXISTS idx_channels_bot ON channels(json_extract(payload,'$.bot_id')) WHERE json_extract(payload,'$.bot_id')!='';")?;
    conn.execute("INSERT OR IGNORE INTO app_schema_migrations(version,name,applied_at) VALUES(30,'channels_v1',?1)", [Utc::now().to_rfc3339()])?;
    Ok(())
}

fn read(conn: &Connection, id: Uuid) -> AppResult<Channel> {
    let payload: String = conn
        .query_row(
            "SELECT payload FROM channels WHERE id=?1",
            [id.to_string()],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(AppError::NotFound)?;
    Ok(serde_json::from_str(&payload)?)
}

fn write(conn: &Connection, channel: &Channel) -> AppResult<()> {
    conn.execute("INSERT INTO channels(id,payload) VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET payload=excluded.payload", params![channel.id.to_string(), serde_json::to_string(channel)?])?;
    Ok(())
}

pub(super) fn subscribe(conn: &Connection, channel: &Channel) -> AppResult<()> {
    conn.execute("INSERT OR IGNORE INTO channel_subscriptions(channel_id,conversation_id,cursor) SELECT ?1,?2,(SELECT COALESCE(MAX(seq),0) FROM conversation_messages WHERE conversation_id=?2) WHERE EXISTS(SELECT 1 FROM conversations WHERE id=?2)", params![channel.id.to_string(),channel.conversation_id.to_string()])?;
    Ok(())
}

impl Store {
    pub async fn list_channels(&self) -> AppResult<Vec<Channel>> {
        self.database
            .read(|conn| {
                let mut stmt = conn.prepare("SELECT payload FROM channels ORDER BY rowid")?;
                let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
                rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
            })
            .await
    }
    pub async fn get_channel(&self, id: Uuid) -> AppResult<Channel> {
        self.database.read(move |conn| read(conn, id)).await
    }
    pub async fn insert_channel(&self, channel: Channel) -> AppResult<Channel> {
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                write(&tx, &channel)?;
                subscribe(&tx, &channel)?;
                tx.commit()?;
                Ok(channel)
            })
            .await
    }
    pub async fn update_channel<F>(&self, id: Uuid, update: F) -> AppResult<Channel>
    where
        F: FnOnce(&mut Channel) -> AppResult<()> + Send + 'static,
    {
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                let mut channel = read(&tx, id)?;
                update(&mut channel)?;
                channel.updated_at = Utc::now();
                write(&tx, &channel)?;
                subscribe(&tx, &channel)?;
                tx.commit()?;
                Ok(channel)
            })
            .await
    }
    pub async fn delete_channel(&self, id: Uuid) -> AppResult<()> {
        self.database
            .call(move |conn| {
                if conn.execute("DELETE FROM channels WHERE id=?1", [id.to_string()])? == 0 {
                    return Err(AppError::NotFound);
                }
                Ok(())
            })
            .await
    }
    /// Inbox and upstream cursor are committed together, so a restart cannot skip received messages.
    pub async fn receive_channel_inputs(
        &self,
        id: Uuid,
        token: String,
        cursor: String,
        inputs: Vec<ChannelInput>,
    ) -> AppResult<()> {
        self.database.call(move |conn| {
            let tx=conn.transaction()?; let mut channel=read(&tx,id)?;
            if channel.token!=token || !channel.enabled {return Ok(())}
            for input in inputs {
                if !input.context_token.is_empty() {channel.context_token=input.context_token.clone();}
                tx.execute("INSERT OR IGNORE INTO channel_inbox(channel_id,message_key,payload) VALUES(?1,?2,?3)",params![id.to_string(),input.key,serde_json::to_string(&input)?])?;
                channel.last_received_at=Some(Utc::now());
            }
            if !cursor.is_empty() {channel.sync_cursor=cursor;}
            channel.status="connected".into(); channel.last_error=None;
            write(&tx,&channel)?;tx.commit()?;Ok(())
        }).await
    }
    pub async fn pending_channel_inputs(&self, id: Uuid) -> AppResult<Vec<ChannelInput>> {
        self.database.read(move |conn| {
            let mut stmt=conn.prepare("SELECT payload FROM channel_inbox WHERE channel_id=?1 AND status IN ('pending','running') ORDER BY rowid LIMIT 100")?;
            let rows=stmt.query_map([id.to_string()],|r|r.get::<_,String>(0))?;
            rows.map(|r|Ok(serde_json::from_str(&r?)?)).collect()
        }).await
    }
    pub async fn resolve_channel_input(
        &self,
        id: Uuid,
        input: ChannelInput,
        status: &str,
    ) -> AppResult<()> {
        let status = status.to_string();
        self.database.call(move |conn| {conn.execute("UPDATE channel_inbox SET payload=?3,status=?4 WHERE channel_id=?1 AND message_key=?2",params![id.to_string(),input.key,if status=="done"{"{}".to_string()}else{serde_json::to_string(&input)?},status])?;Ok(())}).await
    }
    pub async fn queue_channel_text(
        &self,
        id: Uuid,
        key: String,
        text: String,
        context: String,
    ) -> AppResult<()> {
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                queue_text(&tx, id, &key, &text, &context)?;
                tx.commit()?;
                Ok(())
            })
            .await
    }
    /// Capture all finalized public replies, including later coordinator runs and webpage turns.
    pub async fn capture_channel_replies(&self, id: Uuid) -> AppResult<()> {
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                let channel = read(&tx, id)?;
                if channel.context_token.is_empty() {
                    return Ok(());
                }
                let subscriptions: Vec<(String, i64)> = {
                    let mut statement = tx.prepare(
                        "SELECT conversation_id,cursor FROM channel_subscriptions WHERE channel_id=?1",
                    )?;
                    statement.query_map([id.to_string()], |row| Ok((row.get(0)?, row.get(1)?)))?
                        .collect::<Result<_, _>>()?
                };
                for (conversation, cursor) in subscriptions {
                    let title: String = tx.query_row(
                        "SELECT title FROM conversations WHERE id=?1",
                        [&conversation], |row| row.get(0),
                    )?;
                    let messages: Vec<ChannelReply> = {
                        let mut statement = tx.prepare(
                            "SELECT seq,id,agent_id,role,status,content,tool_calls_json,system_event_json
                             FROM conversation_messages
                             WHERE conversation_id=?1 AND seq>?2 ORDER BY seq LIMIT 100",
                        )?;
                        statement.query_map(params![conversation, cursor], |row| Ok(ChannelReply {
                            seq: row.get(0)?, id: row.get(1)?, agent_id: row.get(2)?,
                            role: row.get(3)?, status: row.get(4)?, content: row.get(5)?,
                            tools_json: row.get(6)?, event_json: row.get(7)?,
                        }))?.collect::<Result<_, _>>()?
                    };
                    for message in messages {
                        if message.status == "streaming" {
                            break;
                        }
                        let has_tools = message.tools_json.as_deref()
                            .is_some_and(|value| value != "[]" && value != "null");
                        if message.role == "assistant" && message.status == "done"
                            && !message.content.trim().is_empty() && !has_tools && message.event_json.is_none()
                        {
                            let name: String = tx.query_row(
                                "SELECT name FROM agents WHERE id=?1", [&message.agent_id], |row| row.get(0),
                            ).optional()?.unwrap_or_else(|| "智能体".into());
                            queue_text(&tx, id, &format!("reply:{}", message.id),
                                &crate::domain::channels::text::reply(&title, &name, &message.content), &channel.context_token)?;
                        }
                        tx.execute(
                            "UPDATE channel_subscriptions SET cursor=?3 WHERE channel_id=?1 AND conversation_id=?2",
                            params![id.to_string(), conversation, message.seq],
                        )?;
                    }
                }
                tx.commit()?;
                Ok(())
            })
            .await
    }

    pub async fn next_channel_delivery(&self, id: Uuid) -> AppResult<Option<ChannelDelivery>> {
        self.database.read(move |conn| Ok(conn.query_row("SELECT id,text,context_token FROM channel_outbox WHERE channel_id=?1 AND status='pending' AND retry_at<=unixepoch() AND rowid=(SELECT MIN(rowid) FROM channel_outbox WHERE channel_id=?1 AND status='pending') ORDER BY rowid LIMIT 1",[id.to_string()],|r|Ok(ChannelDelivery{id:r.get(0)?,text:r.get(1)?,context_token:r.get(2)?})).optional()?)).await
    }
    pub async fn finish_channel_delivery(
        &self,
        id: Uuid,
        key: String,
        success: bool,
    ) -> AppResult<()> {
        self.database.call(move |conn| {
            if success {
                conn.execute("UPDATE channel_outbox SET status='sent',text='',context_token='' WHERE channel_id=?1 AND id=?2",params![id.to_string(),key])?;
                let mut channel=read(conn,id)?;channel.last_sent_at=Some(Utc::now());write(conn,&channel)?;
            } else {
                conn.execute("UPDATE channel_outbox SET attempts=attempts+1,retry_at=unixepoch()+MIN(300,5*(1 << attempts)),status=CASE WHEN attempts>=4 THEN 'failed' ELSE 'pending' END WHERE channel_id=?1 AND id=?2",params![id.to_string(),key])?;
            }Ok(())
        }).await
    }
    pub async fn channel_queue_counts(&self, id: Uuid) -> AppResult<(usize, usize)> {
        self.database.read(move |conn| Ok((
            conn.query_row("SELECT COUNT(*) FROM channel_outbox WHERE channel_id=?1 AND status='pending'",[id.to_string()],|r|r.get(0))?,
            conn.query_row("SELECT COUNT(*) FROM channel_outbox WHERE channel_id=?1 AND status='failed'",[id.to_string()],|r|r.get(0))?
        ))).await
    }
    pub async fn retry_channel_deliveries(&self, id: Uuid) -> AppResult<()> {
        self.database.call(move |conn| {read(conn,id)?;conn.execute("UPDATE channel_outbox SET status='pending',attempts=0,retry_at=0 WHERE channel_id=?1 AND status='failed'",[id.to_string()])?;Ok(())}).await
    }
    pub async fn recover_channel_inputs(&self) -> AppResult<()> {
        self.database.call(|conn| {
            let rows:Vec<(String,String,String)>={let mut stmt=conn.prepare("SELECT channel_id,message_key,payload FROM channel_inbox WHERE status IN ('processing','running')")?;stmt.query_map([],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?.collect::<Result<_,_>>()?};
            for (id,key,payload) in rows {let input:ChannelInput=serde_json::from_str(&payload)?;let id=Uuid::parse_str(&id).map_err(|e|AppError::Database(e.to_string()))?;
                queue_text(conn,id,&format!("interrupted:{key}"),"服务重启中断了上一条消息的处理。请先查看会话中的执行结果，再决定是否重新发送。",&input.context_token)?;
            }
            conn.execute("UPDATE channel_inbox SET status='interrupted',payload='{}' WHERE status IN ('processing','running')",[])?;
            Ok(())
        }).await
    }
}

fn queue_text(conn: &Connection, id: Uuid, key: &str, text: &str, context: &str) -> AppResult<()> {
    let chunks = text_chunks(text);
    for (index, chunk) in chunks.iter().enumerate() {
        let body = if chunks.len() > 1 {
            format!("[{}/{}]\n{chunk}", index + 1, chunks.len())
        } else {
            (*chunk).to_string()
        };
        conn.execute("INSERT OR IGNORE INTO channel_outbox(channel_id,id,text,context_token) VALUES(?1,?2,?3,?4)",params![id.to_string(),format!("{key}:{index}"),body,context])?;
    }
    Ok(())
}

impl Store {
    pub async fn reset_channel_connection(&self, id: Uuid) -> AppResult<()> {
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                let mut c = read(&tx, id)?;
                c.token.clear();
                c.owner_id.clear();
                c.bot_id.clear();
                c.context_token.clear();
                c.sync_cursor.clear();
                c.login = None;
                c.status = "disconnected".into();
                c.last_error = None;
                for table in ["channel_inbox", "channel_outbox", "channel_subscriptions"] {
                    tx.execute(
                        &format!("DELETE FROM {table} WHERE channel_id=?1"),
                        [id.to_string()],
                    )?;
                }
                write(&tx, &c)?;
                subscribe(&tx, &c)?;
                tx.commit()?;
                Ok(())
            })
            .await
    }
}

impl Store {
    /// Keep the queue on same-account re-authentication; discard previous-owner data.
    pub async fn confirm_channel_login(
        &self,
        id: Uuid,
        login_id: Uuid,
        token: String,
        owner: String,
        bot: String,
        base: String,
    ) -> AppResult<()> {
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                let mut c = read(&tx, id)?;
                if c.login.as_ref().is_none_or(|l| l.id != login_id) {
                    return Ok(());
                }
                if !c.owner_id.is_empty() && (c.owner_id != owner || c.bot_id != bot) {
                    for table in ["channel_inbox", "channel_outbox", "channel_subscriptions"] {
                        tx.execute(
                            &format!("DELETE FROM {table} WHERE channel_id=?1"),
                            [id.to_string()],
                        )?;
                    }
                    c.context_token.clear();
                    c.sync_cursor.clear();
                    c.last_received_at = None;
                    c.last_sent_at = None;
                }
                if let Some(login) = &mut c.login {
                    login.status = "connected".into();
                    login.qrcode.clear();
                    login.qr_content.clear();
                    login.pin = None;
                }
                c.token = token;
                c.owner_id = owner;
                c.bot_id = bot;
                c.base_url = base;
                c.status = "connected".into();
                c.last_error = None;
                write(&tx, &c)?;
                subscribe(&tx, &c)?;
                tx.commit()?;
                Ok(())
            })
            .await
    }
}

/// Bound UTF-8 bytes as well as character count, without splitting Chinese or emoji.
fn text_chunks(text: &str) -> Vec<&str> {
    let mut chunks = Vec::new();
    let mut remaining = text;
    // Leave space for the sequence label added by queue_text.
    const LIMIT: usize = 2900;
    while remaining.len() > LIMIT {
        let mut end = LIMIT;
        while !remaining.is_char_boundary(end) {
            end -= 1;
        }
        let prefix = &remaining[..end];
        let boundary = prefix
            .rfind("\n\n")
            .map(|i| i + 2)
            .filter(|i| *i >= LIMIT / 2)
            .or_else(|| {
                prefix
                    .rfind('\n')
                    .map(|i| i + 1)
                    .filter(|i| *i >= LIMIT / 2)
            })
            .unwrap_or(end);
        chunks.push(&remaining[..boundary]);
        remaining = &remaining[boundary..];
    }
    if !remaining.is_empty() {
        chunks.push(remaining);
    }
    chunks
}

impl Store {
    pub async fn channel_subscription_ids(&self, id: Uuid) -> AppResult<Vec<Uuid>> {
        self.database
            .read(move |conn| {
                let mut statement = conn.prepare(
                    "SELECT conversation_id FROM channel_subscriptions WHERE channel_id=?1",
                )?;
                let rows = statement.query_map([id.to_string()], |row| row.get::<_, String>(0))?;
                rows.map(|row| {
                    Uuid::parse_str(&row?).map_err(|e| AppError::Database(e.to_string()))
                })
                .collect()
            })
            .await
    }

    /// Retain old conversations only while accepted work can still produce replies.
    pub async fn prune_channel_subscriptions(
        &self,
        id: Uuid,
        active_conversations: Vec<Uuid>,
    ) -> AppResult<()> {
        let active = serde_json::to_string(&active_conversations)?;
        self.database.call(move |conn| {
            let channel = read(conn,id)?;
            conn.execute("DELETE FROM channel_subscriptions AS s
                WHERE s.channel_id=?1 AND s.conversation_id!=?2
                AND s.conversation_id NOT IN (SELECT value FROM json_each(?3))
                AND s.cursor >= (SELECT COALESCE(MAX(seq),0) FROM conversation_messages WHERE conversation_id=s.conversation_id)
                AND NOT EXISTS(SELECT 1 FROM group_dispatches d WHERE d.conversation_id=s.conversation_id AND
                    (json_extract(d.payload,'$.status') IN ('queued','running','replied','processing') OR julianday(json_extract(d.payload,'$.updated_at'))>julianday('now','-10 seconds')))
                AND NOT EXISTS(SELECT 1 FROM channel_inbox i WHERE i.channel_id=?1 AND i.status IN ('pending','processing','running') AND json_extract(i.payload,'$.conversation_id')=s.conversation_id)", params![id.to_string(),channel.conversation_id.to_string(),active])?;
            Ok(())
        }).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn splits_long_chinese_and_emoji_without_truncation() {
        let text = "长消息🦞👨‍👩‍👧‍👦".repeat(1000);
        let chunks = text_chunks(&text);
        assert!(chunks.len() > 1);
        assert!(chunks.iter().all(|chunk| chunk.len() <= 3000));
        assert_eq!(chunks.join(""), text);
    }

    #[test]
    fn splits_at_paragraph_or_line_boundaries_and_reserves_label_space() {
        for separator in ["\n\n", "\n"] {
            let paragraph = "段落".repeat(350);
            let text = format!("{paragraph}{separator}{}", "后续".repeat(300));
            let chunks = text_chunks(&text);
            assert_eq!(chunks.len(), 2);
            assert!(chunks[0].ends_with(separator));
            assert_eq!(chunks.join(""), text);
            for (index, chunk) in chunks.iter().enumerate() {
                assert!(format!("[{}/{}]\n{chunk}", index + 1, chunks.len()).len() <= 3000);
            }
        }
    }
}
