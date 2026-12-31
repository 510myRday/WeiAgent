//! Allow-listed operations for the two model tools. No raw MCP method or payload is accepted.
use super::*;
use crate::domain::coding_agent::CodingDelegation;

pub(super) fn needs_confirmation(args: &Value) -> bool {
    matches!(
        args["action"].as_str(),
        Some("fork" | "archive" | "cancel" | "steer" | "queue")
    ) || args["runtime_mode"] == "full-access"
        || args["attachments"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
}

pub(super) async fn confirm(args: Value, ctx: &ToolExecutionContext, config: bool) -> ToolResult {
    let deletion = if config && args["action"] == "project_delete" {
        match ProjectDeletion::prepare(&args, ctx).await {
            Ok(target) => Some(target),
            Err(err) => {
                return ToolResult::Error {
                    message: err.to_string(),
                };
            }
        }
    } else {
        None
    };
    let english = ctx
        .store
        .read_settings()
        .await
        .is_ok_and(|s| s.language == "en");
    let (zh, en) = match args["action"].as_str() {
        Some("update") => (
            "修改当前智能体的编程默认设置",
            "Change this agent's coding defaults",
        ),
        Some("project_create") => ("注册 T3 项目", "Register T3 project"),
        Some("project_delete") if args["force"] == true => (
            "移除 T3 项目并永久删除其全部线程，保留磁盘文件",
            "Remove the T3 project and permanently delete all its threads. Files stay on disk.",
        ),
        Some("project_delete") => (
            "移除 T3 空项目，保留磁盘文件",
            "Remove the empty T3 project. Files stay on disk.",
        ),
        Some("fork") => ("复制线程上下文到新线程", "Fork T3 thread"),
        Some("archive") => ("归档 T3 线程", "Archive T3 thread"),
        Some("cancel") => ("取消编程任务", "Cancel coding task"),
        Some("steer") => ("向运行中的任务追加指令", "Steer running task"),
        Some("queue") => ("向线程追加排队任务", "Queue follow-up task"),
        _ => (
            "确认编程委派及附件或权限",
            "Confirm coding task, attachments or permissions",
        ),
    };
    let label = if english { en } else { zh };
    let details = match &deletion {
        Some(target) => json!({"project": target.project, "force": target.force}),
        None => args.clone(),
    };
    super::super::run_with_approval(
        ctx,
        Uuid::new_v4().to_string(),
        format!("{label} · {details}"),
        None,
        CODING_AGENT_RUNTIME,
        if config {
            "coding_settings"
        } else {
            "coding_task"
        },
        Some(label.into()),
        false,
        "Confirm this T3 action in WeiAgent",
        "T3 action rejected",
        "",
        None,
        async |_| {
            let result = if let Some(target) = deletion {
                target.execute(ctx).await
            } else if config {
                execute_config_inner(args, ctx).await
            } else {
                execute_inner(args, ctx).await
            };
            result.unwrap_or_else(|err| ToolResult::Error {
                message: err.to_string(),
            })
        },
    )
    .await
}

struct ProjectDeletion {
    server_id: Uuid,
    project: CodingAgentProject,
    force: bool,
}

impl ProjectDeletion {
    async fn prepare(args: &Value, ctx: &ToolExecutionContext) -> AppResult<Self> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct DeleteArgs {
            action: String,
            project: Option<String>,
            workspace_root: Option<String>,
            #[serde(default)]
            force: bool,
        }
        let request: DeleteArgs = serde_json::from_value(args.clone())?;
        if request.action != "project_delete"
            || request.project.is_some() == request.workspace_root.is_some()
        {
            return Err(invalid(
                "Specify exactly one project id or workspace_root for project_delete",
            ));
        }
        let path_only = request.workspace_root.is_some();
        let selector = text(
            request.project.or(request.workspace_root).as_deref(),
            "project",
            4096,
        )?;
        let (_, server_id) = connection(ctx).await?;
        let caps = load_capabilities(&ctx.mcp_manager, server_id).await?;
        let mut matches = caps.projects.into_iter().filter(|p| {
            (!path_only && p.id == selector) || p.workspace_root.as_deref() == Some(&selector)
        });
        let project = matches.next().ok_or_else(|| {
            invalid("T3 project not found. Use projects to check its id and workspace root.")
        })?;
        if matches.next().is_some() {
            return Err(invalid(
                "Ambiguous T3 project path. Specify a unique project id.",
            ));
        }
        Ok(Self {
            server_id,
            project,
            force: request.force,
        })
    }

    async fn execute(self, ctx: &ToolExecutionContext) -> AppResult<ToolResult> {
        // Never re-resolve a path to a different project after the user approves.
        let (_, server_id) = connection(ctx).await?;
        if server_id != self.server_id
            || !load_capabilities(&ctx.mcp_manager, server_id)
                .await?
                .projects
                .contains(&self.project)
        {
            return Err(invalid(
                "The T3 connection or project changed. Check projects and confirm again.",
            ));
        }
        if ctx
            .store
            .delegations(None, true)
            .await?
            .iter()
            .any(|job| job.server_id == server_id && job.project.id == self.project.id)
        {
            return Err(invalid(
                "This T3 project still has pending delegations. Finish or cancel them before removal.",
            ));
        }
        let response = call_tool(
            ctx,
            server_id,
            "t3_project_delete",
            json!({
                "projectId": self.project.id, "force": self.force
            }),
        )
        .await?;
        ctx.store
            .clear_removed_coding_project(server_id, &self.project.id)
            .await
            .map_err(|err| {
                AppError::Database(format!(
                    "T3 project removed, but local project settings could not be cleared: {err}"
                ))
            })?;
        Ok(done(
            "project_delete",
            json!({"project": self.project, "result": response}),
        ))
    }
}

