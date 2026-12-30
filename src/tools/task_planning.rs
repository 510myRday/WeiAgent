use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    domain::{AgentToolsConfig, TaskPlan, TaskPlanItem, TaskPlanItemStatus, ToolResult},
    tools::registry::{AgentTool, ToolExecutionContext},
};

pub const TASK_PLANNING_TOOL_NAME: &str = "task_planning";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TaskPlanningAction {
    Create,
    SetStatus,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum TaskPlanItemSelector {
    Single(usize),
    Multiple(Vec<usize>),
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
struct TaskPlanningArgs {
    action: TaskPlanningAction,
    #[serde(default)]
    explanation: Option<String>,
    #[serde(default)]
    plan: Vec<TaskPlanItem>,
    #[serde(default, alias = "planningId")]
    planning_id: Option<String>,
    #[serde(default)]
    item: Option<TaskPlanItemSelector>,
    #[serde(default)]
    status: Option<TaskPlanItemStatus>,
}

pub struct TaskPlanningTool;

#[async_trait]
impl AgentTool for TaskPlanningTool {
    fn definition(&self, _config: &AgentToolsConfig) -> crate::llm::types::ToolDefinition {
        super::registry::tool_definition(
            TASK_PLANNING_TOOL_NAME,
            "Manage the active plan for this conversation. Before using any other tool that requires planning_id, use the active plan or create one, even for a single step. For action=create, send explanation and plan without planning_id. Wait for the result and use the returned planning_id while active. For action=set_status, include planning_id, item and status. Complete steps in order. A batch must include every earlier unfinished step through the last requested step. Completing the final step deactivates the plan.",
            json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["create", "set_status"],
                        "description": "Plan operation: create a new plan or update the status of one or more existing tasks."
                    },
                    "explanation": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 4000,
                        "description": "Required when action is create. Clearly describe the user's requirements, task objective, expected completion criteria, and key constraints. Write a specific, high-quality explanation because it is retained and reused in later task summaries."
                    },
                    "plan": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 50,
                        "description": "Required for create. Set the first step to in_progress and every later step to pending.",
                        "items": {
                            "type": "object",
                            "additionalProperties": false,
                            "required": ["step", "status"],
                            "properties": {
                                "step": {
                                    "type": "string",
                                    "minLength": 1,
                                    "maxLength": 500,
                                    "description": "A concise actionable task description."
                                },
                                "status": {
                                    "type": "string",
                                    "enum": ["pending", "in_progress", "completed"],
                                    "description": "Task state. At most one task may be in_progress."
                                }
                            }
                        }
                    },
                    "planning_id": {
                        "type": "string",
                        "pattern": "^[0-9a-z]{6}$",
                        "description": "For set_status, use the active plan ID from this conversation (six lowercase letters or digits). Omit for create."
                    },
                    "item": {
                        "oneOf": [
                            {
                                "type": "integer",
                                "minimum": 1,
                                "description": "A 1-based task index as a JSON number, for example 1. Do not quote it as a string."
                            },
                            {
                                "type": "array",
                                "minItems": 1,
                                "uniqueItems": true,
                                "items": {
                                    "type": "integer",
                                    "minimum": 1
                                },
                                "description": "A non-empty array of 1-based task indexes as JSON numbers, for example [1, 2]. Do not quote the indexes as strings."
                            },
                            {
                                "type": "string",
                                "description": "Compatibility form: a decimal task index such as \"1\", or a JSON array string such as \"[1, 2]\". Prefer a JSON number or array."
                            }
                        ],
                        "description": "A 1-based task index or an array of indexes. Arrays let set_status update multiple tasks in one call. Prefer a JSON integer or array; numeric strings and JSON-encoded arrays are accepted for compatibility."
                    },
                    "status": {
                        "type": "string",
                        "enum": ["pending", "in_progress", "completed"],
                        "description": "New status for the selected task. When setting completed, tasks must be completed in order. You may provide a contiguous array such as [1, 2]; an incomplete task between the current and requested task makes the update invalid."
                    }
                },
                "required": ["action"],
                "oneOf": [
                    {
                        "properties": {
                            "action": {"enum": ["create"]}
                        },
                        "required": ["action", "explanation", "plan"]
                    },
                    {
                        "properties": {
                            "action": {"enum": ["set_status"]}
                        },
                        "required": ["action", "planning_id", "item", "status"]
                    }
                ],
                "additionalProperties": false
            }),
        )
    }

    fn is_enabled(&self, config: &AgentToolsConfig) -> bool {
        config.task_planning.enabled
    }

    async fn execute(&self, arguments: Value, context: ToolExecutionContext) -> ToolResult {
        let args = match parse_task_planning_args(arguments) {
            Ok(args) => args,
            Err(message) => return ToolResult::Error { message },
        };
        match args.action {
            TaskPlanningAction::Create => {
                let Some(explanation) = args
                    .explanation
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                else {
                    return ToolResult::Error {
                        message: "task_planning create requires a clear, non-empty explanation describing the user's requirements, objective, completion criteria, and key constraints".to_string(),
                    };
                };
                if let Err(message) = validate_plan(&args.plan) {
                    return ToolResult::Error { message };
                }
                if let Err(message) = validate_initial_plan(&args.plan) {
                    return ToolResult::Error { message };
                }
                match context
                    .store
                    .create_task_plan(
                        context.conversation_id,
                        Some(explanation.to_string()),
                        args.plan,
                    )
                    .await
                {
                    Ok(plan) if plan_all_completed(&plan.plan) => match context
                        .store
                        .deactivate_task_plan(context.conversation_id, Some(plan.planning_id))
                        .await
                    {
                        Ok(_) => completed_plan_result("Plan completed", &plan),
                        Err(error) => ToolResult::Error {
                            message: error.to_string(),
                        },
                    },
                    Ok(plan) => plan_result("Plan created", &plan),
                    Err(error) => ToolResult::Error {
                        message: error.to_string(),
                    },
                }
            }
            TaskPlanningAction::SetStatus => {
                let provided_planning_id = args
                    .planning_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty());
                let active_plan = match context.store.read_task_plan(context.conversation_id).await
                {
                    Ok(active_plan) => active_plan,
                    Err(error) => {
                        return ToolResult::Error {
                            message: error.to_string(),
                        };
                    }
                };
                let (planning_id, mut plan) = match (provided_planning_id, active_plan) {
                    (Some(value), Some(plan)) if value == plan.public_id() => {
                        (plan.planning_id, plan)
                    }
                    (Some(value), Some(plan)) => match Uuid::parse_str(value)
                        .ok()
                        .filter(|value| *value == plan.planning_id)
                    {
                        Some(planning_id) => (planning_id, plan),
                        None => return plan_identity_blocked(provided_planning_id, Some(&plan)),
                    },
                    (provided_planning_id, active_plan) => {
                        return plan_identity_blocked(provided_planning_id, active_plan.as_ref());
                    }
                };
                let Some(status) = args.status else {
                    return ToolResult::Error {
                        message: "task_planning set_status requires status".to_string(),
                    };
                };
                let items = match normalize_item_indexes(args.item.as_ref(), "set_status") {
                    Ok(items) => items,
                    Err(message) => return ToolResult::Error { message },
                };
                if let Err(message) = validate_item_indexes(&items, plan.plan.len()) {
                    return ToolResult::Error { message };
                }
                if status == TaskPlanItemStatus::Completed
                    && let Err(message) = validate_completed_item_order(&plan.plan, &items)
                {
                    return ToolResult::Error { message };
                }
                let last_item = items.iter().copied().max().unwrap_or_default();
                for item in &items {
                    plan.plan[*item - 1].status = status.clone();
                }
                if status == TaskPlanItemStatus::Completed
                    && !plan
                        .plan
                        .iter()
                        .any(|entry| entry.status == TaskPlanItemStatus::InProgress)
                    && let Some(next) = plan
                        .plan
                        .iter_mut()
                        .skip(last_item)
                        .find(|entry| entry.status == TaskPlanItemStatus::Pending)
                {
                    next.status = TaskPlanItemStatus::InProgress;
                }
                if let Err(message) = validate_plan(&plan.plan) {
                    return ToolResult::Error { message };
                }
                let updated = match context
                    .store
                    .update_task_plan(
                        context.conversation_id,
                        planning_id,
                        plan.explanation.clone(),
                        plan.plan.clone(),
                    )
                    .await
                {
                    Ok(Some(updated)) => plan_result("Plan item updated", &updated),
                    Ok(None) => {
                        let active = match context.store.read_task_plan(context.conversation_id).await {
                            Ok(active) => active,
                            Err(error) => return ToolResult::Error { message: error.to_string() },
                        };
                        plan_identity_blocked(provided_planning_id, active.as_ref())
                    }
                    Err(error) => ToolResult::Error {
                        message: error.to_string(),
                    },
                };
                let ToolResult::Completed { .. } = &updated else {
                    return updated;
                };
                if plan_all_completed(&plan.plan) {
                    return match context
                        .store
                        .deactivate_task_plan(context.conversation_id, Some(planning_id))
                        .await
                    {
                        Ok(_) => completed_plan_result("Plan completed", &plan),
                        Err(error) => ToolResult::Error {
                            message: error.to_string(),
                        },
                    };
                }
                updated
            }
        }
    }
}

