use std::net::IpAddr;

use axum::{
    Json,
    extract::{Path, Query, State},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    app::AppState,
    domain::{
        CodingAgentCapabilities, CodingAgentLogTail, CodingAgentRuntimeStatus, CodingAgentThread,
        McpAuthState, McpServer, McpServerDraft, McpTransport,
    },
    error::{AppError, AppResult},
    tools::registry::coding_agent::{
        T3_PROVIDER, call_t3_tool, catalog, interrupt_status, is_t3_provider, resolve_defaults,
    },
};

const DEFAULT_T3_MCP_URL: &str = "http://127.0.0.1:3773/mcp";
const T3_MCP_TIMEOUT_MS: u64 = 90_000;

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectCodingAgentRequest {
    /// Optional loopback MCP endpoint. Defaults to T3 Code's local endpoint.
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub mcp_server_id: Option<Uuid>,
}

#[derive(Debug, Default, Deserialize)]
pub struct CodingAgentConnectionQuery {
    pub mcp_server_id: Option<Uuid>,
}

#[derive(Debug, Serialize)]
pub struct CodingAgentConnection {
    pub server: McpServer,
    pub auth: McpAuthState,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodingAgentCapabilitiesQuery {
    #[serde(alias = "search")]
    pub model: Option<String>,
    pub mcp_server_id: Uuid,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodingAgentLogsQuery {
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateCodingAgentProjectRequest {
    pub mcp_server_id: Uuid,
    pub title: String,
    pub workspace_root: String,
    #[serde(default)]
    pub create_workspace_root_if_missing: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodingAgentThreadsQuery {
    pub mcp_server_id: Uuid,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodingAgentThreadActionQuery {
    pub mcp_server_id: Uuid,
}

#[derive(Debug, Serialize)]
pub struct CodingAgentThreadInterruptResponse {
    pub thread_id: String,
    pub status: String,
}

/// Connect WeiAgent to a local T3 Code orchestrator without exposing the raw
/// T3 MCP tools to the model. Reconnecting an existing T3 integration updates
/// its endpoint in place. Configured secrets are retained only for the same
/// origin, and cached authorization is reset when the endpoint changes.
pub async fn connect_coding_agent(
    State(state): State<AppState>,
    Json(request): Json<ConnectCodingAgentRequest>,
) -> AppResult<Json<CodingAgentConnection>> {
    static CONNECT_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = CONNECT_LOCK.lock().await;
    let servers = state.store.list_mcp_servers().await?;
    let existing = select_t3_connection(&servers, request.mcp_server_id)?.cloned();
    let old_url = existing
        .as_ref()
        .and_then(|server| transport_url(&server.transport));
    let url = normalize_t3_mcp_url(request.url.as_deref().or(old_url))?;

    if let Some(server) = existing.as_ref()
        && old_url.is_some_and(|old| old != url)
    {
        // OAuth discovery and tokens are keyed by server ID, so changing the
        // endpoint must also discard the old endpoint's cached authorization.
        state.mcp_manager.clear_auth(server.id).await?;
    }
    let transport = t3_transport(existing.as_ref(), url);
    let mut tags = existing
        .as_ref()
        .map(|server| server.tags.clone())
        .unwrap_or_default();
    for tag in ["coding-agent", "local"] {
        if !tags.iter().any(|existing| existing == tag) {
            tags.push(tag.to_string());
        }
    }
    let draft = McpServerDraft {
        id: existing.as_ref().map(|server| server.id),
        name: existing
            .as_ref()
            .map(|server| server.name.clone())
            .unwrap_or_else(|| "T3 Code".to_string()),
        description: "Local T3 Code orchestrator for delegated coding-agent tasks".to_string(),
        enabled: true,
        supports_parallel_tool_calls: false,
        expose_tools_to_model: false,
        provider: Some(T3_PROVIDER.to_string()),
        provider_url: existing
            .as_ref()
            .and_then(|server| server.provider_url.clone()),
        logo_url: existing.as_ref().and_then(|server| server.logo_url.clone()),
        tags,
        transport,
    };
    let saved = state.store.update_mcp_server(draft).await?;
    state.mcp_manager.stop_server(saved.id).await;
    // The connection is persisted even when T3 is not running. Returning the
    // refreshed status lets the settings UI explain how to start or authorize T3.
    let _ = state.mcp_manager.refresh_server(saved.id).await;
    let server = state.mcp_manager.find_server(saved.id).await?.redacted();
    let auth = state.mcp_manager.auth_state(saved.id).await?;
    Ok(Json(CodingAgentConnection { server, auth }))
}

/// Return the built-in T3 MCP connection without listing it in the generic
/// MCP catalog. The coding-agent settings page uses this endpoint instead.
pub async fn read_coding_agent_connection(
    State(state): State<AppState>,
    Query(query): Query<CodingAgentConnectionQuery>,
) -> AppResult<Json<Option<CodingAgentConnection>>> {
    let servers = state.store.list_mcp_servers().await?;
    let Some(existing) = select_t3_connection(&servers, query.mcp_server_id)? else {
        return Ok(Json(None));
    };
    let server = state.mcp_manager.find_server(existing.id).await?.redacted();
    let auth = state.mcp_manager.auth_state(server.id).await?;
    Ok(Json(Some(CodingAgentConnection { server, auth })))
}

#[derive(Deserialize)]
pub struct ReadinessQuery {
    agent_id: Option<Uuid>,
}
pub async fn coding_readiness(
    State(state): State<AppState>,
    Query(q): Query<ReadinessQuery>,
) -> AppResult<Json<serde_json::Value>> {
    use serde_json::json;
    let config = match q.agent_id {
        Some(id) => state.store.read_agent_tools_config(id).await?,
        None => state.store.read_tool_defaults().await?,
    }
    .coding_agent;
    let Some(server) = config.mcp_server_id else {
        return Ok(Json(json!({"ready":false,"next":"connect"})));
    };
    let server = match require_t3_server(&state, server).await {
        Ok(server) => server,
        Err(error) => {
            return Ok(Json(
                json!({"ready":false,"next":"connect","error":error.to_string()}),
            ));
        }
    };
    let caps = match catalog::load(&state.mcp_manager, &server, config.model.as_deref()).await {
        Ok(caps) => caps,
        Err(error) => {
            return Ok(Json(
                json!({"ready":false,"next":"refresh","error":error.to_string()}),
            ));
        }
    };
    let result = resolve_defaults(&config, &caps);
    let next = if caps.projects.is_empty() {
        "project"
    } else if !caps
        .providers
        .iter()
        .any(|p| p.constraints.is_empty() && !p.models.is_empty())
    {
        "provider"
    } else if result.is_err() {
        "selection"
    } else if !config.enabled {
        "enable"
    } else {
        "ready"
    };
    Ok(Json(
        json!({"ready":next=="ready","next":next,"error":result.as_ref().err().map(ToString::to_string),"resolved":result.ok(),"capabilities":caps}),
    ))
}

pub async fn read_coding_agent_capabilities(
    State(state): State<AppState>,
    Query(query): Query<CodingAgentCapabilitiesQuery>,
) -> AppResult<Json<CodingAgentCapabilities>> {
    let server = state.mcp_manager.find_server(query.mcp_server_id).await?;
    if !is_t3_provider(&server) {
        return Err(AppError::BadRequest(
            "the selected MCP server is not a T3 Code integration".to_string(),
        ));
    }
    if !server.enabled {
        return Err(AppError::BadRequest(
            "the T3 Code MCP connection is disabled".to_string(),
        ));
    }
    Ok(Json(
        catalog::load(&state.mcp_manager, &server, query.model.as_deref()).await?,
    ))
}

#[derive(Deserialize)]
pub struct RuntimeQuery {
    #[serde(default)]
    include_pairing: bool,
}

pub async fn read_coding_agent_runtime(
    State(state): State<AppState>,
    Query(query): Query<RuntimeQuery>,
) -> AppResult<impl axum::response::IntoResponse> {
    let status = state.coding_agent_runtime.status().await?;
    let mut response = serde_json::to_value(&status)?;
    if query.include_pairing {
        response["t3_code"]["pairing_url"] = serde_json::json!(status.t3_code.pairing_url);
        response["t3_code"]["pairing_token"] = serde_json::json!(status.t3_code.pairing_token);
    }
    Ok((
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Json(response),
    ))
}

pub async fn refresh_coding_agent_runtime(
    State(state): State<AppState>,
) -> AppResult<Json<CodingAgentRuntimeStatus>> {
    Ok(Json(state.coding_agent_runtime.refresh().await?))
}

pub async fn install_coding_agent_runtime(
    State(state): State<AppState>,
) -> AppResult<Json<CodingAgentRuntimeStatus>> {
    Ok(Json(state.coding_agent_runtime.install().await?))
}

pub async fn update_coding_agent_runtime(
    State(state): State<AppState>,
) -> AppResult<Json<CodingAgentRuntimeStatus>> {
    Ok(Json(state.coding_agent_runtime.update().await?))
}

pub async fn start_coding_agent_runtime(
    State(state): State<AppState>,
) -> AppResult<Json<CodingAgentRuntimeStatus>> {
    Ok(Json(state.coding_agent_runtime.start().await?))
}

pub async fn stop_coding_agent_runtime(
    State(state): State<AppState>,
) -> AppResult<Json<CodingAgentRuntimeStatus>> {
    Ok(Json(state.coding_agent_runtime.stop().await?))
}

pub async fn install_coding_agent_provider(
    State(state): State<AppState>,
    Path(driver): Path<String>,
) -> AppResult<Json<CodingAgentRuntimeStatus>> {
    Ok(Json(
        state.coding_agent_runtime.install_provider(&driver).await?,
    ))
}

pub async fn login_coding_agent_provider(
    State(state): State<AppState>,
    Path(driver): Path<String>,
) -> AppResult<Json<CodingAgentRuntimeStatus>> {
    Ok(Json(
        state.coding_agent_runtime.login_provider(&driver).await?,
    ))
}

pub async fn logout_coding_agent_provider(
    State(state): State<AppState>,
    Path(driver): Path<String>,
) -> AppResult<Json<CodingAgentRuntimeStatus>> {
    Ok(Json(
        state.coding_agent_runtime.logout_provider(&driver).await?,
    ))
}

pub async fn read_coding_agent_logs(
    State(state): State<AppState>,
    Query(query): Query<CodingAgentLogsQuery>,
) -> AppResult<Json<CodingAgentLogTail>> {
    Ok(Json(
        state
            .coding_agent_runtime
            .logs(query.limit.unwrap_or(200))
            .await?,
    ))
}

pub async fn create_coding_agent_project(
    State(state): State<AppState>,
    Json(request): Json<CreateCodingAgentProjectRequest>,
) -> AppResult<Json<CodingAgentCapabilities>> {
    let server = require_t3_server(&state, request.mcp_server_id).await?;
    let title = request.title.trim();
    if title.is_empty() || title.chars().count() > 200 {
        return Err(AppError::BadRequest(
            "project title must contain 1 to 200 characters".to_string(),
        ));
    }
    let workspace_root = request.workspace_root.trim();
    if workspace_root.is_empty() || !std::path::Path::new(workspace_root).is_absolute() {
        return Err(AppError::BadRequest(
            "project workspace root must be an absolute path".to_string(),
        ));
    }
    let created = call_t3_tool(
        state.mcp_manager.as_ref(),
        server.id,
        "t3_project_create",
        serde_json::json!({
            "title": title,
            "workspaceRoot": workspace_root,
            "createWorkspaceRootIfMissing": request.create_workspace_root_if_missing
        }),
    )
    .await
    .map_err(|error| AppError::Process(format!("failed to create T3 project: {error}")))?;
    let mut caps = catalog::load(&state.mcp_manager, &server, None).await?;
    // Identify the result by the returned id even if T3 normalizes its path.
    if let Some(project) = caps.projects.iter_mut().find(|p| p.id == created["id"]) {
        project.workspace_root = Some(workspace_root.to_owned());
    }
    Ok(Json(caps))
}

pub async fn list_coding_agent_threads(
    State(state): State<AppState>,
    Query(query): Query<CodingAgentThreadsQuery>,
) -> AppResult<Json<Vec<CodingAgentThread>>> {
    let server = require_t3_server(&state, query.mcp_server_id).await?;
    let mut arguments = serde_json::json!({
        "limit": query.limit.unwrap_or(20).clamp(1, 100),
        "includeSubagents": false
    });
    match query
        .project_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(project_id) => {
            if project_id.chars().count() > 512 {
                return Err(AppError::BadRequest("project_id is too long".to_string()));
            }
            arguments["projectId"] = serde_json::Value::String(project_id.to_string());
        }
        None => arguments["allProjects"] = serde_json::Value::Bool(true),
    }
    let response = call_t3_tool(
        state.mcp_manager.as_ref(),
        server.id,
        "t3_thread_list",
        arguments,
    )
    .await
    .map_err(|error| AppError::Process(format!("failed to list T3 threads: {error}")))?;
    let items = response
        .get("threads")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| AppError::Process("T3 thread list did not contain threads".to_string()))?;
    Ok(Json(
        items
            .iter()
            .filter_map(|item| {
                Some(CodingAgentThread {
                    id: item.get("threadId")?.as_str()?.to_string(),
                    project_id: item
                        .get("projectId")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    title: item
                        .get("title")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("Untitled thread")
                        .to_string(),
                    status: item
                        .get("status")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("unknown")
                        .to_string(),
                    provider_instance_id: item
                        .get("providerInstanceId")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string),
                    model: item
                        .get("model")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string),
                    runtime_mode: item
                        .get("runtimeMode")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string),
                    link: item["link"].as_str().and_then(|raw| {
                        crate::app::delegations::thread_link(
                            &server,
                            raw,
                            item["threadId"].as_str()?,
                        )
                    }),
                    updated_at: item
                        .get("updatedAt")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string),
                })
            })
            .collect(),
    ))
}

