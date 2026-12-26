use crate::{
    app::{AppState, handlers::conversations},
    domain::{
        AgentResponse, AssistantTaskSource, AssistantTaskStatus, AssistantTaskView,
        ChatShortcutAction, ChatShortcutKind, Conversation, CreateConversationRequest,
        ImageAttachment, ImageSource, McpServer, NewAssistantTask, RunTaskRequest,
        SendMessageRequest, SkillManifest,
        channels::{Channel, ChannelMedia, ChannelQuote, ChannelTarget},
    },
    error::{AppError, AppResult},
};
use axum::extract::{Path, State};
use uuid::Uuid;

fn command_card(group: bool, options: Option<&crate::domain::channels::FeishuOptions>) -> String {
    let mut sections = Vec::new();
    sections.push(
        "╭━ 🧭 WeiAgent 指令卡 ━╮
┃ 直接发消息 → 交给智能体",
    );
    if group {
        sections.push("┃ @智能体名 内容 → 指定智能体（可多个）");
    }
    sections.push(
        "┃ 核心命令中英文等价 · 英文不区分大小写
┃
┣━ 💬 WeiAgent 会话",
    );
    if options.is_none_or(|o| o.sessions) {
        sections.push(
            "┃ 「/new」「/新建」[名称] → 新建并切换
┃ 「/sessions」「/会话列表」 → 查看会话
┃ 「/switch」「/切换」ID/名称 → 切换会话",
        );
    }
    sections.push("┃ 「/status」「/状态」 → 当前会话状态");
    if group {
        sections.push("┃ 「/members」「/成员」 → 查看主智能体和可 @ 的子智能体");
    }
    sections.push(
        "┃ 「/stop」「/停止」 → 停止当前会话的执行
┃
┣━ 🛠 任务与队列
┃ 「/plan」「/规划」内容 → 先规划再执行
┃ 「/goal」「/目标」内容 → 按设置的循环次数执行目标
┃ 「/goal」off → 关闭目标模式
┃ 「/queue」「/排队」 → 查看排队消息
┃ 「/guide」「/引导」[内容|#N] → 引导任务
┃ 「/remove」「/删除」#N → 移除排队消息
┃ 「/compress」「/压缩」 → 压缩上下文",
    );
    if options.is_none_or(|o| o.shortcuts) {
        sections.push("┃ 「/shortcuts」「/快捷指令」 → 快捷项菜单");
    }
    sections.push(
        "┃
┣━ 📝 共享任务清单
┃ 「/task」「/任务」内容 → 新建待办，不会自动执行
┃ 「/tasks」「/任务列表」[视图] → 默认查看未完成待办
┃ 待办：inbox 未完成 · done 已完成 · todo 全部待办
┃ 手动：manual · manual_with_runs · manual_without_runs
┃ 定时：scheduled · automatic · paused · ended
┃ 跨类型：today 今日 · all 全部
┃ 「/done」「/完成」#编号 → 勾选待办事项
┃ 「/reopen」「/重开」#编号 → 重新打开待办
┃ 「/run」「/执行」#编号 → 执行一次手动或定时任务，不改变定时规则
┃",
    );
    if options.is_none_or(|o| o.shortcuts) {
        sections.push(
            "┣━ ⚙️ 扩展（仅英文）
┃ 「/skill」#编号|名称 内容 → 选择 Skill
┃ 「/mcp」#编号|名称 内容 → 选择 MCP
┃ 「/tool」#编号|名称 内容 → 选择工具
┃ 只发命令 → 查看已开启列表
┃ 再发第二条斜杠命令 → 选择并发送
┃",
        );
    }
    if options.is_none_or(|o| o.approvals) {
        sections.push(
            "┣━ 🔐 审批
┃ 「/approvals」「/待审批」 → 查看待审批
┃ 「/approve」「/批准」ID → 批准操作
┃ 「/reject」「/拒绝」ID → 拒绝操作
┃",
        );
    }
    sections.push(
        "┣━ 💡 提示
┃ 任务执行中，普通消息自动排队
┃ 「/guide」「/引导」#N 可引导排队消息
┃ // 开头可发送以 / 开头的普通文本
┃ 「/help」「/帮助」 → 查看本指令卡
╰━━━━━━━━╯",
    );
    sections.join("\n")
}

pub fn split_command(text: &str) -> Option<(&str, &str)> {
    let text = text.trim();
    if !text.starts_with('/') || text.starts_with("//") {
        return None;
    }
    let split = text.find(char::is_whitespace).unwrap_or(text.len());
    Some((&text[..split], text[split..].trim()))
}

/// Map every supported alias to one stable command. English aliases are
/// case-insensitive; Chinese aliases are exact Unicode command names.
pub(super) fn canonical_command(command: &str) -> Option<&'static str> {
    let english = |name: &str| command.eq_ignore_ascii_case(name);
    match command {
        _ if english("/help") || command == "/帮助" => Some("/help"),
        _ if english("/approvals") || command == "/待审批" || command == "/审批" => {
            Some("/approvals")
        }
        _ if english("/approve") || command == "/批准" || command == "/同意" => {
            Some("/approve")
        }
        _ if english("/reject") || command == "/拒绝" => Some("/reject"),
        _ if english("/sessions") || command == "/会话列表" || command == "/会话" => {
            Some("/sessions")
        }
        _ if english("/new") || command == "/新建" => Some("/new"),
        _ if english("/switch") || command == "/切换" => Some("/switch"),
        _ if english("/members") || command == "/成员" => Some("/members"),
        _ if english("/status") || command == "/状态" || command == "/当前会话" => {
            Some("/status")
        }
        _ if english("/queue") || command == "/排队" => Some("/queue"),
        _ if english("/guide") || command == "/引导" => Some("/guide"),
        _ if english("/remove") || command == "/删除" => Some("/remove"),
        _ if english("/stop") || command == "/停止" => Some("/stop"),
        _ if english("/compress") || english("/compact") || command == "/压缩" => {
            Some("/compress")
        }
        _ if english("/shortcuts") || command == "/快捷指令" => Some("/shortcuts"),
        _ if english("/plan") || command == "/规划" => Some("/plan"),
        _ if english("/goal") || command == "/目标" => Some("/goal"),
        _ if english("/task") || command == "/任务" => Some("/task"),
        _ if english("/tasks") || command == "/任务列表" || command == "/任务清单" => {
            Some("/tasks")
        }
        _ if english("/done") || command == "/完成" => Some("/done"),
        _ if english("/reopen") || command == "/重开" || command == "/恢复" => Some("/reopen"),
        _ if english("/run") || command == "/执行" => Some("/run"),
        // Extension commands are intentionally English-only. Chinese aliases
        // such as /技能、/MCP服务、/工具 are not registered.
        _ if english("/skill") => Some("/skill"),
        _ if english("/mcp") => Some("/mcp"),
        _ if english("/tool") => Some("/tool"),
        _ => None,
    }
}

