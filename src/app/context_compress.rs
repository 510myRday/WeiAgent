//! Always-on context auto-compaction.
//!
//! UI transcript remains complete. Only the LLM-facing message list is rewritten
//! through a conversation-level [`ContextCheckpoint`] plus an optional recent tail.
//! Compaction is enforced before every model call (user turns and tool loops).

use chrono::Utc;
use uuid::Uuid;

use crate::{
    domain::{
        Agent, ChatMessage, ChatMessageStatus, ChatRole, ContextCheckpoint, DEFAULT_CONTEXT_SIZE,
        ModelProvider, ProviderType, TaskPlan, TaskPlanItemStatus, ThinkingLevel,
        settings::coerce_context_compress_threshold,
    },
    error::{AppError, AppResult},
    llm::{
        client::{DynChatClient, RequestOptions},
        types::ToolDefinition,
    },
    textutil::truncate_preserving_tail as truncate_chars,
};

const MIN_OUTPUT_RESERVE_TOKENS: u64 = 512;
const STANDARD_OUTPUT_RESERVE_TOKENS: u64 = 4_096;
const THINKING_OUTPUT_RESERVE_TOKENS: u64 = 32_768;
const COMPACTION_MAX_OUTPUT_TOKENS: u64 = 2_048;
const IMAGE_TOKEN_ESTIMATE: u64 = 2_048;
/// Keep at least this many newest message groups after a summary rewrite.
const DEFAULT_RETAINED_TAIL_GROUPS: usize = 2;
/// Hard cap for text included in the summarizer input per message.
const MAX_SUMMARY_MESSAGE_CHARS: usize = 4_000;
/// Hard cap for tool payload text included in the summarizer input.
const MAX_SUMMARY_TOOL_CHARS: usize = 2_000;
/// Maximum summary characters kept in the checkpoint.
const MAX_SUMMARY_CHARS: usize = 12_000;
/// Keep the active plan compact while preserving it as a protected prefix.
const MAX_ACTIVE_TASK_PLAN_CHARS: usize = 8_000;
const SUMMARY_ANCHOR_PREFIX: &str = "[Conversation summary — auto-compacted]";
const ACTIVE_TASK_PLAN_PREFIX: &str = "[Active task plan]";

const COMPACTION_SYSTEM_PROMPT: &str = "\
You are a context compaction engine.
Do not call tools. Do not continue the user task. Produce a dense handoff summary only.

Summarize the conversation so a future model turn can continue the work without the older messages.

Use this exact structure:
1. User goal
2. Completed work
3. In progress
4. Remaining / TODO
5. Critical constraints, decisions, paths, IDs, configs, errors
6. Next concrete step

Rules:
- Prefer executable detail over narration.
- Keep absolute paths, commands, IDs, schemas, and unresolved errors.
- Drop repeated tool stdout noise, raw dumps, and redundant back-and-forth.
- If images or large tool outputs were present, note what mattered from them.
- Output plain text only.
";

const COMPACTION_USER_PROMPT: &str =
    "Compact the supplied conversation state using the required handoff structure.";

#[derive(Debug, Clone)]
pub struct CompactionConfig {
    pub context_size: u32,
    pub threshold_percent: u8,
    pub output_reserve_tokens: u64,
}

impl CompactionConfig {
    pub fn from_agent_provider_and_threshold(
        agent: &Agent,
        provider: &ModelProvider,
        threshold_percent: u8,
        thinking_level: Option<ThinkingLevel>,
    ) -> Self {
        let context_size = provider
            .model_configs
            .iter()
            .find(|config| config.model_id == agent.model_id)
            .map(|config| config.context_size)
            .filter(|size| *size > 0)
            .unwrap_or(DEFAULT_CONTEXT_SIZE);
        let context_size_u64 = u64::from(context_size.max(1));
        let desired_output_reserve =
            if thinking_level.is_some_and(|level| level != ThinkingLevel::Off) {
                THINKING_OUTPUT_RESERVE_TOKENS
            } else {
                STANDARD_OUTPUT_RESERVE_TOKENS
            };
        let proportional_reserve = (context_size_u64 / 4).max(MIN_OUTPUT_RESERVE_TOKENS);
        let output_reserve_tokens = desired_output_reserve
            .min(proportional_reserve)
            .min(context_size_u64.saturating_sub(1));
        Self {
            context_size,
            threshold_percent: coerce_context_compress_threshold(threshold_percent),
            output_reserve_tokens,
        }
    }

    pub fn soft_limit_tokens(&self) -> u64 {
        let percent = u64::from(self.threshold_percent);
        let size = u64::from(self.context_size.max(1));
        // threshold is 1..=99 so this is always < context_size.
        let threshold_limit = ((size.saturating_mul(percent)) / 100).max(1);
        let output_safe_limit = size.saturating_sub(self.output_reserve_tokens).max(1);
        threshold_limit.min(output_safe_limit)
    }

    pub fn target_tokens_after_compact(&self) -> u64 {
        let soft = self.soft_limit_tokens();
        let sixty_percent = soft.saturating_mul(60) / 100;
        sixty_percent.min(soft.saturating_sub(1).max(1)).max(1)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactReason {
    WithinBudget,
    SemanticSummary,
    StructuralTrim,
}

#[derive(Debug, Clone)]
pub struct CompactOutcome {
    pub messages: Vec<ChatMessage>,
    pub checkpoint: Option<ContextCheckpoint>,
    pub reason: CompactReason,
    pub did_compact: bool,
    pub estimated_tokens_before: u64,
    pub estimated_tokens_after: u64,
}

/// Current task-plan state that must remain visible to the next model turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveTaskPlanContext {
    pub planning_id: String,
    pub current_step: String,
    pub steps: Vec<String>,
}

impl ActiveTaskPlanContext {
    pub fn from_task_plan(plan: &TaskPlan) -> Self {
        let current_step = plan
            .plan
            .iter()
            .find(|item| item.status == TaskPlanItemStatus::InProgress)
            .map(|item| item.step.clone())
            .unwrap_or_else(|| "none".to_string());
        let steps = plan
            .plan
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let status = match item.status {
                    TaskPlanItemStatus::Pending => "pending",
                    TaskPlanItemStatus::InProgress => "in_progress",
                    TaskPlanItemStatus::Completed => "completed",
                };
                format!("{}. [{}] {}", index + 1, status, item.step)
            })
            .collect();
        Self {
            planning_id: plan.public_id().to_string(),
            current_step,
            steps,
        }
    }
}

/// Build the LLM-facing message list from full history + optional checkpoint.
pub fn build_llm_messages(
    mut history: Vec<ChatMessage>,
    checkpoint: Option<&ContextCheckpoint>,
    active_task_plan: Option<&ActiveTaskPlanContext>,
) -> Vec<ChatMessage> {
    let boundary = checkpoint
        .filter(|checkpoint| !checkpoint.summary.trim().is_empty())
        .and_then(|checkpoint| {
            history
                .iter()
                .rposition(|message| message.id == checkpoint.covers_until_message_id)
                .map(|index| (checkpoint, index))
        });
    if let Some((checkpoint, index)) = boundary {
        let summary = summary_anchor_message(&history[..=index], checkpoint, active_task_plan);
        history[index] = summary;
        history.drain(..index);
    }
    let history = history
        .into_iter()
        .filter(|message| message.system_event.is_none())
        .map(clear_message_usage)
        .collect();
    normalize_tool_protocol(history)
}

