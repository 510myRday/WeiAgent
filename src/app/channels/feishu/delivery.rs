use super::*;
use crate::domain::channels::delivery::feishu::{
    CARD_BYTES, approval_action, card, request_body, use_card,
};
use reqwest::multipart::{Form, Part};
use std::time::Instant;

pub(super) struct Progress {
    generation: Uuid,
    message: String,
    last: String,
    updated: Instant,
}

impl Client {
    pub(super) async fn download(
        &self,
        state: &AppState,
        c: &Channel,
        message: &str,
        kind: MediaKind,
        key: &str,
        name: &str,
        max: usize,
    ) -> AppResult<ChannelMedia> {
        if !valid_id(message, "om_") || !valid_id(key, "") || max == 0 {
            return Err(AppError::BadRequest("附件参数无效".into()));
        }
        let ty = if kind.is_image() { "image" } else { "file" };
        let token = self
            .token(state, c.id, c.feishu.as_ref().ok_or(AppError::NotFound)?)
            .await?;
        let mut response = self
            .http
            .get(self.url(&format!(
                "im/v1/messages/{message}/resources/{key}?type={ty}"
            )))
            .bearer_auth(token)
            .timeout(Duration::from_secs(120))
            .send()
            .await
            .map_err(client::network)?;
        if !response.status().is_success()
            || response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.starts_with("application/json"))
        {
            return Err(client::api_error(response.status().as_u16() as i64));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(client::network)? {
            if bytes.len() + chunk.len() > max {
                return Err(AppError::BadRequest("附件过大".into()));
            }
            bytes.extend_from_slice(&chunk);
        }
        if bytes.is_empty() {
            return Err(AppError::BadRequest("附件为空".into()));
        }
        let filename = if kind == MediaKind::Voice {
            "audio.opus"
        } else {
            name
        };
        let stored = if kind == MediaKind::Voice {
            MediaKind::File
        } else {
            kind
        };
        let mut result = media::save_inbound(
            &state.store.terminal_workspace_dir,
            c.id,
            &json!({"file_item":{"file_name":filename}}),
            stored,
            &bytes,
        )
        .await?;
        result.kind = kind;
        Ok(result)
    }

    async fn upload(
        &self,
        state: &AppState,
        c: &Channel,
        media: &ChannelMedia,
    ) -> AppResult<(&'static str, Value)> {
        let path = tokio::fs::canonicalize(&media.path).await?;
        let allowed = tokio::fs::canonicalize(&state.store.attachments_dir).await?;
        let max = if media.kind.is_image() { 10 } else { 30 } * 1024 * 1024;
        if !path.starts_with(allowed) || tokio::fs::metadata(&path).await?.len() > max {
            return Err(AppError::BadRequest(
                "飞书附件路径无效或超过平台大小限制".into(),
            ));
        }
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("file")
            .to_owned();
        let bytes = tokio::fs::read(&path).await?;
        if bytes.is_empty() || bytes.len() as u64 > max {
            return Err(AppError::BadRequest("附件大小无效".into()));
        }
        let part = Part::bytes(bytes)
            .file_name(name.clone())
            .mime_str(
                mime_guess::from_path(&name)
                    .first_or_octet_stream()
                    .essence_str(),
            )
            .map_err(client::network)?;
        let (path, form, ty, key) = if media.kind.is_image() {
            (
                "images",
                Form::new()
                    .text("image_type", "message")
                    .part("image", part),
                "image",
                "image_key",
            )
        } else {
            let (file_type, ty) = match media.kind {
                MediaKind::Voice if name.to_lowercase().ends_with(".opus") => ("opus", "audio"),
                MediaKind::Video if name.to_lowercase().ends_with(".mp4") => ("mp4", "media"),
                _ => ("stream", "file"),
            };
            (
                "files",
                Form::new()
                    .text("file_type", file_type)
                    .text("file_name", name)
                    .part("file", part),
                ty,
                "file_key",
            )
        };
        let data = self
            .api(
                state,
                c,
                self.http
                    .post(self.url(&format!("im/v1/{path}")))
                    .multipart(form)
                    .timeout(Duration::from_secs(120)),
            )
            .await?;
        let value = data["data"][key]
            .as_str()
            .ok_or_else(|| client::api_error(-1))?;
        Ok((ty, json!({(key):value})))
    }

