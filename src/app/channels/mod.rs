pub(super) mod commands;
pub(super) mod typing;
pub(crate) mod weixin;

use super::{AppState, handlers::conversations::start_message_run};
use crate::{
    domain::channels::Channel,
    error::{AppError, AppResult},
};
use chrono::Utc;
use serde_json::Value;
use std::{collections::HashSet, time::Duration};
use tokio::task::{JoinHandle, JoinSet};
use uuid::Uuid;

pub fn start(state: AppState) -> JoinHandle<()> {
    tokio::spawn(async move {
        if let Err(error) = state.store.recover_channel_inputs().await {
            tracing::error!(%error,"could not recover channel inbox");
            return;
        }
        let mut workers = JoinSet::new();
        let mut active = HashSet::new();
        loop {
            match state.store.list_channels().await {
                Ok(channels) => {
                    for channel in channels {
                        if active.insert(channel.id) {
                            let state = state.clone();
                            workers.spawn(async move {
                                let id = channel.id;
                                run(state, id).await;
                                id
                            });
                        }
                    }
                }
                Err(error) => tracing::warn!(%error,"could not load channels"),
            }
            tokio::select! {
                Some(result)=workers.join_next(),if !workers.is_empty()=>{match result {Ok(id)=>{active.remove(&id);},Err(error)=>{tracing::error!(%error,"channel worker stopped");active.clear();workers.abort_all();while workers.join_next().await.is_some(){}}}},
                _=tokio::time::sleep(Duration::from_secs(1))=>{},
            }
        }
    })
}

async fn run(state: AppState, id: Uuid) {
    let client = match weixin::client() {
        Ok(c) => c,
        Err(error) => {
            tracing::error!(%error,"could not initialize WeChat transport");
            return;
        }
    };
    tokio::join!(
        poll_loop(state.clone(), id, client.clone()),
        inbox_loop(state.clone(), id),
        typing::run(state.clone(), id, client.clone()),
        outbox_loop(state, id, client)
    );
}

async fn poll_loop(state: AppState, id: Uuid, client: reqwest::Client) {
    let mut failures = 0u32;
    loop {
        let Ok(channel) = state.store.get_channel(id).await else {
            return;
        };
        if !channel.enabled || channel.status == "expired" {
            tokio::time::sleep(Duration::from_secs(1)).await;
            continue;
        }
        let result = if let Some(login) = channel
            .login
            .as_ref()
            .filter(|l| l.status != "connected" && l.status != "expired")
        {
            if login.expires_at <= Utc::now() {
                let login_id = login.id;
                state
                    .store
                    .update_channel(id, move |c| {
                        if let Some(l) = &mut c.login
                            && l.id == login_id
                        {
                            l.status = "expired".into();
                            c.status = "disconnected".into();
                        }
                        Ok(())
                    })
                    .await
                    .map(|_| ())
            } else {
                poll_login(&state, &client, &channel).await
            }
        } else if !channel.token.is_empty() {
            match weixin::updates(&client, &channel).await {
                Ok(value) => {
                    let latest = state.store.get_channel(id).await;
                    if let Ok(latest) = latest
                        && latest.token == channel.token
                        && latest.enabled
                    {
                        let inputs = value["msgs"]
                            .as_array()
                            .map(|messages| {
                                messages
                                    .iter()
                                    .filter_map(|m| weixin::parse_input(m, &channel.owner_id))
                                    .collect()
                            })
                            .unwrap_or_default();
                        state
                            .store
                            .receive_channel_inputs(
                                id,
                                channel.token.clone(),
                                value["get_updates_buf"]
                                    .as_str()
                                    .unwrap_or_default()
                                    .to_string(),
                                inputs,
                            )
                            .await
                    } else {
                        Ok(())
                    }
                }
                Err(error) => Err(error),
            }
        } else {
            Ok(())
        };
        match result {
            Ok(()) => failures = 0,
            Err(error) => {
                failures = failures.saturating_add(1);
                let expired = matches!(error, AppError::Conflict(_));
                let message = error.to_string();
                let token = channel.token.clone();
                let login_id = channel.login.as_ref().map(|l| l.id);
                let _ = state
                    .store
                    .update_channel(id, move |c| {
                        if c.token == token && c.login.as_ref().map(|l| l.id) == login_id {
                            c.last_error = Some(message);
                            c.status = if expired { "expired" } else { "error" }.into();
                        }
                        Ok(())
                    })
                    .await;
            }
        }
        tokio::time::sleep(Duration::from_secs(if failures == 0 {
            1
        } else {
            (1u64 << failures.min(5)).min(30)
        }))
        .await;
    }
}

