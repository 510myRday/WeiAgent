use super::tool_result::tool_result_content_for_message;
use std::{
    collections::{BTreeMap, HashSet},
    time::{Duration, Instant},
};

use chrono::Utc;
use futures_util::StreamExt;
use serde::Serialize;
use serde_json::Value;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::{
    app::run_manager::SteerReceiver,
    app::{AppState, chat::PreparedChat},
    domain::{
        ChatMessage, ChatMessageStatus, ChatRole, ChatSystemEvent, ContextCompactionEvent,
        ContextCompactionSource, McpServer, ModelUsage, TaskPlan, TaskPlanItemStatus,
        TerminalPermissionMode, TokenUsage, ToolResult,
    },
    error::{AppError, AppResult},
    llm::{
        client::{DynChatClient, RequestOptions},
        types::{
            ChatCompletionOutput, MAX_TOOL_ARGUMENT_BYTES, MAX_TOTAL_TOOL_ARGUMENT_BYTES,
            StreamEvent, ToolCall, ToolCallFunction, ToolDefinition,
        },
    },
    tools::registry::{ToolExecutionContext, ToolExecutionEvent},
    tools::task_planning::TASK_PLANNING_TOOL_NAME,
};

pub const PLAN_MODE_INTERACTION_TOOL_NAME: &str = "plan_mode_interaction";

const PLAN_MODE_T3_CONFIG_ACTIONS: &[&str] = &[
    "get",
    "providers",
    "models",
    "projects",
    "project_read",
    "worktrees",
    "environment",
];

const STREAM_SAVE_INTERVAL: Duration = Duration::from_secs(2);
const STREAM_SAVE_BYTES: usize = 32 * 1024;
const MAX_TOOL_CALLS_PER_ITERATION: usize = 8;
const MAX_TOTAL_TOOL_CALLS: usize = 256;
const MAX_TOOL_CALL_ID_BYTES: usize = 256;
const MAX_TOOL_NAME_BYTES: usize = 1024;
const MAX_RESPONSE_ITEMS: usize = 64;
const MAX_STREAM_CONTENT_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRunPhase {
    WaitingForModel,
    CompactingContext,
    ExecutingTool,
    WaitingForApproval,
}

#[derive(Debug, Clone)]
pub enum AgentRunEvent {
    User(ChatMessage),
    Assistant(ChatMessage),
    Usage(ModelUsage),
    ContextUsage {
        total_tokens: u64,
        context_size: u32,
        estimated: bool,
    },
    ContextCompacted(ContextCompactionEvent),
    Delta(String),
    ReasoningDelta(String),
    Phase {
        phase: AgentRunPhase,
        iteration: usize,
        call_id: Option<String>,
    },
    /// LLM HTTP request is about to be retried after a timeout/error.
    Retry {
        attempt: u32,
        max_attempts: u32,
        reason: String,
    },
    ToolCall {
        call_id: String,
        name: String,
        arguments: Value,
        permission_mode: TerminalPermissionMode,
    },
    ToolCallStarted {
        call_id: String,
        name: String,
        permission_mode: TerminalPermissionMode,
    },
    ToolCallArgsDelta {
        call_id: String,
        arguments: String,
    },
    ToolResult {
        call_id: String,
        // Already sanitized, including lightweight image references for SSE replay.
        result: Value,
    },
    ApprovalRequired {
        call_id: String,
        agent_id: Uuid,
        command: String,
        approval_id: String,
        cwd: Option<String>,
        runtime: String,
        permission: String,
        justification: Option<String>,
        background: bool,
    },
    PlanModeInteraction {
        call_id: String,
        arguments: Value,
    },
    Done,
    Cancelled,
    Error(String),
}

struct AgentRuntime<'a> {
    state: &'a AppState,
    client: &'a DynChatClient,
    prepared: &'a mut PreparedChat,
    options: RequestOptions,
    use_streaming_llm: bool,
    events: &'a Option<mpsc::Sender<AgentRunEvent>>,
    frozen_tools: &'a FrozenRunTools,
}

#[derive(Default)]
struct ToolBudget {
    seen_call_ids: HashSet<String>,
    total_calls: usize,
    task_plan_tool_iterations: usize,
    web_search_provenance: crate::tools::web_search::evidence::WebSearchProvenanceCache,
}

impl ToolBudget {
    fn task_plan_progress_due(&mut self, has_active_plan: bool, interval: usize) -> bool {
        if !has_active_plan {
            self.task_plan_tool_iterations = 0;
            return false;
        }
        self.task_plan_tool_iterations += 1;
        self.task_plan_tool_iterations >= interval
    }

    fn reset_task_plan_progress(&mut self) {
        self.task_plan_tool_iterations = 0;
    }
}

/// Per-run compaction inputs, loaded once instead of re-reading settings and
/// the checkpoint from storage on every LLM iteration.
struct CompactionState {
    config: crate::app::context_compress::CompactionConfig,
    checkpoint: Option<crate::domain::ContextCheckpoint>,
    fixed_tokens_with_tools: u64,
    fixed_tokens_without_tools: u64,
}

struct FrozenRunTools {
    definitions: Option<Vec<ToolDefinition>>,
    mcp_servers: Vec<McpServer>,
}

async fn ensure_messages_within_context(
    runtime: &AgentRuntime<'_>,
    messages: &mut Vec<ChatMessage>,
    tools: Option<&[ToolDefinition]>,
    active_task_plan: Option<&TaskPlan>,
    compaction: &mut CompactionState,
    recovery: usize,
) -> AppResult<()> {
    let fixed_tokens = if tools.is_some() {
        compaction.fixed_tokens_with_tools
    } else {
        compaction.fixed_tokens_without_tools
    };
    if recovery == 0
        && !crate::app::context_compress::needs_compaction_with_fixed(
            messages,
            &compaction.config,
            fixed_tokens,
        )
    {
        return Ok(());
    }

    emit(
        runtime.events,
        AgentRunEvent::Phase {
            phase: AgentRunPhase::CompactingContext,
            iteration: 0,
            call_id: None,
        },
    )
    .await?;

    use crate::app::context_compress::{ensure_within_threshold, trim_after_overflow};
    let outcome = if recovery >= 2 {
        trim_after_overflow(
            std::mem::take(messages),
            compaction.checkpoint.as_ref(),
            fixed_tokens,
        )?
    } else {
        ensure_within_threshold(
            runtime.client,
            &runtime.prepared.agent,
            &runtime.prepared.provider,
            &compaction.config,
            recovery == 1,
            &runtime.prepared.system_prompt,
            &runtime.options,
            tools,
            active_task_plan,
            std::mem::take(messages),
            compaction.checkpoint.clone(),
            runtime.events.as_ref(),
        )
        .await?
    };
    *messages = outcome.messages;
    if outcome.did_compact {
        let before_tokens = outcome.estimated_tokens_before;
        let after_tokens = outcome.estimated_tokens_after;
        tracing::info!(
            before = before_tokens,
            after = after_tokens,
            reason = ?outcome.reason,
            "auto-compacted conversation context"
        );
        if let Some(checkpoint) = outcome.checkpoint {
            runtime
                .state
                .store
                .write_context_checkpoint(
                    runtime.prepared.user_message.conversation_id,
                    checkpoint.clone(),
                )
                .await?;
            compaction.checkpoint = Some(checkpoint);
        }
        let event = ContextCompactionEvent {
            source: ContextCompactionSource::Automatic,
            threshold_percent: compaction.config.threshold_percent,
            before_tokens,
            after_tokens,
            created_at: Utc::now(),
        };
        let marker = ChatMessage {
            id: Uuid::new_v4(),
            agent_id: runtime.prepared.agent.id,
            conversation_id: runtime.prepared.user_message.conversation_id,
            role: ChatRole::Assistant,
            content: String::new(),
            reasoning_content: None,
            openai_response_items: Vec::new(),
            status: ChatMessageStatus::Done,
            created_at: Utc::now(),
            tool_calls: None,
            tool_call_id: None,
            attachments: Vec::new(),
            usage: None,
            shortcut_actions: Vec::new(),
            system_event: Some(ChatSystemEvent::ContextCompacted(event.clone())),
        };
        runtime
            .state
            .store
            .append_conversation_messages(
                runtime.prepared.user_message.conversation_id,
                std::slice::from_ref(&marker),
            )
            .await?;
        emit(runtime.events, AgentRunEvent::ContextCompacted(event)).await?;
    }
    Ok(())
}