fn plan_identity_blocked(
    provided_planning_id: Option<&str>,
    active_plan: Option<&TaskPlan>,
) -> ToolResult {
    let has_provided_id = provided_planning_id.is_some();
    let (code, reason) = match active_plan {
        Some(active_plan) if has_provided_id => (
            "PlanningIdInvalid",
            format!(
                "本次 set_status 的 planning_id 无效。请使用当前会话的 planning_id 重试：{}",
                active_plan.public_id()
            ),
        ),
        Some(active_plan) => (
            "PlanningRequired",
            format!(
                "本次 set_status 缺少 planning_id。请使用当前会话的 planning_id 重试：{}",
                active_plan.public_id()
            ),
        ),
        None => (
            if has_provided_id { "PlanningIdInvalid" } else { "PlanningRequired" },
            format!(
                "当前会话没有进行中的计划。已结束的计划无法更新。如仍有工作需要规划，请调用 {TASK_PLANNING_TOOL_NAME}，使用 action=create 创建计划，省略 planning_id。"
            ),
        ),
    };
    ToolResult::Blocked {
        reason,
        code: Some(code.to_string()),
        details: Some(serde_json::json!({
            "tool": TASK_PLANNING_TOOL_NAME,
            "provided_planning_id": provided_planning_id,
            "active_planning_id": active_plan.map(|plan| plan.public_id()),
            "required_argument": "planning_id"
        })),
    }
}

