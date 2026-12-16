mod sse;

use std::{
    io::IsTerminal,
    net::IpAddr,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use clap::{Args, Parser, Subcommand, ValueEnum};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::{
    io::AsyncReadExt,
    process::{Child, Command as TokioCommand},
    time::{sleep, timeout},
};
use uuid::Uuid;

use crate::{
    config::{api_token_path, resolve_data_dir},
    domain::ThinkingLevel,
    error::{AppError, AppResult},
};

#[derive(Debug, Clone, Parser)]
#[command(name = "weiagent", version, about = "WeiAgent command line interface")]
pub struct Cli {
    #[arg(
        long,
        global = true,
        value_name = "URL",
        env = "WEIAGENT_SERVER_URL",
        default_value = "http://127.0.0.1:18283"
    )]
    pub server: String,
    #[arg(long, global = true, value_name = "TOKEN", env = "WEIAGENT_API_TOKEN")]
    pub token: Option<String>,
    #[arg(long, global = true)]
    pub no_start: bool,
    #[arg(long, global = true, value_enum, default_value_t = OutputFormat::Human)]
    pub format: OutputFormat,
    #[arg(long, global = true)]
    pub quiet: bool,
    #[arg(long, global = true)]
    pub verbose: bool,
    #[arg(long, global = true)]
    pub no_color: bool,
    #[arg(long, global = true, default_value_t = 30)]
    pub timeout: u64,
    #[arg(long, global = true, value_name = "PATH")]
    pub data_dir: Option<PathBuf>,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum OutputFormat {
    Human,
    Json,
}

