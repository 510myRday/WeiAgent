use super::Store;
mod feishu;
use crate::{
    domain::channels::{
        Channel, ChannelDelivery, ChannelInput, ChannelInputQueue, ChannelMedia,
        ChannelQueuedInput, ChannelQuote, ChannelTarget, MediaKind, attachments, delivery,
    },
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
        claimed_at INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY(channel_id,message_key));
        CREATE TABLE IF NOT EXISTS channel_subscriptions (
        channel_id TEXT NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
        conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
        cursor INTEGER NOT NULL, quote_message_key TEXT NOT NULL DEFAULT '',
        quote_after_seq INTEGER NOT NULL DEFAULT 0,
        reply_context_token TEXT NOT NULL DEFAULT '',
        PRIMARY KEY(channel_id,conversation_id));
        CREATE TABLE IF NOT EXISTS channel_outbox (
        channel_id TEXT NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
        id TEXT NOT NULL, text TEXT NOT NULL, context_token TEXT NOT NULL,
        status TEXT NOT NULL DEFAULT 'pending', attempts INTEGER NOT NULL DEFAULT 0,
        retry_at INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(channel_id,id));
        CREATE TABLE IF NOT EXISTS channel_message_refs (
        channel_id TEXT NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
        message_id TEXT NOT NULL, body TEXT NOT NULL DEFAULT '',
        media_json TEXT NOT NULL DEFAULT '[]', direction TEXT NOT NULL,
        created_at INTEGER NOT NULL, PRIMARY KEY(channel_id,message_id));
        CREATE INDEX IF NOT EXISTS idx_channel_outbox_pending ON channel_outbox(channel_id,status,retry_at);
        CREATE INDEX IF NOT EXISTS idx_channel_inbox_pending ON channel_inbox(channel_id,status);
        CREATE INDEX IF NOT EXISTS idx_channel_message_refs_created ON channel_message_refs(channel_id,created_at);
        CREATE TABLE IF NOT EXISTS feishu_routes (
        channel_id TEXT NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
        route TEXT NOT NULL, conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
        PRIMARY KEY(channel_id,route));
        DROP INDEX IF EXISTS idx_channels_bot;
        CREATE UNIQUE INDEX IF NOT EXISTS idx_channels_bot_kind ON channels(COALESCE(json_extract(payload,'$.kind'),'weixin'),json_extract(payload,'$.bot_id')) WHERE json_extract(payload,'$.bot_id')!='';")?;
    add_channel_columns(conn)?;
    conn.execute("INSERT OR IGNORE INTO app_schema_migrations(version,name,applied_at) VALUES(30,'channels_v1',?1)", [Utc::now().to_rfc3339()])?;
    conn.execute("INSERT OR IGNORE INTO app_schema_migrations(version,name,applied_at) VALUES(32,'channels_media_reply',?1)", [Utc::now().to_rfc3339()])?;
    conn.execute("INSERT OR IGNORE INTO app_schema_migrations(version,name,applied_at) VALUES(33,'channels_quote_cache',?1)", [Utc::now().to_rfc3339()])?;
    conn.execute("INSERT OR IGNORE INTO app_schema_migrations(version,name,applied_at) VALUES(34,'channels_reply_context',?1)", [Utc::now().to_rfc3339()])?;
    conn.execute("INSERT OR IGNORE INTO app_schema_migrations(version,name,applied_at) VALUES(35,'channels_claim_lease',?1)", [Utc::now().to_rfc3339()])?;
    Ok(())
}