fn parse_task_planning_args(arguments: Value) -> Result<TaskPlanningArgs, String> {
    let arguments = normalize_task_planning_arguments(arguments);
    match serde_json::from_value::<TaskPlanningArgs>(arguments.clone()) {
        Ok(args) => Ok(args),
        Err(_) => {
            if let Some(item) = arguments.get("item") {
                if item.is_string() {
                    return Err(
                        "task_planning item must be a JSON integer or an array of JSON integers. A string is accepted only when it contains a decimal index such as `\"1\"` or a JSON array such as `\"[1, 2]\"`.".to_string(),
                    );
                }
                if item
                    .as_array()
                    .is_some_and(|items| items.iter().any(Value::is_string))
                {
                    return Err(
                        "task_planning item must be a JSON integer or an array of JSON integers. Array entries may not contain invalid strings; prefer `\"item\": [1, 2]`.".to_string(),
                    );
                }
            }
            Err("Invalid task_planning arguments. For action=create, provide explanation and plan (first step in_progress, others pending). For action=set_status, provide planning_id, item (a 1-based JSON integer or array of integers), and status (pending, in_progress, or completed).".to_string())
        }
    }
}

fn normalize_task_planning_arguments(mut arguments: Value) -> Value {
    let Some(object) = arguments.as_object_mut() else {
        return arguments;
    };
    let Some(item) = object.get_mut("item") else {
        return arguments;
    };
    normalize_task_planning_item(item);
    arguments
}

fn normalize_task_planning_item(item: &mut Value) {
    match item {
        Value::String(value) => {
            if let Ok(index) = value.trim().parse::<usize>() {
                *item = json!(index);
            } else if let Ok(mut parsed) = serde_json::from_str::<Value>(value.trim())
                && parsed.is_array()
            {
                normalize_task_planning_item(&mut parsed);
                *item = parsed;
            }
        }
        Value::Array(items) => {
            for item in items {
                normalize_task_planning_item(item);
            }
        }
        _ => {}
    }
}

fn normalize_item_indexes(
    item: Option<&TaskPlanItemSelector>,
    action: &str,
) -> Result<Vec<usize>, String> {
    let Some(item) = item else {
        return Err(format!("task_planning {action} requires item"));
    };
    let mut items = match item {
        TaskPlanItemSelector::Single(item) => vec![*item],
        TaskPlanItemSelector::Multiple(items) => items.clone(),
    };
    items.sort_unstable();
    items.dedup();
    if items.is_empty() {
        return Err(format!("task_planning {action} requires at least one item"));
    }
    Ok(items)
}

