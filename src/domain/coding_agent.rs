use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const DEFAULT_CODING_AGENT_TIMEOUT_SECONDS: u64 = 900;
pub const MIN_CODING_AGENT_TIMEOUT_SECONDS: u64 = 60;
pub const MAX_CODING_AGENT_TIMEOUT_SECONDS: u64 = 3_600;
pub const MAX_CODING_AGENT_SELECTOR_CHARS: usize = 512;

fn default_coding_agent_timeout_seconds() -> u64 {
    DEFAULT_CODING_AGENT_TIMEOUT_SECONDS
}

/// Permission mode forwarded to T3 Code. T3 keeps the final authority and may
/// still reject an escalation requested by an external MCP caller.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CodingAgentRuntimeMode {
    #[default]
    ApprovalRequired,
    FullAccess,
}

impl CodingAgentRuntimeMode {
    pub fn as_t3_str(&self) -> &'static str {
        match self {
            Self::ApprovalRequired => "approval-required",
            Self::FullAccess => "full-access",
        }
    }
}

/// Effective configuration for the built-in T3 Code tools.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CodingAgentToolConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_server_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_instance_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub model_options: std::collections::BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub runtime_mode: CodingAgentRuntimeMode,
    /// A second, explicit opt-in is required before WeiAgent may ask T3 for
    /// full host access. Supervised approval remains the default.
    #[serde(default)]
    pub allow_full_access: bool,
    #[serde(default = "default_coding_agent_timeout_seconds")]
    pub timeout_seconds: u64,
}

impl CodingAgentToolConfig {
    pub fn is_enabled(&self) -> bool {
        self.enabled && self.mcp_server_id.is_some()
    }
}

impl Default for CodingAgentToolConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            mcp_server_id: None,
            project_id: None,
            provider_instance_id: None,
            model: None,
            model_options: Default::default(),
            runtime_mode: CodingAgentRuntimeMode::ApprovalRequired,
            allow_full_access: false,
            timeout_seconds: DEFAULT_CODING_AGENT_TIMEOUT_SECONDS,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CodingAgentToolOverrides {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_server_id: Option<Uuid>,
    /// Missing inherits the global value; null explicitly uses automatic selection.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_selection_override"
    )]
    pub project_id: Option<Option<String>>,
    /// Missing inherits the global value; null explicitly uses automatic selection.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_selection_override"
    )]
    pub provider_instance_id: Option<Option<String>>,
    /// Missing inherits the global value; null explicitly uses automatic selection.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_selection_override"
    )]
    pub model: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_options: Option<std::collections::BTreeMap<String, serde_json::Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_mode: Option<CodingAgentRuntimeMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_full_access: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_seconds: Option<u64>,
}

fn deserialize_selection_override<'de, D>(
    deserializer: D,
) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}

