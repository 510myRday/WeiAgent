pub(super) mod commands;
pub(crate) mod media;
pub(super) mod typing;
pub(crate) mod weixin;

use super::{AppState, handlers::conversations::start_message_run};
use crate::{
    domain::channels::{Channel, ChannelInput},
    error::{AppError, AppResult},
};
use chrono::Utc;
use serde_json::Value;
use std::{collections::HashSet, time::Duration};
use tokio::task::{JoinHandle, JoinSet};
use uuid::Uuid;

const SESSION_PAUSE: chrono::Duration = chrono::Duration::hours(1);
/// `claimed` is only an atomic hand-off between queue reads and the next state
/// transition. If a worker dies or a request is cancelled in that gap, return
/// the row to pending instead of hiding it from the inbox worker forever.
const CHANNEL_CLAIM_LEASE_SECS: i64 = 30;

fn session_pause_remaining(channel: &Channel) -> Option<Duration> {
    channel
        .session_paused_until?
        .signed_duration_since(Utc::now())
        .to_std()
        .ok()
        .filter(|remaining| !remaining.is_zero())
}

fn next_session_pause() -> chrono::DateTime<Utc> {
    Utc::now() + SESSION_PAUSE
}

/// Best-effort lifecycle cleanup before the channel worker is aborted.
pub async fn notify_shutdown(state: &AppState) {
    let Ok(channels) = state.store.list_channels().await else {
        return;
    };
    let Ok(client) = weixin::client() else {
        return;
    };
    let stops = channels.into_iter().filter_map(|channel| {
        (channel.enabled && !channel.token.is_empty() && !channel.base_url.is_empty()).then(|| {
            let client = client.clone();
            async move {
                if let Err(error) =
                    tokio::time::timeout(Duration::from_secs(5), weixin::notify_stop(&client, &channel))
                        .await
                        .map_err(|_| AppError::Process("notifyStop timed out".into()))
                        .and_then(|result| result)
                {
                    tracing::warn!(channel_id=%channel.id,%error,"WeChat notifyStop failed during shutdown");
                }
            }
        })
    });
    futures_util::future::join_all(stops).await;
}

async fn stop_announced(client: &reqwest::Client, id: Uuid, announced: &mut Option<Channel>) {
    if let Some(previous) = announced.take()
        && let Err(error) = weixin::notify_stop(client, &previous).await
    {
        tracing::warn!(channel_id=%id,%error,"WeChat notifyStop failed");
    }
}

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
        outbox_loop(state.clone(), id, client.clone())
    );
}

