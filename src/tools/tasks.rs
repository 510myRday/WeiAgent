use async_trait::async_trait;
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    domain::{
        AgentToolsConfig, AssistantTask, AssistantTaskSource, AssistantTaskStatus,
        AssistantTaskView, NewAssistantTask, UpdateTaskRequest,
    },
    tools::registry::{AgentTool, ToolExecutionContext},
};

pub const TASK_CREATE_TOOL_NAME: &str = "task_create";
pub const TASK_LIST_TOOL_NAME: &str = "task_list";
pub const TASK_GET_TOOL_NAME: &str = "task_get";
pub const TASK_UPDATE_TOOL_NAME: &str = "task_update";

pub struct TaskCreateTool;
pub struct TaskListTool;
pub struct TaskGetTool;
pub struct TaskUpdateTool;

const TASK_TOOL_COMMON_NOTE: &str = "These tools operate on the user's personal task inbox. Only create a task when the user explicitly asks to remember, remind, schedule, or add a task. Never mark a task done: the user confirms completion.";

fn completed(stdout: String) -> crate::domain::ToolResult {
    crate::domain::ToolResult::Completed {
        stdout,
        stderr: String::new(),
        exit_code: 0,
        duration_ms: 0,
        runtime: Some("builtin_task_memory".to_string()),
        cwd: None,
        output_cursor: 0,
        structured_content: None,
        is_error: false,
    }
}

fn error(message: impl Into<String>) -> crate::domain::ToolResult {
    crate::domain::ToolResult::Error {
        message: message.into(),
    }
}

fn task_json(task: &AssistantTask) -> Value {
    json!({
        "id": task.public_id,
        "title": task.title,
        "status": task.status.as_str(),
        "due_at": task.due_at.map(|value| value.to_rfc3339()),
        "remind_at": task.remind_at.map(|value| value.to_rfc3339()),
        "notes": task.notes,
        "source": task.source.as_str(),
        "created_at": task.created_at.to_rfc3339(),
    })
}

/// Accept RFC3339, local `YYYY-MM-DD HH:MM[:SS]`, `YYYY-MM-DDTHH:MM[:SS]`,
/// and date-only values (`YYYY-MM-DD`). Date-only due dates mean end of day;
/// date-only reminder times mean 09:00 local time.
fn parse_local_time(value: &str, date_only_hour: u32, date_only_minute: u32) -> Result<DateTime<Utc>, String> {
    let value = value.trim();
    if value.is_empty() {
        return Err("time cannot be empty".to_string());
    }
    if let Ok(parsed) = DateTime::parse_from_rfc3339(value) {
        return Ok(parsed.with_timezone(&Utc));
    }
    for format in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M"] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(value, format) {
            return Local
                .from_local_datetime(&naive)
                .single()
                .map(|value| value.with_timezone(&Utc))
                .ok_or_else(|| "local time is ambiguous or invalid".to_string());
        }
    }
    if let Ok(date) = NaiveDate::parse_from_str(value, "%Y-%m-%d") {
        let naive = date
            .and_hms_opt(date_only_hour, date_only_minute, 0)
            .ok_or_else(|| "invalid time".to_string())?;
        return Local
            .from_local_datetime(&naive)
            .single()
            .map(|value| value.with_timezone(&Utc))
            .ok_or_else(|| "local time is ambiguous or invalid".to_string());
    }
    Err(format!(
        "unrecognized time '{value}'; use RFC3339 or local 'YYYY-MM-DD HH:MM'"
    ))
}

#[derive(Debug, Deserialize)]
struct CreateArgs {
    title: String,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    due_at: Option<String>,
    #[serde(default)]
    remind_at: Option<String>,
    #[serde(default)]
    default_instruction: Option<String>,
}

#[async_trait]
impl AgentTool for TaskCreateTool {
    fn definition(&self, _config: &AgentToolsConfig) -> crate::llm::types::ToolDefinition {
        crate::tools::registry::tool_definition(
            TASK_CREATE_TOOL_NAME,
            &format!(
                "Add an item to the user's personal task inbox. Use this only when the user explicitly asks to remember, remind, schedule, or add a task. {TASK_TOOL_COMMON_NOTE}"
            ),
            json!({
                "type": "object",
                "properties": {
                    "title": {"type": "string", "minLength": 1, "maxLength": 200, "description": "Short actionable task title."},
                    "notes": {"type": "string", "maxLength": 20000, "description": "Optional details, context, or checklist."},
                    "due_at": {"type": "string", "description": "Optional deadline. RFC3339 or local 'YYYY-MM-DD HH:MM'."},
                    "remind_at": {"type": "string", "description": "Optional reminder time. RFC3339 or local 'YYYY-MM-DD HH:MM'."},
                    "default_instruction": {"type": "string", "maxLength": 10000, "description": "Optional instructions for the agent if the user later asks AI to execute this task."}
                },
                "required": ["title"],
                "additionalProperties": false
            }),
        )
    }