    async fn post(
        &self,
        state: &AppState,
        c: &Channel,
        d: &ChannelDelivery,
        ty: &str,
        content: Value,
    ) -> AppResult<String> {
        let f = c.feishu.as_ref().ok_or(AppError::NotFound)?;
        let reply = valid_id(&d.quote, "om_");
        let recipient = if reply {
            None
        } else {
            Some(f.recipient(&d.context_token).ok_or(AppError::NotFound)?)
        };
        let mut body = request_body(
            c.id,
            &d.id,
            recipient,
            f.is_topic(&d.context_token),
            ty,
            content,
        );
        // A long approval or a change to the card setting after enqueue
        // must not cause us to send an oversized interactive request.
        if ty == "interactive" && body.to_string().len() > CARD_BYTES {
            body = request_body(
                c.id,
                &d.id,
                recipient,
                f.is_topic(&d.context_token),
                "text",
                json!({"text": d.text}),
            );
        }
        let url = if reply {
            self.url(&format!("im/v1/messages/{}/reply", d.quote))
        } else {
            self.url("im/v1/messages?receive_id_type=chat_id")
        };
        let result = self.api(state, c, self.http.post(url).json(&body)).await?;
        result["data"]["message_id"]
            .as_str()
            .filter(|m| valid_id(m, "om_"))
            .map(String::from)
            .ok_or_else(|| client::api_error(-1))
    }

    async fn patch(
        &self,
        state: &AppState,
        c: &Channel,
        message: &str,
        text: &str,
    ) -> AppResult<()> {
        let url = self.url(&format!("im/v1/messages/{message}"));
        let body = json!({"content":card(text,None).to_string()});
        if body.to_string().len() > CARD_BYTES {
            return Err(AppError::BadRequest("飞书卡片内容过长".into()));
        }
        self.api(state, c, self.http.patch(url).json(&body)).await?;
        Ok(())
    }

    pub(in crate::app::channels) async fn send(
        &self,
        state: &AppState,
        c: &Channel,
        d: &ChannelDelivery,
    ) -> AppResult<SendResult> {
        let f = c.feishu.as_ref().ok_or(AppError::NotFound)?;
        // Queue identity replies to keep network calls out of the WebSocket
        // acknowledgement deadline. The only possible response is the sender's
        // own Open ID, quoted to the original private message.
        if let Some(message) =
            d.id.strip_prefix("identity:")
                .and_then(|id| id.strip_suffix(":0"))
            && c.bound()
            && valid_id(message, "om_")
            && valid_id(&d.text, "ou_")
            && valid_id(&d.context_token, "oc_")
            && d.media.is_none()
        {
            let identity = ChannelDelivery {
                id: d.id.clone(),
                quote: message.into(),
                context_token: d.context_token.clone(),
                text: String::new(),
                media: None,
            };
            let message_id = self
                .post(
                    state,
                    c,
                    &identity,
                    "text",
                    json!({"text":format!("你的飞书 Open ID：{}",d.text)}),
                )
                .await?;
            return Ok(SendResult {
                message_id: Some(message_id),
            });
        }
        let notification = d.id.starts_with("cron:") || d.id.starts_with("task-run:");
        let approval = d.id.starts_with("approval:");
        // A queued reply may outlive a member grant or a notification group.
        if (d.context_token.starts_with("member:") || d.id.contains(":group:"))
            && f.recipient(&d.context_token).is_none()
        {
            return Ok(SendResult { message_id: None });
        }
        if !c.bound()
            || f.recipient(&d.context_token).is_none()
            || (approval && d.context_token != f.chat_id)
        {
            return Err(AppError::BadRequest("飞书接收方未授权".into()));
        }
        if approval && !f.options.approvals
            || notification
                && (!f.options.notifications
                    || !f
                        .notification_destinations()
                        .contains(&d.context_token.as_str()))
        {
            return Ok(SendResult { message_id: None });
        }
        let message = if let Some(file) = &d.media {
            let (ty, content) = self.upload(state, c, file).await?;
            self.post(state, c, d, ty, content).await?
        } else {
            let action = approval_action(c.id, &d.id, &d.text);
            let rich = f.options.cards && use_card(&d.id, action.is_some());
            if rich && !d.quote.is_empty() {
                let mut items = self.progress.lock().await;
                if let Some(p) = items.remove(&d.quote)
                    && p.generation == f.generation
                    && self.patch(state, c, &p.message, &d.text).await.is_ok()
                {
                    return Ok(SendResult {
                        message_id: Some(p.message),
                    });
                }
            }
            if rich {
                match self
                    .post(state, c, d, "interactive", card(&d.text, action))
                    .await
                {
                    Ok(id) => id,
                    Err(AppError::Process(e)) if e.starts_with("飞书接口错误 23") => {
                        let plain = if approval {
                            d.text.clone()
                        } else {
                            crate::domain::channels::text::markdown(&d.text)
                        };
                        self.post(state, c, d, "text", json!({"text":plain}))
                            .await?
                    }
                    Err(e) => return Err(e),
                }
            } else {
                self.post(state, c, d, "text", json!({"text":d.text}))
                    .await?
            }
        };
        tokio::time::sleep(Duration::from_millis(220)).await;
        Ok(SendResult {
            message_id: Some(message),
        })
    }