pub async fn run_agent(
    state: AppState,
    mut prepared: PreparedChat,
    options: RequestOptions,
    use_streaming_llm: bool,
    events: Option<mpsc::Sender<AgentRunEvent>>,
    mut steer_receiver: SteerReceiver,
) -> AppResult<()> {
    let client = state.llm_registry.client_for(&prepared.provider)?;
    let mut messages = std::mem::take(&mut prepared.messages_for_llm);
    let conversation_id = prepared.user_message.conversation_id;
    let mut tool_budget = ToolBudget::default();
    state
        .store
        .upsert_conversation_message(conversation_id, prepared.user_message.clone())
        .await?;
    if prepared.user_message.role == ChatRole::User {
        emit(&events, AgentRunEvent::User(prepared.user_message.clone())).await?;
    }
    let mut options = options;
    if let Some(sender) = events.clone() {
        options.on_retry = Some(std::sync::Arc::new(move |attempt, max_attempts, reason| {
            let _ = sender.try_send(AgentRunEvent::Retry {
                attempt,
                max_attempts,
                reason: reason.to_string(),
            });
        }));
    }
    let frozen_tools = freeze_run_tools(&state, &prepared).await;
    if coding_shortcut(&prepared.user_message).is_some()
        && frozen_tools.definitions.as_ref().is_some_and(|tools| {
            tools
                .iter()
                .any(|tool| tool.function.name == "t3_code_delegate")
        })
    {
        prepared.system_prompt.push_str(
            "\nThe user selected the coding shortcut. Use t3_code_delegate to submit this work.",
        );
    }
    let max_llm_iterations = if prepared.goal_mode {
        prepared
            .goal_loop_iterations
            .clamp(1, crate::domain::settings::MAX_GOAL_LOOP_ITERATIONS) as usize
    } else {
        prepared.tools_config.max_llm_iterations()
    };
    let mut compaction = init_compaction_state(
        &mut prepared,
        options.thinking_level,
        frozen_tools.definitions.as_deref(),
    );

    let runtime = AgentRuntime {
        state: &state,
        client: &client,
        prepared: &mut prepared,
        options,
        use_streaming_llm,
        events: &events,
        frozen_tools: &frozen_tools,
    };

    let mut iteration = 0_usize;
    loop {
        if iteration >= max_llm_iterations {
            break;
        }
        apply_pending_steers(&mut messages, &mut steer_receiver, &events).await?;
        let active_task_plan = if runtime.prepared.tools_config.task_planning.enabled {
            runtime.state.store.read_task_plan(conversation_id).await?
        } else {
            None
        };
        let has_active_task_plan = active_task_plan.is_some();
        let output = match request_with_recovery(
            &runtime,
            &mut messages,
            runtime.frozen_tools.definitions.as_deref(),
            active_task_plan.as_ref(),
            &mut compaction,
            iteration,
        )
        .await
        {
            Ok(output) => output,
            Err(error) => {
                if events.as_ref().is_some_and(|sender| sender.is_closed()) {
                    state
                        .terminal_manager
                        .stop_for_conversation(conversation_id)
                        .await;
                }
                persist_run_failure(&runtime, &error).await;
                return Err(error);
            }
        };

        let usage = model_usage(
            runtime.prepared,
            &output,
            compaction.fixed_tokens_with_tools,
        );
        let tool_calls = output.output.tool_calls;
        if runtime.prepared.chat_only && !tool_calls.is_empty() {
            let error = AppError::BadRequest("仅对话模式禁止调用工具".into());
            persist_run_failure(&runtime, &error).await;
            return Err(error);
        }
        let assistant_message = ChatMessage {
            id: output.message_id,
            agent_id: runtime.prepared.agent.id,
            conversation_id,
            role: ChatRole::Assistant,
            content: output.output.content,
            reasoning_content: (!output.output.reasoning_content.is_empty())
                .then_some(output.output.reasoning_content),
            openai_response_items: output.output.openai_response_items,
            status: ChatMessageStatus::Done,
            created_at: output.created_at,
            tool_calls: (!tool_calls.is_empty()).then(|| {
                tool_calls_with_permission_mode(
                    &sanitize_tool_calls_for_history(&tool_calls),
                    &runtime.prepared.tools_config.terminal.permission_mode,
                )
            }),
            tool_call_id: None,
            attachments: Vec::new(),
            usage: Some(usage.clone()),
            shortcut_actions: Vec::new(),
            system_event: None,
        };
        state
            .store
            .upsert_conversation_message(conversation_id, assistant_message.clone())
            .await?;
        emit(&events, AgentRunEvent::Usage(usage)).await?;

        if tool_calls.is_empty() {
            emit(&events, AgentRunEvent::Assistant(assistant_message.clone())).await?;
            messages.push(assistant_message);
            if apply_pending_steers(&mut messages, &mut steer_receiver, &events).await?
                || !steer_receiver.finish_if_empty().await
            {
                iteration += 1;
                continue;
            }
            emit(&events, AgentRunEvent::Done).await?;
            return Ok(());
        }

        if !assistant_message.content.is_empty() || assistant_message.reasoning_content.is_some() {
            emit(&events, AgentRunEvent::Assistant(assistant_message.clone())).await?;
        }
        messages.push(assistant_message);
        let append_task_plan_progress = tool_budget.task_plan_progress_due(
            has_active_task_plan,
            runtime
                .prepared
                .tools_config
                .task_planning
                .progress_interval
                .clamp(1, crate::domain::tools::MAX_TASK_PLAN_PROGRESS_INTERVAL)
                as usize,
        );
        let paused_for_plan = match execute_tool_calls(
            runtime.state,
            runtime.prepared,
            &mut messages,
            tool_calls,
            &mut tool_budget,
            runtime.events,
            iteration,
            append_task_plan_progress,
            &runtime.frozen_tools.mcp_servers,
        )
        .await
        {
            Ok(value) => value,
            Err(error) => {
                persist_run_failure(&runtime, &error).await;
                return Err(error);
            }
        };
        if paused_for_plan {
            steer_receiver.close().await;
            apply_pending_steers(&mut messages, &mut steer_receiver, &events).await?;
            emit(&events, AgentRunEvent::Done).await?;
            return Ok(());
        }
        if append_task_plan_progress {
            tool_budget.reset_task_plan_progress();
        }

        iteration += 1;
        // Final reserved turn after the last tool-capable iteration.
        if iteration >= max_llm_iterations {
            break;
        }
    }

    // The reserved final turn must include every accepted guidance message,
    // even when no more tool-capable iterations are available.
    steer_receiver.close().await;
    apply_pending_steers(&mut messages, &mut steer_receiver, &events).await?;
    let summary =
        match finalize_after_budget(&runtime, &mut messages, max_llm_iterations, &mut compaction)
            .await
        {
            Ok(summary) => summary,
            Err(error) => {
                persist_run_failure(&runtime, &error).await;
                return Err(error);
            }
        };
    if let Some(usage) = summary.usage.clone() {
        emit(&events, AgentRunEvent::Usage(usage)).await?;
    }
    emit(&events, AgentRunEvent::Assistant(summary.clone())).await?;
    emit(&events, AgentRunEvent::Done).await?;
    Ok(())
}

async fn apply_pending_steers(
    messages: &mut Vec<ChatMessage>,
    receiver: &mut SteerReceiver,
    events: &Option<mpsc::Sender<AgentRunEvent>>,
) -> AppResult<bool> {
    let mut applied = false;
    while let Ok(input) = receiver.try_recv() {
        let message = input.message;
        let mut llm_message = message.clone();
        llm_message.attachments = input.llm_attachments;
        messages.push(llm_message);
        emit(events, AgentRunEvent::User(message)).await?;
        applied = true;
    }
    Ok(applied)
}

fn coding_shortcut(message: &ChatMessage) -> Option<&crate::domain::ChatShortcutAction> {
    message.shortcut_actions.iter().find(|shortcut| {
        shortcut.id == "t3_code_delegate"
            && shortcut.kind == crate::domain::ChatShortcutKind::BuiltinTool
    })
}

async fn freeze_run_tools(state: &AppState, prepared: &PreparedChat) -> FrozenRunTools {
    if prepared.chat_only {
        return FrozenRunTools {
            definitions: None,
            mcp_servers: Vec::new(),
        };
    }
    let supports_multimodal = prepared
        .provider
        .model_configs
        .iter()
        .find(|config| config.model_id == prepared.agent.model_id)
        .is_some_and(|config| config.multimodal);
    let mut frozen_tools = state
        .tool_registry
        .definitions(&prepared.tools_config)
        .unwrap_or_default();
    if !supports_multimodal {
        frozen_tools.retain(|definition| definition.function.name != "read_images");
    }
    if prepared.plan_mode {
        if let Some(tool) = frozen_tools
            .iter_mut()
            .find(|tool| tool.function.name == "t3_code_config")
        {
            tool.function.parameters["properties"]["action"]["enum"] =
                serde_json::json!(PLAN_MODE_T3_CONFIG_ACTIONS);
        }
        frozen_tools.retain(|t| t.function.name != "t3_code_delegate");
        // Plan Mode owns its interactive plan flow. Never expose the persisted
        // task_planning tool, even if an older config snapshot still enables it.
        frozen_tools.retain(|definition| definition.function.name != TASK_PLANNING_TOOL_NAME);
        frozen_tools.push(crate::llm::types::ToolDefinition {
            kind: "function".to_string(),
            function: crate::llm::types::FunctionDefinition {
                name: PLAN_MODE_INTERACTION_TOOL_NAME.to_string(),
                description: "Ask clarification questions or present a ready plan in the Plan Mode UI.".to_string(),
                parameters: serde_json::json!({
                    "type":"object", "additionalProperties":false, "required":["status"],
                    "properties": {
                        "status":{"type":"string","enum":["questions","ready"]},
                        "questions":{"type":"array","items":{"type":"object","required":["id","question","options","allow_custom","selection_mode"],"properties":{
                            "id":{"type":"string"},"question":{"type":"string"},"allow_custom":{"type":"boolean"},"selection_mode":{"type":"string","enum":["single","multiple"]},
                            "options":{"type":"array","minItems":2,"maxItems":5,"items":{"type":"object","required":["id","title","description"],"properties":{"id":{"type":"string"},"title":{"type":"string"},"description":{"type":"string"}},"additionalProperties":false}}
                        },"additionalProperties":false}},
                        "plan":{"type":"object","properties":{"title":{"type":"string"},"summary":{"type":"string"},"steps":{"type":"array","items":{"type":"string"}},"assumptions":{"type":"array","items":{"type":"string"}}},"additionalProperties":false}
                    }
                }),
            },
        });
    }
    if !prepared.skill_snapshot.is_empty() {
        frozen_tools.extend(state.skill_manager.tool_definitions());
    }
    if let Some(context) = &prepared.group_context {
        let mut group_tools = crate::app::groups::definitions(context);
        if prepared.plan_mode {
            group_tools.retain(|tool| tool.function.name == "group_task_status");
        }
        if prepared.tools_config.task_planning.enabled {
            for tool in &mut group_tools {
                crate::tools::registry::add_planning_id_parameter(tool);
            }
        }
        frozen_tools.extend(group_tools);
    }
    frozen_tools.sort_by(|left, right| left.function.name.cmp(&right.function.name));
    let mcp_servers = state.mcp_manager.snapshot(prepared.agent.id).await;
    if let Some(mcp_tools) = crate::tools::mcp::McpManager::definitions_from_snapshot(&mcp_servers)
    {
        frozen_tools.extend(mcp_tools);
        frozen_tools.sort_by(|left, right| left.function.name.cmp(&right.function.name));
    }
    FrozenRunTools {
        definitions: (!frozen_tools.is_empty()).then_some(frozen_tools),
        mcp_servers,
    }
}

fn init_compaction_state(
    prepared: &mut PreparedChat,
    thinking_level: Option<crate::domain::ThinkingLevel>,
    frozen_tools: Option<&[crate::llm::types::ToolDefinition]>,
) -> CompactionState {
    CompactionState {
        config: crate::app::context_compress::CompactionConfig::from_agent_provider_and_threshold(
            &prepared.agent,
            &prepared.provider,
            prepared.context_compress_threshold_percent,
            thinking_level,
        ),
        checkpoint: prepared.checkpoint.take(),
        fixed_tokens_with_tools: crate::app::context_compress::fixed_request_tokens(
            &prepared.system_prompt,
            frozen_tools,
        ),
        fixed_tokens_without_tools: crate::app::context_compress::fixed_request_tokens(
            &prepared.system_prompt,
            None,
        ),
    }
}

async fn persist_run_failure(runtime: &AgentRuntime<'_>, error: &AppError) {
    let _ = runtime
        .state
        .store
        .repair_incomplete_tool_calls(runtime.prepared.user_message.conversation_id)
        .await;
    let assistant_message = ChatMessage {
        id: Uuid::new_v4(),
        agent_id: runtime.prepared.agent.id,
        conversation_id: runtime.prepared.user_message.conversation_id,
        role: ChatRole::Assistant,
        content: format!("Agent run stopped: {error}"),
        reasoning_content: None,
        openai_response_items: Vec::new(),
        status: ChatMessageStatus::Failed,
        created_at: Utc::now(),
        tool_calls: None,
        tool_call_id: None,
        attachments: Vec::new(),
        usage: None,
        shortcut_actions: Vec::new(),
        system_event: None,
    };
    let _ = runtime
        .state
        .store
        .upsert_conversation_message(assistant_message.conversation_id, assistant_message.clone())
        .await;
    let _ = emit(runtime.events, AgentRunEvent::Assistant(assistant_message)).await;
}

