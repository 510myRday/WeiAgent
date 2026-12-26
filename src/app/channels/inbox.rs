use super::*;
pub(super) async fn inbox_loop(state: AppState, id: Uuid) {
    loop {
        let Ok(channel) = state.store.get_channel(id).await else {
            return;
        };
        if channel.enabled
            && channel.bound()
            && let Err(error) = process_inbox(&state, id).await
        {
            tracing::warn!(channel_id=%id,%error,"channel inbox processing failed");
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

fn is_control_command(text: &str) -> bool {
    commands::split_command(text)
        .is_some_and(|(command, args)| !commands::is_request_command(command, args))
}

/// Only ordinary user messages can be promoted from the queue into guidance.
/// Control commands and nested guidance requests keep their own semantics.
fn is_plain_queued_message(input: &ChannelInput) -> bool {
    if input.unsupported || (input.text.trim().is_empty() && input.attachments.is_empty()) {
        return false;
    }
    input.text.trim().is_empty()
        || (commands::guidance_command(&input.text).is_none() && !is_control_command(&input.text))
}

pub(in crate::app) fn queued_selection(args: &str) -> Option<usize> {
    let value = args.trim();
    let value = value
        .strip_prefix('#')
        .or_else(|| value.strip_prefix('＃'))?;
    if value.is_empty() || !value.chars().all(|character| character.is_ascii_digit()) {
        return None;
    }
    value.parse::<usize>().ok().filter(|index| *index > 0)
}

pub(in crate::app) fn queue_preview(input: &ChannelInput) -> String {
    let compact = input.text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut preview: String = compact.chars().take(80).collect();
    if compact.chars().count() > 80 {
        preview.push('…');
    }
    match (preview.is_empty(), input.attachments.len()) {
        (true, 0) => "[空消息]".into(),
        (true, count) => format!("[{count} 个附件]"),
        (false, 0) => preview,
        (false, count) => format!("{preview}（另含 {count} 个附件）"),
    }
}

pub(in crate::app) async fn selectable_queued_inputs(
    state: &AppState,
    channel: &Channel,
    exclude_key: Option<&str>,
) -> AppResult<Vec<ChannelInput>> {
    Ok(state
        .store
        .queued_channel_inputs(channel.id)
        .await?
        .into_iter()
        .filter(|input| {
            input.run_id.is_none()
                && input.conversation_id == Some(channel.conversation_id)
                && exclude_key.is_none_or(|key| input.key != key)
                && is_plain_queued_message(input)
        })
        .collect())
}

/// Reuse the exact same guidance path for slash commands and web queue button
/// actions. The target conversation comes from the queued item because the
/// user may have switched sessions after sending it.
pub(in crate::app) async fn guide_queued_input(
    state: &AppState,
    channel: &Channel,
    input: &ChannelInput,
) -> AppResult<String> {
    if channel.feishu.as_ref().is_some_and(|f| {
        f.recipient(&input.context_token).is_none()
            || input.context_token.starts_with("member:chat:")
    }) {
        return Err(AppError::BadRequest("此消息无权引导执行中的任务".into()));
    }
    let conversation_id = input.conversation_id.unwrap_or(channel.conversation_id);
    let run = state
        .run_manager
        .active_for_conversation(conversation_id)
        .ok_or_else(|| AppError::Conflict("当前没有正在执行的任务".into()))?;
    let mut target = channel.clone();
    target.conversation_id = conversation_id;
    target.target = state
        .store
        .channel_conversation_target(conversation_id)
        .await?
        .ok_or(AppError::NotFound)?;
    commands::guide(
        state,
        &target,
        run.id,
        &input.text,
        &input.attachments,
        input.quote.as_ref(),
    )
    .await
}

/// Claim and guide one queued channel input through the same transaction used
/// by both slash commands and the web queue button. A successful guidance is
/// removed from the queue; a run ending concurrently puts it back so it can
/// still execute normally instead of being lost.
pub(in crate::app) async fn claim_and_guide_queued_input(
    state: &AppState,
    channel: &Channel,
    key: String,
) -> AppResult<Option<ChannelInput>> {
    let Some(input) = state
        .store
        .claim_pending_channel_input(channel.id, key)
        .await?
    else {
        return Ok(None);
    };
    state
        .store
        .resolve_channel_input(channel.id, input.clone(), "processing")
        .await?;
    match guide_queued_input(state, channel, &input).await {
        Ok(_) => {
            state
                .store
                .resolve_channel_input(channel.id, input.clone(), "done")
                .await?;
            Ok(Some(input))
        }
        Err(error) => {
            state
                .store
                .resolve_channel_input(channel.id, input, "pending")
                .await?;
            Err(error)
        }
    }
}

async fn acknowledge_queued_input(
    state: &AppState,
    id: Uuid,
    input: &mut ChannelInput,
) -> AppResult<()> {
    if !input.queued_notice_sent {
        state
            .store
            .queue_channel_text(
                id,
                format!("queued:{}", input.key),
                "📥 消息已排队，当前任务结束后处理。\n查看队列：「/queue」「/排队」\n引导当前任务：「/guide」「/引导」 内容\n将排队消息转为引导：「/guide」「/引导」（最早一条）或「/guide」「/引导」 #N\n移除排队消息：「/remove」「/删除」 #N".into(),
                input.context_token.clone(),
            )
            .await?;
        input.queued_notice_sent = true;
    }
    // `process_inbox` claims the snapshot row before inspecting the active run.
    // Always release that claim, including when the acknowledgement was already
    // sent on an earlier poll. Leaving it claimed hides the message from both
    // the worker and atomically claimed queue actions.
    state
        .store
        .resolve_channel_input(id, input.clone(), "pending")
        .await?;
    Ok(())
}

pub(in crate::app) async fn process_inbox(state: &AppState, id: Uuid) -> AppResult<()> {
    state
        .store
        .reclaim_stale_channel_inputs(id, CHANNEL_CLAIM_LEASE_SECS)
        .await?;
    for mut input in state.store.pending_channel_inputs(id).await? {
        let channel = state.store.get_channel(id).await?;
        if let Some(run_id) = input.run_id {
            match state.run_manager.get(run_id) {
                Ok(run) if !run.status.is_terminal() => continue,
                Ok(run) if run.status == crate::domain::AgentRunStatus::Completed => {
                    if channel.feishu.is_some() {
                        if state
                            .store
                            .active_group_dispatches()
                            .await?
                            .iter()
                            .any(|d| d.conversation_id == run.conversation_id)
                        {
                            continue;
                        }
                        if let Some(user) = run.user_message_id {
                            let related = state
                                .run_manager
                                .subscribe(run_id, 0)?
                                .replay
                                .iter()
                                .filter_map(|item| match &item.event {
                                    crate::app::agent_executor::AgentRunEvent::User(m) => {
                                        Some(m.id.to_string())
                                    }
                                    _ => None,
                                })
                                .collect();
                            state
                                .store
                                .capture_feishu_turn(&channel, &input, user, related)
                                .await?;
                        }
                    } else {
                        state.store.capture_channel_replies(id).await?;
                    }
                    state
                        .store
                        .finalize_channel_reply_quote(
                            id,
                            input.conversation_id.unwrap_or(channel.conversation_id),
                        )
                        .await?;
                }
                _ => {
                    state
                        .store
                        .clear_channel_reply_quote(
                            id,
                            input.conversation_id.unwrap_or(channel.conversation_id),
                        )
                        .await?;
                    state
                        .store
                        .queue_channel_text(
                            id,
                            format!("run-error:{run_id}"),
                            "本次任务已停止或处理失败，请在网页端查看会话详情。".into(),
                            input.context_token.clone(),
                        )
                        .await?;
                }
            }
            state.store.resolve_channel_input(id, input, "done").await?;
            continue;
        }
        if !channel.enabled || !channel.bound() {
            break;
        }
        if input.run_id.is_none() {
            // The inbox query is a snapshot. A web queue action may have
            // cancelled or guided this row after it was read, so claim it
            // atomically before acting on the stale payload.
            let Some(claimed) = state
                .store
                .claim_pending_channel_input(id, input.key.clone())
                .await?
            else {
                continue;
            };
            input = claimed;
        }
        if state
            .store
            .channel_conversation_target(channel.conversation_id)
            .await?
            != Some(channel.target)
        {
            state
                .store
                .resolve_channel_input(id, input.clone(), "processing")
                .await?;
            state
                .store
                .queue_channel_text(
                    id,
                    format!("input:{}", input.key),
                    "绑定的 WeiAgent 智能体、群聊或会话已失效，请在设置 → 渠道管理中重新选择。"
                        .into(),
                    input.context_token.clone(),
                )
                .await?;
            state.store.resolve_channel_input(id, input, "done").await?;
            continue;
        }
        if channel
            .feishu
            .as_ref()
            .is_some_and(|f| f.recipient(&input.context_token).is_none())
        {
            state.store.resolve_channel_input(id, input, "done").await?;
            continue;
        }
        if let Some(reply) = feishu::denied(&channel, &input) {
            state
                .store
                .queue_channel_text(
                    id,
                    format!("restricted:{}", input.key),
                    reply.into(),
                    input.context_token.clone(),
                )
                .await?;
            state.store.resolve_channel_input(id, input, "done").await?;
            continue;
        }
        let guidance = commands::guidance_command(&input.text).map(|(_, args)| args.to_string());
        let is_control = guidance.is_none() && is_control_command(&input.text);
        if guidance.is_some() {
            // Guidance always targets the currently bound conversation. If no
            // task is running it degrades to an ordinary message.
            input.conversation_id = Some(channel.conversation_id);
            state
                .store
                .resolve_channel_input(id, input.clone(), "pending")
                .await?;
        }
        if input.conversation_id.is_none() {
            input.conversation_id = Some(channel.conversation_id);
            state
                .store
                .resolve_channel_input(id, input.clone(), "pending")
                .await?;
        }
        let mut target = channel.clone();
        if !is_control || (channel.feishu.is_some() && input.context_token != channel.destination())
        {
            target.conversation_id = input.conversation_id.unwrap();
            // Already queued messages keep their original scope after a rebind.
            if target.conversation_id != channel.conversation_id {
                let Some(owner) = state
                    .store
                    .channel_conversation_target(target.conversation_id)
                    .await?
                else {
                    state
                        .store
                        .queue_channel_text(
                            id,
                            format!("input:{}", input.key),
                            "原会话已删除，请重新发送消息。".into(),
                            input.context_token.clone(),
                        )
                        .await?;
                    state.store.resolve_channel_input(id, input, "done").await?;
                    continue;
                };
                target.target = owner;
            }
        }
        // A private approval can address an active group/topic run without
        // switching the private conversation to that group's history.
        if channel.feishu.is_some()
            && input.context_token == channel.destination()
            && let Some((cmd, approval)) = commands::split_command(&input.text)
            && matches!(
                commands::canonical_command(cmd),
                Some("/approve" | "/reject")
            )
        {
            for pending in state.store.pending_channel_inputs(id).await? {
                if pending.run_id.is_some()
                    && let Some(cid) = pending.conversation_id
                    && commands::pending_approvals(state, cid)
                        .await?
                        .iter()
                        .any(|item| item.approval_id == approval)
                {
                    target.conversation_id = cid;
                    break;
                }
            }
        }
        if let Some(args) = guidance {
            let selection = input
                .attachments
                .is_empty()
                .then(|| queued_selection(&args))
                .flatten();
            let has_guidance_content =
                selection.is_none() && (!args.trim().is_empty() || !input.attachments.is_empty());
            let active_run = state
                .run_manager
                .active_for_conversation(target.conversation_id);
            if !has_guidance_content {
                // `/引导` (or `/引导 #N`) promotes a queued ordinary message
                // into guidance for the active task. The promoted item is
                // marked done so it cannot also run later as a new turn.
                state
                    .store
                    .resolve_channel_input(id, input.clone(), "processing")
                    .await?;
                let reply = if active_run.is_some() {
                    let candidates =
                        selectable_queued_inputs(state, &target, Some(&input.key)).await?;
                    let selected = match selection {
                        Some(index) => match candidates.get(index - 1).cloned() {
                            Some(queued) => Some(queued),
                            None => {
                                state
                                    .store
                                    .queue_channel_text(
                                        id,
                                        format!("guide-queue:{}", input.key),
                                        format!(
                                            "排队列表中没有第 {index} 条消息。\n发送「/queue」「/排队」查看当前排队列表。"
                                        ),
                                        input.context_token.clone(),
                                    )
                                    .await?;
                                state.store.resolve_channel_input(id, input, "done").await?;
                                continue;
                            }
                        },
                        None => candidates.into_iter().next(),
                    };
                    if let Some(queued) = selected {
                        match claim_and_guide_queued_input(state, &target, queued.key.clone()).await
                        {
                            Ok(Some(queued)) => {
                                let preview = queue_preview(&queued);
                                format!("✅ 已引导排队消息：{preview}\n当前任务会参考这条内容。")
                            }
                            Err(AppError::Conflict(_)) => format!(
                                "⚠️ 当前任务刚刚结束，排队消息仍会按顺序继续处理：{}",
                                queue_preview(&queued)
                            ),
                            Ok(None) => {
                                "这条排队消息已经被处理或移除，请发送「/queue」「/排队」查看最新队列。".into()
                            }
                            Err(error) => {
                                let message = match error {
                                    AppError::BadRequest(message)
                                    | AppError::Conflict(message)
                                    | AppError::ChannelPaused(message) => message,
                                    _ => "引导排队消息失败，请稍后重试。".into(),
                                };
                                format!("⚠️ {message}")
                            }
                        }
                    } else {
                        "当前没有排队消息可引导。\n「/queue」「/排队」查看队列；「/guide」「/引导」#N 引导指定消息；「/guide」「/引导」内容 直接引导当前任务。".into()
                    }
                } else {
                    "当前没有正在执行的任务，无法引导。\n发送「/guide」「/引导」内容 会作为普通消息发送。".into()
                };
                state
                    .store
                    .queue_channel_text(
                        id,
                        format!("guide-queue:{}", input.key),
                        reply,
                        input.context_token.clone(),
                    )
                    .await?;
                state.store.resolve_channel_input(id, input, "done").await?;
                continue;
            }
            if let Some(run) = active_run {
                state
                    .store
                    .resolve_channel_input(id, input.clone(), "processing")
                    .await?;
                match commands::guide(
                    state,
                    &target,
                    run.id,
                    &args,
                    &input.attachments,
                    input.quote.as_ref(),
                )
                .await
                {
                    Ok(reply) => {
                        state
                            .store
                            .queue_channel_text(
                                id,
                                format!("guide:{}", input.key),
                                reply,
                                input.context_token.clone(),
                            )
                            .await?;
                        state.store.resolve_channel_input(id, input, "done").await?;
                        continue;
                    }
                    Err(AppError::Conflict(_)) => {
                        // The run may have finished between the lookup and
                        // guidance delivery. Fall back to the normal queue.
                        input.text = args;
                        state
                            .store
                            .resolve_channel_input(id, input.clone(), "pending")
                            .await?;
                    }
                    Err(error) => {
                        let message = match error {
                            AppError::BadRequest(message)
                            | AppError::Conflict(message)
                            | AppError::ChannelPaused(message) => message,
                            _ => "引导当前任务失败，请稍后重试。".into(),
                        };
                        state
                            .store
                            .queue_channel_text(
                                id,
                                format!("guide-error:{}", input.key),
                                message,
                                input.context_token.clone(),
                            )
                            .await?;
                        state.store.resolve_channel_input(id, input, "done").await?;
                        continue;
                    }
                }
            } else {
                input.text = args;
                state
                    .store
                    .resolve_channel_input(id, input.clone(), "pending")
                    .await?;
            }
        }
        if !is_control
            && state
                .run_manager
                .active_for_conversation(target.conversation_id)
                .is_some()
        {
            acknowledge_queued_input(state, id, &mut input).await?;
            continue;
        }
        // Delegated members can still append reports after the coordinator run
        // completes. Wait for them before arming a new quote, otherwise an old
        // report could be attributed to the new incoming message.
        if !is_control
            && state
                .store
                .active_group_dispatches()
                .await?
                .iter()
                .any(|dispatch| dispatch.conversation_id == target.conversation_id)
        {
            acknowledge_queued_input(state, id, &mut input).await?;
            continue;
        }
        let result = if input.unsupported {
            Err(AppError::BadRequest(
                "这条消息包含暂不支持的内容类型，请转换为文本或文件后重发。".into(),
            ))
        } else if input.text.chars().count() > 100_000 {
            Err(AppError::BadRequest("消息过长，请拆分后发送".into()))
        } else if is_control {
            state
                .store
                .resolve_channel_input(id, input.clone(), "processing")
                .await?;
            commands::control_with_context(state, &target, &input.text, &input.context_token).await
        } else if let Some(f) = channel
            .feishu
            .as_ref()
            .filter(|_| input.context_token.starts_with("member:chat:"))
        {
            state
                .store
                .resolve_channel_input(id, input.clone(), "processing")
                .await?;
            match crate::app::handlers::conversations::start_text_chat(
                state.clone(),
                target.conversation_id,
                input.text.clone(),
                f.options.cards && f.options.progress,
            )
            .await
            {
                Ok(run) => {
                    input.run_id = Some(run.id);
                    state
                        .store
                        .resolve_channel_input(id, input, "running")
                        .await?;
                    continue;
                }
                Err(AppError::Conflict(_)) => {
                    acknowledge_queued_input(state, id, &mut input).await?;
                    continue;
                }
                Err(error) => Err(error),
            }
        } else {
            match commands::request(
                state,
                &target,
                &input.text,
                &input.attachments,
                input.quote.as_ref(),
            )
            .await
            {
                Ok(request) => {
                    state
                        .store
                        .arm_channel_reply_quote(
                            id,
                            target.conversation_id,
                            input.reply_to_id.clone(),
                            input.context_token.clone(),
                        )
                        .await?;
                    match start_message_run(state.clone(), target.conversation_id, request).await {
                        Ok(run) => {
                            input.run_id = Some(run.id);
                            state
                                .store
                                .resolve_channel_input(id, input.clone(), "running")
                                .await?;
                            continue;
                        }
                        Err(AppError::Conflict(_))
                            if state
                                .run_manager
                                .active_for_conversation(target.conversation_id)
                                .is_some() =>
                        {
                            state
                                .store
                                .clear_channel_reply_quote(id, target.conversation_id)
                                .await?;
                            state
                                .store
                                .resolve_channel_input(id, input.clone(), "pending")
                                .await?;
                            continue;
                        }
                        Err(error) => {
                            state
                                .store
                                .clear_channel_reply_quote(id, target.conversation_id)
                                .await?;
                            Err(error)
                        }
                    }
                }
                Err(error) => Err(error),
            }
        };
        let reply = match result {
            Ok(reply) => reply,
            Err(error) => Some(match error {
                AppError::BadRequest(message)
                | AppError::Conflict(message)
                | AppError::ChannelPaused(message) => message,
                AppError::NotFound => "WeiAgent 会话或智能体不存在，请检查绑定后重试。".into(),
                _ => "本条消息处理失败，请在网页端查看会话详情后重试。".into(),
            }),
        };
        if let Some(reply) = reply {
            state
                .store
                .queue_channel_text(
                    id,
                    format!("input:{}", input.key),
                    reply,
                    input.context_token.clone(),
                )
                .await?;
        }
        state.store.resolve_channel_input(id, input, "done").await?;
    }
    Ok(())
}