fn invalid(msg: &str) -> AppError {
    AppError::BadRequest(msg.into())
}

async fn connection(ctx: &ToolExecutionContext) -> AppResult<(CodingAgentToolConfig, Uuid)> {
    let config = ctx
        .store
        .read_agent_tools_config(ctx.agent_id)
        .await?
        .coding_agent;
    let id = config
        .mcp_server_id
        .filter(|_| config.enabled)
        .ok_or_else(|| invalid("T3 Code is disabled or not configured"))?;
    let server = ctx.mcp_manager.find_server(id).await?;
    if !server.enabled || !is_t3_provider(&server) {
        return Err(invalid("T3 connection unavailable"));
    }
    Ok((config, id))
}

pub(super) async fn job(ctx: &ToolExecutionContext, id: Uuid) -> AppResult<CodingDelegation> {
    let (_, server) = connection(ctx).await?;
    let job = ctx.store.delegation(ctx.conversation_id, id).await?;
    if job.agent_id != ctx.agent_id || job.server_id != server {
        return Err(AppError::NotFound);
    }
    Ok(job)
}

fn done(action: &str, data: Value) -> ToolResult {
    let value = json!({"action":action,"data":data});
    ToolResult::Completed {
        stdout: value.to_string(),
        stderr: String::new(),
        exit_code: 0,
        duration_ms: 0,
        runtime: Some(CODING_AGENT_RUNTIME.into()),
        cwd: None,
        output_cursor: 0,
        structured_content: Some(value),
        is_error: false,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Resource {
    action: String,
    project: Option<String>,
    provider: Option<String>,
    query: Option<String>,
    title: Option<String>,
    workspace_root: Option<String>,
    create_if_missing: Option<bool>,
    thread: Option<String>,
    limit: Option<u32>,
    cursor: Option<u64>,
}

fn text(raw: Option<&str>, name: &str, max: usize) -> AppResult<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty() && s.chars().count() <= max)
        .map(str::to_owned)
        .ok_or_else(|| invalid(&format!("{name} must contain 1 to {max} characters")))
}
fn page(limit: Option<u32>, cursor: Option<u64>) -> AppResult<Value> {
    let limit = limit.unwrap_or(20);
    if !(1..=50).contains(&limit) {
        return Err(invalid("limit must be 1 to 50"));
    }
    let mut args = json!({"limit":limit});
    if let Some(cursor) = cursor {
        args["cursor"] = json!(cursor);
    }
    Ok(args)
}