async fn finalize_after_budget(
    runtime: &AgentRuntime<'_>,
    messages: &mut Vec<ChatMessage>,
    max_llm_iterations: usize,
    compaction: &mut CompactionState,
) -> AppResult<ChatMessage> {
    let budget_notice = ChatMessage {
        id: Uuid::new_v4(),
        agent_id: runtime.prepared.agent.id,
        conversation_id: runtime.prepared.user_message.conversation_id,
        role: ChatRole::User,
        content: format!(
            "System notice: tool-capable iterations reached the configured limit of {max_llm_iterations}. Do not call tools. Summarize completed work, failures, and remaining steps."
        ),
        reasoning_content: None,
        openai_response_items: Vec::new(),
        status: ChatMessageStatus::Done,
        created_at: Utc::now(),
        tool_calls: None,
        tool_call_id: None,
        attachments: Vec::new(),
        usage: None,
        shortcut_actions: Vec::new(),
        system_event: None,
    };
    // Keep the budget notice in the in-memory LLM context only.
    messages.push(budget_notice);

    let active_task_plan = if runtime.prepared.tools_config.task_planning.enabled {
        runtime
            .state
            .store
            .read_task_plan(runtime.prepared.user_message.conversation_id)
            .await?
    } else {
        None
    };
    let output = request_with_recovery(
        runtime,
        messages,
        None,
        active_task_plan.as_ref(),
        compaction,
        max_llm_iterations,
    )
    .await?;

    let usage = model_usage(
        runtime.prepared,
        &output,
        compaction.fixed_tokens_without_tools,
    );
    let mut content = output.output.content;
    if content.trim().is_empty() {
        content = format!(
            "Tool execution stopped after {max_llm_iterations} tool-capable LLM iterations. Review the tool results above for completed work and remaining steps."
        );
    }

    let assistant_message = ChatMessage {
        id: output.message_id,
        agent_id: runtime.prepared.agent.id,
        conversation_id: runtime.prepared.user_message.conversation_id,
        role: ChatRole::Assistant,
        content,
        reasoning_content: (!output.output.reasoning_content.is_empty())
            .then_some(output.output.reasoning_content),
        openai_response_items: output.output.openai_response_items,
        status: ChatMessageStatus::Done,
        created_at: output.created_at,
        tool_calls: None,
        tool_call_id: None,
        attachments: Vec::new(),
        usage: Some(usage),
        shortcut_actions: Vec::new(),
        system_event: None,
    };
    runtime
        .state
        .store
        .upsert_conversation_message(
            runtime.prepared.user_message.conversation_id,
            assistant_message.clone(),
        )
        .await?;
    Ok(assistant_message)
}

#[allow(clippy::too_many_arguments)]
async fn execute_tool_calls(
    state: &AppState,
    prepared: &mut PreparedChat,
    messages: &mut Vec<ChatMessage>,
    tool_calls: Vec<ToolCall>,
    budget: &mut ToolBudget,
    events: &Option<mpsc::Sender<AgentRunEvent>>,
    iteration: usize,
    append_task_plan_progress: bool,
    mcp_servers: &[McpServer],
) -> AppResult<bool> {
    let call_count = tool_calls.len();
    let mut parallel_mcp_batch = call_count > 1;
    if parallel_mcp_batch {
        for call in &tool_calls {
            if !crate::tools::mcp::is_mcp_tool(&call.function.name)
                || !crate::tools::mcp::McpManager::supports_parallel_tool_from_snapshot(
                    mcp_servers,
                    &call.function.name,
                )
            {
                parallel_mcp_batch = false;
                break;
            }
        }
    }
    if parallel_mcp_batch {
        execute_parallel_mcp_calls(
            state,
            prepared,
            messages,
            tool_calls,
            budget,
            events,
            iteration,
            append_task_plan_progress,
            mcp_servers,
        )
        .await?;
        return Ok(false);
    }
    for (index, call) in tool_calls.into_iter().enumerate() {
        let parsed_arguments = serde_json::from_str::<Value>(&call.function.arguments);
        let display_arguments = parsed_arguments
            .as_ref()
            .ok()
            .filter(|value| value.is_object())
            .cloned()
            .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
        emit(
            events,
            AgentRunEvent::Phase {
                phase: AgentRunPhase::ExecutingTool,
                iteration,
                call_id: Some(call.id.clone()),
            },
        )
        .await?;
        if prepared.plan_mode && call.function.name == PLAN_MODE_INTERACTION_TOOL_NAME {
            let arguments = parsed_arguments
                .as_ref()
                .ok()
                .cloned()
                .unwrap_or(Value::Object(Default::default()));
            emit(
                events,
                AgentRunEvent::PlanModeInteraction {
                    call_id: call.id.clone(),
                    arguments: arguments.clone(),
                },
            )
            .await?;
            let result = ToolResult::Completed {
                stdout: String::new(),
                stderr: String::new(),
                exit_code: 0,
                duration_ms: 0,
                runtime: Some("builtin_plan_mode".to_string()),
                cwd: None,
                output_cursor: 0,
                structured_content: Some(arguments),
                is_error: false,
            };
            persist_tool_result(
                state,
                prepared,
                messages,
                &call.id,
                PLAN_MODE_INTERACTION_TOOL_NAME,
                &result,
            )
            .await?;
            return Ok(true);
        }
        if prepared.plan_mode && call.function.name == TASK_PLANNING_TOOL_NAME {
            let result = ToolResult::Blocked {
                reason:
                    "task_planning is unavailable in Plan Mode; use plan_mode_interaction instead."
                        .to_string(),
                code: Some("PlanModeToolDisabled".to_string()),
                details: None,
            };
            let result = persist_tool_result(
                state,
                prepared,
                messages,
                &call.id,
                TASK_PLANNING_TOOL_NAME,
                &result,
            )
            .await?;
            emit(
                events,
                AgentRunEvent::ToolResult {
                    call_id: call.id.clone(),
                    result,
                },
            )
            .await?;
            continue;
        }
        emit(
            events,
            AgentRunEvent::ToolCall {
                call_id: call.id.clone(),
                name: call.function.name.clone(),
                arguments: display_arguments,
                permission_mode: prepared.tools_config.terminal.permission_mode.clone(),
            },
        )
        .await?;

        let validation_error = if call.id.is_empty() {
            Some("tool call id cannot be empty".to_string())
        } else if call.id.len() > MAX_TOOL_CALL_ID_BYTES {
            Some(format!(
                "tool call id exceeds {MAX_TOOL_CALL_ID_BYTES} bytes"
            ))
        } else if !budget.seen_call_ids.insert(call.id.clone()) {
            Some("duplicate tool call id in this run".to_string())
        } else if index >= MAX_TOOL_CALLS_PER_ITERATION {
            Some(format!(
                "tool call limit per iteration ({MAX_TOOL_CALLS_PER_ITERATION}) exceeded"
            ))
        } else if budget.total_calls >= MAX_TOTAL_TOOL_CALLS {
            Some(format!(
                "total tool call limit ({MAX_TOTAL_TOOL_CALLS}) exceeded"
            ))
        } else {
            budget.total_calls += 1;
            None
        };
        let coding = call.function.name == "t3_code_delegate";
        let action = parsed_arguments
            .as_ref()
            .ok()
            .and_then(|v| v["action"].as_str())
            .unwrap_or("auto")
            .to_owned();
        let submit = coding
            && matches!(
                action.as_str(),
                "auto" | "new" | "continue" | "steer" | "queue"
            );
        let launch = submit && !matches!(action.as_str(), "steer" | "queue");
        let blocked_in_plan_mode = prepared.plan_mode
            && (coding
                || (call.function.name == "t3_code_config"
                    && !PLAN_MODE_T3_CONFIG_ACTIONS.contains(&action.as_str())));
        let result = if blocked_in_plan_mode {
            ToolResult::Blocked {
                reason: "Plan Mode only allows read-only T3 Code configuration queries.".into(),
                code: Some("PlanModeToolDisabled".into()),
                details: None,
            }
        } else if let Some(message) = validation_error {
            ToolResult::Error { message }
        } else if call.function.name.starts_with("group_") {
            match parsed_arguments {
                Ok(arguments) if arguments.is_object() => {
                    crate::app::groups::execute(state, prepared, &call.function.name, arguments)
                        .await
                }
                _ => ToolResult::Error {
                    message: "group tool arguments must be a JSON object".into(),
                },
            }
        } else {
            match parsed_arguments {
                Ok(Value::Object(mut map)) => {
                    if launch && let Some(shortcut) = coding_shortcut(&prepared.user_message) {
                        for key in [
                            "action",
                            "thread",
                            "project",
                            "provider",
                            "model",
                            "runtime_mode",
                            "model_options",
                            "delegation_id",
                        ] {
                            map.remove(key);
                        }
                        if let Some(settings) = shortcut.coding.as_ref() {
                            for key in [
                                "thread",
                                "project",
                                "provider",
                                "model",
                                "runtime_mode",
                                "model_options",
                            ] {
                                if let Some(value) = settings.get(key) {
                                    map.insert(key.into(), value.clone());
                                }
                            }
                        }
                    } else if launch
                        && !map.contains_key("provider")
                        && map.get("thread").is_none_or(|target| target == "new")
                        && action != "continue"
                        && let Some(provider) =
                            super::delegations::named_provider(&prepared.user_message.content)
                    {
                        map.insert("provider".into(), Value::String(provider.into()));
                    }
                    if coding && !submit {
                        map.remove("task");
                    }
                    if launch
                        && !prepared.user_message.attachments.is_empty()
                        && !map.contains_key("attachments")
                    {
                        let attachments: Vec<_> = (1..=prepared.user_message.attachments.len())
                            .map(|n| n.to_string())
                            .collect();
                        map.insert("attachments".into(), serde_json::json!(attachments));
                    }
                    let context = ToolExecutionContext {
                        coding_message_id: submit.then_some(prepared.user_message.id),
                        agent_id: prepared.agent.id,
                        conversation_id: prepared.user_message.conversation_id,
                        call_id: call.id.clone(),
                        tools_config: prepared.tools_config.clone(),
                        store: state.store.clone(),
                        terminal_manager: state.terminal_manager.clone(),
                        approval_manager: state.approval_manager.clone(),
                        event_sender: None,
                        web_search_provenance: budget.web_search_provenance.clone(),
                        supports_multimodal: model_supports_multimodal(prepared),
                        llm_registry: state.llm_registry.clone(),
                        mcp_manager: state.mcp_manager.clone(),
                    };
                    execute_tool_with_events(
                        state,
                        ToolSnapshots {
                            skills: &prepared.skill_snapshot,
                            mcp_servers,
                        },
                        &call.function.name,
                        Value::Object(map),
                        context,
                        events,
                        iteration,
                    )
                    .await
                }
                Ok(other) => ToolResult::Error {
                    message: format!("Invalid tool arguments: expected a JSON object, got {other}"),
                },
                Err(error) => ToolResult::Error {
                    message: format!("Invalid tool arguments: {error}"),
                },
            }
        };
        let result = if append_task_plan_progress && index + 1 == call_count {
            append_task_plan_progress_to_result(
                state,
                prepared.user_message.conversation_id,
                result,
            )
            .await?
        } else {
            result
        };
        let event_result = persist_tool_result(
            state,
            prepared,
            messages,
            &call.id,
            &call.function.name,
            &result,
        )
        .await?;
        if coding
            && (launch || action == "wait")
            && let Some(id) = crate::tools::registry::coding_agent::finished_delegation_id(&result)
        {
            let mut job = state
                .store
                .delegation(prepared.user_message.conversation_id, id)
                .await?;
            if job.terminal() && !job.notified {
                job.notified = true;
                state.store.save_delegation(&mut job).await?;
            }
        }
        emit(
            events,
            AgentRunEvent::ToolResult {
                call_id: call.id.clone(),
                result: event_result,
            },
        )
        .await?;
        if call.function.name == "group_reply" && matches!(result, ToolResult::Completed { .. }) {
            if let Some(id) = prepared.group_context.as_ref().and_then(|c| c.dispatch_id) {
                let dispatch = state.store.get_group_dispatch(id).await?;
                let reply = crate::app::groups::message(
                    prepared.user_message.conversation_id,
                    prepared.agent.id,
                    ChatRole::Assistant,
                    dispatch.report.unwrap_or_default(),
                );
                state
                    .store
                    .upsert_conversation_message(reply.conversation_id, reply.clone())
                    .await?;
                emit(events, AgentRunEvent::Assistant(reply)).await?;
            }
            return Ok(true);
        }
    }
    Ok(false)
}