async fn poll_login(state: &AppState, client: &reqwest::Client, c: &Channel) -> AppResult<()> {
    let login = c.login.as_ref().ok_or(AppError::NotFound)?;
    let value =
        weixin::login_status(client, &login.base_url, &login.qrcode, login.pin.as_deref()).await?;
    let status = value["status"].as_str().unwrap_or("wait").to_string();
    let redirect = if status == "scaned_but_redirect" {
        Some(weixin::trusted_base_url(&format!(
            "https://{}",
            value["redirect_host"].as_str().unwrap_or_default()
        ))?)
    } else {
        None
    };
    if status == "confirmed" {
        let token = required(&value, "bot_token")?;
        let owner = required(&value, "ilink_user_id")?;
        let bot = required(&value, "ilink_bot_id")?;
        if state
            .store
            .list_channels()
            .await?
            .iter()
            .any(|other| other.id != c.id && other.bot_id == bot)
        {
            return Err(AppError::Conflict(
                "该微信机器人已绑定其他渠道，请先断开原渠道".into(),
            ));
        }
        let base = weixin::trusted_base_url(value["baseurl"].as_str().unwrap_or(&weixin_base()))?;
        let login_id = login.id;
        state
            .store
            .confirm_channel_login(c.id, login_id, token, owner, bot, base)
            .await?;
    } else {
        let login_id = login.id;
        let submitted_pin = login.pin.clone();
        state
            .store
            .update_channel(c.id, move |c| {
                if let Some(l) = &mut c.login
                    && l.id == login_id
                {
                    l.status = match status.as_str() {
                        "expired" | "verify_code_blocked" | "binded_redirect" => "expired",
                        _ => &status,
                    }
                    .into();
                    if status.contains("need_verifycode") && submitted_pin.is_some() {
                        l.status = "need_verifycode_retry".into();
                    }
                    if status == "scaned"
                        || status.contains("need_verifycode")
                            && submitted_pin.is_some()
                            && l.pin == submitted_pin
                    {
                        l.pin = None;
                    }
                    if let Some(base) = redirect {
                        l.base_url = base;
                    }
                    c.status = if l.status == "expired" {
                        "disconnected"
                    } else {
                        "connecting"
                    }
                    .into();
                    c.last_error = None;
                }
                Ok(())
            })
            .await?;
    }
    Ok(())
}
fn weixin_base() -> String {
    crate::domain::channels::default_base_url()
}
fn required(value: &Value, key: &str) -> AppResult<String> {
    value[key]
        .as_str()
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .ok_or_else(|| AppError::Process("微信登录响应不完整，请重新扫码".into()))
}