const IMPORT_POLL_TIMEOUT: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Clone, Subcommand)]
pub enum Command {
    Serve(ServerArgs),
    Dev(ServerArgs),
    Agent {
        #[command(subcommand)]
        command: AgentCommand,
    },
    Provider {
        #[command(subcommand)]
        command: ProviderCommand,
    },
    Model {
        #[command(subcommand)]
        command: ModelCommand,
    },
    Skill {
        #[command(subcommand)]
        command: SkillCommand,
    },
    Mcp {
        #[command(subcommand)]
        command: McpCommand,
    },
    Proxy {
        #[command(subcommand)]
        command: ProxyCommand,
    },
    /// Manage the shared task inbox, reminders, and digest settings.
    #[command(
        long_about = "Manage the shared task inbox across conversations and Agents. Create tasks only at the user's explicit request. Completion requires user confirmation in the task page or /done; this CLI cannot mark tasks done."
    )]
    Task {
        #[command(subcommand)]
        command: TaskCommand,
    },
    Cron {
        #[command(subcommand)]
        command: CronCommand,
    },
    Heartbeat {
        #[command(subcommand)]
        command: HeartbeatCommand,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum CronCommand {
    List,
    Show { task_id: Uuid },
    Create(CronCreateArgs),
    Edit(CronEditArgs),
    Pause { task_id: Uuid },
    Resume { task_id: Uuid },
    Remove { task_id: Uuid },
    Run { task_id: Uuid },
    Executions { task_id: Uuid },
}

#[derive(Debug, Clone, Args)]
pub struct CronCreateArgs {
    #[arg(long)]
    pub agent: Uuid,
    #[arg(long)]
    pub schedule: String,
    pub prompt: Option<String>,
    #[arg(long)]
    pub prompt_file: Option<PathBuf>,
    #[arg(long)]
    pub conversation: Option<Uuid>,
    #[arg(long, allow_hyphen_values = true)]
    pub timezone: Option<String>,
}

#[derive(Debug, Clone, Args)]
pub struct CronEditArgs {
    pub task_id: Uuid,
    #[arg(long)]
    pub schedule: Option<String>,
    pub prompt: Option<String>,
    #[arg(long)]
    pub prompt_file: Option<PathBuf>,
    #[arg(long, allow_hyphen_values = true)]
    pub timezone: Option<String>,
}

#[derive(Debug, Clone, Subcommand)]
pub enum HeartbeatCommand {
    List,
    Executions {
        #[arg(long)]
        conversation: Uuid,
    },
    Show {
        #[arg(long)]
        conversation: Uuid,
    },
    Set(HeartbeatSetArgs),
    Pause {
        #[arg(long)]
        conversation: Uuid,
    },
    Resume {
        #[arg(long)]
        conversation: Uuid,
    },
    Remove {
        #[arg(long)]
        conversation: Uuid,
    },
    Run {
        #[arg(long)]
        conversation: Uuid,
    },
}

#[derive(Debug, Clone, Args)]
pub struct HeartbeatSetArgs {
    #[arg(long)]
    pub conversation: Uuid,
    /// Require the conversation to belong to this Agent before changing its heartbeat.
    #[arg(long)]
    pub agent: Option<Uuid>,
    #[arg(long)]
    pub interval: String,
    pub prompt: Option<String>,
    #[arg(long)]
    pub prompt_file: Option<PathBuf>,
}

#[derive(Debug, Clone, Args, Default)]
pub struct ServerArgs {
    #[arg(long)]
    pub host: Option<String>,
    #[arg(long)]
    pub port: Option<u16>,
    #[arg(long)]
    pub foreground: bool,
}

#[derive(Debug, Clone, Subcommand)]
pub enum AgentCommand {
    List,
    Show {
        agent_id: Uuid,
        #[arg(long)]
        full: bool,
    },
    Create(AgentCreateArgs),
    Edit(AgentEditArgs),
    Delete {
        agent_id: Uuid,
    },
    Run(AgentRunArgs),
    Profile {
        #[command(subcommand)]
        command: AgentProfileCommand,
    },
    Tools {
        #[command(subcommand)]
        command: AgentToolsCommand,
    },
    Mcp {
        #[command(subcommand)]
        command: AgentMcpCommand,
    },
    Skill {
        #[command(subcommand)]
        command: AgentSkillCommand,
    },
}

#[derive(Debug, Clone, Args)]
pub struct AgentCreateArgs {
    #[arg(long)]
    pub full: bool,
    #[arg(long)]
    pub name: Option<String>,
    #[arg(long)]
    pub description: Option<String>,
    #[arg(long, value_name = "UUID")]
    pub provider_id: Option<Uuid>,
    #[arg(long)]
    pub model: Option<String>,
    #[arg(long)]
    pub avatar_icon: Option<String>,
    #[arg(long)]
    pub avatar_color: Option<String>,
    #[arg(long)]
    pub file: Option<PathBuf>,
    #[arg(long, value_name = "PATH")]
    pub profile_file: Option<PathBuf>,
    #[arg(long, value_name = "PATH")]
    pub tools_file: Option<PathBuf>,
    #[arg(long, value_name = "PATH")]
    pub mcp_file: Option<PathBuf>,
    #[arg(long, value_name = "PATH")]
    pub skills_file: Option<PathBuf>,
}

#[derive(Debug, Clone, Args)]
pub struct AgentEditArgs {
    pub agent_id: Uuid,
    #[arg(long)]
    pub full: bool,
    #[arg(long)]
    pub name: Option<String>,
    #[arg(long)]
    pub description: Option<String>,
    #[arg(long, value_name = "UUID")]
    pub provider_id: Option<Uuid>,
    #[arg(long)]
    pub model: Option<String>,
    #[arg(long)]
    pub avatar_icon: Option<String>,
    #[arg(long)]
    pub avatar_color: Option<String>,
    #[arg(long)]
    pub file: Option<PathBuf>,
    #[arg(long, value_name = "PATH")]
    pub profile_file: Option<PathBuf>,
    #[arg(long, value_name = "PATH")]
    pub tools_file: Option<PathBuf>,
    #[arg(long, value_name = "PATH")]
    pub mcp_file: Option<PathBuf>,
    #[arg(long, value_name = "PATH")]
    pub skills_file: Option<PathBuf>,
}

#[derive(Debug, Clone, Subcommand)]
pub enum AgentProfileCommand {
    Show {
        agent_id: Uuid,
    },
    Edit {
        agent_id: Uuid,
        #[arg(long)]
        file: PathBuf,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum AgentToolsCommand {
    Show {
        agent_id: Uuid,
    },
    Edit {
        agent_id: Uuid,
        #[arg(long)]
        file: PathBuf,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum AgentMcpCommand {
    Show {
        agent_id: Uuid,
    },
    Edit {
        agent_id: Uuid,
        #[arg(long)]
        file: PathBuf,
    },
    Enable {
        agent_id: Uuid,
        server_id: Uuid,
    },
    Disable {
        agent_id: Uuid,
        server_id: Uuid,
    },
    ToolEnable {
        agent_id: Uuid,
        server_id: Uuid,
        tool_name: String,
    },
    ToolDisable {
        agent_id: Uuid,
        server_id: Uuid,
        tool_name: String,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum AgentSkillCommand {
    Show {
        agent_id: Uuid,
    },
    Edit {
        agent_id: Uuid,
        #[arg(long)]
        file: PathBuf,
    },
    Enable {
        agent_id: Uuid,
        skill_name: String,
    },
    Disable {
        agent_id: Uuid,
        skill_name: String,
    },
    GroupEnable {
        agent_id: Uuid,
        group_id: String,
    },
    GroupDisable {
        agent_id: Uuid,
        group_id: String,
    },
}

#[derive(Debug, Clone, Args)]
pub struct AgentRunArgs {
    pub agent_id: Uuid,
    pub prompt: Option<String>,
    #[arg(long)]
    pub conversation: Option<Uuid>,
    #[arg(long)]
    pub stream: bool,
    #[arg(long)]
    pub thinking_level: Option<ThinkingLevelArg>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ThinkingLevelArg {
    Off,
    Low,
    Medium,
    High,
    XHigh,
}

impl From<ThinkingLevelArg> for ThinkingLevel {
    fn from(value: ThinkingLevelArg) -> Self {
        match value {
            ThinkingLevelArg::Off => Self::Off,
            ThinkingLevelArg::Low => Self::Low,
            ThinkingLevelArg::Medium => Self::Medium,
            ThinkingLevelArg::High => Self::High,
            ThinkingLevelArg::XHigh => Self::XHigh,
        }
    }
}

#[derive(Debug, Clone, Subcommand)]
pub enum ProviderCommand {
    List,
    Show { provider_id: Uuid },
    Create(ProviderCreateArgs),
    Edit(ProviderEditArgs),
    Delete { provider_id: Uuid },
    Test { provider_id: Uuid },
}

#[derive(Debug, Clone, Args)]
pub struct ProviderCreateArgs {
    #[arg(long)]
    pub name: Option<String>,
    #[arg(long)]
    pub base_url: Option<String>,
    #[arg(long, value_delimiter = ',')]
    pub models: Vec<String>,
    #[arg(long, value_name = "TYPE")]
    pub provider_type: Option<String>,
    #[arg(long, value_delimiter = ',')]
    pub api_keys: Vec<String>,
    #[arg(long)]
    pub api_key_env: Option<String>,
    #[arg(long)]
    pub file: Option<PathBuf>,
}

#[derive(Debug, Clone, Args)]
pub struct ProviderEditArgs {
    pub provider_id: Uuid,
    #[arg(long)]
    pub name: Option<String>,
    #[arg(long)]
    pub base_url: Option<String>,
    #[arg(long, value_delimiter = ',')]
    pub models: Option<Vec<String>>,
    #[arg(long, value_name = "TYPE")]
    pub provider_type: Option<String>,
    #[arg(long, value_delimiter = ',')]
    pub api_keys: Option<Vec<String>>,
    #[arg(long)]
    pub api_key_env: Option<String>,
    #[arg(long)]
    pub file: Option<PathBuf>,
}

#[derive(Debug, Clone, Subcommand)]
pub enum ModelCommand {
    List {
        provider_id: Uuid,
    },
    Test {
        provider_id: Uuid,
        model_id: String,
        #[arg(long)]
        prompt: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum SkillCommand {
    List,
    Show {
        skill_name: String,
    },
    Content {
        skill_name: String,
        #[arg(long)]
        path: Option<String>,
    },
    Run {
        skill_name: String,
        task: Option<String>,
        #[arg(long)]
        agent: Option<Uuid>,
    },
    Reload,
    Remove {
        skill_name: String,
    },
    Install {
        source: String,
        #[arg(long)]
        proxy_id: Option<Uuid>,
        #[arg(long)]
        group_id: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum McpCommand {
    List,
    Show {
        server_id: Option<Uuid>,
    },
    Tools {
        server_id: Uuid,
    },
    Tool {
        #[command(subcommand)]
        command: McpToolCommand,
    },
    Add(McpFileArgs),
    Edit {
        server_id: Uuid,
        #[arg(long)]
        file: PathBuf,
    },
    Remove {
        server_id: Uuid,
    },
    Enable {
        server_id: Uuid,
    },
    Disable {
        server_id: Uuid,
    },
    Test {
        server_id: Uuid,
    },
    Reload {
        server_id: Option<Uuid>,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum McpToolCommand {
    Show { server_id: Uuid, tool_name: String },
}

#[derive(Debug, Clone, Args)]
pub struct McpFileArgs {
    #[arg(long)]
    pub file: PathBuf,
}

#[derive(Debug, Clone, Subcommand)]
pub enum ProxyCommand {
    List,
    Show { proxy_id: Uuid },
    Add(ProxyCreateArgs),
    Edit(ProxyEditArgs),
    Remove { proxy_id: Uuid },
    Test { proxy_id: Uuid },
}

#[derive(Debug, Clone, Args)]
pub struct ProxyCreateArgs {
    #[arg(long)]
    pub name: Option<String>,
    #[arg(long)]
    pub url: Option<String>,
    #[arg(long)]
    pub file: Option<PathBuf>,
}

#[derive(Debug, Clone, Args)]
pub struct ProxyEditArgs {
    pub proxy_id: Uuid,
    #[arg(long)]
    pub name: Option<String>,
    #[arg(long)]
    pub url: Option<String>,
    #[arg(long)]
    pub enabled: Option<bool>,
    #[arg(long)]
    pub file: Option<PathBuf>,
}

pub fn is_server_command(cli: &Cli) -> bool {
    cli.command.is_none() || matches!(cli.command, Some(Command::Serve(_)) | Some(Command::Dev(_)))
}

impl Cli {
    pub fn is_server_command(&self) -> bool {
        is_server_command(self)
    }

    pub fn is_dev(&self) -> bool {
        matches!(self.command, Some(Command::Dev(_)))
    }

    pub fn apply_server_environment(&self) -> AppResult<()> {
        if let Some(path) = &self.data_dir {
            // Rust 2024 makes process-wide environment mutation explicit.
            unsafe {
                std::env::set_var("WEIAGENT_DATA_DIR", path);
            }
        }
        Ok(())
    }

    pub fn apply_settings(&self, settings: &mut crate::domain::AppSettings) -> AppResult<()> {
        let args = match &self.command {
            Some(Command::Serve(args)) | Some(Command::Dev(args)) => args,
            None => return Ok(()),
            _ => return Ok(()),
        };
        if let Some(host) = &args.host {
            settings.host = host.clone();
        }
        if let Some(port) = args.port {
            settings.port = port;
        }
        Ok(())
    }

    pub async fn run(self) -> AppResult<()> {
        match self.command.as_ref() {
            Some(Command::Agent { command }) => run_agent(&self, command.clone()).await,
            Some(Command::Provider { command }) => run_provider(&self, command.clone()).await,
            Some(Command::Model { command }) => run_model(&self, command.clone()).await,
            Some(Command::Skill { command }) => run_skill(&self, command.clone()).await,
            Some(Command::Mcp { command }) => run_mcp(&self, command.clone()).await,
            Some(Command::Proxy { command }) => run_proxy(&self, command.clone()).await,
            Some(Command::Task { command }) => run_task(&self, command.clone()).await,
            Some(Command::Cron { command }) => run_cron(&self, command.clone()).await,
            Some(Command::Heartbeat { command }) => run_heartbeat(&self, command.clone()).await,
            Some(Command::Serve(_) | Command::Dev(_)) | None => Ok(()),
        }
    }
}

#[derive(Debug, Clone)]
struct ApiClient {
    base_url: String,
    token: String,
    http: reqwest::Client,
    stream_http: reqwest::Client,
}

#[derive(Debug, Deserialize)]
struct AgentRunInfo {
    id: Uuid,
    status: String,
    error: Option<String>,
}

impl ApiClient {
    async fn connect(cli: &Cli) -> AppResult<(Self, Option<Child>)> {
        let base_url = cli.server.trim_end_matches('/').to_string();
        let timeout_value = Duration::from_secs(cli.timeout.max(1));
        let http = reqwest::Client::builder()
            .timeout(timeout_value)
            .build()
            .map_err(|error| {
                AppError::Process(format!("failed to create CLI HTTP client: {error}"))
            })?;
        let stream_http = reqwest::Client::builder()
            .connect_timeout(timeout_value)
            .build()
            .map_err(|error| {
                AppError::Process(format!("failed to create CLI stream client: {error}"))
            })?;
        let data_dir = cli.data_dir.clone().unwrap_or(resolve_data_dir(false)?);
        let token_path = api_token_path(&data_dir);
        let mut child = None;
        let mut token = valid_cli_token(cli, &http, &base_url).await?;

        if token.is_none() {
            if service_reachable(&http, &base_url).await {
                return Err(AppError::Process(format!(
                    "WeiAgent is already running at {base_url}, but the CLI could not find a matching API Token; pass --data-dir for that service or --token explicitly"
                )));
            }
            if cli.no_start {
                return Err(AppError::Process(format!(
                    "WeiAgent service is not available at {base_url}"
                )));
            }
            let executable = std::env::current_exe()?;
            let mut command = TokioCommand::new(executable);
            command
                .arg("serve")
                .arg("--foreground")
                .env("WEIAGENT_CLI_CHILD", "1")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::inherit());
            let (host, port) = local_server_bind(&base_url).ok_or_else(|| {
                AppError::Process(format!(
                    "WeiAgent service is not available at {base_url}; automatic startup is limited to loopback servers"
                ))
            })?;
            command
                .arg("--host")
                .arg(host)
                .arg("--port")
                .arg(port.to_string());
            if let Some(path) = &cli.data_dir {
                command.arg("--data-dir").arg(path);
            }
            child = Some(command.spawn().map_err(|error| {
                AppError::Process(format!("failed to start WeiAgent service: {error}"))
            })?);
            let deadline = Duration::from_secs(cli.timeout.max(5));
            let result = timeout(deadline, async {
                loop {
                    if let Ok(value) = tokio::fs::read_to_string(&token_path).await {
                        let value = value.trim().to_string();
                        if !value.is_empty() && service_ready(&http, &base_url, Some(&value)).await
                        {
                            break value;
                        }
                    }
                    sleep(Duration::from_millis(100)).await;
                }
            })
            .await;
            token = Some(result.map_err(|_| {
                AppError::Process(format!(
                    "timed out waiting for WeiAgent service at {base_url}"
                ))
            })?);
        }

        let token = token.ok_or_else(|| {
            AppError::Process(
                "API Token was not found; pass --token or start WeiAgent first".to_string(),
            )
        })?;
        Ok((
            Self {
                base_url,
                token,
                http,
                stream_http,
            },
            child,
        ))
    }

    async fn request<T: DeserializeOwned>(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> AppResult<T> {
        let mut request = self
            .http
            .request(method, format!("{}{}", self.base_url, path))
            .bearer_auth(&self.token)
            .header(reqwest::header::ACCEPT, "application/json");
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request
            .send()
            .await
            .map_err(|error| AppError::Process(format!("request failed: {error}")))?;
        let status = response.status();
        let text = response
            .text()
            .await
            .map_err(|error| AppError::Process(format!("failed to read response: {error}")))?;
        if !status.is_success() {
            let detail = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|value| {
                    value
                        .get("error")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .unwrap_or_else(|| text.trim().to_string());
            return Err(AppError::Process(format!("HTTP {status}: {detail}")));
        }
        serde_json::from_str(&text).map_err(AppError::from)
    }

    async fn request_empty(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> AppResult<Value> {
        let mut request = self
            .http
            .request(method, format!("{}{}", self.base_url, path))
            .bearer_auth(&self.token);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request
            .send()
            .await
            .map_err(|error| AppError::Process(format!("request failed: {error}")))?;
        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            return Err(AppError::Process(format!("HTTP {status}: {text}")));
        }
        let text = response
            .text()
            .await
            .map_err(|error| AppError::Process(format!("failed to read response: {error}")))?;
        if text.trim().is_empty() {
            return Ok(json!({"ok": true}));
        }
        serde_json::from_str(&text).map_err(AppError::from)
    }

    async fn stream_run(
        &self,
        run_id: Uuid,
        stream_output: bool,
        format: OutputFormat,
        quiet: bool,
    ) -> AppResult<()> {
        let response = self
            .stream_http
            .get(format!("{}/api/runs/{run_id}/events", self.base_url))
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|error| AppError::Process(format!("run event request failed: {error}")))?;
        if !response.status().is_success() {
            return Err(AppError::Process(format!(
                "HTTP {} while opening run events",
                response.status()
            )));
        }
        let mut chunks = response.bytes_stream();
        let mut decoder = sse::EventDecoder::default();
        let mut final_text = String::new();
        let terminal_status = 'events: loop {
            let chunk = futures_util::StreamExt::next(&mut chunks).await.ok_or_else(|| {
                AppError::Process(format!("run {run_id} event stream ended before a terminal event; completion is unknown"))
            })?.map_err(|error| {
                AppError::Process(format!("failed to read run events: {error}"))
            })?;
            decoder.push(&chunk);
            while let Some((event_name, event_data)) = decoder.next_event()? {
                if event_name == "delta" {
                    let value: Value = serde_json::from_str(&event_data)?;
                    let text = value
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    final_text.push_str(text);
                    if stream_output && !quiet {
                        match format {
                            OutputFormat::Human => print!("{text}"),
                            OutputFormat::Json => {
                                println!("{}", json!({"event": "delta", "text": text}))
                            }
                        }
                    }
                } else {
                    let data = serde_json::from_str::<Value>(&event_data)
                        .unwrap_or_else(|_| Value::String(event_data.clone()));
                    if event_name == "assistant"
                        && let Some(content) = data.get("content").and_then(Value::as_str)
                    {
                        final_text = content.to_string();
                    }
                    if stream_output && !quiet && matches!(format, OutputFormat::Json) {
                        println!("{}", json!({"event": event_name, "data": data}));
                    }
                    if event_name == "error" {
                        return Err(AppError::Process(event_data));
                    }
                }
                match event_name.as_str() {
                    "done" => break 'events "completed",
                    "cancelled" => break 'events "cancelled",
                    _ => {}
                }
            }
        };
        if !quiet && stream_output && matches!(format, OutputFormat::Human) {
            println!();
        }
        if !quiet && !stream_output && matches!(format, OutputFormat::Human) {
            println!("{final_text}");
        }
        if !quiet && matches!(format, OutputFormat::Json) && !stream_output {
            println!(
                "{}",
                json!({"run_id": run_id, "content": final_text, "status": terminal_status})
            );
        }
        Ok(())
    }
}

async fn valid_cli_token(
    cli: &Cli,
    http: &reqwest::Client,
    base_url: &str,
) -> AppResult<Option<String>> {
    if let Some(token) = cli
        .token
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        return Ok(service_ready(http, base_url, Some(token))
            .await
            .then(|| token.to_string()));
    }

    for data_dir in cli_data_dir_candidates(cli)? {
        let Ok(value) = std::fs::read_to_string(api_token_path(&data_dir)) else {
            continue;
        };
        let token = value.trim();
        if !token.is_empty() && service_ready(http, base_url, Some(token)).await {
            return Ok(Some(token.to_string()));
        }
    }
    Ok(None)
}

fn local_server_bind(base_url: &str) -> Option<(String, u16)> {
    let url = reqwest::Url::parse(base_url).ok()?;
    let host = url.host_str()?;
    let is_loopback = host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<IpAddr>()
            .ok()
            .is_some_and(|address| address.is_loopback());
    if !is_loopback {
        return None;
    }
    Some((host.to_string(), url.port_or_known_default()?))
}

fn cli_data_dir_candidates(cli: &Cli) -> AppResult<Vec<PathBuf>> {
    if let Some(data_dir) = &cli.data_dir {
        return Ok(vec![data_dir.clone()]);
    }

    let mut candidates = Vec::new();
    push_unique_path(&mut candidates, resolve_data_dir(false)?);
    push_unique_path(&mut candidates, resolve_data_dir(true)?);
    if let Ok(current_dir) = std::env::current_dir() {
        push_ancestor_data_dirs(&mut candidates, &current_dir);
    }
    if let Ok(executable) = std::env::current_exe()
        && let Some(directory) = executable.parent()
    {
        push_ancestor_data_dirs(&mut candidates, directory);
    }
    Ok(candidates)
}

fn push_ancestor_data_dirs(candidates: &mut Vec<PathBuf>, start: &Path) {
    for ancestor in start.ancestors().take(8) {
        push_unique_path(candidates, ancestor.join("data"));
    }
}

fn push_unique_path(candidates: &mut Vec<PathBuf>, path: PathBuf) {
    if !candidates.iter().any(|candidate| candidate == &path) {
        candidates.push(path);
    }
}

async fn service_ready(http: &reqwest::Client, base_url: &str, token: Option<&str>) -> bool {
    let Some(token) = token else {
        return false;
    };
    http.get(format!("{base_url}/api/settings"))
        .bearer_auth(token)
        .send()
        .await
        .is_ok_and(|response| response.status().is_success())
}

async fn service_reachable(http: &reqwest::Client, base_url: &str) -> bool {
    http.get(format!("{base_url}/api/settings"))
        .send()
        .await
        .is_ok()
}

async fn read_prompt(prompt: Option<String>) -> AppResult<String> {
    if let Some(prompt) = prompt {
        if prompt.trim().is_empty() {
            return Err(AppError::BadRequest("prompt input is empty".to_string()));
        }
        return Ok(prompt);
    }
    if std::io::stdin().is_terminal() {
        return Err(AppError::BadRequest(
            "a prompt argument or stdin input is required".to_string(),
        ));
    }
    let mut value = String::new();
    tokio::io::stdin().read_to_string(&mut value).await?;
    let value = value.trim().to_string();
    if value.is_empty() {
        return Err(AppError::BadRequest("prompt input is empty".to_string()));
    }
    Ok(value)
}

async fn file_json(path: &Path) -> AppResult<Value> {
    let content = tokio::fs::read_to_string(path).await?;
    let value: Value = serde_json::from_str(&content)?;
    if !value.is_object() {
        return Err(AppError::BadRequest(format!(
            "{} must contain a JSON object",
            path.display()
        )));
    }
    Ok(value)
}

fn set_if_present(object: &mut Value, key: &str, value: Option<Value>) {
    if let Some(value) = value {
        object[key] = value;
    }
}

fn print_value(cli: &Cli, value: &impl Serialize) -> AppResult<()> {
    if cli.quiet {
        return Ok(());
    }
    if matches!(cli.format, OutputFormat::Json) {
        println!("{}", serde_json::to_string(value)?);
    } else {
        println!("{}", serde_json::to_string_pretty(value)?);
    }
    Ok(())
}

fn object_field(value: &Value, key: &str) -> Value {
    value.get(key).cloned().unwrap_or(Value::Null)
}

fn project_array(value: Value, project: impl Fn(&Value) -> Value) -> Value {
    Value::Array(
        value
            .as_array()
            .map(|items| items.iter().map(project).collect())
            .unwrap_or_default(),
    )
}

fn summarize_agents(value: Value) -> Value {
    project_array(value, |item| {
        json!({
            "id": object_field(item, "id"),
            "name": object_field(item, "name"),
            "model_provider_id": object_field(item, "model_provider_id"),
            "model": object_field(item, "model_id"),
            "builtin": object_field(item, "is_builtin"),
        })
    })
}

fn summarize_providers(value: Value) -> Value {
    project_array(value, |item| {
        json!({
            "id": object_field(item, "id"),
            "name": object_field(item, "name"),
            "type": object_field(item, "provider_type"),
            "model_count": item
                .get("models")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or_default(),
            "has_api_key": object_field(item, "has_api_key"),
            "proxy_configured": item.get("proxy_url").is_some_and(|value| !value.is_null()),
        })
    })
}

fn summarize_models(value: Value) -> Value {
    Value::Array(
        value
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|model| json!({"id": model, "name": model}))
                    .collect()
            })
            .unwrap_or_default(),
    )
}

fn summarize_skills(value: Value) -> Value {
    let skills = value
        .get("defaults")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    json!({
                        "name": object_field(item, "name"),
                        "version": object_field(item, "version"),
                        "group": object_field(item, "group"),
                        "group_id": object_field(item, "group_id"),
                        "enabled": object_field(item, "enabled"),
                        "builtin": object_field(item, "is_builtin"),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let groups = value
        .get("groups")
        .cloned()
        .map(|groups| {
            project_array(groups, |item| {
                json!({
                    "id": object_field(item, "id"),
                    "name": object_field(item, "name"),
                    "skill_count": object_field(item, "skill_count"),
                    "enabled": object_field(item, "enabled"),
                    "builtin": object_field(item, "is_builtin"),
                })
            })
        })
        .unwrap_or_else(|| Value::Array(Vec::new()));
    json!({"skills": skills, "groups": groups})
}

fn summarize_mcp_servers(value: Value) -> Value {
    project_array(value, |item| {
        json!({
            "id": object_field(item, "id"),
            "name": object_field(item, "name"),
            "enabled": object_field(item, "enabled"),
            "status": object_field(item, "status"),
            "provider": object_field(item, "provider"),
            "tool_count": item
                .get("tools")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or_default(),
        })
    })
}

fn summarize_mcp_server(value: Value) -> Value {
    let mut server = value.as_object().cloned().unwrap_or_default();
    server.remove("tools");
    Value::Object(server)
}

fn summarize_mcp_tools(value: &Value) -> Value {
    project_array(
        value
            .get("tools")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new())),
        |item| {
            json!({
                "tool_id": object_field(item, "tool_id"),
                "name": object_field(item, "name"),
                "qualified_name": object_field(item, "qualified_name"),
                "title": object_field(item, "title"),
                "enabled": object_field(item, "enabled"),
            })
        },
    )
}

fn find_mcp_tool(value: &Value, tool_name: &str) -> Option<Value> {
    value
        .get("tools")
        .and_then(Value::as_array)
        .and_then(|tools| {
            tools.iter().find(|tool| {
                tool.get("name").and_then(Value::as_str) == Some(tool_name)
                    || tool.get("qualified_name").and_then(Value::as_str) == Some(tool_name)
            })
        })
        .cloned()
}

fn summarize_proxies(value: Value) -> Value {
    project_array(value, |item| {
        json!({
            "id": object_field(item, "id"),
            "name": object_field(item, "name"),
            "protocol": object_field(item, "protocol"),
            "enabled": object_field(item, "enabled"),
            "status": object_field(item, "status"),
            "latency_ms": object_field(item, "latency_ms"),
        })
    })
}

async fn run_agent(cli: &Cli, command: AgentCommand) -> AppResult<()> {
    let (client, _child) = ApiClient::connect(cli).await?;
    match command {
        AgentCommand::List => print_value(
            cli,
            &summarize_agents(
                client
                    .request::<Value>(reqwest::Method::GET, "/api/agents", None)
                    .await?,
            ),
        ),
        AgentCommand::Show { agent_id, full } => {
            let value = if full {
                read_agent_full(&client, agent_id).await?
            } else {
                client
                    .request::<Value>(
                        reqwest::Method::GET,
                        &format!("/api/agents/{agent_id}"),
                        None,
                    )
                    .await?
            };
            print_value(cli, &value)
        }
        AgentCommand::Create(args) => {
            let full = args.full;
            let mut document = load_agent_document(
                args.file.as_deref(),
                args.profile_file.as_deref(),
                args.tools_file.as_deref(),
                args.mcp_file.as_deref(),
                args.skills_file.as_deref(),
            )
            .await?;
            let mut body = agent_document_section(&document);
            set_if_present(&mut body, "name", args.name.map(Value::String));
            set_if_present(
                &mut body,
                "description",
                args.description.map(Value::String),
            );
            set_if_present(
                &mut body,
                "model_provider_id",
                args.provider_id.map(|v| Value::String(v.to_string())),
            );
            set_if_present(&mut body, "model_id", args.model.map(Value::String));
            set_if_present(
                &mut body,
                "avatar_icon",
                args.avatar_icon.map(Value::String),
            );
            set_if_present(
                &mut body,
                "avatar_color",
                args.avatar_color.map(Value::String),
            );
            document["agent"] = body;
            let created = client
                .request::<Value>(
                    reqwest::Method::POST,
                    "/api/agents",
                    Some(document["agent"].clone()),
                )
                .await?;
            let agent_id = value_uuid(&created, "id")?;
            if let Err(error) = apply_agent_subconfigs(&client, agent_id, &document).await {
                if let Err(cleanup_error) = client
                    .request_empty(
                        reqwest::Method::DELETE,
                        &format!("/api/agents/{agent_id}"),
                        None,
                    )
                    .await
                {
                    return Err(AppError::Process(format!(
                        "Agent configuration failed: {error}; could not remove partially configured Agent {agent_id}: {cleanup_error}"
                    )));
                }
                return Err(error);
            }
            let mut changed = vec!["agent"];
            if document.get("workspace").is_some() || args.profile_file.is_some() {
                changed.push("profile");
            }
            if document.get("tools").is_some() || args.tools_file.is_some() {
                changed.push("tools");
            }
            if document.get("mcp").is_some() || args.mcp_file.is_some() {
                changed.push("mcp");
            }
            if document.get("skills").is_some() || args.skills_file.is_some() {
                changed.push("skills");
            }
            if full {
                print_value(cli, &read_agent_full(&client, agent_id).await?)
            } else {
                print_value(
                    cli,
                    &json!({
                        "ok": true,
                        "agent_id": agent_id,
                        "changed": changed,
                    }),
                )
            }
        }
        AgentCommand::Edit(args) => {
            let id = args.agent_id;
            let full = args.full;
            let document = load_agent_document(
                args.file.as_deref(),
                args.profile_file.as_deref(),
                args.tools_file.as_deref(),
                args.mcp_file.as_deref(),
                args.skills_file.as_deref(),
            )
            .await?;
            let mut changed = Vec::new();
            let mut body = agent_document_section(&document);
            set_if_present(&mut body, "name", args.name.map(Value::String));
            set_if_present(
                &mut body,
                "description",
                args.description.map(Value::String),
            );
            set_if_present(
                &mut body,
                "model_provider_id",
                args.provider_id.map(|v| Value::String(v.to_string())),
            );
            set_if_present(&mut body, "model_id", args.model.map(Value::String));
            set_if_present(
                &mut body,
                "avatar_icon",
                args.avatar_icon.map(Value::String),
            );
            set_if_present(
                &mut body,
                "avatar_color",
                args.avatar_color.map(Value::String),
            );
            let has_basic = body.as_object().is_some_and(|object| !object.is_empty());
            if has_basic {
                changed.push("agent");
                client
                    .request::<Value>(
                        reqwest::Method::PUT,
                        &format!("/api/agents/{id}"),
                        Some(body),
                    )
                    .await?;
            }
            if document.get("workspace").is_some() || args.profile_file.is_some() {
                changed.push("profile");
            }
            if document.get("tools").is_some() || args.tools_file.is_some() {
                changed.push("tools");
            }
            if document.get("mcp").is_some() || args.mcp_file.is_some() {
                changed.push("mcp");
            }
            if document.get("skills").is_some() || args.skills_file.is_some() {
                changed.push("skills");
            }
            apply_agent_subconfigs(&client, id, &document).await?;
            if full {
                print_value(cli, &read_agent_full(&client, id).await?)
            } else {
                print_value(
                    cli,
                    &json!({
                        "ok": true,
                        "agent_id": id,
                        "changed": changed,
                    }),
                )
            }
        }
        AgentCommand::Delete { agent_id } => print_value(
            cli,
            &client
                .request_empty(
                    reqwest::Method::DELETE,
                    &format!("/api/agents/{agent_id}"),
                    None,
                )
                .await?,
        ),
        AgentCommand::Run(args) => run_agent_task(cli, client, args).await,
        AgentCommand::Profile { command } => run_agent_profile(cli, client, command).await,
        AgentCommand::Tools { command } => run_agent_tools(cli, client, command).await,
        AgentCommand::Mcp { command } => run_agent_mcp(cli, client, command).await,
        AgentCommand::Skill { command } => run_agent_skill(cli, client, command).await,
    }
}

fn value_uuid(value: &Value, key: &str) -> AppResult<Uuid> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| AppError::Process(format!("response did not include {key}")))?
        .parse()
        .map_err(|_| AppError::Process(format!("response included an invalid {key}")))
}

fn agent_document_section(document: &Value) -> Value {
    if let Some(agent) = document.get("agent") {
        agent.clone()
    } else {
        let mut agent = document.clone();
        if let Some(object) = agent.as_object_mut() {
            for section in ["workspace", "profile", "tools", "mcp", "skills"] {
                object.remove(section);
            }
        }
        agent
    }
}

// Reads include defaults/effective settings; writes must preserve only overrides.
fn override_document(value: Value) -> AppResult<Value> {
    let value = value.get("overrides").cloned().unwrap_or(value);
    if !value.is_object() {
        return Err(AppError::BadRequest(
            "Agent overrides must be a JSON object".to_string(),
        ));
    }
    Ok(value)
}

fn workspace_document_section(document: &Value) -> Option<Value> {
    document.get("workspace").cloned().or_else(|| {
        document
            .get("profile")
            .and_then(|value| value.get("workspace"))
            .cloned()
    })
}

async fn read_agent_full(client: &ApiClient, agent_id: Uuid) -> AppResult<Value> {
    let agent_path = format!("/api/agents/{agent_id}");
    let workspace_path = format!("/api/agents/{agent_id}/workspace");
    let tools_path = format!("/api/agents/{agent_id}/tools-config");
    let mcp_path = format!("/api/agents/{agent_id}/mcp-config");
    let skills_path = format!("/api/agents/{agent_id}/skills-config");
    let (agent, workspace, tools, mcp, skills) = tokio::join!(
        client.request::<Value>(reqwest::Method::GET, &agent_path, None),
        client.request::<Value>(reqwest::Method::GET, &workspace_path, None),
        client.request::<Value>(reqwest::Method::GET, &tools_path, None),
        client.request::<Value>(reqwest::Method::GET, &mcp_path, None),
        client.request::<Value>(reqwest::Method::GET, &skills_path, None),
    );
    Ok(json!({
        "agent": agent?,
        "workspace": workspace?,
        "tools": tools?,
        "mcp": mcp?,
        "skills": skills?,
    }))
}

async fn load_agent_document(
    file: Option<&Path>,
    profile_file: Option<&Path>,
    tools_file: Option<&Path>,
    mcp_file: Option<&Path>,
    skills_file: Option<&Path>,
) -> AppResult<Value> {
    let mut document = match file {
        Some(path) => file_json(path).await?,
        None => json!({}),
    };
    if let Some(path) = profile_file {
        let value = file_json(path).await?;
        document["workspace"] = value.get("workspace").cloned().unwrap_or(value);
    } else if let Some(workspace) = workspace_document_section(&document) {
        document["workspace"] = workspace;
    }
    for (section, path) in [
        ("tools", tools_file),
        ("mcp", mcp_file),
        ("skills", skills_file),
    ] {
        let value = match path {
            Some(path) => Some(file_json(path).await?),
            None => document.get(section).cloned(),
        };
        if let Some(value) = value {
            let value = override_document(value)?;
            // Deserialize before any mutation so malformed local inputs cannot partially edit an Agent.
            match section {
                "tools" => {
                    serde_json::from_value::<crate::domain::AgentToolsOverrides>(value.clone())?;
                }
                "mcp" => {
                    serde_json::from_value::<crate::domain::McpAgentOverrides>(value.clone())?;
                }
                "skills" => {
                    serde_json::from_value::<crate::domain::SkillAgentOverridesRequest>(
                        value.clone(),
                    )?;
                }
                _ => unreachable!(),
            }
            document[section] = value;
        }
    }
    if let Some(workspace) = document.get("workspace") {
        serde_json::from_value::<crate::domain::AgentWorkspace>(workspace.clone())?;
    }
    if !agent_document_section(&document).is_object() {
        return Err(AppError::BadRequest(
            "Agent metadata must be a JSON object".to_string(),
        ));
    }
    Ok(document)
}

fn profile_request(agent: Value, workspace: Value) -> Value {
    json!({"agent": agent, "workspace": workspace})
}

async fn apply_agent_subconfigs(
    client: &ApiClient,
    agent_id: Uuid,
    document: &Value,
) -> AppResult<()> {
    if let Some(workspace) = document.get("workspace") {
        client
            .request::<Value>(
                reqwest::Method::PUT,
                &format!("/api/agents/{agent_id}/profile"),
                Some(profile_request(json!({}), workspace.clone())),
            )
            .await?;
    }
    for (section, endpoint) in [
        ("tools", "tools-config"),
        ("mcp", "mcp-config"),
        ("skills", "skills-config"),
    ] {
        if let Some(value) = document.get(section) {
            client
                .request::<Value>(
                    reqwest::Method::PUT,
                    &format!("/api/agents/{agent_id}/{endpoint}"),
                    Some(value.clone()),
                )
                .await?;
        }
    }
    Ok(())
}

async fn run_agent_profile(
    cli: &Cli,
    client: ApiClient,
    command: AgentProfileCommand,
) -> AppResult<()> {
    match command {
        AgentProfileCommand::Show { agent_id } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::GET,
                    &format!("/api/agents/{agent_id}/workspace"),
                    None,
                )
                .await?,
        ),
        AgentProfileCommand::Edit { agent_id, file } => {
            let value = file_json(&file).await?;
            let workspace = value.get("workspace").cloned().unwrap_or(value);
            print_value(
                cli,
                &client
                    .request::<Value>(
                        reqwest::Method::PUT,
                        &format!("/api/agents/{agent_id}/profile"),
                        Some(profile_request(json!({}), workspace)),
                    )
                    .await?,
            )
        }
    }
}

async fn run_agent_tools(
    cli: &Cli,
    client: ApiClient,
    command: AgentToolsCommand,
) -> AppResult<()> {
    match command {
        AgentToolsCommand::Show { agent_id } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::GET,
                    &format!("/api/agents/{agent_id}/tools-config"),
                    None,
                )
                .await?,
        ),
        AgentToolsCommand::Edit { agent_id, file } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::PUT,
                    &format!("/api/agents/{agent_id}/tools-config"),
                    Some(override_document(file_json(&file).await?)?),
                )
                .await?,
        ),
    }
}

async fn run_agent_mcp(cli: &Cli, client: ApiClient, command: AgentMcpCommand) -> AppResult<()> {
    match command {
        AgentMcpCommand::Show { agent_id } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::GET,
                    &format!("/api/agents/{agent_id}/mcp-config"),
                    None,
                )
                .await?,
        ),
        AgentMcpCommand::Edit { agent_id, file } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::PUT,
                    &format!("/api/agents/{agent_id}/mcp-config"),
                    Some(override_document(file_json(&file).await?)?),
                )
                .await?,
        ),
        AgentMcpCommand::Enable {
            agent_id,
            server_id,
        } => print_value(
            cli,
            &update_agent_mcp_server(&client, agent_id, server_id, true).await?,
        ),
        AgentMcpCommand::Disable {
            agent_id,
            server_id,
        } => print_value(
            cli,
            &update_agent_mcp_server(&client, agent_id, server_id, false).await?,
        ),
        AgentMcpCommand::ToolEnable {
            agent_id,
            server_id,
            tool_name,
        } => print_value(
            cli,
            &update_agent_mcp_tool(&client, agent_id, server_id, &tool_name, true).await?,
        ),
        AgentMcpCommand::ToolDisable {
            agent_id,
            server_id,
            tool_name,
        } => print_value(
            cli,
            &update_agent_mcp_tool(&client, agent_id, server_id, &tool_name, false).await?,
        ),
    }
}