#[allow(clippy::too_many_arguments)]
async fn execute_parallel_mcp_calls(
    state: &AppState,
    prepared: &PreparedChat,
    messages: &mut Vec<ChatMessage>,
    tool_calls: Vec<ToolCall>,
    budget: &mut ToolBudget,
    events: &Option<mpsc::Sender<AgentRunEvent>>,
    iteration: usize,
    append_task_plan_progress: bool,
    mcp_servers: &[McpServer],
) -> AppResult<()> {
    let call_count = tool_calls.len();
    let skill_snapshot = &prepared.skill_snapshot;
    let mut pending = Vec::new();
    let mut results = Vec::new();
    for (index, call) in tool_calls.into_iter().enumerate() {
        let parsed_arguments = serde_json::from_str::<Value>(&call.function.arguments);
        let display_arguments = parsed_arguments
            .as_ref()
            .ok()
            .filter(|value| value.is_object())
            .cloned()
            .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
        emit(
            events,
            AgentRunEvent::Phase {
                phase: AgentRunPhase::ExecutingTool,
                iteration,
                call_id: Some(call.id.clone()),
            },
        )
        .await?;
        emit(
            events,
            AgentRunEvent::ToolCall {
                call_id: call.id.clone(),
                name: call.function.name.clone(),
                arguments: display_arguments,
                permission_mode: prepared.tools_config.terminal.permission_mode.clone(),
            },
        )
        .await?;

        let validation_error = if call.id.is_empty() {
            Some("tool call id cannot be empty".to_string())
        } else if call.id.len() > MAX_TOOL_CALL_ID_BYTES {
            Some(format!(
                "tool call id exceeds {MAX_TOOL_CALL_ID_BYTES} bytes"
            ))
        } else if !budget.seen_call_ids.insert(call.id.clone()) {
            Some("duplicate tool call id in this run".to_string())
        } else if index >= MAX_TOOL_CALLS_PER_ITERATION {
            Some(format!(
                "tool call limit per iteration ({MAX_TOOL_CALLS_PER_ITERATION}) exceeded"
            ))
        } else if budget.total_calls >= MAX_TOTAL_TOOL_CALLS {
            Some(format!(
                "total tool call limit ({MAX_TOTAL_TOOL_CALLS}) exceeded"
            ))
        } else {
            budget.total_calls += 1;
            None
        };
        if let Some(message) = validation_error {
            results.push((index, call, ToolResult::Error { message }));
            continue;
        }
        let Ok(Value::Object(map)) = parsed_arguments else {
            let result = match parsed_arguments {
                Ok(other) => ToolResult::Error {
                    message: format!("Invalid tool arguments: expected a JSON object, got {other}"),
                },
                Err(error) => ToolResult::Error {
                    message: format!("Invalid tool arguments: {error}"),
                },
            };
            results.push((index, call, result));
            continue;
        };
        let context = ToolExecutionContext {
            coding_message_id: None,
            agent_id: prepared.agent.id,
            conversation_id: prepared.user_message.conversation_id,
            call_id: call.id.clone(),
            tools_config: prepared.tools_config.clone(),
            store: state.store.clone(),
            terminal_manager: state.terminal_manager.clone(),
            approval_manager: state.approval_manager.clone(),
            event_sender: None,
            web_search_provenance: budget.web_search_provenance.clone(),
            supports_multimodal: model_supports_multimodal(prepared),
            llm_registry: state.llm_registry.clone(),
            mcp_manager: state.mcp_manager.clone(),
        };
        pending.push((index, call, map, context));
    }

    let executions = futures_util::stream::iter(pending.into_iter().map(
        |(index, call, map, context)| async move {
            let result = execute_tool_with_events(
                state,
                ToolSnapshots {
                    skills: skill_snapshot,
                    mcp_servers,
                },
                &call.function.name,
                Value::Object(map),
                context,
                events,
                iteration,
            )
            .await;
            (index, call, result)
        },
    ))
    .buffer_unordered(MAX_TOOL_CALLS_PER_ITERATION);
    // Invalid calls already have a result. Persist those and then each tool
    // completion immediately, while slower tools are still running.
    let completed = futures_util::stream::iter(results).chain(executions);
    persist_parallel_results(
        state,
        prepared,
        messages,
        completed,
        events,
        append_task_plan_progress,
        call_count,
    )
    .await
}

pub(super) async fn persist_parallel_results(
    state: &AppState,
    prepared: &PreparedChat,
    messages: &mut Vec<ChatMessage>,
    completed: impl futures_util::Stream<Item = (usize, ToolCall, ToolResult)>,
    events: &Option<mpsc::Sender<AgentRunEvent>>,
    append_task_plan_progress: bool,
    call_count: usize,
) -> AppResult<()> {
    tokio::pin!(completed);
    let mut saved = Vec::with_capacity(call_count);
    while let Some((index, call, result)) = completed.next().await {
        let result = if append_task_plan_progress && index + 1 == call_count {
            append_task_plan_progress_to_result(
                state,
                prepared.user_message.conversation_id,
                result,
            )
            .await?
        } else {
            result
        };
        let (message, result) =
            store_tool_result(state, prepared, &call.id, &call.function.name, &result).await?;
        saved.push((index, message));
        emit(
            events,
            AgentRunEvent::ToolResult {
                call_id: call.id,
                result,
            },
        )
        .await?;
    }
    // Model context stays deterministic even when persistence and UI updates
    // follow completion order. All responses belong to the same call batch.
    saved.sort_by_key(|(index, _)| *index);
    messages.extend(saved.into_iter().map(|(_, message)| message));

    Ok(())
}

async fn append_task_plan_progress_to_result(
    state: &AppState,
    conversation_id: Uuid,
    mut result: ToolResult,
) -> AppResult<ToolResult> {
    // The last call in the batch may have just completed the plan.
    let Some(plan) = state.store.read_task_plan(conversation_id).await? else {
        return Ok(result);
    };
    let notice = format_task_plan_progress(&plan);
    match &mut result {
        ToolResult::Completed { stdout, .. } => append_progress_to_stdout(stdout, &notice),
        ToolResult::Running { message, .. } => message.push_str(&notice),
        ToolResult::Blocked { reason, .. } => reason.push_str(&notice),
        ToolResult::Rejected { reason } => reason.push_str(&notice),
        ToolResult::Interrupted { reason } => reason.push_str(&notice),
        ToolResult::Error { message } => message.push_str(&notice),
        ToolResult::PendingApproval { .. } => {}
    }
    Ok(result)
}

fn append_progress_to_stdout(stdout: &mut String, notice: &str) {
    if let Ok(Value::Object(mut object)) = serde_json::from_str::<Value>(stdout.as_str()) {
        object.insert(
            "task_plan_progress".to_string(),
            Value::String(notice.trim().to_string()),
        );
        *stdout = Value::Object(object).to_string();
    } else {
        stdout.push_str(notice);
    }
}

fn format_task_plan_progress(plan: &TaskPlan) -> String {
    let Some(index) = plan
        .plan
        .iter()
        .position(|item| item.status != TaskPlanItemStatus::Completed)
    else {
        return String::new();
    };
    let current = &plan.plan[index].step;
    let item = index + 1;
    let planning_id = plan.public_id();
    let steps = plan
        .plan
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let item_status = match &item.status {
                TaskPlanItemStatus::Pending => "待处理",
                TaskPlanItemStatus::InProgress => "进行中",
                TaskPlanItemStatus::Completed => "已完成",
            };
            format!("{}. [{}] {}", index + 1, item_status, item.step)
        })
        .collect::<Vec<_>>()
        .join("\n");

    format!(
        "\n\n【任务规划进度提醒】\n当前进度：\n{steps}\n当前步骤：{current}\n请只判断当前步骤是否完成：如果当前步骤已完成，请调用 {TASK_PLANNING_TOOL_NAME}，传入 action=set_status、planning_id={planning_id}、item={item}、status=completed；如果当前步骤尚未完成，请继续执行当前步骤，不要开始其他计划步骤。"
    )
}

fn tool_calls_with_permission_mode(
    tool_calls: &[ToolCall],
    permission_mode: &TerminalPermissionMode,
) -> Value {
    let mut value = serde_json::to_value(tool_calls).unwrap_or(Value::Array(Vec::new()));
    if let Value::Array(calls) = &mut value {
        for call in calls {
            if let Value::Object(call) = call {
                call.insert(
                    "permission_mode".to_string(),
                    serde_json::to_value(permission_mode).unwrap_or(Value::Null),
                );
            }
        }
    }
    value
}

/// Keep assistant tool-call history protocol-valid even when a provider emits
/// malformed arguments. The original call is still used for execution so the
/// tool result reports the actual parsing error.
fn sanitize_tool_calls_for_history(tool_calls: &[ToolCall]) -> Vec<ToolCall> {
    tool_calls
        .iter()
        .cloned()
        .map(|mut call| {
            let valid_object = serde_json::from_str::<Value>(&call.function.arguments)
                .ok()
                .is_some_and(|value| value.is_object());
            if !valid_object {
                tracing::warn!(
                    call_id = %call.id,
                    tool = %call.function.name,
                    argument_bytes = call.function.arguments.len(),
                    "normalizing malformed tool-call arguments before persisting assistant history"
                );
                call.function.arguments = "{}".to_string();
            }
            call
        })
        .collect()
}

struct IterationOutput {
    message_id: Uuid,
    created_at: chrono::DateTime<Utc>,
    output: ChatCompletionOutput,
    prompt_estimate: u64,
}

fn classify_input_error(error: AppError) -> AppError {
    if matches!(&error, AppError::Llm(message) if crate::llm::http::is_context_overflow(message)) {
        AppError::ContextOverflow
    } else {
        error
    }
}

/// Retry only the rejected model call, never the tools that produced its input.
async fn request_with_recovery(
    runtime: &AgentRuntime<'_>,
    messages: &mut Vec<ChatMessage>,
    tools: Option<&[ToolDefinition]>,
    plan: Option<&TaskPlan>,
    compaction: &mut CompactionState,
    iteration: usize,
) -> AppResult<IterationOutput> {
    for recovery in 0..=2 {
        ensure_messages_within_context(runtime, messages, tools, plan, compaction, recovery)
            .await?;
        let fixed = if tools.is_some() {
            compaction.fixed_tokens_with_tools
        } else {
            compaction.fixed_tokens_without_tools
        };
        let prompt = crate::app::context_compress::projected_request_tokens_with_fixed(
            messages,
            &compaction.config,
            fixed,
        );
        let context_size = compaction.config.context_size;
        emit(
            runtime.events,
            AgentRunEvent::ContextUsage {
                total_tokens: prompt,
                context_size,
                estimated: true,
            },
        )
        .await?;
        emit(
            runtime.events,
            AgentRunEvent::Phase {
                phase: AgentRunPhase::WaitingForModel,
                iteration,
                call_id: None,
            },
        )
        .await?;
        match run_llm_iteration(
            runtime,
            messages,
            tools.map(<[_]>::to_vec),
            prompt,
            context_size,
        )
        .await
        {
            Err(AppError::ContextOverflow) => continue,
            result => return result,
        }
    }
    Err(AppError::Llm(
        "自动压缩和进一步裁剪后仍超出模型上下文，请缩短输入或减少工具定义。".into(),
    ))
}