const PROTOCOL_INTERRUPTED_TOOL_REASON: &str = "Tool execution was interrupted before a result was received. Do not assume it completed; retry the tool if needed.";

/// OpenAI-compatible providers require every assistant `tool_calls` message to
/// be followed immediately by one `tool` message per call, in call order.
///
/// Guidance is persisted as soon as it is accepted so it cannot be lost, which
/// means it can legitimately land between a persisted assistant tool call and
/// the tool result that was still executing. Replaying that raw order makes the
/// upstream reject the next request with "No tool output found for tool call".
/// Normalize the LLM-facing projection without rewriting the user's transcript:
/// lift matching tool results into place, synthesize an interrupted result for
/// a missing call, and drop orphan results that have no preceding call.
fn normalize_tool_protocol(messages: Vec<ChatMessage>) -> Vec<ChatMessage> {
    if !messages.iter().any(|message| {
        message.role == ChatRole::Tool
            || (message.role == ChatRole::Assistant && message.tool_calls.is_some())
    }) {
        return messages;
    }
    // Index tool results newest first so a pop always returns the earliest
    // remaining match, even if a provider reuses an id across turns.
    let mut results_by_call: std::collections::HashMap<String, Vec<usize>> =
        std::collections::HashMap::new();
    for (index, message) in messages.iter().enumerate().rev() {
        if message.role == ChatRole::Tool
            && let Some(id) = message.tool_call_id.as_ref().filter(|id| !id.is_empty())
        {
            results_by_call.entry(id.clone()).or_default().push(index);
        }
    }

    let mut messages: Vec<Option<ChatMessage>> = messages.into_iter().map(Some).collect();
    let mut normalized = Vec::with_capacity(messages.len());
    for index in 0..messages.len() {
        let Some(message) = messages[index].take() else {
            continue;
        };
        if message.role == ChatRole::Tool {
            continue;
        }
        let owner = normalized.len();
        if message.role == ChatRole::Assistant
            && let Some(calls) = message
                .tool_calls
                .as_ref()
                .and_then(serde_json::Value::as_array)
        {
            for call in calls {
                let Some(id) = call.get("id").and_then(serde_json::Value::as_str) else {
                    continue;
                };
                let result = results_by_call.get_mut(id).and_then(|indices| {
                    while let Some(position) = indices.pop() {
                        if let Some(tool) = messages[position].take() {
                            return Some(tool);
                        }
                    }
                    None
                });
                normalized.push(result.unwrap_or_else(|| interrupted_tool_message(&message, id)));
            }
        }
        // Insert before only this owner's replies. Each reply moves at most once.
        normalized.insert(owner, message);
    }
    normalized
}

fn interrupted_tool_message(assistant: &ChatMessage, call_id: &str) -> ChatMessage {
    ChatMessage {
        id: Uuid::new_v4(),
        agent_id: assistant.agent_id,
        conversation_id: assistant.conversation_id,
        role: ChatRole::Tool,
        content: serde_json::to_string(&crate::domain::ToolResult::Interrupted {
            reason: PROTOCOL_INTERRUPTED_TOOL_REASON.to_string(),
        })
        .unwrap_or_else(|_| "{}".to_string()),
        reasoning_content: None,
        openai_response_items: Vec::new(),
        status: ChatMessageStatus::Done,
        created_at: Utc::now(),
        tool_calls: None,
        tool_call_id: Some(call_id.to_string()),
        attachments: Vec::new(),
        usage: None,
        shortcut_actions: Vec::new(),
        system_event: None,
    }
}

/// Force a compaction pass for the manual `/compress` command.
#[allow(clippy::too_many_arguments)]
pub async fn force_compact<T: Send>(
    client: &DynChatClient,
    agent: &Agent,
    provider: &ModelProvider,
    config: &CompactionConfig,
    system_prompt: &str,
    options: &RequestOptions,
    tools: Option<&[ToolDefinition]>,
    active_task_plan: Option<&ActiveTaskPlanContext>,
    messages: Vec<ChatMessage>,
    existing_checkpoint: Option<ContextCheckpoint>,
    cancel: Option<&tokio::sync::mpsc::Sender<T>>,
) -> AppResult<CompactOutcome> {
    let messages: Vec<_> = messages
        .into_iter()
        .filter(|message| message.system_event.is_none())
        .collect();
    let fixed_prompt_tokens = fixed_request_tokens(system_prompt, tools);
    let before = projected_request_tokens(&messages, system_prompt, tools);
    match compact_with_summary(
        client,
        agent,
        provider,
        system_prompt,
        options,
        tools,
        active_task_plan,
        &messages,
        existing_checkpoint.as_ref(),
        config,
        cancel,
    )
    .await
    {
        Ok(outcome) => Ok(outcome),
        Err(error) => {
            tracing::warn!(%error, "manual semantic context compaction failed; applying structural trim");
            Ok(compact_structurally(
                messages,
                existing_checkpoint,
                config,
                fixed_prompt_tokens,
                before,
                active_task_plan,
            ))
        }
    }
}

fn summary_anchor_message(
    covered: &[ChatMessage],
    checkpoint: &ContextCheckpoint,
    active_task_plan: Option<&ActiveTaskPlanContext>,
) -> ChatMessage {
    let agent_id = covered
        .last()
        .map(|message| message.agent_id)
        .unwrap_or_else(Uuid::nil);
    let conversation_id = covered
        .last()
        .map(|message| message.conversation_id)
        .unwrap_or_else(Uuid::nil);
    ChatMessage {
        id: checkpoint.covers_until_message_id,
        agent_id,
        conversation_id,
        role: ChatRole::User,
        content: render_summary_anchor_content(&checkpoint.summary, active_task_plan),
        reasoning_content: None,
        openai_response_items: Vec::new(),
        status: ChatMessageStatus::Done,
        created_at: checkpoint.created_at,
        tool_calls: None,
        tool_call_id: None,
        // The summary replaces the covered turns, including their images.
        // Originals remain in storage and can be inspected through tools.
        attachments: Vec::new(),
        usage: None,
        shortcut_actions: Vec::new(),
        system_event: None,
    }
}