pub(super) async fn resource(args: Value, ctx: &ToolExecutionContext) -> AppResult<ToolResult> {
    let a: Resource = serde_json::from_value(args)?;
    let (cfg, id) = connection(ctx).await?;
    let q = a.query.as_deref().map(str::trim).filter(|v| !v.is_empty());
    if q.is_some_and(|v| v.chars().count() > 200) {
        return Err(invalid("query too long"));
    }
    let data = match a.action.as_str() {
        "environment" => call_tool(ctx, id, "t3_environment_read", json!({})).await?,
        "project_create" => {
            let title = text(a.title.as_deref(), "title", 200)?;
            let root = text(a.workspace_root.as_deref(), "workspace_root", 4096)?;
            if !std::path::Path::new(&root).is_absolute() {
                return Err(invalid("workspace_root must be absolute"));
            }
            let params = json!({
                "title": title, "workspaceRoot": root,
                "createWorkspaceRootIfMissing": a.create_if_missing.unwrap_or(false)
            });
            call_tool(ctx, id, "t3_project_create", params).await?
        }
        "projects" | "providers" | "models" | "project_read" | "worktrees" => {
            let caps = if a.action == "models" && q.is_none() {
                let server = ctx.mcp_manager.find_server(id).await?;
                catalog::load(&ctx.mcp_manager, &server, cfg.model.as_deref()).await?
            } else {
                discover(&ctx.mcp_manager, id, q.filter(|_| a.action == "models")).await?
            };
            match a.action.as_str() {
                "projects" => json!({"projects":caps.projects}),
                "providers" => {
                    json!({"providers":caps.providers,"inherited_provider_instance_id":caps.inherited_provider_instance_id})
                }
                "models" => {
                    let provider = a
                        .provider
                        .as_deref()
                        .or(cfg.provider_instance_id.as_deref())
                        .or(caps.inherited_provider_instance_id.as_deref());
                    let providers = if let Some(key) = provider {
                        vec![find_provider(&caps.providers, key)?]
                    } else {
                        caps.providers.iter().collect()
                    };
                    let needle = q.unwrap_or_default().to_lowercase();
                    let matches: Vec<_> = providers
                        .into_iter()
                        .map(|provider| {
                            let models: Vec<_> = provider
                                .models
                                .iter()
                                .filter(|model| {
                                    model.id.to_lowercase().contains(&needle)
                                        || model.label.as_deref().is_some_and(|label| {
                                            label.to_lowercase().contains(&needle)
                                        })
                                })
                                .collect();
                            json!({
                                "provider": provider.provider_instance_id,
                                "models": models,
                                "constraints": provider.constraints,
                                "runtime_modes": provider.runtime_modes,
                                "omitted_from_default": provider.omitted_models
                            })
                        })
                        .collect();
                    json!({"providers":matches})
                }
                _ => {
                    let project = resolve_project(a.project.as_deref(), &cfg, &caps.projects)?;
                    if a.action == "project_read" {
                        call_tool(ctx, id, "t3_project_read", json!({"projectId":project.id}))
                            .await?
                    } else {
                        let thread = target(ctx, id, &project.id, a.thread.as_deref()).await?;
                        inspect(ctx, id, &project.id, &thread, json!({"limit":1})).await?;
                        let mut args = page(a.limit, a.cursor)?;
                        args["threadId"] = json!(thread);
                        if let Some(q) = q {
                            args["query"] = json!(q);
                        }
                        call_tool(ctx, id, "t3_worktree_list", args).await?
                    }
                }
            }
        }
        _ => return Err(invalid("Unsupported T3 configuration action")),
    };
    Ok(done(&a.action, data))
}

async fn target(
    ctx: &ToolExecutionContext,
    id: Uuid,
    project: &str,
    thread: Option<&str>,
) -> AppResult<String> {
    if let Some(t) = thread {
        let exact = text(Some(t), "thread", 512)?;
        if matches!(exact.as_str(), "new" | "continue") {
            return Err(invalid("Use an exact T3 thread id"));
        }
        return Ok(exact);
    }
    ctx.store
        .read_coding_agent_thread(ctx.conversation_id, id, project)
        .await?
        .map(|b| b.thread_id)
        .ok_or_else(|| invalid("No bound thread. Specify an exact thread id."))
}
async fn inspect(
    ctx: &ToolExecutionContext,
    id: Uuid,
    project: &str,
    thread: &str,
    mut args: Value,
) -> AppResult<Value> {
    args["threadId"] = json!(thread);
    let read = call_tool(ctx, id, "t3_thread_read", args).await?;
    validate_thread_project_response(project, thread, &read)?;
    if read["thread"]["projectId"] != project {
        return Err(invalid("Cannot verify T3 project"));
    }
    Ok(read)
}

