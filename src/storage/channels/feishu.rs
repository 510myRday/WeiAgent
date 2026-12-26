//! Long-connection events enter the same durable inbox as WeChat, before
//! downloading files or running any user code. Only one preparer per channel.
use super::*;

use serde_json::Value;

impl Store {
    pub async fn store_feishu_event(
        &self,
        id: Uuid,
        generation: Uuid,
        key: String,
        message: Value,
    ) -> AppResult<()> {
        self.database.call(move |conn| {
            let tx=conn.transaction()?;
            let mut c=read(&tx,id)?;
            if !c.enabled || !c.bound() || c.feishu.as_ref().is_none_or(|f| f.generation!=generation) {return Ok(())}
            if tx.execute("INSERT OR IGNORE INTO channel_inbox(channel_id,message_key,status,payload) VALUES(?1,?2,'received',?3)",params![id.to_string(),key,message.to_string()])? > 0 {
                c.last_received_at=Some(Utc::now());
                write(&tx,&c)?;
            }
            tx.commit()?;
            Ok(())
        }).await
    }

    pub async fn next_feishu_event(&self, id: Uuid) -> AppResult<Option<(String, Value)>> {
        self.database.read(move |conn| {
            let row:Option<(String,String)>=conn.query_row("SELECT message_key,payload FROM channel_inbox WHERE channel_id=?1 AND status='received' ORDER BY rowid LIMIT 1",[id.to_string()], |r|Ok((r.get(0)?,r.get(1)?))).optional()?;
            row.map(|(key,value)|Ok((key,serde_json::from_str(&value)?))).transpose()
        }).await
    }

    pub async fn prepare_feishu_event(
        &self,
        id: Uuid,
        generation: Uuid,
        key: String,
        input: Option<ChannelInput>,
    ) -> AppResult<()> {
        self.database.call(move |conn| {
            let tx=conn.transaction()?;
            let c=read(&tx,id)?;
            if !c.enabled || c.feishu.as_ref().is_none_or(|f|f.generation!=generation){return Ok(())}
            let (payload,status)=if let Some(input)=input {
                remember_message(&tx,id,&input.key,&input.text,&input.attachments,"inbound")?;
                (serde_json::to_string(&input)?,"pending")
            } else {("{}".into(),"done")};
            tx.execute("UPDATE channel_inbox SET payload=?3,status=?4 WHERE channel_id=?1 AND message_key=?2 AND status='received'",params![id.to_string(),key,payload,status])?;
            tx.commit()?;
            Ok(())
        }).await
    }