fn render_summary_anchor_content(
    summary: &str,
    active_task_plan: Option<&ActiveTaskPlanContext>,
) -> String {
    let mut summary = summary.trim();
    while let Some(rest) = summary.strip_prefix(SUMMARY_ANCHOR_PREFIX) {
        summary = rest.trim_start();
    }
    summary = summary
        .split(ACTIVE_TASK_PLAN_PREFIX)
        .next()
        .unwrap_or(summary)
        .trim_end();
    let Some(active_task_plan) = active_task_plan else {
        return format!("{SUMMARY_ANCHOR_PREFIX}\n{summary}");
    };
    let steps = active_task_plan.steps.join("\n");
    let plan = format!(
        "{ACTIVE_TASK_PLAN_PREFIX}\nplanning_id: {}\ncurrent_step: {}\nsteps:\n{}",
        active_task_plan.planning_id, active_task_plan.current_step, steps
    );
    let plan = truncate_chars(&plan, MAX_ACTIVE_TASK_PLAN_CHARS);
    format!("{SUMMARY_ANCHOR_PREFIX}\n{summary}\n\n{plan}")
}

/// Refresh the protected anchor after a plan is created or its status changes.
pub fn refresh_active_task_plan_anchor(
    messages: &mut [ChatMessage],
    active_task_plan: Option<&ActiveTaskPlanContext>,
) {
    let Some(anchor) = messages
        .iter_mut()
        .find(|message| message.content.starts_with(SUMMARY_ANCHOR_PREFIX))
    else {
        return;
    };
    anchor.content = render_summary_anchor_content(&anchor.content, active_task_plan);
}

fn estimate_messages_tokens(messages: &[ChatMessage]) -> u64 {
    messages.iter().map(estimate_message_tokens).sum::<u64>()
}

fn estimate_text_tokens(value: &str) -> u64 {
    let mut ascii = 0_u64;
    let mut non_ascii = 0_u64;
    for character in value.chars() {
        if character.is_ascii() {
            ascii = ascii.saturating_add(1);
        } else {
            non_ascii = non_ascii.saturating_add(1);
        }
    }
    ascii.div_ceil(4).saturating_add(non_ascii)
}

fn estimate_message_tokens(message: &ChatMessage) -> u64 {
    let tool_call_tokens = message
        .tool_calls
        .as_ref()
        .map_or(0, |value| estimate_text_tokens(&value.to_string()));
    let response_item_tokens = message
        .openai_response_items
        .iter()
        .map(|item| estimate_text_tokens(&item.to_string()))
        .sum::<u64>();
    let attachment_tokens = message.attachments.iter().fold(0_u64, |total, attachment| {
        total.saturating_add(match &attachment.source {
            crate::domain::ImageSource::Base64 { .. } => IMAGE_TOKEN_ESTIMATE,
            crate::domain::ImageSource::Url { url } => {
                IMAGE_TOKEN_ESTIMATE.saturating_add(estimate_text_tokens(url))
            }
            crate::domain::ImageSource::Local { path } => {
                IMAGE_TOKEN_ESTIMATE.saturating_add(estimate_text_tokens(path))
            }
        })
    });
    8_u64
        .saturating_add(estimate_text_tokens(&message.content))
        .saturating_add(
            message
                .reasoning_content
                .as_deref()
                .map_or(0, estimate_text_tokens),
        )
        .saturating_add(
            message
                .tool_call_id
                .as_deref()
                .map_or(0, estimate_text_tokens),
        )
        .saturating_add(tool_call_tokens)
        .saturating_add(response_item_tokens)
        .saturating_add(attachment_tokens)
}

pub fn fixed_request_tokens(system_prompt: &str, tools: Option<&[ToolDefinition]>) -> u64 {
    let tool_tokens = tools.map_or(0, |definitions| {
        serde_json::to_string(definitions)
            .map(|value| estimate_text_tokens(&value))
            .unwrap_or_default()
    });
    estimate_text_tokens(system_prompt)
        .saturating_add(tool_tokens)
        .saturating_add(16)
}

fn projected_context_tokens(messages: &[ChatMessage]) -> u64 {
    estimate_messages_tokens(messages)
}

fn clear_message_usage(mut message: ChatMessage) -> ChatMessage {
    message.usage = None;
    message
}

fn compaction_instruction_message(agent: &Agent, covered: &[ChatMessage]) -> ChatMessage {
    ChatMessage {
        id: Uuid::new_v4(),
        agent_id: agent.id,
        conversation_id: covered
            .last()
            .map(|message| message.conversation_id)
            .unwrap_or_else(Uuid::nil),
        role: ChatRole::User,
        content: COMPACTION_USER_PROMPT.to_string(),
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
    }
}

fn provider_for_compaction(provider: &ModelProvider) -> ModelProvider {
    let mut provider = provider.clone();
    let mut extra = provider.extra_body.as_object().cloned().unwrap_or_default();
    match provider.provider_type {
        ProviderType::OpenAiCompatible | ProviderType::AnthropicMessages => {
            extra.insert(
                "max_tokens".to_string(),
                serde_json::json!(COMPACTION_MAX_OUTPUT_TOKENS),
            );
        }
        ProviderType::OpenAiResponses => {
            extra.insert(
                "max_output_tokens".to_string(),
                serde_json::json!(COMPACTION_MAX_OUTPUT_TOKENS),
            );
        }
        ProviderType::GoogleGemini => {
            let mut generation_config = extra
                .get("generationConfig")
                .and_then(serde_json::Value::as_object)
                .cloned()
                .unwrap_or_default();
            generation_config.insert(
                "maxOutputTokens".to_string(),
                serde_json::json!(COMPACTION_MAX_OUTPUT_TOKENS),
            );
            extra.insert(
                "generationConfig".to_string(),
                serde_json::Value::Object(generation_config),
            );
        }
        ProviderType::OpenAiImages | ProviderType::ChatGptSubscription => {}
    }
    provider.extra_body = serde_json::Value::Object(extra);
    provider
}

pub fn projected_request_tokens(
    messages: &[ChatMessage],
    system_prompt: &str,
    tools: Option<&[ToolDefinition]>,
) -> u64 {
    projected_request_tokens_with_fixed(messages, fixed_request_tokens(system_prompt, tools))
}

/// Same as [`projected_request_tokens`] with a precomputed fixed-prompt token
/// count, so per-iteration callers avoid re-serializing the tool definitions.
pub fn projected_request_tokens_with_fixed(messages: &[ChatMessage], fixed_tokens: u64) -> u64 {
    estimate_messages_tokens(messages).saturating_add(fixed_tokens)
}

pub fn needs_compaction_with_fixed(
    messages: &[ChatMessage],
    config: &CompactionConfig,
    fixed_tokens: u64,
) -> bool {
    projected_request_tokens_with_fixed(messages, fixed_tokens) >= config.soft_limit_tokens()
}