fn validate_item_indexes(items: &[usize], plan_len: usize) -> Result<(), String> {
    if let Some(item) = items.iter().find(|item| **item == 0 || **item > plan_len) {
        return Err(format!(
            "task_planning item must be between 1 and {} (received {})",
            plan_len, item
        ));
    }
    Ok(())
}

fn validate_completed_item_order(plan: &[TaskPlanItem], items: &[usize]) -> Result<(), String> {
    let Some(current_item) = plan
        .iter()
        .position(|item| item.status != TaskPlanItemStatus::Completed)
        .map(|index| index + 1)
    else {
        return Ok(());
    };

    let Some(last_requested_item) = items.iter().copied().max() else {
        return Ok(());
    };
    if last_requested_item < current_item {
        return Ok(());
    }

    let required_items: Vec<usize> = (current_item..=last_requested_item).collect();
    if required_items.iter().all(|item| items.contains(item)) {
        return Ok(());
    }

    let requested_items = items
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let required_items = required_items
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    Err(format!(
        "task_planning rejected completing task {last_requested_item}: task {current_item} is the first incomplete task. Complete tasks in order and include every task from {current_item} through {last_requested_item} in one call. requested_items=[{requested_items}], required_items=[{required_items}]"
    ))
}

fn validate_plan(plan: &[TaskPlanItem]) -> Result<(), String> {
    if plan.is_empty() {
        return Err("task_planning plan requires at least one item".to_string());
    }
    if plan.len() > 50 {
        return Err("task_planning plan cannot contain more than 50 items".to_string());
    }
    let in_progress = plan
        .iter()
        .filter(|item| item.status == TaskPlanItemStatus::InProgress)
        .count();
    if in_progress > 1 {
        return Err("task_planning plan can have at most one in_progress item".to_string());
    }
    for (index, item) in plan.iter().enumerate() {
        if item.step.trim().is_empty() {
            return Err(format!(
                "task_planning item {} has an empty step",
                index + 1
            ));
        }
        if item.step.chars().count() > 500 {
            return Err(format!(
                "task_planning item {} exceeds 500 characters",
                index + 1
            ));
        }
    }
    Ok(())
}

fn validate_initial_plan(plan: &[TaskPlanItem]) -> Result<(), String> {
    if plan
        .first()
        .is_none_or(|item| item.status != TaskPlanItemStatus::InProgress)
    {
        return Err(
            "task_planning create requires the first item to have status in_progress".to_string(),
        );
    }
    if plan
        .iter()
        .skip(1)
        .any(|item| item.status != TaskPlanItemStatus::Pending)
    {
        return Err(
            "task_planning create requires all items after the first to have status pending"
                .to_string(),
        );
    }
    Ok(())
}

fn plan_all_completed(plan: &[TaskPlanItem]) -> bool {
    !plan.is_empty()
        && plan
            .iter()
            .all(|item| item.status == TaskPlanItemStatus::Completed)
}

fn plan_result(message: &str, plan: &TaskPlan) -> ToolResult {
    plan_json_result(message, plan, true)
}

fn completed_plan_result(message: &str, plan: &TaskPlan) -> ToolResult {
    plan_json_result(message, plan, false)
}