/// Add media delivery and reply-quote state without rebuilding existing channel tables.
fn add_channel_columns(conn: &Connection) -> AppResult<()> {
    let inbox_columns: Vec<String> = {
        let mut statement = conn.prepare("PRAGMA table_info(channel_inbox)")?;
        statement
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<_, _>>()?
    };
    if !inbox_columns.iter().any(|column| column == "claimed_at") {
        conn.execute(
            "ALTER TABLE channel_inbox ADD COLUMN claimed_at INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }

    let outbox_columns: Vec<String> = {
        let mut statement = conn.prepare("PRAGMA table_info(channel_outbox)")?;
        statement
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<_, _>>()?
    };
    for (name, ddl) in [
        (
            "media_kind",
            "ALTER TABLE channel_outbox ADD COLUMN media_kind TEXT NOT NULL DEFAULT ''",
        ),
        (
            "media_path",
            "ALTER TABLE channel_outbox ADD COLUMN media_path TEXT NOT NULL DEFAULT ''",
        ),
        (
            "quote_id",
            "ALTER TABLE channel_outbox ADD COLUMN quote_id TEXT NOT NULL DEFAULT ''",
        ),
    ] {
        if !outbox_columns.iter().any(|column| column == name) {
            conn.execute(ddl, [])?;
        }
    }

    let subscription_columns: Vec<String> = {
        let mut statement = conn.prepare("PRAGMA table_info(channel_subscriptions)")?;
        statement
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<_, _>>()?
    };
    for (name, ddl) in [
        (
            "quote_message_key",
            "ALTER TABLE channel_subscriptions ADD COLUMN quote_message_key TEXT NOT NULL DEFAULT ''",
        ),
        (
            "quote_after_seq",
            "ALTER TABLE channel_subscriptions ADD COLUMN quote_after_seq INTEGER NOT NULL DEFAULT 0",
        ),
        (
            "reply_context_token",
            "ALTER TABLE channel_subscriptions ADD COLUMN reply_context_token TEXT NOT NULL DEFAULT ''",
        ),
    ] {
        if !subscription_columns.iter().any(|column| column == name) {
            conn.execute(ddl, [])?;
        }
    }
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

// A group conversation is stored under its coordinator but can only be bound
// through the group. Use the same ownership check for messages and notifications.
fn conversation_target(conn: &Connection, id: Uuid) -> AppResult<Option<ChannelTarget>> {
    let owner: Option<(String, Option<String>)> = conn
        .query_row(
            "SELECT c.agent_id, g.group_id FROM conversations c
         JOIN agents a ON a.id = c.agent_id
         LEFT JOIN group_conversations g ON g.conversation_id = c.id
         WHERE c.id = ?1",
            [id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    owner
        .map(|(agent, group)| {
            let id = Uuid::parse_str(group.as_deref().unwrap_or(&agent))
                .map_err(|e| AppError::Database(e.to_string()))?;
            Ok(if group.is_some() {
                ChannelTarget::Group(id)
            } else {
                ChannelTarget::Agent(id)
            })
        })
        .transpose()
}

pub(super) fn notification_channel(conn: &Connection, id: Uuid) -> AppResult<Channel> {
    let channel = match read(conn, id) {
        Err(AppError::NotFound) => return Err(AppError::BadRequest("提醒渠道不存在".into())),
        result => result?,
    };
    let valid = conversation_target(conn, channel.conversation_id)? == Some(channel.target);
    if !channel.notifications_enabled() || !valid {
        return Err(AppError::BadRequest(
            "提醒渠道未连接、已暂停或绑定已失效".into(),
        ));
    }
    Ok(channel)
}

fn write(conn: &Connection, channel: &Channel) -> AppResult<()> {
    if let Some(f) = &channel.feishu {
        let used:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM channels WHERE id<>?1 AND json_extract(payload,'$.feishu.app_id')=?2)",params![channel.id.to_string(), f.app_id],|r|r.get(0))?;
        if used {
            return Err(AppError::Conflict(
                "这个飞书应用已绑定其他渠道，请先断开原渠道".into(),
            ));
        }
    }
    conn.execute("INSERT INTO channels(id,payload) VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET payload=excluded.payload", params![channel.id.to_string(), serde_json::to_string(channel)?])?;
    Ok(())
}

pub(super) fn subscribe(conn: &Connection, channel: &Channel) -> AppResult<()> {
    if channel.kind == crate::domain::channels::ChannelKind::Feishu {
        return Ok(());
    }
    conn.execute("INSERT OR IGNORE INTO channel_subscriptions(channel_id,conversation_id,cursor) SELECT ?1,?2,(SELECT COALESCE(MAX(seq),0) FROM conversation_messages WHERE conversation_id=?2) WHERE EXISTS(SELECT 1 FROM conversations WHERE id=?2)", params![channel.id.to_string(),channel.conversation_id.to_string()])?;
    Ok(())
}

impl Store {
    pub async fn channel_conversation_target(&self, id: Uuid) -> AppResult<Option<ChannelTarget>> {
        self.database
            .read(move |conn| conversation_target(conn, id))
            .await
    }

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
            if channel.feishu.is_some() || channel.token!=token || !channel.enabled {return Ok(())}
            let was_stale = channel.status == "session_stale";
            let mut refreshed_context = false;
            for input in inputs {
                if !input.context_token.is_empty() {
                    let context_changed = channel.context_token != input.context_token;
                    channel.context_token=input.context_token.clone();
                    refreshed_context = true;
                    if was_stale && context_changed {
                        tx.execute(
                            "UPDATE channel_outbox SET context_token=?2
                             WHERE channel_id=?1 AND status='pending'",
                            params![id.to_string(), input.context_token],
                        )?;
                    }
                }
                tx.execute("INSERT OR IGNORE INTO channel_inbox(channel_id,message_key,payload) VALUES(?1,?2,?3)",params![id.to_string(),input.key,serde_json::to_string(&input)?])?;
                remember_message(&tx, id, &input.key, &input.text, &input.attachments, "inbound")?;
                channel.last_received_at=Some(Utc::now());
            }
            if !cursor.is_empty() {channel.sync_cursor=cursor;}
            if !was_stale || refreshed_context {
                channel.status="connected".into();
                channel.last_error=None;
            }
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

    /// Pending or atomically claimed messages remain visible as queued input.
    /// `claimed` is a short-lived, restart-safe state before a message becomes a
    /// running task or an executed control command.
    pub async fn queued_channel_inputs(&self, id: Uuid) -> AppResult<Vec<ChannelInput>> {
        self.database.read(move |conn| {
            let mut stmt=conn.prepare("SELECT payload FROM channel_inbox WHERE channel_id=?1 AND status IN ('pending','claimed') ORDER BY rowid LIMIT 100")?;
            let rows=stmt.query_map([id.to_string()],|r|r.get::<_,String>(0))?;
            rows.map(|r|Ok(serde_json::from_str(&r?)?)).collect()
        }).await
    }

    /// Atomically take a still-pending inbound message so a web queue action
    /// cannot race the channel worker into processing it twice.
    pub async fn claim_pending_channel_input(
        &self,
        id: Uuid,
        key: String,
    ) -> AppResult<Option<ChannelInput>> {
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                let payload = tx
                    .query_row(
                        "SELECT payload FROM channel_inbox
                         WHERE channel_id=?1 AND message_key=?2 AND status='pending'",
                        params![id.to_string(), key],
                        |row| row.get::<_, String>(0),
                    )
                    .optional()?;
                let Some(payload) = payload else {
                    return Ok(None);
                };
                let changed = tx.execute(
                    "UPDATE channel_inbox SET status='claimed',claimed_at=unixepoch()
                     WHERE channel_id=?1 AND message_key=?2 AND status='pending'",
                    params![id.to_string(), key],
                )?;
                if changed == 0 {
                    return Ok(None);
                }
                tx.commit()?;
                Ok(Some(serde_json::from_str(&payload)?))
            })
            .await
    }

    /// Release claims whose state transition never completed. A zero
    /// `claimed_at` is a legacy row from before lease tracking and is safe to
    /// recover immediately. New claims are protected for `stale_after_secs`
    /// so an in-flight worker or web action cannot be processed twice.
    pub async fn reclaim_stale_channel_inputs(
        &self,
        id: Uuid,
        stale_after_secs: i64,
    ) -> AppResult<usize> {
        let stale_after_secs = stale_after_secs.max(0);
        self.database
            .call(move |conn| {
                Ok(conn.execute(
                    "UPDATE channel_inbox SET status='pending',claimed_at=0
                     WHERE channel_id=?1 AND status='claimed'
                       AND (claimed_at=0 OR claimed_at<=unixepoch()-?2)",
                    params![id.to_string(), stale_after_secs],
                )?)
            })
            .await
    }

    pub async fn cancel_channel_input(&self, id: Uuid, key: String) -> AppResult<bool> {
        self.database
            .call(move |conn| {
                Ok(conn.execute(
                    "UPDATE channel_inbox SET status='cancelled',payload='{}'
                     WHERE channel_id=?1 AND message_key=?2 AND status='pending'",
                    params![id.to_string(), key],
                )? > 0)
            })
            .await
    }

    pub async fn channel_input_queue(
        &self,
        id: Uuid,
        limit: usize,
    ) -> AppResult<ChannelInputQueue> {
        self.database
            .read(move |conn| {
                let total = conn.query_row(
                    "SELECT COUNT(*) FROM channel_inbox WHERE channel_id=?1 AND status IN ('pending','claimed')",
                    [id.to_string()],
                    |row| row.get::<_, usize>(0),
                )?;
                let mut statement = conn.prepare(
                    "SELECT payload FROM channel_inbox
                     WHERE channel_id=?1 AND status IN ('pending','claimed')
                     ORDER BY rowid LIMIT ?2",
                )?;
                let payloads = statement
                    .query_map(params![id.to_string(), limit], |row| {
                        row.get::<_, String>(0)
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                let items = payloads
                    .into_iter()
                    .map(|payload| {
                        let input: ChannelInput = serde_json::from_str(&payload)?;
                        Ok(ChannelQueuedInput {
                            key: input.key,
                            conversation_id: input.conversation_id,
                            preview: input_preview(&input.text),
                            attachment_count: input.attachments.len(),
                        })
                    })
                    .collect::<AppResult<Vec<_>>>()?;
                Ok(ChannelInputQueue { total, items })
            })
            .await
    }

    pub async fn channel_message_quote(
        &self,
        id: Uuid,
        message_id: String,
    ) -> AppResult<Option<ChannelQuote>> {
        self.database
            .read(move |conn| {
                let row = conn
                    .query_row(
                        "SELECT body,media_json FROM channel_message_refs WHERE channel_id=?1 AND message_id=?2",
                        params![id.to_string(), message_id],
                        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                    )
                    .optional()?;
                let Some((body, media_json)) = row else {
                    return Ok(None);
                };
                Ok(Some(ChannelQuote {
                    message_id,
                    text: body,
                    partial_text: None,
                    media: serde_json::from_str(&media_json).unwrap_or_default(),
                }))
            })
            .await
    }

    pub async fn remember_channel_message(
        &self,
        id: Uuid,
        message_id: String,
        body: String,
        media: Vec<ChannelMedia>,
        direction: &'static str,
    ) -> AppResult<()> {
        self.database
            .call(move |conn| {
                read(conn, id)?;
                remember_message(conn, id, &message_id, &body, &media, direction)
            })
            .await
    }
    pub async fn resolve_channel_input(
        &self,
        id: Uuid,
        input: ChannelInput,
        status: &str,
    ) -> AppResult<()> {
        let status = status.to_string();
        self.database.call(move |conn| {conn.execute("UPDATE channel_inbox SET payload=?3,status=?4,claimed_at=0 WHERE channel_id=?1 AND message_key=?2",params![id.to_string(),input.key,if status=="done"{"{}".to_string()}else{serde_json::to_string(&input)?},status])?;Ok(())}).await
    }
    pub(crate) async fn queue_task_result(
        &self,
        id: Uuid,
        run: Uuid,
        title: &str,
        detail: &str,
        success: bool,
    ) -> AppResult<()> {
        // Only a successful public reply can request an upload. Never interpret
        // attachment markers from the task title or a diagnostic.
        let mut result = if success {
            attachments::extract(detail)
        } else {
            attachments::Extraction {
                text: detail.to_owned(),
                media: Vec::new(),
                dropped: 0,
            }
        };
        let title = title.to_owned();
        let workspace = self.terminal_workspace_dir.clone();
        let attachments = self.attachments_dir.clone();
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                let c = notification_channel(&tx, id)?;
                if success && c.feishu.is_none() {
                    result.text = crate::domain::channels::text::markdown(&result.text);
                }
                if !result.text.trim().is_empty() || result.media.is_empty() {
                    result.text = delivery::task_run_notice(&title, success, &result.text);
                }
                for destination in c.notification_destinations() {
                    let key = notification_key(&c, &format!("task-run:{run}"), destination);
                    if !success && destination != c.destination() {
                        queue_text(
                            &tx,
                            &c,
                            &key,
                            "⚠️ AI 执行未完成，请在 WeiAgent 中查看详情。",
                            destination,
                            "",
                        )?;
                        continue;
                    }
                    ReplyOutbox {
                        conn: &tx,
                        channel: &c,
                        context_token: destination,
                        workspace: &workspace,
                        attachments: &attachments,
                    }
                    .queue_extracted(&key, &result, None)?;
                }
                tx.commit()?;
                Ok(())
            })
            .await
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
                queue_text(&tx, &read(&tx, id)?, &key, &text, &context, "")?;
                tx.commit()?;
                Ok(())
            })
            .await
    }

    /// Bind a successful channel turn to its server message id before the run starts.
    pub async fn arm_channel_reply_quote(
        &self,
        id: Uuid,
        conversation: Uuid,
        quote: String,
        context_token: String,
    ) -> AppResult<()> {
        // `ref_msg.svr_id` only accepts the numeric server message id. A client_id
        // fallback is useful for dedupe but must never leak into the quote field.
        let quote = if !quote.is_empty() && quote.bytes().all(|byte| byte.is_ascii_digit()) {
            quote
        } else {
            String::new()
        };
        self.database
            .call(move |conn| {
                conn.execute(
                    "UPDATE channel_subscriptions
                     SET quote_message_key=?3,
                         quote_after_seq=(SELECT COALESCE(MAX(seq),0) FROM conversation_messages WHERE conversation_id=?2),
                         reply_context_token=?4
                     WHERE channel_id=?1 AND conversation_id=?2",
                    params![
                        id.to_string(),
                        conversation.to_string(),
                        quote,
                        context_token
                    ],
                )?;
                Ok(())
            })
            .await
    }

    pub async fn clear_channel_reply_quote(&self, id: Uuid, conversation: Uuid) -> AppResult<()> {
        self.database
            .call(move |conn| {
                conn.execute(
                    "UPDATE channel_subscriptions SET quote_message_key='',quote_after_seq=0,reply_context_token=''
                     WHERE channel_id=?1 AND conversation_id=?2",
                    params![id.to_string(), conversation.to_string()],
                )?;
                Ok(())
            })
            .await
    }

    /// A terminal run must not leave a quote or inbound token waiting to be
    /// borrowed by a later, unrelated turn. Callers capture the run's replies
    /// first, so their outbox rows already own the appropriate context token.
    pub async fn finalize_channel_reply_quote(
        &self,
        id: Uuid,
        conversation: Uuid,
    ) -> AppResult<()> {
        self.database
            .call(move |conn| {
                conn.execute(
                    "UPDATE channel_subscriptions
                     SET quote_message_key='',quote_after_seq=0,reply_context_token=''
                     WHERE channel_id=?1 AND conversation_id=?2",
                    params![id.to_string(), conversation.to_string()],
                )?;
                Ok(())
            })
            .await
    }

    /// Capture all finalized public replies, including later coordinator runs and webpage turns.
    pub async fn capture_channel_replies(&self, id: Uuid) -> AppResult<()> {
        let workspace = self.terminal_workspace_dir.clone();
        let attachments = self.attachments_dir.clone();
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                let channel = read(&tx, id)?;
                // Feishu only delivers replies attributable to a received turn.
                if channel.feishu.is_some(){return Ok(())}
                let subscriptions: Vec<(String, i64, String, i64, String)> = {
                    let mut statement = tx.prepare(
                        "SELECT conversation_id,cursor,quote_message_key,quote_after_seq,reply_context_token
                         FROM channel_subscriptions WHERE channel_id=?1",
                    )?;
                    statement.query_map([id.to_string()], |row| {
                        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?))
                    })?
                    .collect::<Result<_, _>>()?
                };
                for (conversation, cursor, quote_key, quote_after_seq, reply_context_token) in subscriptions {
                    let context_token = if reply_context_token.is_empty() {
                        channel.context_token.as_str()
                    } else {
                        reply_context_token.as_str()
                    };
                    if context_token.is_empty() {
                        continue;
                    }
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
                    let mut quote_available = !quote_key.is_empty();
                    let mut quote_used = false;
                    for message in messages {
                        if message.status == "streaming" {
                            break;
                        }
                        let has_tools = message.tools_json.as_deref()
                            .is_some_and(|value| value != "[]" && value != "null");
                        if message.role == "assistant" && message.status == "done"
                            && !has_tools && message.event_json.is_none()
                        {
                            let name: String = tx.query_row(
                                "SELECT name FROM agents WHERE id=?1", [&message.agent_id], |row| row.get(0),
                            ).optional()?.unwrap_or_else(|| "智能体".into());
                            let key = format!("reply:{}", message.id);
                            let quote = (quote_available && message.seq > quote_after_seq)
                                .then_some(quote_key.as_str());
                            let used = ReplyOutbox {
                                conn: &tx, channel: &channel, context_token, workspace: &workspace, attachments: &attachments,
                            }.queue(&key, &title, &name, &message.content, quote)?;
                            quote_available &= !used;
                            quote_used |= used;
                        }
                        tx.execute(
                            "UPDATE channel_subscriptions SET cursor=?3 WHERE channel_id=?1 AND conversation_id=?2",
                            params![id.to_string(), conversation, message.seq],
                        )?;
                    }
                    if quote_used {
                        tx.execute(
                            "UPDATE channel_subscriptions SET quote_message_key='',quote_after_seq=0,reply_context_token=''
                             WHERE channel_id=?1 AND conversation_id=?2",
                            params![id.to_string(), conversation],
                        )?;
                    }
                }
                tx.commit()?;
                Ok(())
            })
            .await
    }

    pub async fn next_channel_delivery(&self, id: Uuid) -> AppResult<Option<ChannelDelivery>> {
        self.database.read(move |conn| Ok(conn.query_row("SELECT id,text,context_token,quote_id,media_kind,media_path FROM channel_outbox WHERE channel_id=?1 AND status='pending' AND retry_at<=unixepoch() AND rowid=(SELECT MIN(rowid) FROM channel_outbox WHERE channel_id=?1 AND status='pending' AND retry_at<=unixepoch()) ORDER BY rowid LIMIT 1",[id.to_string()],|r|Ok({let path:String=r.get(5)?;ChannelDelivery{id:r.get(0)?,text:r.get(1)?,context_token:r.get(2)?,quote:r.get(3)?,media:if path.is_empty(){None}else{MediaKind::parse(&r.get::<_,String>(4)?).map(|kind|ChannelMedia{path,kind})}}})).optional()?)).await
    }
    pub async fn finish_channel_delivery(
        &self,
        id: Uuid,
        key: String,
        success: bool,
    ) -> AppResult<bool> {
        self.database.call(move |conn| {
            if success {
                conn.execute("UPDATE channel_outbox SET status='sent',text='',context_token='',media_path='',quote_id='' WHERE channel_id=?1 AND id=?2",params![id.to_string(),key])?;
                let mut channel=read(conn,id)?;channel.last_sent_at=Some(Utc::now());write(conn,&channel)?;
                Ok(false)
            } else {
                conn.execute("UPDATE channel_outbox SET attempts=attempts+1,retry_at=unixepoch()+MIN(300,5*(1 << attempts)),status=CASE WHEN attempts+1>=4 THEN 'failed' ELSE 'pending' END WHERE channel_id=?1 AND id=?2",params![id.to_string(),key])?;
                let failed = conn.query_row("SELECT status='failed' FROM channel_outbox WHERE channel_id=?1 AND id=?2",params![id.to_string(),key],|row|row.get::<_,bool>(0))?;
                Ok(failed)
            }
        }).await
    }
    /// Defer a delivery after a temporary session pause without counting it as
    /// an attempt. The outbox worker resumes it as soon as the pause expires.
    pub async fn defer_channel_delivery(&self, id: Uuid, key: String) -> AppResult<()> {
        self.database
            .call(move |conn| {
                conn.execute(
                    "UPDATE channel_outbox SET retry_at=unixepoch() WHERE channel_id=?1 AND id=?2 AND status='pending'",
                    params![id.to_string(), key],
                )?;
                Ok(())
            })
            .await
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
            let rows:Vec<(String,String,String,String)>={let mut stmt=conn.prepare("SELECT channel_id,message_key,status,payload FROM channel_inbox WHERE status IN ('claimed','processing','running')")?;stmt.query_map([],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?.collect::<Result<_,_>>()?};
            for (id,key,status,payload) in rows {let input:ChannelInput=serde_json::from_str(&payload)?;let id=Uuid::parse_str(&id).map_err(|e|AppError::Database(e.to_string()))?;
                // The run that owned this quote is gone. Never let a later reply borrow it.
                if let Some(conversation)=input.conversation_id {
                    conn.execute("UPDATE channel_subscriptions SET quote_message_key='',quote_after_seq=0,reply_context_token='' WHERE channel_id=?1 AND conversation_id=?2",params![id.to_string(),conversation.to_string()])?;
                }
                if status == "claimed" {
                    continue;
                }
                queue_text(conn,&read(conn,id)?,&format!("interrupted:{key}"),"服务重启中断了上一条消息的处理。请先查看会话中的执行结果，再决定是否重新发送。",&input.context_token,"")?;
            }
            conn.execute("UPDATE channel_inbox SET status='pending',claimed_at=0 WHERE status='claimed'",[])?;
            conn.execute("UPDATE channel_inbox SET status='interrupted',payload='{}' WHERE status IN ('processing','running')",[])?;
            Ok(())
        }).await
    }
}

