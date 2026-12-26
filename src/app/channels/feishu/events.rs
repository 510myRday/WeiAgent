use super::*;
use tokio::time::sleep;

fn string<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn mention<'a>(m: &'a Value, bot: &str) -> Option<&'a str> {
    if bot.is_empty() {
        return None;
    }
    m["mentions"]
        .as_array()?
        .iter()
        .find(|v| v["id"]["open_id"] == bot)?
        .get("key")?
        .as_str()
        .filter(|s| !s.is_empty())
}

fn topic_root(m: &Value) -> &str {
    ["root_id", "thread_id", "message_id"]
        .iter()
        .map(|k| string(m, k))
        .find(|v| !v.is_empty())
        .unwrap_or_default()
}

fn content(m: &Value) -> Value {
    serde_json::from_str(string(m, "content")).unwrap_or(Value::Null)
}

fn parse_post(data: &Value, media: &mut Vec<(MediaKind, String, String)>) -> String {
    let post = if data["content"].is_array() {
        data
    } else {
        data.as_object()
            .and_then(|o| o.values().find(|v| v["content"].is_array()))
            .unwrap_or(data)
    };
    let mut text = string(post, "title").to_string();
    for line in post["content"].as_array().into_iter().flatten() {
        if !text.is_empty() {
            text.push('\n')
        }
        for item in line.as_array().into_iter().flatten() {
            match string(item, "tag") {
                "text" | "code_block" | "md" => text.push_str(string(item, "text")),
                "a" => {
                    text.push_str(string(item, "text"));
                    text.push(' ');
                    text.push_str(string(item, "href"));
                }
                "img" => media.push((
                    MediaKind::Image,
                    string(item, "image_key").into(),
                    String::new(),
                )),
                "media" => media.push((
                    MediaKind::Video,
                    string(item, "file_key").into(),
                    String::new(),
                )),
                _ => {}
            }
        }
    }
    text
}

impl Client {
    pub(super) async fn event(
        &self,
        state: &AppState,
        id: Uuid,
        generation: Uuid,
        payload: Value,
    ) -> AppResult<Option<Value>> {
        let c = state.store.get_channel(id).await?;
        let header = &payload["header"];
        let Some(f) = c
            .feishu
            .as_ref()
            .filter(|f| c.enabled && f.generation == generation && header["app_id"] == f.app_id)
        else {
            return Ok(None);
        };
        let e = &payload["event"];
        let tenant = match string(header, "tenant_key") {
            "" if header["event_type"] == "card.action.trigger" => {
                string(&e["operator"], "tenant_key")
            }
            other => other,
        };
        if tenant.is_empty() {
            return Ok(None);
        }
        if header["event_type"] == "card.action.trigger" {
            return self.action(state, &c, f, tenant, e).await.map(Some);
        }
        let m = &e["message"];
        let sender = &e["sender"];
        let user = string(&sender["sender_id"], "open_id");
        let chat = string(m, "chat_id");
        let key = string(m, "message_id");
        if header["event_type"] != "im.message.receive_v1"
            || sender["sender_type"] != "user"
            || !valid_id(user, "ou_")
            || !valid_id(key, "om_")
            || !valid_id(chat, "oc_")
        {
            return Ok(None);
        }
        let private = m["chat_type"] == "p2p";
        let body = content(m);
        let bind = string(&body, "text").trim();
        if private && m["message_type"] == "text" && bind.starts_with("/bind") {
            if !c.bound()
                && let Some(code) = bind.strip_prefix("/bind ")
            {
                state
                    .store
                    .bind_feishu_owner(
                        id,
                        generation,
                        tenant.into(),
                        user.into(),
                        chat.into(),
                        hash_pair(id, code.trim()),
                    )
                    .await?;
            }
            return Ok(None);
        }
        if !c.bound() || f.tenant_key != tenant {
            return Ok(None);
        }
        // Identity lookup is deliberately independent of agent access. Reply
        // only to this user's direct message, never to a supplied destination.
        if private && m["message_type"] == "text" && bind == "/whoami" {
            state
                .store
                .queue_channel_text(
                    id,
                    format!("identity:{key}"),
                    user.to_owned(),
                    chat.to_owned(),
                )
                .await?;
            return Ok(None);
        }
        if !private
            && (m["chat_type"] != "group"
                || !f.accepts_group(chat)
                || mention(m, &f.bot_open_id).is_none())
        {
            return Ok(None);
        }
        let context = if user == c.owner_id {
            if private && f.chat_id != chat {
                return Ok(None);
            }
            chat.to_owned()
        } else if let Some(context) = f.member_context(user, chat, private) {
            context
        } else {
            return Ok(None);
        };
        let mut message = m.clone();
        message["weiagent_context"] = context.into();
        state
            .store
            .store_feishu_event(id, generation, key.into(), message)
            .await?;
        Ok(None)
    }

    async fn action(
        &self,
        state: &AppState,
        c: &Channel,
        f: &FeishuConfig,
        tenant: &str,
        e: &Value,
    ) -> AppResult<Value> {
        let denied = json!({"toast":{"type":"error","content":"操作已过期，或无权审批。"}});
        let action = &e["action"]["value"];
        if !f.options.approvals
            || !c.bound()
            || tenant != f.tenant_key
            || e["operator"]["open_id"] != c.owner_id
            || e["context"]["open_chat_id"] != f.chat_id
            || action["channel"] != c.id.to_string()
        {
            return Ok(denied);
        }
        let Ok(cid) = Uuid::parse_str(string(action, "conversation")) else {
            return Ok(denied);
        };
        let decision = match string(action, "decision") {
            "approve" => "/approve",
            "reject" => "/reject",
            _ => return Ok(denied),
        };
        if !state
            .store
            .pending_channel_inputs(c.id)
            .await?
            .iter()
            .any(|i| i.run_id.is_some() && i.conversation_id == Some(cid))
        {
            return Ok(denied);
        }
        let mut target = c.clone();
        target.conversation_id = cid;
        match commands::control(
            state,
            &target,
            &format!("{decision} {}", string(action, "approval")),
        )
        .await
        {
            Ok(Some(message)) => Ok(
                json!({"toast":{"type":"success","content":message},"card":{"type":"raw","data":{"elements":[{"tag":"div","text":{"tag":"plain_text","content":message}}]}}}),
            ),
            _ => Ok(denied),
        }
    }