fn is_goal_off(args: &str) -> bool {
    matches!(
        args.trim().to_ascii_lowercase().as_str(),
        "off" | "关闭" | "停止"
    )
}

fn is_goal_on(args: &str) -> bool {
    matches!(args.trim().to_ascii_lowercase().as_str(), "on" | "开启")
}

pub(super) fn is_request_command(command: &str, args: &str) -> bool {
    match canonical_command(command) {
        Some("/plan") => true,
        // Bare /goal and /goal on|off are channel controls; content starts a goal turn.
        Some("/goal") => !args.trim().is_empty() && !is_goal_off(args) && !is_goal_on(args),
        // A bare extension command is a listing request handled by control();
        // adding a selector and content turns it into a message request.
        Some("/skill" | "/mcp" | "/tool") => !args.trim().is_empty(),
        _ => false,
    }
}

/// Both names map to the same guidance behavior. There is deliberately no
/// `/steer` alias: channel terminology is "guidance", not queue jumping.
pub fn guidance_command(text: &str) -> Option<(&str, &str)> {
    let (command, args) = split_command(text)?;
    (canonical_command(command)? == "/guide").then_some((command, args))
}

pub fn parse_mentions(text: &str, members: &[AgentResponse]) -> AppResult<(String, Vec<Uuid>)> {
    let mut remaining = text.trim();
    let mut ids = Vec::new();
    while let Some(rest) = remaining.strip_prefix('@') {
        let mut matches: Vec<_> = members
            .iter()
            .filter(|agent| {
                rest.strip_prefix(&agent.name)
                    .is_some_and(|tail| tail.is_empty() || tail.starts_with(char::is_whitespace))
                    || rest
                        .strip_prefix(&agent.id.to_string())
                        .is_some_and(|tail| {
                            tail.is_empty() || tail.starts_with(char::is_whitespace)
                        })
            })
            .collect();
        matches.sort_by_key(|a| std::cmp::Reverse(a.name.len()));
        let Some(agent) = matches.first() else {
            return Err(AppError::BadRequest(
                "未找到被 @ 的智能体，请用「/members」「/成员」查看。智能体名后需要空格".into(),
            ));
        };
        if matches.iter().filter(|a| a.name == agent.name).count() > 1
            && !rest.starts_with(&agent.id.to_string())
        {
            return Err(AppError::BadRequest(
                "WeiAgent 群聊中有同名智能体，请使用「/members」「/成员」中的智能体 ID 进行 @"
                    .into(),
            ));
        }
        let len = if rest.starts_with(&agent.id.to_string()) {
            agent.id.to_string().len()
        } else {
            agent.name.len()
        };
        remaining = rest[len..].trim_start();
        if !ids.contains(&agent.id) {
            ids.push(agent.id)
        }
    }
    if remaining.trim().is_empty() {
        return Err(AppError::BadRequest("请在 @成员 后输入消息内容".into()));
    }
    Ok((remaining.to_string(), ids))
}

async fn enabled_skills(state: &AppState, agent: Uuid) -> AppResult<Vec<SkillManifest>> {
    Ok(state
        .skill_manager
        .settings(Some(agent))
        .await?
        .effective
        .into_iter()
        .filter(|skill| skill.enabled)
        .collect())
}

async fn enabled_mcp_servers(state: &AppState, agent: Uuid) -> AppResult<Vec<McpServer>> {
    Ok(state
        .store
        .read_mcp_agent_settings(agent)
        .await?
        .effective
        .into_iter()
        .filter(|server| server.enabled && !server.is_t3_code_integration())
        .collect())
}

async fn enabled_builtin_tools(state: &AppState, agent: Uuid) -> AppResult<Vec<(String, String)>> {
    let tools = state.store.read_agent_tools_config(agent).await?;
    let mut items = Vec::new();
    if tools.web_search.enabled {
        items.push(("web_search".to_string(), "网络搜索".to_string()));
    }
    Ok(items)
}

fn shortcut_detail(text: &str) -> String {
    let compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut detail: String = compact.chars().take(48).collect();
    if compact.chars().count() > 48 {
        detail.push('…');
    }
    detail
}

fn normalize_shortcut_selector(selector: &str) -> &str {
    let selector = selector.trim();
    selector
        .strip_prefix('#')
        .or_else(|| selector.strip_prefix('＃'))
        .unwrap_or(selector)
}

fn shortcut_selector_index(
    selector: &str,
    length: usize,
    command: &str,
) -> AppResult<Option<usize>> {
    let Ok(index) = selector.parse::<usize>() else {
        return Ok(None);
    };
    if index == 0 || index > length {
        return Err(AppError::BadRequest(format!(
            "「{command}」没有第 {index} 项，请先发送「{command}」查看已启用列表。"
        )));
    }
    Ok(Some(index - 1))
}

async fn list_skills(state: &AppState, agent: Uuid) -> AppResult<String> {
    let items = enabled_skills(state, agent).await?;
    if items.is_empty() {
        return Ok("⚡ 已启用的 Skill\n\n当前没有已启用的 Skill。\n可在网页端启用后再试。\n\n此命令仅支持英文。".into());
    }
    let rows = items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let detail = shortcut_detail(&item.description);
            if detail.is_empty() {
                format!("{}. {}", index + 1, item.name)
            } else {
                format!("{}. {} · {}", index + 1, item.name, detail)
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    Ok(format!(
        "⚡ 已启用的 Skill · {} 个\n\n{rows}\n\n选择并发送（再发一条斜杠命令）：\n「/skill」#编号 内容\n「/skill」名称 内容\n\n此命令仅支持英文。",
        items.len()
    ))
}

async fn list_mcp_servers(state: &AppState, agent: Uuid) -> AppResult<String> {
    let items = enabled_mcp_servers(state, agent).await?;
    if items.is_empty() {
        return Ok("🔌 已启用的 MCP\n\n当前没有已启用的 MCP 服务。\n可在网页端启用后再试。\n\n此命令仅支持英文。".into());
    }
    let rows = items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let detail = shortcut_detail(&item.description);
            let title = if detail.is_empty() {
                item.name.clone()
            } else {
                format!("{} · {detail}", item.name)
            };
            format!("{}. {title}\n   ID：{}", index + 1, item.id)
        })
        .collect::<Vec<_>>()
        .join("\n");
    Ok(format!(
        "🔌 已启用的 MCP · {} 个\n\n{rows}\n\n选择并发送（再发一条斜杠命令）：\n「/mcp」#编号 内容\n「/mcp」名称或 ID 内容\n\n此命令仅支持英文。",
        items.len()
    ))
}

