pub(crate) mod attachments;
pub(crate) mod delivery;
pub(crate) mod text;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelKind {
    #[default]
    Weixin,
    Feishu,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupMode {
    #[default]
    Off,
    Fixed,
    Chat,
    Topic,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationTarget {
    #[default]
    Owner,
    Groups,
    Both,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct FeishuMember {
    pub open_id: String,
    #[serde(default)]
    pub private: bool,
    #[serde(default)]
    pub chats: Vec<String>,
    #[serde(default)]
    pub execute: bool,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FeishuOptions {
    pub group_mode: GroupMode,
    pub allowed_chats: Vec<String>,
    // Display only. Authorization and delivery always use the original Feishu chat ID.
    pub chat_labels: std::collections::BTreeMap<String, String>,
    pub members: Vec<FeishuMember>,
    pub notification_target: NotificationTarget,
    pub notification_chats: Vec<String>,
    pub cards: bool,
    pub progress: bool,
    pub approvals: bool,
    pub notifications: bool,
    pub sessions: bool,
    pub shortcuts: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct FeishuConfig {
    pub app_id: String,
    pub encrypted_secret: String,
    pub generation: Uuid,
    pub bot_open_id: String,
    pub tenant_key: String,
    pub chat_id: String,
    pub pair_hash: String,
    pub pair_until: i64,
    pub attempts_left: u8,
    pub options: FeishuOptions,
}

impl FeishuConfig {
    // Preserve the authenticated sender, scope and privilege on every queued
    // item. Never turn an old chat-only message into an execution request.
    pub fn member_context(&self, user: &str, chat: &str, private: bool) -> Option<String> {
        let member = self.options.members.iter().find(|m| m.open_id == user)?;
        let scope = if private && member.private {
            "dm"
        } else if !private && self.accepts_group(chat) && member.chats.iter().any(|v| v == chat) {
            "group"
        } else {
            return None;
        };
        let role = if member.execute { "execute" } else { "chat" };
        Some(format!("member:{role}:{scope}:{user}:{chat}"))
    }

    pub fn recipient<'a>(&self, context: &'a str) -> Option<&'a str> {
        if context == self.chat_id || self.accepts_group(context) {
            return Some(context);
        }
        let mut parts = context.strip_prefix("member:")?.split(':');
        let _role = parts.next()?;
        let scope = parts.next()?;
        let user = parts.next()?;
        let chat = parts.next()?;
        (self.member_context(user, chat, scope == "dm").as_deref() == Some(context)).then_some(chat)
    }

    pub fn is_topic(&self, context: &str) -> bool {
        self.options.group_mode == GroupMode::Topic
            && self
                .recipient(context)
                .is_some_and(|chat| self.accepts_group(chat))
    }

    pub fn notification_destinations(&self) -> Vec<&str> {
        let mut targets = Vec::new();
        if self.options.notification_target != NotificationTarget::Groups {
            targets.push(self.chat_id.as_str());
        }
        if self.options.notification_target != NotificationTarget::Owner {
            for chat in &self.options.notification_chats {
                if self.accepts_group(chat) && !targets.contains(&chat.as_str()) {
                    targets.push(chat.as_str());
                }
            }
        }
        targets
    }

    pub fn accepts_group(&self, chat: &str) -> bool {
        self.options.group_mode != GroupMode::Off
            && self.options.allowed_chats.iter().any(|v| v == chat)
    }
}

impl Channel {
    pub fn configured(&self) -> bool {
        match self.kind {
            ChannelKind::Weixin => !self.token.is_empty(),
            ChannelKind::Feishu => self.feishu.is_some(),
        }
    }

    pub fn bound(&self) -> bool {
        match self.kind {
            ChannelKind::Weixin => self.configured(),
            ChannelKind::Feishu => {
                !self.owner_id.is_empty()
                    && self
                        .feishu
                        .as_ref()
                        .is_some_and(|f| !f.chat_id.is_empty() && !f.tenant_key.is_empty())
            }
        }
    }

    pub fn destination(&self) -> &str {
        self.feishu
            .as_ref()
            .map_or(self.context_token.as_str(), |f| &f.chat_id)
    }

    pub fn notification_destinations(&self) -> Vec<&str> {
        self.feishu.as_ref().map_or_else(
            || vec![self.destination()],
            FeishuConfig::notification_destinations,
        )
    }

    pub fn notifications_enabled(&self) -> bool {
        self.enabled && self.bound() && self.feishu.as_ref().is_none_or(|f| f.options.notifications)
    }
}

pub struct SendResult {
    pub message_id: Option<String>,
}

/// Flatten into the existing group_id field for old bindings. A channel always
/// has one target, even when the group coordinator also has private chats.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChannelTarget {
    #[serde(rename = "agent_id")]
    Agent(Uuid),
    #[serde(rename = "group_id")]
    Group(Uuid),
}

/// Private persisted channel state. Never serialize this directly in an API response.
#[derive(Clone, Serialize, Deserialize)]
pub struct Channel {
    #[serde(default)]
    pub kind: ChannelKind,
    #[serde(default)]
    pub feishu: Option<FeishuConfig>,
    pub id: Uuid,
    pub name: String,
    #[serde(flatten)]
    pub target: ChannelTarget,
    pub conversation_id: Uuid,
    pub enabled: bool,
    pub status: String,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub bot_id: String,
    #[serde(default)]
    pub owner_id: String,
    #[serde(default = "default_base_url")]
    pub base_url: String,
    #[serde(default)]
    pub sync_cursor: String,
    #[serde(default)]
    pub context_token: String,
    #[serde(default)]
    pub login: Option<ChannelLogin>,
    #[serde(default)]
    pub last_received_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last_sent_at: Option<DateTime<Utc>>,
    /// Set after iLink reports a temporary account-session pause (`-14`).
    #[serde(default)]
    pub session_paused_until: Option<DateTime<Utc>>,
}

pub fn default_base_url() -> String {
    "https://ilinkai.weixin.qq.com".into()
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ChannelLogin {
    pub id: Uuid,
    pub qrcode: String,
    pub qr_content: String,
    pub base_url: String,
    pub status: String,
    pub pin: Option<String>,
    pub expires_at: DateTime<Utc>,
    /// `self` binds the scanning account; `other` asks a different account to
    /// complete real-name authorization before issuing a bot QR code.
    #[serde(default = "default_bind_owner_mode")]
    pub bind_owner_mode: String,
    #[serde(default)]
    pub bot_spam_ticket: Option<String>,
    #[serde(default)]
    pub ticket_expires_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub auth_url: Option<String>,
    #[serde(default)]
    pub auth_status: Option<i64>,
    #[serde(default)]
    pub verify_pin: bool,
    #[serde(default)]
    pub qr_refresh_count: u32,
    #[serde(default)]
    pub auth_refresh_count: u32,
}

fn default_bind_owner_mode() -> String {
    "self".into()
}

#[derive(Deserialize)]
pub struct SaveChannelRequest {
    #[serde(default)]
    pub kind: Option<ChannelKind>,
    pub name: String,
    pub agent_id: Option<Uuid>,
    pub group_id: Option<Uuid>,
    pub conversation_id: Uuid,
    pub enabled: bool,
}

#[derive(Serialize)]
pub struct ChannelResponse {
    pub id: Uuid,
    pub kind: ChannelKind,
    pub configured: bool,
    pub feishu_app_id: Option<String>,
    pub feishu_options: Option<FeishuOptions>,
    pub notifications_enabled: bool,
    pub name: String,
    #[serde(flatten)]
    pub target: ChannelTarget,
    pub conversation_id: Uuid,
    pub enabled: bool,
    pub status: String,
    pub last_error: Option<String>,
    pub connected: bool,
    pub binding_valid: bool,
    pub agent_name: Option<String>,
    pub group_name: Option<String>,
    pub conversation_title: Option<String>,
    pub pending_messages: usize,
    pub failed_messages: usize,
    pub inbound_queue: ChannelInputQueue,
    pub qr_content: Option<String>,
    pub login_status: Option<String>,
    pub login_expires_at: Option<DateTime<Utc>>,
    pub binding_mode: Option<String>,
    pub auth_url: Option<String>,
    pub auth_status: Option<i64>,
    pub verify_pin: bool,
    pub last_received_at: Option<DateTime<Utc>>,
    pub last_sent_at: Option<DateTime<Utc>>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ChannelInput {
    pub key: String,
    /// Server-side id of this inbound message. Unlike `key`, this is never a
    /// client-generated fallback, so it is safe to use as `ref_msg.svr_id`.
    #[serde(default)]
    pub reply_to_id: String,
    pub text: String,
    pub context_token: String,
    pub conversation_id: Option<Uuid>,
    pub unsupported: bool,
    #[serde(default)]
    pub attachments: Vec<ChannelMedia>,
    #[serde(default)]
    pub quote: Option<ChannelQuote>,
    #[serde(default)]
    pub run_id: Option<Uuid>,
    /// Whether the user already received the "queued" acknowledgement.
    #[serde(default)]
    pub queued_notice_sent: bool,
}

/// Safe, bounded queue metadata exposed to the local web UI. Context tokens and
/// attachment paths stay in the private inbox payload.
#[derive(Clone, Debug, Serialize)]
pub struct ChannelInputQueue {
    pub total: usize,
    pub items: Vec<ChannelQueuedInput>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ChannelQueuedInput {
    pub key: String,
    pub conversation_id: Option<Uuid>,
    pub preview: String,
    pub attachment_count: usize,
}

/// A quoted message supplied by iLink, either inline or recovered from the
/// local quote cache when the client only sends a server message id.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelQuote {
    #[serde(default)]
    pub message_id: String,
    #[serde(default)]
    pub text: String,
    /// The selected substring when `ref_msg.partial_text` matched the full text.
    #[serde(default)]
    pub partial_text: Option<String>,
    #[serde(default)]
    pub media: Vec<ChannelMedia>,
}

/// iLink `ref_msg.partial_text`; indexes have two observed interpretations.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelPartialQuote {
    #[serde(default)]
    pub start: String,
    #[serde(default)]
    pub end: String,
    #[serde(default)]
    pub startindex: usize,
    #[serde(default)]
    pub endindex: usize,
    #[serde(default)]
    pub quotemd5: String,
}

/// A local file that a public reply wants delivered through the channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Image,
    Video,
    File,
    Voice,
}

impl MediaKind {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "image" => Some(Self::Image),
            "video" => Some(Self::Video),
            "file" => Some(Self::File),
            "voice" => Some(Self::Voice),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Video => "video",
            Self::File => "file",
            Self::Voice => "voice",
        }
    }

    /// iLink upload `media_type`: 1 image, 2 video, 3 file, 4 voice.
    pub fn media_type(self) -> u8 {
        match self {
            Self::Image => 1,
            Self::Video => 2,
            Self::File => 3,
            Self::Voice => 4,
        }
    }

    pub fn is_image(self) -> bool {
        matches!(self, Self::Image)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Image => "图片",
            Self::Video => "视频",
            Self::File => "文件",
            Self::Voice => "语音",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelMedia {
    pub path: String,
    pub kind: MediaKind,
}

#[derive(Clone)]
pub struct ChannelDelivery {
    pub id: String,
    pub text: String,
    pub context_token: String,
    /// Server id of the inbound message this reply answers, used for quoting.
    pub quote: String,
    pub media: Option<ChannelMedia>,
}
