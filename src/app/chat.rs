use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::Utc;
use uuid::Uuid;

use crate::{
    app::AppState,
    domain::{
        Agent, AgentToolsConfig, ChatMessage, ChatMessageStatus, ChatRole, ImageAttachment,
        ImageSource, ModelProvider, SkillManifest, ThinkingLevel,
    },
    error::{AppError, AppResult},
    fsutil,
    storage::BUILTIN_WEIAGENT_CLI_SKILL_NAME,
};

const MAX_USER_MESSAGE_BYTES: usize = 100 * 1024;
const MAX_SYSTEM_PROMPT_BYTES: usize = 512 * 1024;
const MAX_SKILL_DESCRIPTION_CHARS: usize = 512;
const MAX_IMAGE_ATTACHMENTS: usize = 8;
const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;
const MAX_TOTAL_IMAGE_BYTES: usize = 32 * 1024 * 1024;
const SUPPORTED_IMAGE_TYPES: &[&str] = &["image/png", "image/jpeg", "image/webp", "image/gif"];

pub struct PreparedChat {
    pub group_context: Option<crate::domain::groups::GroupRunContext>,
    pub agent: Agent,
    pub provider: ModelProvider,
    pub user_message: ChatMessage,
    pub messages_for_llm: Vec<ChatMessage>,
    pub checkpoint: Option<crate::domain::ContextCheckpoint>,
    pub context_compress_threshold_percent: u8,
    pub system_prompt: String,
    pub tools_config: AgentToolsConfig,
    pub skill_snapshot: Vec<SkillManifest>,
    pub thinking_level: Option<ThinkingLevel>,
    pub plan_mode: bool,
    pub chat_only: bool,
    pub goal_mode: bool,
    /// Configured goal-mode tool loop budget for this turn.
    pub goal_loop_iterations: u32,
}

/// Agent tools config loaded from the persisted defaults and agent overrides.
pub(crate) async fn effective_tools_config(
    state: &AppState,
    agent_id: Uuid,
) -> AppResult<AgentToolsConfig> {
    state.store.read_agent_tools_config(agent_id).await
}

pub async fn prepare_chat(
    state: &AppState,
    conversation_id: Uuid,
    content: &str,
    attachments: &[ImageAttachment],
    thinking_level: ThinkingLevel,
    restart_from_message_id: Option<Uuid>,
) -> AppResult<PreparedChat> {
    prepare_chat_inner(
        state,
        conversation_id,
        content,
        attachments,
        thinking_level,
        restart_from_message_id,
        ChatPreparationMode::Message,
    )
    .await
}

/// Prepare a chat turn with the Codex-style planning workflow enabled.
pub async fn prepare_chat_plan_mode(
    state: &AppState,
    conversation_id: Uuid,
    content: &str,
    attachments: &[ImageAttachment],
    thinking_level: ThinkingLevel,
    restart_from_message_id: Option<Uuid>,
) -> AppResult<PreparedChat> {
    prepare_chat_inner(
        state,
        conversation_id,
        content,
        attachments,
        thinking_level,
        restart_from_message_id,
        ChatPreparationMode::Plan,
    )
    .await
}

/// Prepare the agent context for internal operations that do not create a user turn.
pub async fn prepare_chat_context(
    state: &AppState,
    conversation_id: Uuid,
    thinking_level: ThinkingLevel,
) -> AppResult<PreparedChat> {
    prepare_chat_inner(
        state,
        conversation_id,
        "",
        &[],
        thinking_level,
        None,
        ChatPreparationMode::Context,
    )
    .await
}

pub(crate) async fn prepare_text_chat(
    state: &AppState,
    conversation_id: Uuid,
    content: &str,
) -> AppResult<PreparedChat> {
    prepare_chat_inner(
        state,
        conversation_id,
        content,
        &[],
        ThinkingLevel::default(),
        None,
        ChatPreparationMode::TextOnly,
    )
    .await
}

enum ChatPreparationMode {
    TextOnly,
    Message,
    Plan,
    Context,
}

