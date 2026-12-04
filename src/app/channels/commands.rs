use crate::{
    app::{AppState, handlers::conversations},
    domain::{
        AgentResponse, ChatShortcutAction, ChatShortcutKind, CreateConversationRequest,
        SendMessageRequest, channels::Channel,
    },
    error::{AppError, AppResult},
};
use axum::extract::{Path, State};
use uuid::Uuid;

pub const HELP: &str = "🧭 WeiAgent 使用指南

直接发消息 → 内置智能体处理
@成员名 内容 → 指定成员，可 @ 多人

💬 会话管理
/new [名称] → 新建并切换
/sessions → 查看会话列表
/switch 会话ID或完整名称 → 切换会话
/status → 当前会话与运行状态
/members → 查看群成员
/stop → 停止当前任务

🛠 任务与工具
/plan 内容 → 先规划再执行
/skill 名称 内容 → 优先使用技能
/mcp 名称 内容 → 优先使用 MCP
/tool web_search 内容 → 优先搜索网页
/shortcuts → 查看可用快捷指令
/compress → 压缩会话上下文

🔐 操作审批
/approvals → 查看待审批操作
/approve ID → 批准本次操作
/reject ID → 拒绝本次操作

💡 小提示
支持中文指令，如 /新建、/成员、/停止。
/help 或 /帮助 → 再次查看指南
以 // 开头 → 发送以 / 开头的普通文本";