    fn is_enabled(&self, config: &AgentToolsConfig) -> bool {
        config.task_memory.enabled
    }

    async fn execute(&self, arguments: Value, context: ToolExecutionContext) -> crate::domain::ToolResult {
        let args: CreateArgs = match serde_json::from_value(arguments) {
            Ok(args) => args,
            Err(parse_error) => return error(format!("invalid task_create arguments: {parse_error}")),
        };
        let due_at = match args.due_at.as_deref() {
            Some(value) => match parse_local_time(value, 23, 59) {
                Ok(value) => Some(value),
                Err(message) => return error(message),
            },
            None => None,
        };
        let remind_at = match args.remind_at.as_deref() {
            Some(value) => match parse_local_time(value, 9, 0) {
                Ok(value) => Some(value),
                Err(message) => return error(message),
            },
            None => None,
        };
        let task = context
            .store
            .create_task(NewAssistantTask {
                title: args.title,
                notes: args.notes.unwrap_or_default(),
                due_at,
                remind_at,
                source: AssistantTaskSource::Agent,
                source_conversation_id: Some(context.conversation_id),
                source_channel_id: None,
                executor_agent_id: None,
                default_instruction: args.default_instruction.unwrap_or_default(),
            })
            .await;
        match task {
            Ok(task) => completed(
                json!({
                    "ok": true,
                    "task": task_json(&task),
                    "message": "Task added to the user's inbox. It stays open until the user confirms completion."
                })
                .to_string(),
            ),
            Err(task_error) => error(task_error.to_string()),
        }
    }
}

#[derive(Debug, Deserialize)]
struct ListArgs {
    #[serde(default)]
    view: Option<String>,
    #[serde(default)]
    search: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[async_trait]
impl AgentTool for TaskListTool {
    fn definition(&self, _config: &AgentToolsConfig) -> crate::llm::types::ToolDefinition {
        crate::tools::registry::tool_definition(
            TASK_LIST_TOOL_NAME,
            &format!(
                "List items in the user's personal task inbox. Views: today, inbox (open and doing), done, all. {TASK_TOOL_COMMON_NOTE}"
            ),
            json!({
                "type": "object",
                "properties": {
                    "view": {"type": "string", "enum": ["today", "inbox", "done", "all"], "description": "Which slice to list. Defaults to inbox."},
                    "search": {"type": "string", "description": "Optional keyword match against title and notes."},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 50, "description": "Maximum items. Defaults to 20."}
                },
                "additionalProperties": false
            }),
        )
    }

    fn is_enabled(&self, config: &AgentToolsConfig) -> bool {
        config.task_memory.enabled
    }

    async fn execute(&self, arguments: Value, context: ToolExecutionContext) -> crate::domain::ToolResult {
        let args: ListArgs = match serde_json::from_value(arguments) {
            Ok(args) => args,
            Err(parse_error) => return error(format!("invalid task_list arguments: {parse_error}")),
        };
        let view = match args.view.as_deref().unwrap_or("inbox") {
            "today" => AssistantTaskView::Today,
            "inbox" => AssistantTaskView::Inbox,
            "done" => AssistantTaskView::Done,
            "all" => AssistantTaskView::All,
            other => return error(format!("unknown task view '{other}'")),
        };
        let limit = args.limit.unwrap_or(20).clamp(1, 50);
        match context
            .store
            .list_tasks(view, args.search, limit, 0)
            .await
        {
            Ok(tasks) => {
                let summary = context.store.task_summary().await.ok();
                completed(
                    json!({
                        "ok": true,
                        "view": args.view.unwrap_or_else(|| "inbox".to_string()),
                        "count": tasks.len(),
                        "tasks": tasks.iter().map(task_json).collect::<Vec<_>>(),
                        "summary": summary.map(|value| json!({
                            "open": value.open,
                            "doing": value.doing,
                            "overdue": value.overdue,
                            "due_today": value.due_today,
                            "added_today": value.added_today,
                            "completed_today": value.completed_today,
                        })),
                    })
                    .to_string(),
                )
            }
            Err(task_error) => error(task_error.to_string()),
        }
    }
}