async fn prepare_chat_inner(
    state: &AppState,
    conversation_id: Uuid,
    content: &str,
    attachments: &[ImageAttachment],
    thinking_level: ThinkingLevel,
    restart_from_message_id: Option<Uuid>,
    mode: ChatPreparationMode,
) -> AppResult<PreparedChat> {
    let chat_only = matches!(mode, ChatPreparationMode::TextOnly);
    let context_only = matches!(mode, ChatPreparationMode::Context);
    let plan_mode = matches!(mode, ChatPreparationMode::Plan);
    let content = content.trim();
    if !context_only && content.is_empty() && attachments.is_empty() {
        return Err(AppError::BadRequest(
            "message content and attachments cannot both be empty".to_string(),
        ));
    }
    if content.len() > MAX_USER_MESSAGE_BYTES {
        return Err(AppError::BadRequest(format!(
            "message content exceeds {MAX_USER_MESSAGE_BYTES} bytes"
        )));
    }

    let conversation = state.store.get_conversation(conversation_id).await?;
    let goal_mode = conversation.goal_mode && !plan_mode && !chat_only;
    let settings = state.store.read_settings().await?;
    let goal_loop_iterations = settings
        .goal_loop_iterations
        .clamp(1, crate::domain::settings::MAX_GOAL_LOOP_ITERATIONS);
    let agent = state.store.get_agent(conversation.agent_id).await?;
    let provider = state
        .store
        .get_model_provider(agent.model_provider_id)
        .await?;
    validate_attachments(attachments)?;
    let model_config = provider
        .model_configs
        .iter()
        .find(|config| config.model_id == agent.model_id);
    // Off means "do not enable thinking": omit all thinking params, same as models
    // that do not support thinking. Only non-Off levels are forwarded.
    let thinking_level = if model_config.is_some_and(|config| config.thinking)
        && thinking_level != ThinkingLevel::Off
    {
        Some(thinking_level)
    } else {
        None
    };
    let tools_config = effective_tools_config(state, agent.id).await?;
    let can_delegate_images = !plan_mode && !chat_only && tools_config.coding_agent.is_enabled();
    if !attachments.is_empty()
        && !can_delegate_images
        && !model_config.is_some_and(|config| config.multimodal)
        && !tools_config.image_generation.enabled
    {
        return Err(AppError::BadRequest(
            "the selected model is not configured for multimodal image input".to_string(),
        ));
    }
    if !chat_only {
        state.mcp_manager.prepare_agent(agent.id).await?;
    }
    let mut skill_settings = state.skill_manager.settings(Some(agent.id)).await?;
    if chat_only {
        skill_settings.defaults.clear();
        skill_settings.effective.clear();
    }
    let mut tools_config = tools_config;
    // Build the prompt and tool list from the same settings for this turn.
    if plan_mode || chat_only {
        tools_config.task_planning.enabled = false;
    }
    for skill in &skill_settings.effective {
        let root = std::path::Path::new(&skill.root_dir);
        if let Ok(canonical) = std::fs::canonicalize(root) {
            let value = fsutil::display_path(&canonical);
            if !tools_config
                .terminal
                .allowed_cwd_roots
                .iter()
                .any(|item| item == &value)
            {
                tools_config.terminal.allowed_cwd_roots.push(value);
            }
        }
    }
    let mut system_prompt = if chat_only {
        "You are a text-only assistant. Answer in the user's language. You have no access to tools, files, tasks, or other conversations.".to_owned()
    } else {
        state
            .store
            .build_agent_system_prompt(&agent, &tools_config)
            .await?
    };
    if !skill_settings.effective.is_empty() {
        system_prompt.push_str("\n\n## Available Skills (catalog)\n\n");
        system_prompt.push_str(
            "The entries below are Skill metadata, not loaded Skill instructions. When a Skill is relevant, use skill_view to load its instructions for the current task.\n\n<available_skills>\n",
        );
        for skill in &skill_settings.effective {
            let description = compact_skill_description(&skill.description);
            if let Some(group) = &skill.group {
                system_prompt.push_str(&format!("- {} [{}]: {}\n", skill.name, group, description));
            } else {
                system_prompt.push_str(&format!("- {}: {}\n", skill.name, description));
            }
        }
        system_prompt.push_str("</available_skills>\n");
    }
    if skill_settings
        .effective
        .iter()
        .any(|skill| skill.name == BUILTIN_WEIAGENT_CLI_SKILL_NAME && skill.is_builtin)
    {
        system_prompt.push_str("\n\n## WeiAgent Service Context\n\n");
        let service_context = format!(
            "The current runtime is the `weiagent` intelligent agent service. When the user describes an operation without naming another target, interpret it as an operation on this running service. Current agent ID: {}. Current conversation ID: {}. For service operations, including creating Agents or groups, managing grouped memos inside Tasks, manual or scheduled tasks and channel notifications, load the `{BUILTIN_WEIAGENT_CLI_SKILL_NAME}` Skill and its relevant reference with skill_view. Shared tasks are separate from this turn's task_planning steps. Apply the Skill only to the relevant request. Use a service-first installation workflow: when the user asks to install or download a Skill, run `weiagent skill install SOURCE`, then verify the Skill in this running service. When the user asks to install or add an MCP server, configure it in this running service with `weiagent mcp add --file FILE` or the matching CLI command, then run the relevant test or reload and verify the server. Treat downloaded Skill sources, MCP repositories, and configuration files as preparation; completion means the resource is installed and configured in the current WeiAgent service.",
            agent.id, conversation_id
        );
        system_prompt.push_str(&service_context);
    }
    if plan_mode {
        system_prompt.push_str(
            "\n\n## Plan Mode\n\nUse the plan_mode_interaction function for this independent interactive planning workflow. The interactive plan has no planning_id. You MUST ask at least two focused clarification questions before producing a plan. Ask them in one function call containing a questions array; each question must include an id, question text, selection_mode (single or multiple), and 2 to 5 ordered options with id, title, and short description, plus allow_custom=true. Use single for mutually exclusive choices and multiple when the user may choose several options. You may call tools to inspect context, but do not make changes. When requirements are clear, call the same function with status=ready and a complete plan (title, summary, steps, assumptions). Never emit XML or JSON protocol text in your assistant message. Wait for the user's explicit approval through the UI before execution. Execution begins only after the UI sends a new normal-mode message.",
        );
    }
    if goal_mode {
        system_prompt.push_str(&format!(
            "\n\n## Goal Mode\n\nGoal mode is active for this conversation. Keep working autonomously toward the user's objective until it is complete or you are truly blocked. Do not stop early, do not ask for confirmation merely to pause, and prefer concrete tool use over describing future work. This turn allows up to {goal_loop_iterations} tool-capable iterations. If that budget is reached, summarize completed work, remaining work, and the exact next step."
        ));
    }
    let group_context = if chat_only {
        None
    } else {
        state.store.group_run_context(conversation_id).await?
    };
    if let Some(context) = &group_context {
        system_prompt.push_str(&crate::app::groups::prompt(state, context, attachments).await?);
    }
    if system_prompt.len() > MAX_SYSTEM_PROMPT_BYTES {
        return Err(AppError::BadRequest(format!(
            "agent system prompt exceeds {MAX_SYSTEM_PROMPT_BYTES} bytes"
        )));
    }
    if let Some(message_id) = restart_from_message_id {
        state
            .store
            .truncate_conversation_from_message(conversation_id, message_id)
            .await?;
    }
    // A previous run may have persisted an assistant tool call before the
    // result was written. Complete that protocol pair before building context.
    state
        .store
        .repair_incomplete_tool_calls(conversation_id)
        .await?;
    let (mut history, mut checkpoint) = state
        .store
        .read_conversation_context(conversation_id)
        .await?;
    if group_context
        .as_ref()
        .is_some_and(|context| context.dispatch_id.is_none())
    {
        for message in &mut history {
            if message.role == ChatRole::Assistant && message.agent_id != agent.id {
                message.content = format!(
                    "[Group member {} reported]\n{}",
                    message.agent_id, message.content
                );
                if !model_config.is_some_and(|config| config.multimodal)
                    && !message.attachments.is_empty()
                {
                    let artifacts = message
                        .attachments
                        .iter()
                        .map(|a| a.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    message.content.push_str(&format!("\nGenerated image artifacts: {artifacts}. This coordinator model cannot view images directly."));
                    message.attachments.clear();
                }
            }
        }
    }
    // Older checkpoints did not save the active plan. Backfill once only if
    // it still has its original state. Newer updates are already in the tail.
    if tools_config.task_planning.enabled
        && !context_only
        && let Some(saved) = checkpoint.as_mut()
        && saved.task_plan_snapshot.is_none()
        && history
            .first()
            .is_some_and(|message| message.id == saved.covers_until_message_id)
        && let Some(plan) = state.store.read_task_plan(conversation_id).await?
        && plan.updated_at <= saved.created_at
    {
        saved.task_plan_snapshot = Some(crate::app::context_compress::task_plan_snapshot(&plan));
        state
            .store
            .write_context_checkpoint(conversation_id, saved.clone())
            .await?;
    }
    let history_for_llm = crate::app::context_compress::build_llm_messages(
        history,
        checkpoint.as_ref(),
        tools_config.task_planning.enabled,
    );
    // Compaction works on the existing context. It neither creates a new
    // turn nor needs to load local images as inline data for a multimodal API.
    let mut messages_for_llm = if context_only {
        history_for_llm
    } else {
        normalize_history_for_llm(
            history_for_llm,
            model_config.is_some_and(|config| config.multimodal),
        )
        .await?
    };
    let user_message = ChatMessage {
        id: Uuid::new_v4(),
        agent_id: agent.id,
        conversation_id,
        role: ChatRole::User,
        content: content.to_string(),
        reasoning_content: None,
        openai_response_items: Vec::new(),
        status: ChatMessageStatus::Done,
        created_at: Utc::now(),
        tool_calls: None,
        tool_call_id: None,
        attachments: attachments.to_vec(),
        usage: None,
        shortcut_actions: Vec::new(),
        system_event: None,
    };
    if let Some((skill_name, task)) = parse_skill_command(content)
        && skill_settings
            .defaults
            .iter()
            .any(|skill| skill.name == skill_name)
    {
        let selected = skill_settings
            .effective
            .iter()
            .find(|skill| skill.name == skill_name)
            .ok_or_else(|| {
                AppError::BadRequest(format!(
                    "Skill '{skill_name}' is not enabled for this Agent"
                ))
            })?;
        let skill_content = state
            .skill_manager
            .content_from_manifest(selected, None)
            .await?
            .content;
        messages_for_llm.push(ChatMessage {
            id: Uuid::new_v4(),
            agent_id: agent.id,
            conversation_id,
            role: ChatRole::User,
            content: format!("The user explicitly selected the '{skill_name}' Skill. Follow this Skill for the current task only:\n\n{skill_content}\n\nCurrent task:\n{task}"),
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
        });
    }
    if !context_only {
        let mut llm_user_message = user_message.clone();
        normalize_attachments_for_llm(&mut llm_user_message.attachments).await?;
        if !model_config.is_some_and(|config| config.multimodal) {
            append_text_only_attachment_references(
                &mut llm_user_message.content,
                &llm_user_message.attachments,
            );
            llm_user_message.attachments = Vec::new();
        }
        messages_for_llm.push(llm_user_message);
    }

    Ok(PreparedChat {
        group_context,
        agent,
        provider,
        user_message,
        messages_for_llm,
        checkpoint,
        context_compress_threshold_percent: settings.context_compress_threshold_percent,
        system_prompt,
        tools_config,
        skill_snapshot: skill_settings.effective,
        thinking_level,
        plan_mode,
        chat_only,
        goal_mode,
        goal_loop_iterations,
    })
}

fn parse_skill_command(content: &str) -> Option<(String, String)> {
    let content = content.trim();
    let rest = content.strip_prefix('/')?;
    let boundary = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let name = rest[..boundary].trim().to_ascii_lowercase();
    if name.is_empty()
        || !name
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-' || ch == '_')
    {
        return None;
    }
    let task = rest[boundary..].trim().to_string();
    Some((name, task))
}

fn compact_skill_description(description: &str) -> String {
    let compact = description.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = compact.chars();
    let truncated = chars
        .by_ref()
        .take(MAX_SKILL_DESCRIPTION_CHARS)
        .collect::<String>();
    if chars.next().is_some() {
        format!("{truncated} [truncated]")
    } else {
        truncated
    }
}

async fn normalize_history_for_llm(
    history: Vec<ChatMessage>,
    supports_multimodal: bool,
) -> AppResult<Vec<ChatMessage>> {
    let mut normalized = Vec::with_capacity(history.len());
    for mut message in history {
        if message.role == ChatRole::Tool {
            message.content = normalize_stored_tool_result_for_llm(&message.content);
        }
        prepare_attachments_for_model(&mut message, supports_multimodal).await?;

        if message.role == ChatRole::Assistant
            && !message.attachments.is_empty()
            && message.tool_calls.is_none()
        {
            let attachments = std::mem::take(&mut message.attachments);
            let has_assistant_content = !message.content.is_empty()
                || message
                    .reasoning_content
                    .as_deref()
                    .is_some_and(|value| !value.is_empty())
                || !message.openai_response_items.is_empty();
            let image_message = ChatMessage {
                // Keep the persisted assistant id so context checkpoints remain stable
                // across turns after the image is represented as a user input.
                id: message.id,
                agent_id: message.agent_id,
                conversation_id: message.conversation_id,
                role: ChatRole::User,
                content: String::new(),
                reasoning_content: None,
                openai_response_items: Vec::new(),
                status: ChatMessageStatus::Done,
                created_at: message.created_at,
                tool_calls: None,
                tool_call_id: None,
                attachments,
                usage: None,
                shortcut_actions: Vec::new(),
                system_event: None,
            };
            if has_assistant_content {
                normalized.push(message);
            }
            normalized.push(image_message);
        } else {
            normalized.push(message);
        }
    }
    Ok(normalized)
}

/// Prepare a transient message copy for a model request. Raster images are
/// normalized for multimodal models. Other presentation-only formats, such as
/// generated SVG files, remain available in persisted history while their
/// metadata is handed to the model as text.
pub(crate) async fn prepare_attachments_for_model(
    message: &mut ChatMessage,
    supports_multimodal: bool,
) -> AppResult<()> {
    if message.attachments.is_empty() {
        return Ok(());
    }
    if !supports_multimodal {
        append_text_only_attachment_references(&mut message.content, &message.attachments);
        message.attachments.clear();
        return Ok(());
    }

    let mut model_attachments = Vec::with_capacity(message.attachments.len());
    let mut metadata_only = Vec::new();
    for attachment in std::mem::take(&mut message.attachments) {
        if SUPPORTED_IMAGE_TYPES.contains(&attachment.media_type.as_str()) {
            model_attachments.push(attachment);
        } else {
            metadata_only.push(attachment);
        }
    }
    append_text_only_attachment_references(&mut message.content, &metadata_only);
    message.attachments = model_attachments;
    normalize_attachments_for_llm(&mut message.attachments).await
}

pub(crate) fn append_text_only_attachment_references(
    content: &mut String,
    attachments: &[ImageAttachment],
) {
    if attachments.is_empty() {
        return;
    }
    if !content.is_empty() {
        content.push('\n');
    }
    content.push_str(
        "Image attachments kept outside model input (the selected chat model cannot view them directly):",
    );
    for attachment in attachments {
        content.push_str(&format!(
            "\n- id={} name={:?} type={}",
            attachment.id, attachment.name, attachment.media_type
        ));
    }
    content.push_str(
        "\nUse these attachment IDs only with tools that explicitly accept image references.",
    );
}

/// Normalize tool messages written by older runs before they enter a new
/// request. This keeps legacy volatile metadata from breaking the reusable
/// prompt prefix after a restart.
fn normalize_stored_tool_result_for_llm(content: &str) -> String {
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(content) else {
        return content.to_string();
    };
    let Some(object) = value.as_object_mut() else {
        return content.to_string();
    };
    match object.get("status").and_then(serde_json::Value::as_str) {
        Some("completed") => {
            object.remove("duration_ms");
            object.remove("output_cursor");
        }
        Some("running") => {
            object.remove("duration_ms");
        }
        Some("pending_approval") => {
            object.remove("approval_id");
        }
        _ => {}
    }
    let normalized = serde_json::to_string(&value).unwrap_or_else(|_| content.to_string());
    crate::app::tool_result::sanitize_stored_tool_content(&normalized)
}

#[cfg(test)]
mod tool_result_tests {
    use super::normalize_stored_tool_result_for_llm;

    #[test]
    fn legacy_completed_metadata_is_normalized() {
        let normalized = normalize_stored_tool_result_for_llm(
            r#"{"status":"completed","stdout":"ok","duration_ms":17,"output_cursor":2}"#,
        );
        assert_eq!(normalized, r#"{"status":"completed","stdout":"ok"}"#);
    }

    #[test]
    fn legacy_pending_approval_id_is_normalized() {
        let normalized = normalize_stored_tool_result_for_llm(
            r#"{"status":"pending_approval","command":"COMMAND","approval_id":"APPROVAL"}"#,
        );
        let value: serde_json::Value = serde_json::from_str(&normalized).unwrap();
        assert_eq!(value["status"], "pending_approval");
        assert_eq!(value["command"], "COMMAND");
        assert!(value.get("approval_id").is_none());
    }

    #[test]
    fn legacy_tool_image_data_is_removed_from_content() {
        let normalized = normalize_stored_tool_result_for_llm(
            r#"{"status":"completed","structured_content":{"images":[{"data":"BASE64_PAYLOAD","source_type":"base64","name":"a.png"}]}}"#,
        );
        assert!(!normalized.contains("BASE64_PAYLOAD"));
        assert!(normalized.contains("redacted"));
    }
}

#[cfg(test)]
mod skill_command_tests {
    use super::parse_skill_command;

    #[test]
    fn parses_explicit_skill_commands_only_at_message_start() {
        assert_eq!(
            parse_skill_command("/rust-review check this"),
            Some(("rust-review".to_string(), "check this".to_string()))
        );
        assert_eq!(
            parse_skill_command("/rust-review"),
            Some(("rust-review".to_string(), String::new()))
        );
        assert_eq!(parse_skill_command("please /rust-review check"), None);
        assert_eq!(
            parse_skill_command("/rust-reviewer check"),
            Some(("rust-reviewer".to_string(), "check".to_string()))
        );
    }
}

#[cfg(test)]
mod skill_prompt_tests {
    use super::compact_skill_description;

    #[test]
    fn compacts_and_bounds_skill_descriptions() {
        let description = "first line\nsecond line";
        assert_eq!(
            compact_skill_description(description),
            "first line second line"
        );

        let long = "x".repeat(600);
        let compact = compact_skill_description(&long);
        assert!(compact.ends_with(" [truncated]"));
        assert!(compact.len() < long.len());
    }
}

pub(crate) async fn normalize_attachments_for_llm(
    attachments: &mut [ImageAttachment],
) -> AppResult<()> {
    super::attachments::normalize(attachments).await
}

pub(crate) fn validate_attachments(attachments: &[ImageAttachment]) -> AppResult<()> {
    if attachments.len() > MAX_IMAGE_ATTACHMENTS {
        return Err(AppError::BadRequest(format!(
            "a message can contain at most {MAX_IMAGE_ATTACHMENTS} images"
        )));
    }
    let mut total_bytes = 0_usize;
    for attachment in attachments {
        if !SUPPORTED_IMAGE_TYPES.contains(&attachment.media_type.as_str()) {
            return Err(AppError::BadRequest(format!(
                "unsupported image type {}",
                attachment.media_type
            )));
        }
        match &attachment.source {
            ImageSource::Base64 { data } => {
                if data.len() > MAX_IMAGE_BYTES.div_ceil(3) * 4 {
                    return Err(AppError::BadRequest(format!(
                        "image attachment {} exceeds {MAX_IMAGE_BYTES} bytes",
                        attachment.name
                    )));
                }
                let bytes = STANDARD.decode(data).map_err(|_| {
                    AppError::BadRequest(format!(
                        "image attachment {} contains invalid base64 data",
                        attachment.name
                    ))
                })?;
                if bytes.len() > MAX_IMAGE_BYTES {
                    return Err(AppError::BadRequest(format!(
                        "image attachment {} exceeds {MAX_IMAGE_BYTES} bytes",
                        attachment.name
                    )));
                }
                total_bytes = total_bytes.saturating_add(bytes.len());
            }
            ImageSource::Url { url } => {
                let parsed = reqwest::Url::parse(url).map_err(|_| {
                    AppError::BadRequest(format!(
                        "image attachment {} contains an invalid URL",
                        attachment.name
                    ))
                })?;
                if !matches!(parsed.scheme(), "http" | "https") {
                    return Err(AppError::BadRequest(
                        "image URLs must use http or https".to_string(),
                    ));
                }
            }
            ImageSource::Local { .. } => {
                return Err(AppError::BadRequest(
                    "local generated images cannot be used as user attachments".to_string(),
                ));
            }
        }
    }
    if total_bytes > MAX_TOTAL_IMAGE_BYTES {
        return Err(AppError::BadRequest(format!(
            "image attachments exceed {MAX_TOTAL_IMAGE_BYTES} total bytes"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use uuid::Uuid;

    use super::*;

    fn assistant_with_attachment(attachment: ImageAttachment) -> ChatMessage {
        ChatMessage {
            id: Uuid::new_v4(),
            agent_id: Uuid::new_v4(),
            conversation_id: Uuid::new_v4(),
            role: ChatRole::Assistant,
            content: String::new(),
            reasoning_content: None,
            openai_response_items: Vec::new(),
            status: ChatMessageStatus::Done,
            created_at: Utc::now(),
            tool_calls: None,
            tool_call_id: None,
            attachments: vec![attachment],
            usage: None,
            shortcut_actions: Vec::new(),
            system_event: None,
        }
    }

    fn image_attachment(source: ImageSource) -> ImageAttachment {
        ImageAttachment {
            id: "generated-image".to_string(),
            name: "generated.png".to_string(),
            media_type: "image/png".to_string(),
            is_mask: false,
            source,
        }
    }

    fn png_data() -> String {
        let image = image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255]));
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .expect("test PNG should encode");
        STANDARD.encode(bytes.into_inner())
    }

    #[tokio::test]
    async fn normalizes_generated_assistant_image_as_user_context() {
        let message =
            assistant_with_attachment(image_attachment(ImageSource::Base64 { data: png_data() }));
        let message_id = message.id;

        let normalized = normalize_history_for_llm(vec![message], true)
            .await
            .expect("multimodal history should be accepted");

        assert_eq!(normalized.len(), 1);
        assert_eq!(normalized[0].id, message_id);
        assert_eq!(normalized[0].role, ChatRole::User);
        assert!(normalized[0].content.is_empty());
        assert_eq!(normalized[0].attachments.len(), 1);
    }

    #[tokio::test]
    async fn text_only_model_receives_attachment_references_without_image_payloads() {
        let history = vec![assistant_with_attachment(image_attachment(
            ImageSource::Base64 { data: png_data() },
        ))];

        let normalized = normalize_history_for_llm(history, false)
            .await
            .expect("text-only model should keep image context as text references");

        assert_eq!(normalized.len(), 1);
        assert!(normalized[0].attachments.is_empty());
        assert!(normalized[0].content.contains("id=generated-image"));
        assert!(normalized[0].content.contains("generated.png"));
    }

    #[tokio::test]
    async fn generated_svg_stays_in_history_without_entering_multimodal_input() {
        let mut svg = image_attachment(ImageSource::Local {
            path: "/missing/generated-poster.svg".to_string(),
        });
        svg.id = "generated-svg".to_string();
        svg.name = "generated-poster.svg".to_string();
        svg.media_type = "image/svg+xml".to_string();
        let history = vec![ChatMessage {
            id: Uuid::new_v4(),
            agent_id: Uuid::new_v4(),
            conversation_id: Uuid::new_v4(),
            role: ChatRole::Tool,
            content: "{\"status\":\"completed\"}".to_string(),
            reasoning_content: None,
            openai_response_items: Vec::new(),
            status: ChatMessageStatus::Done,
            created_at: Utc::now(),
            tool_calls: None,
            tool_call_id: Some("generate-image-call".to_string()),
            attachments: vec![
                image_attachment(ImageSource::Base64 { data: png_data() }),
                svg,
            ],
            usage: None,
            shortcut_actions: Vec::new(),
            system_event: None,
        }];

        let normalized = normalize_history_for_llm(history, true)
            .await
            .expect("generated SVG must not break multimodal history normalization");

        assert_eq!(normalized.len(), 1);
        assert_eq!(normalized[0].attachments.len(), 1);
        assert_eq!(normalized[0].attachments[0].media_type, "image/png");
        assert!(matches!(
            normalized[0].attachments[0].source,
            ImageSource::Base64 { .. }
        ));
        assert!(normalized[0].content.contains("id=generated-svg"));
        assert!(normalized[0].content.contains("generated-poster.svg"));
        assert!(normalized[0].content.contains("kept outside model input"));
    }
}