async fn list_builtin_tools(state: &AppState, agent: Uuid) -> AppResult<String> {
    let items = enabled_builtin_tools(state, agent).await?;
    if items.is_empty() {
        return Ok("🛠 已启用的工具\n\n当前没有已启用的内置工具。\n可在网页端启用后再试。\n\n此命令仅支持英文。".into());
    }
    let rows = items
        .iter()
        .enumerate()
        .map(|(index, (id, name))| format!("{}. {id} · {name}", index + 1))
        .collect::<Vec<_>>()
        .join("\n");
    Ok(format!(
        "🛠 已启用的工具 · {} 个\n\n{rows}\n\n选择并发送（再发一条斜杠命令）：\n「/tool」#编号 内容\n「/tool」名称 内容\n\n此命令仅支持英文。",
        items.len()
    ))
}

async fn list_shortcuts(state: &AppState, agent: Uuid) -> AppResult<String> {
    let skills = enabled_skills(state, agent).await?;
    let mcps = enabled_mcp_servers(state, agent).await?;
    let tools = enabled_builtin_tools(state, agent).await?;
    let total = skills.len() + mcps.len() + tools.len();
    if total == 0 {
        return Ok("⚡ 当前没有已启用的 Skill、MCP 或工具。\n\n可在网页端启用后再试。\n\n扩展命令 /skill、/mcp、/tool 仅支持英文。\n常用命令：「/plan」「/queue」「/guide」「/remove」「/compress」".into());
    }
    let mut sections = Vec::new();
    if !skills.is_empty() {
        let rows = skills
            .iter()
            .enumerate()
            .map(|(index, item)| format!("{}. {}", index + 1, item.name))
            .collect::<Vec<_>>()
            .join("\n");
        sections.push(format!("【Skill】\n{rows}"));
    }
    if !mcps.is_empty() {
        let rows = mcps
            .iter()
            .enumerate()
            .map(|(index, item)| format!("{}. {}", index + 1, item.name))
            .collect::<Vec<_>>()
            .join("\n");
        sections.push(format!("【MCP】\n{rows}"));
    }
    if !tools.is_empty() {
        let rows = tools
            .iter()
            .enumerate()
            .map(|(index, (id, name))| format!("{}. {id} · {name}", index + 1))
            .collect::<Vec<_>>()
            .join("\n");
        sections.push(format!("【工具】\n{rows}"));
    }
    Ok(format!(
        "⚡ 快捷项 · {total} 个\n\n{}\n\n选择并发送：\n「/skill」#编号 内容\n「/mcp」#编号 内容\n「/tool」#编号 内容\n\n只发 /skill、/mcp、/tool 可查看各自列表。扩展命令仅支持英文。\n常用命令：「/plan」「/queue」「/guide」「/remove」「/compress」",
        sections.join("\n\n")
    ))
}

