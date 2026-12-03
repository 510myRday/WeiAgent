use crate::{
    app::{AppState, channels::weixin},
    domain::channels::{
        Channel, ChannelLogin, ChannelResponse, SaveChannelRequest, default_base_url,
    },
    error::{AppError, AppResult},
};
use axum::{
    Json,
    extract::{Path, State},
};
use chrono::{Duration, Utc};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

pub async fn response(state: &AppState, c: Channel) -> AppResult<ChannelResponse> {
    let group = state.store.get_group(c.group_id).await.ok();
    let conversation = state.store.get_conversation(c.conversation_id).await.ok();
    let valid = state
        .store
        .group_for_conversation(c.conversation_id)
        .await?
        .is_some_and(|g| g.id == c.group_id);
    let (pending, failed) = state.store.channel_queue_counts(c.id).await?;
    Ok(ChannelResponse {
        id: c.id,
        kind: "weixin",
        name: c.name,
        group_id: c.group_id,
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
        connected: !c.token.is_empty(),
        binding_valid: valid,
        group_name: group.map(|g| g.name),
        conversation_title: conversation.map(|v| v.title),
        pending_messages: pending,
        failed_messages: failed,
        qr_content: c
            .login
            .as_ref()
            .filter(|l| {
                l.expires_at > Utc::now() && !matches!(l.status.as_str(), "expired" | "connected")
            })
            .map(|l| l.qr_content.clone()),
        login_status: c.login.as_ref().map(|l| l.status.clone()),
        login_expires_at: c.login.as_ref().map(|l| l.expires_at),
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

async fn validate(state: &AppState, request: &SaveChannelRequest) -> AppResult<()> {
    if request.name.trim().is_empty() || request.name.chars().count() > 80 {
        return Err(AppError::BadRequest("渠道名称需要 1–80 个字符".into()));
    }
    if state
        .store
        .group_for_conversation(request.conversation_id)
        .await?
        .is_none_or(|g| g.id != request.group_id)
    {
        return Err(AppError::BadRequest("请选择该群聊中的有效会话".into()));
    }
    Ok(())
}

pub async fn create(
    State(state): State<AppState>,
    Json(request): Json<SaveChannelRequest>,
) -> AppResult<Json<ChannelResponse>> {
    validate(&state, &request).await?;
    let now = Utc::now();
    let channel = Channel {
        id: Uuid::new_v4(),
        name: request.name.trim().to_string(),
        group_id: request.group_id,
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
    validate(&state, &request).await?;
    let channel = state
        .store
        .update_channel(id, move |c| {
            c.name = request.name.trim().to_string();
            c.group_id = request.group_id;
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

pub async fn login(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ChannelResponse>> {
    let current = state.store.get_channel(id).await?;
    if current.login.as_ref().is_some_and(|l| {
        l.expires_at > Utc::now() && !matches!(l.status.as_str(), "expired" | "connected")
    }) {
        return Ok(Json(response(&state, current).await?));
    }
    let value = weixin::post(
        &weixin::client()?,
        &default_base_url(),
        "",
        "get_bot_qrcode?bot_type=3",
        json!({"local_token_list":[]}),
    )
    .await?;
    let qrcode = value["qrcode"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::Process("微信未返回绑定二维码，请重试".into()))?
        .to_string();
    let qr_content = value["qrcode_img_content"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::Process("微信未返回二维码内容，请重试".into()))?
        .to_string();
    let channel = state
        .store
        .update_channel(id, move |c| {
            c.enabled = true;
            c.status = "connecting".into();
            c.login = Some(ChannelLogin {
                id: Uuid::new_v4(),
                qrcode,
                qr_content,
                base_url: default_base_url(),
                status: "waiting".into(),
                pin: None,
                expires_at: Utc::now() + Duration::minutes(5),
            });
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