async fn read_agent_overrides(client: &ApiClient, agent_id: Uuid, path: &str) -> AppResult<Value> {
    let settings = client
        .request::<Value>(
            reqwest::Method::GET,
            &format!("/api/agents/{agent_id}/{path}"),
            None,
        )
        .await?;
    settings
        .get("overrides")
        .filter(|value| value.is_object())
        .cloned()
        .ok_or_else(|| {
            AppError::Process("Agent settings response did not include overrides".to_string())
        })
}

fn override_items(settings: &Value, key: &str) -> AppResult<Vec<Value>> {
    settings
        .get(key)
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| AppError::Process(format!("Agent overrides did not include {key}")))
}

fn replace_or_append_override(
    items: &mut Vec<Value>,
    predicate: impl Fn(&Value) -> bool,
    value: Value,
) {
    if let Some(existing) = items.iter_mut().find(|item| predicate(item)) {
        *existing = value;
    } else {
        items.push(value);
    }
}

async fn update_agent_mcp_server(
    client: &ApiClient,
    agent_id: Uuid,
    server_id: Uuid,
    enabled: bool,
) -> AppResult<Value> {
    let overrides = read_agent_overrides(client, agent_id, "mcp-config").await?;
    let mut servers = override_items(&overrides, "servers")?;
    let tools = override_items(&overrides, "tools")?;
    let server_key = server_id.to_string();
    replace_or_append_override(
        &mut servers,
        |item| item.get("server_id").and_then(Value::as_str) == Some(server_key.as_str()),
        json!({"server_id": server_id, "enabled": enabled, "customized": true}),
    );
    client
        .request(
            reqwest::Method::PUT,
            &format!("/api/agents/{agent_id}/mcp-config"),
            Some(json!({"servers": servers, "tools": tools})),
        )
        .await
}