pub async fn request(
    state: &AppState,
    channel: &Channel,
    text: &str,
    media: &[ChannelMedia],
    quote: Option<&ChannelQuote>,
) -> AppResult<SendMessageRequest> {
    let normalized = text
        .strip_prefix("//")
        .map(|s| format!("/{s}"))
        .unwrap_or_else(|| text.to_string());
    let (agent_id, body, mentions) = match channel.target {
        ChannelTarget::Agent(id) => (id, normalized, Vec::new()),
        ChannelTarget::Group(id) => {
            let group = state.store.get_group(id).await?;
            let members: Vec<_> = state
                .store
                .list_agents()
                .await?
                .into_iter()
                .filter(|a| group.member_ids.contains(&a.id))
                .collect();
            let (body, mentions) = if normalized.trim().is_empty() {
                (String::new(), Vec::new())
            } else {
                parse_mentions(&normalized, &members)?
            };
            let agent_id = mentions
                .first()
                .copied()
                .unwrap_or(group.coordinator_agent_id);
            (agent_id, body, mentions)
        }
    };
    let mut request: SendMessageRequest =
        serde_json::from_value(serde_json::json!({"content":body,"mention_agent_ids":mentions}))?;
    if let Some(f) = &channel.feishu {
        request.stream = f.options.cards && f.options.progress;
    }
    // Request-level shortcuts mirror the web composer: planning, plus
    // selecting an enabled Skill, MCP server, or built-in tool.
    if let Some((command, args)) = split_command(&request.content.clone())
        .filter(|_| !text.starts_with("//"))
        .and_then(|(command, args)| canonical_command(command).map(|command| (command, args)))
    {
        if command == "/plan" {
            if args.is_empty() {
                return Err(AppError::BadRequest("用法：「/plan」「/规划」 内容".into()));
            }
            request.content = args.into();
            request.plan_mode = true;
        } else if command == "/goal" {
            if args.is_empty() {
                return Err(AppError::BadRequest(
                    "用法：「/goal」「/目标」 内容；发送「/goal」off 可关闭目标模式".into(),
                ));
            }
            request.content = args.into();
            request.goal_mode = Some(true);
        } else if matches!(command, "/skill" | "/mcp" | "/tool") {
            if channel
                .feishu
                .as_ref()
                .is_some_and(|f| !f.options.shortcuts)
            {
                return Err(AppError::BadRequest("此渠道未开启快捷指令".into()));
            }
            let (selector, content) = args.split_once(char::is_whitespace).ok_or_else(|| {
                AppError::BadRequest(format!(
                    "用法：「{command}」#编号|名称 内容。先单独发送「{command}」查看已启用列表。"
                ))
            })?;
            if content.trim().is_empty() {
                return Err(AppError::BadRequest("请输入消息内容".into()));
            }
            let selector = normalize_shortcut_selector(selector);
            let (kind, id, label, prefix) = match command {
                "/skill" => {
                    let items = enabled_skills(state, agent_id).await?;
                    let index = shortcut_selector_index(selector, items.len(), "/skill")?;
                    let item = match index {
                        Some(index) => items[index].clone(),
                        None => items
                            .into_iter()
                            .find(|item| item.name == selector)
                            .ok_or_else(|| {
                                AppError::BadRequest(format!(
                                    "未找到已启用的 Skill「{selector}」。先发送「/skill」查看列表。"
                                ))
                            })?,
                    };
                    (
                        ChatShortcutKind::Skill,
                        item.name.clone(),
                        item.name.clone(),
                        format!("请优先帮我使用「{}」技能。", item.name),
                    )
                }
                "/mcp" => {
                    let items = enabled_mcp_servers(state, agent_id).await?;
                    let index = shortcut_selector_index(selector, items.len(), "/mcp")?;
                    let item = match index {
                        Some(index) => items[index].clone(),
                        None => items
                            .into_iter()
                            .find(|item| item.name == selector || item.id.to_string() == selector)
                            .ok_or_else(|| {
                                AppError::BadRequest(format!(
                                    "未找到已启用的 MCP「{selector}」。先发送「/mcp」查看列表。"
                                ))
                            })?,
                    };
                    (
                        ChatShortcutKind::Mcp,
                        item.id.to_string(),
                        item.name.clone(),
                        format!("请优先帮我使用「{}」MCP 服务。", item.name),
                    )
                }
                _ => {
                    let items = enabled_builtin_tools(state, agent_id).await?;
                    let index = shortcut_selector_index(selector, items.len(), "/tool")?;
                    let (id, label) = match index {
                        Some(index) => items[index].clone(),
                        None => items
                            .into_iter()
                            .find(|(id, label)| id == selector || label == selector)
                            .ok_or_else(|| {
                                AppError::BadRequest(format!(
                                    "未找到已启用的工具「{selector}」。先发送「/tool」查看列表。"
                                ))
                            })?,
                    };
                    (
                        ChatShortcutKind::BuiltinTool,
                        id,
                        label.clone(),
                        format!("请优先帮我使用「{}」工具。", label),
                    )
                }
            };
            request.shortcut_actions = vec![ChatShortcutAction {
                kind,
                id,
                name: label,
            }];
            request.content = format!("{prefix}\n\n{}", content.trim());
        }
    }
    let supports_images = channel_agent_supports_images(state, agent_id).await?;
    let mut attachments = Vec::new();
    let mut media_notes = Vec::new();
    for item in media {
        let path = std::path::Path::new(&item.path);
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("attachment")
            .to_string();
        media_notes.push(format!("[用户发送的{}：{}]", item.kind.label(), item.path));
        if item.kind.is_image() && supports_images && attachments.len() < 3 {
            attachments.push(ImageAttachment {
                id: Uuid::new_v4().to_string(),
                name,
                media_type: mime_guess::from_path(path)
                    .first_or_octet_stream()
                    .essence_str()
                    .to_string(),
                is_mask: false,
                source: ImageSource::Local {
                    path: item.path.clone(),
                },
            });
        }
    }
    if let Some(quote) = quote {
        let quoted = quote
            .partial_text
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or(quote.text.trim());
        if !quoted.is_empty() {
            let block = format!("[引用消息]\n{quoted}\n[/引用消息]");
            request.content = if request.content.trim().is_empty() {
                block
            } else {
                format!("{block}\n\n{}", request.content.trim())
            };
        }
    }
    if !media_notes.is_empty() {
        let notes = media_notes.join("\n");
        request.content = if request.content.trim().is_empty() {
            notes
        } else {
            format!("{}\n\n{notes}", request.content.trim_end())
        };
    }
    if request.content.trim().is_empty() && !attachments.is_empty() {
        request.content = "请查看用户发送的图片。".into();
    }
    request.attachments = attachments;
    Ok(request)
}

pub async fn guide(
    state: &AppState,
    channel: &Channel,
    run_id: Uuid,
    text: &str,
    media: &[ChannelMedia],
    quote: Option<&ChannelQuote>,
) -> AppResult<String> {
    if text.trim().is_empty() && media.is_empty() {
        return Err(AppError::BadRequest(
            "用法：「/guide」「/引导」 内容".into(),
        ));
    }
    let request = request(state, channel, text, media, quote).await?;
    conversations::steer_run(
        State(state.clone()),
        Path(run_id),
        axum::Json(conversations::SteerRunRequest {
            content: request.content,
            attachments: request.attachments,
        }),
    )
    .await?;
    Ok("✅ 已引导当前任务，执行过程会参考这条内容。".into())
}

async fn channel_agent_supports_images(state: &AppState, agent_id: Uuid) -> AppResult<bool> {
    let agent = state.store.get_agent(agent_id).await?;
    let provider = state
        .store
        .get_model_provider(agent.model_provider_id)
        .await?;
    Ok(provider
        .model_configs
        .iter()
        .any(|config| config.model_id == agent.model_id && config.multimodal))
}

fn task_status_label(status: AssistantTaskStatus) -> &'static str {
    match status {
        AssistantTaskStatus::Open => "未完成",
        AssistantTaskStatus::Done => "已完成",
    }
}