// Stable per-recipient ids keep retries independent without changing existing private ids.
fn notification_key(channel: &Channel, key: &str, destination: &str) -> String {
    if destination == channel.destination() {
        key.to_owned()
    } else {
        format!("{key}:group:{destination}")
    }
}

/// Cron results use the normal outbox without subscribing the channel to the new chat.
pub(super) fn queue_cron_result(
    conn: &Connection,
    channel_id: Uuid,
    execution_id: Uuid,
    status: &str,
    workspace: &std::path::Path,
    attachments: &std::path::Path,
) -> AppResult<()> {
    let channel = notification_channel(conn, channel_id)?;
    let key = format!("cron:{execution_id}");
    let destinations = channel.notification_destinations();
    if status == "completed" {
        // Only the final public reply, after any group delegation has settled.
        let reply: Option<(String, String)> = conn
            .query_row(
                "SELECT COALESCE(a.name, e.agent_name, '智能体'), m.content
             FROM scheduled_task_executions e
             JOIN conversation_messages m ON m.conversation_id = e.conversation_id
             LEFT JOIN agents a ON a.id = m.agent_id
             WHERE e.id = ?1 AND m.role = 'assistant' AND m.status = 'done'
               AND m.system_event_json IS NULL AND trim(m.content) != ''
               AND (m.tool_calls_json IS NULL OR m.tool_calls_json IN ('[]', 'null'))
             ORDER BY m.seq DESC LIMIT 1",
                [execution_id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((name, content)) = reply {
            for context in destinations {
                ReplyOutbox {
                    conn,
                    channel: &channel,
                    context_token: context,
                    workspace,
                    attachments,
                }
                .queue(
                    &notification_key(&channel, &key, context),
                    "定时任务执行完成",
                    &name,
                    &content,
                    None,
                )?;
            }
            return Ok(());
        }
    }
    // Provider errors and internal tool output stay in the local execution history.
    let notice = match status {
        "completed" => "定时任务已完成，没有可发送的回复。",
        "cancelled" => "定时任务已取消。",
        _ => "定时任务执行失败，请在 WeiAgent 中查看详情。",
    };
    for context in destinations {
        queue_text(
            conn,
            &channel,
            &notification_key(&channel, &key, context),
            notice,
            context,
            "",
        )?;
    }
    Ok(())
}

struct ReplyOutbox<'a> {
    conn: &'a Connection,
    channel: &'a Channel,
    context_token: &'a str,
    workspace: &'a std::path::Path,
    attachments: &'a std::path::Path,
}

impl ReplyOutbox<'_> {
    /// Returns whether the inbound quote was attached to an outgoing item.
    fn queue(
        &self,
        key: &str,
        title: &str,
        name: &str,
        content: &str,
        quote: Option<&str>,
    ) -> AppResult<bool> {
        let mut extraction = attachments::extract(content);
        if !extraction.text.trim().is_empty() {
            extraction.text = delivery::reply(self.channel, title, name, &extraction.text);
        }
        self.queue_extracted(key, &extraction, quote)
    }

    fn queue_extracted(
        &self,
        key: &str,
        extraction: &attachments::Extraction,
        mut quote: Option<&str>,
    ) -> AppResult<bool> {
        let had_quote = quote.is_some();
        let mut queued = 0;
        if !extraction.text.trim().is_empty() {
            queue_text(
                self.conn,
                self.channel,
                key,
                &extraction.text,
                self.context_token,
                quote.take().unwrap_or(""),
            )?;
            queued += 1;
        }
        let mut skipped = Vec::new();
        for mut media in extraction.media.iter().cloned() {
            match outbox_media_path(self.workspace, self.attachments, &media.path, media.kind) {
                Ok(path) => media.path = path.to_string_lossy().into_owned(),
                Err(reason) => {
                    skipped.push(reason.describe(&media.path));
                    continue;
                }
            }
            queue_media(
                self.conn,
                self.channel.id,
                key,
                queued,
                &media,
                self.context_token,
                quote.take().unwrap_or(""),
            )?;
            queued += 1;
        }
        if extraction.dropped > 0 {
            skipped.push(format!(
                "另有 {} 个附件超过单条最多 {} 个的上限，未发送",
                extraction.dropped,
                attachments::MAX_MEDIA
            ));
        }
        if !skipped.is_empty() {
            let notice = attachments::skipped_notice(&skipped);
            queue_text(
                self.conn,
                self.channel,
                &format!("{key}:skipped"),
                &notice,
                self.context_token,
                quote.take().unwrap_or(""),
            )?;
        }
        Ok(had_quote && quote.is_none())
    }
}