async fn run_llm_iteration(
    runtime: &AgentRuntime<'_>,
    messages: &[ChatMessage],
    tools: Option<Vec<ToolDefinition>>,
    prompt: u64,
    context_size: u32,
) -> AppResult<IterationOutput> {
    if runtime.use_streaming_llm {
        stream_llm_iteration(runtime, messages, tools, prompt, context_size).await
    } else {
        let completion = runtime.client.complete(
            &runtime.prepared.agent,
            &runtime.prepared.provider,
            messages,
            &runtime.prepared.system_prompt,
            runtime.options.clone(),
            tools,
        );
        let output = if let Some(sender) = runtime.events {
            tokio::select! {
                result = completion => result.map_err(classify_input_error)?,
                _ = sender.closed() => {
                    return Err(AppError::Llm("stream client disconnected".to_string()));
                }
            }
        } else {
            completion.await.map_err(classify_input_error)?
        };
        validate_tool_call_sizes(&output.tool_calls)?;
        Ok(IterationOutput {
            prompt_estimate: prompt,
            message_id: Uuid::new_v4(),
            created_at: Utc::now(),
            output,
        })
    }
}

fn validate_tool_call_sizes(calls: &[ToolCall]) -> AppResult<()> {
    let mut total = 0_usize;
    if calls.len() > MAX_TOOL_CALLS_PER_ITERATION {
        return Err(AppError::Llm(
            "tool call count exceeded the iteration limit".into(),
        ));
    }
    for call in calls {
        total = total.saturating_add(call.function.arguments.len());
        if call.id.len() > MAX_TOOL_CALL_ID_BYTES || call.function.name.len() > MAX_TOOL_NAME_BYTES
        {
            return Err(AppError::Llm(
                "tool call identifier or name exceeded its size limit".into(),
            ));
        }
        validate_tool_argument_sizes(&call.function.name, call.function.arguments.len(), total)?;
    }
    Ok(())
}

fn validate_tool_argument_sizes(
    tool: &str,
    call_bytes: usize,
    total_bytes: usize,
) -> AppResult<()> {
    if call_bytes > MAX_TOOL_ARGUMENT_BYTES {
        return Err(AppError::Llm(format!(
            "tool arguments exceeded the per-call limit for {tool:?}: {call_bytes} bytes > \
             {MAX_TOOL_ARGUMENT_BYTES} bytes (4 MiB). Split large file changes into smaller \
             calls or use targeted edits instead of rewriting whole files; the oversized call was not executed."
        )));
    }
    if total_bytes > MAX_TOTAL_TOOL_ARGUMENT_BYTES {
        return Err(AppError::Llm(format!(
            "total tool arguments exceeded the iteration limit: {total_bytes} bytes > \
             {MAX_TOTAL_TOOL_ARGUMENT_BYTES} bytes (8 MiB). Send fewer or smaller tool calls per response; \
             no calls from this response were executed."
        )));
    }
    Ok(())
}

/// Mutable state of one streamed assistant message.
struct StreamAccumulator {
    message_id: Uuid,
    created_at: chrono::DateTime<Utc>,
    content: String,
    reasoning_content: String,
    openai_response_items: Vec<Value>,
    persisted: bool,
    persisted_bytes: usize,
    last_save: Instant,
}

#[derive(Clone, Copy)]
enum StreamDeltaKind {
    Text,
    Reasoning,
}

/// Persist the partial message as failed, then hand back the error.
async fn fail_stream(
    runtime: &AgentRuntime<'_>,
    acc: &StreamAccumulator,
    error: AppError,
) -> AppError {
    mark_interrupted(runtime.state, runtime.prepared, acc).await;
    error
}

async fn append_delta_and_persist(
    runtime: &AgentRuntime<'_>,
    acc: &mut StreamAccumulator,
    delta: String,
    kind: StreamDeltaKind,
) -> AppResult<()> {
    let (buffer_len, overflow_label) = match kind {
        StreamDeltaKind::Text => (acc.content.len(), "response"),
        StreamDeltaKind::Reasoning => (acc.reasoning_content.len(), "reasoning"),
    };
    if buffer_len.saturating_add(delta.len()) > MAX_STREAM_CONTENT_BYTES {
        let error = AppError::Llm(format!(
            "streamed {overflow_label} exceeded {MAX_STREAM_CONTENT_BYTES} bytes"
        ));
        return Err(fail_stream(runtime, acc, error).await);
    }
    let event = match kind {
        StreamDeltaKind::Text => {
            acc.content.push_str(&delta);
            AgentRunEvent::Delta(delta)
        }
        StreamDeltaKind::Reasoning => {
            acc.reasoning_content.push_str(&delta);
            AgentRunEvent::ReasoningDelta(delta)
        }
    };
    if emit(runtime.events, event).await.is_err() {
        let error = AppError::Llm("stream client disconnected".to_string());
        return Err(fail_stream(runtime, acc, error).await);
    }
    let streamed_bytes = acc
        .content
        .len()
        .saturating_add(acc.reasoning_content.len());
    if !acc.persisted
        || streamed_bytes.saturating_sub(acc.persisted_bytes) >= STREAM_SAVE_BYTES
        || acc.last_save.elapsed() >= STREAM_SAVE_INTERVAL
    {
        let message = partial_assistant(
            runtime.prepared,
            acc.message_id,
            acc.created_at,
            &acc.content,
            &acc.reasoning_content,
            &acc.openai_response_items,
        );
        if let Err(error) = runtime
            .state
            .store
            .upsert_conversation_message(message.conversation_id, message)
            .await
        {
            return Err(fail_stream(runtime, acc, error).await);
        }
        acc.persisted = true;
        acc.persisted_bytes = streamed_bytes;
        acc.last_save = Instant::now();
    }
    Ok(())
}

async fn stream_llm_iteration(
    runtime: &AgentRuntime<'_>,
    messages: &[ChatMessage],
    tools: Option<Vec<ToolDefinition>>,
    prompt: u64,
    context_size: u32,
) -> AppResult<IterationOutput> {
    let mut acc = StreamAccumulator {
        message_id: Uuid::new_v4(),
        created_at: Utc::now(),
        content: String::new(),
        reasoning_content: String::new(),
        openai_response_items: Vec::new(),
        persisted: false,
        persisted_bytes: 0,
        last_save: Instant::now(),
    };
    let mut calls: BTreeMap<usize, ToolCallBuilder> = BTreeMap::new();
    let mut argument_bytes = 0_usize;
    let mut response_item_bytes = 0_usize;
    let mut finished_with_tool_calls = None;
    let mut usage = TokenUsage::default();
    let mut stream = runtime
        .client
        .stream(
            &runtime.prepared.agent,
            &runtime.prepared.provider,
            messages,
            &runtime.prepared.system_prompt,
            runtime.options.clone(),
            tools,
        )
        .await
        .map_err(classify_input_error)?;

    let mut live_prompt = prompt;
    let mut live_output = super::context_compress::TextTokenEstimate::default();
    let mut last_update = Instant::now();
    loop {
        let next = if let Some(sender) = runtime.events {
            tokio::select! {
                event = stream.next() => event,
                _ = sender.closed() => {
                    let error = AppError::Llm("stream client disconnected".to_string());
                    return Err(fail_stream(runtime, &acc, error).await);
                }
            }
        } else {
            stream.next().await
        };
        let Some(event) = next else {
            break;
        };
        let event = match event {
            Ok(event) => event,
            Err(error) => {
                // Once output is visible, replaying the request would duplicate it.
                if !acc.persisted && acc.openai_response_items.is_empty() && calls.is_empty() {
                    return Err(classify_input_error(error));
                }
                return Err(fail_stream(runtime, &acc, error).await);
            }
        };
        // Accumulate across chunks so a stream of one-character deltas is not
        // rounded up to one token per event. Publish at most five estimates/s.
        if let StreamEvent::TextDelta(text)
        | StreamEvent::ReasoningDelta(text)
        | StreamEvent::ToolCallArgsDelta {
            arguments: text, ..
        } = &event
        {
            live_output.push(text);
            if last_update.elapsed() >= Duration::from_millis(200) {
                emit(
                    runtime.events,
                    AgentRunEvent::ContextUsage {
                        total_tokens: live_prompt.saturating_add(live_output.tokens()),
                        context_size,
                        estimated: true,
                    },
                )
                .await?;
                last_update = Instant::now();
            }
        }
        match event {
            StreamEvent::TextDelta(delta) => {
                append_delta_and_persist(runtime, &mut acc, delta, StreamDeltaKind::Text).await?;
            }
            StreamEvent::ReasoningDelta(delta) => {
                append_delta_and_persist(runtime, &mut acc, delta, StreamDeltaKind::Reasoning)
                    .await?;
            }
            StreamEvent::OpenAiResponseItem(item) => {
                if !acc
                    .openai_response_items
                    .iter()
                    .any(|existing| existing == &item)
                {
                    let bytes = crate::llm::types::json_bytes(&item);
                    if acc.openai_response_items.len() >= MAX_RESPONSE_ITEMS
                        || response_item_bytes.saturating_add(bytes) > MAX_STREAM_CONTENT_BYTES
                    {
                        let error =
                            AppError::Llm("response items exceeded the stream budget".into());
                        return Err(fail_stream(runtime, &acc, error).await);
                    }
                    response_item_bytes += bytes;
                    acc.openai_response_items.push(item);
                }
            }
            StreamEvent::ToolCallStart { index, id, name } => {
                if id.len() > MAX_TOOL_CALL_ID_BYTES || name.len() > MAX_TOOL_NAME_BYTES {
                    let error = AppError::Llm(
                        "tool call identifier or name exceeded its size limit".into(),
                    );
                    return Err(fail_stream(runtime, &acc, error).await);
                }
                let builder = match stream_tool_builder(&mut calls, index) {
                    Ok(builder) => builder,
                    Err(error) => return Err(fail_stream(runtime, &acc, error).await),
                };
                if !id.is_empty() {
                    builder.id = id;
                }
                if !name.is_empty() {
                    builder.name = name;
                }
                if !builder.started_emitted && !builder.id.is_empty() && !builder.name.is_empty() {
                    builder.started_emitted = true;
                    emit(
                        runtime.events,
                        AgentRunEvent::ToolCallStarted {
                            call_id: builder.id.clone(),
                            name: builder.name.clone(),
                            permission_mode: runtime
                                .prepared
                                .tools_config
                                .terminal
                                .permission_mode
                                .clone(),
                        },
                    )
                    .await?;
                }
            }
            StreamEvent::ToolCallArgsDelta { index, arguments } => {
                let builder = match stream_tool_builder(&mut calls, index) {
                    Ok(builder) => builder,
                    Err(error) => return Err(fail_stream(runtime, &acc, error).await),
                };
                if let Err(error) = validate_tool_argument_sizes(
                    &builder.name,
                    builder.arguments.len().saturating_add(arguments.len()),
                    argument_bytes.saturating_add(arguments.len()),
                ) {
                    return Err(fail_stream(runtime, &acc, error).await);
                }
                argument_bytes += arguments.len();
                builder.arguments.push_str(&arguments);
                if !builder.id.is_empty() {
                    emit(
                        runtime.events,
                        AgentRunEvent::ToolCallArgsDelta {
                            call_id: builder.id.clone(),
                            arguments,
                        },
                    )
                    .await?;
                }
            }
            StreamEvent::Usage(value) => {
                usage = value.normalized();
                if usage.total_prompt_tokens > 0 {
                    live_prompt = usage
                        .total_prompt_tokens
                        .saturating_add(usage.output_tokens);
                    live_output = Default::default();
                    emit(
                        runtime.events,
                        AgentRunEvent::ContextUsage {
                            total_tokens: live_prompt,
                            context_size,
                            estimated: false,
                        },
                    )
                    .await?;
                    last_update = Instant::now();
                }
            }
            StreamEvent::FinishedWithToolCalls => {
                finished_with_tool_calls = Some(true);
            }
            StreamEvent::Finished => {
                finished_with_tool_calls.get_or_insert(false);
            }
        }
    }

    let Some(finished_with_tool_calls) = finished_with_tool_calls else {
        let error = AppError::Llm("LLM stream ended before a completion event".to_string());
        return Err(fail_stream(runtime, &acc, error).await);
    };
    let tool_calls = calls
        .into_values()
        .map(|builder| {
            if builder.id.is_empty() || builder.name.is_empty() {
                return Err(AppError::Llm(
                    "LLM stream ended with an incomplete tool call".to_string(),
                ));
            }
            Ok(ToolCall {
                id: builder.id,
                kind: "function".to_string(),
                function: ToolCallFunction {
                    name: builder.name,
                    arguments: builder.arguments,
                },
            })
        })
        .collect::<AppResult<Vec<_>>>();
    let tool_calls = match tool_calls {
        Ok(tool_calls) => tool_calls,
        Err(error) => return Err(fail_stream(runtime, &acc, error).await),
    };
    if finished_with_tool_calls && tool_calls.is_empty() {
        let error = AppError::Llm(
            "LLM reported tool calls but did not provide a complete tool call".to_string(),
        );
        return Err(fail_stream(runtime, &acc, error).await);
    }

    Ok(IterationOutput {
        prompt_estimate: prompt,
        message_id: acc.message_id,
        created_at: acc.created_at,
        output: ChatCompletionOutput {
            content: acc.content,
            reasoning_content: acc.reasoning_content,
            openai_response_items: acc.openai_response_items,
            tool_calls,
            usage,
        },
    })
}