async fn tasks_inbox_reply(state: &AppState, args: &str) -> AppResult<String> {
    use chrono::Local;
    let view = match args.trim().to_ascii_lowercase().as_str() {
        "" | "inbox" | "收件箱" | "未完成" => AssistantTaskView::Inbox,
        "manual" | "手动任务" => AssistantTaskView::Manual,
        "manual_with_runs" | "有执行记录" => AssistantTaskView::ManualWithRuns,
        "manual_without_runs" | "从未执行" => AssistantTaskView::ManualWithoutRuns,
        "scheduled" | "定时任务" => AssistantTaskView::Scheduled,
        "paused" | "已暂停" => AssistantTaskView::Paused,
        "ended" | "已结束" => AssistantTaskView::Ended,
        "todo" | "待办事项" => AssistantTaskView::Todo,
        "automatic" | "自动执行" => AssistantTaskView::Automatic,
        "today" | "今日" | "今天" => AssistantTaskView::Today,
        "done" | "已完成" => AssistantTaskView::Done,
        "all" | "全部" => AssistantTaskView::All,
        other => {
            return Err(AppError::BadRequest(format!(
                "未知任务视图 '{other}'。可用：manual、manual_with_runs、manual_without_runs、scheduled、automatic、paused、ended、todo、inbox、done、today、all"
            )));
        }
    };
    let tasks = state.store.list_tasks(view, None, 20, 0).await?;
    let title = match view {
        AssistantTaskView::Manual => "手动任务",
        AssistantTaskView::ManualWithRuns => "有执行记录的手动任务",
        AssistantTaskView::ManualWithoutRuns => "从未执行的手动任务",
        AssistantTaskView::Scheduled => "定时任务",
        AssistantTaskView::Paused => "已暂停的定时任务",
        AssistantTaskView::Ended => "已结束的定时任务",
        AssistantTaskView::Todo => "待办事项",
        AssistantTaskView::Automatic => "自动执行任务",
        AssistantTaskView::Today => "今日任务",
        AssistantTaskView::Inbox => "未完成待办",
        AssistantTaskView::Done => "已完成待办",
        AssistantTaskView::All => "全部任务",
    };
    if tasks.is_empty() {
        return Ok(format!(
            "📝 {title}\n\n暂无任务。\n\n记录一条 → 「/task」「/任务」 内容"
        ));
    }
    let items = tasks
        .iter()
        .map(|task| {
            let notes = task.notes.trim();
            let notes = if notes.is_empty() {
                String::new()
            } else {
                format!("\n{}", notes.chars().take(120).collect::<String>())
            };
            format!(
                "#{} · {} · {}\n创建于 {}{}",
                task.seq,
                match task.kind {
                    crate::domain::tasks::TaskKind::Todo => task_status_label(task.status),
                    crate::domain::tasks::TaskKind::Manual => "手动任务",
                    crate::domain::tasks::TaskKind::Scheduled
                        if task.status == AssistantTaskStatus::Done =>
                        "已结束",
                    crate::domain::tasks::TaskKind::Scheduled
                        if task.schedule.as_ref().is_some_and(|p| p.enabled) =>
                        "定时任务",
                    _ => "已暂停",
                },
                task.title,
                task.created_at.with_timezone(&Local).format("%m-%d %H:%M"),
                notes
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    Ok(format!(
        "📝 {title} · {} 条\n\n{items}\n\n完成待办 → 「/done」#编号\n运行手动或定时任务 → 「/run」#编号",
        tasks.len()
    ))
}

async fn sessions(state: &AppState, target: ChannelTarget) -> AppResult<Vec<Conversation>> {
    match target {
        ChannelTarget::Agent(id) => state.store.list_conversations(id).await,
        ChannelTarget::Group(id) => state.store.list_group_conversations(id).await,
    }
}

async fn binding_agent(state: &AppState, target: ChannelTarget) -> AppResult<Uuid> {
    match target {
        ChannelTarget::Agent(id) => Ok(id),
        ChannelTarget::Group(id) => Ok(state.store.get_group(id).await?.coordinator_agent_id),
    }
}

async fn switch_session(state: &AppState, channel: &Channel, conversation: Uuid) -> AppResult<()> {
    let target = channel.target;
    state
        .store
        .update_channel(channel.id, move |current| {
            if current.target != target {
                return Err(AppError::Conflict("渠道绑定已变更，请重新选择会话".into()));
            }
            current.conversation_id = conversation;
            Ok(())
        })
        .await?;
    Ok(())
}

pub(super) fn channel_help(channel: &Channel, context: &str) -> String {
    let group = matches!(channel.target, ChannelTarget::Group(_));
    if let Some(f) = &channel.feishu
        && context != f.chat_id
    {
        if context.starts_with("member:chat:") {
            return "💬 当前权限仅支持文字对话和「/help」「/帮助」。".into();
        }
        let members = if group {
            "\n「/members」「/成员」查看主智能体和可 @ 的子智能体"
        } else {
            ""
        };
        return format!(
            "🧭 WeiAgent 指令卡\n「/plan」「/规划」内容\n「/stop」「/停止」当前会话{members}\n「/run」「/执行」#编号 执行一次手动或定时任务\n「/help」「/帮助」查看本指令卡"
        );
    }
    command_card(group, channel.feishu.as_ref().map(|f| &f.options))
}

/// Channel-only controls are intercepted before the shared message executor.
/// None means this is an ordinary message (including a shared composer shortcut).
pub async fn control(state: &AppState, channel: &Channel, text: &str) -> AppResult<Option<String>> {
    control_with_context(state, channel, text, channel.destination()).await
}

pub(super) async fn control_with_context(
    state: &AppState,
    channel: &Channel,
    text: &str,
    context: &str,
) -> AppResult<Option<String>> {
    let Some((raw_command, args)) = split_command(text) else {
        return Ok(None);
    };
    let Some(command) = canonical_command(raw_command) else {
        return Err(AppError::BadRequest(
            "未知斜杠命令。发送「/help」「/帮助」查看；以 // 开头可发送普通文本。".into(),
        ));
    };
    let reply = match command {
        "/help" => channel_help(channel, context),
        "/approvals" => {
            let approvals = pending_approvals(state, channel.conversation_id).await?;
            if approvals.is_empty() {
                "✅ 暂无待审批操作\n\n当前会话无需你确认，可以继续发消息。".into()
            } else {
                let items = approvals
                    .iter()
                    .enumerate()
                    .map(|(index, a)| {
                        format!(
                            "【操作 {}】\n{}\n\n批准 → /approve {} 或 /批准 {}\n拒绝 → /reject {} 或 /拒绝 {}",
                            index + 1,
                            a.command,
                            a.approval_id,
                            a.approval_id,
                            a.approval_id,
                            a.approval_id
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n\n────────\n\n");
                format!("🔐 待审批操作 · {} 项\n\n{items}", approvals.len())
            }
        }
        "/approve" | "/reject" => {
            let approval = pending_approvals(state, channel.conversation_id)
                .await?
                .into_iter()
                .find(|a| a.approval_id == args)
                .ok_or_else(|| {
                    AppError::BadRequest(
                        "审批不存在、已过期或不属于当前会话。请用「/approvals」「/待审批」查看。"
                            .into(),
                    )
                })?;
            let decision = if command == "/approve" {
                crate::domain::ApprovalDecision::Approve
            } else {
                crate::domain::ApprovalDecision::Reject
            };
            let _ = crate::app::handlers::tools::approve_tool_call(
                State(state.clone()),
                axum::Json(crate::domain::ApprovalRequest {
                    approval_id: approval.approval_id,
                    agent_id: approval.agent_id,
                    decision,
                }),
            )
            .await?;
            if command == "/approve" {
                "✅ 已批准本次操作。".into()
            } else {
                "⛔ 已拒绝本次操作。".into()
            }
        }
        "/sessions" => {
            let sessions = sessions(state, channel.target).await?;
            let items = sessions
                .iter()
                .take(50)
                .enumerate()
                .map(|(index, c)| {
                    format!(
                        "{}. {}{}\nID：{}",
                        index + 1,
                        c.title,
                        if c.id == channel.conversation_id {
                            " ← 当前"
                        } else {
                            ""
                        },
                        c.id
                    )
                })
                .collect::<Vec<_>>()
                .join("\n\n");
            let count = if sessions.len() > 50 {
                format!("{} 个（显示前 50 个）", sessions.len())
            } else {
                format!("{} 个", sessions.len())
            };
            format!(
                "💬 WeiAgent 会话列表 · {count}\n\n{items}\n\n切换 → 「/switch」「/切换」序号、ID 或名称"
            )
        }
        "/new" => {
            if args.chars().count() > 80 {
                return Err(AppError::BadRequest("会话名称最多 80 个字符".into()));
            }
            let title = if !args.is_empty() {
                args
            } else if channel.feishu.is_some() {
                "飞书新会话"
            } else {
                "微信新会话"
            };
            let request = CreateConversationRequest {
                title: Some(title.into()),
            };
            let c = match channel.target {
                ChannelTarget::Agent(id) => state.store.create_conversation(id, request).await?,
                ChannelTarget::Group(id) => {
                    state.store.create_group_conversation(id, request).await?
                }
            };
            switch_session(state, channel, c.id).await?;
            format!(
                "✅ 已新建并切换\n\n💬 {}\n现在发送消息，即可开始新话题。",
                c.title
            )
        }
        "/switch" => {
            let sessions = sessions(state, channel.target).await?;
            let mut matches: Vec<_> = sessions
                .iter()
                .filter(|c| c.id.to_string() == args || c.title == args)
                .collect();
            // Existing IDs and exact conversation titles still take precedence.
            if matches.is_empty()
                && let Some(session) = args
                    .trim_start_matches('#')
                    .parse::<usize>()
                    .ok()
                    .filter(|n| (1..=50).contains(n))
                    .and_then(|n| sessions.get(n - 1))
            {
                matches.push(session);
            }
            if matches.len() != 1 {
                return Err(AppError::BadRequest(
                    "会话名称不存在或有重名，请用「/sessions」「/会话列表」查看，并使用完整会话 ID"
                        .into(),
                ));
            }
            switch_session(state, channel, matches[0].id).await?;
            format!(
                "✅ 已切换会话\n\n💬 {}\n接下来的消息会发到这个会话。",
                matches[0].title
            )
        }
        "/members" => {
            let ChannelTarget::Group(id) = channel.target else {
                return Ok(Some(
                    "当前绑定的是单个智能体，直接发送消息即可。只有智能体群聊支持 @ 成员。".into(),
                ));
            };
            let group = state.store.get_group(id).await?;
            let agents = state.store.list_agents().await?;
            let lead = agents
                .iter()
                .find(|a| a.id == group.coordinator_agent_id)
                .ok_or(AppError::NotFound)?;
            let items = agents
                .iter()
                .filter(|a| group.member_ids.contains(&a.id))
                .map(|a| format!("• @{}\nID：{}", a.name, a.id))
                .collect::<Vec<_>>()
                .join("\n\n");
            format!(
                "👥 {}\n\n主智能体：{}（直接发消息）\nID：{}\n\n子智能体（{} 位）\n{items}\n\n指定子智能体 → @智能体名 消息内容\n同名时可用 @智能体ID 区分。",
                group.name,
                lead.name,
                lead.id,
                group.member_ids.len()
            )
        }
        "/status" => {
            let (kind, name) = match channel.target {
                ChannelTarget::Agent(id) => ("智能体单聊", state.store.get_agent(id).await?.name),
                ChannelTarget::Group(id) => ("智能体群聊", state.store.get_group(id).await?.name),
            };
            let c = state
                .store
                .get_conversation(channel.conversation_id)
                .await?;
            let run = state.run_manager.active_for_conversation(c.id);
            let status = run
                .map(|r| match r.phase.as_deref() {
                    Some("waiting_for_model") => "正在思考",
                    Some("compacting_context") => "正在整理上下文",
                    Some("executing_tool") => "正在执行工具",
                    Some("waiting_for_approval") => "等待你的审批",
                    _ => "正在处理",
                })
                .unwrap_or("空闲，可以发消息");
            format!(
                "📍 当前会话\n\nWeiAgent {kind}：{name}\nWeiAgent 会话：{}\n\n状态：{status}\nID：{}",
                c.title, c.id,
            )
        }
        "/queue" => {
            let queued = super::selectable_queued_inputs(state, channel, None).await?;
            if queued.is_empty() {
                "📥 当前没有排队消息。".into()
            } else {
                let shown = queued.len().min(10);
                let items = queued
                    .iter()
                    .take(shown)
                    .enumerate()
                    .map(|(index, input)| {
                        let attachments = if input.attachments.is_empty() {
                            String::new()
                        } else {
                            format!(" · {} 个附件", input.attachments.len())
                        };
                        format!(
                            "{}. {}{}",
                            index + 1,
                            super::queue_preview(input),
                            attachments
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let more = if queued.len() > shown {
                    format!("\n…还有 {} 条", queued.len() - shown)
                } else {
                    String::new()
                };
                format!(
                    "📥 排队消息 · {} 条\n\n{items}{more}\n\n引导第 N 条 → 「/guide」「/引导」#N\n移除第 N 条 → 「/remove」「/删除」#N",
                    queued.len()
                )
            }
        }
        "/remove" => {
            let index = super::queued_selection(args)
                .ok_or_else(|| AppError::BadRequest("用法：「/remove」「/删除」 #N".into()))?;
            let queued = super::selectable_queued_inputs(state, channel, None).await?;
            let input = queued.get(index - 1).cloned().ok_or_else(|| {
                AppError::BadRequest(format!(
                    "排队列表中没有第 {index} 条消息，请发送「/queue」「/排队」查看当前队列。"
                ))
            })?;
            let preview = super::queue_preview(&input);
            if !state
                .store
                .cancel_channel_input(channel.id, input.key)
                .await?
            {
                return Err(AppError::Conflict(
                    "这条排队消息已经被处理或移除，请发送「/queue」「/排队」查看最新队列。".into(),
                ));
            }
            format!("✅ 已移除排队消息 #{index}：{preview}")
        }
        "/goal" => {
            let goal_mode = if is_goal_off(args) {
                Some(false)
            } else if is_goal_on(args) {
                Some(true)
            } else {
                None
            };
            if let Some(enabled) = goal_mode {
                state
                    .store
                    .set_conversation_goal_mode(channel.conversation_id, enabled)
                    .await?;
                if enabled {
                    "🎯 已开启目标模式\n\n直接发送目标内容，智能体会持续推进直到完成。\n关闭 → 「/goal」off".into()
                } else {
                    "⏹ 已关闭目标模式\n\n当前会话恢复为普通 LOOP 限制。".into()
                }
            } else {
                let conversation = state
                    .store
                    .get_conversation(channel.conversation_id)
                    .await?;
                format!(
                    "🎯 目标模式：{}\n\n开启 → 「/goal」内容 或 「/goal」on\n关闭 → 「/goal」off\n目标模式下单轮最多使用设置中的目标 LOOP 次数。",
                    if conversation.goal_mode {
                        "已开启"
                    } else {
                        "未开启"
                    }
                )
            }
        }
        "/task" => {
            let title = args.trim();
            if title.is_empty() {
                return Err(AppError::BadRequest(
                    "用法：「/task」「/任务」 要做的事情".into(),
                ));
            }
            let task = state
                .store
                .create_task(NewAssistantTask {
                    title: title.to_string(),
                    notes: String::new(),
                    source: if channel.feishu.is_some() {
                        AssistantTaskSource::Api
                    } else {
                        AssistantTaskSource::Wechat
                    },
                    source_conversation_id: Some(channel.conversation_id),
                    source_channel_id: Some(channel.id),
                    executor_agent_id: None,
                    executor_group_id: None,
                    default_instruction: String::new(),
                })
                .await?;
            format!(
                "✅ 已添加待办 #{}\n\n{}\n\n查看 → 「/tasks」\n完成 → 「/done」#{}",
                task.seq, task.title, task.seq
            )
        }
        "/tasks" => tasks_inbox_reply(state, args).await?,
        "/done" | "/reopen" | "/run" => {
            let reference = args.trim().trim_start_matches('#').trim_start_matches('＃');
            if reference.is_empty() {
                return Err(AppError::BadRequest(match command {
                    "/done" => "用法：「/done」「/完成」#任务编号".into(),
                    "/reopen" => "用法：「/reopen」「/重开」#任务编号".into(),
                    _ => "用法：「/run」「/执行」#任务编号".into(),
                }));
            }
            let task = state.store.find_task(reference).await?;
            let todo = task.kind == crate::domain::tasks::TaskKind::Todo;
            match command {
                "/done" | "/reopen" if !todo => "只有待办事项可以勾选完成或重新打开。".into(),
                "/run" if todo => "请先在任务详情中把待办事项转换为手动任务或定时任务。".into(),
                "/done" => {
                    if task.status == AssistantTaskStatus::Done {
                        format!("任务 #{} 已经是完成状态。", task.seq)
                    } else {
                        let done = state
                            .store
                            .set_task_status(task.id, AssistantTaskStatus::Done)
                            .await?;
                        format!("✅ 已完成任务 #{}：{}", done.seq, done.title)
                    }
                }
                "/reopen" => {
                    let reopened = state
                        .store
                        .set_task_status(task.id, AssistantTaskStatus::Open)
                        .await?;
                    format!("🔄 已重新打开任务 #{}：{}", reopened.seq, reopened.title)
                }
                _ => {
                    let run = crate::app::handlers::tasks::run_task_record(
                        state.clone(),
                        task,
                        RunTaskRequest::default(),
                        Some(channel.id),
                        None,
                    )
                    .await?;
                    let notice = if let Some(f) = &channel.feishu {
                        if f.options.notifications {
                            "执行结果将发到此渠道配置的任务通知目标。"
                        } else {
                            "此渠道已关闭任务通知。"
                        }
                    } else {
                        "执行结束后会在这里通知你。"
                    };
                    format!(
                        "🤖 已开始执行任务 #{reference}，定时规则不变。\n\n执行编号：{}\n{notice}",
                        run.id
                    )
                }
            }
        }
        "/stop" => {
            match channel.target {
                ChannelTarget::Agent(_) => {
                    state
                        .run_manager
                        .cancel_conversation_and_wait(channel.conversation_id)
                        .await?
                }
                ChannelTarget::Group(_) => {
                    crate::app::groups::stop(state, channel.conversation_id).await?
                }
            }
            "⏹ 已停止当前会话的任务。".into()
        }
        "/compress" => {
            let _ = conversations::compress_conversation_context(
                State(state.clone()),
                Path(channel.conversation_id),
            )
            .await?;
            "✅ 上下文已压缩\n\n可以在当前会话中继续交流。".into()
        }
        "/skill" | "/mcp" | "/tool" if args.is_empty() => {
            let agent = binding_agent(state, channel.target).await?;
            match command {
                "/skill" => list_skills(state, agent).await?,
                "/mcp" => list_mcp_servers(state, agent).await?,
                _ => list_builtin_tools(state, agent).await?,
            }
        }
        "/shortcuts" => {
            let agent = binding_agent(state, channel.target).await?;
            list_shortcuts(state, agent).await?
        }
        "/plan" | "/skill" | "/mcp" | "/tool" => return Ok(None),
        _ => {
            return Err(AppError::BadRequest(
                "未知斜杠命令。发送「/help」「/帮助」查看；以 // 开头可发送普通文本。".into(),
            ));
        }
    };
    Ok(Some(reply))
}

pub async fn pending_approvals(
    state: &AppState,
    conversation: Uuid,
) -> AppResult<Vec<crate::domain::PendingApproval>> {
    let mut scope = vec![conversation];
    scope.extend(
        state
            .store
            .list_group_dispatches(Some(conversation))
            .await?
            .iter()
            .map(|task| task.child_conversation_id),
    );
    Ok(state.approval_manager.pending_for_conversations(&scope))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn commands_never_consume_mentions() {
        assert_eq!(split_command("@新建 内容"), None);
        assert_eq!(split_command("/new 名字"), Some(("/new", "名字")));
        assert!(split_command("//path").is_none());
    }
    #[test]
    fn core_channel_commands_have_english_and_chinese_aliases() {
        let pairs = [
            ("/help", "/帮助", "/help"),
            ("/approvals", "/待审批", "/approvals"),
            ("/approve", "/批准", "/approve"),
            ("/reject", "/拒绝", "/reject"),
            ("/sessions", "/会话列表", "/sessions"),
            ("/new", "/新建", "/new"),
            ("/switch", "/切换", "/switch"),
            ("/members", "/成员", "/members"),
            ("/status", "/状态", "/status"),
            ("/queue", "/排队", "/queue"),
            ("/guide", "/引导", "/guide"),
            ("/remove", "/删除", "/remove"),
            ("/stop", "/停止", "/stop"),
            ("/compress", "/压缩", "/compress"),
            ("/shortcuts", "/快捷指令", "/shortcuts"),
            ("/plan", "/规划", "/plan"),
            ("/goal", "/目标", "/goal"),
            ("/task", "/任务", "/task"),
            ("/tasks", "/任务列表", "/tasks"),
            ("/done", "/完成", "/done"),
            ("/reopen", "/重开", "/reopen"),
            ("/run", "/执行", "/run"),
        ];
        for (english, chinese, canonical) in pairs {
            assert_eq!(canonical_command(english), Some(canonical), "{english}");
            assert_eq!(
                canonical_command(&english.to_uppercase()),
                Some(canonical),
                "{english}"
            );
            assert_eq!(canonical_command(chinese), Some(canonical), "{chinese}");
        }
        for alias in ["/审批", "/同意", "/会话", "/当前会话", "/compact"] {
            assert!(canonical_command(alias).is_some(), "{alias}");
        }
        assert!(!is_request_command("/task", "内容"));
        assert!(!is_request_command("/tasks", "today"));
        for (english, canonical) in [("/skill", "/skill"), ("/mcp", "/mcp"), ("/tool", "/tool")] {
            assert_eq!(canonical_command(english), Some(canonical), "{english}");
            assert_eq!(
                canonical_command(&english.to_uppercase()),
                Some(canonical),
                "{english}"
            );
        }
        for no_alias in ["/技能", "/MCP服务", "/mcp服务", "/工具"] {
            assert_eq!(canonical_command(no_alias), None, "{no_alias}");
        }
        assert!(!is_request_command("/skill", ""));
        assert!(is_request_command("/skill", "#1 内容"));
        assert!(is_request_command("/mcp", "name 内容"));
        assert!(is_request_command("/tool", "web_search 内容"));
        assert!(is_request_command("/plan", "内容"));
        assert!(is_request_command("/goal", "完成这个项目"));
        assert!(!is_request_command("/goal", ""));
        assert!(!is_request_command("/goal", "off"));
        assert!(!is_request_command("/goal", "开启"));
    }

    #[test]
    fn shortcut_selector_supports_numbers_and_names() {
        assert_eq!(normalize_shortcut_selector("#2"), "2");
        assert_eq!(normalize_shortcut_selector("＃3"), "3");
        assert_eq!(normalize_shortcut_selector(" research "), "research");
        assert_eq!(shortcut_selector_index("2", 3, "/skill").unwrap(), Some(1));
        assert_eq!(
            shortcut_selector_index("research", 3, "/skill").unwrap(),
            None
        );
        assert!(shortcut_selector_index("0", 3, "/skill").is_err());
        assert!(shortcut_selector_index("4", 3, "/skill").is_err());
    }

    #[test]
    fn help_is_a_readable_command_card() {
        let help = command_card(true, None);
        assert!(help.starts_with("╭━"));
        assert!(help.ends_with("╰━━━━━━━━╯"));
        for pair in [
            "「/help」「/帮助」",
            "「/new」「/新建」",
            "「/sessions」「/会话列表」",
            "「/switch」「/切换」",
            "「/queue」「/排队」",
            "「/guide」「/引导」",
            "「/remove」「/删除」",
            "「/plan」「/规划」",
            "「/approvals」「/待审批」",
            "「/approve」「/批准」",
            "「/reject」「/拒绝」",
        ] {
            assert!(help.contains(pair), "{pair}");
        }
        for extension in [
            "扩展（仅英文）",
            "「/skill」",
            "「/mcp」",
            "「/tool」",
            "只发命令 → 查看已开启列表",
        ] {
            assert!(help.contains(extension), "{extension}");
        }
        for no_alias in ["/技能", "/MCP服务", "/工具", "/steer"] {
            assert!(!help.contains(no_alias), "{no_alias}");
        }
    }

    #[test]
    fn guidance_commands_are_bilingual_and_do_not_add_a_steer_alias() {
        assert_eq!(
            guidance_command("/引导 继续检查登录"),
            Some(("/引导", "继续检查登录"))
        );
        assert_eq!(
            guidance_command("/GUIDE inspect the login flow"),
            Some(("/GUIDE", "inspect the login flow"))
        );
        assert!(guidance_command("/steer inspect the login flow").is_none());
        assert!(!command_card(true, None).contains("/steer"));
    }

    #[test]
    fn only_leading_mentions_are_routing() {
        let now = chrono::Utc::now();
        let agent:crate::domain::Agent=serde_json::from_value(serde_json::json!({"id":Uuid::new_v4(),"name":"产品 经理","description":"","model_provider_id":Uuid::new_v4(),"model_id":"m","is_builtin":false,"avatar_icon":"bot","avatar_color":"#000000","created_at":now,"updated_at":now})).unwrap();
        let agent = AgentResponse::from_agent(&agent);
        let (body, ids) = parse_mentions(
            "@产品 经理 @产品 经理 请看 a@b.com",
            std::slice::from_ref(&agent),
        )
        .unwrap();
        assert_eq!(body, "请看 a@b.com");
        assert_eq!(ids, vec![agent.id]);
        assert!(parse_mentions("@陌生人 hi", &[agent]).is_err());
    }
}
