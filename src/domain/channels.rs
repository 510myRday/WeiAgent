pub(crate) mod text;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Private persisted channel state. Never serialize this directly in an API response.
#[derive(Clone, Serialize, Deserialize)]
pub struct Channel {
    pub id: Uuid,
    pub name: String,
    pub group_id: Uuid,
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
}

#[derive(Deserialize)]
pub struct SaveChannelRequest {
    pub name: String,
    pub group_id: Uuid,
    pub conversation_id: Uuid,
    pub enabled: bool,
}

#[derive(Serialize)]
pub struct ChannelResponse {
    pub id: Uuid,
    pub kind: &'static str,
    pub name: String,
    pub group_id: Uuid,
    pub conversation_id: Uuid,
    pub enabled: bool,
    pub status: String,
    pub last_error: Option<String>,
    pub connected: bool,
    pub binding_valid: bool,
    pub group_name: Option<String>,
    pub conversation_title: Option<String>,
    pub pending_messages: usize,
    pub failed_messages: usize,
    pub qr_content: Option<String>,
    pub login_status: Option<String>,
    pub login_expires_at: Option<DateTime<Utc>>,
    pub last_received_at: Option<DateTime<Utc>>,
    pub last_sent_at: Option<DateTime<Utc>>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ChannelInput {
    pub key: String,
    pub text: String,
    pub context_token: String,
    pub conversation_id: Option<Uuid>,
    pub unsupported: bool,
    #[serde(default)]
    pub run_id: Option<Uuid>,
}

#[derive(Clone)]
pub struct ChannelDelivery {
    pub id: String,
    pub text: String,
    pub context_token: String,
}