async fn update_agent_mcp_tool(
    client: &ApiClient,
    agent_id: Uuid,
    server_id: Uuid,
    tool_name: &str,
    enabled: bool,
) -> AppResult<Value> {
    let overrides = read_agent_overrides(client, agent_id, "mcp-config").await?;
    let servers = override_items(&overrides, "servers")?;
    let mut tools = override_items(&overrides, "tools")?;
    let server_key = server_id.to_string();
    replace_or_append_override(
        &mut tools,
        |item| {
            item.get("server_id").and_then(Value::as_str) == Some(server_key.as_str())
                && item.get("tool_name").and_then(Value::as_str) == Some(tool_name)
        },
        json!({"server_id": server_id, "tool_name": tool_name, "enabled": enabled}),
    );
    client
        .request(
            reqwest::Method::PUT,
            &format!("/api/agents/{agent_id}/mcp-config"),
            Some(json!({"servers": servers, "tools": tools})),
        )
        .await
}

async fn run_agent_skill(
    cli: &Cli,
    client: ApiClient,
    command: AgentSkillCommand,
) -> AppResult<()> {
    match command {
        AgentSkillCommand::Show { agent_id } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::GET,
                    &format!("/api/agents/{agent_id}/skills-config"),
                    None,
                )
                .await?,
        ),
        AgentSkillCommand::Edit { agent_id, file } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::PUT,
                    &format!("/api/agents/{agent_id}/skills-config"),
                    Some(override_document(file_json(&file).await?)?),
                )
                .await?,
        ),
        AgentSkillCommand::Enable {
            agent_id,
            skill_name,
        } => print_value(
            cli,
            &update_agent_skill(&client, agent_id, &skill_name, true).await?,
        ),
        AgentSkillCommand::Disable {
            agent_id,
            skill_name,
        } => print_value(
            cli,
            &update_agent_skill(&client, agent_id, &skill_name, false).await?,
        ),
        AgentSkillCommand::GroupEnable { agent_id, group_id } => print_value(
            cli,
            &update_agent_skill_group(&client, agent_id, &group_id, true).await?,
        ),
        AgentSkillCommand::GroupDisable { agent_id, group_id } => print_value(
            cli,
            &update_agent_skill_group(&client, agent_id, &group_id, false).await?,
        ),
    }
}

async fn update_agent_skill(
    client: &ApiClient,
    agent_id: Uuid,
    skill_name: &str,
    enabled: bool,
) -> AppResult<Value> {
    let overrides = read_agent_overrides(client, agent_id, "skills-config").await?;
    let mut skills = override_items(&overrides, "skills")?;
    let groups = override_items(&overrides, "groups")?;
    let normalized = skill_name.trim().to_ascii_lowercase();
    replace_or_append_override(
        &mut skills,
        |item| item.get("name").and_then(Value::as_str) == Some(normalized.as_str()),
        json!({"name": normalized, "enabled": enabled}),
    );
    client
        .request(
            reqwest::Method::PUT,
            &format!("/api/agents/{agent_id}/skills-config"),
            Some(json!({"skills": skills, "groups": groups})),
        )
        .await
}

async fn update_agent_skill_group(
    client: &ApiClient,
    agent_id: Uuid,
    group_id: &str,
    enabled: bool,
) -> AppResult<Value> {
    let overrides = read_agent_overrides(client, agent_id, "skills-config").await?;
    let skills = override_items(&overrides, "skills")?;
    let mut groups = override_items(&overrides, "groups")?;
    replace_or_append_override(
        &mut groups,
        |item| {
            item.get("group_id").and_then(Value::as_str) == Some(group_id)
                || item.get("group").and_then(Value::as_str) == Some(group_id)
        },
        json!({"group": group_id, "group_id": group_id, "enabled": enabled}),
    );
    client
        .request(
            reqwest::Method::PUT,
            &format!("/api/agents/{agent_id}/skills-config"),
            Some(json!({"skills": skills, "groups": groups})),
        )
        .await
}

async fn ensure_agent_conversation(
    client: &ApiClient,
    agent_id: Uuid,
    conversation_id: Uuid,
) -> AppResult<()> {
    let conversations: Vec<Value> = client
        .request(
            reqwest::Method::GET,
            &format!("/api/agents/{agent_id}/conversations"),
            None,
        )
        .await?;
    if !conversations
        .iter()
        .any(|conversation| conversation["id"] == conversation_id.to_string())
    {
        return Err(AppError::BadRequest(
            "conversation does not belong to the selected Agent".to_string(),
        ));
    }
    Ok(())
}

async fn run_agent_task(cli: &Cli, client: ApiClient, args: AgentRunArgs) -> AppResult<()> {
    let prompt = read_prompt(args.prompt).await?;
    let conversation_id = if let Some(id) = args.conversation {
        ensure_agent_conversation(&client, args.agent_id, id).await?;
        id
    } else {
        let conversation: Value = client
            .request(
                reqwest::Method::POST,
                &format!("/api/agents/{}/conversations", args.agent_id),
                Some(json!({"title": null})),
            )
            .await?;
        conversation["id"]
            .as_str()
            .ok_or_else(|| {
                AppError::Process("conversation response did not include id".to_string())
            })?
            .parse()
            .map_err(|_| AppError::Process("invalid conversation id".to_string()))?
    };
    let body = json!({"content": prompt, "stream": args.stream, "thinking_level": args.thinking_level.map(ThinkingLevel::from).unwrap_or_default()});
    let run: AgentRunInfo = client
        .request(
            reqwest::Method::POST,
            &format!("/api/conversations/{conversation_id}/runs"),
            Some(body),
        )
        .await?;
    if !run.status.is_empty() && run.status != "running" {
        return Err(AppError::Process(
            run.error
                .unwrap_or_else(|| "agent run did not start".to_string()),
        ));
    }
    client
        .stream_run(run.id, args.stream, cli.format, cli.quiet)
        .await
}

async fn run_provider(cli: &Cli, command: ProviderCommand) -> AppResult<()> {
    let (client, _child) = ApiClient::connect(cli).await?;
    match command {
        ProviderCommand::List => print_value(
            cli,
            &summarize_providers(
                client
                    .request::<Value>(reqwest::Method::GET, "/api/model-providers", None)
                    .await?,
            ),
        ),
        ProviderCommand::Show { provider_id } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::GET,
                    &format!("/api/model-providers/{provider_id}"),
                    None,
                )
                .await?,
        ),
        ProviderCommand::Create(args) => {
            let mut body = if let Some(path) = args.file {
                file_json(&path).await?
            } else {
                json!({})
            };
            set_if_present(&mut body, "name", args.name.map(Value::String));
            set_if_present(&mut body, "base_url", args.base_url.map(Value::String));
            set_if_present(
                &mut body,
                "models",
                (!args.models.is_empty()).then_some(json!(args.models)),
            );
            set_if_present(
                &mut body,
                "provider_type",
                args.provider_type.map(Value::String),
            );
            set_if_present(
                &mut body,
                "api_keys",
                provider_keys(args.api_keys, args.api_key_env).await?,
            );
            print_value(
                cli,
                &client
                    .request::<Value>(reqwest::Method::POST, "/api/model-providers", Some(body))
                    .await?,
            )
        }
        ProviderCommand::Edit(args) => {
            let mut body = if let Some(path) = args.file {
                file_json(&path).await?
            } else {
                json!({})
            };
            set_if_present(&mut body, "name", args.name.map(Value::String));
            set_if_present(&mut body, "base_url", args.base_url.map(Value::String));
            set_if_present(&mut body, "models", args.models.map(|v| json!(v)));
            set_if_present(
                &mut body,
                "provider_type",
                args.provider_type.map(Value::String),
            );
            set_if_present(
                &mut body,
                "api_keys",
                match (args.api_keys, args.api_key_env) {
                    (Some(v), env) => Some(json!(provider_keys(v, env).await?)),
                    (None, env) => provider_keys(Vec::new(), env).await?,
                },
            );
            print_value(
                cli,
                &client
                    .request::<Value>(
                        reqwest::Method::PUT,
                        &format!("/api/model-providers/{}", args.provider_id),
                        Some(body),
                    )
                    .await?,
            )
        }
        ProviderCommand::Delete { provider_id } => print_value(
            cli,
            &client
                .request_empty(
                    reqwest::Method::DELETE,
                    &format!("/api/model-providers/{provider_id}"),
                    None,
                )
                .await?,
        ),
        ProviderCommand::Test { provider_id } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::POST,
                    &format!("/api/model-providers/{provider_id}/test"),
                    None,
                )
                .await?,
        ),
    }
}

async fn provider_keys(
    mut values: Vec<String>,
    env_name: Option<String>,
) -> AppResult<Option<Value>> {
    if let Some(name) = env_name {
        values.push(std::env::var(name).map_err(|_| {
            AppError::BadRequest("API key environment variable is missing".to_string())
        })?);
    }
    Ok((!values.is_empty()).then_some(json!(values)))
}