    pub(super) async fn prepare_loop(&self, state: &AppState, id: Uuid) {
        loop {
            let Ok(c) = state.store.get_channel(id).await else {
                return;
            };
            if c.enabled
                && c.bound()
                && let Some(f) = &c.feishu
                && let Ok(Some((key, m))) = state.store.next_feishu_event(id).await
            {
                let chat = string(&m, "chat_id");
                let context = m["weiagent_context"].as_str().unwrap_or(chat);
                let input = if f.recipient(context) != Some(chat) {
                    None
                } else {
                    match self.prepare(state, &c, f, &m).await {
                        Ok(input) => Some(input),
                        Err(error) => {
                            tracing::warn!(channel_id=%id,%error,"could not prepare Feishu message");
                            let notice = "无法读取消息或附件。请检查文件大小和格式，并确认应用有读取消息资源的权限（如 im:message:readonly），然后重发。";
                            if state
                                .store
                                .queue_channel_text(
                                    id,
                                    format!("prepare:{key}"),
                                    notice.into(),
                                    context.to_owned(),
                                )
                                .await
                                .is_err()
                            {
                                sleep(Duration::from_secs(2)).await;
                                continue;
                            }
                            None
                        }
                    }
                };
                if state
                    .store
                    .prepare_feishu_event(id, f.generation, key, input)
                    .await
                    .is_ok()
                {
                    continue;
                }
            }
            sleep(Duration::from_millis(350)).await;
        }
    }

    pub(super) async fn prepare(
        &self,
        state: &AppState,
        c: &Channel,
        f: &FeishuConfig,
        m: &Value,
    ) -> AppResult<ChannelInput> {
        let key = string(m, "message_id");
        let chat = string(m, "chat_id");
        let context = m["weiagent_context"].as_str().unwrap_or(chat);
        if f.recipient(context) != Some(chat) {
            return Err(AppError::NotFound);
        }
        let member = context.starts_with("member:");
        let text_only = context.starts_with("member:chat:");
        let data = content(m);
        let mut media = Vec::new();
        let mut text = match string(m, "message_type") {
            "text" => string(&data, "text").to_owned(),
            "post" => parse_post(&data, &mut media),
            "image" => {
                media.push((
                    MediaKind::Image,
                    string(&data, "image_key").into(),
                    String::new(),
                ));
                String::new()
            }
            kind @ ("file" | "audio" | "media") => {
                let kind = match kind {
                    "audio" => MediaKind::Voice,
                    "media" => MediaKind::Video,
                    _ => MediaKind::File,
                };
                media.push((
                    kind,
                    string(&data, "file_key").into(),
                    string(&data, "file_name").into(),
                ));
                String::new()
            }
            _ => String::new(),
        };
        if let Some(tag) = mention(m, &f.bot_open_id) {
            text = text.replace(tag, "");
        }
        let text = text.trim().to_string();
        let group = m["chat_type"] == "group";
        let conversation_id = if member {
            // Even fixed groups must never lend a guest the owner's history.
            let mut route = context.to_string();
            if group && f.options.group_mode == GroupMode::Topic {
                route.push(':');
                route.push_str(topic_root(m));
            }
            Some(state.store.feishu_route(c, route).await?)
        } else if group {
            let route = match f.options.group_mode {
                GroupMode::Off => return Err(AppError::NotFound),
                GroupMode::Fixed => None,
                GroupMode::Chat => Some(chat.to_owned()),
                GroupMode::Topic => Some(format!("{chat}:{}", topic_root(m))),
            };
            Some(match route {
                Some(route) => state.store.feishu_route(c, route).await?,
                None => c.conversation_id,
            })
        } else {
            None
        };
        let blocked_media = text_only && !media.is_empty();
        if text_only {
            media.clear();
        }
        let mut attachments = Vec::new();
        let mut budget = 200 * 1024 * 1024;
        if media.len() > 9 {
            return Err(AppError::BadRequest("单条消息最多接收 9 个附件".into()));
        }
        for (kind, resource, name) in media {
            let file = self
                .download(
                    state,
                    c,
                    key,
                    kind,
                    &resource,
                    &name,
                    budget.min(100 * 1024 * 1024),
                )
                .await?;
            budget = budget.saturating_sub(tokio::fs::metadata(&file.path).await?.len() as usize);
            attachments.push(file);
        }
        let parent = string(m, "parent_id");
        let quote = if !member && valid_id(parent, "om_") {
            state
                .store
                .channel_message_quote(c.id, parent.into())
                .await?
        } else {
            None
        };
        Ok(ChannelInput {
            key: key.into(),
            reply_to_id: key.into(),
            context_token: context.into(),
            conversation_id,
            unsupported: blocked_media || (text.is_empty() && attachments.is_empty()),
            text,
            attachments,
            quote,
            run_id: None,
            queued_notice_sent: false,
        })
    }
}
