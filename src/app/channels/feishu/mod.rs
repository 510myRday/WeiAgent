//! Feishu self-built application integration. Credentials never enter ChannelResponse.
mod auth;
mod client;
mod delivery;
mod events;
#[cfg(test)]
mod tests;
mod websocket;

use super::*;
use crate::domain::channels::{
    ChannelDelivery, ChannelKind, ChannelMedia, FeishuConfig, FeishuOptions, GroupMode, MediaKind,
    NotificationTarget, SendResult,
};
use axum::{
    Json,
    extract::{Path, State},
};
pub(super) use client::Client;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

#[derive(Deserialize)]
pub(crate) struct Connect {
    app_id: String,
    #[serde(default)]
    app_secret: String,
    options: FeishuOptions,
}

#[derive(Serialize)]
pub(crate) struct PairCode {
    code: String,
    expires_at: i64,
}

fn hash_pair(id: Uuid, code: &str) -> String {
    format!("{:x}", Sha256::digest(format!("{id}:{code}")))
}

use crate::domain::channels::delivery::feishu::valid_id;

fn validate_options(options: &FeishuOptions) -> AppResult<()> {
    if options.group_mode != GroupMode::Off
        && (options.allowed_chats.is_empty()
            || options.allowed_chats.len() > 50
            || options.allowed_chats.iter().any(|v| !valid_id(v, "oc_"))
            || (options.group_mode == GroupMode::Fixed && options.allowed_chats.len() != 1))
    {
        return Err(AppError::BadRequest(
            "请填写飞书群 ID（oc_ 开头），固定会话仅允许一个群".into(),
        ));
    }
    if options.chat_labels.iter().any(|(id, label)| {
        options.group_mode == GroupMode::Off
            || !options.allowed_chats.contains(id)
            || label.trim().is_empty()
            || label.chars().count() > 40
            || label.chars().any(char::is_control)
    }) {
        return Err(AppError::BadRequest(
            "仅可为允许的飞书群填写备注，限 1 至 40 个字符".into(),
        ));
    }
    let subset = |chats: &[String]| {
        chats.len() <= 50
            && chats.iter().collect::<HashSet<_>>().len() == chats.len()
            && chats.iter().all(|chat| {
                options.group_mode != GroupMode::Off && options.allowed_chats.contains(chat)
            })
    };
    if !subset(&options.notification_chats)
        || (options.notification_target != NotificationTarget::Owner
            && options.notification_chats.is_empty())
    {
        return Err(AppError::BadRequest(
            "请从允许的飞书群中选择通知目标".into(),
        ));
    }
    let mut users = HashSet::new();
    if options.members.len() > 100
        || options.members.iter().any(|m| {
            !valid_id(&m.open_id, "ou_")
                || !users.insert(&m.open_id)
                || (!m.private && m.chats.is_empty())
                || !subset(&m.chats)
        })
    {
        return Err(AppError::BadRequest(
            "请检查飞书用户 Open ID、重复账号及授权的私聊或飞书群范围".into(),
        ));
    }
    Ok(())
}