async fn run_model(cli: &Cli, command: ModelCommand) -> AppResult<()> {
    let (client, _child) = ApiClient::connect(cli).await?;
    match command {
        ModelCommand::List { provider_id } => print_value(
            cli,
            &summarize_models(
                client
                    .request::<Value>(
                        reqwest::Method::GET,
                        &format!("/api/model-providers/{provider_id}/models"),
                        None,
                    )
                    .await?,
            ),
        ),
        ModelCommand::Test {
            provider_id,
            model_id,
            prompt,
        } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::POST,
                    &format!(
                        "/api/model-providers/{provider_id}/models/{}/test",
                        urlencoding::encode(&model_id)
                    ),
                    Some(json!({"prompt": prompt.unwrap_or_else(|| "Reply with OK.".to_string())})),
                )
                .await?,
        ),
    }
}

async fn run_skill(cli: &Cli, command: SkillCommand) -> AppResult<()> {
    let (client, _child) = ApiClient::connect(cli).await?;
    match command {
        SkillCommand::List => print_value(
            cli,
            &summarize_skills(
                client
                    .request::<Value>(reqwest::Method::GET, "/api/skills", None)
                    .await?,
            ),
        ),
        SkillCommand::Show { skill_name } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::GET,
                    &format!("/api/skills/{}", urlencoding::encode(&skill_name)),
                    None,
                )
                .await?,
        ),
        SkillCommand::Content { skill_name, path } => {
            let path = path
                .map(|path| format!("?path={}", urlencoding::encode(&path)))
                .unwrap_or_default();
            print_value(
                cli,
                &client
                    .request::<Value>(
                        reqwest::Method::GET,
                        &format!(
                            "/api/skills/{}/content{path}",
                            urlencoding::encode(&skill_name)
                        ),
                        None,
                    )
                    .await?,
            )
        }
        SkillCommand::Run {
            skill_name,
            task,
            agent,
        } => {
            let agent_id = match agent {
                Some(id) => Some(id),
                None => find_builtin_agent(&client).await?,
            }
            .ok_or_else(|| {
                AppError::BadRequest("no Agent is available for Skill execution".to_string())
            })?;
            let settings: Value = client
                .request(
                    reqwest::Method::GET,
                    &format!("/api/agents/{agent_id}/skills-config"),
                    None,
                )
                .await?;
            if !settings["effective"]
                .as_array()
                .is_some_and(|skills| skills.iter().any(|skill| skill["name"] == skill_name))
            {
                return Err(AppError::BadRequest(format!(
                    "Skill '{skill_name}' was not found or is disabled for the selected Agent"
                )));
            }
            run_agent_task(
                cli,
                client,
                AgentRunArgs {
                    agent_id,
                    prompt: Some(format!("/{skill_name} {}", read_prompt(task).await?)),
                    conversation: None,
                    stream: true,
                    thinking_level: None,
                },
            )
            .await
        }
        SkillCommand::Reload => print_value(
            cli,
            &client
                .request::<Value>(reqwest::Method::POST, "/api/skills/reload", None)
                .await?,
        ),
        SkillCommand::Remove { skill_name } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::DELETE,
                    &format!("/api/skills/{}", urlencoding::encode(&skill_name)),
                    None,
                )
                .await?,
        ),
        SkillCommand::Install {
            source,
            proxy_id,
            group_id,
        } => {
            let task: Value = client
                .request(
                    reqwest::Method::POST,
                    "/api/skills/import",
                    Some(json!({"source": source, "proxy_id": proxy_id, "group_id": group_id})),
                )
                .await?;
            let task_id = task["id"].as_str().ok_or_else(|| {
                AppError::Process("Skill import response did not include id".to_string())
            })?;
            let poll = async {
                loop {
                    let tasks: Vec<Value> = client
                        .request(reqwest::Method::GET, "/api/skills/import-tasks", None)
                        .await?;
                    if let Some(current) = tasks.into_iter().find(|item| item["id"] == task_id) {
                        let status = current["status"].as_str().unwrap_or_default();
                        if matches!(status, "completed" | "failed" | "cancelled") {
                            print_value(cli, &current)?;
                            return validate_import_result(&current);
                        }
                    }
                    sleep(Duration::from_millis(400)).await;
                }
                #[allow(unreachable_code)]
                Ok::<(), AppError>(())
            };
            timeout(IMPORT_POLL_TIMEOUT, poll).await.map_err(|_| {
                AppError::Process(format!("timed out waiting for Skill import {task_id}; the service task may still be running"))
            })??;
            Ok(())
        }
    }
}

fn validate_import_result(task: &Value) -> AppResult<()> {
    match task["status"].as_str() {
        Some("completed") => Ok(()),
        status => Err(AppError::Process(format!(
            "Skill import {}: {}",
            status.unwrap_or("has unknown status"),
            task["error"].as_str().unwrap_or("import did not complete"),
        ))),
    }
}

async fn find_builtin_agent(client: &ApiClient) -> AppResult<Option<Uuid>> {
    let agents: Vec<Value> = client
        .request(reqwest::Method::GET, "/api/agents", None)
        .await?;
    Ok(agents
        .into_iter()
        .find(|agent| agent["is_builtin"] == true)
        .and_then(|agent| agent["id"].as_str()?.parse().ok()))
}

async fn run_mcp(cli: &Cli, command: McpCommand) -> AppResult<()> {
    let (client, _child) = ApiClient::connect(cli).await?;
    match command {
        McpCommand::List | McpCommand::Show { server_id: None } => print_value(
            cli,
            &summarize_mcp_servers(
                client
                    .request::<Value>(reqwest::Method::GET, "/api/tools/mcp", None)
                    .await?,
            ),
        ),
        McpCommand::Show {
            server_id: Some(server_id),
        } => print_value(
            cli,
            &summarize_mcp_server(
                client
                    .request::<Value>(
                        reqwest::Method::GET,
                        &format!("/api/tools/mcp/{server_id}"),
                        None,
                    )
                    .await?,
            ),
        ),
        McpCommand::Tools { server_id } => {
            let server = client
                .request::<Value>(
                    reqwest::Method::GET,
                    &format!("/api/tools/mcp/{server_id}"),
                    None,
                )
                .await?;
            print_value(cli, &summarize_mcp_tools(&server))
        }
        McpCommand::Tool {
            command:
                McpToolCommand::Show {
                    server_id,
                    tool_name,
                },
        } => {
            let server = client
                .request::<Value>(
                    reqwest::Method::GET,
                    &format!("/api/tools/mcp/{server_id}"),
                    None,
                )
                .await?;
            let tool = find_mcp_tool(&server, &tool_name).ok_or(AppError::NotFound)?;
            print_value(cli, &tool)
        }
        McpCommand::Add(args) => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::POST,
                    "/api/tools/mcp",
                    Some(file_json(&args.file).await?),
                )
                .await?,
        ),
        McpCommand::Edit { server_id, file } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::PUT,
                    &format!("/api/tools/mcp/{server_id}"),
                    Some(file_json(&file).await?),
                )
                .await?,
        ),
        McpCommand::Remove { server_id } => print_value(
            cli,
            &client
                .request_empty(
                    reqwest::Method::DELETE,
                    &format!("/api/tools/mcp/{server_id}"),
                    None,
                )
                .await?,
        ),
        McpCommand::Enable { server_id } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::PUT,
                    &format!("/api/tools/mcp/{server_id}/enabled"),
                    Some(json!({"enabled": true})),
                )
                .await?,
        ),
        McpCommand::Disable { server_id } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::PUT,
                    &format!("/api/tools/mcp/{server_id}/enabled"),
                    Some(json!({"enabled": false})),
                )
                .await?,
        ),
        McpCommand::Test { server_id } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::POST,
                    &format!("/api/tools/mcp/{server_id}/test"),
                    None,
                )
                .await?,
        ),
        McpCommand::Reload {
            server_id: Some(server_id),
        } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::POST,
                    &format!("/api/tools/mcp/{server_id}/refresh"),
                    None,
                )
                .await?,
        ),
        McpCommand::Reload { server_id: None } => {
            let servers: Vec<Value> = client
                .request(reqwest::Method::GET, "/api/tools/mcp", None)
                .await?;
            let mut results = Vec::new();
            for server in servers {
                if let Some(id) = server["id"].as_str() {
                    results.push(
                        client
                            .request::<Value>(
                                reqwest::Method::POST,
                                &format!("/api/tools/mcp/{id}/refresh"),
                                None,
                            )
                            .await?,
                    );
                }
            }
            print_value(cli, &results)
        }
    }
}

async fn run_proxy(cli: &Cli, command: ProxyCommand) -> AppResult<()> {
    let (client, _child) = ApiClient::connect(cli).await?;
    match command {
        ProxyCommand::List => print_value(
            cli,
            &summarize_proxies(
                client
                    .request::<Value>(reqwest::Method::GET, "/api/ip-proxies", None)
                    .await?,
            ),
        ),
        ProxyCommand::Show { proxy_id } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::GET,
                    &format!("/api/ip-proxies/{proxy_id}"),
                    None,
                )
                .await?,
        ),
        ProxyCommand::Add(args) => {
            let mut body = if let Some(path) = args.file {
                file_json(&path).await?
            } else {
                json!({})
            };
            set_if_present(&mut body, "name", args.name.map(Value::String));
            set_if_present(&mut body, "url", args.url.map(Value::String));
            print_value(
                cli,
                &client
                    .request::<Value>(reqwest::Method::POST, "/api/ip-proxies", Some(body))
                    .await?,
            )
        }
        ProxyCommand::Edit(args) => {
            let mut body = if let Some(path) = args.file {
                file_json(&path).await?
            } else {
                json!({})
            };
            set_if_present(&mut body, "name", args.name.map(Value::String));
            set_if_present(&mut body, "url", args.url.map(Value::String));
            set_if_present(&mut body, "enabled", args.enabled.map(Value::Bool));
            print_value(
                cli,
                &client
                    .request::<Value>(
                        reqwest::Method::PUT,
                        &format!("/api/ip-proxies/{}", args.proxy_id),
                        Some(body),
                    )
                    .await?,
            )
        }
        ProxyCommand::Remove { proxy_id } => print_value(
            cli,
            &client
                .request_empty(
                    reqwest::Method::DELETE,
                    &format!("/api/ip-proxies/{proxy_id}"),
                    None,
                )
                .await?,
        ),
        ProxyCommand::Test { proxy_id } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::POST,
                    &format!("/api/ip-proxies/{proxy_id}/test"),
                    None,
                )
                .await?,
        ),
    }
}

async fn read_prompt_input(prompt: Option<String>, file: Option<PathBuf>) -> AppResult<String> {
    if let Some(path) = file {
        let value = tokio::fs::read_to_string(path).await?.trim().to_string();
        if value.is_empty() {
            return Err(AppError::BadRequest("prompt file is empty".to_string()));
        }
        return Ok(value);
    }
    read_prompt(prompt).await
}

fn parse_interval_seconds(value: &str) -> AppResult<u64> {
    let value = value.trim();
    if value.is_empty() {
        return Err(AppError::BadRequest("interval cannot be empty".to_string()));
    }
    let (number, multiplier) = match value.chars().last() {
        Some('s') => (&value[..value.len() - 1], 1),
        Some('m') => (&value[..value.len() - 1], 60),
        Some('h') => (&value[..value.len() - 1], 60 * 60),
        Some('d') => (&value[..value.len() - 1], 24 * 60 * 60),
        _ => (value, 1),
    };
    let number = number.parse::<u64>().map_err(|_| {
        AppError::BadRequest("interval must look like 30s, 10m, 2h, or 1d".to_string())
    })?;
    number
        .checked_mul(multiplier)
        .ok_or_else(|| AppError::BadRequest("interval is too large".to_string()))
}

#[derive(Debug, Clone, Subcommand)]
pub enum TaskCommand {
    /// List inbox tasks with optional view, search, and pagination.
    List {
        #[arg(long, value_parser = ["today", "inbox", "done", "all"], default_value = "inbox")]
        view: String,
        #[arg(long)]
        search: Option<String>,
        #[arg(long, default_value_t = 100, value_parser = clap::value_parser!(u16).range(1..=500))]
        limit: u16,
        #[arg(long, default_value_t = 0)]
        offset: u64,
    },
    /// Show a task by its six-character public ID or UUID.
    Show { id: String },
    /// Create a task with a required title and optional notes and times.
    Create {
        #[arg(long)]
        title: String,
        #[command(flatten)]
        fields: TaskFields,
    },
    /// Update only supplied fields; use clear flags to remove times or the executor. Status: open or doing.
    Update {
        id: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long, value_parser = ["open", "doing", "done"], hide_possible_values = true)]
        status: Option<String>,
        #[command(flatten)]
        fields: TaskFields,
        #[arg(long, conflicts_with = "due_at")]
        clear_due_at: bool,
        #[arg(long, conflicts_with = "remind_at")]
        clear_remind_at: bool,
        #[arg(long, conflicts_with = "executor_agent")]
        clear_executor_agent: bool,
    },
    /// Start a managed Agent run for a task and return the run record.
    Run {
        id: String,
        #[arg(long)]
        agent: Option<Uuid>,
        #[arg(long)]
        instruction: Option<String>,
    },
    /// List the recent managed executions for a task.
    Runs { id: String },
    /// Cancel a task's running execution, or a specific run with --run.
    Cancel {
        id: String,
        #[arg(long)]
        run: Option<Uuid>,
    },
    /// Inspect or edit task notification channels and daily digest settings.
    Settings {
        #[command(subcommand)]
        command: TaskSettingsCommand,
    },
}

#[derive(Debug, Clone, Default, Args)]
pub struct TaskFields {
    #[arg(long)]
    notes: Option<String>,
    #[arg(long)]
    /// Deadline only, without notification; RFC3339, local YYYY-MM-DD HH:MM[:SS], YYYY-MM-DDTHH:MM[:SS], or YYYY-MM-DD (23:59).
    due_at: Option<String>,
    #[arg(long)]
    /// Send reminder to selected task reminder channels; same formats as --due-at (date-only means 09:00).
    remind_at: Option<String>,
    #[arg(long)]
    instruction: Option<String>,
    #[arg(long)]
    executor_agent: Option<Uuid>,
}