fn plan_json_result(message: &str, plan: &TaskPlan, active: bool) -> ToolResult {
    ToolResult::Completed {
        stdout: json!({
            "status": "completed",
            "tool": TASK_PLANNING_TOOL_NAME,
            "message": message,
            "active": active,
            "planning_id": plan.public_id(),
            "explanation": plan.explanation,
            "plan": plan.plan,
            "created_at": plan.created_at,
            "updated_at": plan.updated_at,
        })
        .to_string(),
        stderr: String::new(),
        exit_code: 0,
        duration_ms: 0,
        runtime: Some("builtin_task_planning".to_string()),
        cwd: None,
        output_cursor: 0,
        structured_content: None,
        is_error: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use crate::{
        storage::Store,
        tools::{approval::ApprovalManager, registry::AgentTool, terminal::TerminalManager},
    };

    fn context(store: Arc<Store>, conversation_id: Uuid) -> ToolExecutionContext {
        let logger = Arc::new(crate::storage::LlmLogger::new(&store.data_dir, false).unwrap());
        ToolExecutionContext {
            coding_message_id: None,
            agent_id: Uuid::new_v4(),
            conversation_id,
            call_id: "task-planning-test".to_string(),
            tools_config: AgentToolsConfig::default(),
            store: store.clone(),
            terminal_manager: TerminalManager::new_for_tests(),
            approval_manager: Arc::new(ApprovalManager::new()),
            event_sender: None,
            web_search_provenance: Default::default(),
            supports_multimodal: false,
            llm_registry: Arc::new(crate::llm::registry::DefaultLlmRegistry::new(logger)),
            mcp_manager: Arc::new(crate::tools::mcp::McpManager::new_for_tests(store.clone())),
        }
    }

    #[tokio::test]
    async fn only_the_registered_spelling_can_create_a_plan() {
        let root = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::new(root.path()).await.unwrap());
        let conversation = Uuid::new_v4();
        let registry = crate::tools::registry::ToolRegistry::with_builtin_tools();
        let args = json!({
            "action": "create",
            "explanation": "Check the registered tool name",
            "plan": [{"step": "Verify registration", "status": "in_progress"}]
        });
        let result = registry
            .execute("task_planing", args.clone(), context(store.clone(), conversation))
            .await;
        let ToolResult::Error { message } = result else {
            panic!("a misspelling must not execute");
        };
        assert!(message.contains("`task_planning`"));
        assert!(store.read_task_plan(conversation).await.unwrap().is_none());

        let result = registry
            .execute("task_planning", args, context(store.clone(), conversation))
            .await;
        let ToolResult::Completed { stdout, .. } = result else {
            panic!("the registered tool should create a plan");
        };
        let output: Value = serde_json::from_str(&stdout).unwrap();
        let plan = store.read_task_plan(conversation).await.unwrap().unwrap();
        assert_eq!(output["tool"], "task_planning");
        assert_eq!(output["planning_id"], plan.public_id());
    }

    #[test]
    fn task_planning_definition_requires_create_explanation_only() {
        let definition = TaskPlanningTool.definition(&AgentToolsConfig::default());
        let required = definition.function.parameters["required"]
            .as_array()
            .unwrap();
        assert!(required.iter().any(|value| value == "action"));
        assert!(
            definition.function.parameters["properties"]["explanation"]["description"]
                .as_str()
                .unwrap()
                .contains("action is create")
        );
        assert!(
            definition.function.parameters["properties"]["item"]["description"]
                .as_str()
                .unwrap()
                .contains("accepted for compatibility")
        );
        assert!(
            definition.function.parameters["properties"]["item"]["oneOf"]
                .as_array()
                .unwrap()
                .iter()
                .any(|variant| variant["type"] == "string")
        );
        let branches = definition.function.parameters["oneOf"].as_array().unwrap();
        assert!(branches.iter().any(|branch| {
            branch["required"]
                .as_array()
                .is_some_and(|required| required.iter().any(|value| value == "explanation"))
        }));
        assert!(branches.iter().any(|branch| {
            branch["required"]
                .as_array()
                .is_some_and(|required| !required.iter().any(|value| value == "explanation"))
        }));
        assert!(branches.iter().any(|branch| {
            branch["required"].as_array().is_some_and(|required| {
                ["planning_id", "item", "status"]
                    .iter()
                    .all(|name| required.iter().any(|value| value == name))
            })
        }));
    }

    #[tokio::test]
    async fn task_planning_accepts_a_numeric_string_item_index() {
        let temp_dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::new(temp_dir.path()).await.unwrap());
        let conversation_id = Uuid::new_v4();
        let tool = TaskPlanningTool;
        let created = tool
            .execute(
                serde_json::json!({
                    "action": "create",
                    "explanation": "Test numeric string compatibility",
                    "plan": [{"step": "First", "status": "in_progress"}]
                }),
                context(store.clone(), conversation_id),
            )
            .await;
        let ToolResult::Completed { stdout, .. } = created else {
            panic!("expected plan creation to succeed");
        };
        let created: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        let result = tool
            .execute(
                serde_json::json!({
                    "action": "set_status",
                    "planning_id": created["planning_id"],
                    "item": "1",
                    "status": "completed"
                }),
                context(store, conversation_id),
            )
            .await;

        let ToolResult::Completed { stdout, .. } = result else {
            panic!("expected a numeric string item index to be normalized");
        };
        let result: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(result["plan"][0]["status"], "completed");
    }

    #[tokio::test]
    async fn task_planning_accepts_a_stringified_item_array() {
        let temp_dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::new(temp_dir.path()).await.unwrap());
        let conversation_id = Uuid::new_v4();
        let tool = TaskPlanningTool;
        let created = tool
            .execute(
                serde_json::json!({
                    "action": "create",
                    "explanation": "Test stringified item array compatibility",
                    "plan": [
                        {"step": "First", "status": "in_progress"},
                        {"step": "Second", "status": "pending"}
                    ]
                }),
                context(store.clone(), conversation_id),
            )
            .await;
        let ToolResult::Completed { stdout, .. } = created else {
            panic!("expected plan creation to succeed");
        };
        let created: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        let result = tool
            .execute(
                serde_json::json!({
                    "action": "set_status",
                    "planning_id": created["planning_id"],
                    "item": "[1, 2]",
                    "status": "completed"
                }),
                context(store, conversation_id),
            )
            .await;

        let ToolResult::Completed { stdout, .. } = result else {
            panic!("expected a stringified item array to be normalized");
        };
        let result: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(result["plan"][0]["status"], "completed");
        assert_eq!(result["plan"][1]["status"], "completed");
    }

    #[tokio::test]
    async fn task_planning_explains_that_non_numeric_item_is_invalid() {
        let temp_dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::new(temp_dir.path()).await.unwrap());
        let conversation_id = Uuid::new_v4();
        let created = TaskPlanningTool
            .execute(
                serde_json::json!({
                    "action": "create",
                    "explanation": "Validate task item parsing",
                    "plan": [{"step": "First", "status": "in_progress"}]
                }),
                context(store.clone(), conversation_id),
            )
            .await;
        let ToolResult::Completed { stdout, .. } = created else {
            panic!("expected plan creation to succeed");
        };
        let created: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        let result = TaskPlanningTool
            .execute(
                serde_json::json!({
                    "action": "set_status",
                    "planning_id": created["planning_id"],
                    "item": "one",
                    "status": "completed"
                }),
                context(store, conversation_id),
            )
            .await;

        let ToolResult::Error { message } = result else {
            panic!("expected a non-numeric item index to be rejected");
        };
        assert!(message.contains("JSON integer"));
        assert!(message.contains("accepted only when it contains"));
        assert!(!message.contains("untagged enum"));
    }

    #[tokio::test]
    async fn task_planning_rejects_missing_or_blank_explanation() {
        let temp_dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::new(temp_dir.path()).await.unwrap());
        let conversation_id = Uuid::new_v4();
        let tool = TaskPlanningTool;

        for explanation in [None, Some("   ")] {
            let mut arguments = serde_json::json!({
                "action": "create",
                "plan": [{"step": "First", "status": "in_progress"}]
            });
            if let Some(explanation) = explanation {
                arguments["explanation"] = serde_json::Value::String(explanation.to_string());
            }
            let result = tool
                .execute(arguments, context(store.clone(), conversation_id))
                .await;
            let ToolResult::Error { message } = result else {
                panic!("expected missing or blank explanation to be rejected");
            };
            assert!(message.contains("explanation"));
        }
    }

    #[tokio::test]
    async fn task_planning_create_requires_a_current_item() {
        let temp_dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::new(temp_dir.path()).await.unwrap());
        let conversation_id = Uuid::new_v4();

        let result = TaskPlanningTool
            .execute(
                serde_json::json!({
                    "action": "create",
                    "explanation": "Test plan",
                    "plan": [
                        {"step": "First", "status": "pending"},
                        {"step": "Second", "status": "pending"}
                    ]
                }),
                context(store, conversation_id),
            )
            .await;

        let ToolResult::Error { message } = result else {
            panic!("expected a plan without an in_progress item to be rejected");
        };
        assert!(message.contains("first item"));
        assert!(message.contains("in_progress"));
    }

    #[tokio::test]
    async fn task_planning_advances_items_and_retains_completed_plan() {
        let temp_dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::new(temp_dir.path()).await.unwrap());
        let conversation_id = Uuid::new_v4();
        let tool = TaskPlanningTool;

        let created = tool
            .execute(
                serde_json::json!({
                    "action": "create",
                    "explanation": "Test plan",
                    "plan": [
                        {"step": "First", "status": "in_progress"},
                        {"step": "Second", "status": "pending"}
                    ]
                }),
                context(store.clone(), conversation_id),
            )
            .await;
        let ToolResult::Completed { stdout, .. } = created else {
            panic!("expected plan creation to succeed");
        };
        let created: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        let planning_id = created["planning_id"].as_str().unwrap().to_string();
        assert_eq!(planning_id.len(), 6);
        assert!(
            planning_id
                .bytes()
                .all(|byte| byte.is_ascii_digit() || byte.is_ascii_lowercase())
        );

        let updated = tool
            .execute(
                serde_json::json!({
                    "action": "set_status",
                    "planning_id": planning_id,
                    "item": 1,
                    "status": "completed"
                }),
                context(store.clone(), conversation_id),
            )
            .await;
        let ToolResult::Completed { stdout, .. } = updated else {
            panic!("expected item update to succeed");
        };
        let updated: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(updated["plan"][1]["status"], "in_progress");
        let internal_planning_id = store
            .read_task_plan(conversation_id)
            .await
            .unwrap()
            .unwrap()
            .planning_id;

        let completed = tool
            .execute(
                serde_json::json!({
                    "action": "set_status",
                    "planning_id": planning_id,
                    "item": 2,
                    "status": "completed"
                }),
                context(store.clone(), conversation_id),
            )
            .await;
        let ToolResult::Completed { stdout, .. } = completed else {
            panic!("expected plan completion to succeed");
        };
        let completed: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(completed["active"], false);
        assert_eq!(store.read_task_plan(conversation_id).await.unwrap(), None);
        let retained: i64 = store
            .database()
            .call({
                move |conn| {
                    Ok(conn.query_row(
                        "SELECT COUNT(*) FROM task_plans WHERE planning_id = ?1",
                        [internal_planning_id.to_string()],
                        |row| row.get(0),
                    )?)
                }
            })
            .await
            .unwrap();
        assert_eq!(retained, 1);
    }

    #[tokio::test]
    async fn set_status_without_an_active_plan_is_blocked_instead_of_panicking() {
        let temp_dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::new(temp_dir.path()).await.unwrap());
        let conversation_id = Uuid::new_v4();
        let tool = TaskPlanningTool;

        for (planning_id, expected_code) in [
            (None, "PlanningRequired"),
            (Some("abc123"), "PlanningIdInvalid"),
        ] {
            let mut arguments = serde_json::json!({
                "action": "set_status",
                "item": 1,
                "status": "completed"
            });
            if let Some(planning_id) = planning_id {
                arguments["planning_id"] = serde_json::json!(planning_id);
            }
            let result = tool
                .execute(arguments, context(store.clone(), conversation_id))
                .await;
            let ToolResult::Blocked { code, details, .. } = result else {
                panic!("expected set_status without an active plan to be blocked");
            };
            assert_eq!(code.as_deref(), Some(expected_code));
            assert_eq!(details.unwrap()["active_planning_id"], serde_json::Value::Null);
        }
    }

    #[tokio::test]
    async fn set_status_with_stale_planning_id_after_completion_is_blocked() {
        let temp_dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::new(temp_dir.path()).await.unwrap());
        let conversation_id = Uuid::new_v4();
        let tool = TaskPlanningTool;

        let created = tool
            .execute(
                serde_json::json!({
                    "action": "create",
                    "explanation": "Complete plan then reuse stale id",
                    "plan": [{"step": "First", "status": "in_progress"}]
                }),
                context(store.clone(), conversation_id),
            )
            .await;
        let ToolResult::Completed { stdout, .. } = created else {
            panic!("expected plan creation to succeed");
        };
        let planning_id = serde_json::from_str::<serde_json::Value>(&stdout).unwrap()["planning_id"]
            .as_str()
            .unwrap()
            .to_string();
        let completed = tool
            .execute(
                serde_json::json!({
                    "action": "set_status",
                    "planning_id": planning_id,
                    "item": 1,
                    "status": "completed"
                }),
                context(store.clone(), conversation_id),
            )
            .await;
        assert!(matches!(completed, ToolResult::Completed { .. }));
        assert_eq!(store.read_task_plan(conversation_id).await.unwrap(), None);

        let stale = tool
            .execute(
                serde_json::json!({
                    "action": "set_status",
                    "planning_id": planning_id,
                    "item": 1,
                    "status": "completed"
                }),
                context(store.clone(), conversation_id),
            )
            .await;
        let ToolResult::Blocked { code, details, .. } = stale else {
            panic!("expected stale planning_id to be blocked");
        };
        assert_eq!(code.as_deref(), Some("PlanningIdInvalid"));
        let details = details.unwrap();
        assert_eq!(details["provided_planning_id"], planning_id);
        assert_eq!(details["active_planning_id"], serde_json::Value::Null);
    }

    #[tokio::test]
    async fn set_status_accepts_multiple_items_in_one_call() {
        let temp_dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::new(temp_dir.path()).await.unwrap());
        let conversation_id = Uuid::new_v4();
        let tool = TaskPlanningTool;

        let created = tool
            .execute(
                serde_json::json!({
                    "action": "create",
                    "explanation": "Complete the planned implementation and validation",
                    "plan": [
                        {"step": "First", "status": "in_progress"},
                        {"step": "Second", "status": "pending"},
                        {"step": "Third", "status": "pending"}
                    ]
                }),
                context(store.clone(), conversation_id),
            )
            .await;
        let ToolResult::Completed { stdout, .. } = created else {
            panic!("expected plan creation to succeed");
        };
        let created: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        let planning_id = created["planning_id"].as_str().unwrap();

        let updated = tool
            .execute(
                serde_json::json!({
                    "action": "set_status",
                    "planning_id": planning_id,
                    "item": [1, 2],
                    "status": "completed"
                }),
                context(store.clone(), conversation_id),
            )
            .await;
        let ToolResult::Completed { stdout, .. } = updated else {
            panic!("expected multiple item update to succeed");
        };
        let updated: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(updated["plan"][0]["status"], "completed");
        assert_eq!(updated["plan"][1]["status"], "completed");
        assert_eq!(updated["plan"][2]["status"], "in_progress");
    }

    #[tokio::test]
    async fn set_status_rejects_completing_a_later_item_before_the_current_item() {
        let temp_dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::new(temp_dir.path()).await.unwrap());
        let conversation_id = Uuid::new_v4();
        let tool = TaskPlanningTool;

        let created = tool
            .execute(
                serde_json::json!({
                    "action": "create",
                    "explanation": "Enforce ordered completion",
                    "plan": [
                        {"step": "First", "status": "in_progress"},
                        {"step": "Second", "status": "pending"},
                        {"step": "Third", "status": "pending"}
                    ]
                }),
                context(store.clone(), conversation_id),
            )
            .await;
        let ToolResult::Completed { stdout, .. } = created else {
            panic!("expected plan creation to succeed");
        };
        let created: serde_json::Value = serde_json::from_str(&stdout).unwrap();

        let result = tool
            .execute(
                serde_json::json!({
                    "action": "set_status",
                    "planning_id": created["planning_id"],
                    "item": 3,
                    "status": "completed"
                }),
                context(store.clone(), conversation_id),
            )
            .await;

        let ToolResult::Error { message } = result else {
            panic!("expected a later task to be rejected");
        };
        assert!(message.contains("first incomplete task"));
        assert!(message.contains("requested_items=[3]"));
        assert!(message.contains("required_items=[1, 2, 3]"));
        let active = store
            .read_task_plan(conversation_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(active.plan[0].status, TaskPlanItemStatus::InProgress);
        assert_eq!(active.plan[2].status, TaskPlanItemStatus::Pending);
    }

    #[tokio::test]
    async fn set_status_rejects_a_batch_with_a_missing_incomplete_item() {
        let temp_dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::new(temp_dir.path()).await.unwrap());
        let conversation_id = Uuid::new_v4();
        let tool = TaskPlanningTool;

        let created = tool
            .execute(
                serde_json::json!({
                    "action": "create",
                    "explanation": "Enforce contiguous completion",
                    "plan": [
                        {"step": "First", "status": "in_progress"},
                        {"step": "Second", "status": "pending"},
                        {"step": "Third", "status": "pending"}
                    ]
                }),
                context(store.clone(), conversation_id),
            )
            .await;
        let ToolResult::Completed { stdout, .. } = created else {
            panic!("expected plan creation to succeed");
        };
        let created: serde_json::Value = serde_json::from_str(&stdout).unwrap();

        let result = tool
            .execute(
                serde_json::json!({
                    "action": "set_status",
                    "planning_id": created["planning_id"],
                    "item": [1, 3],
                    "status": "completed"
                }),
                context(store.clone(), conversation_id),
            )
            .await;

        let ToolResult::Error { message } = result else {
            panic!("expected a non-contiguous batch to be rejected");
        };
        assert!(message.contains("requested_items=[1, 3]"));
        assert!(message.contains("required_items=[1, 2, 3]"));
    }
}