#[derive(Default)]
struct ToolCallBuilder {
    id: String,
    name: String,
    arguments: String,
    started_emitted: bool,
}

fn stream_tool_builder(
    calls: &mut BTreeMap<usize, ToolCallBuilder>,
    index: usize,
) -> AppResult<&mut ToolCallBuilder> {
    if !calls.contains_key(&index) && calls.len() >= MAX_TOOL_CALLS_PER_ITERATION {
        return Err(AppError::Llm(format!(
            "tool call limit per iteration ({MAX_TOOL_CALLS_PER_ITERATION}) exceeded"
        )));
    }
    Ok(calls.entry(index).or_default())
}

struct ToolSnapshots<'a> {
    skills: &'a [crate::domain::SkillManifest],
    mcp_servers: &'a [McpServer],
}

async fn execute_tool_with_events(
    state: &AppState,
    snapshots: ToolSnapshots<'_>,
    name: &str,
    arguments: Value,
    mut context: ToolExecutionContext,
    events: &Option<mpsc::Sender<AgentRunEvent>>,
    iteration: usize,
) -> ToolResult {
    if crate::skills::is_skill_tool(name) {
        return state
            .skill_manager
            .execute_tool_with_snapshot(snapshots.skills, name, arguments)
            .await;
    }
    if crate::tools::mcp::is_mcp_tool(name) {
        let execution =
            state
                .mcp_manager
                .execute_tool_from_snapshot(snapshots.mcp_servers, name, arguments);
        tokio::pin!(execution);
        if let Some(run_sender) = events.clone() {
            return tokio::select! {
                result = &mut execution => result,
                _ = run_sender.closed() => ToolResult::Rejected {
                    reason: "Approval client disconnected".to_string(),
                },
            };
        }
        return execution.await;
    }
    let Some(run_sender) = events.clone() else {
        return state.tool_registry.execute(name, arguments, context).await;
    };
    let (tool_sender, mut tool_receiver) = mpsc::channel(16);
    let terminal_manager = context.terminal_manager.clone();
    let conversation_id = context.conversation_id;
    context.event_sender = Some(tool_sender);
    let execution = state.tool_registry.execute(name, arguments, context);
    tokio::pin!(execution);
    loop {
        tokio::select! {
            result = &mut execution => return result,
            _ = run_sender.closed() => {
                terminal_manager.stop_for_conversation(conversation_id).await;
                return ToolResult::Rejected {
                    reason: "Approval client disconnected".to_string(),
                };
            }
            event = tool_receiver.recv() => {
                let Some(event) = event else { continue; };
                let mapped = match event {
                    ToolExecutionEvent::ApprovalRequired {
                        call_id,
                        agent_id,
                        command,
                        approval_id,
                        cwd,
                        runtime,
                        permission,
                        justification,
                        background,
                    } => {
                        if run_sender
                            .send(AgentRunEvent::Phase {
                                phase: AgentRunPhase::WaitingForApproval,
                                iteration,
                                call_id: Some(call_id.clone()),
                            })
                            .await
                            .is_err()
                        {
                            return ToolResult::Rejected {
                                reason: "Approval client disconnected".to_string(),
                            };
                        }
                        AgentRunEvent::ApprovalRequired {
                            call_id,
                            agent_id,
                            command,
                            approval_id,
                            cwd,
                            runtime,
                            permission,
                            justification,
                            background,
                        }
                    }
                };
                if run_sender.send(mapped).await.is_err() {
                    return ToolResult::Rejected {
                        reason: "Approval client disconnected".to_string(),
                    };
                }
            }
        }
    }
}

async fn persist_tool_result(
    state: &AppState,
    prepared: &PreparedChat,
    messages: &mut Vec<ChatMessage>,
    call_id: &str,
    tool_name: &str,
    result: &ToolResult,
) -> AppResult<Value> {
    let (message, event) = store_tool_result(state, prepared, call_id, tool_name, result).await?;
    messages.push(message);
    Ok(event)
}

async fn store_tool_result(
    state: &AppState,
    prepared: &PreparedChat,
    call_id: &str,
    tool_name: &str,
    result: &ToolResult,
) -> AppResult<(ChatMessage, Value)> {
    // Persist and re-send a compact tool payload: drop volatile fields like
    // duration_ms and trim oversized stdout/stderr so prompt-cache tails stay smaller.
    let content = tool_result_content_for_message(tool_name, result);
    let attachments = tool_result_image_attachments(result);
    let tool_message = ChatMessage {
        id: Uuid::new_v4(),
        agent_id: prepared.agent.id,
        conversation_id: prepared.user_message.conversation_id,
        role: ChatRole::Tool,
        content,
        reasoning_content: None,
        status: ChatMessageStatus::Done,
        created_at: Utc::now(),
        tool_calls: None,
        tool_call_id: Some(call_id.to_string()),
        attachments,
        openai_response_items: Vec::new(),
        usage: None,
        shortcut_actions: Vec::new(),
        system_event: None,
    };
    state
        .store
        .append_conversation_messages(
            tool_message.conversation_id,
            std::slice::from_ref(&tool_message),
        )
        .await?;
    if let Some(public_id) = task_plan_public_id_from_result(result)
        && let Some(planning_id) = state
            .store
            .resolve_task_plan_public_id(tool_message.conversation_id, &public_id)
            .await?
    {
        state
            .store
            .associate_task_plan_with_message(
                tool_message.conversation_id,
                planning_id,
                tool_message.id,
            )
            .await?;
    }
    let event = tool_event_result(&tool_message, result);
    let mut message_for_llm = tool_message;
    if matches!(result, ToolResult::Completed { runtime: Some(runtime), .. } if runtime == "builtin_multi_edit")
    {
        message_for_llm.content =
            super::tool_result::sanitize_stored_tool_content(&message_for_llm.content);
    }
    // Persisted tool attachments remain file-backed, but the next chat
    // completion needs self-contained raster image data. Normalize only the
    // transient copy so history and frontend rendering keep using the compact
    // local attachment references.
    crate::app::chat::prepare_attachments_for_model(
        &mut message_for_llm,
        model_supports_multimodal(prepared),
    )
    .await?;
    Ok((message_for_llm, event))
}

// Build the public projection before normalizing local paths for the model.
// Replaying a tool result must never retain the original image bodies.
fn tool_event_result(message: &ChatMessage, result: &ToolResult) -> Value {
    let mut event = super::tool_result::sanitize_tool_result_for_llm(result);
    if !message.attachments.is_empty() {
        let previews = message
            .attachments
            .iter()
            .enumerate()
            .map(|(ordinal, image)| {
                if matches!(image.source, crate::domain::ImageSource::Base64 { .. }) {
                    let url = crate::storage::tool_image_url(
                        message.conversation_id,
                        message.id,
                        ordinal,
                    );
                    serde_json::json!({
                        "id": image.id, "name": image.name, "media_type": image.media_type,
                        "is_mask": image.is_mask, "source_type": "url", "url": url
                    })
                } else {
                    serde_json::json!(image)
                }
            })
            .collect();
        event["attachments"] = Value::Array(previews);
    }
    event
}

fn model_supports_multimodal(prepared: &PreparedChat) -> bool {
    prepared
        .provider
        .model_configs
        .iter()
        .find(|config| config.model_id == prepared.agent.model_id)
        .is_some_and(|config| config.multimodal)
}

fn tool_result_image_attachments(result: &ToolResult) -> Vec<crate::domain::ImageAttachment> {
    let ToolResult::Completed {
        runtime: Some(runtime),
        structured_content: Some(value),
        ..
    } = result
    else {
        return Vec::new();
    };
    if runtime != "builtin_read_images" && runtime != "builtin_generate_image" {
        return Vec::new();
    }
    value
        .get("images")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|image| serde_json::from_value(image.clone()).ok())
        .collect()
}