fn queue_text(
    conn: &Connection,
    channel: &Channel,
    key: &str,
    text: &str,
    context: &str,
    quote: &str,
) -> AppResult<()> {
    let id = channel.id;
    let parts = crate::domain::channels::delivery::parts(channel, key, text, context, quote)?;
    for (index, body) in parts.iter().enumerate() {
        let item_quote = if index == 0 { quote } else { "" };
        conn.execute("INSERT OR IGNORE INTO channel_outbox(channel_id,id,text,context_token,quote_id) VALUES(?1,?2,?3,?4,?5)",params![id.to_string(),format!("{key}:{index}"),body,context,item_quote])?;
    }
    Ok(())
}

/// Persist a bounded local quote cache. iLink may send only `ref_msg.svr_id` for
/// older clients, so the original body and media must survive independently of
/// the conversation transcript.
fn remember_message(
    conn: &Connection,
    id: Uuid,
    message_id: &str,
    body: &str,
    media: &[ChannelMedia],
    direction: &str,
) -> AppResult<()> {
    if message_id.is_empty() || (body.trim().is_empty() && media.is_empty()) {
        return Ok(());
    }
    let media_json = serde_json::to_string(media)?;
    conn.execute(
        "INSERT INTO channel_message_refs(channel_id,message_id,body,media_json,direction,created_at)
         VALUES(?1,?2,?3,?4,?5,unixepoch())
         ON CONFLICT(channel_id,message_id) DO UPDATE SET
           body=CASE WHEN excluded.body<>'' THEN excluded.body ELSE channel_message_refs.body END,
           media_json=CASE WHEN excluded.media_json<>'[]' THEN excluded.media_json ELSE channel_message_refs.media_json END,
           direction=excluded.direction,
           created_at=excluded.created_at",
        params![id.to_string(), message_id, body, media_json, direction],
    )?;
    conn.execute(
        "DELETE FROM channel_message_refs
         WHERE channel_id=?1 AND (created_at < unixepoch()-30*86400 OR message_id IN (
           SELECT message_id FROM channel_message_refs WHERE channel_id=?1
           ORDER BY created_at DESC LIMIT -1 OFFSET 5000
         ))",
        [id.to_string()],
    )?;
    Ok(())
}

