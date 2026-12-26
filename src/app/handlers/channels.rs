use crate::{
    app::{AppState, channels::weixin},
    domain::channels::{
        Channel, ChannelKind, ChannelLogin, ChannelResponse, ChannelTarget, SaveChannelRequest,
        default_base_url,
    },
    error::{AppError, AppResult},
};
use axum::{
    Json,
    body::Bytes,
    extract::{Path, State},
};
use chrono::{Duration, Utc};
use serde::Deserialize;
use std::collections::HashSet;
use uuid::Uuid;

fn login_terminal(status: &str) -> bool {
    matches!(
        status,
        "connected" | "expired" | "auth_rejected" | "auth_invalid" | "binded_redirect"
    )
}

pub async fn response(state: &AppState, c: Channel) -> AppResult<ChannelResponse> {
    let (agent_name, group_name) = match c.target {
        ChannelTarget::Agent(id) => (state.store.get_agent(id).await.ok().map(|a| a.name), None),
        ChannelTarget::Group(id) => (None, state.store.get_group(id).await.ok().map(|g| g.name)),
    };
    let conversation = state.store.get_conversation(c.conversation_id).await.ok();
    let valid = state
        .store
        .channel_conversation_target(c.conversation_id)
        .await?
        == Some(c.target);
    let (pending, failed) = state.store.channel_queue_counts(c.id).await?;
    let inbound_queue = state.store.channel_input_queue(c.id, 10).await?;
    Ok(ChannelResponse {
        id: c.id,
        kind: c.kind,
        configured: c.configured(),
        feishu_app_id: c.feishu.as_ref().map(|f| f.app_id.clone()),
        feishu_options: c.feishu.as_ref().map(|f| f.options.clone()),
        notifications_enabled: c.notifications_enabled(),
        connected: c.bound(),
        name: c.name,
        target: c.target,
        conversation_id: c.conversation_id,
        enabled: c.enabled,
        status: if !valid {
            "binding_invalid".into()
        } else if !c.enabled {
            "paused".into()
        } else {
            c.status
        },
        last_error: c.last_error,

        binding_valid: valid,
        agent_name,
        group_name,
        conversation_title: conversation.map(|v| v.title),
        pending_messages: pending,
        failed_messages: failed,
        inbound_queue,
        qr_content: c
            .login
            .as_ref()
            .filter(|l| l.expires_at > Utc::now() && !login_terminal(&l.status))
            .map(|l| l.qr_content.clone())
            .filter(|value| !value.is_empty()),
        login_status: c.login.as_ref().map(|l| l.status.clone()),
        login_expires_at: c.login.as_ref().map(|l| l.expires_at),
        binding_mode: c.login.as_ref().map(|l| l.bind_owner_mode.clone()),
        auth_url: c
            .login
            .as_ref()
            .filter(|l| l.expires_at > Utc::now() && !login_terminal(&l.status))
            .and_then(|l| l.auth_url.clone()),
        auth_status: c.login.as_ref().and_then(|l| l.auth_status),
        verify_pin: c.login.as_ref().is_some_and(|l| l.verify_pin),
        last_received_at: c.last_received_at,
        last_sent_at: c.last_sent_at,
    })
}

pub async fn list(State(state): State<AppState>) -> AppResult<Json<Vec<ChannelResponse>>> {
    let mut result = Vec::new();
    for channel in state.store.list_channels().await? {
        result.push(response(&state, channel).await?)
    }
    Ok(Json(result))
}

async fn validate(state: &AppState, request: &SaveChannelRequest) -> AppResult<ChannelTarget> {
    if request.name.trim().is_empty() || request.name.chars().count() > 80 {
        return Err(AppError::BadRequest("渠道名称需要 1–80 个字符".into()));
    }
    let target = match (request.agent_id, request.group_id) {
        (Some(id), None) => ChannelTarget::Agent(id),
        (None, Some(id)) => ChannelTarget::Group(id),
        _ => return Err(AppError::BadRequest("请选择一个智能体或智能体群聊".into())),
    };
    if state
        .store
        .channel_conversation_target(request.conversation_id)
        .await?
        != Some(target)
    {
        return Err(AppError::BadRequest(
            "请选择属于当前绑定对象的 WeiAgent 会话".into(),
        ));
    }
    Ok(target)
}