#[derive(Debug, Clone, Subcommand)]
pub enum TaskSettingsCommand {
    /// Show current notification channels and daily digest settings.
    Show,
    /// Merge supplied settings with current values (digest time: local HH:MM, default 21:30).
    Edit {
        #[arg(long, conflicts_with = "daily_digest_disabled")]
        daily_digest_enabled: bool,
        #[arg(long)]
        daily_digest_disabled: bool,
        #[arg(long)]
        daily_digest_time: Option<String>,
        /// Replace the reminder channels; repeat or separate multiple UUIDs with commas.
        #[arg(long = "reminder-channel", value_name = "CHANNEL_ID", value_delimiter = ',', conflicts_with = "clear_reminder_channels")]
        reminder_channels: Vec<Uuid>,
        /// Clear all reminder channels, which turns due reminders off.
        #[arg(long)]
        clear_reminder_channels: bool,
    },
}

struct TaskSettingsEdit<'a> {
    daily_digest_enabled: bool,
    daily_digest_disabled: bool,
    daily_digest_time: Option<&'a str>,
    reminder_channels: &'a [Uuid],
    clear_reminder_channels: bool,
}

fn parse_task_time(
    value: &str,
    flag: &str,
    date_only_hour: u32,
    date_only_minute: u32,
) -> AppResult<String> {
    use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};
    let value = value.trim();
    let parsed = DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|v| v.with_timezone(&Utc))
        .or_else(|| {
            [
                "%Y-%m-%d %H:%M:%S",
                "%Y-%m-%d %H:%M",
                "%Y-%m-%dT%H:%M:%S",
                "%Y-%m-%dT%H:%M",
            ]
            .iter()
            .find_map(|format| {
                NaiveDateTime::parse_from_str(value, format)
                    .ok()
                    .and_then(|v| Local.from_local_datetime(&v).single())
                    .map(|v| v.with_timezone(&Utc))
            })
        })
        .or_else(|| {
            NaiveDate::parse_from_str(value, "%Y-%m-%d")
                .ok()
                .and_then(|date| date.and_hms_opt(date_only_hour, date_only_minute, 0))
                .and_then(|v| Local.from_local_datetime(&v).single())
                .map(|v| v.with_timezone(&Utc))
        });
    parsed.map(|v| v.to_rfc3339()).ok_or_else(|| {
        AppError::BadRequest(format!(
            "invalid --{flag} value: {value:?} (expected RFC3339, local YYYY-MM-DD HH:MM[:SS] or YYYY-MM-DDTHH:MM[:SS], or YYYY-MM-DD; local time must be unambiguous)"
        ))
    })
}

fn validate_task_status(status: Option<&str>) -> AppResult<()> {
    match status {
        None | Some("open" | "doing") => Ok(()),
        _ => Err(AppError::BadRequest(
            "task completion must be confirmed by the user in the task page or with /done; the CLI cannot mark a task as done"
                .into(),
        )),
    }
}

fn build_task_body(
    title: Option<&str>,
    fields: &TaskFields,
    status: Option<&str>,
    clear_due: bool,
    clear_remind: bool,
    clear_executor: bool,
) -> AppResult<Value> {
    validate_task_status(status)?;
    if fields.due_at.is_some() && clear_due {
        return Err(AppError::BadRequest(
            "cannot set and clear --due-at at the same time".into(),
        ));
    }
    if fields.remind_at.is_some() && clear_remind {
        return Err(AppError::BadRequest(
            "cannot set and clear --remind-at at the same time".into(),
        ));
    }
    if fields.executor_agent.is_some() && clear_executor {
        return Err(AppError::BadRequest(
            "cannot set and clear --executor-agent at the same time".into(),
        ));
    }
    let mut body = serde_json::Map::new();
    for (key, value) in [
        ("title", title),
        ("notes", fields.notes.as_deref()),
        ("default_instruction", fields.instruction.as_deref()),
        ("status", status),
    ] {
        if let Some(value) = value {
            body.insert(key.into(), json!(value));
        }
    }
    for (key, flag, value, clear, date_only_hour, date_only_minute) in [
        (
            "due_at",
            "due-at",
            &fields.due_at,
            clear_due,
            23_u32,
            59_u32,
        ),
        (
            "remind_at",
            "remind-at",
            &fields.remind_at,
            clear_remind,
            9_u32,
            0_u32,
        ),
    ] {
        if let Some(value) = value {
            body.insert(
                key.into(),
                json!(parse_task_time(
                    value,
                    flag,
                    date_only_hour,
                    date_only_minute
                )?),
            );
        } else if clear {
            body.insert(key.into(), Value::Null);
        }
    }
    if let Some(id) = fields.executor_agent {
        body.insert("executor_agent_id".into(), json!(id));
    } else if clear_executor {
        body.insert("executor_agent_id".into(), Value::Null);
    }
    if body.is_empty() {
        return Err(AppError::BadRequest(
            "nothing to update: pass at least one field".into(),
        ));
    }
    Ok(Value::Object(body))
}

fn task_create_body(
    title: &str,
    fields: &TaskFields,
    source_conversation_id: Option<Uuid>,
) -> AppResult<Value> {
    let mut body = build_task_body(Some(title), fields, None, false, false, false)?;
    if let Some(conversation_id) = source_conversation_id {
        body["source_conversation_id"] = json!(conversation_id);
    }
    Ok(body)
}

fn task_run_body(agent: Option<Uuid>, instruction: Option<&str>) -> Value {
    let mut body = serde_json::Map::new();
    if let Some(agent_id) = agent {
        body.insert("agent_id".into(), json!(agent_id));
    }
    if let Some(instruction) = instruction {
        body.insert("instruction".into(), json!(instruction));
    }
    Value::Object(body)
}

fn validate_task_settings_edit(edit: &TaskSettingsEdit<'_>) -> AppResult<()> {
    if edit.daily_digest_enabled && edit.daily_digest_disabled {
        return Err(AppError::BadRequest(
            "cannot enable and disable daily digest at the same time".into(),
        ));
    }
    if !edit.reminder_channels.is_empty() && edit.clear_reminder_channels {
        return Err(AppError::BadRequest(
            "cannot set and clear --reminder-channel at the same time".into(),
        ));
    }
    if !(edit.daily_digest_enabled
        || edit.daily_digest_disabled
        || edit.daily_digest_time.is_some()
        || !edit.reminder_channels.is_empty()
        || edit.clear_reminder_channels)
    {
        return Err(AppError::BadRequest(
            "nothing to update: pass at least one settings option".into(),
        ));
    }
    if let Some(time) = edit.daily_digest_time {
        if time.len() != 5 || chrono::NaiveTime::parse_from_str(time, "%H:%M").is_err() {
            return Err(AppError::BadRequest(
                "invalid --daily-digest-time value (expected HH:MM)".into(),
            ));
        }
    }
    Ok(())
}

fn apply_task_settings_edit(settings: &mut Value, edit: &TaskSettingsEdit<'_>) -> AppResult<()> {
    validate_task_settings_edit(edit)?;
    if !settings.is_object() {
        return Err(AppError::Process(
            "unexpected task settings response from service".into(),
        ));
    }
    if edit.daily_digest_enabled || edit.daily_digest_disabled {
        settings["daily_digest_enabled"] = json!(edit.daily_digest_enabled);
    }
    if !edit.reminder_channels.is_empty() {
        let mut unique: Vec<Uuid> = Vec::new();
        for channel_id in edit.reminder_channels {
            if !unique.contains(channel_id) {
                unique.push(*channel_id);
            }
        }
        settings["reminder_channel_ids"] = json!(unique);
    } else if edit.clear_reminder_channels {
        settings["reminder_channel_ids"] = json!([]);
    }
    if let Some(time) = edit.daily_digest_time {
        settings["daily_digest_time"] = json!(time);
    }
    Ok(())
}

async fn run_task(cli: &Cli, command: TaskCommand) -> AppResult<()> {
    use reqwest::Method;
    // Validate all mutation input before connecting (which may auto-start a service).
    let (method, path, body, task_reference) = match command {
        TaskCommand::List {
            view,
            search,
            limit,
            offset,
        } => {
            let mut url = reqwest::Url::parse("http://localhost/api/tasks").expect("static URL");
            url.query_pairs_mut()
                .append_pair("view", &view)
                .append_pair("limit", &limit.to_string())
                .append_pair("offset", &offset.to_string());
            if let Some(search) = search {
                url.query_pairs_mut().append_pair("search", &search);
            }
            (
                Method::GET,
                format!("/api/tasks?{}", url.query().unwrap()),
                None,
                None,
            )
        }
        TaskCommand::Show { id } => (
            Method::GET,
            format!("/api/tasks/{}", task_path_id(&id)),
            None,
            Some(id),
        ),
        TaskCommand::Create { title, fields } => {
            let conversation_id = std::env::var("WEIAGENT_CONVERSATION_ID")
                .ok()
                .and_then(|value| Uuid::parse_str(value.trim()).ok());
            (
                Method::POST,
                "/api/tasks".into(),
                Some(task_create_body(&title, &fields, conversation_id)?),
                None,
            )
        }
        TaskCommand::Update {
            id,
            title,
            status,
            fields,
            clear_due_at,
            clear_remind_at,
            clear_executor_agent,
        } => (
            Method::PATCH,
            format!("/api/tasks/{}", task_path_id(&id)),
            Some(build_task_body(
                title.as_deref(),
                &fields,
                status.as_deref(),
                clear_due_at,
                clear_remind_at,
                clear_executor_agent,
            )?),
            Some(id),
        ),
        TaskCommand::Run {
            id,
            agent,
            instruction,
        } => (
            Method::POST,
            format!("/api/tasks/{}/runs", task_path_id(&id)),
            Some(task_run_body(agent, instruction.as_deref())),
            Some(id),
        ),
        TaskCommand::Runs { id } => (
            Method::GET,
            format!("/api/tasks/{}/runs", task_path_id(&id)),
            None,
            Some(id),
        ),
        TaskCommand::Cancel { id, run } => {
            let path = match run {
                Some(run_id) => format!("/api/tasks/{}/runs/{}/cancel", task_path_id(&id), run_id),
                None => format!("/api/tasks/{}/cancel", task_path_id(&id)),
            };
            (Method::POST, path, None, Some(id))
        }
        TaskCommand::Settings {
            command: TaskSettingsCommand::Show,
        } => (Method::GET, "/api/tasks/settings".into(), None, None),
        TaskCommand::Settings {
            command:
                TaskSettingsCommand::Edit {
                    daily_digest_enabled,
                    daily_digest_disabled,
                    daily_digest_time,
                    reminder_channels,
                    clear_reminder_channels,
                },
        } => {
            let edit = TaskSettingsEdit {
                daily_digest_enabled,
                daily_digest_disabled,
                daily_digest_time: daily_digest_time.as_deref(),
                reminder_channels: &reminder_channels,
                clear_reminder_channels,
            };
            validate_task_settings_edit(&edit)?;
            let (client, _child) = ApiClient::connect(cli).await?;
            let mut settings = client
                .request::<Value>(Method::GET, "/api/tasks/settings", None)
                .await?;
            apply_task_settings_edit(&mut settings, &edit)?;
            retain_writable_task_settings(&mut settings);
            return print_value(
                cli,
                &client
                    .request::<Value>(Method::PUT, "/api/tasks/settings", Some(settings))
                    .await?,
            );
        }
    };
    let (client, _child) = ApiClient::connect(cli).await?;
    let result = client
        .request::<Value>(method, &path, body)
        .await
        .map_err(|error| {
            if let Some(id) = task_reference
                && matches!(&error, AppError::Process(message) if message.starts_with("HTTP 404 "))
            {
                return AppError::Process(format!("task not found: {id}"));
            }
            error
        })?;
    print_value(cli, &result)
}

fn retain_writable_task_settings(settings: &mut Value) {
    if let Some(fields) = settings.as_object_mut() {
        fields.retain(|key, _| {
            matches!(
                key.as_str(),
                "daily_digest_enabled"
                    | "daily_digest_time"
                    | "reminder_channel_ids"
            )
        });
    }
}

fn task_path_id(id: &str) -> String {
    // Encode a single path segment without interpreting the public ID.
    let mut url = reqwest::Url::parse("http://localhost/").expect("static URL");
    url.path_segments_mut().expect("base URL").push(id);
    url.path().trim_start_matches('/').to_string()
}

async fn run_cron(cli: &Cli, command: CronCommand) -> AppResult<()> {
    let (client, _child) = ApiClient::connect(cli).await?;
    match command {
        CronCommand::List => print_value(
            cli,
            &client
                .request::<Value>(reqwest::Method::GET, "/api/cron", None)
                .await?,
        ),
        CronCommand::Show { task_id } => print_value(
            cli,
            &client
                .request::<Value>(reqwest::Method::GET, &format!("/api/cron/{task_id}"), None)
                .await?,
        ),
        CronCommand::Create(args) => {
            let prompt = read_prompt_input(args.prompt, args.prompt_file).await?;
            print_value(
                cli,
                &client
                    .request::<Value>(
                        reqwest::Method::POST,
                        "/api/cron",
                        Some(json!({
                            "agent_id": args.agent,
                            "source_conversation_id": args.conversation,
                            "schedule": args.schedule,
                            "prompt": prompt,
                            "timezone_offset": args.timezone,
                        })),
                    )
                    .await?,
            )
        }
        CronCommand::Edit(args) => {
            let prompt = match (args.prompt, args.prompt_file) {
                (None, None) => None,
                (prompt, file) => Some(read_prompt_input(prompt, file).await?),
            };
            print_value(
                cli,
                &client
                    .request::<Value>(
                        reqwest::Method::PATCH,
                        &format!("/api/cron/{}", args.task_id),
                        Some(json!({
                            "schedule": args.schedule,
                            "prompt": prompt,
                            "timezone_offset": args.timezone,
                        })),
                    )
                    .await?,
            )
        }
        CronCommand::Pause { task_id } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::POST,
                    &format!("/api/cron/{task_id}/pause"),
                    None,
                )
                .await?,
        ),
        CronCommand::Resume { task_id } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::POST,
                    &format!("/api/cron/{task_id}/resume"),
                    None,
                )
                .await?,
        ),
        CronCommand::Run { task_id } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::POST,
                    &format!("/api/cron/{task_id}/run"),
                    None,
                )
                .await?,
        ),
        CronCommand::Remove { task_id } => print_value(
            cli,
            &client
                .request_empty(
                    reqwest::Method::DELETE,
                    &format!("/api/cron/{task_id}"),
                    None,
                )
                .await?,
        ),
        CronCommand::Executions { task_id } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::GET,
                    &format!("/api/cron/{task_id}/executions"),
                    None,
                )
                .await?,
        ),
    }
}