/// Ensure `messages` fit under the global threshold. May call the model for a summary.
#[allow(clippy::too_many_arguments)]
pub async fn ensure_within_threshold<T: Send>(
    client: &DynChatClient,
    agent: &Agent,
    provider: &ModelProvider,
    config: &CompactionConfig,
    system_prompt: &str,
    options: &RequestOptions,
    tools: Option<&[ToolDefinition]>,
    active_task_plan: Option<&ActiveTaskPlanContext>,
    mut messages: Vec<ChatMessage>,
    existing_checkpoint: Option<ContextCheckpoint>,
    cancel: Option<&tokio::sync::mpsc::Sender<T>>,
) -> AppResult<CompactOutcome> {
    refresh_active_task_plan_anchor(&mut messages, active_task_plan);
    let fixed_prompt_tokens = fixed_request_tokens(system_prompt, tools);
    if fixed_prompt_tokens >= config.soft_limit_tokens() {
        return Err(AppError::BadRequest(format!(
            "system prompt and tool definitions require about {fixed_prompt_tokens} tokens, exceeding the safe input budget of {} tokens for this model",
            config.soft_limit_tokens()
        )));
    }
    let before = projected_request_tokens(&messages, system_prompt, tools);
    if before < config.soft_limit_tokens() {
        return Ok(CompactOutcome {
            messages,
            checkpoint: existing_checkpoint,
            reason: CompactReason::WithinBudget,
            did_compact: false,
            estimated_tokens_before: before,
            estimated_tokens_after: before,
        });
    }

    // Prefer semantic summary; fall back to structural trim if the model call fails.
    match compact_with_summary(
        client,
        agent,
        provider,
        system_prompt,
        options,
        tools,
        active_task_plan,
        &messages,
        existing_checkpoint.as_ref(),
        config,
        cancel,
    )
    .await
    {
        Ok(outcome) => Ok(outcome),
        Err(error) => {
            tracing::warn!(%error, "semantic context compaction failed; applying structural trim");
            Ok(compact_structurally(
                messages,
                existing_checkpoint,
                config,
                fixed_prompt_tokens,
                before,
                active_task_plan,
            ))
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn compact_with_summary<T>(
    client: &DynChatClient,
    agent: &Agent,
    provider: &ModelProvider,
    system_prompt: &str,
    options: &RequestOptions,
    tools: Option<&[ToolDefinition]>,
    active_task_plan: Option<&ActiveTaskPlanContext>,
    messages: &[ChatMessage],
    existing_checkpoint: Option<&ContextCheckpoint>,
    config: &CompactionConfig,
    cancel: Option<&tokio::sync::mpsc::Sender<T>>,
) -> AppResult<CompactOutcome>
where
    T: Send,
{
    let before = projected_request_tokens(messages, system_prompt, tools);
    let (covered, tail) = split_for_compaction(messages, DEFAULT_RETAINED_TAIL_GROUPS);
    if covered.is_empty() {
        return Ok(compact_structurally(
            messages.to_vec(),
            existing_checkpoint.cloned(),
            config,
            fixed_request_tokens(system_prompt, tools),
            before,
            active_task_plan,
        ));
    }

    let mut summary_input = build_summarizer_messages(covered, existing_checkpoint);
    let previous_summary_id = existing_checkpoint
        .filter(|checkpoint| !checkpoint.summary.trim().is_empty())
        .and_then(|_| summary_input.first().map(|message| message.id));
    // Keep the summarizer request itself under budget.
    let summary_fixed_tokens = fixed_request_tokens(COMPACTION_SYSTEM_PROMPT, None).saturating_add(
        estimate_message_tokens(&compaction_instruction_message(agent, covered)),
    );
    let summary_input_budget = u64::from(config.context_size)
        .saturating_sub(COMPACTION_MAX_OUTPUT_TOKENS)
        .saturating_sub(summary_fixed_tokens)
        .max(1);
    summary_input =
        trim_messages_to_token_budget(summary_input, summary_input_budget, previous_summary_id);

    let mut summary_messages = summary_input;
    summary_messages.push(compaction_instruction_message(agent, covered));

    let mut compact_options = options.clone();
    compact_options.thinking_level = Some(ThinkingLevel::Off);
    // One retry is enough for compaction; keep it snappy.
    compact_options.retry_attempts = compact_options.retry_attempts.clamp(1, 2);
    // Compaction has its own visible run phase. Do not surface its internal
    // retry/timeout attempts as ordinary model retries in the chat bubble.
    compact_options.on_retry = None;
    compact_options.is_compaction = true;

    let compaction_provider = provider_for_compaction(provider);
    let completion = client.complete(
        agent,
        &compaction_provider,
        &summary_messages,
        COMPACTION_SYSTEM_PROMPT,
        compact_options,
        None,
    );

    let output = if let Some(sender) = cancel {
        tokio::select! {
            result = completion => result?,
            _ = sender.closed() => {
                return Err(AppError::Llm("stream client disconnected".to_string()));
            }
        }
    } else {
        completion.await?
    };

    let summary = normalize_summary(&output.content);
    if summary.trim().is_empty() {
        return Err(AppError::Llm(
            "context compaction returned an empty summary".to_string(),
        ));
    }

    let covers_until_message_id = covered
        .last()
        .map(|message| message.id)
        .ok_or_else(|| AppError::Llm("context compaction covered no messages".to_string()))?;

    let generation = existing_checkpoint
        .map(|checkpoint| checkpoint.generation.saturating_add(1))
        .unwrap_or(1);
    let checkpoint = ContextCheckpoint {
        summary,
        covers_until_message_id,
        created_at: Utc::now(),
        generation,
        source_tokens_estimate: before,
    };

    let mut rebuilt = vec![summary_anchor_message(
        covered,
        &checkpoint,
        active_task_plan,
    )];
    rebuilt.extend(tail.iter().cloned().map(clear_message_usage));

    // If still oversized (huge tail), structurally trim the tail while keeping the summary.
    let request_fixed_tokens = fixed_request_tokens(system_prompt, tools);
    let target_message_tokens = config
        .target_tokens_after_compact()
        .saturating_sub(request_fixed_tokens)
        .max(1);
    let after_estimate = projected_request_tokens(&rebuilt, system_prompt, tools);
    let rebuilt = if after_estimate >= config.soft_limit_tokens() {
        trim_messages_to_token_budget(
            rebuilt,
            target_message_tokens,
            Some(checkpoint.covers_until_message_id),
        )
    } else {
        rebuilt
    };

    let after = projected_request_tokens(&rebuilt, system_prompt, tools);
    Ok(CompactOutcome {
        messages: rebuilt,
        checkpoint: Some(checkpoint),
        reason: CompactReason::SemanticSummary,
        did_compact: true,
        estimated_tokens_before: before,
        estimated_tokens_after: after,
    })
}

fn compact_structurally(
    messages: Vec<ChatMessage>,
    existing_checkpoint: Option<ContextCheckpoint>,
    config: &CompactionConfig,
    fixed_prompt_tokens: u64,
    before: u64,
    active_task_plan: Option<&ActiveTaskPlanContext>,
) -> CompactOutcome {
    let target = config
        .target_tokens_after_compact()
        .saturating_sub(fixed_prompt_tokens)
        .max(1);
    let (covered, tail) = split_for_compaction(&messages, DEFAULT_RETAINED_TAIL_GROUPS.max(1));
    let mechanical = mechanical_summary(covered, existing_checkpoint.as_ref());
    let covers_until = covered
        .last()
        .map(|message| message.id)
        .or_else(|| messages.last().map(|message| message.id));

    let Some(covers_until_message_id) = covers_until else {
        return CompactOutcome {
            messages: trim_messages_to_token_budget(messages, target, None),
            checkpoint: existing_checkpoint,
            reason: CompactReason::StructuralTrim,
            did_compact: true,
            estimated_tokens_before: before,
            estimated_tokens_after: target,
        };
    };

    let generation = existing_checkpoint
        .as_ref()
        .map(|checkpoint| checkpoint.generation.saturating_add(1))
        .unwrap_or(1);
    let checkpoint = ContextCheckpoint {
        summary: mechanical,
        covers_until_message_id,
        created_at: Utc::now(),
        generation,
        source_tokens_estimate: before,
    };
    let covered_for_anchor = if covered.is_empty() {
        messages.as_slice()
    } else {
        covered
    };
    let mut rebuilt = vec![summary_anchor_message(
        covered_for_anchor,
        &checkpoint,
        active_task_plan,
    )];
    rebuilt.extend(tail.iter().cloned().map(clear_message_usage));
    let rebuilt =
        trim_messages_to_token_budget(rebuilt, target, Some(checkpoint.covers_until_message_id));
    let after = projected_context_tokens(&rebuilt).saturating_add(fixed_prompt_tokens);
    CompactOutcome {
        messages: rebuilt,
        checkpoint: Some(checkpoint),
        reason: CompactReason::StructuralTrim,
        did_compact: true,
        estimated_tokens_before: before,
        estimated_tokens_after: after,
    }
}

fn split_for_compaction(
    messages: &[ChatMessage],
    retain_tail_groups: usize,
) -> (&[ChatMessage], &[ChatMessage]) {
    if messages.is_empty() {
        return (&[], &[]);
    }
    let groups = owned_context_groups(messages);
    if groups.len() <= retain_tail_groups {
        // Still compact most of it: keep only the newest group as tail.
        if groups.len() <= 1 {
            return (messages, &[]);
        }
        let keep = 1;
        let tail_start_idx = groups.len().saturating_sub(keep);
        let start_message_index = groups[..tail_start_idx]
            .iter()
            .map(|group| group.len())
            .sum::<usize>();
        return messages.split_at(start_message_index.min(messages.len()));
    }
    let tail_start_group = groups.len().saturating_sub(retain_tail_groups);
    let start_message_index = groups[..tail_start_group]
        .iter()
        .map(|group| group.len())
        .sum::<usize>();
    messages.split_at(start_message_index.min(messages.len()))
}

fn owned_context_groups(messages: &[ChatMessage]) -> Vec<Vec<usize>> {
    let mut groups = Vec::new();
    let mut index = 0;
    while index < messages.len() {
        let message = &messages[index];
        if message.role == ChatRole::Assistant && message.tool_calls.is_some() {
            let mut group = vec![index];
            index += 1;
            while index < messages.len() && messages[index].role == ChatRole::Tool {
                group.push(index);
                index += 1;
            }
            groups.push(group);
        } else if message.role == ChatRole::Tool {
            // Orphan tool rows are skipped as their own empty contribution.
            index += 1;
        } else {
            groups.push(vec![index]);
            index += 1;
        }
    }
    groups
}

fn build_summarizer_messages(
    covered: &[ChatMessage],
    existing_checkpoint: Option<&ContextCheckpoint>,
) -> Vec<ChatMessage> {
    let mut out = Vec::new();
    if let Some(checkpoint) = existing_checkpoint
        && !checkpoint.summary.trim().is_empty()
    {
        out.push(ChatMessage {
            id: Uuid::new_v4(),
            agent_id: covered
                .first()
                .map(|message| message.agent_id)
                .unwrap_or_else(Uuid::nil),
            conversation_id: covered
                .first()
                .map(|message| message.conversation_id)
                .unwrap_or_else(Uuid::nil),
            role: ChatRole::User,
            content: format!(
                "[Previous compaction summary]\n{}",
                checkpoint.summary.trim()
            ),
            reasoning_content: None,
            openai_response_items: Vec::new(),
            status: ChatMessageStatus::Done,
            created_at: checkpoint.created_at,
            tool_calls: None,
            tool_call_id: None,
            attachments: Vec::new(),
            usage: None,
            shortcut_actions: Vec::new(),
            system_event: None,
        });
    }
    for message in covered {
        if existing_checkpoint.is_some_and(|checkpoint| {
            message.id == checkpoint.covers_until_message_id
                && message.content.starts_with(SUMMARY_ANCHOR_PREFIX)
        }) {
            continue;
        }
        out.push(truncate_message_for_summary(message));
    }
    out
}

fn truncate_message_for_summary(message: &ChatMessage) -> ChatMessage {
    let limit = if message.role == ChatRole::Tool {
        MAX_SUMMARY_TOOL_CHARS
    } else {
        MAX_SUMMARY_MESSAGE_CHARS
    };
    let mut content = truncate_chars(&message.content, limit);
    let count = message.attachments.len();
    if count > 0 && !content.contains("[attachments omitted") {
        content.push_str(&format!("\n[attachments omitted: {count} image(s)]"));
    }
    // Project directly: cloning first would duplicate every image, provider
    // response item and untruncated tool output only to discard it.
    ChatMessage {
        id: message.id,
        agent_id: message.agent_id,
        conversation_id: message.conversation_id,
        role: message.role.clone(),
        content,
        reasoning_content: message
            .reasoning_content
            .as_deref()
            .map(|text| truncate_chars(text, MAX_SUMMARY_TOOL_CHARS)),
        openai_response_items: Vec::new(),
        status: message.status.clone(),
        created_at: message.created_at,
        tool_calls: message.tool_calls.clone(),
        tool_call_id: message.tool_call_id.clone(),
        attachments: Vec::new(),
        usage: None,
        shortcut_actions: message.shortcut_actions.clone(),
        system_event: message.system_event.clone(),
    }
}

fn trim_messages_to_token_budget(
    messages: Vec<ChatMessage>,
    budget_tokens: u64,
    required_prefix_id: Option<Uuid>,
) -> Vec<ChatMessage> {
    let messages = messages
        .into_iter()
        .map(clear_message_usage)
        .collect::<Vec<_>>();
    if messages.is_empty() || estimate_messages_tokens(&messages) <= budget_tokens {
        return messages;
    }
    let groups = owned_context_groups(&messages);
    if groups.is_empty() {
        return messages;
    }
    let required_index =
        required_prefix_id.and_then(|id| messages.iter().position(|message| message.id == id));
    let required_message = required_index.map(|index| messages[index].clone());
    let required_tokens = required_message.as_ref().map_or(0, estimate_message_tokens);
    let available_for_tail = budget_tokens.saturating_sub(required_tokens);
    let mut selected_rev: Vec<Vec<usize>> = Vec::new();
    let mut tokens = 0_u64;
    for group in groups.iter().rev() {
        if required_index.is_some_and(|required| group.contains(&required)) {
            continue;
        }
        let group_messages: Vec<ChatMessage> = group.iter().map(|&i| messages[i].clone()).collect();
        let group_tokens = estimate_messages_tokens(&group_messages);
        if !selected_rev.is_empty() && tokens.saturating_add(group_tokens) > available_for_tail {
            break;
        }
        tokens = tokens.saturating_add(group_tokens);
        selected_rev.push(group.clone());
        if selected_rev.len() == 1 && tokens > available_for_tail {
            // The newest complete group is mandatory; force-fit it below.
            break;
        }
    }
    selected_rev.reverse();
    let mut out = Vec::new();
    if let Some(required) = required_message {
        out.push(required);
    }
    for group in selected_rev {
        for index in group {
            out.push(messages[index].clone());
        }
    }
    if out.is_empty()
        && let Some(last) = messages.last()
    {
        let mut last = last.clone();
        last.content = truncate_chars(&last.content, 2_000);
        last.attachments.clear();
        out.push(last);
    }
    force_fit_messages(out, budget_tokens, required_prefix_id)
}

fn force_fit_messages(
    mut messages: Vec<ChatMessage>,
    budget_tokens: u64,
    required_prefix_id: Option<Uuid>,
) -> Vec<ChatMessage> {
    if estimate_messages_tokens(&messages) <= budget_tokens {
        return messages;
    }

    for message in &mut messages {
        message.usage = None;
        message.reasoning_content = None;
        message.openai_response_items.clear();
        if !message.attachments.is_empty() {
            let count = message.attachments.len();
            message.attachments.clear();
            message.content.push_str(&format!(
                "\n[attachments omitted during emergency trim: {count}]"
            ));
        }
        if message.role == ChatRole::Tool {
            message.content = truncate_chars(&message.content, 800);
        }
        if required_prefix_id != Some(message.id) {
            compact_tool_call_arguments(message);
        }
    }

    while estimate_messages_tokens(&messages) > budget_tokens {
        let candidate = messages
            .iter()
            .enumerate()
            .filter(|(_, message)| {
                let current = message.content.chars().count();
                if current <= 16 {
                    return false;
                }
                required_prefix_id != Some(message.id)
                    || truncate_summary_anchor_preserving_plan(&message.content, current / 2)
                        .chars()
                        .count()
                        < current
            })
            .max_by_key(|(_, message)| message.content.chars().count())
            .map(|(index, _)| index);
        let Some(index) = candidate else {
            break;
        };
        let current = messages[index].content.chars().count();
        messages[index].content = if required_prefix_id == Some(messages[index].id) {
            truncate_summary_anchor_preserving_plan(&messages[index].content, current / 2)
        } else {
            truncate_chars(&messages[index].content, current / 2)
        };
    }

    while estimate_messages_tokens(&messages) > budget_tokens && messages.len() > 2 {
        let groups = owned_context_groups(&messages);
        let removable = groups
            .iter()
            .take(groups.len().saturating_sub(1))
            .find(|group| {
                !group
                    .iter()
                    .any(|&index| required_prefix_id.is_some_and(|id| messages[index].id == id))
            });
        let Some(group) = removable else {
            break;
        };
        for &index in group.iter().rev() {
            messages.remove(index);
        }
    }

    messages
}

fn truncate_summary_anchor_preserving_plan(content: &str, max_chars: usize) -> String {
    let Some(plan_start) = content.find(ACTIVE_TASK_PLAN_PREFIX) else {
        return truncate_chars(content, max_chars);
    };
    let summary = content[..plan_start].trim_end();
    let plan = content[plan_start..].trim_start();
    let summary_budget = max_chars.saturating_sub(plan.chars().count().saturating_add(2));
    if summary_budget == 0 {
        return format!("{SUMMARY_ANCHOR_PREFIX}\n\n{plan}");
    }
    format!("{}\n\n{plan}", truncate_chars(summary, summary_budget))
}

fn compact_tool_call_arguments(message: &mut ChatMessage) {
    let Some(calls) = message
        .tool_calls
        .as_mut()
        .and_then(serde_json::Value::as_array_mut)
    else {
        return;
    };
    for call in calls {
        let Some(arguments) = call
            .get_mut("function")
            .and_then(|function| function.get_mut("arguments"))
        else {
            continue;
        };
        if arguments
            .as_str()
            .is_some_and(|value| value.chars().count() > 2_000)
        {
            *arguments = serde_json::Value::String(r#"{"_context_compacted":true}"#.to_string());
        }
    }
}

fn mechanical_summary(
    covered: &[ChatMessage],
    existing_checkpoint: Option<&ContextCheckpoint>,
) -> String {
    let mut lines = Vec::new();
    lines.push("1. User goal".to_string());
    if let Some(first_user) = covered.iter().find(|message| {
        message.role == ChatRole::User && !message.content.starts_with(SUMMARY_ANCHOR_PREFIX)
    }) {
        lines.push(format!(
            "- {}",
            truncate_chars(first_user.content.trim(), 400)
        ));
    } else if let Some(checkpoint) = existing_checkpoint {
        lines.push(format!(
            "- (from prior summary) {}",
            truncate_chars(checkpoint.summary.trim(), 400)
        ));
    } else {
        lines.push("- (unavailable after emergency trim)".to_string());
    }
    lines.push("2. Completed work".to_string());
    let assistant_bits: Vec<_> = covered
        .iter()
        .filter(|message| message.role == ChatRole::Assistant && !message.content.trim().is_empty())
        .rev()
        .take(3)
        .map(|message| format!("- {}", truncate_chars(message.content.trim(), 240)))
        .collect();
    if assistant_bits.is_empty() {
        lines.push("- See retained recent turns.".to_string());
    } else {
        lines.extend(assistant_bits.into_iter().rev());
    }
    lines.push("3. In progress".to_string());
    lines.push("- Context was auto-compacted after structural trim.".to_string());
    lines.push("4. Remaining / TODO".to_string());
    lines.push("- Continue from the retained recent messages and this summary.".to_string());
    lines.push("5. Critical constraints, decisions, paths, IDs, configs, errors".to_string());
    if let Some(checkpoint) = existing_checkpoint {
        lines.push(format!(
            "- Prior summary excerpt: {}",
            truncate_chars(checkpoint.summary.trim(), 600)
        ));
    } else {
        lines.push("- None captured during emergency trim.".to_string());
    }
    lines.push("6. Next concrete step".to_string());
    lines.push("- Resume the user's latest request using the retained tail.".to_string());
    lines.join("\n")
}

fn normalize_summary(content: &str) -> String {
    let trimmed = content.trim();
    if trimmed.chars().count() <= MAX_SUMMARY_CHARS {
        return trimmed.to_string();
    }
    truncate_chars(trimmed, MAX_SUMMARY_CHARS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        domain::{
            ImageAttachment, ImageSource, ModelUsage, TokenUsage,
            settings::DEFAULT_CONTEXT_COMPRESS_THRESHOLD_PERCENT,
        },
        llm::types::FunctionDefinition,
    };

    fn test_config(
        context_size: u32,
        threshold_percent: u8,
        output_reserve_tokens: u64,
    ) -> CompactionConfig {
        CompactionConfig {
            context_size,
            threshold_percent,
            output_reserve_tokens,
        }
    }

    fn msg(role: ChatRole, content: &str) -> ChatMessage {
        ChatMessage {
            id: Uuid::new_v4(),
            agent_id: Uuid::new_v4(),
            conversation_id: Uuid::new_v4(),
            role,
            content: content.to_string(),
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
        }
    }

    fn tool_call_message(call_ids: &[&str]) -> ChatMessage {
        let mut message = msg(ChatRole::Assistant, "");
        message.tool_calls = Some(serde_json::Value::Array(
            call_ids
                .iter()
                .map(|id| {
                    serde_json::json!({
                        "id": id,
                        "type": "function",
                        "function": {"name": "lookup", "arguments": "{}"}
                    })
                })
                .collect(),
        ));
        message
    }

    fn tool_result_message(call_id: &str, content: &str) -> ChatMessage {
        let mut message = msg(ChatRole::Tool, content);
        message.tool_call_id = Some(call_id.to_string());
        message
    }

    #[test]
    fn reused_call_ids_consume_each_following_result_once() {
        let history = vec![
            tool_result_message("id", "orphan"),
            tool_call_message(&["id"]),
            tool_result_message("id", "first"),
            tool_call_message(&["id"]),
            tool_result_message("id", "second"),
            tool_call_message(&["id"]),
        ];
        let normalized = normalize_tool_protocol(history);
        assert_eq!(normalized.len(), 6);
        assert_eq!(normalized[1].content, "first");
        assert_eq!(normalized[3].content, "second");
        assert!(
            normalized[5]
                .content
                .contains(PROTOCOL_INTERRUPTED_TOOL_REASON)
        );
    }

    #[test]
    fn reorders_tool_results_interrupted_by_guidance() {
        let user = msg(ChatRole::User, "start");
        let assistant = tool_call_message(&["call-1", "call-2"]);
        let guidance = msg(ChatRole::User, "also check the second case");
        let first = tool_result_message("call-1", "first result");
        let second = tool_result_message("call-2", "second result");
        let final_answer = msg(ChatRole::Assistant, "done");

        let built = build_llm_messages(
            vec![user, assistant, guidance, first, second, final_answer],
            None,
            None,
        );

        let roles: Vec<_> = built.iter().map(|message| message.role.clone()).collect();
        assert_eq!(
            roles,
            vec![
                ChatRole::User,
                ChatRole::Assistant,
                ChatRole::Tool,
                ChatRole::Tool,
                ChatRole::User,
                ChatRole::Assistant,
            ]
        );
        assert_eq!(built[2].tool_call_id.as_deref(), Some("call-1"));
        assert_eq!(built[3].tool_call_id.as_deref(), Some("call-2"));
        assert_eq!(built[4].content, "also check the second case");
    }

    #[test]
    fn synthesizes_missing_tool_results_in_call_order() {
        let assistant = tool_call_message(&["call-1", "call-2"]);
        let missing_second = tool_result_message("call-1", "first result");

        let built = build_llm_messages(vec![assistant, missing_second], None, None);

        assert_eq!(built.len(), 3);
        assert_eq!(built[0].role, ChatRole::Assistant);
        assert_eq!(built[1].role, ChatRole::Tool);
        assert_eq!(built[1].tool_call_id.as_deref(), Some("call-1"));
        assert_eq!(built[2].role, ChatRole::Tool);
        assert_eq!(built[2].tool_call_id.as_deref(), Some("call-2"));
        assert!(built[2].content.contains("interrupted"));
    }

    #[test]
    fn drops_orphan_tool_results_without_a_matching_call() {
        let user = msg(ChatRole::User, "continue");
        let orphan = tool_result_message("orphan", "stale result");

        let built = build_llm_messages(vec![orphan, user], None, None);

        assert_eq!(built.len(), 1);
        assert_eq!(built[0].role, ChatRole::User);
    }

    #[test]
    fn soft_limit_respects_threshold_band() {
        let config = test_config(100_000, 90, 4_096);
        assert_eq!(config.soft_limit_tokens(), 90_000);
        let config = test_config(100_000, 1, 4_096);
        assert_eq!(config.soft_limit_tokens(), 1_000);
        let small = test_config(8_000, 90, 2_000);
        assert_eq!(small.soft_limit_tokens(), 6_000);
    }

    #[test]
    fn build_llm_messages_injects_summary_and_keeps_tail() {
        let mut a = msg(ChatRole::User, "old");
        a.attachments.push(ImageAttachment {
            id: "covered-image".into(),
            name: "old.png".into(),
            media_type: "image/png".into(),
            is_mask: false,
            source: ImageSource::Local {
                path: "missing-covered-image.png".into(),
            },
        });
        let mut b = msg(ChatRole::Assistant, "old answer");
        let mut c = msg(ChatRole::User, "new");
        a.id = Uuid::new_v4();
        b.id = Uuid::new_v4();
        c.id = Uuid::new_v4();
        let checkpoint = ContextCheckpoint {
            summary: "goal: ship compact".into(),
            covers_until_message_id: b.id,
            created_at: Utc::now(),
            generation: 1,
            source_tokens_estimate: 100,
        };
        let plan = ActiveTaskPlanContext {
            planning_id: "123456".to_string(),
            current_step: "Implement compaction".to_string(),
            steps: vec![
                "1. [in_progress] Implement compaction".to_string(),
                "2. [pending] Run tests".to_string(),
            ],
        };
        let built = build_llm_messages(vec![a, b, c.clone()], Some(&checkpoint), Some(&plan));
        assert_eq!(built.len(), 2);
        assert!(
            built[0].attachments.is_empty(),
            "covered images must not be copied into the summary"
        );
        assert!(built[0].content.contains("goal: ship compact"));
        assert!(
            built[0]
                .content
                .contains(&format!("planning_id: {}", plan.planning_id))
        );
        assert!(
            built[0]
                .content
                .contains("current_step: Implement compaction")
        );
        assert_eq!(built[1].id, c.id);
    }

    #[test]
    fn checkpoint_rewrite_drops_stale_usage_snapshot() {
        let old_user = msg(ChatRole::User, "old");
        let old_assistant = msg(ChatRole::Assistant, "old answer");
        let mut retained = msg(ChatRole::Assistant, "recent answer");
        retained.usage = Some(ModelUsage {
            tokens: TokenUsage {
                total_prompt_tokens: 90_000,
                output_tokens: 5_000,
                ..TokenUsage::default()
            },
            total_tokens: 95_000,
            cost_usd: None,
            image_count: None,
            provider_id: Uuid::new_v4(),
            model_id: "test".to_string(),
        });
        let checkpoint = ContextCheckpoint {
            summary: "compact state".to_string(),
            covers_until_message_id: old_assistant.id,
            created_at: Utc::now(),
            generation: 1,
            source_tokens_estimate: 95_000,
        };

        let built = build_llm_messages(
            vec![old_user, old_assistant, retained],
            Some(&checkpoint),
            None,
        );

        assert!(built.iter().all(|message| message.usage.is_none()));
        assert!(projected_context_tokens(&built) < 1_000);
    }

    #[test]
    fn context_window_estimate_ignores_historical_model_usage() {
        let mut recent = msg(ChatRole::Assistant, "recent answer");
        recent.usage = Some(ModelUsage {
            tokens: TokenUsage {
                total_prompt_tokens: 900_000,
                input_tokens: 900_000,
                output_tokens: 4_000,
                ..TokenUsage::default()
            },
            total_tokens: 904_000,
            cost_usd: None,
            image_count: None,
            provider_id: Uuid::new_v4(),
            model_id: "test".to_string(),
        });
        let estimate = projected_request_tokens(&[recent], "system", None);
        assert!(estimate < 100);
    }

    #[test]
    fn repeated_compaction_includes_previous_summary_once() {
        let covered = vec![
            ChatMessage {
                id: Uuid::new_v4(),
                agent_id: Uuid::new_v4(),
                conversation_id: Uuid::new_v4(),
                role: ChatRole::User,
                content: format!("{SUMMARY_ANCHOR_PREFIX}\nprevious state"),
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
            },
            msg(ChatRole::User, "new work"),
        ];
        let checkpoint = ContextCheckpoint {
            summary: "previous state".to_string(),
            covers_until_message_id: covered[0].id,
            created_at: Utc::now(),
            generation: 1,
            source_tokens_estimate: 100,
        };

        let summary_input = build_summarizer_messages(&covered, Some(&checkpoint));
        let occurrences = summary_input
            .iter()
            .filter(|message| message.content.contains("previous state"))
            .count();
        assert_eq!(occurrences, 1);
    }

    #[test]
    fn summarizer_omits_old_image_payloads_but_keeps_attachment_presence() {
        let mut old = msg(ChatRole::User, "old image context");
        old.attachments.push(ImageAttachment {
            id: "old-image".to_string(),
            name: "old.png".to_string(),
            media_type: "image/png".to_string(),
            is_mask: false,
            source: ImageSource::Base64 {
                data: "large-base64-payload".to_string(),
            },
        });

        let summary_input = build_summarizer_messages(&[old], None);

        assert_eq!(summary_input.len(), 1);
        assert!(summary_input[0].attachments.is_empty());
        assert!(
            summary_input[0]
                .content
                .contains("[attachments omitted: 1 image(s)]")
        );
        assert!(!summary_input[0].content.contains("large-base64-payload"));
    }

    #[test]
    fn structural_trim_reduces_projected_tokens() {
        let mut messages = Vec::new();
        for i in 0..20 {
            messages.push(msg(
                if i % 2 == 0 {
                    ChatRole::User
                } else {
                    ChatRole::Assistant
                },
                &"x".repeat(2_000),
            ));
        }
        let before = projected_context_tokens(&messages);
        let config = test_config(8_000, DEFAULT_CONTEXT_COMPRESS_THRESHOLD_PERCENT, 2_000);
        let outcome = compact_structurally(messages, None, &config, 200, before, None);
        assert!(outcome.did_compact);
        assert!(outcome.estimated_tokens_after < before);
        assert!(outcome.checkpoint.is_some());
    }

    #[test]
    fn needs_compaction_uses_soft_limit() {
        let messages = vec![msg(ChatRole::User, &"a".repeat(20_000))];
        let config = test_config(1_000, 50, 100);
        assert!(needs_compaction_with_fixed(
            &messages,
            &config,
            fixed_request_tokens("", None),
        ));
        let tiny = vec![msg(ChatRole::User, "hi")];
        assert!(!needs_compaction_with_fixed(
            &tiny,
            &config,
            fixed_request_tokens("", None),
        ));
    }

    #[test]
    fn request_budget_counts_system_prompt_and_tools() {
        let messages = vec![msg(ChatRole::User, "hi")];
        let tools = vec![ToolDefinition {
            kind: "function".to_string(),
            function: FunctionDefinition {
                name: "large_tool".to_string(),
                description: "x".repeat(4_000),
                parameters: serde_json::json!({"type": "object"}),
            },
        }];
        let config = test_config(1_000, 90, 100);

        assert!(needs_compaction_with_fixed(
            &messages,
            &config,
            fixed_request_tokens(&"s".repeat(1_000), Some(&tools)),
        ));
    }

    #[test]
    fn emergency_trim_keeps_summary_and_latest_group() {
        let mut summary = msg(
            ChatRole::User,
            &format!("{SUMMARY_ANCHOR_PREFIX}\n{}", "s".repeat(4_000)),
        );
        let latest = msg(ChatRole::User, &"latest".repeat(2_000));
        let summary_id = summary.id;
        summary.usage = None;

        let trimmed =
            trim_messages_to_token_budget(vec![summary, latest.clone()], 800, Some(summary_id));

        assert_eq!(trimmed.first().map(|message| message.id), Some(summary_id));
        assert_eq!(trimmed.last().map(|message| message.id), Some(latest.id));
        assert!(estimate_messages_tokens(&trimmed) <= 800);
    }

    #[test]
    fn emergency_trim_preserves_active_plan_inside_summary_anchor() {
        let plan = ActiveTaskPlanContext {
            planning_id: "123456".to_string(),
            current_step: "Keep the plan ID".to_string(),
            steps: vec!["1. [in_progress] Keep the plan ID".to_string()],
        };
        let summary = msg(
            ChatRole::User,
            &render_summary_anchor_content(&"s".repeat(4_000), Some(&plan)),
        );
        let summary_id = summary.id;
        let latest = msg(ChatRole::User, &"latest".repeat(2_000));

        let trimmed =
            trim_messages_to_token_budget(vec![summary, latest.clone()], 800, Some(summary_id));

        assert_eq!(trimmed.first().map(|message| message.id), Some(summary_id));
        assert!(
            trimmed[0]
                .content
                .contains(&format!("planning_id: {}", plan.planning_id))
        );
        assert!(
            trimmed[0]
                .content
                .contains("current_step: Keep the plan ID")
        );
    }

    #[test]
    fn refreshing_summary_anchor_is_idempotent() {
        let plan = ActiveTaskPlanContext {
            planning_id: "123456".to_string(),
            current_step: "Keep one plan block".to_string(),
            steps: vec!["1. [in_progress] Keep one plan block".to_string()],
        };
        let mut messages = vec![msg(
            ChatRole::User,
            &render_summary_anchor_content("summary", Some(&plan)),
        )];

        refresh_active_task_plan_anchor(&mut messages, Some(&plan));
        let once = messages[0].content.clone();
        refresh_active_task_plan_anchor(&mut messages, Some(&plan));

        assert_eq!(messages[0].content, once);
        assert_eq!(once.matches(SUMMARY_ANCHOR_PREFIX).count(), 1);
        assert_eq!(once.matches(ACTIVE_TASK_PLAN_PREFIX).count(), 1);
    }
}