pub async fn create(
    State(state): State<AppState>,
    Json(request): Json<SaveChannelRequest>,
) -> AppResult<Json<ChannelResponse>> {
    let target = validate(&state, &request).await?;
    let now = Utc::now();
    let channel = Channel {
        kind: request.kind.unwrap_or_default(),
        feishu: None,
        id: Uuid::new_v4(),
        name: request.name.trim().to_string(),
        target,
        conversation_id: request.conversation_id,
        enabled: request.enabled,
        status: "disconnected".into(),
        last_error: None,
        created_at: now,
        updated_at: now,
        token: String::new(),
        bot_id: String::new(),
        owner_id: String::new(),
        base_url: default_base_url(),
        sync_cursor: String::new(),
        context_token: String::new(),
        login: None,
        last_received_at: None,
        last_sent_at: None,
        session_paused_until: None,
    };
    Ok(Json(
        response(&state, state.store.insert_channel(channel).await?).await?,
    ))
}
pub async fn update(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(request): Json<SaveChannelRequest>,
) -> AppResult<Json<ChannelResponse>> {
    let target = validate(&state, &request).await?;
    let channel = state
        .store
        .update_channel(id, move |c| {
            if request.kind.is_some_and(|kind| kind != c.kind) {
                return Err(AppError::BadRequest("不能修改渠道类型".into()));
            }
            if let Some(f) = c.feishu.as_mut()
                && request.enabled != c.enabled
            {
                f.generation = Uuid::new_v4();
                f.pair_hash.clear();
                f.attempts_left = 0;
                c.status = if request.enabled {
                    "connecting"
                } else {
                    "paused"
                }
                .into();
            }
            c.name = request.name.trim().to_string();
            c.target = target;
            c.conversation_id = request.conversation_id;
            c.enabled = request.enabled;
            Ok(())
        })
        .await?;
    Ok(Json(response(&state, channel).await?))
}
pub async fn delete(State(state): State<AppState>, Path(id): Path<Uuid>) -> AppResult<()> {
    state.store.delete_channel(id).await
}

#[derive(Deserialize, Default)]
pub struct LoginRequest {
    #[serde(default)]
    pub bind_owner_mode: Option<String>,
    #[serde(default)]
    pub verify_pin: Option<bool>,
}