async fn poll_loop(state: AppState, id: Uuid, client: reqwest::Client) {
    let mut failures = 0u32;
    let mut long_poll_ms = 35_000u64;
    let mut announced: Option<Channel> = None;
    loop {
        let Ok(channel) = state.store.get_channel(id).await else {
            stop_announced(&client, id, &mut announced).await;
            return;
        };
        let should_announce = announced.as_ref().is_none_or(|previous| {
            previous.token != channel.token
                || previous.base_url != channel.base_url
                || previous.owner_id != channel.owner_id
        });
        if !channel.enabled {
            stop_announced(&client, id, &mut announced).await;
            tokio::time::sleep(Duration::from_secs(1)).await;
            continue;
        }
        if channel.status == "expired" {
            // Older builds mapped the temporary `-14` session pause to this
            // terminal status. Recover credentials instead of requiring a rescan.
            stop_announced(&client, id, &mut announced).await;
            let _ = state
                .store
                .update_channel(id, move |c| {
                    c.status = if c.token.is_empty() {
                        "disconnected".into()
                    } else {
                        "connected".into()
                    };
                    c.session_paused_until = None;
                    c.last_error = None;
                    Ok(())
                })
                .await;
            continue;
        }
        if channel.status == "session_paused" {
            stop_announced(&client, id, &mut announced).await;
            if let Some(remaining) = session_pause_remaining(&channel) {
                tokio::time::sleep(remaining.min(Duration::from_secs(5))).await;
                continue;
            }
            let _ = state
                .store
                .update_channel(id, move |c| {
                    c.status = if c.token.is_empty() {
                        "disconnected".into()
                    } else {
                        "connected".into()
                    };
                    c.session_paused_until = None;
                    c.last_error = None;
                    Ok(())
                })
                .await;
            continue;
        }
        if should_announce {
            stop_announced(&client, id, &mut announced).await;
            if !channel.token.is_empty() {
                match weixin::notify_start(&client, &channel).await {
                    Ok(()) => announced = Some(channel.clone()),
                    Err(error) => {
                        tracing::warn!(channel_id=%id,%error,"WeChat notifyStart failed");
                    }
                }
            }
        }
        let mut got_messages = false;
        let result = if let Some(login) = channel
            .login
            .as_ref()
            .filter(|l| !login_terminal(&l.status))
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
            match weixin::updates(&client, &channel, long_poll_ms).await {
                Ok(value) => {
                    let latest = state.store.get_channel(id).await;
                    if let Ok(latest) = latest
                        && latest.token == channel.token
                        && latest.enabled
                    {
                        let mut inputs = Vec::new();
                        for message in value["msgs"].as_array().into_iter().flatten() {
                            let Some(parsed) = weixin::parse_input(message, &channel.owner_id)
                            else {
                                continue;
                            };
                            got_messages = true;
                            let quote_id = parsed
                                .input
                                .quote
                                .as_ref()
                                .map(|quote| quote.message_id.clone())
                                .filter(|message_id| !message_id.is_empty());
                            let cached_quote = if let Some(message_id) = quote_id {
                                state
                                    .store
                                    .channel_message_quote(id, message_id)
                                    .await
                                    .unwrap_or_else(|error| {
                                        tracing::warn!(channel_id=%id,%error,"could not load quote cache");
                                        None
                                    })
                            } else {
                                None
                            };
                            inputs.push(
                                weixin::prepare_input(
                                    &client,
                                    &state.store.terminal_workspace_dir,
                                    id,
                                    parsed,
                                    cached_quote,
                                )
                                .await,
                            );
                        }
                        let cursor = value["get_updates_buf"]
                            .as_str()
                            .or_else(|| value["sync_buf"].as_str())
                            .unwrap_or_default()
                            .to_string();
                        if let Some(timeout) = value["longpolling_timeout_ms"].as_u64()
                            && timeout > 0
                        {
                            long_poll_ms = timeout.clamp(1_000, 120_000);
                        }
                        state
                            .store
                            .receive_channel_inputs(id, channel.token.clone(), cursor, inputs)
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
            Ok(()) => {
                failures = 0;
                if !got_messages {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
            Err(error) => {
                failures = failures.saturating_add(1);
                let paused = matches!(&error, AppError::ChannelPaused(_));
                let stale = weixin::is_session_stale_error(&error);
                let message = match &error {
                    AppError::ChannelPaused(message) => message.clone(),
                    _ => error.to_string(),
                };
                let token = channel.token.clone();
                let login_id = channel.login.as_ref().map(|l| l.id);
                let _ = state
                    .store
                    .update_channel(id, move |c| {
                        if c.token == token && c.login.as_ref().map(|l| l.id) == login_id {
                            c.last_error = Some(message);
                            c.status = if paused {
                                "session_paused"
                            } else if stale {
                                "session_stale"
                            } else {
                                "error"
                            }
                            .into();
                            c.session_paused_until = paused.then(next_session_pause);
                        }
                        Ok(())
                    })
                    .await;
                if paused {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                } else {
                    tokio::time::sleep(Duration::from_secs((1u64 << failures.min(5)).min(30)))
                        .await;
                }
            }
        }
    }
}

async fn poll_login(state: &AppState, client: &reqwest::Client, c: &Channel) -> AppResult<()> {
    let login = c.login.clone().ok_or(AppError::NotFound)?;
    if login.qrcode.is_empty() && login.auth_url.is_some() {
        return poll_realname_auth(state, client, c, login).await;
    }
    let value =
        weixin::login_status(client, &login.base_url, &login.qrcode, login.pin.as_deref()).await?;
    let status = value["status"].as_str().unwrap_or("wait").to_string();
    match status.as_str() {
        "confirmed" => {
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
            let base =
                weixin::trusted_base_url(value["baseurl"].as_str().unwrap_or(&weixin_base()))?;
            let login_id = login.id;
            state
                .store
                .confirm_channel_login(c.id, login_id, token, owner, bot, base)
                .await?;
        }
        "expired" | "verify_code_blocked" => {
            refresh_login_qr(state, client, c, login, status.as_str()).await?;
        }
        "binded_redirect" => {
            let login_id = login.id;
            state
                .store
                .update_channel(c.id, move |channel| {
                    if let Some(login) = &mut channel.login
                        && login.id == login_id
                    {
                        login.status = "binded_redirect".into();
                        login.pin = None;
                        channel.last_error =
                            Some("该微信机器人已连接过此 WeiAgent，无需重复扫码。".into());
                        channel.status = if channel.token.is_empty() {
                            "disconnected".into()
                        } else {
                            "connected".into()
                        };
                    }
                    Ok(())
                })
                .await?;
        }
        "scaned_but_redirect" => {
            let redirect = value["redirect_host"]
                .as_str()
                .filter(|host| !host.is_empty())
                .map(|host| weixin::trusted_base_url(&format!("https://{host}")))
                .transpose()?;
            let login_id = login.id;
            state
                .store
                .update_channel(c.id, move |channel| {
                    if let Some(login) = &mut channel.login
                        && login.id == login_id
                    {
                        login.status = "scaned_but_redirect".into();
                        if let Some(base) = redirect {
                            login.base_url = base;
                        }
                        channel.status = "connecting".into();
                        channel.last_error = None;
                    }
                    Ok(())
                })
                .await?;
        }
        _ => {
            let login_id = login.id;
            let submitted_pin = login.pin.clone();
            let needs_pin = status.contains("need_verifycode");
            state
                .store
                .update_channel(c.id, move |channel| {
                    if let Some(login) = &mut channel.login
                        && login.id == login_id
                    {
                        if needs_pin && submitted_pin.is_some() {
                            // The status still asks for a PIN after we submitted
                            // one, so this attempt was rejected. Keep the retry
                            // state visible while accepting a new PIN.
                            login.status = "need_verifycode_retry".into();
                            login.pin = None;
                        } else {
                            login.status = status;
                            if login.status == "scaned" {
                                login.pin = None;
                            }
                        }
                        channel.status = "connecting".into();
                        channel.last_error = None;
                    }
                    Ok(())
                })
                .await?;
        }
    }
    // get_qrcode_status is normally a long poll, but gateways can answer
    // immediately; keep polling at the same ~1s cadence as the official client.
    tokio::time::sleep(Duration::from_secs(1)).await;
    Ok(())
}

fn login_terminal(status: &str) -> bool {
    matches!(
        status,
        "connected" | "expired" | "auth_rejected" | "auth_invalid" | "binded_redirect"
    )
}

async fn login_qr(
    state: &AppState,
    client: &reqwest::Client,
    login: &crate::domain::channels::ChannelLogin,
) -> AppResult<(String, String)> {
    let channels = state.store.list_channels().await?;
    let mut seen = HashSet::new();
    let tokens: Vec<String> = channels
        .iter()
        .rev()
        .filter_map(|channel| {
            let token = channel.token.trim();
            (!token.is_empty() && seen.insert(token.to_string())).then(|| token.to_string())
        })
        .take(10)
        .collect();
    weixin::qrcode(
        client,
        &weixin_base(),
        &tokens,
        login.bot_spam_ticket.as_deref(),
        login.verify_pin,
    )
    .await
}

async fn refresh_login_qr(
    state: &AppState,
    client: &reqwest::Client,
    c: &Channel,
    login: crate::domain::channels::ChannelLogin,
    reason: &str,
) -> AppResult<()> {
    let refresh_count = login.qr_refresh_count.saturating_add(1);
    if refresh_count > 3 {
        return finish_login_error(
            state,
            c,
            login.id,
            if reason == "verify_code_blocked" {
                "PIN 输入错误次数过多，连接流程已停止，请稍后再试。"
            } else {
                "二维码多次失效，连接流程已停止，请稍后再试。"
            },
        )
        .await;
    }
    if let (Some(_), Some(expires_at)) = (&login.bot_spam_ticket, login.ticket_expires_at)
        && expires_at <= Utc::now() + chrono::Duration::seconds(60)
    {
        return finish_login_error(state, c, login.id, "实名绑定凭证即将过期，请重新开始连接。")
            .await;
    }
    let login_id = login.id;
    let (qrcode, qr_content) = login_qr(state, client, &login).await?;
    let expires_at = login.ticket_expires_at.map_or_else(
        || Utc::now() + chrono::Duration::minutes(5),
        |ticket_expires_at| (Utc::now() + chrono::Duration::minutes(5)).min(ticket_expires_at),
    );
    state
        .store
        .update_channel(c.id, move |channel| {
            if let Some(login) = &mut channel.login
                && login.id == login_id
            {
                login.qrcode = qrcode;
                login.qr_content = qr_content;
                login.status = "wait".into();
                login.pin = None;
                login.auth_url = None;
                login.expires_at = expires_at;
                login.qr_refresh_count = refresh_count;
                channel.status = "connecting".into();
                channel.last_error = None;
            }
            Ok(())
        })
        .await?;
    Ok(())
}

async fn finish_login_error(
    state: &AppState,
    c: &Channel,
    login_id: Uuid,
    message: &'static str,
) -> AppResult<()> {
    state
        .store
        .update_channel(c.id, move |channel| {
            if let Some(login) = &mut channel.login
                && login.id == login_id
            {
                login.status = "expired".into();
                login.pin = None;
                channel.status = "disconnected".into();
                channel.last_error = Some(message.into());
            }
            Ok(())
        })
        .await?;
    Ok(())
}

async fn poll_realname_auth(
    state: &AppState,
    client: &reqwest::Client,
    c: &Channel,
    login: crate::domain::channels::ChannelLogin,
) -> AppResult<()> {
    let ticket = login
        .bot_spam_ticket
        .as_deref()
        .ok_or_else(|| AppError::Process("实名绑定凭证缺失，请重新开始连接".into()))?;
    if login
        .ticket_expires_at
        .is_some_and(|expires_at| expires_at <= Utc::now())
    {
        return finish_login_error(state, c, login.id, "实名授权已超时，请重新开始连接。").await;
    }
    let auth_status = weixin::query_bot_spam_auth_status(client, ticket).await?;
    match auth_status {
        0 => {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        1 => {
            let (qrcode, qr_content) = login_qr(state, client, &login).await?;
            let expires_at = login.ticket_expires_at.map_or_else(
                || Utc::now() + chrono::Duration::minutes(5),
                |ticket_expires_at| {
                    (Utc::now() + chrono::Duration::minutes(5)).min(ticket_expires_at)
                },
            );
            let login_id = login.id;
            state
                .store
                .update_channel(c.id, move |channel| {
                    if let Some(login) = &mut channel.login
                        && login.id == login_id
                    {
                        login.qrcode = qrcode;
                        login.qr_content = qr_content;
                        login.auth_status = Some(1);
                        login.auth_url = None;
                        login.status = "wait".into();
                        login.pin = None;
                        login.expires_at = expires_at;
                        channel.status = "connecting".into();
                        channel.last_error = None;
                    }
                    Ok(())
                })
                .await?;
        }
        2 => {
            let login_id = login.id;
            state
                .store
                .update_channel(c.id, move |channel| {
                    if let Some(login) = &mut channel.login
                        && login.id == login_id
                    {
                        login.status = "auth_rejected".into();
                        login.auth_status = Some(2);
                        channel.status = "error".into();
                        channel.last_error = Some("实名授权未通过，无法连接。".into());
                    }
                    Ok(())
                })
                .await?;
        }
        3 => {
            if login.auth_refresh_count >= 1 {
                finish_login_error(state, c, login.id, "实名绑定凭证无效，请重新开始连接。")
                    .await?;
            } else {
                let login_id = login.id;
                state
                    .store
                    .update_channel(c.id, move |channel| {
                        if let Some(login) = &mut channel.login
                            && login.id == login_id
                        {
                            login.auth_refresh_count += 1;
                            login.status = "authorizing".into();
                        }
                        Ok(())
                    })
                    .await?;
                let ticket = match weixin::fetch_bot_spam_ticket(client).await {
                    Ok(ticket) => ticket,
                    Err(_) => {
                        return finish_login_error(
                            state,
                            c,
                            login_id,
                            "实名绑定凭证无效，请重新开始连接。",
                        )
                        .await;
                    }
                };
                state
                    .store
                    .update_channel(c.id, move |channel| {
                        if let Some(login) = &mut channel.login
                            && login.id == login_id
                        {
                            login.auth_status = Some(0);
                            login.auth_url = Some(ticket.auth_url);
                            login.bot_spam_ticket = Some(ticket.ticket);
                            login.ticket_expires_at = Some(ticket.expires_at);
                            login.status = "realname_pending".into();
                            login.expires_at = login.expires_at.min(ticket.expires_at);
                            channel.last_error = None;
                        }
                        Ok(())
                    })
                    .await?;
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
        _ => {
            finish_login_error(
                state,
                c,
                login.id,
                "微信返回了未知的实名授权状态，请重新开始连接。",
            )
            .await?;
        }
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

pub(super) fn queued_selection(args: &str) -> Option<usize> {
    let value = args.trim();
    let value = value
        .strip_prefix('#')
        .or_else(|| value.strip_prefix('＃'))?;
    if value.is_empty() || !value.chars().all(|character| character.is_ascii_digit()) {
        return None;
    }
    value.parse::<usize>().ok().filter(|index| *index > 0)
}

pub(super) fn queue_preview(input: &ChannelInput) -> String {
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

pub(super) async fn selectable_queued_inputs(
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
pub(super) async fn guide_queued_input(
    state: &AppState,
    channel: &Channel,
    input: &ChannelInput,
) -> AppResult<String> {
    let conversation_id = input.conversation_id.unwrap_or(channel.conversation_id);
    let run = state
        .run_manager
        .active_for_conversation(conversation_id)
        .ok_or_else(|| AppError::Conflict("当前没有正在执行的任务".into()))?;
    let mut target = channel.clone();
    target.conversation_id = conversation_id;
    if let Some(group) = state.store.group_for_conversation(conversation_id).await? {
        target.group_id = group.id;
    }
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
pub(super) async fn claim_and_guide_queued_input(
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

pub(super) async fn process_inbox(state: &AppState, id: Uuid) -> AppResult<()> {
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
                    state.store.capture_channel_replies(id).await?;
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
        if !channel.enabled || channel.token.is_empty() {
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
            commands::control(state, &target, &input.text).await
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
            && channel.status != "session_paused"
            && channel.status != "session_stale"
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
    for conversation in state.store.channel_subscription_ids(id).await? {
        for approval in commands::pending_approvals(state, conversation).await? {
            let title = state.store.get_conversation(conversation).await?.title;
            let notice = format!(
                "🔐 需要你的审批\n💬 {title}\n\n【执行内容】\n{}\n\n工作目录：{}\n说明：{}\n\n【请选择】\n批准 → 「/approve」「/批准」{}\n拒绝 → 「/reject」「/拒绝」{}\n\n若已切换会话，请先发送：\n「/switch」「/切换」{}",
                approval.command,
                approval.cwd.as_deref().unwrap_or("默认目录"),
                approval.justification.as_deref().unwrap_or("执行工具操作"),
                approval.approval_id,
                approval.approval_id,
                conversation
            );
            if !current.context_token.is_empty() {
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
                tracing::warn!(channel_id=%id,%error,"could not cache outbound WeChat message");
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
