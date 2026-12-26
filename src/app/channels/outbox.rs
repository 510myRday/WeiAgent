use super::*;
pub(super) async fn outbox_loop(state: AppState, id: Uuid, client: &Transport) {
    loop {
        let Ok(channel) = state.store.get_channel(id).await else {
            return;
        };
        if channel.enabled
            && channel.bound()
            && channel.status != "expired"
            && channel.status != "session_paused"
            && channel.status != "session_stale"
            && let Err(error) = deliver(&state, id, client).await
        {
            tracing::warn!(channel_id=%id,%error,"channel delivery deferred");
            tokio::time::sleep(Duration::from_secs(10)).await;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}
async fn deliver(state: &AppState, id: Uuid, client: &Transport) -> AppResult<()> {
    state.store.capture_channel_replies(id).await?;
    let current = state.store.get_channel(id).await?;
    let mut scopes = state.store.channel_subscription_ids(id).await?;
    if let Some(f) = &current.feishu {
        scopes.clear();
        if f.options.approvals {
            for i in state.store.pending_channel_inputs(id).await? {
                if i.run_id.is_some()
                    && let Some(cid) = i.conversation_id
                    && !scopes.contains(&cid)
                {
                    scopes.push(cid);
                }
            }
        }
    }
    for conversation in scopes {
        for approval in commands::pending_approvals(state, conversation).await? {
            let title = state.store.get_conversation(conversation).await?.title;
            let mut notice = format!(
                "🔐 需要你的审批\n💬 {title}\n\n【执行内容】\n{}\n\n工作目录：{}\n说明：{}\n\n【请选择】\n批准 → 「/approve」「/批准」{}\n拒绝 → 「/reject」「/拒绝」{}",
                approval.command,
                approval.cwd.as_deref().unwrap_or("默认目录"),
                approval.justification.as_deref().unwrap_or("执行工具操作"),
                approval.approval_id,
                approval.approval_id,
            );
            if current.feishu.is_none() {
                notice.push_str(&format!(
                    "\n\n若已切换会话，请先发送：\n「/switch」「/切换」{conversation}"
                ));
            }
            if !current.destination().is_empty() {
                state
                    .store
                    .queue_channel_text(
                        id,
                        if current.feishu.is_some() {
                            format!("approval:{conversation}:{}", approval.approval_id)
                        } else {
                            format!("approval:{}", approval.approval_id)
                        },
                        notice,
                        current.destination().to_owned(),
                    )
                    .await?;
            }
        }
    }
    let active = state
        .store
        .channel_subscription_ids(id)
        .await?
        .into_iter()
        .filter(|conversation| {
            state
                .run_manager
                .active_for_conversation(*conversation)
                .is_some()
        })
        .collect();
    state.store.prune_channel_subscriptions(id, active).await?;
    for _ in 0..10 {
        let Some(delivery) = state.store.next_channel_delivery(id).await? else {
            break;
        };
        let channel = state.store.get_channel(id).await?;
        if !channel.enabled || !channel.bound() {
            break;
        }
        let result = client.send(state, &channel, &delivery).await;
        let paused = matches!(&result, Err(AppError::ChannelPaused(_)));
        let stale = result
            .as_ref()
            .err()
            .is_some_and(weixin::is_session_stale_error);
        if let Ok(sent) = &result
            && let Some(message_id) = sent.message_id.clone()
        {
            let media = delivery.media.iter().cloned().collect();
            if let Err(error) = state
                .store
                .remember_channel_message(id, message_id, delivery.text.clone(), media, "outbound")
                .await
            {
                tracing::warn!(channel_id=%id,%error,"could not cache outbound message");
            }
        }
        let failed = if paused || stale {
            // A temporary pause or stale session is not a failed delivery
            // attempt. Keep the row pending without consuming its retry budget.
            state
                .store
                .defer_channel_delivery(id, delivery.id.clone())
                .await?;
            false
        } else {
            state
                .store
                .finish_channel_delivery(id, delivery.id.clone(), result.is_ok())
                .await?
        };
        if let Err(error) = result {
            let message = match &error {
                AppError::ChannelPaused(message) => message.clone(),
                _ => error.to_string(),
            };
            let last_error = message.clone();
            state
                .store
                .update_channel(id, move |c| {
                    c.last_error = Some(last_error);
                    if paused {
                        c.status = "session_paused".into();
                        c.session_paused_until = Some(next_session_pause());
                    } else if stale {
                        c.status = "session_stale".into();
                    }
                    Ok(())
                })
                .await?;
            if paused || stale {
                return Err(error);
            }
            if failed && let Some(media) = &delivery.media {
                let name = std::path::Path::new(&media.path)
                    .file_name()
                    .and_then(|value| value.to_str())
                    .unwrap_or("附件");
                state
                    .store
                    .queue_channel_text(
                        id,
                        format!("media-failed:{}", delivery.id),
                        format!(
                            "⚠️ 附件发送失败：{name}\n原因：{message}\n可以稍后重试，或到网页端下载。"
                        ),
                        delivery.context_token.clone(),
                    )
                    .await?;
            }
            return Err(error);
        }
    }
    Ok(())
}