#[derive(Debug, Deserialize)]
struct GetArgs {
    id: String,
}

#[async_trait]
impl AgentTool for TaskGetTool {
    fn definition(&self, _config: &AgentToolsConfig) -> crate::llm::types::ToolDefinition {
        crate::tools::registry::tool_definition(
            TASK_GET_TOOL_NAME,
            "Read one task from the user's personal task inbox by its six-character id or UUID.",
            json!({
                "type": "object",
                "properties": {
                    "id": {"type": "string", "description": "Six-character task id such as abc123, with or without '#'."}
                },
                "required": ["id"],
                "additionalProperties": false
            }),
        )
    }

    fn is_enabled(&self, config: &AgentToolsConfig) -> bool {
        config.task_memory.enabled
    }

    async fn execute(&self, arguments: Value, context: ToolExecutionContext) -> crate::domain::ToolResult {
        let args: GetArgs = match serde_json::from_value(arguments) {
            Ok(args) => args,
            Err(parse_error) => return error(format!("invalid task_get arguments: {parse_error}")),
        };
        match context.store.find_task(&args.id).await {
            Ok(task) => completed(json!({"ok": true, "task": task_json(&task)}).to_string()),
            Err(task_error) => error(task_error.to_string()),
        }
    }
}

#[derive(Debug, Deserialize)]
struct UpdateArgs {
    id: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    due_at: Option<String>,
    #[serde(default)]
    remind_at: Option<String>,
    #[serde(default)]
    clear_due_at: bool,
    #[serde(default)]
    clear_remind_at: bool,
    #[serde(default)]
    status: Option<String>,
}

#[async_trait]
impl AgentTool for TaskUpdateTool {
    fn definition(&self, _config: &AgentToolsConfig) -> crate::llm::types::ToolDefinition {
        crate::tools::registry::tool_definition(
            TASK_UPDATE_TOOL_NAME,
            &format!(
                "Update a task's title, notes, due time, reminder time, or status. Status may only be open or doing; never mark a task done because the user must confirm completion. {TASK_TOOL_COMMON_NOTE}"
            ),
            json!({
                "type": "object",
                "properties": {
                    "id": {"type": "string", "description": "Six-character task id such as abc123, with or without '#'."},
                    "title": {"type": "string", "minLength": 1, "maxLength": 200},
                    "notes": {"type": "string", "maxLength": 20000},
                    "due_at": {"type": "string", "description": "RFC3339 or local 'YYYY-MM-DD HH:MM'."},
                    "remind_at": {"type": "string", "description": "RFC3339 or local 'YYYY-MM-DD HH:MM'."},
                    "clear_due_at": {"type": "boolean", "description": "Remove the deadline. Do not combine with due_at."},
                    "clear_remind_at": {"type": "boolean", "description": "Remove the reminder. Do not combine with remind_at."},
                    "status": {"type": "string", "enum": ["open", "doing"], "description": "Only open or doing. Completion belongs to the user."}
                },
                "required": ["id"],
                "additionalProperties": false
            }),
        )
    }

    fn is_enabled(&self, config: &AgentToolsConfig) -> bool {
        config.task_memory.enabled
    }