fn verify_pin_default() -> bool {
    std::env::var("WEIAGENT_WEIXIN_VERIFY_PIN")
        .ok()
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

fn local_tokens(channels: &[Channel]) -> Vec<String> {
    let mut seen = HashSet::new();
    channels
        .iter()
        .rev()
        .filter_map(|channel| {
            if channel.kind != ChannelKind::Weixin {
                return None;
            }
            let token = channel.token.trim();
            (!token.is_empty() && seen.insert(token.to_string())).then(|| token.to_string())
        })
        .take(10)
        .collect()
}

pub async fn login(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    body: Bytes,
) -> AppResult<Json<ChannelResponse>> {
    let request = if body.is_empty() {
        LoginRequest::default()
    } else {
        serde_json::from_slice::<LoginRequest>(&body)
            .map_err(|_| AppError::BadRequest("连接参数格式无效".into()))?
    };
    let current = state.store.get_channel(id).await?;
    if current.kind != ChannelKind::Weixin {
        return Err(AppError::BadRequest("仅微信支持扫码登录".into()));
    }
    let bind_owner_mode = request
        .bind_owner_mode
        .as_deref()
        .unwrap_or("self")
        .trim()
        .to_ascii_lowercase();
    if !matches!(bind_owner_mode.as_str(), "self" | "other") {
        return Err(AppError::BadRequest(
            "绑定方式必须是本人绑定或他人绑定".into(),
        ));
    }
    // Resume a live login only when the caller did not ask for different
    // binding options. Terminal states (connected, rejected, invalid, bound)
    // must always be able to start a new flow.
    let resume = current.login.as_ref().is_some_and(|login| {
        login.expires_at > Utc::now()
            && !login_terminal(&login.status)
            && request
                .bind_owner_mode
                .as_deref()
                .is_none_or(|mode| mode.trim().eq_ignore_ascii_case(&login.bind_owner_mode))
            && request
                .verify_pin
                .is_none_or(|verify_pin| verify_pin == login.verify_pin)
    });
    if resume {
        return Ok(Json(response(&state, current).await?));
    }
    let verify_pin = request.verify_pin.unwrap_or_else(verify_pin_default);
    let client = weixin::client()?;
    let channels = state.store.list_channels().await?;
    let tokens = local_tokens(&channels);
    let now = Utc::now();
    let login = if bind_owner_mode == "other" {
        let ticket = weixin::fetch_bot_spam_ticket(&client).await?;
        let expires_at = (now + Duration::minutes(8)).min(ticket.expires_at);
        ChannelLogin {
            id: Uuid::new_v4(),
            qrcode: String::new(),
            qr_content: String::new(),
            base_url: default_base_url(),
            status: "realname_pending".into(),
            pin: None,
            expires_at,
            bind_owner_mode: bind_owner_mode.clone(),
            bot_spam_ticket: Some(ticket.ticket),
            ticket_expires_at: Some(ticket.expires_at),
            auth_url: Some(ticket.auth_url),
            auth_status: Some(0),
            verify_pin,
            qr_refresh_count: 0,
            auth_refresh_count: 0,
        }
    } else {
        let (qrcode, qr_content) =
            weixin::qrcode(&client, &default_base_url(), &tokens, None, verify_pin).await?;
        ChannelLogin {
            id: Uuid::new_v4(),
            qrcode,
            qr_content,
            base_url: default_base_url(),
            status: "wait".into(),
            pin: None,
            expires_at: now + Duration::minutes(5),
            bind_owner_mode,
            bot_spam_ticket: None,
            ticket_expires_at: None,
            auth_url: None,
            auth_status: None,
            verify_pin,
            qr_refresh_count: 0,
            auth_refresh_count: 0,
        }
    };
    let channel = state
        .store
        .update_channel(id, move |c| {
            c.enabled = true;
            c.status = "connecting".into();
            c.last_error = None;
            c.session_paused_until = None;
            c.login = Some(login);
            Ok(())
        })
        .await?;
    Ok(Json(response(&state, channel).await?))
}
#[derive(Deserialize)]
pub struct PinRequest {
    pub pin: String,
}
pub async fn pin(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(request): Json<PinRequest>,
) -> AppResult<()> {
    if !(4..=12).contains(&request.pin.len()) || !request.pin.bytes().all(|c| c.is_ascii_digit()) {
        return Err(AppError::BadRequest(
            "请输入手机微信显示的数字 PIN 码".into(),
        ));
    }
    state
        .store
        .update_channel(id, move |c| {
            let login = c
                .login
                .as_mut()
                .filter(|l| l.status.contains("need_verifycode") && l.expires_at > Utc::now())
                .ok_or_else(|| {
                    AppError::Conflict("当前没有等待 PIN 校验的连接，请重新扫码".into())
                })?;
            login.pin = Some(request.pin);
            Ok(())
        })
        .await?;
    Ok(())
}
pub async fn disconnect(State(state): State<AppState>, Path(id): Path<Uuid>) -> AppResult<()> {
    state.store.reset_channel_connection(id).await
}
pub async fn retry(State(state): State<AppState>, Path(id): Path<Uuid>) -> AppResult<()> {
    state.store.retry_channel_deliveries(id).await
}

/// Web queue "guide" action for a message that arrived through WeChat. It uses
/// exactly the same guidance path as `/引导 #N` and the running-task steer API.
pub async fn steer_inbound(
    State(state): State<AppState>,
    Path((id, key)): Path<(Uuid, String)>,
) -> AppResult<Json<ChannelResponse>> {
    let channel = state.store.get_channel(id).await?;
    crate::app::channels::claim_and_guide_queued_input(&state, &channel, key)
        .await?
        .ok_or(AppError::NotFound)?;
    Ok(Json(
        response(&state, state.store.get_channel(id).await?).await?,
    ))
}

/// Web queue "remove" action for a WeChat message.
pub async fn remove_inbound(
    State(state): State<AppState>,
    Path((id, key)): Path<(Uuid, String)>,
) -> AppResult<Json<ChannelResponse>> {
    if !state.store.cancel_channel_input(id, key).await? {
        return Err(AppError::NotFound);
    }
    Ok(Json(
        response(&state, state.store.get_channel(id).await?).await?,
    ))
}