pub(crate) async fn connect(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(request): Json<Connect>,
) -> AppResult<Json<crate::domain::channels::ChannelResponse>> {
    let original = state.store.get_channel(id).await?;
    let app_id = request.app_id.trim().to_string();
    if original.kind != ChannelKind::Feishu || !valid_id(&app_id, "cli_") {
        return Err(AppError::BadRequest("请填写正确的飞书 App ID".into()));
    }
    validate_options(&request.options)?;
    let old = original.feishu.as_ref();
    if request
        .options
        .members
        .iter()
        .any(|m| m.open_id == original.owner_id)
        || old.is_some_and(|f| request.options.allowed_chats.contains(&f.chat_id))
    {
        return Err(AppError::BadRequest(
            "绑定人无需额外授权，私聊 ID 不能作为飞书群 ID".into(),
        ));
    }
    if old.is_some_and(|f| f.app_id != app_id) {
        return Err(AppError::Conflict("更换飞书应用前请先断开原绑定".into()));
    }
    let secret = request.app_secret.trim();
    let encrypted_secret = if secret.is_empty() {
        old.ok_or_else(|| AppError::BadRequest("请填写 App Secret".into()))?
            .encrypted_secret
            .clone()
    } else {
        if secret.len() > 512 {
            return Err(AppError::BadRequest("App Secret 格式错误".into()));
        }
        auth::seal(&state.store.data_dir, id, secret).await?
    };
    let mut cfg = FeishuConfig {
        app_id,
        encrypted_secret,
        generation: Uuid::new_v4(),
        bot_open_id: String::new(),
        tenant_key: old.map(|f| f.tenant_key.clone()).unwrap_or_default(),
        chat_id: old.map(|f| f.chat_id.clone()).unwrap_or_default(),
        pair_hash: String::new(),
        pair_until: 0,
        attempts_left: 0,
        options: request.options,
    };
    let client = Client::new()?;
    let token = client
        .token(&state, id, &cfg)
        .await
        .map_err(|e| AppError::BadRequest(e.to_string()))?;
    // A new, unpublished bot may not yet have an Open ID. Private
    // pairing must be possible before saving the event subscription.
    cfg.bot_open_id = if cfg.options.group_mode == GroupMode::Off {
        String::new()
    } else {
        client
            .bot(&token)
            .await
            .map_err(|e| AppError::BadRequest(e.to_string()))?
    };
    let channel = state
        .store
        .update_channel(id, move |c| {
            if c.feishu.as_ref().map(|f| f.generation)
                != original.feishu.as_ref().map(|f| f.generation)
                || c.owner_id != original.owner_id
            {
                return Err(AppError::Conflict("渠道信息已改变，请刷新后重试".into()));
            }
            c.bot_id = cfg.app_id.clone();
            c.feishu = Some(cfg);
            c.enabled = true;
            c.status = "connecting".into();
            c.last_error = None;
            Ok(())
        })
        .await?;
    Ok(Json(
        crate::app::handlers::channels::response(&state, channel).await?,
    ))
}

pub(crate) async fn pair(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> AppResult<Json<PairCode>> {
    let code = format!("{:06}", (Uuid::new_v4().as_u128() as u64) % 1_000_000);
    let expires_at = Utc::now().timestamp() + 300;
    let hash = hash_pair(id, &code);
    state
        .store
        .update_channel(id, move |c| {
            if !c.enabled || c.bound() || c.status != "pending_binding" {
                return Err(AppError::Conflict(
                    "请等待飞书长连接建立，已绑定账号请先断开".into(),
                ));
            }
            let f = c.feishu.as_mut().ok_or(AppError::NotFound)?;
            f.pair_hash = hash;
            f.pair_until = expires_at;
            f.attempts_left = 5;
            c.last_error = None;
            Ok(())
        })
        .await?;
    Ok(Json(PairCode { code, expires_at }))
}

pub(super) fn denied(c: &Channel, input: &ChannelInput) -> Option<&'static str> {
    let f = c.feishu.as_ref()?;
    let options = &f.options;
    let group = input.context_token != f.chat_id;
    if f.recipient(&input.context_token).is_none() {
        return Some("此群已停用。");
    }
    if input.context_token.starts_with("member:") {
        if input.context_token.starts_with("member:chat:")
            && (input.unsupported || !input.attachments.is_empty())
        {
            return Some("此账号仅可发送文字对话。");
        }
        if let Some((raw, _)) = commands::split_command(&input.text) {
            let cmd = commands::canonical_command(raw);
            if cmd != Some("/help")
                && !(input.context_token.starts_with("member:execute:")
                    && matches!(cmd, Some("/plan" | "/stop" | "/members" | "/run")))
            {
                return Some("此账号无权使用该指令。审批和渠道管理仅限绑定人私聊。");
            }
        }
        return None;
    }
    let (raw, _) = commands::split_command(&input.text)?;
    let cmd = commands::canonical_command(raw).unwrap_or(raw);
    if group && !matches!(cmd, "/help" | "/plan" | "/stop" | "/members" | "/run") {
        return Some("请在已绑定的飞书私聊中使用此指令。");
    }
    if (!options.approvals && matches!(cmd, "/approve" | "/reject" | "/approvals"))
        || (!options.sessions && matches!(cmd, "/sessions" | "/new" | "/switch"))
        || (!options.shortcuts && matches!(cmd, "/skill" | "/tool" | "/mcp" | "/shortcuts"))
    {
        return Some("此渠道未开启相应权限。");
    }
    None
}