    async fn execute(&self, arguments: Value, context: ToolExecutionContext) -> crate::domain::ToolResult {
        let args: UpdateArgs = match serde_json::from_value(arguments) {
            Ok(args) => args,
            Err(parse_error) => return error(format!("invalid task_update arguments: {parse_error}")),
        };
        if args.title.is_none()
            && args.notes.is_none()
            && args.due_at.is_none()
            && args.remind_at.is_none()
            && !args.clear_due_at
            && !args.clear_remind_at
            && args.status.is_none()
        {
            return error("task_update requires at least one field to change");
        }
        if args.due_at.is_some() && args.clear_due_at {
            return error("task_update cannot set and clear due_at at the same time");
        }
        if args.remind_at.is_some() && args.clear_remind_at {
            return error("task_update cannot set and clear remind_at at the same time");
        }
        let status = match args.status.as_deref() {
            None => None,
            Some("open") => Some(AssistantTaskStatus::Open),
            Some("doing") => Some(AssistantTaskStatus::Doing),
            Some("done") => {
                return error(
                    "AI cannot complete a task. Ask the user to confirm completion in the UI or with /done.",
                )
            }
            Some(other) => return error(format!("unknown task status '{other}'")),
        };
        let due_at = if args.clear_due_at {
            Some(None)
        } else {
            match args.due_at.as_deref() {
                None => None,
                Some(value) => match parse_local_time(value, 23, 59) {
                    Ok(value) => Some(Some(value)),
                    Err(message) => return error(message),
                },
            }
        };
        let remind_at = if args.clear_remind_at {
            Some(None)
        } else {
            match args.remind_at.as_deref() {
                None => None,
                Some(value) => match parse_local_time(value, 9, 0) {
                    Ok(value) => Some(Some(value)),
                    Err(message) => return error(message),
                },
            }
        };
        let task = match context.store.find_task(&args.id).await {
            Ok(task) => task,
            Err(task_error) => return error(task_error.to_string()),
        };
        match context
            .store
            .update_task(
                task.id,
                UpdateTaskRequest {
                    title: args.title,
                    notes: args.notes,
                    status,
                    due_at,
                    remind_at,
                    executor_agent_id: None,
                    default_instruction: None,
                },
            )
            .await
        {
            Ok(task) => completed(json!({"ok": true, "task": task_json(&task)}).to_string()),
            Err(task_error) => error(task_error.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{
        domain::{AgentToolsConfig, CreateConversationRequest, ToolResult},
        storage::Store,
        tools::{approval::ApprovalManager, terminal::TerminalManager},
    };

    async fn context() -> (tempfile::TempDir, Arc<Store>, ToolExecutionContext) {
        let root = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::new(root.path()).await.unwrap());
        let agent = store.list_agents().await.unwrap().into_iter().next().unwrap();
        let conversation = store
            .create_conversation(agent.id, CreateConversationRequest { title: None })
            .await
            .unwrap();
        let logger = Arc::new(crate::storage::LlmLogger::new(&store.data_dir, false).unwrap());
        let context = ToolExecutionContext {
            agent_id: agent.id,
            conversation_id: conversation.id,
            call_id: "task-tool-test".to_string(),
            tools_config: AgentToolsConfig::default(),
            store: store.clone(),
            terminal_manager: TerminalManager::new_for_tests(),
            approval_manager: Arc::new(ApprovalManager::new()),
            event_sender: None,
            web_search_provenance: Default::default(),
            supports_multimodal: false,
            llm_registry: Arc::new(crate::llm::registry::DefaultLlmRegistry::new(logger)),
            mcp_manager: Arc::new(crate::tools::mcp::McpManager::new_for_tests(store.clone())),
        };
        (root, store, context)
    }

    fn completed_json(result: ToolResult) -> serde_json::Value {
        let ToolResult::Completed { stdout, .. } = result else {
            panic!("expected completed task tool result");
        };
        serde_json::from_str(&stdout).unwrap()
    }

    #[tokio::test]
    async fn task_tools_create_update_and_clear_reminders_without_completing() {
        let (_root, store, context) = context().await;
        let created = completed_json(
            TaskCreateTool
                .execute(
                    json!({
                        "title": "Prepare the launch notes",
                        "notes": "Remember the checklist",
                        "due_at": "2030-01-02 18:00",
                        "remind_at": "2030-01-02 09:00"
                    }),
                    context.clone(),
                )
                .await,
        );
        let public_id = created["task"]["id"].as_str().unwrap().to_string();
        assert!(created["task"]["remind_at"].as_str().is_some());

        let updated = completed_json(
            TaskUpdateTool
                .execute(
                    json!({"id": public_id, "clear_remind_at": true, "status": "doing"}),
                    context.clone(),
                )
                .await,
        );
        assert_eq!(updated["task"]["status"], "doing");
        assert!(updated["task"]["remind_at"].is_null());

        let blocked = TaskUpdateTool
            .execute(json!({"id": public_id, "status": "done"}), context)
            .await;
        assert!(matches!(blocked, ToolResult::Error { .. }));
        let task = store.find_task(&public_id).await.unwrap();
        assert_eq!(task.status, AssistantTaskStatus::Doing);
    }
}