pub fn split_command(text: &str) -> Option<(&str, &str)> {
    let text = text.trim();
    if !text.starts_with('/') || text.starts_with("//") {
        return None;
    }
    let split = text.find(char::is_whitespace).unwrap_or(text.len());
    Some((&text[..split], text[split..].trim()))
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
                "未找到被 @ 的群成员，请用 /members 查看成员；成员名后需要空格".into(),
            ));
        };
        if matches.iter().filter(|a| a.name == agent.name).count() > 1
            && !rest.starts_with(&agent.id.to_string())
        {
            return Err(AppError::BadRequest(
                "群中存在同名成员，请使用 /members 中的成员 ID 进行 @".into(),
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

pub async fn request(
    state: &AppState,
    channel: &Channel,
    text: &str,
) -> AppResult<SendMessageRequest> {
    let group = state.store.get_group(channel.group_id).await?;
    let members: Vec<_> = state
        .store
        .list_agents()
        .await?
        .into_iter()
        .filter(|a| group.member_ids.contains(&a.id))
        .collect();
    let (body, mentions) = parse_mentions(
        text.strip_prefix("//")
            .map(|s| format!("/{s}"))
            .as_deref()
            .unwrap_or(text),
        &members,
    )?;
    let mut request: SendMessageRequest =
        serde_json::from_value(serde_json::json!({"content":body,"mention_agent_ids":mentions}))?;
    // Shortcut prefixes produce the same request metadata and preference prompt as ChatComposer.
    if let Some((command, args)) =
        split_command(&request.content.clone()).filter(|_| !text.starts_with("//"))
    {
        if command == "/plan" || command == "/规划" {
            if args.is_empty() {
                return Err(AppError::BadRequest("用法：/plan 消息内容".into()));
            }
            request.content = args.into();
            request.plan_mode = true;
        } else if matches!(command, "/skill" | "/mcp" | "/tool") {
            let (name, content) = args
                .split_once(char::is_whitespace)
                .ok_or_else(|| AppError::BadRequest(format!("用法：{command} 名称 消息内容")))?;
            if content.trim().is_empty() {
                return Err(AppError::BadRequest("请输入消息内容".into()));
            }
            let agent = if mentions.len() == 1 {
                mentions[0]
            } else {
                group.coordinator_agent_id
            };
            let (kind, id, label, prefix) = match command {
                "/skill" => {
                    let settings = state.skill_manager.settings(Some(agent)).await?;
                    let item = settings
                        .effective
                        .into_iter()
                        .find(|s| s.enabled && s.name == name)
                        .ok_or_else(|| {
                            AppError::BadRequest(
                                "未找到已启用的 Skill，请用 /shortcuts 查看".into(),
                            )
                        })?;
                    (
                        ChatShortcutKind::Skill,
                        item.name.clone(),
                        item.name.clone(),
                        format!("请优先帮我使用「{}」技能。", item.name),
                    )
                }
                "/mcp" => {
                    let settings = state.store.read_mcp_agent_settings(agent).await?;
                    let item = settings
                        .effective
                        .into_iter()
                        .find(|s| s.enabled && (s.name == name || s.id.to_string() == name))
                        .ok_or_else(|| {
                            AppError::BadRequest("未找到已启用的 MCP，请用 /shortcuts 查看".into())
                        })?;
                    (
                        ChatShortcutKind::Mcp,
                        item.id.to_string(),
                        item.name.clone(),
                        format!("请优先帮我使用「{}」MCP 服务。", item.name),
                    )
                }
                _ => {
                    let config = state.store.read_agent_tools_config(agent).await?;
                    if name != "web_search" || !config.web_search.enabled {
                        return Err(AppError::BadRequest(
                            "未找到已启用的工具，请用 /shortcuts 查看".into(),
                        ));
                    }
                    (
                        ChatShortcutKind::BuiltinTool,
                        "web_search".into(),
                        "网络搜索".into(),
                        "请优先帮我使用「网络搜索」工具。".into(),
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
    Ok(request)
}

/// Channel-only controls are intercepted before the shared message executor.
/// None means this is an ordinary message (including a shared composer shortcut).
pub async fn control(state: &AppState, channel: &Channel, text: &str) -> AppResult<Option<String>> {
    let Some((command, args)) = split_command(text) else {
        return Ok(None);
    };
    let reply = match command {
        "/help" | "/帮助" => HELP.into(),
        "/approvals" | "/待审批" => {
            let approvals = pending_approvals(state, channel.conversation_id).await?;
            if approvals.is_empty() {
                "✅ 暂无待审批操作\n\n当前会话无需你确认，可以继续发消息。".into()
            } else {
                let items = approvals
                    .iter()
                    .enumerate()
                    .map(|(index, a)| {
                        format!(
                            "【操作 {}】\n{}\n\n批准 → /approve {}\n拒绝 → /reject {}",
                            index + 1,
                            a.command,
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
                        "审批不存在、已过期或不属于当前会话。请用 /approvals 查看。".into(),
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
        "/sessions" | "/会话列表" => {
            let sessions = state
                .store
                .list_group_conversations(channel.group_id)
                .await?;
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
            format!("💬 会话列表 · {count}\n\n{items}\n\n切换 → /switch 会话ID或完整名称")
        }
        "/new" | "/新建" => {
            if args.chars().count() > 80 {
                return Err(AppError::BadRequest("会话名称最多 80 个字符".into()));
            }
            let c = state
                .store
                .create_group_conversation(
                    channel.group_id,
                    CreateConversationRequest {
                        title: Some(if args.is_empty() {
                            "微信新会话".into()
                        } else {
                            args.into()
                        }),
                    },
                )
                .await?;
            let conversation = c.id;
            state
                .store
                .update_channel(channel.id, move |c| {
                    c.conversation_id = conversation;
                    Ok(())
                })
                .await?;
            format!(
                "✅ 已新建并切换\n\n💬 {}\n现在发送消息，即可开始新话题。",
                c.title
            )
        }
        "/switch" | "/切换" => {
            let matches: Vec<_> = state
                .store
                .list_group_conversations(channel.group_id)
                .await?
                .into_iter()
                .filter(|c| c.id.to_string() == args || c.title == args)
                .collect();
            if matches.len() != 1 {
                return Err(AppError::BadRequest(
                    "会话名称不存在或有重名，请用 /sessions 查看并使用完整会话 ID".into(),
                ));
            }
            let id = matches[0].id;
            state
                .store
                .update_channel(channel.id, move |c| {
                    c.conversation_id = id;
                    Ok(())
                })
                .await?;
            format!(
                "✅ 已切换会话\n\n💬 {}\n接下来的消息会发到这个会话。",
                matches[0].title
            )
        }
        "/members" | "/成员" => {
            let group = state.store.get_group(channel.group_id).await?;
            let items = state
                .store
                .list_agents()
                .await?
                .iter()
                .filter(|a| group.member_ids.contains(&a.id))
                .map(|a| format!("• @{}\nID：{}", a.name, a.id))
                .collect::<Vec<_>>()
                .join("\n\n");
            format!(
                "👥 群成员\n\n{items}\n\n指定成员 → @成员名 消息内容\n同名成员可用 @成员ID 区分。"
            )
        }
        "/status" | "/当前会话" => {
            let group = state.store.get_group(channel.group_id).await?;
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
                "📍 当前会话\n\n群聊：{}\n会话：{}\n\n状态：{status}\nID：{}",
                group.name, c.title, c.id,
            )
        }
        "/stop" | "/停止" => {
            crate::app::groups::stop(state, channel.conversation_id).await?;
            "⏹ 已停止当前会话的任务。".into()
        }
        "/compress" | "/compact" | "/压缩" => {
            let _ = conversations::compress_conversation_context(
                State(state.clone()),
                Path(channel.conversation_id),
            )
            .await?;
            "✅ 上下文已压缩\n\n可以在当前会话中继续交流。".into()
        }
        "/shortcuts" | "/快捷指令" => {
            let agent = state
                .store
                .get_group(channel.group_id)
                .await?
                .coordinator_agent_id;
            let skills = state.skill_manager.settings(Some(agent)).await?;
            let mcp = state.store.read_mcp_agent_settings(agent).await?;
            let mut lines = vec!["⚡ 可用快捷指令\n\n【会话与规划】\n/compress → 压缩上下文\n/plan 内容 → 规划任务\n\n【技能】".into()];
            lines.extend(
                skills
                    .effective
                    .iter()
                    .filter(|s| s.enabled)
                    .map(|s| format!("/skill {} 内容", s.name)),
            );
            if !skills.effective.iter().any(|s| s.enabled) {
                lines.push("暂无已启用的技能".into());
            }
            lines.push("\n【MCP 服务】".into());
            lines.extend(
                mcp.effective
                    .iter()
                    .filter(|s| s.enabled)
                    .map(|s| format!("• {}\n/mcp {} 内容", s.name, s.id)),
            );
            if !mcp.effective.iter().any(|s| s.enabled) {
                lines.push("暂无已启用的 MCP 服务".into());
            }
            if state
                .store
                .read_agent_tools_config(agent)
                .await?
                .web_search
                .enabled
            {
                lines.push("\n【网页搜索】\n/tool web_search 内容".into())
            }
            lines.join("\n")
        }
        "/plan" | "/规划" | "/skill" | "/mcp" | "/tool" => return Ok(None),
        _ => {
            return Err(AppError::BadRequest(
                "未知斜杠命令。发送 /help 查看；以 // 开头可发送普通文本。".into(),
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