pub(super) fn is_thread_action(args: &Value) -> bool {
    matches!(
        args["action"].as_str(),
        Some("list" | "search" | "read" | "status" | "steer" | "fork" | "archive")
    )
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ThreadAction {
    action: String,
    project: Option<String>,
    thread: Option<String>,
    delegation_id: Option<Uuid>,
    query: Option<String>,
    limit: Option<u32>,
    cursor: Option<u64>,
    view: Option<String>,
    item_id: Option<String>,
    text_offset: Option<u64>,
    task: Option<String>,
    title: Option<String>,
}
pub(super) async fn thread_action(
    args: Value,
    ctx: &ToolExecutionContext,
) -> AppResult<ToolResult> {
    let mut a: ThreadAction = serde_json::from_value(args)?;
    let mut expected_run = None;
    let (cfg, id) = connection(ctx).await?;
    if let Some(job_id) = a.delegation_id {
        if !matches!(a.action.as_str(), "read" | "status" | "steer")
            || a.thread.is_some()
            || a.project.is_some()
        {
            return Err(invalid("Use delegation_id alone for read, status or steer"));
        }
        let j = job(ctx, job_id).await?;
        if a.action == "status" {
            return Ok(done(
                "status",
                json!({"delegation_id":j.id,"status":j.status,"progress":j.progress,"result":j.result,"error":j.error,"thread_id":j.thread_id,"run_id":j.run_id,"link":j.link}),
            ));
        }
        if a.action == "steer" && (j.terminal() || j.run_id.is_none()) {
            return Err(invalid("Task is not running"));
        }
        expected_run = j.run_id;
        a.thread = Some(j.thread_id.ok_or_else(|| invalid("Task has not started"))?);
        a.project = Some(j.project.id);
    }
    let caps = load_capabilities(&ctx.mcp_manager, id).await?;
    let project = resolve_project(a.project.as_deref(), &cfg, &caps.projects)?;
    let mut params = page(a.limit, a.cursor)?;
    if matches!(a.action.as_str(), "list" | "search") {
        params["projectId"] = json!(project.id);
        let method = if a.action == "search" {
            if a.cursor.is_some() {
                return Err(invalid("Thread search has no cursor"));
            }
            params["query"] = json!(text(a.query.as_deref(), "query", 512)?);
            "t3_thread_search"
        } else {
            "t3_thread_list"
        };
        return Ok(done(&a.action, call_tool(ctx, id, method, params).await?));
    }
    if matches!(a.action.as_str(), "fork" | "archive" | "steer") && a.thread.is_none() {
        return Err(invalid("Specify an exact thread id for thread changes"));
    }
    let thread = target(ctx, id, &project.id, a.thread.as_deref()).await?;
    if a.action == "read" {
        let view = a.view.as_deref().unwrap_or("messages");
        if !matches!(view, "messages" | "activity") {
            return Err(invalid("Invalid view"));
        }
        params["view"] = json!(view);
        params["maxCharsPerItem"] = json!(4000);
        if let Some(pos) = params.as_object_mut().and_then(|p| p.remove("cursor")) {
            params["beforePosition"] = pos;
        }
        if let Some(item) = a.item_id {
            params["itemId"] = json!(item);
            params["textOffset"] = json!(a.text_offset.unwrap_or(0));
        } else if a.text_offset.is_some() {
            return Err(invalid("text_offset needs item_id"));
        }
        return Ok(done(
            "read",
            inspect(ctx, id, &project.id, &thread, params).await?,
        ));
    }
    let read = inspect(
        ctx,
        id,
        &project.id,
        &thread,
        json!({"limit":1,"runLimit":1}),
    )
    .await?;
    let t = &read["thread"];
    if a.action == "status" {
        return Ok(done("status", read));
    }
    if t["readOnly"] == true || (t["runtimeMode"] == "full-access" && !cfg.allow_full_access) {
        return Err(invalid(
            "Thread is read-only or exceeds current permissions",
        ));
    }
    let active = t["activeRunId"].is_string();
    let result = match a.action.as_str() {
        "steer" => {
            if !active
                || ctx.coding_message_id.is_none()
                || t["pendingRequestCount"].as_u64().unwrap_or(0) > 0
            {
                return Err(invalid(
                    "Steer requires an active delegated task with no pending requests",
                ));
            }
            if let Some(run_id) = expected_run
                && t["activeRunId"] != run_id
            {
                return Err(invalid("Active run changed"));
            }
            let task = text(a.task.as_deref(), "task", MAX_TASK_CHARS)?;
            call_tool(ctx,id,"t3_thread_send",json!({"threadId":thread,"message":task,"mode":"steer","clientRequestId":ctx.coding_message_id})).await?
        }
        "fork" => {
            let mut args = json!({"threadId":thread,"action":"fork"});
            if let Some(title) = a.title {
                args["title"] = json!(text(Some(&title), "title", 200)?);
            }
            call_tool(ctx, id, "t3_thread_transfer", args).await?
        }
        "archive" => {
            if active || t["pendingRequestCount"].as_u64().unwrap_or(0) > 0 {
                return Err(invalid("Cannot archive a busy thread"));
            }
            call_tool(
                ctx,
                id,
                "t3_thread_organize",
                json!({"threadId":thread,"action":"archive"}),
            )
            .await?
        }
        _ => return Err(invalid("Unsupported T3 action")),
    };
    Ok(done(&a.action, result))
}