async fn inbox_loop(state: AppState, id: Uuid) {
    loop {
        let Ok(channel) = state.store.get_channel(id).await else {
            return;
        };
        if channel.enabled
            && !channel.token.is_empty()
            && let Err(error) = process_inbox(&state, id).await
        {
            tracing::warn!(channel_id=%id,%error,"channel inbox processing failed");
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

pub(super) async fn process_inbox(state: &AppState, id: Uuid) -> AppResult<()> {
    for mut input in state.store.pending_channel_inputs(id).await? {
        let channel = state.store.get_channel(id).await?;
        if let Some(run_id) = input.run_id {
            match state.run_manager.get(run_id) {
                Ok(run) if !run.status.is_terminal() => continue,
                Ok(run) if run.status == crate::domain::AgentRunStatus::Completed => {}
                _ => {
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
        if !channel.enabled || channel.token.is_empty() {
            break;
        }
        if state
            .store
            .group_for_conversation(channel.conversation_id)
            .await?
            .is_none_or(|g| g.id != channel.group_id)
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
                    "绑定的群聊或会话已删除，请在设置 → 渠道管理中重新选择。".into(),
                    input.context_token.clone(),
                )
                .await?;
            state.store.resolve_channel_input(id, input, "done").await?;
            continue;
        }
        let is_control = commands::split_command(&input.text)
            .is_some_and(|(c, _)| !matches!(c, "/plan" | "/规划" | "/skill" | "/mcp" | "/tool"));
        if input.conversation_id.is_none() {
            input.conversation_id = Some(channel.conversation_id);
            state
                .store
                .resolve_channel_input(id, input.clone(), "pending")
                .await?;
        }
        let mut target = channel.clone();
        if !is_control {
            target.conversation_id = input.conversation_id.unwrap();
            if let Some(group) = state
                .store
                .group_for_conversation(target.conversation_id)
                .await?
            {
                target.group_id = group.id;
            }
        }
        if !is_control
            && state
                .run_manager
                .active_for_conversation(target.conversation_id)
                .is_some()
        {
            continue;
        }
        state
            .store
            .resolve_channel_input(id, input.clone(), "processing")
            .await?;
        let result = if input.unsupported {
            Err(AppError::BadRequest("此渠道支持文本和微信已转文字的语音消息；请将其他内容转换为文本，或在网页端发送附件。".into()))
        } else if input.text.chars().count() > 100_000 {
            Err(AppError::BadRequest("消息过长，请拆分后发送".into()))
        } else if is_control {
            commands::control(state, &target, &input.text).await
        } else {
            match commands::request(state, &target, &input.text).await {
                Ok(request) => {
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
                                .resolve_channel_input(id, input.clone(), "pending")
                                .await?;
                            continue;
                        }
                        Err(error) => Err(error),
                    }
                }
                Err(error) => Err(error),
            }
        };
        let reply = match result {
            Ok(reply) => reply,
            Err(error) => Some(match error {
                AppError::BadRequest(message) | AppError::Conflict(message) => message,
                AppError::NotFound => "会话或成员不存在，请检查绑定后重试。".into(),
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

async fn outbox_loop(state: AppState, id: Uuid, client: reqwest::Client) {
    loop {
        let Ok(channel) = state.store.get_channel(id).await else {
            return;
        };
        if channel.enabled
            && !channel.token.is_empty()
            && channel.status != "expired"
            && let Err(error) = deliver(&state, id, &client).await
        {
            tracing::warn!(channel_id=%id,%error,"channel delivery deferred");
            tokio::time::sleep(Duration::from_secs(10)).await;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}
async fn deliver(state: &AppState, id: Uuid, client: &reqwest::Client) -> AppResult<()> {
    state.store.capture_channel_replies(id).await?;
    let current = state.store.get_channel(id).await?;
    if current.context_token.is_empty() {
        return Ok(());
    }
    for conversation in state.store.channel_subscription_ids(id).await? {
        for approval in commands::pending_approvals(state, conversation).await? {
            let title = state.store.get_conversation(conversation).await?.title;
            let notice = format!(
                "🔐 需要你的审批\n💬 {title}\n\n【执行内容】\n{}\n\n工作目录：{}\n说明：{}\n\n【请选择】\n批准 → /approve {}\n拒绝 → /reject {}\n\n若已切换会话，请先发送：\n/switch {}",
                approval.command,
                approval.cwd.as_deref().unwrap_or("默认目录"),
                approval.justification.as_deref().unwrap_or("执行工具操作"),
                approval.approval_id,
                approval.approval_id,
                conversation
            );
            state
                .store
                .queue_channel_text(
                    id,
                    format!("approval:{}", approval.approval_id),
                    notice,
                    current.context_token.clone(),
                )
                .await?;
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
        if !channel.enabled || channel.token.is_empty() {
            break;
        }
        let result = weixin::send(client, &channel, &delivery).await;
        state
            .store
            .finish_channel_delivery(id, delivery.id, result.is_ok())
            .await?;
        if let Err(error) = result {
            let message = error.to_string();
            state
                .store
                .update_channel(id, move |c| {
                    c.last_error = Some(message);
                    Ok(())
                })
                .await?;
            return Err(error);
        }
    }
    Ok(())
}