fn task_plan_public_id_from_result(result: &ToolResult) -> Option<String> {
    let ToolResult::Completed { stdout, .. } = result else {
        return None;
    };
    let value = serde_json::from_str::<Value>(stdout).ok()?;
    if value.get("tool").and_then(Value::as_str) != Some(TASK_PLANNING_TOOL_NAME) {
        return None;
    }
    value
        .get("planning_id")
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn partial_assistant(
    prepared: &PreparedChat,
    message_id: Uuid,
    created_at: chrono::DateTime<Utc>,
    content: &str,
    reasoning_content: &str,
    response_items: &[Value],
) -> ChatMessage {
    ChatMessage {
        id: message_id,
        agent_id: prepared.agent.id,
        conversation_id: prepared.user_message.conversation_id,
        role: ChatRole::Assistant,
        content: content.to_string(),
        reasoning_content: (!reasoning_content.is_empty()).then(|| reasoning_content.to_string()),
        openai_response_items: response_items.to_vec(),
        status: ChatMessageStatus::Streaming,
        created_at,
        tool_calls: None,
        tool_call_id: None,
        attachments: Vec::new(),
        usage: None,
        shortcut_actions: Vec::new(),
        system_event: None,
    }
}

fn model_usage(prepared: &PreparedChat, result: &IterationOutput, fixed_tokens: u64) -> ModelUsage {
    use super::context_compress::estimate_text_tokens;
    let output = &result.output;
    let tokens = output.usage.clone().normalized();
    // Keep local estimates separate from billing and the provider's counters.
    let estimated_context_tokens = (tokens.total_prompt_tokens == 0 || tokens.output_tokens == 0)
        .then(|| {
            let prompt = if tokens.total_prompt_tokens > 0 {
                tokens.total_prompt_tokens
            } else {
                result.prompt_estimate
            };
            let completion = if tokens.output_tokens > 0 {
                tokens.output_tokens
            } else {
                estimate_text_tokens(&output.content)
                    + estimate_text_tokens(&output.reasoning_content)
                    + output
                        .tool_calls
                        .iter()
                        .map(|call| estimate_text_tokens(&call.function.arguments))
                        .sum::<u64>()
            };
            prompt.saturating_add(completion)
        });
    let config = prepared
        .provider
        .model_configs
        .iter()
        .find(|config| config.model_id == prepared.agent.model_id);
    // Missing unit prices are treated as 0 so partial configs still bill what is known.
    let cost_usd = Some(match config {
        Some(config) => {
            tokens.input_tokens as f64 * config.input_price.unwrap_or(0.0) / 1_000_000.0
                + tokens.output_tokens as f64 * config.output_price.unwrap_or(0.0) / 1_000_000.0
                + tokens.cache_write_tokens as f64 * config.cache_write_price.unwrap_or(0.0)
                    / 1_000_000.0
                + tokens.cache_read_tokens as f64 * config.cache_read_price.unwrap_or(0.0)
                    / 1_000_000.0
        }
        None => 0.0,
    });
    let total_tokens = tokens.total_tokens();
    ModelUsage {
        tokens,
        context_fixed_tokens: Some(fixed_tokens),
        estimated_context_tokens,
        total_tokens,
        cost_usd,
        image_count: None,
        provider_id: prepared.provider.id,
        model_id: prepared.agent.model_id.clone(),
    }
}

async fn mark_interrupted(state: &AppState, prepared: &PreparedChat, acc: &StreamAccumulator) {
    if !acc.persisted
        && acc.content.is_empty()
        && acc.reasoning_content.is_empty()
        && acc.openai_response_items.is_empty()
    {
        return;
    }
    let mut message = partial_assistant(
        prepared,
        acc.message_id,
        acc.created_at,
        &acc.content,
        &acc.reasoning_content,
        &acc.openai_response_items,
    );
    message.status = ChatMessageStatus::Failed;
    let _ = state
        .store
        .upsert_conversation_message(message.conversation_id, message)
        .await;
}

async fn emit(events: &Option<mpsc::Sender<AgentRunEvent>>, event: AgentRunEvent) -> AppResult<()> {
    if let Some(events) = events {
        events
            .send(event)
            .await
            .map_err(|_| AppError::Llm("stream client disconnected".to_string()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::tool_result::{sanitize_tool_result_for_llm, trim_chars};
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn ordinary_chat_waits_for_one_t3_result_without_a_shortcut() {
        check_chat_delegation(&[]).await;
    }

    #[tokio::test]
    async fn chat_forwards_stored_screenshot_without_extra_approval() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let png = crate::tools::registry::coding_agent::tests::screenshot_png();
        check_chat_delegation(&[crate::domain::ImageAttachment {
            id: "screen".into(),
            name: "screenshot.png".into(),
            media_type: "image/png".into(),
            is_mask: false,
            source: crate::domain::ImageSource::Base64 {
                data: STANDARD.encode(png),
            },
        }])
        .await;
    }

    async fn check_chat_delegation(attachments: &[crate::domain::ImageAttachment]) {
        let (_, state, conversation_id, _, _) = crate::app::tests::scripted_test_app(vec![]).await;
        let (draft, server, calls) =
            crate::tools::registry::coding_agent::tests::mock_t3_server("approval-required").await;
        let mcp = state.store.create_mcp_server(draft).await.unwrap();
        let agent_id = state
            .store
            .get_conversation(conversation_id)
            .await
            .unwrap()
            .agent_id;
        let mut config = state.store.read_agent_tools_config(agent_id).await.unwrap();
        config.coding_agent.enabled = true;
        config.coding_agent.mcp_server_id = Some(mcp.id);
        state
            .store
            .update_agent_tools_config(agent_id, config)
            .await
            .unwrap();
        let mut prepared = crate::app::chat::prepare_chat(
            &state,
            conversation_id,
            "帮我修复登录失败的问题",
            attachments,
            crate::domain::ThinkingLevel::Off,
            None,
        )
        .await
        .unwrap();
        if !attachments.is_empty() {
            // The text-only chat model receives metadata, T3 gets the original bytes.
            let input = prepared.messages_for_llm.last().unwrap();
            assert!(input.attachments.is_empty());
            assert!(input.content.contains("screenshot.png"));
        }
        state
            .store
            .upsert_conversation_message(conversation_id, prepared.user_message.clone())
            .await
            .unwrap();
        let tools = freeze_run_tools(&state, &prepared).await;
        let delegate = tools
            .definitions
            .unwrap()
            .into_iter()
            .find(|tool| tool.function.name == "t3_code_delegate")
            .unwrap();
        let action = &delegate.function.parameters["properties"]["action"];
        assert_eq!(action["default"], "auto");
        for name in ["auto", "new", "continue", "steer", "queue"] {
            assert!(action["enum"].as_array().unwrap().contains(&json!(name)));
        }

        let call = ToolCall {
            id: "fix-login".into(),
            kind: "function".into(),
            function: ToolCallFunction {
                name: delegate.function.name,
                arguments: json!({"task": "Fix login"}).to_string(),
            },
        };
        let mut messages = Vec::new();
        let mut budget = ToolBudget::default();
        let (tx, mut rx) = mpsc::channel(16);
        let events = Some(tx);
        let execute = execute_tool_calls(
            &state,
            &mut prepared,
            &mut messages,
            vec![call.clone()],
            &mut budget,
            &events,
            1,
            false,
            &tools.mcp_servers,
        );
        let worker = async {
            use crate::app::delegations::advance;
            let mut job =
                crate::tools::registry::coding_agent::tests::pending_job(&state.store).await;
            assert_eq!(job.status, "queued");
            advance(&state.store, &state.mcp_manager, &mut job)
                .await
                .unwrap();
            assert_eq!(job.status, "running");
            assert!(matches!(rx.try_recv(), Ok(AgentRunEvent::Phase { .. })));
            assert!(matches!(rx.try_recv(), Ok(AgentRunEvent::ToolCall { .. })));
            assert!(
                rx.try_recv().is_err(),
                "no intermediate result for the model"
            );
            advance(&state.store, &state.mcp_manager, &mut job)
                .await
                .unwrap();
            assert_eq!(job.status, "completed");
        };
        tokio::time::timeout(Duration::from_secs(10), async {
            tokio::try_join!(execute, async {
                worker.await;
                Ok(())
            })
        })
        .await
        .expect("tool should wake when the worker finishes")
        .unwrap();
        let AgentRunEvent::ToolResult { result, .. } = rx.try_recv().unwrap() else {
            panic!("missing result")
        };
        assert_eq!(result["stdout"], "all passed");
        assert_eq!(result["structured_content"]["status"], "completed");
        assert_eq!(result["structured_content"]["background"], false);
        assert!(rx.try_recv().is_err());
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].content.matches("all passed").count(), 1);
        assert_eq!(
            calls
                .lock()
                .unwrap()
                .iter()
                .filter(|call| call["name"] == "t3_thread_launch")
                .count(),
            1
        );
        let jobs = state
            .store
            .delegations(Some(conversation_id), false)
            .await
            .unwrap();
        assert_eq!(jobs.len(), 1, "{}", messages[0].content);
        assert_eq!(jobs[0].message_id, prepared.user_message.id);
        if !attachments.is_empty() {
            assert_eq!(jobs[0].attachments, ["1"]);
            let calls = calls.lock().unwrap();
            let launch = calls
                .iter()
                .find(|call| call["name"] == "t3_thread_launch")
                .unwrap();
            assert_eq!(launch["arguments"]["attachments"][0]["id"], "screenshot");
        }
        assert_eq!(jobs[0].task, "Fix login");
        assert_eq!(jobs[0].status, "completed");
        assert!(jobs[0].notified);
        assert!(
            state
                .store
                .delegations(None, true)
                .await
                .unwrap()
                .is_empty()
        );
        server.abort();

        prepared.plan_mode = true;
        let tools = freeze_run_tools(&state, &prepared).await;
        assert!(
            !tools
                .definitions
                .unwrap()
                .iter()
                .any(|tool| tool.function.name == "t3_code_delegate")
        );
        execute_tool_calls(
            &state,
            &mut prepared,
            &mut messages,
            vec![call],
            &mut ToolBudget::default(),
            &None,
            1,
            false,
            &tools.mcp_servers,
        )
        .await
        .unwrap();
        assert!(
            messages
                .last()
                .unwrap()
                .content
                .contains("PlanModeToolDisabled")
        );
    }

    #[test]
    fn stream_call_budget_applies_to_both_start_and_argument_only_records() {
        let mut calls = BTreeMap::new();
        for index in 0..MAX_TOOL_CALLS_PER_ITERATION {
            stream_tool_builder(&mut calls, index * 100).unwrap();
        }
        assert!(stream_tool_builder(&mut calls, 0).is_ok());
        assert!(stream_tool_builder(&mut calls, 999).is_err());
        assert_eq!(calls.len(), MAX_TOOL_CALLS_PER_ITERATION);
    }

    #[test]
    fn non_streaming_calls_obey_the_same_argument_size_limit() {
        let mut call = ToolCall {
            id: "call".into(),
            kind: "function".into(),
            function: ToolCallFunction {
                name: "test".into(),
                arguments: "x".repeat(MAX_TOOL_ARGUMENT_BYTES),
            },
        };
        assert!(validate_tool_call_sizes(std::slice::from_ref(&call)).is_ok());
        call.function.arguments.push('x');
        assert!(validate_tool_call_sizes(&[call]).is_err());
    }

    #[test]
    fn tool_argument_budget_has_independent_call_and_iteration_limits() {
        assert!(
            validate_tool_argument_sizes(
                "multi_file_operation",
                MAX_TOOL_ARGUMENT_BYTES,
                MAX_TOTAL_TOOL_ARGUMENT_BYTES
            )
            .is_ok()
        );
        let per_call = validate_tool_argument_sizes(
            "multi_file_operation",
            MAX_TOOL_ARGUMENT_BYTES + 1,
            MAX_TOOL_ARGUMENT_BYTES + 1,
        )
        .unwrap_err()
        .to_string();
        assert!(per_call.contains("per-call limit"));
        assert!(per_call.contains("multi_file_operation"));
        assert!(per_call.contains("Split large file changes"));
        let total = validate_tool_argument_sizes(
            "multi_file_operation",
            1,
            MAX_TOTAL_TOOL_ARGUMENT_BYTES + 1,
        )
        .unwrap_err()
        .to_string();
        assert!(total.contains("iteration limit"));
        assert!(total.contains("no calls from this response were executed"));
    }

    #[test]
    fn non_streaming_argument_budget_counts_all_calls_and_utf8_bytes() {
        let call = |id: &str, arguments: String| ToolCall {
            id: id.into(),
            kind: "function".into(),
            function: ToolCallFunction {
                name: "multi_file_operation".into(),
                arguments,
            },
        };
        let mut calls = vec![
            call("first", "x".repeat(MAX_TOOL_ARGUMENT_BYTES)),
            call("second", "x".repeat(MAX_TOOL_ARGUMENT_BYTES)),
        ];
        assert!(validate_tool_call_sizes(&calls).is_ok());
        calls.push(call("third", "x".into()));
        let error = validate_tool_call_sizes(&calls).unwrap_err().to_string();
        assert!(error.contains("iteration limit"));
        let utf8 = "中".repeat(MAX_TOOL_ARGUMENT_BYTES / 3 + 1);
        assert!(utf8.chars().count() < MAX_TOOL_ARGUMENT_BYTES);
        assert!(validate_tool_call_sizes(&[call("utf8", utf8)]).is_err());
    }

    #[test]
    fn sanitize_completed_drops_duration_ms() {
        let result = ToolResult::Completed {
            stdout: "hello".into(),
            stderr: String::new(),
            exit_code: 0,
            duration_ms: 1234,
            runtime: Some("builtin_web_search".into()),
            cwd: Some("D:\\workspace".into()),
            output_cursor: 0,
            structured_content: None,
            is_error: false,
        };
        let value = sanitize_tool_result_for_llm(&result);
        assert_eq!(value["status"], "completed");
        assert_eq!(value["stdout"], "hello");
        assert_eq!(value["exit_code"], 0);
        assert_eq!(value["runtime"], "builtin_web_search");
        assert_eq!(value["cwd"], "D:\\workspace");
        assert!(value.get("duration_ms").is_none());
        assert!(value.get("output_cursor").is_none());
    }

    #[test]
    fn sanitize_running_preserves_working_directory() {
        let result = ToolResult::Running {
            process_id: "PROCESS".into(),
            message: "running".into(),
            stdout: String::new(),
            stderr: String::new(),
            duration_ms: 0,
            runtime: Some("local_shell".into()),
            cwd: Some("D:\\workspace".into()),
            output_cursor: 0,
        };
        let value = sanitize_tool_result_for_llm(&result);
        assert_eq!(value["cwd"], "D:\\workspace");
    }

    #[test]
    fn sanitize_pending_approval_drops_volatile_approval_id() {
        let first = sanitize_tool_result_for_llm(&ToolResult::PendingApproval {
            command: "COMMAND".into(),
            approval_id: "APPROVAL_A".into(),
        });
        let second = sanitize_tool_result_for_llm(&ToolResult::PendingApproval {
            command: "COMMAND".into(),
            approval_id: "APPROVAL_B".into(),
        });
        assert_eq!(first, second);
        assert!(first.get("approval_id").is_none());
    }

    #[test]
    fn sanitize_tool_images_redacts_flattened_base64_data() {
        let result = ToolResult::Completed {
            stdout: "Read 1 image(s).".into(),
            stderr: String::new(),
            exit_code: 0,
            duration_ms: 0,
            runtime: Some("builtin_read_images".into()),
            cwd: None,
            output_cursor: 0,
            structured_content: Some(json!({
                "images": [{
                    "data": "BASE64_PAYLOAD",
                    "source_type": "base64",
                    "name": "a.png"
                }]
            })),
            is_error: false,
        };
        let value = sanitize_tool_result_for_llm(&result);
        let serialized = value.to_string();
        assert!(!serialized.contains("BASE64_PAYLOAD"));
        assert_eq!(value["structured_content"]["images"][0]["redacted"], true);
    }

    #[test]
    fn streaming_image_results_only_replay_references() {
        let image = json!({"id":"one","name":"a.png","media_type":"image/png","source_type":"base64","data":"ABCD".repeat(200_000)});
        let message: ChatMessage = serde_json::from_value(json!({
            "id":Uuid::new_v4(),"agent_id":Uuid::new_v4(),"conversation_id":Uuid::new_v4(),
            "role":"tool","content":"ok","attachments":[image],"created_at":Utc::now()
        }))
        .unwrap();
        let result = ToolResult::Completed {
            stdout: "ok".into(),
            stderr: String::new(),
            exit_code: 0,
            duration_ms: 0,
            runtime: Some("builtin_read_images".into()),
            cwd: None,
            output_cursor: 0,
            structured_content: Some(json!({"images":[image]})),
            is_error: false,
        };
        let event = tool_event_result(&message, &result);
        assert!(event.to_string().len() < 1024);
        assert_eq!(
            event["attachments"][0]["url"],
            format!(
                "/api/conversations/{}/messages/{}/images/0",
                message.conversation_id, message.id
            )
        );
        assert!(event["attachments"][0].get("data").is_none());
    }

    #[test]
    fn sanitize_tool_structured_content_is_bounded() {
        let result = ToolResult::Completed {
            stdout: "short".into(),
            stderr: String::new(),
            exit_code: 0,
            duration_ms: 0,
            runtime: Some("mcp".into()),
            cwd: None,
            output_cursor: 0,
            structured_content: Some(json!({"content": "x".repeat(100_000)})),
            is_error: false,
        };
        let value = sanitize_tool_result_for_llm(&result);
        assert_eq!(value["structured_content"]["truncated"], true);
        assert!(
            value["structured_content"]["preview"]
                .as_str()
                .unwrap()
                .len()
                <= 24_000
        );
    }

    #[test]
    fn read_images_tool_message_uses_text_without_embedding_image_data() {
        let result = ToolResult::Completed {
            stdout: "图片读取成功：已读取 1 张图片，并已作为视觉上下文附加。".into(),
            stderr: String::new(),
            exit_code: 0,
            duration_ms: 0,
            runtime: Some("builtin_read_images".into()),
            cwd: None,
            output_cursor: 0,
            structured_content: Some(json!({
                "images": [{
                    "data": "BASE64_PAYLOAD",
                    "source_type": "base64",
                    "name": "a.png"
                }]
            })),
            is_error: false,
        };
        let content = tool_result_content_for_message("read_images", &result);
        assert_eq!(
            content,
            "图片读取成功：已读取 1 张图片，并已作为视觉上下文附加。"
        );
        assert!(!content.contains("BASE64_PAYLOAD"));
    }

    #[test]
    fn read_images_tool_message_explains_failures_as_text() {
        let result = ToolResult::Error {
            message: "image path must be absolute".into(),
        };
        assert_eq!(
            tool_result_content_for_message("read_images", &result),
            "图片读取失败：image path must be absolute"
        );
    }

    #[test]
    fn sanitize_web_search_stdout_trims_snippets_and_scores() {
        let long = "x".repeat(800);
        let long_content = "y".repeat(2_400);
        let stdout = json!({
            "mode": "balanced",
            "queries": ["rust"],
            "result_count": 2,
            "source_runs": [],
            "results": [
                {"title": "A", "url": "https://a.test", "snippet": long, "content_excerpt": long_content, "score": 0.9},
                {"title": "B", "url": "https://b.test", "snippet": "short", "score": 0.1}
            ]
        })
        .to_string();
        let result = ToolResult::Completed {
            stdout,
            stderr: String::new(),
            exit_code: 0,
            duration_ms: 50,
            runtime: Some("builtin_web_search".into()),
            cwd: None,
            output_cursor: 0,
            structured_content: None,
            is_error: false,
        };
        let value = sanitize_tool_result_for_llm(&result);
        let compact: serde_json::Value =
            serde_json::from_str(value["stdout"].as_str().unwrap()).unwrap();
        assert_eq!(compact["result_count"], 2);
        assert!(compact["results"][0].get("score").is_none());
        assert!(compact["results"][0]["snippet"].as_str().unwrap().len() < 800);
        assert!(
            compact["results"][0]["snippet"]
                .as_str()
                .unwrap()
                .contains("truncated")
        );
        assert!(
            compact["results"][0]["content_excerpt"]
                .as_str()
                .unwrap()
                .contains("truncated")
        );
    }

    #[test]
    fn trim_chars_keeps_short_text() {
        assert_eq!(trim_chars("abc", 10), "abc");
    }

    #[test]
    fn task_plan_progress_counter_starts_after_plan_creation_and_resets() {
        let mut budget = ToolBudget::default();
        assert!(!budget.task_plan_progress_due(false, 3));
        assert!(!budget.task_plan_progress_due(true, 3));
        assert!(!budget.task_plan_progress_due(true, 3));
        assert!(budget.task_plan_progress_due(true, 3));
        budget.reset_task_plan_progress();
        assert!(!budget.task_plan_progress_due(true, 3));
    }

    #[test]
    fn task_plan_progress_is_added_without_corrupting_json_stdout() {
        let mut stdout = json!({"tool": "example", "status": "completed"}).to_string();
        append_progress_to_stdout(&mut stdout, "\n\nprogress");
        let value: Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(value["tool"], "example");
        assert_eq!(value["task_plan_progress"], "progress");
    }

    #[test]
    fn task_plan_progress_focuses_only_on_current_step() {
        let plan = TaskPlan {
            conversation_id: Uuid::new_v4(),
            planning_id: Uuid::new_v4(),
            public_id: "123456".to_string(),
            conversation_message_id: None,
            explanation: None,
            plan: vec![
                crate::domain::TaskPlanItem {
                    step: "实现功能".to_string(),
                    status: TaskPlanItemStatus::InProgress,
                },
                crate::domain::TaskPlanItem {
                    step: "运行测试".to_string(),
                    status: TaskPlanItemStatus::Pending,
                },
            ],
            created_at: Utc::now(),
            updated_at: Utc::now(),
            active: true,
        };
        let notice = format_task_plan_progress(&plan);
        assert!(notice.contains("当前步骤：实现功能"));
        assert!(notice.contains("请只判断当前步骤是否完成"));
        assert!(notice.contains("调用 task_planning"));
        assert!(notice.contains("action=set_status、planning_id=123456、item=1、status=completed"));
        assert!(notice.contains("继续执行当前步骤，不要开始其他计划步骤"));
        assert!(!notice.contains("下一步："));
        assert!(!notice.contains("\n是否完成："));
    }

    #[test]
    fn sanitize_tool_calls_for_history_replaces_invalid_arguments() {
        let calls = vec![
            ToolCall {
                id: "call-invalid".to_string(),
                kind: "function".to_string(),
                function: ToolCallFunction {
                    name: "execute_terminal".to_string(),
                    arguments: "{command:".to_string(),
                },
            },
            ToolCall {
                id: "call-valid".to_string(),
                kind: "function".to_string(),
                function: ToolCallFunction {
                    name: "task_planning".to_string(),
                    arguments: r#"{"action":"create","plan":[]}"#.to_string(),
                },
            },
        ];

        let sanitized = sanitize_tool_calls_for_history(&calls);
        assert_eq!(sanitized[0].function.arguments, "{}");
        assert_eq!(sanitized[1].function.arguments, calls[1].function.arguments);
    }
}