    pub(super) async fn progress_loop(&self, state: &AppState, id: Uuid) {
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let Ok(c) = state.store.get_channel(id).await else {
                return;
            };
            let Some(f) = c
                .feishu
                .as_ref()
                .filter(|f| c.enabled && c.bound() && f.options.progress && f.options.cards)
            else {
                self.progress.lock().await.clear();
                continue;
            };
            let Ok(inputs) = state.store.pending_channel_inputs(id).await else {
                continue;
            };
            let mut active = HashSet::new();
            for input in inputs {
                let Some(run_id) = input.run_id else { continue };
                let Ok(run) = state.run_manager.get(run_id) else {
                    continue;
                };
                if run.status.is_terminal() || f.recipient(&input.context_token).is_none() {
                    continue;
                }
                let mut text = match run.phase.as_deref() {
                    Some("waiting_for_approval") => "🔐 等待审批",
                    Some("executing_tool") => "正在执行工具…",
                    Some("compacting_context") => "正在整理上下文…",
                    _ => "正在生成回复…",
                }
                .to_owned();
                if let Ok(sub) = state.run_manager.subscribe(run_id, 0) {
                    use crate::app::agent_executor::AgentRunEvent;
                    let mut draft = String::new();
                    for event in sub.replay {
                        match &event.event {
                            AgentRunEvent::Delta(delta) => draft.push_str(delta),
                            AgentRunEvent::Assistant(_) | AgentRunEvent::ToolCallStarted { .. } => {
                                draft.clear()
                            }
                            _ => {}
                        }
                    }
                    if !draft.is_empty() {
                        text.push_str("\n\n");
                        text.extend(draft.chars().take(1800));
                    }
                }
                active.insert(input.key.clone());
                let mut items = self.progress.lock().await;
                if let Some(p) = items.get_mut(&input.key) {
                    p.updated = Instant::now();
                    if p.last != text && self.patch(state, &c, &p.message, &text).await.is_ok() {
                        p.last = text;
                    }
                } else {
                    let d = ChannelDelivery {
                        id: format!("progress:{}", input.key),
                        text: text.clone(),
                        context_token: input.context_token,
                        quote: input.key.clone(),
                        media: None,
                    };
                    if let Ok(message) = self
                        .post(state, &c, &d, "interactive", card(&text, None))
                        .await
                    {
                        items.insert(
                            input.key,
                            Progress {
                                generation: f.generation,
                                message,
                                last: text,
                                updated: Instant::now(),
                            },
                        );
                    }
                }
            }
            let mut items = self.progress.lock().await;
            let stale: Vec<_> = items
                .iter()
                .filter(|(key, p)| !active.contains(*key) && p.updated.elapsed().as_secs() > 12)
                .map(|(k, _)| k.clone())
                .collect();
            for key in stale {
                if let Some(p) = items.remove(&key)
                    && p.generation == f.generation
                {
                    let _ = self
                        .patch(state, &c, &p.message, "本次处理已结束，请查看会话结果。")
                        .await;
                }
            }
        }
    }
}
