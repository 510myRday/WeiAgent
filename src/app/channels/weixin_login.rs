use super::*;
async fn stop_announced(client: &reqwest::Client, id: Uuid, announced: &mut Option<Channel>) {
    if let Some(previous) = announced.take()
        && let Err(error) = weixin::notify_stop(client, &previous).await
    {
        tracing::warn!(channel_id=%id,%error,"WeChat notifyStop failed");
    }
}

pub(super) async fn poll_loop(state: AppState, id: Uuid, client: reqwest::Client) {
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