    pub async fn feishu_route(&self, channel: &Channel, route: String) -> AppResult<Uuid> {
        let id = channel.id;
        let target = channel.target;
        let label = if route.starts_with("member:") && route.contains(":dm:") {
            "飞书成员私聊"
        } else {
            "飞书群聊"
        };
        // Keep existing group route keys. Private agents have their own namespace.
        let route = match target {
            ChannelTarget::Agent(id) => format!("agent:{id}:{route}"),
            ChannelTarget::Group(id) => format!("{id}:{route}"),
        };
        let generation = channel.feishu.as_ref().map(|f| f.generation);
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                let c = read(&tx, id)?;
                if !c.enabled
                    || c.target != target
                    || conversation_target(&tx, c.conversation_id)? != Some(target)
                    || c.feishu.as_ref().map(|f| f.generation) != generation
                {
                    return Err(AppError::Conflict("渠道已变更".into()));
                }
                let existing: Option<String> = tx.query_row(
                "SELECT conversation_id FROM feishu_routes WHERE channel_id=?1 AND route=?2",
                params![id.to_string(),route],|r| r.get(0),
            ).optional()?;
                if let Some(value) = existing {
                    return Uuid::parse_str(&value).map_err(|_| AppError::NotFound);
                }
                let now = Utc::now();
                let suffix = route
                    .get(route.len().saturating_sub(8)..)
                    .unwrap_or("新会话");
                let conversation = crate::domain::Conversation {
                    id: Uuid::new_v4(),
                    agent_id: match target {
                        ChannelTarget::Agent(id) => id,
                        ChannelTarget::Group(id) => crate::storage::groups::read_group(&tx, id)?.coordinator_agent_id,
                    },
                    title: format!("{label} · {suffix}"),
                    message_count: 0,
                    is_pinned: false,
                    goal_mode: false,
                    context_checkpoint: None,
                    created_at: now,
                    updated_at: now,
                };
                crate::storage::conversation_db::create_conversation_conn(&tx, &conversation)?;
                if let ChannelTarget::Group(group_id) = target {
                    tx.execute(
                        "INSERT INTO group_conversations(conversation_id,group_id) VALUES(?1,?2)",
                        params![conversation.id.to_string(), group_id.to_string()],
                    )?;
                }
                tx.execute(
                    "INSERT INTO feishu_routes(channel_id,route,conversation_id) VALUES(?1,?2,?3)",
                    params![id.to_string(), route, conversation.id.to_string()],
                )?;
                tx.commit()?;
                Ok(conversation.id)
            })
            .await
    }

    /// Only publish assistant output following this specific user turn. Stop
    /// at a different user turn, even if the web UI has already started it.
    pub async fn capture_feishu_turn(
        &self,
        channel: &Channel,
        input: &ChannelInput,
        user: Uuid,
        related: std::collections::HashSet<String>,
    ) -> AppResult<()> {
        let id = channel.id;
        let conversation = input
            .conversation_id
            .unwrap_or(channel.conversation_id)
            .to_string();
        let context = input.context_token.clone();
        let quote = input.reply_to_id.clone();
        let workspace = self.terminal_workspace_dir.clone();
        let attachments = self.attachments_dir.clone();
        let generation = channel.feishu.as_ref().map(|f| f.generation);
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                let c = read(&tx, id)?;
                if !c.bound() || c.feishu.as_ref().map(|f| f.generation) != generation {
                    return Ok(());
                }
                let Some(f) = c.feishu.as_ref() else {
                    return Ok(());
                };
                if f.recipient(&context).is_none() {
                    return Ok(());
                }
                let thread = f.is_topic(&context);
                let title: Option<String> = tx
                    .query_row(
                        "SELECT title FROM conversations WHERE id=?1",
                        [&conversation],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(title) = title else { return Ok(()) };
                let out = ReplyOutbox {
                    conn: &tx,
                    channel: &c,
                    context_token: &context,
                    workspace: &workspace,
                    attachments: &attachments,
                };
                let mut first = true;
                {
                    let mut stmt = tx.prepare(
                        "SELECT m.id,m.role,m.content,COALESCE(a.name,'智能体')
                     FROM conversation_messages m LEFT JOIN agents a ON m.agent_id=a.id
                     WHERE m.conversation_id=?1 AND m.seq>(
                         SELECT seq FROM conversation_messages WHERE conversation_id=?1 AND id=?2
                     ) AND (m.role='user' OR (
                         m.role='assistant' AND m.status='done' AND m.system_event_json IS NULL
                         AND (m.tool_calls_json IS NULL OR m.tool_calls_json IN ('[]','null'))
                     )) ORDER BY m.seq",
                    )?;
                    let mut rows = stmt.query(params![conversation, user.to_string()])?;
                    while let Some(row) = rows.next()? {
                        let message_id: String = row.get(0)?;
                        if row.get::<_, String>(1)? == "user" {
                            // Multiple direct mentions and guidance can append extra user rows.
                            if !related.contains(&message_id) {
                                break;
                            }
                            continue;
                        }
                        let key = format!("reply:{message_id}");
                        // Chat-only replies are text, even when the model prints
                        // a marker referring to an existing local attachment.
                        if context.starts_with("member:chat:") {
                            let content: String = row.get(2)?;
                            queue_text(
                                &tx,
                                &c,
                                &key,
                                &content,
                                &context,
                                if first || thread { &quote } else { "" },
                            )?;
                            first = false;
                        } else {
                            let used = out.queue(
                                &key,
                                &title,
                                &row.get::<_, String>(3)?,
                                &row.get::<_, String>(2)?,
                                (first || thread).then_some(quote.as_str()),
                            )?;
                            first &= !used;
                        }
                        if thread {
                            // Keep every chunk and attachment in the originating topic.
                            tx.execute(
                                "UPDATE channel_outbox SET quote_id=?3 WHERE channel_id=?1
                             AND substr(id,1,length(?2))=?2 AND status='pending'",
                                params![id.to_string(), format!("{key}:"), quote],
                            )?;
                        }
                    }
                }
                tx.commit()?;
                Ok(())
            })
            .await
    }

    pub async fn bind_feishu_owner(
        &self,
        id: Uuid,
        generation: Uuid,
        tenant: String,
        owner: String,
        chat: String,
        hash: String,
    ) -> AppResult<()> {
        self.database
            .call(move |conn| {
                let tx = conn.transaction()?;
                let mut c = read(&tx, id)?;
                if !c.enabled || c.bound() {
                    return Ok(());
                }
                let Some(f) = c.feishu.as_mut().filter(|f| f.generation == generation) else {
                    return Ok(());
                };
                if f.pair_until <= Utc::now().timestamp()
                    || f.attempts_left == 0
                    || f.pair_hash.is_empty()
                {
                    return Ok(());
                }
                f.attempts_left -= 1;
                if f.pair_hash == hash {
                    f.tenant_key = tenant;
                    f.chat_id = chat.clone();
                    f.pair_hash.clear();
                    f.attempts_left = 0;
                    c.owner_id = owner;
                    c.status = "connected".into();
                    c.last_error = None;

                    queue_text(
                        &tx,
                        &c,
                        "paired",
                        "✅ 已绑定 WeiAgent。发送 /help 查看指令。",
                        &chat,
                        "",
                    )?;
                } else if f.attempts_left == 0 {
                    c.last_error = Some("配对码尝试次数已用完，请重新生成。".into());
                }
                write(&tx, &c)?;
                tx.commit()?;
                Ok(())
            })
            .await
    }
}
