use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub const DEFAULT_DAILY_DIGEST_TIME: &str = "21:30";
pub const MAX_TASK_TITLE_CHARS: usize = 200;
pub const MAX_TASK_NOTES_CHARS: usize = 20_000;
pub const MAX_TASK_INSTRUCTION_CHARS: usize = 10_000;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AssistantTaskStatus {
    Open,
    Doing,
    Done,
}

impl AssistantTaskStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Doing => "doing",
            Self::Done => "done",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "open" => Some(Self::Open),
            "doing" => Some(Self::Doing),
            "done" => Some(Self::Done),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AssistantTaskSource {
    Web,
    Wechat,
    Agent,
    Api,
}

impl AssistantTaskSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Wechat => "wechat",
            Self::Agent => "agent",
            Self::Api => "api",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "web" => Some(Self::Web),
            "wechat" => Some(Self::Wechat),
            "agent" => Some(Self::Agent),
            "api" => Some(Self::Api),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AssistantTaskView {
    Today,
    Inbox,
    Done,
    All,
}

impl AssistantTaskView {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "today" => Some(Self::Today),
            "inbox" => Some(Self::Inbox),
            "done" => Some(Self::Done),
            "all" => Some(Self::All),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AssistantTask {
    pub id: Uuid,
    pub public_id: String,
    pub title: String,
    pub notes: String,
    pub status: AssistantTaskStatus,
    pub source: AssistantTaskSource,
    pub source_conversation_id: Option<Uuid>,
    pub source_channel_id: Option<Uuid>,
    pub due_at: Option<DateTime<Utc>>,
    pub remind_at: Option<DateTime<Utc>>,
    pub reminder_queued_at: Option<DateTime<Utc>>,
    pub executor_agent_id: Option<Uuid>,
    pub executor_group_id: Option<Uuid>,
    pub default_instruction: String,
    pub completed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AssistantTaskRun {
    pub id: Uuid,
    pub task_id: Uuid,
    pub agent_id: Uuid,
    pub group_id: Option<Uuid>,
    pub conversation_id: Uuid,
    pub status: String,
    pub instruction: String,
    pub output_preview: Option<String>,
    pub notify_channel_id: Option<Uuid>,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AssistantTaskSummary {
    pub open: usize,
    pub doing: usize,
    pub done: usize,
    pub total: usize,
    pub today: usize,
    pub overdue: usize,
    pub due_today: usize,
    pub added_today: usize,
    pub completed_today: usize,
    pub next_due_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AssistantTaskSettings {
    pub daily_digest_enabled: bool,
    pub daily_digest_time: String,
    pub reminder_channel_ids: Vec<Uuid>,
    pub last_digest_date: Option<String>,
}

impl Default for AssistantTaskSettings {
    fn default() -> Self {
        Self {
            daily_digest_enabled: true,
            daily_digest_time: DEFAULT_DAILY_DIGEST_TIME.to_string(),
            reminder_channel_ids: Vec::new(),
            last_digest_date: None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateTaskRequest {
    pub title: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub due_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub remind_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub executor_agent_id: Option<Uuid>,
    #[serde(default)]
    pub executor_group_id: Option<Uuid>,
    #[serde(default)]
    pub default_instruction: String,
    /// Set by CLI calls launched from an Agent terminal so the task can be
    /// attributed to (and linked back to) the originating conversation.
    #[serde(default)]
    pub source_conversation_id: Option<Uuid>,
}

#[derive(Debug, Clone)]
pub struct NewAssistantTask {
    pub title: String,
    pub notes: String,
    pub due_at: Option<DateTime<Utc>>,
    pub remind_at: Option<DateTime<Utc>>,
    pub source: AssistantTaskSource,
    pub source_conversation_id: Option<Uuid>,
    pub source_channel_id: Option<Uuid>,
    pub executor_agent_id: Option<Uuid>,
    pub executor_group_id: Option<Uuid>,
    pub default_instruction: String,
}

/// Distinguishes an omitted field from an explicit JSON `null`.
fn deserialize_some<'de, T, D>(deserializer: D) -> Result<Option<T>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    T::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateTaskRequest {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub status: Option<AssistantTaskStatus>,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub due_at: Option<Option<DateTime<Utc>>>,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub remind_at: Option<Option<DateTime<Utc>>>,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub executor_agent_id: Option<Option<Uuid>>,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub executor_group_id: Option<Option<Uuid>>,
    #[serde(default)]
    pub default_instruction: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RunTaskRequest {
    #[serde(default)]
    pub agent_id: Option<Uuid>,
    #[serde(default)]
    pub group_id: Option<Uuid>,
    #[serde(default)]
    pub instruction: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateTaskSettingsRequest {
    #[serde(default)]
    pub daily_digest_enabled: Option<bool>,
    #[serde(default)]
    pub daily_digest_time: Option<String>,
    #[serde(default)]
    pub reminder_channel_ids: Option<Vec<Uuid>>,
}

/// Six-character lowercase alphanumeric identifier used in chat commands.
pub fn task_public_id_candidate(seed: Uuid, nonce: u32) -> String {
    let material = format!("weiagent-task-v1\nseed={seed}\nnonce={nonce}");
    let digest = Sha256::digest(material.as_bytes());
    const ALPHABET: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    const SPACE: u32 = 36_u32.pow(6);
    let mut value =
        u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) % SPACE;
    let mut output = [b'0'; 6];
    for index in (0..output.len()).rev() {
        output[index] = ALPHABET[(value % 36) as usize];
        value /= 36;
    }
    String::from_utf8(output.to_vec()).expect("task alphabet is valid UTF-8")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_public_ids_are_stable_and_six_chars() {
        let seed = Uuid::parse_str("11111111-1111-1111-1111-111111111111").unwrap();
        let first = task_public_id_candidate(seed, 0);
        assert_eq!(first.len(), 6);
        assert!(first.chars().all(|value| value.is_ascii_lowercase() || value.is_ascii_digit()));
        assert_eq!(first, task_public_id_candidate(seed, 0));
        assert_ne!(first, task_public_id_candidate(seed, 1));
    }

    #[test]
    fn update_request_distinguishes_null_from_omitted() {
        let omitted: UpdateTaskRequest = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(omitted.due_at.is_none());
        let cleared: UpdateTaskRequest =
            serde_json::from_value(serde_json::json!({"due_at": null})).unwrap();
        assert_eq!(cleared.due_at, Some(None));
    }
}