impl CodingAgentToolOverrides {
    pub fn is_empty(&self) -> bool {
        self.enabled.is_none()
            && self.mcp_server_id.is_none()
            && self.project_id.is_none()
            && self.provider_instance_id.is_none()
            && self.model.is_none()
            && self.model_options.is_none()
            && self.runtime_mode.is_none()
            && self.allow_full_access.is_none()
            && self.timeout_seconds.is_none()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CodingAgentProject {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub workspace_root: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CodingAgentModel {
    pub id: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub options: Vec<serde_json::Value>,
    #[serde(default)]
    pub favorite: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CodingAgentProvider {
    pub provider_instance_id: String,
    pub driver_kind: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub models: Vec<CodingAgentModel>,
    #[serde(default)]
    pub omitted_models: u64,
    #[serde(default)]
    pub constraints: Vec<String>,
    #[serde(default)]
    pub runtime_modes: Vec<String>,
    #[serde(default)]
    pub can_run_child_task: bool,
    #[serde(default)]
    pub can_run_cross_provider_child_task: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CodingAgentCapabilities {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub providers_url: Option<String>,
    #[serde(default)]
    pub projects: Vec<CodingAgentProject>,
    #[serde(default)]
    pub providers: Vec<CodingAgentProvider>,
    #[serde(default)]
    pub inherited_provider_instance_id: Option<String>,
    #[serde(default)]
    pub inherited_model: Option<String>,
    #[serde(default)]
    pub runtime_mode: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CodingAgentThreadBinding {
    pub conversation_id: Uuid,
    pub mcp_server_id: Uuid,
    pub project_id: String,
    pub thread_id: String,
    pub title: String,
    #[serde(default)]
    pub last_run_id: Option<String>,
    #[serde(default)]
    pub last_status: Option<String>,
}

/// Result of probing the local T3 Code installation and its managed process.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct T3CodeRuntimeStatus {
    pub installed: bool,
    #[serde(default)]
    pub executable: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    pub running: bool,
    /// True when WeiAgent started the process and can stop it again.
    pub managed: bool,
    #[serde(default)]
    pub pid: Option<u32>,
    pub web_url: String,
    pub mcp_url: String,
    pub access_url: String,
    pub providers_url: String,
    pub log_path: String,
    #[serde(default)]
    pub last_error: Option<String>,
    /// Latest release advertised by the upstream T3 Code release channel.
    #[serde(default)]
    pub latest_version: Option<String>,
    /// True when `version` is older than `latest_version`.
    #[serde(default)]
    pub update_available: bool,
    /// One-time browser pairing URL printed by T3 Code when it starts.
    #[serde(default)]
    pub pairing_available: bool,
    #[serde(default, skip_serializing)]
    pub pairing_url: Option<String>,
    /// One-time browser pairing token printed by T3 Code when it starts.
    #[serde(default, skip_serializing)]
    pub pairing_token: Option<String>,
    pub install_supported: bool,
    pub install_hint: String,
}

/// One local coding-agent CLI that T3 Code can drive.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CodingAgentVendorStatus {
    pub driver_kind: String,
    pub display_name: String,
    pub installed: bool,
    #[serde(default)]
    pub executable: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub latest_version: Option<String>,
    #[serde(default)]
    pub update_available: bool,
    /// `path`, `t3_managed` or `vscode`.
    #[serde(default)]
    pub source: Option<String>,
    /// `signed_in`, `signed_out`, `unknown` or `not_installed`.
    pub login_state: String,
    #[serde(default)]
    pub login_detail: Option<String>,
    /// True when WeiAgent can launch the CLI's own sign-in flow.
    #[serde(default)]
    pub login_supported: bool,
    /// Human-readable sign-in command or hint for this client.
    #[serde(default)]
    pub login_command: Option<String>,
    /// True when WeiAgent can clear the CLI's stored credentials.
    #[serde(default)]
    pub logout_supported: bool,
    pub install_supported: bool,
    pub install_hint: String,
    pub docs_url: String,
}

/// A user-triggered install/update operation running in the background.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CodingAgentRuntimeOperation {
    /// `install_t3`, `update_t3`, `install_provider`, `login_provider` or
    /// `logout_provider`.
    pub kind: String,
    #[serde(default)]
    pub provider: Option<String>,
    pub message: String,
    pub started_at: String,
    pub in_progress: bool,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CodingAgentRuntimeStatus {
    pub platform: String,
    pub supported: bool,
    pub t3_code: T3CodeRuntimeStatus,
    #[serde(default)]
    pub providers: Vec<CodingAgentVendorStatus>,
    #[serde(default)]
    pub operation: Option<CodingAgentRuntimeOperation>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CodingAgentThread {
    pub id: String,
    pub project_id: String,
    pub title: String,
    pub status: String,
    #[serde(default)]
    pub provider_instance_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub runtime_mode: Option<String>,
    #[serde(default)]
    pub link: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CodingAgentLogTail {
    pub path: String,
    pub lines: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn selection_overrides_distinguish_inherit_auto_and_explicit_values() {
        let defaults = crate::domain::AgentToolsConfig {
            coding_agent: CodingAgentToolConfig {
                project_id: Some("global-project".into()),
                provider_instance_id: Some("codex".into()),
                model: Some("global-model".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        let inherited: crate::domain::AgentToolsOverrides =
            serde_json::from_value(json!({})).unwrap();
        assert_eq!(
            inherited.apply_to(&defaults).coding_agent.project_id,
            Some("global-project".into())
        );
        let automatic: crate::domain::AgentToolsOverrides = serde_json::from_value(json!({"coding_agent": {"project_id": null, "provider_instance_id": null, "model": null}})).unwrap();
        assert_eq!(automatic.apply_to(&defaults).coding_agent.project_id, None);
        assert_eq!(
            automatic
                .apply_to(&defaults)
                .coding_agent
                .provider_instance_id,
            None
        );
        assert_eq!(automatic.apply_to(&defaults).coding_agent.model, None);
        let serialized = serde_json::to_value(&automatic).unwrap();
        assert!(
            serialized["coding_agent"]
                .get("project_id")
                .unwrap()
                .is_null()
        );
        let reread: crate::domain::AgentToolsOverrides =
            serde_json::from_value(serialized).unwrap();
        assert_eq!(reread.coding_agent, automatic.coding_agent);
        let switched: crate::domain::AgentToolsOverrides =
            serde_json::from_value(json!({"coding_agent": {"provider_instance_id": "claude"}}))
                .unwrap();
        assert_eq!(switched.apply_to(&defaults).coding_agent.model, None);
        let explicit: CodingAgentToolOverrides =
            serde_json::from_value(json!({"project_id": "local"})).unwrap();
        assert_eq!(explicit.project_id, Some(Some("local".into())));
    }
}

/// Durable work, distinct from the conversation's most recently selected thread.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CodingDelegation {
    pub id: Uuid,
    pub conversation_id: Uuid,
    pub agent_id: Uuid,
    pub message_id: Uuid,
    #[serde(default)]
    pub queued_turn: bool,
    #[serde(default)]
    pub attachments: Vec<String>,
    /// Only set when attachment preparation failed before any thread submission.
    #[serde(default)]
    pub attachments_not_submitted: bool,
    #[serde(default)]
    pub notice_id: Option<Uuid>,
    pub server_id: Uuid,
    pub project: CodingAgentProject,
    pub title: String,
    pub task: String,
    pub selection: serde_json::Value,
    pub runtime_mode: String,
    pub thread_id: Option<String>,
    pub run_id: Option<String>,
    pub link: Option<String>,
    pub status: String,
    pub requests: Vec<serde_json::Value>,
    pub progress: Option<String>,
    pub result: Option<String>,
    pub error: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    pub notified: bool,
    pub revision: u64,
}
impl CodingDelegation {
    pub fn can_retry_attachments(&self) -> bool {
        self.attachments_not_submitted && self.status == "failed" && self.run_id.is_none()
    }

    pub fn terminal(&self) -> bool {
        matches!(
            self.status.as_str(),
            "completed" | "failed" | "cancelled" | "interrupted" | "rolled_back"
        )
    }
}