pub async fn interrupt_coding_agent_thread(
    State(state): State<AppState>,
    Path(thread_id): Path<String>,
    Query(query): Query<CodingAgentThreadActionQuery>,
) -> AppResult<Json<CodingAgentThreadInterruptResponse>> {
    let server = require_t3_server(&state, query.mcp_server_id).await?;
    let thread_id = thread_id.trim();
    if thread_id.is_empty() || thread_id.chars().count() > 512 {
        return Err(AppError::BadRequest(
            "thread_id must contain 1 to 512 characters".to_string(),
        ));
    }
    let response = call_t3_tool(
        state.mcp_manager.as_ref(),
        server.id,
        "t3_thread_interrupt",
        serde_json::json!({
            "threadId": thread_id,
            "stop": true,
            "reason": "Stopped from WeiAgent"
        }),
    )
    .await
    .map_err(|error| AppError::Process(format!("failed to stop T3 thread: {error}")))?;
    Ok(Json(CodingAgentThreadInterruptResponse {
        thread_id: thread_id.to_string(),
        status: interrupt_status(&response)?.to_string(),
    }))
}

async fn require_t3_server(state: &AppState, server_id: Uuid) -> AppResult<McpServer> {
    let server = state.mcp_manager.find_server(server_id).await?;
    if !is_t3_provider(&server) {
        return Err(AppError::BadRequest(
            "the selected MCP server is not a T3 Code integration".to_string(),
        ));
    }
    if !server.enabled {
        return Err(AppError::BadRequest(
            "the T3 Code MCP connection is disabled".to_string(),
        ));
    }
    Ok(server)
}

