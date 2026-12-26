use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatGroup {
    pub id: Uuid,
    pub name: String,
    pub coordinator_agent_id: Uuid,
    pub member_ids: Vec<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct SaveGroupRequest {
    pub name: String,
    /// Older clients omit this field. Preserve the current coordinator on edits.
    pub coordinator_agent_id: Option<Uuid>,
    pub member_ids: Vec<Uuid>,
}

/// Durable execution and coordinator inbox. A completed child is not considered
/// handled until the coordinator run has finished successfully.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupDispatch {
    pub id: Uuid,
    pub group_id: Uuid,
    pub conversation_id: Uuid,
    pub agent_id: Uuid,
    pub child_conversation_id: Uuid,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<crate::domain::ImageAttachment>,
    pub direct: bool,
    pub status: String,
    pub outcome: Option<String>,
    pub report: Option<String>,
    pub run_id: Option<Uuid>,
    pub coordinator_run_id: Option<Uuid>,
    #[serde(default)]
    pub coordinator_error: Option<String>,
    #[serde(default)]
    pub child_user_message_id: Option<Uuid>,
    #[serde(default)]
    pub phase: Option<String>,
    #[serde(default)]
    pub reported_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct GroupRunContext {
    pub group: ChatGroup,
    pub conversation_id: Uuid,
    pub dispatch_id: Option<Uuid>,
}