/// Queue one media message; the text column stays empty so a retry never duplicates text.
fn queue_media(
    conn: &Connection,
    id: Uuid,
    key: &str,
    index: usize,
    media: &ChannelMedia,
    context: &str,
    quote: &str,
) -> AppResult<()> {
    conn.execute(
        "INSERT OR IGNORE INTO channel_outbox(channel_id,id,text,context_token,media_kind,media_path,quote_id) VALUES(?1,?2,'',?3,?4,?5,?6)",
        params![
            id.to_string(),
            format!("{key}:m{index}"),
            context,
            media.kind.as_str(),
            media.path,
            quote
        ],
    )?;
    Ok(())
}

/// Only files under the dedicated attachments directory may leave the machine
/// through chat. This prevents transcripts, backups, and other workspace data
/// from being exfiltrated by a model-generated attachment marker.
fn outbox_media_path(
    workspace: &std::path::Path,
    allowed_root: &std::path::Path,
    raw: &str,
    kind: MediaKind,
) -> Result<std::path::PathBuf, crate::domain::channels::attachments::MediaSkip> {
    use crate::domain::channels::attachments::MediaSkip;
    let candidate = if std::path::Path::new(raw).is_absolute() {
        std::path::PathBuf::from(raw)
    } else {
        workspace.join(raw)
    };
    let path = candidate.canonicalize().map_err(|_| MediaSkip::Missing)?;
    let root = allowed_root
        .canonicalize()
        .map_err(|_| MediaSkip::OutsideWorkspace)?;
    if !path.starts_with(&root) {
        return Err(MediaSkip::OutsideWorkspace);
    }
    let metadata = std::fs::metadata(&path).map_err(|_| MediaSkip::Missing)?;
    if !metadata.is_file() {
        return Err(MediaSkip::Missing);
    }
    if metadata.len() == 0 {
        return Err(MediaSkip::Empty);
    }
    if metadata.len() > crate::domain::channels::attachments::MAX_OUTBOUND_BYTES {
        return Err(MediaSkip::TooLarge);
    }
    if kind == MediaKind::Image && validate_image_path(&path).is_err() {
        return Err(MediaSkip::InvalidImage);
    }
    Ok(path)
}