async fn run_heartbeat(cli: &Cli, command: HeartbeatCommand) -> AppResult<()> {
    let (client, _child) = ApiClient::connect(cli).await?;
    match command {
        HeartbeatCommand::List => print_value(
            cli,
            &client
                .request::<Value>(reqwest::Method::GET, "/api/heartbeats", None)
                .await?,
        ),
        HeartbeatCommand::Executions { conversation } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::GET,
                    &format!("/api/conversations/{conversation}/heartbeat/executions"),
                    None,
                )
                .await?,
        ),
        HeartbeatCommand::Show { conversation } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::GET,
                    &format!("/api/conversations/{conversation}/heartbeat"),
                    None,
                )
                .await?,
        ),
        HeartbeatCommand::Set(args) => {
            if let Some(agent_id) = args.agent {
                ensure_agent_conversation(&client, agent_id, args.conversation).await?;
            }
            let prompt = read_prompt_input(args.prompt, args.prompt_file).await?;
            let interval_seconds = parse_interval_seconds(&args.interval)?;
            print_value(
                cli,
                &client
                    .request::<Value>(
                        reqwest::Method::PUT,
                        &format!("/api/conversations/{}/heartbeat", args.conversation),
                        Some(json!({
                            "interval_seconds": interval_seconds,
                            "prompt": prompt,
                        })),
                    )
                    .await?,
            )
        }
        HeartbeatCommand::Pause { conversation } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::POST,
                    &format!("/api/conversations/{conversation}/heartbeat/pause"),
                    None,
                )
                .await?,
        ),
        HeartbeatCommand::Resume { conversation } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::POST,
                    &format!("/api/conversations/{conversation}/heartbeat/resume"),
                    None,
                )
                .await?,
        ),
        HeartbeatCommand::Run { conversation } => print_value(
            cli,
            &client
                .request::<Value>(
                    reqwest::Method::POST,
                    &format!("/api/conversations/{conversation}/heartbeat/run"),
                    None,
                )
                .await?,
        ),
        HeartbeatCommand::Remove { conversation } => print_value(
            cli,
            &client
                .request_empty(
                    reqwest::Method::DELETE,
                    &format!("/api/conversations/{conversation}/heartbeat"),
                    None,
                )
                .await?,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestServer {
        cli: Cli,
        client: ApiClient,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    async fn test_server(router: axum::Router) -> TestServer {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let router = router.route(
            "/api/settings",
            axum::routing::get(|| async { axum::Json(json!({})) }),
        );
        let task = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let cli = Cli::try_parse_from([
            "weiagent",
            "--server",
            &base_url,
            "--no-start",
            "--token",
            "test",
            "--quiet",
        ])
        .unwrap();
        TestServer {
            cli,
            client: ApiClient {
                base_url,
                token: "test".to_string(),
                http: reqwest::Client::new(),
                stream_http: reqwest::Client::new(),
            },
            task,
        }
    }

    #[tokio::test]
    async fn run_stream_requires_a_terminal_event_and_stops_at_it() {
        for (payload, keep_open, expected_error) in [
            ("event: done\ndata: ok\n\n", true, None),
            ("event: cancelled\ndata: ok\n\n", true, None),
            (
                "event: delta\ndata: {\"text\":\"你好\"}\n\n",
                false,
                Some("before a terminal event"),
            ),
            (
                "event: error\ndata: execution failed\n\n",
                false,
                Some("execution failed"),
            ),
        ] {
            let router = axum::Router::new().route(
                "/api/runs/{id}/events",
                axum::routing::get(move || async move {
                    axum::body::Body::from_stream(async_stream::stream! {
                        for byte in payload.as_bytes() {
                            yield Ok::<_, std::io::Error>(vec![*byte]);
                        }
                        if keep_open { std::future::pending::<()>().await; }
                    })
                }),
            );
            let server = test_server(router).await;
            let result = timeout(
                Duration::from_secs(2),
                server
                    .client
                    .stream_run(Uuid::new_v4(), false, OutputFormat::Json, true),
            )
            .await
            .expect("CLI must stop at the terminal event without waiting for EOF");
            match expected_error {
                Some(message) => assert!(result.unwrap_err().to_string().contains(message)),
                None => result.unwrap(),
            }
        }
    }

    #[tokio::test]
    async fn aggregate_agent_snapshot_preserves_overrides_on_write() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("agent.json");
        let server_id = Uuid::new_v4();
        let snapshot = json!({
            "agent": {"name": "Agent"},
            "workspace": {"personality": "p", "memory": "m", "instructions": "i"},
            "tools": {"defaults": {}, "effective": {}, "overrides": {"terminal": {"enabled": false}, "image_generation": {"enabled": true}, "coding_agent": {"enabled": false}}},
            "mcp": {"defaults": [], "effective": [], "overrides": {"servers": [{"server_id": server_id, "enabled": true, "customized": true}], "tools": []}},
            "skills": {"defaults": [], "effective": [], "overrides": {"skills": [{"name": "example", "enabled": true}], "groups": [{"group": "team", "enabled": false}]}}
        });
        tokio::fs::write(&path, snapshot.to_string()).await.unwrap();
        let document = load_agent_document(Some(&path), None, None, None, None)
            .await
            .unwrap();
        for section in ["tools", "mcp", "skills"] {
            assert_eq!(document[section], snapshot[section]["overrides"]);
        }
        assert_eq!(
            agent_document_section(&json!({"workspace": snapshot["workspace"]})),
            json!({})
        );
        // An invalid later file is rejected before any earlier section can be applied.
        let invalid = temp.path().join("invalid.json");
        tokio::fs::write(&invalid, "[]").await.unwrap();
        assert!(
            load_agent_document(Some(&path), None, None, None, Some(&invalid))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn run_rejects_a_conversation_owned_by_another_agent() {
        let conversation_id = Uuid::new_v4();
        let router = axum::Router::new().route(
            "/api/agents/{id}/conversations",
            axum::routing::get(|| async { axum::Json(json!([])) }),
        );
        let server = test_server(router).await;
        let result = run_agent_task(
            &server.cli,
            server.client.clone(),
            AgentRunArgs {
                agent_id: Uuid::new_v4(),
                prompt: Some("test".to_string()),
                conversation: Some(conversation_id),
                stream: false,
                thinking_level: None,
            },
        )
        .await;
        assert!(result.unwrap_err().to_string().contains("does not belong"));
    }

    #[tokio::test]
    async fn skill_run_rejects_unknown_or_disabled_skills_before_creating_a_conversation() {
        let router = axum::Router::new().route(
            "/api/agents/{id}/skills-config",
            axum::routing::get(|| async { axum::Json(json!({"effective": []})) }),
        );
        let server = test_server(router).await;
        let result = run_skill(
            &server.cli,
            SkillCommand::Run {
                skill_name: "missing".to_string(),
                task: Some("test".to_string()),
                agent: Some(Uuid::new_v4()),
            },
        )
        .await;
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("not found or is disabled")
        );
    }

    #[tokio::test]
    async fn skill_shortcut_preserves_unrelated_entries_from_one_snapshot() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let reads = Arc::new(AtomicUsize::new(0));
        let get_reads = reads.clone();
        let router = axum::Router::new().route("/api/agents/{id}/skills-config",
            axum::routing::get(move || {
                get_reads.fetch_add(1, Ordering::SeqCst);
                async { axum::Json(json!({"overrides": {
                    "skills": [{"name": "existing", "enabled": false}],
                    "groups": [{"group": "team", "enabled": true}]
                }})) }
            }).put(|axum::Json(body): axum::Json<crate::domain::SkillAgentOverridesRequest>| async move { axum::Json(body) })
        );
        let server = test_server(router).await;
        let result = update_agent_skill(&server.client, Uuid::new_v4(), "new", true)
            .await
            .unwrap();
        assert_eq!(reads.load(Ordering::SeqCst), 1);
        assert_eq!(
            result["skills"],
            json!([{"name": "existing", "enabled": false}, {"name": "new", "enabled": true}])
        );
        assert_eq!(result["groups"][0]["group"], "team");
        assert_eq!(result["groups"][0]["enabled"], true);
    }

    #[tokio::test]
    async fn heartbeat_set_checks_explicit_agent_ownership_before_writing() {
        let router = axum::Router::new().route(
            "/api/agents/{id}/conversations",
            axum::routing::get(|| async { axum::Json(json!([])) }),
        );
        let server = test_server(router).await;
        let result = run_heartbeat(
            &server.cli,
            HeartbeatCommand::Set(HeartbeatSetArgs {
                conversation: Uuid::new_v4(),
                agent: Some(Uuid::new_v4()),
                interval: "10m".to_string(),
                prompt: Some("test".to_string()),
                prompt_file: None,
            }),
        )
        .await;
        assert!(result.unwrap_err().to_string().contains("does not belong"));
        assert!(read_prompt(Some("  ".to_string())).await.is_err());
    }

    #[test]
    fn import_terminal_status_controls_exit_success() {
        assert!(validate_import_result(&json!({"status": "completed"})).is_ok());
        for status in ["failed", "cancelled", "unknown"] {
            let error =
                validate_import_result(&json!({"status": status, "error": "invalid source"}))
                    .unwrap_err();
            assert!(error.to_string().contains("invalid source"));
        }
    }

    #[test]
    fn cron_accepts_negative_timezone_offsets() {
        let id = "00000000-0000-0000-0000-000000000001";
        for args in [
            vec![
                "weiagent",
                "cron",
                "create",
                "--agent",
                id,
                "--schedule",
                "0 9 * * *",
                "--timezone",
                "-08:00",
                "test",
            ],
            vec!["weiagent", "cron", "edit", id, "--timezone", "-08:00"],
        ] {
            assert!(Cli::try_parse_from(args).is_ok());
        }
    }

    #[test]
    fn heartbeat_queries_parse() {
        assert!(Cli::try_parse_from(["weiagent", "heartbeat", "list"]).is_ok());
        assert!(
            Cli::try_parse_from([
                "weiagent",
                "heartbeat",
                "executions",
                "--conversation",
                "00000000-0000-0000-0000-000000000001"
            ])
            .is_ok()
        );
    }

    #[test]
    fn task_commands_parse_and_validate() {
        for args in [
            vec![
                "task", "list", "--view", "today", "--search", "a b", "--limit", "500", "--offset",
                "2",
            ],
            vec!["task", "show", "ABC123"],
            vec![
                "task",
                "create",
                "--title",
                "Title",
                "--notes",
                "Notes",
                "--due-at",
                "2026-12-20 09:00",
                "--remind-at",
                "2026-12-20 08:00",
                "--instruction",
                "Draft",
                "--executor-agent",
                "00000000-0000-0000-0000-000000000001",
            ],
            vec![
                "task",
                "update",
                "ABC123",
                "--title",
                "New",
                "--status",
                "doing",
                "--clear-due-at",
                "--clear-remind-at",
                "--clear-executor-agent",
            ],
            vec![
                "task",
                "run",
                "ABC123",
                "--agent",
                "00000000-0000-0000-0000-000000000001",
                "--instruction",
                "Draft the report",
            ],
            vec!["task", "runs", "ABC123"],
            vec!["task", "cancel", "ABC123"],
            vec![
                "task",
                "cancel",
                "ABC123",
                "--run",
                "00000000-0000-0000-0000-000000000002",
            ],
            vec!["task", "settings", "show"],
            vec![
                "task",
                "settings",
                "edit",
                "--daily-digest-disabled",
                "--daily-digest-time",
                "20:00",
                "--reminder-channel",
                "00000000-0000-0000-0000-000000000001",
                "--reminder-channel",
                "00000000-0000-0000-0000-000000000002",
            ],
            vec![
                "task",
                "settings",
                "edit",
                "--clear-reminder-channels",
            ],
        ] {
            assert!(matches!(
                Cli::try_parse_from(std::iter::once("weiagent").chain(args))
                    .unwrap()
                    .command,
                Some(Command::Task { .. })
            ));
        }
        for args in [
            vec![
                "weiagent",
                "task",
                "update",
                "ABC123",
                "--due-at",
                "2026-12-20 09:00",
                "--clear-due-at",
            ],
            vec![
                "weiagent",
                "task",
                "update",
                "ABC123",
                "--executor-agent",
                "00000000-0000-0000-0000-000000000001",
                "--clear-executor-agent",
            ],
            vec![
                "weiagent",
                "task",
                "settings",
                "edit",
                "--reminder-channel",
                "00000000-0000-0000-0000-000000000001",
                "--clear-reminder-channels",
            ],
        ] {
            assert!(Cli::try_parse_from(args).is_err());
        }
        assert!(Cli::try_parse_from(["weiagent", "task", "list", "--limit", "501"]).is_err());
        let cli = Cli::try_parse_from(["weiagent", "task", "update", "ABC123", "--status", "done"])
            .unwrap();
        let Some(Command::Task {
            command: TaskCommand::Update { status, fields, .. },
        }) = cli.command
        else {
            panic!("expected task update")
        };
        assert!(
            build_task_body(None, &fields, status.as_deref(), false, false, false)
                .unwrap_err()
                .to_string()
                .contains("CLI cannot mark")
        );
    }

    #[tokio::test]
    async fn task_update_and_settings_require_fields_before_connecting() {
        let cli = Cli::try_parse_from(["weiagent", "task", "update", "ABC123"]).unwrap();
        let Some(Command::Task { command }) = cli.command.clone() else {
            panic!("expected task update")
        };
        let error = run_task(&cli, command).await.unwrap_err();
        assert!(matches!(error, AppError::BadRequest(ref message)
            if message == "nothing to update: pass at least one field"));

        let cli = Cli::try_parse_from(["weiagent", "task", "settings", "edit"]).unwrap();
        let Some(Command::Task { command }) = cli.command.clone() else {
            panic!("expected task settings edit")
        };
        let error = run_task(&cli, command).await.unwrap_err();
        assert!(matches!(error, AppError::BadRequest(ref message)
            if message == "nothing to update: pass at least one settings option"));
    }

    #[test]
    fn task_create_defaults_and_settings_writable_fields() {
        let body = build_task_body(
            Some("Title"),
            &TaskFields::default(),
            None,
            false,
            false,
            false,
        )
        .unwrap();
        let request: crate::domain::CreateTaskRequest = serde_json::from_value(body).unwrap();
        assert_eq!(request.title, "Title");
        assert_eq!(request.notes, "");
        assert!(request.due_at.is_none());
        assert!(request.source_conversation_id.is_none());

        let conversation_id = Uuid::new_v4();
        let body =
            task_create_body("Title", &TaskFields::default(), Some(conversation_id)).unwrap();
        assert_eq!(body["source_conversation_id"], json!(conversation_id));

        let (first, second) = (
            Uuid::parse_str("00000000-0000-0000-0000-000000000001").unwrap(),
            Uuid::parse_str("00000000-0000-0000-0000-000000000002").unwrap(),
        );
        let mut settings = json!({"daily_digest_enabled":true,"daily_digest_time":"21:30",
            "reminder_channel_ids":[second],"last_digest_date":"2026-12-15","future_readonly":1});
        let edit = TaskSettingsEdit {
            daily_digest_enabled: false,
            daily_digest_disabled: false,
            daily_digest_time: Some("20:00"),
            reminder_channels: &[second, first, second],
            clear_reminder_channels: false,
        };
        apply_task_settings_edit(&mut settings, &edit).unwrap();
        retain_writable_task_settings(&mut settings);
        assert_eq!(
            settings,
            json!({"daily_digest_enabled":true,"daily_digest_time":"20:00",
            "reminder_channel_ids":[second, first]})
        );

        let clear = TaskSettingsEdit {
            daily_digest_enabled: false,
            daily_digest_disabled: false,
            daily_digest_time: None,
            reminder_channels: &[],
            clear_reminder_channels: true,
        };
        apply_task_settings_edit(&mut settings, &clear).unwrap();
        retain_writable_task_settings(&mut settings);
        assert_eq!(
            settings,
            json!({"daily_digest_enabled":true,"daily_digest_time":"20:00",
            "reminder_channel_ids":[]})
        );
    }

    #[test]
    fn task_run_body_round_trips_run_request() {
        let agent_id = Uuid::new_v4();
        let body = task_run_body(Some(agent_id), Some("Focus on totals"));
        let request: crate::domain::RunTaskRequest = serde_json::from_value(body).unwrap();
        assert_eq!(request.agent_id, Some(agent_id));
        assert_eq!(request.instruction.as_deref(), Some("Focus on totals"));
        let request: crate::domain::RunTaskRequest =
            serde_json::from_value(task_run_body(None, None)).unwrap();
        assert!(request.agent_id.is_none());
        assert!(request.instruction.is_none());
    }

    #[test]
    fn task_times_and_patch_presence() {
        assert_eq!(
            parse_task_time("2026-12-20T09:00:00+08:00", "due-at", 23, 59).unwrap(),
            "2026-12-20T01:00:00+00:00"
        );
        for input in [
            "2026-12-20 09:00",
            "2026-12-20T09:00",
            "2026-12-20 09:00:00",
        ] {
            let local = parse_task_time(input, "due-at", 23, 59).unwrap();
            let parsed = chrono::DateTime::parse_from_rfc3339(&local)
                .unwrap()
                .with_timezone(&chrono::Local);
            assert_eq!(
                parsed.format("%Y-%m-%d %H:%M").to_string(),
                "2026-12-20 09:00"
            );
        }
        let due = parse_task_time("2026-12-20", "due-at", 23, 59).unwrap();
        assert_eq!(
            chrono::DateTime::parse_from_rfc3339(&due)
                .unwrap()
                .with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string(),
            "2026-12-20 23:59"
        );
        let remind = parse_task_time("2026-12-20", "remind-at", 9, 0).unwrap();
        assert_eq!(
            chrono::DateTime::parse_from_rfc3339(&remind)
                .unwrap()
                .with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string(),
            "2026-12-20 09:00"
        );
        assert!(parse_task_time("invalid", "due-at", 23, 59).is_err());
        let fields = TaskFields::default();
        assert!(build_task_body(None, &fields, None, false, false, false).is_err());
        assert_eq!(
            build_task_body(None, &fields, Some("doing"), true, false, true).unwrap(),
            json!({"status":"doing", "due_at":null, "executor_agent_id":null})
        );
    }

    #[test]
    fn bare_cli_is_the_production_server() {
        let cli = Cli::try_parse_from(["weiagent"]).unwrap();
        assert!(cli.is_server_command());
        assert!(!cli.is_dev());
    }

    #[test]
    fn dev_is_a_server_command() {
        let cli = Cli::try_parse_from(["weiagent", "dev"]).unwrap();
        assert!(cli.is_server_command());
        assert!(cli.is_dev());
    }

    #[test]
    fn agent_full_show_parses() {
        let agent_id = Uuid::nil().to_string();
        let cli = Cli::try_parse_from(["weiagent", "agent", "show", &agent_id, "--full"]).unwrap();
        assert!(matches!(
            cli.command,
            Some(Command::Agent {
                command: AgentCommand::Show { full: true, .. }
            })
        ));
    }

    #[test]
    fn agent_create_full_output_flag_parses() {
        let cli = Cli::try_parse_from([
            "weiagent",
            "agent",
            "create",
            "--file",
            "AGENT.json",
            "--full",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Some(Command::Agent {
                command: AgentCommand::Create(AgentCreateArgs { full: true, .. })
            })
        ));
    }

    #[test]
    fn agent_edit_full_output_flag_parses() {
        let agent_id = Uuid::nil().to_string();
        let cli = Cli::try_parse_from([
            "weiagent", "agent", "edit", &agent_id, "--model", "MODEL_ID", "--full",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Some(Command::Agent {
                command: AgentCommand::Edit(AgentEditArgs { full: true, .. })
            })
        ));
    }

    #[test]
    fn agent_profile_and_tools_edits_parse() {
        let agent_id = Uuid::nil().to_string();
        let profile = Cli::try_parse_from([
            "weiagent",
            "agent",
            "profile",
            "edit",
            &agent_id,
            "--file",
            "PROFILE.json",
        ])
        .unwrap();
        assert!(matches!(
            profile.command,
            Some(Command::Agent {
                command: AgentCommand::Profile {
                    command: AgentProfileCommand::Edit { .. }
                }
            })
        ));

        let tools = Cli::try_parse_from([
            "weiagent",
            "agent",
            "tools",
            "edit",
            &agent_id,
            "--file",
            "TOOLS.json",
        ])
        .unwrap();
        assert!(matches!(
            tools.command,
            Some(Command::Agent {
                command: AgentCommand::Tools {
                    command: AgentToolsCommand::Edit { .. }
                }
            })
        ));
    }

    #[test]
    fn agent_mcp_and_skill_shortcuts_parse() {
        let agent_id = Uuid::nil().to_string();
        let server_id = Uuid::nil().to_string();
        let mcp = Cli::try_parse_from([
            "weiagent",
            "agent",
            "mcp",
            "tool-enable",
            &agent_id,
            &server_id,
            "search",
        ])
        .unwrap();
        assert!(matches!(
            mcp.command,
            Some(Command::Agent {
                command: AgentCommand::Mcp {
                    command: AgentMcpCommand::ToolEnable { .. }
                }
            })
        ));

        let skill = Cli::try_parse_from([
            "weiagent",
            "agent",
            "skill",
            "group-disable",
            &agent_id,
            "builtin",
        ])
        .unwrap();
        assert!(matches!(
            skill.command,
            Some(Command::Agent {
                command: AgentCommand::Skill {
                    command: AgentSkillCommand::GroupDisable { .. }
                }
            })
        ));
    }

    #[test]
    fn complete_agent_document_options_parse() {
        let agent_id = Uuid::nil().to_string();
        let cli = Cli::try_parse_from([
            "weiagent",
            "agent",
            "edit",
            &agent_id,
            "--file",
            "AGENT.json",
            "--profile-file",
            "PROFILE.json",
            "--tools-file",
            "TOOLS.json",
            "--mcp-file",
            "MCP.json",
            "--skills-file",
            "SKILLS.json",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Some(Command::Agent {
                command: AgentCommand::Edit(AgentEditArgs {
                    file: Some(_),
                    profile_file: Some(_),
                    tools_file: Some(_),
                    mcp_file: Some(_),
                    skills_file: Some(_),
                    ..
                })
            })
        ));
    }

    #[test]
    fn development_data_directory_is_discovered_from_workspace_ancestors() {
        let project = PathBuf::from("repo");
        let workspace = project.join("data").join("workspace");
        let mut candidates = Vec::new();

        push_ancestor_data_dirs(&mut candidates, &workspace);

        assert!(candidates.contains(&project.join("data")));
    }

    #[test]
    fn duplicate_data_directory_candidates_are_ignored() {
        let mut candidates = Vec::new();
        let data_dir = PathBuf::from("data");

        push_unique_path(&mut candidates, data_dir.clone());
        push_unique_path(&mut candidates, data_dir);

        assert_eq!(candidates.len(), 1);
    }

    #[test]
    fn skill_content_command_supports_progressive_path_disclosure() {
        let cli = Cli::try_parse_from([
            "weiagent",
            "skill",
            "content",
            "weiagentcli",
            "--path",
            "examples/advanced.md",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Some(Command::Skill {
                command: SkillCommand::Content { path: Some(_), .. }
            })
        ));
    }

    #[test]
    fn list_projections_drop_detail_payloads() {
        let mcp = summarize_mcp_servers(json!([
            {
                "id": "SERVER_ID",
                "name": "Search",
                "enabled": true,
                "status": "ready",
                "provider": "demo",
                "tools": [{"name": "search", "input_schema": {"type": "object"}}]
            }
        ]));
        assert_eq!(mcp[0]["name"], "Search");
        assert_eq!(mcp[0]["tool_count"], 1);
        assert!(mcp[0].get("tools").is_none());

        let skills = summarize_skills(json!({
            "defaults": [{
                "name": "weiagentcli",
                "version": "1.0.0",
                "group": "built-in",
                "enabled": true,
                "is_builtin": true,
                "scripts": [{"path": "run.ps1"}],
                "references": [{"path": "large.md"}]
            }],
            "groups": []
        }));
        assert_eq!(skills["skills"][0]["name"], "weiagentcli");
        assert!(skills["skills"][0].get("scripts").is_none());
        assert!(skills["skills"][0].get("references").is_none());
    }

    #[test]
    fn mcp_projections_follow_progressive_disclosure() {
        let server = json!({
            "id": "SERVER_ID",
            "name": "Search",
            "transport": {"type": "stdio", "command": "MCP_COMMAND"},
            "diagnostics": {"protocol_version": "2025-06-18"},
            "tools": [{
                "tool_id": "TOOL_ID",
                "name": "search",
                "qualified_name": "Search__search",
                "title": "Search",
                "description": "Searches the index",
                "enabled": true,
                "input_schema": {"type": "object", "properties": {"query": {"type": "string"}}}
            }]
        });

        let server_summary = summarize_mcp_server(server.clone());
        assert!(server_summary.get("tools").is_none());

        let tools = summarize_mcp_tools(&server);
        assert_eq!(tools[0]["name"], "search");
        assert!(tools[0].get("description").is_none());
        assert!(tools[0].get("input_schema").is_none());

        let tool = find_mcp_tool(&server, "Search__search").unwrap();
        assert_eq!(
            tool["input_schema"]["properties"]["query"]["type"],
            "string"
        );
    }

    #[test]
    fn detail_commands_parse_for_each_indexed_resource() {
        let id = Uuid::nil().to_string();
        for args in [
            vec!["weiagent", "provider", "show", &id],
            vec!["weiagent", "mcp", "show"],
            vec!["weiagent", "mcp", "show", &id],
            vec!["weiagent", "mcp", "tools", &id],
            vec!["weiagent", "mcp", "tool", "show", &id, "TOOL_NAME"],
            vec!["weiagent", "proxy", "show", &id],
        ] {
            assert!(Cli::try_parse_from(args).is_ok());
        }
    }

    #[test]
    fn scheduling_commands_parse() {
        let agent_id = Uuid::nil().to_string();
        let cron = Cli::try_parse_from([
            "weiagent",
            "cron",
            "create",
            "--agent",
            &agent_id,
            "--schedule",
            "0 9 * * *",
            "check",
        ])
        .unwrap();
        assert!(matches!(
            cron.command,
            Some(Command::Cron {
                command: CronCommand::Create(_)
            })
        ));
        let conversation_id = Uuid::nil().to_string();
        let heartbeat = Cli::try_parse_from([
            "weiagent",
            "heartbeat",
            "set",
            "--conversation",
            &conversation_id,
            "--interval",
            "10m",
            "check",
        ])
        .unwrap();
        assert!(matches!(
            heartbeat.command,
            Some(Command::Heartbeat {
                command: HeartbeatCommand::Set(_)
            })
        ));
    }
}