fn select_t3_connection(servers: &[McpServer], id: Option<Uuid>) -> AppResult<Option<&McpServer>> {
    if let Some(id) = id {
        return servers
            .iter()
            .find(|server| server.id == id && is_t3_provider(server))
            .map(Some)
            .ok_or(AppError::NotFound);
    }
    let mut matches = servers.iter().filter(|server| is_t3_provider(server));
    let first = matches.next();
    if matches.next().is_some() {
        return Err(AppError::BadRequest(
            "multiple T3 Code connections exist; select mcp_server_id".to_string(),
        ));
    }
    Ok(first)
}

fn transport_url(transport: &McpTransport) -> Option<&str> {
    match transport {
        McpTransport::StreamableHttp { url, .. } | McpTransport::Sse { url, .. } => Some(url),
        _ => None,
    }
}

fn normalize_t3_mcp_url(raw: Option<&str>) -> AppResult<String> {
    let raw = raw
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(DEFAULT_T3_MCP_URL);
    let mut parsed = reqwest::Url::parse(raw)
        .map_err(|error| AppError::BadRequest(format!("invalid T3 Code MCP URL: {error}")))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(AppError::BadRequest(
            "T3 Code MCP URL must use http or https".to_string(),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(AppError::BadRequest(
            "T3 Code MCP URL must not contain credentials".to_string(),
        ));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(AppError::BadRequest(
            "T3 Code MCP URL must not contain a query string or fragment".to_string(),
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| AppError::BadRequest("T3 Code MCP URL is missing a host".to_string()))?;
    let normalized_host = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.');
    let is_loopback = normalized_host.eq_ignore_ascii_case("localhost")
        || normalized_host
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback());
    if !is_loopback {
        return Err(AppError::BadRequest(
            "only a loopback T3 Code MCP URL is allowed; run T3 Code on this computer".to_string(),
        ));
    }
    if parsed.path().is_empty() || parsed.path() == "/" {
        parsed.set_path("/mcp");
    }
    Ok(parsed.to_string())
}

fn t3_transport(existing: Option<&McpServer>, url: String) -> McpTransport {
    let same_origin = existing
        .and_then(|server| transport_url(&server.transport))
        .and_then(|old| reqwest::Url::parse(old).ok())
        .zip(reqwest::Url::parse(&url).ok())
        .is_some_and(|(old, new)| old.origin() == new.origin());
    match existing
        .filter(|_| same_origin)
        .map(|server| &server.transport)
    {
        Some(McpTransport::StreamableHttp {
            bearer_token,
            headers,
            client_cert,
            client_key,
            identity_header,
            oauth,
            ..
        }) => McpTransport::StreamableHttp {
            url,
            bearer_token: bearer_token.clone(),
            headers: headers.clone(),
            client_cert: client_cert.clone(),
            client_key: client_key.clone(),
            identity_header: identity_header.clone(),
            oauth: oauth.clone(),
            timeout_ms: T3_MCP_TIMEOUT_MS,
        },
        Some(McpTransport::Sse {
            bearer_token,
            headers,
            client_cert,
            client_key,
            identity_header,
            oauth,
            ..
        }) => McpTransport::Sse {
            url,
            bearer_token: bearer_token.clone(),
            headers: headers.clone(),
            client_cert: client_cert.clone(),
            client_key: client_key.clone(),
            identity_header: identity_header.clone(),
            oauth: oauth.clone(),
            timeout_ms: T3_MCP_TIMEOUT_MS,
        },
        _ => McpTransport::StreamableHttp {
            url,
            bearer_token: None,
            headers: Default::default(),
            client_cert: None,
            client_key: None,
            identity_header: None,
            oauth: None,
            timeout_ms: T3_MCP_TIMEOUT_MS,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(url: &str, provider: &str) -> McpServer {
        serde_json::from_value(serde_json::json!({
            "id": Uuid::new_v4(), "name": "T3 Code", "provider": provider,
            "transport": {"type": "streamable_http", "url": url, "bearer_token": "existing-secret"}
        }))
        .unwrap()
    }

    #[test]
    fn connection_selection_does_not_hijack_names_or_guess_between_servers() {
        let ordinary = server(DEFAULT_T3_MCP_URL, "other");
        assert!(select_t3_connection(&[ordinary], None).unwrap().is_none());
        let first = server(DEFAULT_T3_MCP_URL, "t3code");
        let second = server("http://127.0.0.1:4000/mcp", "t3code");
        let id = second.id;
        let servers = [first, second];
        assert!(select_t3_connection(&servers, None).is_err());
        assert_eq!(
            select_t3_connection(&servers, Some(id))
                .unwrap()
                .unwrap()
                .id,
            id
        );
    }

    #[test]
    fn reconnect_preserves_credentials_only_for_the_same_origin() {
        let server = server(DEFAULT_T3_MCP_URL, "t3code");
        let same = t3_transport(Some(&server), DEFAULT_T3_MCP_URL.into());
        assert!(
            matches!(same, McpTransport::StreamableHttp { bearer_token: Some(token), .. } if token == "existing-secret")
        );
        let changed = t3_transport(Some(&server), "http://127.0.0.1:4000/mcp".into());
        assert!(matches!(
            changed,
            McpTransport::StreamableHttp {
                bearer_token: None,
                oauth: None,
                ..
            }
        ));
    }

    #[test]
    fn normalizes_default_and_loopback_t3_urls() {
        assert_eq!(normalize_t3_mcp_url(None).unwrap(), DEFAULT_T3_MCP_URL);
        assert_eq!(
            normalize_t3_mcp_url(Some("http://localhost:3773")).unwrap(),
            "http://localhost:3773/mcp"
        );
        assert_eq!(
            normalize_t3_mcp_url(Some("http://[::1]:3773/mcp")).unwrap(),
            "http://[::1]:3773/mcp"
        );
    }

    #[test]
    fn rejects_non_loopback_t3_urls() {
        for url in [
            "http://example.com/mcp",
            "https://192.168.1.5:3773/mcp",
            "ftp://127.0.0.1/mcp",
            "http://127.0.0.1/mcp?token=secret",
            "http://user:password@127.0.0.1/mcp",
        ] {
            assert!(normalize_t3_mcp_url(Some(url)).is_err(), "{url}");
        }
    }
}
