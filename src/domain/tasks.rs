use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::serde_defaults::deserialize_some;

pub const MAX_TASK_TITLE_CHARS: usize = 200;
pub const MAX_TASK_NOTES_CHARS: usize = 20_000;
pub const MAX_TASK_INSTRUCTION_CHARS: usize = 100_000;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AssistantTaskStatus {
    Open,
    Done,
}

impl AssistantTaskStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Done => "done",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "open" => Some(Self::Open),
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
    Automatic,
    Today,
    Inbox,
    Done,
    All,
}

impl AssistantTaskView {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "automatic" => Some(Self::Automatic),
            "today" => Some(Self::Today),
            "inbox" => Some(Self::Inbox),
            "done" => Some(Self::Done),
            "all" => Some(Self::All),
            _ => None,
        }
    }
}

/// Saving a timing rule schedules the task. The service owns the timer state.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskSchedule {
    pub rule: TaskRule,
    #[serde(default)]
    pub enabled: bool,
    pub conversation_id: Option<Uuid>,
    pub notify_channel_id: Option<Uuid>,
    #[serde(default, skip_deserializing)]
    pub next_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TaskRule {
    Once {
        at: DateTime<Utc>,
    },
    Cron {
        expression: String,
        timezone: String,
    },
    Interval {
        seconds: u64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AssistantTask {
    #[serde(skip_serializing)]
    pub id: Uuid,
    pub seq: i64,
    #[serde(default)]
    pub schedule: Option<TaskSchedule>,
    pub title: String,
    pub notes: String,
    pub status: AssistantTaskStatus,
    pub source: AssistantTaskSource,
    pub source_conversation_id: Option<Uuid>,
    pub source_channel_id: Option<Uuid>,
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
    #[serde(skip_serializing)]
    pub task_id: Uuid,
    pub agent_id: Uuid,
    pub group_id: Option<Uuid>,
    pub conversation_id: Uuid,
    pub status: String,
    pub instruction: String,
    pub trigger_type: String,
    pub output_preview: Option<String>,
    pub notify_channel_id: Option<Uuid>,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AssistantTaskSummary {
    pub automatic: usize,
    pub open: usize,
    pub done: usize,
    pub total: usize,
    pub today: usize,
    pub added_today: usize,
    pub completed_today: usize,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateTaskRequest {
    pub schedule: Option<TaskSchedule>,
    pub title: String,
    #[serde(default)]
    pub notes: String,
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
    pub source: AssistantTaskSource,
    pub source_conversation_id: Option<Uuid>,
    pub source_channel_id: Option<Uuid>,
    pub executor_agent_id: Option<Uuid>,
    pub executor_group_id: Option<Uuid>,
    pub default_instruction: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct UpdateTaskRequest {
    #[serde(default, deserialize_with = "deserialize_some")]
    pub schedule: Option<Option<TaskSchedule>>,
    #[serde(default)]
    pub complete_occurrence: bool,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub status: Option<AssistantTaskStatus>,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_rejects_the_legacy_doing_status() {
        let request = serde_json::json!({"status": "doing"});
        assert!(serde_json::from_value::<UpdateTaskRequest>(request).is_err());
    }

    #[test]
    fn update_request_distinguishes_null_from_omitted() {
        let omitted: UpdateTaskRequest = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(omitted.executor_agent_id.is_none());
        let cleared: UpdateTaskRequest =
            serde_json::from_value(serde_json::json!({"executor_agent_id": null})).unwrap();
        assert_eq!(cleared.executor_agent_id, Some(None));
    }
}