fn validate_image_path(path: &std::path::Path) -> AppResult<()> {
    let expected = match path
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("png") => image::ImageFormat::Png,
        Some("jpg" | "jpeg") => image::ImageFormat::Jpeg,
        Some("webp") => image::ImageFormat::WebP,
        Some("gif") => image::ImageFormat::Gif,
        _ => {
            return Err(AppError::BadRequest(
                "图片附件只支持 PNG、JPEG、WebP 或 GIF".into(),
            ));
        }
    };
    let reader = image::ImageReader::open(path)
        .map_err(|_| AppError::BadRequest("图片附件无法读取".into()))?
        .with_guessed_format()
        .map_err(|_| AppError::BadRequest("图片附件格式无效".into()))?;
    if reader.format() != Some(expected) {
        return Err(AppError::BadRequest("图片内容与文件扩展名不一致".into()));
    }
    let (width, height) = reader
        .into_dimensions()
        .map_err(|_| AppError::BadRequest("图片附件尺寸无效".into()))?;
    if u64::from(width).saturating_mul(u64::from(height)) > 50_000_000 {
        return Err(AppError::BadRequest("图片附件尺寸过大".into()));
    }
    Ok(())
}

impl Store {
    pub async fn reset_channel_connection(&self, id: Uuid) -> AppResult<()> {
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                let mut c = read(&tx, id)?;
                c.feishu = None;
                c.token.clear();
                c.owner_id.clear();
                c.bot_id.clear();
                c.context_token.clear();
                c.sync_cursor.clear();
                c.login = None;
                c.status = "disconnected".into();
                c.last_error = None;
                c.session_paused_until = None;
                c.last_received_at = None;
                c.last_sent_at = None;
                for table in [
                    "feishu_routes",
                    "channel_inbox",
                    "channel_outbox",
                    "channel_subscriptions",
                    "channel_message_refs",
                ] {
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
                    for table in [
                        "feishu_routes",
                        "channel_inbox",
                        "channel_outbox",
                        "channel_subscriptions",
                        "channel_message_refs",
                    ] {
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
                c.session_paused_until = None;
                if let Some(login) = &mut c.login {
                    login.status = "connected".into();
                    login.qrcode.clear();
                    login.qr_content.clear();
                    login.pin = None;
                    login.bot_spam_ticket = None;
                    login.ticket_expires_at = None;
                    login.auth_url = None;
                    login.auth_status = None;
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

fn input_preview(text: &str) -> String {
    const LIMIT: usize = 180;
    let compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut preview = compact.chars().take(LIMIT).collect::<String>();
    if compact.chars().count() > LIMIT {
        preview.push('…');
    }
    preview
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
                AND NOT EXISTS(SELECT 1 FROM channel_inbox i WHERE i.channel_id=?1 AND i.status IN ('pending','claimed','processing','running') AND json_extract(i.payload,'$.conversation_id')=s.conversation_id)", params![id.to_string(),channel.conversation_id.to_string(),active])?;
            Ok(())
        }).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_image_extension_and_content() {
        let directory = tempfile::tempdir().unwrap();
        let valid = directory.path().join("valid.png");
        image::RgbaImage::from_pixel(1, 1, image::Rgba([10, 20, 30, 255]))
            .save(&valid)
            .unwrap();
        assert!(validate_image_path(&valid).is_ok());

        let fake = directory.path().join("fake.png");
        std::fs::write(&fake, b"not an image").unwrap();
        assert!(validate_image_path(&fake).is_err());

        let mismatched = directory.path().join("mismatched.webp");
        std::fs::copy(&valid, &mismatched).unwrap();
        assert!(validate_image_path(&mismatched).is_err());

        let unsupported = directory.path().join("drawing.svg");
        std::fs::write(&unsupported, b"<svg></svg>").unwrap();
        assert!(validate_image_path(&unsupported).is_err());
    }

    #[test]
    fn outbound_media_is_limited_to_attachments_and_bounded_by_size() {
        use crate::domain::channels::{MediaKind, attachments::MediaSkip};

        let directory = tempfile::tempdir().unwrap();
        let workspace = directory.path().join("workspace");
        let attachments = workspace.join("attachments");
        std::fs::create_dir_all(&attachments).unwrap();
        std::fs::write(workspace.join("memory.md"), b"private").unwrap();
        std::fs::write(attachments.join("report.txt"), b"ok").unwrap();
        let large = std::fs::File::create(attachments.join("large.bin")).unwrap();
        large
            .set_len(crate::domain::channels::attachments::MAX_OUTBOUND_BYTES + 1)
            .unwrap();
        drop(large);

        assert!(matches!(
            outbox_media_path(&workspace, &attachments, "memory.md", MediaKind::File),
            Err(MediaSkip::OutsideWorkspace)
        ));
        assert!(
            outbox_media_path(
                &workspace,
                &attachments,
                "attachments/report.txt",
                MediaKind::File
            )
            .is_ok()
        );
        assert!(matches!(
            outbox_media_path(
                &workspace,
                &attachments,
                "attachments/large.bin",
                MediaKind::File
            ),
            Err(MediaSkip::TooLarge)
        ));
    }
}
