use std::{
    collections::HashMap,
    ffi::OsString,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use tokio::{
    net::TcpStream,
    sync::{Mutex, RwLock},
};

use crate::{
    domain::{
        CodingAgentLogTail, CodingAgentRuntimeOperation, CodingAgentRuntimeStatus,
        CodingAgentVendorStatus, T3CodeRuntimeStatus,
    },
    error::{AppError, AppResult},
};

use super::process_job::{TerminateMode, terminate_process};

const T3_PORT: u16 = 3773;
const T3_MCP_URL: &str = "http://127.0.0.1:3773/mcp";
const T3_WEB_URL: &str = "http://127.0.0.1:3773";
const T3_LATEST_RELEASE_API: &str = "https://api.github.com/repos/pingdotgg/t3code/releases/latest";
const LATEST_RELEASE_TTL: Duration = Duration::from_secs(30 * 60);
const LATEST_RELEASE_TIMEOUT: Duration = Duration::from_secs(3);
const PROVIDER_RELEASE_RETRY: Duration = Duration::from_secs(60);
const STATUS_CACHE_TTL: Duration = Duration::from_secs(2);
const PROBE_TIMEOUT: Duration = Duration::from_secs(8);
const START_TIMEOUT: Duration = Duration::from_secs(30);
const INSTALL_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const PROVIDER_OPERATION_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const PROCESS_FILE_NAME: &str = "process.json";
const LOG_FILE_NAME: &str = "runtime.log";
const MAX_LOG_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedProcess {
    pid: u32,
    executable: String,
    started_at: String,
}

struct CachedStatus {
    at: Instant,
    status: CodingAgentRuntimeStatus,
}

struct CachedLatestRelease {
    at: Instant,
    version: Option<String>,
}

#[derive(Debug, Clone, Copy)]
enum InstallSpec {
    /// Upgrade the active standalone CLI through its own launcher.
    SelfUpdate,
    /// Install or update through a globally installed npm package.
    Npm(&'static str),
    /// Run the vendor's own installer script.
    Shell {
        unix: &'static str,
        windows: Option<&'static str>,
    },
    /// The vendor is installed through T3 Code or its own installer.
    Manual(&'static str),
}

#[derive(Debug, Clone)]
struct VendorSpec {
    driver_kind: &'static str,
    display_name: &'static str,
    command: &'static str,
    install: InstallSpec,
    /// CLI arguments for the vendor's browser-based sign-in flow. `None`
    /// means sign-in has to be completed in an interactive terminal or in T3.
    login_args: Option<&'static [&'static str]>,
    logout_args: Option<&'static [&'static str]>,
    /// Human-readable command shown in the settings UI.
    login_command: &'static str,
    docs_url: &'static str,
}

impl VendorSpec {
    fn release_url(&self, spec: InstallSpec) -> Option<String> {
        match spec {
            InstallSpec::SelfUpdate => {
                Some("https://releases.openai.com/codex/channels/latest".into())
            }
            InstallSpec::Npm(package) => {
                let name = package.trim_end_matches("@latest").replace('/', "%2F");
                Some(format!("https://registry.npmjs.org/{name}/latest"))
            }
            InstallSpec::Shell { .. } if self.driver_kind == "kiro" => {
                Some("https://prod.download.cli.kiro.dev/stable/latest/manifest.json".into())
            }
            InstallSpec::Shell { .. } if self.driver_kind == "fx" => {
                Some("https://releases.fx.sh/latest.txt".into())
            }
            _ => None,
        }
    }

    fn install_spec(&self, installed: Option<&(PathBuf, &'static str)>) -> InstallSpec {
        let Some((launcher, source)) = installed else {
            return self.install;
        };
        if self.driver_kind != "codex" {
            return self.install;
        }
        match *source {
            "t3_managed" => return InstallSpec::Manual("Update Codex in T3 Code"),
            "vscode" => return InstallSpec::Manual("Update the Codex extension in VS Code"),
            _ => {}
        }
        // ~/.local/bin/codex can point through standalone/current to a versioned
        // release. Resolve it for identification only, never to launch the update.
        let resolved = launcher.canonicalize().unwrap_or_else(|_| launcher.clone());
        if resolved
            .ancestors()
            .any(|dir| dir.ends_with("packages/standalone"))
            || resolved
                .parent()
                .and_then(Path::parent)
                .is_some_and(|dir| dir.join("codex-package.json").is_file())
        {
            return InstallSpec::SelfUpdate;
        }
        self.install
    }
}

const VENDORS: [VendorSpec; 7] = [
    VendorSpec {
        driver_kind: "codex",
        display_name: "Codex",
        command: "codex",
        install: InstallSpec::Npm("@openai/codex@latest"),
        login_args: Some(&["login"]),
        logout_args: Some(&["logout"]),
        login_command: "codex login",
        docs_url: "https://developers.openai.com/codex/",
    },
    VendorSpec {
        driver_kind: "claude",
        display_name: "Claude Code",
        command: "claude",
        install: InstallSpec::Npm("@anthropic-ai/claude-code@latest"),
        login_args: Some(&["auth", "login"]),
        logout_args: Some(&["auth", "logout"]),
        login_command: "claude auth login",
        docs_url: "https://docs.anthropic.com/en/docs/claude-code/overview",
    },
    VendorSpec {
        driver_kind: "opencode",
        display_name: "OpenCode",
        command: "opencode",
        install: InstallSpec::Npm("opencode-ai@latest"),
        // OpenCode's sign-in flow is an interactive TUI, so it is started in
        // the terminal (or from T3 Code) instead of as a background process.
        login_args: None,
        logout_args: Some(&["auth", "logout"]),
        login_command: "opencode auth login",
        docs_url: "https://opencode.ai/docs",
    },
    VendorSpec {
        driver_kind: "kiro",
        display_name: "Kiro",
        command: "kiro-cli",
        install: InstallSpec::Shell {
            unix: "curl -fsSL https://cli.kiro.dev/install | bash",
            windows: Some("irm 'https://cli.kiro.dev/install.ps1' | iex"),
        },
        login_args: Some(&["login"]),
        logout_args: None,
        login_command: "kiro-cli login",
        docs_url: "https://kiro.dev/docs/cli/",
    },
    VendorSpec {
        driver_kind: "pi",
        display_name: "Pi",
        command: "pi",
        install: InstallSpec::Npm("@earendil-works/pi-coding-agent"),
        login_args: None,
        logout_args: None,
        login_command: "pi  →  /login",
        docs_url: "https://pi.dev",
    },
    VendorSpec {
        driver_kind: "muse",
        display_name: "Muse Code",
        command: "muse",
        install: InstallSpec::Manual("Install Muse Code from https://dev.meta.ai/docs/muse-code"),
        login_args: Some(&["login"]),
        logout_args: None,
        login_command: "muse login",
        docs_url: "https://dev.meta.ai/docs/muse-code",
    },
    VendorSpec {
        driver_kind: "fx",
        display_name: "fx",
        command: "fx",
        install: InstallSpec::Shell {
            unix: "curl -fsSL https://fx.sh/setup.sh | bash",
            windows: None,
        },
        login_args: Some(&["login"]),
        logout_args: None,
        login_command: "fx login",
        docs_url: "https://fx.sh",
    },
];

#[derive(Debug)]
struct ProbeOutput {
    success: bool,
    stdout: String,
    stderr: String,
}

/// Manages the local T3 Code installation and the CLIs it can drive.
///
/// Every mutating operation in this module is user-triggered from the settings
/// API. The model-facing T3 Code tools cannot reach it.
pub struct CodingAgentRuntimeManager {
    home_dir: Option<PathBuf>,
    log_dir: PathBuf,
    child: Mutex<Option<tokio::process::Child>>,
    operation: RwLock<Option<CodingAgentRuntimeOperation>>,
    last_error: RwLock<Option<String>>,
    cache: RwLock<Option<CachedStatus>>,
    latest_release: RwLock<Option<CachedLatestRelease>>,
    provider_releases: Arc<Mutex<HashMap<String, CachedLatestRelease>>>,
    refresh_lock: Mutex<()>,
    lifecycle_lock: Mutex<()>,
}

impl CodingAgentRuntimeManager {
    pub fn new(data_dir: impl AsRef<Path>) -> AppResult<Self> {
        let data_dir = data_dir.as_ref();
        let data_dir = if data_dir.is_absolute() {
            data_dir.to_path_buf()
        } else {
            std::env::current_dir()?.join(data_dir)
        };
        let log_dir = data_dir.join("runtime").join("t3-code");
        Ok(Self {
            home_dir: crate::fsutil::home_dir(),
            log_dir,
            child: Mutex::new(None),
            operation: RwLock::new(None),
            last_error: RwLock::new(None),
            cache: RwLock::new(None),
            latest_release: RwLock::new(None),
            provider_releases: Arc::default(),
            refresh_lock: Mutex::new(()),
            lifecycle_lock: Mutex::new(()),
        })
    }

    pub async fn status(&self) -> AppResult<CodingAgentRuntimeStatus> {
        if let Some(cached) = self.cache.read().await.as_ref()
            && cached.at.elapsed() < STATUS_CACHE_TTL
        {
            return Ok(cached.status.clone());
        }
        self.refresh().await
    }

    pub async fn refresh(&self) -> AppResult<CodingAgentRuntimeStatus> {
        let _guard = self.refresh_lock.lock().await;
        let status = self.detect().await;
        *self.cache.write().await = Some(CachedStatus {
            at: Instant::now(),
            status: status.clone(),
        });
        Ok(status)
    }

    pub async fn start(self: &std::sync::Arc<Self>) -> AppResult<CodingAgentRuntimeStatus> {
        let _guard = self.lifecycle_lock.lock().await;
        if self.port_open().await {
            if self.t3_responding().await {
                return self.refresh().await;
            }
            return Err(AppError::Conflict(
                "port 3773 is occupied by a service that is not T3 Code".to_string(),
            ));
        }
        let child_running = {
            let mut child = self.child.lock().await;
            child
                .as_mut()
                .is_some_and(|child| matches!(child.try_wait(), Ok(None)))
        };
        if child_running {
            self.wait_until_listening().await?;
            return self.refresh().await;
        }
        let Some((executable, _source)) = self.find_t3_executable() else {
            return Err(AppError::BadRequest(
                "T3 Code is not installed; install it before starting the local server".to_string(),
            ));
        };
        if let Err(error) = self.spawn_t3(&executable).await {
            *self.last_error.write().await = Some(error.to_string());
            return Err(error);
        }
        self.wait_until_listening().await?;
        *self.last_error.write().await = None;
        self.refresh().await
    }

    pub async fn stop(self: &std::sync::Arc<Self>) -> AppResult<CodingAgentRuntimeStatus> {
        let _guard = self.lifecycle_lock.lock().await;
        let mut child_guard = self.child.lock().await;
        let child_pid = match child_guard.as_mut() {
            Some(child) => child
                .try_wait()
                .ok()
                .flatten()
                .map(|_| None)
                .unwrap_or_else(|| child.id()),
            None => None,
        };
        let mut child = child_guard.take();
        drop(child_guard);

        let persisted = self.read_persisted_process().await;
        let pid = child_pid.or_else(|| persisted.as_ref().map(|process| process.pid));
        let Some(pid) = pid else {
            if self.port_open().await {
                return Err(AppError::BadRequest(
                    "T3 Code is running outside WeiAgent. Stop it from the T3 Code app or with `t3 service stop`."
                        .to_string(),
                ));
            }
            return self.refresh().await;
        };
        if child_pid.is_none()
            && !match persisted.as_ref() {
                Some(process) => self.process_is_t3(process).await,
                None => false,
            }
        {
            let _ = tokio::fs::remove_file(self.process_file()).await;
            if !self.port_open().await {
                return self.refresh().await;
            }
            return Err(AppError::BadRequest(format!(
                "refusing to stop process {pid}: it is not a T3 Code process"
            )));
        }
        terminate_process(pid, TerminateMode::GroupGraceful).await?;
        if let Some(child) = child.as_mut() {
            let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
        }
        let _ = tokio::fs::remove_file(self.process_file()).await;
        *self.last_error.write().await = None;
        self.invalidate_cache().await;
        self.refresh().await
    }

    pub async fn install(self: &std::sync::Arc<Self>) -> AppResult<CodingAgentRuntimeStatus> {
        if self.find_t3_executable().is_some() {
            return Err(AppError::BadRequest(
                "T3 Code is already installed; use update instead".to_string(),
            ));
        }
        self.begin_operation("install_t3", None, "Installing T3 Code")
            .await?;
        let manager = self.clone();
        tokio::spawn(async move {
            let result = manager.run_install_script().await;
            manager.finish_operation(result).await;
        });
        self.refresh().await
    }

    pub async fn update(self: &std::sync::Arc<Self>) -> AppResult<CodingAgentRuntimeStatus> {
        let Some((executable, _source)) = self.find_t3_executable() else {
            return Err(AppError::BadRequest(
                "T3 Code is not installed; install it first".to_string(),
            ));
        };
        self.begin_operation("update_t3", None, "Updating T3 Code")
            .await?;
        let manager = self.clone();
        tokio::spawn(async move {
            let result = manager.run_t3_update(&executable).await;
            manager.finish_operation(result).await;
        });
        self.refresh().await
    }

    pub async fn install_provider(
        self: &std::sync::Arc<Self>,
        driver: &str,
    ) -> AppResult<CodingAgentRuntimeStatus> {
        let vendor = find_vendor(normalize_driver(driver)?)?;
        let installed = self.installed_vendor(vendor);
        let spec = vendor.install_spec(installed.as_ref());
        let (program, args) = self.provider_install_command(spec, installed.as_ref())?;
        self.begin_operation(
            "install_provider",
            Some(vendor.driver_kind),
            &format!("Installing {}", vendor.display_name),
        )
        .await?;
        let manager = self.clone();
        tokio::spawn(async move {
            let result = manager
                .run_provider_install(vendor, spec, &program, &args, installed.as_ref())
                .await;
            manager.finish_operation(result).await;
        });
        self.refresh().await
    }

    fn provider_install_command(
        &self,
        spec: InstallSpec,
        installed: Option<&(PathBuf, &'static str)>,
    ) -> AppResult<(PathBuf, Vec<String>)> {
        let command = match spec {
            InstallSpec::SelfUpdate => {
                let (launcher, _) = installed.ok_or_else(|| {
                    AppError::BadRequest("Codex is no longer installed".to_string())
                })?;
                (launcher.clone(), vec!["update".to_string()])
            }
            InstallSpec::Npm(package) => {
                let Some(npm) = self.find_on_path("npm") else {
                    return Err(AppError::BadRequest(
                        "npm was not found on PATH; install Node.js/npm or open T3 Code to install this provider"
                            .to_string(),
                    ));
                };
                (
                    npm,
                    vec!["install".to_string(), "-g".to_string(), package.to_string()],
                )
            }
            InstallSpec::Shell { unix, windows } => install_shell_command(unix, windows)?,
            InstallSpec::Manual(hint) => return Err(AppError::BadRequest(hint.to_string())),
        };
        Ok(command)
    }

    async fn run_provider_install(
        &self,
        vendor: &VendorSpec,
        spec: InstallSpec,
        program: &Path,
        args: &[String],
        installed: Option<&(PathBuf, &'static str)>,
    ) -> Result<(), String> {
        if vendor.driver_kind == "codex"
            && matches!(spec, InstallSpec::Npm(_))
            && let Some((active, _)) = installed
        {
            // Multiple Node installations can also shadow one another. Do not
            // install into another prefix while the old launcher stays active.
            let root = self.probe(program, &["root", "-g"], PROBE_TIMEOUT).await?;
            if !root.success || root.stdout.is_empty() {
                return Err("Could not determine the global npm installation directory".into());
            }
            let root = PathBuf::from(root.stdout);
            if !npm_owns_codex(active, &root) {
                return Err(format!(
                    "Active Codex ({}) does not belong to npm ({}). Update it with its original installer.",
                    active.display(),
                    root.display()
                ));
            }
        }
        self.run_logged_command(
            program,
            args,
            &[],
            INSTALL_TIMEOUT,
            &format!("provider install: {}", vendor.driver_kind),
        )
        .await?;
        if vendor.driver_kind == "codex" {
            let active = self
                .vendor_executable(vendor)
                .ok_or("Codex was not found after installation")?;
            let version = self.probe(&active, &["--version"], PROBE_TIMEOUT).await?;
            if !version.success
                || semantic_version(&first_line(&version.stdout, &version.stderr)).is_none()
            {
                return Err(format!(
                    "Cannot verify the active Codex version at {}",
                    active.display()
                ));
            }
        }
        Ok(())
    }

    /// Start the client's own browser sign-in flow. The process keeps running
    /// in the background while the user completes authorization in a browser;
    /// the runtime status is refreshed when it exits.
    pub async fn login_provider(
        self: &std::sync::Arc<Self>,
        driver: &str,
    ) -> AppResult<CodingAgentRuntimeStatus> {
        let vendor = find_vendor(normalize_driver(driver)?)?;
        let Some(args) = vendor.login_args else {
            return Err(AppError::BadRequest(format!(
                "automatic sign-in for {} is not available; run `{}` in a terminal or use T3 Code's provider settings",
                vendor.display_name, vendor.login_command
            )));
        };
        let executable = self.vendor_executable(vendor).ok_or_else(|| {
            AppError::BadRequest(format!(
                "{} is not installed; install it before signing in",
                vendor.display_name
            ))
        })?;
        self.begin_operation(
            "login_provider",
            Some(vendor.driver_kind),
            &format!("Signing in to {}", vendor.display_name),
        )
        .await?;
        let manager = self.clone();
        let driver = vendor.driver_kind.to_string();
        tokio::spawn(async move {
            let result = manager
                .run_logged_command(
                    &executable,
                    args,
                    &[],
                    PROVIDER_OPERATION_TIMEOUT,
                    &format!("provider sign-in: {driver}"),
                )
                .await
                .map(|_| ());
            manager.finish_operation(result).await;
        });
        self.refresh().await
    }

    /// Remove stored credentials for a client that supports non-interactive
    /// sign-out.
    pub async fn logout_provider(
        self: &std::sync::Arc<Self>,
        driver: &str,
    ) -> AppResult<CodingAgentRuntimeStatus> {
        let vendor = find_vendor(normalize_driver(driver)?)?;
        let Some(args) = vendor.logout_args else {
            return Err(AppError::BadRequest(format!(
                "signing out of {} is not supported from WeiAgent; run `{}` in a terminal or use T3 Code's provider settings",
                vendor.display_name, vendor.login_command
            )));
        };
        let executable = self.vendor_executable(vendor).ok_or_else(|| {
            AppError::BadRequest(format!(
                "{} is not installed; nothing to sign out",
                vendor.display_name
            ))
        })?;
        self.begin_operation(
            "logout_provider",
            Some(vendor.driver_kind),
            &format!("Signing out of {}", vendor.display_name),
        )
        .await?;
        let manager = self.clone();
        let driver = vendor.driver_kind.to_string();
        tokio::spawn(async move {
            let result = manager
                .run_logged_command(
                    &executable,
                    args,
                    &[],
                    PROVIDER_OPERATION_TIMEOUT,
                    &format!("provider sign-out: {driver}"),
                )
                .await
                .map(|_| ());
            manager.finish_operation(result).await;
        });
        self.refresh().await
    }

    pub async fn logs(&self, limit: usize) -> AppResult<CodingAgentLogTail> {
        let path = self.log_path();
        let path_display = crate::fsutil::display_path(&path);
        let mut bytes = match tokio::fs::read(&path).await {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error.into()),
        };
        if bytes.len() > MAX_LOG_BYTES {
            bytes = bytes[bytes.len() - MAX_LOG_BYTES..].to_vec();
        }
        let text = String::from_utf8_lossy(&bytes);
        let limit = limit.clamp(1, 500);
        let lines = text
            .lines()
            .rev()
            .take(limit)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|line| {
                if line.contains("#token=")
                    || line.contains("Token:")
                    || line.contains("Pairing URL:")
                {
                    "[redacted]".into()
                } else {
                    line.replace('\r', "")
                }
            })
            .collect();
        Ok(CodingAgentLogTail {
            path: path_display,
            lines,
        })
    }

    async fn detect(&self) -> CodingAgentRuntimeStatus {
        // A probe that began during an update can still see the old executable.
        // Only a fresh probe after completion should publish the final state.
        let operation = self.operation.read().await.clone();
        let t3 = self.detect_t3().await;
        let providers = self.detect_providers().await;
        CodingAgentRuntimeStatus {
            platform: std::env::consts::OS.to_string(),
            supported: matches!(std::env::consts::OS, "macos" | "linux" | "windows"),
            t3_code: t3,
            providers,
            operation,
        }
    }

    async fn latest_t3_version(&self) -> Option<String> {
        if let Some(cached) = self.latest_release.read().await.as_ref()
            && cached.at.elapsed() < LATEST_RELEASE_TTL
        {
            return cached.version.clone();
        }
        let client = reqwest::Client::builder()
            .timeout(LATEST_RELEASE_TIMEOUT)
            .user_agent("WeiAgent")
            .build()
            .ok()?;
        let version = match client
            .get(T3_LATEST_RELEASE_API)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await
        {
            Ok(response) if response.status().is_success() => response
                .json::<serde_json::Value>()
                .await
                .ok()
                .and_then(|value| {
                    value
                        .get("tag_name")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string)
                }),
            _ => None,
        };
        *self.latest_release.write().await = Some(CachedLatestRelease {
            at: Instant::now(),
            version: version.clone(),
        });
        version
    }

    async fn detect_t3(&self) -> T3CodeRuntimeStatus {
        let executable = self.find_t3_executable();
        let installed = executable.is_some();
        let version = match executable.as_ref() {
            Some((path, _)) => self
                .probe(path, &["--version"], PROBE_TIMEOUT)
                .await
                .ok()
                .filter(|probe| probe.success)
                .map(|probe| first_line(&probe.stdout, &probe.stderr))
                .filter(|value| !value.is_empty()),
            None => None,
        };
        let port_open = self.port_open().await;
        let running = port_open && self.t3_responding().await;
        let mut child_pid = None;
        {
            let mut guard = self.child.lock().await;
            let mut exited = false;
            if let Some(child) = guard.as_mut() {
                match child.try_wait() {
                    Ok(Some(_)) => exited = true,
                    Ok(None) => child_pid = child.id(),
                    Err(_) => exited = true,
                }
            }
            if exited {
                *guard = None;
            }
        }
        let persisted = self.read_persisted_process().await;
        let persisted_pid = match persisted.as_ref() {
            Some(process) if self.process_is_t3(process).await => Some(process.pid),
            _ => None,
        };
        if persisted.is_some() && persisted_pid.is_none() {
            let _ = tokio::fs::remove_file(self.process_file()).await;
        }
        let pid = child_pid.or(persisted_pid);
        let managed = pid.is_some();
        let last_error = self.last_error.read().await.clone().or_else(|| {
            (port_open && !running).then(|| {
                "port 3773 is occupied by a service that is not responding as T3 Code".to_string()
            })
        });
        let (pairing_url, pairing_token) = if running && managed {
            parse_pairing_info(&read_log_tail_sync(&self.log_path(), 800))
        } else {
            (None, None)
        };
        let latest_version = if installed {
            self.latest_t3_version().await
        } else {
            None
        };
        let update_available = version
            .as_deref()
            .zip(latest_version.as_deref())
            .is_some_and(|(current, latest)| version_is_older(current, latest));
        T3CodeRuntimeStatus {
            installed,
            executable: executable
                .as_ref()
                .map(|(path, _)| crate::fsutil::display_path(path)),
            version,
            source: executable.map(|(_, source)| source.to_string()),
            running,
            managed,
            pid,
            web_url: T3_WEB_URL.to_string(),
            mcp_url: T3_MCP_URL.to_string(),
            access_url: format!("{T3_WEB_URL}/settings/access"),
            providers_url: format!("{T3_WEB_URL}/settings/providers"),
            log_path: crate::fsutil::display_path(&self.log_path()),
            last_error,
            latest_version,
            update_available,
            pairing_available: pairing_url.is_some() || pairing_token.is_some(),
            pairing_url,
            pairing_token,
            install_supported: matches!(std::env::consts::OS, "macos" | "linux" | "windows"),
            install_hint: install_hint(),
        }
    }

    // Return immediately on a cache miss. The settings page's next status poll
    // picks up the release without delaying version probes or sign-in actions.
    async fn provider_release(&self, url: String) -> Option<String> {
        let mut releases = self.provider_releases.lock().await;
        if let Some(cached) = releases.get(&url) {
            let ttl = if cached.version.is_some() {
                LATEST_RELEASE_TTL
            } else {
                PROVIDER_RELEASE_RETRY
            };
            if cached.at.elapsed() < ttl {
                return cached.version.clone();
            }
        }
        // Reserve the lookup so concurrent refreshes cannot start another one.
        releases.insert(
            url.clone(),
            CachedLatestRelease {
                at: Instant::now(),
                version: None,
            },
        );
        let cache = Arc::clone(&self.provider_releases);
        tokio::spawn(async move {
            let version = fetch_provider_release(&url).await;
            cache.lock().await.insert(
                url,
                CachedLatestRelease {
                    at: Instant::now(),
                    version,
                },
            );
        });
        None
    }

    async fn detect_providers(&self) -> Vec<CodingAgentVendorStatus> {
        futures_util::future::join_all(VENDORS.iter().map(|vendor| async move {
            let installed = self.installed_vendor(vendor);
            let spec = vendor.install_spec(installed.as_ref());
            let mut version = None;
            let mut login_state = "not_installed".to_string();
            let mut login_detail = None;
            if let Some((executable, _)) = installed.as_ref() {
                match self.probe(executable, &["--version"], PROBE_TIMEOUT).await {
                    Ok(probe) if probe.success => {
                        version = Some(first_line(&probe.stdout, &probe.stderr))
                            .filter(|value| !value.is_empty());
                    }
                    Ok(probe) => {
                        login_detail = Some(format!(
                            "version probe failed: {}",
                            truncate_text(&first_line(&probe.stderr, &probe.stdout), 240)
                        ));
                    }
                    Err(error) => login_detail = Some(error),
                }
                let (state, detail) = self.probe_login(vendor.driver_kind, executable).await;
                login_state = state;
                if login_detail.is_none() {
                    login_detail = detail;
                }
            }
            let install_supported = self.install_supported(spec);
            let current = version.as_deref().and_then(provider_version);
            let latest_version = if install_supported
                && current.is_some()
                && let Some(url) = vendor.release_url(spec)
            {
                self.provider_release(url).await
            } else {
                None
            };
            let update_available = provider_update_available(current, latest_version.as_deref());
            CodingAgentVendorStatus {
                driver_kind: vendor.driver_kind.to_string(),
                display_name: vendor.display_name.to_string(),
                installed: installed.is_some(),
                executable: installed
                    .as_ref()
                    .map(|(path, _)| crate::fsutil::display_path(path)),
                version,
                latest_version,
                update_available,
                source: installed.map(|(_, source)| source.to_string()),
                login_state,
                login_detail,
                login_supported: vendor.login_args.is_some(),
                login_command: Some(vendor.login_command.to_string()),
                logout_supported: vendor.logout_args.is_some(),
                install_supported,
                install_hint: self.install_hint(spec),
                docs_url: vendor.docs_url.to_string(),
            }
        }))
        .await
    }

    fn install_supported(&self, spec: InstallSpec) -> bool {
        match spec {
            InstallSpec::SelfUpdate => true,
            InstallSpec::Npm(_) => self.find_on_path("npm").is_some(),
            InstallSpec::Shell { windows, .. } => !cfg!(windows) || windows.is_some(),
            InstallSpec::Manual(_) => false,
        }
    }

    fn install_hint(&self, spec: InstallSpec) -> String {
        match spec {
            InstallSpec::SelfUpdate => "codex update".to_string(),
            InstallSpec::Npm(package) => {
                format!("npm install -g {package}")
            }
            InstallSpec::Shell { unix, windows } => {
                if cfg!(windows) {
                    windows.unwrap_or(unix).to_string()
                } else {
                    unix.to_string()
                }
            }
            InstallSpec::Manual(hint) => hint.to_string(),
        }
    }

    fn vendor_executable(&self, vendor: &VendorSpec) -> Option<PathBuf> {
        self.installed_vendor(vendor).map(|(path, _)| path)
    }

    fn installed_vendor(&self, vendor: &VendorSpec) -> Option<(PathBuf, &'static str)> {
        self.vendor_candidates(vendor)
            .into_iter()
            .find(|(path, _)| path.is_file())
    }

    fn vendor_candidates(&self, vendor: &VendorSpec) -> Vec<(PathBuf, &'static str)> {
        let mut candidates = Vec::new();
        if vendor.driver_kind == "codex" {
            candidates.extend(self.managed_codex_candidates());
        }
        if let Some(path) = self.find_on_path(vendor.command) {
            candidates.push((path, "path"));
        }
        if let Some(home) = self.home_dir.as_ref() {
            candidates.push((home.join(".local").join("bin").join(vendor.command), "path"));
            candidates.push((home.join("bin").join(vendor.command), "path"));
            match vendor.driver_kind {
                "claude" => {
                    candidates.push((home.join(".claude").join("local").join("claude"), "path"))
                }
                "opencode" => {
                    candidates.push((home.join(".opencode").join("bin").join("opencode"), "path"))
                }
                _ => {}
            }
        }
        if vendor.driver_kind == "codex" {
            candidates.extend(self.vscode_codex_candidates());
        }
        candidates
    }

    fn managed_codex_candidates(&self) -> Vec<(PathBuf, &'static str)> {
        let Some(home) = self.home_dir.as_ref() else {
            return Vec::new();
        };
        let root = home.join(".t3").join("tools").join("codex");
        let mut candidates = Vec::new();
        if let Ok(contents) = std::fs::read_to_string(root.join("active.json"))
            && let Ok(active) = serde_json::from_str::<ActiveRelease>(&contents)
            && is_safe_version(&active.version)
        {
            candidates.push((
                root.join(&active.version)
                    .join("bin")
                    .join(codex_binary_name()),
                "t3_managed",
            ));
        }
        if let Ok(entries) = std::fs::read_dir(&root) {
            let mut versions = entries
                .flatten()
                .filter(|entry| entry.path().is_dir())
                .filter_map(|entry| entry.file_name().into_string().ok())
                .filter(|name| is_safe_version(name))
                .collect::<Vec<_>>();
            versions.sort_by(|left, right| compare_versions(left, right));
            for version in versions.into_iter().rev().take(3) {
                candidates.push((
                    root.join(version).join("bin").join(codex_binary_name()),
                    "t3_managed",
                ));
            }
        }
        candidates
    }

    fn vscode_codex_candidates(&self) -> Vec<(PathBuf, &'static str)> {
        let Some(home) = self.home_dir.as_ref() else {
            return Vec::new();
        };
        let Some(platform_dir) = codex_platform_dir() else {
            return Vec::new();
        };
        let root = home.join(".vscode").join("extensions");
        let Ok(entries) = std::fs::read_dir(root) else {
            return Vec::new();
        };
        let mut extensions = entries
            .flatten()
            .filter(|entry| entry.path().is_dir())
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("openai.chatgpt-")
            })
            .collect::<Vec<_>>();
        extensions.sort_by_key(|entry| entry.file_name());
        extensions
            .into_iter()
            .rev()
            .take(3)
            .map(|entry| {
                (
                    entry
                        .path()
                        .join("bin")
                        .join(platform_dir)
                        .join(codex_binary_name()),
                    "vscode",
                )
            })
            .collect()
    }

    async fn probe_login(&self, driver: &str, executable: &Path) -> (String, Option<String>) {
        let args: &[&str] = match driver {
            "codex" => &["login", "status"],
            "claude" => &["auth", "status"],
            "opencode" => &["auth", "list"],
            _ => return ("unknown".to_string(), None),
        };
        match self.probe(executable, args, PROBE_TIMEOUT).await {
            Ok(probe) => parse_login_state(driver, &probe),
            Err(error) => ("unknown".to_string(), Some(truncate_text(&error, 240))),
        }
    }

    fn find_t3_executable(&self) -> Option<(PathBuf, &'static str)> {
        if let Some(path) = self.find_on_path("t3") {
            return Some((path, "path"));
        }
        let home = self.home_dir.as_ref()?;
        for bin_dir in [home.join(".local").join("bin"), home.join("bin")] {
            let candidate = bin_dir.join(executable_name("t3"));
            if candidate.is_file() {
                return Some((candidate, "path"));
            }
        }
        let versions_root = home.join(".t3").join("runtime").join("versions");
        if let Ok(contents) = std::fs::read_to_string(home.join(".t3/runtime/active.json"))
            && let Ok(active) = serde_json::from_str::<ActiveRelease>(&contents)
            && is_safe_version(&active.version)
        {
            let path = versions_root
                .join(active.version)
                .join(executable_name("t3"));
            if path.is_file() {
                return Some((path, "managed"));
            }
        }
        let entries = std::fs::read_dir(&versions_root).ok()?;
        let mut versions = entries
            .flatten()
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect::<Vec<_>>();
        versions.sort_by(|left, right| compare_versions(left, right));
        versions
            .into_iter()
            .rev()
            .map(|version| versions_root.join(version).join(executable_name("t3")))
            .find(|path| path.is_file())
            .map(|path| (path, "managed"))
    }

    fn find_on_path(&self, program: &str) -> Option<PathBuf> {
        let dirs = self.command_path_dirs();
        let names = executable_names(program);
        for dir in dirs {
            for name in &names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        None
    }

    fn command_path_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = std::env::var_os("PATH")
            .map(|value| std::env::split_paths(&value).collect::<Vec<_>>())
            .unwrap_or_default();
        for extra in self.extra_path_dirs() {
            if !dirs.iter().any(|dir| dir == &extra) {
                dirs.push(extra);
            }
        }
        dirs
    }

    fn extra_path_dirs(&self) -> Vec<PathBuf> {
        let Some(home) = self.home_dir.as_ref() else {
            return Vec::new();
        };
        let mut dirs = vec![home.join(".local").join("bin"), home.join("bin")];
        let codex_root = home.join(".t3").join("tools").join("codex");
        if let Ok(contents) = std::fs::read_to_string(codex_root.join("active.json"))
            && let Ok(active) = serde_json::from_str::<ActiveRelease>(&contents)
            && is_safe_version(&active.version)
        {
            dirs.push(codex_root.join(&active.version).join("bin"));
        }
        dirs
    }

    fn augmented_path(&self) -> Option<OsString> {
        std::env::join_paths(self.command_path_dirs()).ok()
    }

    async fn probe(
        &self,
        program: &Path,
        args: &[&str],
        timeout: Duration,
    ) -> Result<ProbeOutput, String> {
        let mut command = tokio::process::Command::new(program);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .env("NO_COLOR", "1");
        if let Some(path) = self.augmented_path() {
            command.env("PATH", path);
        }
        let output = tokio::time::timeout(timeout, command.output())
            .await
            .map_err(|_| format!("'{}' timed out", program.display()))?
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    format!("'{}' was not found", program.display())
                } else {
                    format!("failed to start '{}': {error}", program.display())
                }
            })?;
        Ok(ProbeOutput {
            success: output.status.success(),
            stdout: String::from_utf8_lossy(&output.stdout).trim().to_string(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        })
    }

    async fn port_open(&self) -> bool {
        tokio::time::timeout(
            Duration::from_millis(900),
            TcpStream::connect(("127.0.0.1", T3_PORT)),
        )
        .await
        .is_ok_and(|result| result.is_ok())
    }

    async fn t3_responding(&self) -> bool {
        probe_t3_http(T3_WEB_URL).await
    }

    async fn spawn_t3(&self, executable: &Path) -> AppResult<()> {
        tokio::fs::create_dir_all(&self.log_dir).await?;
        let log_path = self.log_path();
        append_log_header(
            &log_path,
            &format!(
                "starting {} serve --host 127.0.0.1 --port {T3_PORT}",
                executable.display()
            ),
        )?;
        let stdout = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)?;
        let stderr = stdout.try_clone()?;
        let mut command = std::process::Command::new(executable);
        command
            .args([
                "serve",
                "--host",
                "127.0.0.1",
                "--port",
                &T3_PORT.to_string(),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::from(stdout))
            .stderr(Stdio::from(stderr))
            .env("NO_COLOR", "1");
        if let Some(path) = self.augmented_path() {
            command.env("PATH", path);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut command = tokio::process::Command::from(command);
        command.kill_on_drop(false);
        let child = command.spawn().map_err(|error| {
            AppError::Process(format!(
                "failed to start '{}': {error}",
                executable.display()
            ))
        })?;
        let pid = child
            .id()
            .ok_or_else(|| AppError::Process("T3 Code started without a process id".to_string()))?;
        *self.child.lock().await = Some(child);
        let process = PersistedProcess {
            pid,
            executable: crate::fsutil::display_path(executable),
            started_at: Utc::now().to_rfc3339(),
        };
        crate::fsutil::write_atomic(&self.process_file(), serde_json::to_vec_pretty(&process)?)
            .await?;
        self.invalidate_cache().await;
        Ok(())
    }

    async fn wait_until_listening(&self) -> AppResult<()> {
        let deadline = Instant::now() + START_TIMEOUT;
        loop {
            if self.t3_responding().await {
                return Ok(());
            }
            let exited = {
                let mut guard = self.child.lock().await;
                match guard.as_mut() {
                    Some(child) => matches!(child.try_wait(), Ok(Some(_)) | Err(_)),
                    None => {
                        return Err(AppError::Process(
                            "T3 Code stopped before its server started".to_string(),
                        ));
                    }
                }
            };
            if exited {
                let error = AppError::Process(
                    "T3 Code exited before its server started; open the runtime log for details"
                        .to_string(),
                );
                *self.last_error.write().await = Some(error.to_string());
                return Err(error);
            }
            if Instant::now() >= deadline {
                let error = AppError::Process(
                    "T3 Code did not start listening on port 3773 in time; open the runtime log for details"
                        .to_string(),
                );
                *self.last_error.write().await = Some(error.to_string());
                return Err(error);
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    fn log_path(&self) -> PathBuf {
        self.log_dir.join(LOG_FILE_NAME)
    }

    fn process_file(&self) -> PathBuf {
        self.log_dir.join(PROCESS_FILE_NAME)
    }

    async fn invalidate_cache(&self) {
        *self.cache.write().await = None;
    }

    async fn read_persisted_process(&self) -> Option<PersistedProcess> {
        let contents = tokio::fs::read(self.process_file()).await.ok()?;
        serde_json::from_slice(&contents).ok()
    }

    async fn begin_operation(
        &self,
        kind: &str,
        provider: Option<&str>,
        message: &str,
    ) -> AppResult<()> {
        let mut operation = self.operation.write().await;
        if operation.as_ref().is_some_and(|value| value.in_progress) {
            return Err(AppError::Conflict(
                "another coding-agent runtime operation is already running".to_string(),
            ));
        }
        *operation = Some(CodingAgentRuntimeOperation {
            kind: kind.to_string(),
            provider: provider.map(str::to_string),
            message: message.to_string(),
            started_at: Utc::now().to_rfc3339(),
            in_progress: true,
            error: None,
        });
        *self.last_error.write().await = None;
        self.invalidate_cache().await;
        Ok(())
    }

    async fn finish_operation(&self, result: Result<(), String>) {
        let mut operation = self.operation.write().await;
        let refresh_latest = operation
            .as_ref()
            .is_some_and(|value| matches!(value.kind.as_str(), "install_t3" | "update_t3"));
        if let Some(value) = operation.as_mut() {
            value.in_progress = false;
            value.error = result.as_ref().err().cloned();
        }
        *self.last_error.write().await = result.err();
        drop(operation);
        if refresh_latest {
            *self.latest_release.write().await = None;
        }
        self.invalidate_cache().await;
        let _ = self.refresh().await;
    }

    async fn run_install_script(&self) -> Result<(), String> {
        #[cfg(windows)]
        {
            let mut envs = Vec::new();
            if let Some(home) = self.home_dir.as_ref() {
                envs.push((
                    "T3CODE_HOME".to_string(),
                    home.join(".t3").to_string_lossy().to_string(),
                ));
            }
            self.run_logged_command(
                Path::new("powershell"),
                &[
                    "-NoProfile",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-Command",
                    "irm https://t3.codes/install.ps1 | iex",
                ],
                &envs,
                INSTALL_TIMEOUT,
                "T3 Code install",
            )
            .await
            .map(|_| ())
        }
        #[cfg(not(windows))]
        {
            let mut envs = Vec::new();
            if let Some(home) = self.home_dir.as_ref() {
                envs.push((
                    "T3CODE_HOME".to_string(),
                    home.join(".t3").to_string_lossy().to_string(),
                ));
                envs.push((
                    "T3CODE_INSTALL_BIN_DIR".to_string(),
                    home.join(".local")
                        .join("bin")
                        .to_string_lossy()
                        .to_string(),
                ));
            }
            self.run_logged_command(
                Path::new("/bin/sh"),
                &["-c", "curl -fsSL https://t3.codes/install.sh | sh"],
                &envs,
                INSTALL_TIMEOUT,
                "T3 Code install",
            )
            .await
            .map(|_| ())
        }
    }

    async fn run_t3_update(&self, executable: &Path) -> Result<(), String> {
        self.run_logged_command(
            executable,
            &["update", "--yes"],
            &[],
            INSTALL_TIMEOUT,
            "T3 Code update",
        )
        .await
        .map(|_| ())
    }

    async fn run_logged_command<S: AsRef<std::ffi::OsStr>>(
        &self,
        program: &Path,
        args: &[S],
        envs: &[(String, String)],
        timeout: Duration,
        label: &str,
    ) -> Result<(), String> {
        tokio::fs::create_dir_all(&self.log_dir)
            .await
            .map_err(|error| format!("failed to create the runtime log directory: {error}"))?;
        let log_path = self.log_path();
        let args_display = args
            .iter()
            .map(|arg| arg.as_ref().to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ");
        append_log_header(
            &log_path,
            &format!("{label}: {} {args_display}", program.display()),
        )
        .map_err(|error| format!("failed to open the runtime log: {error}"))?;
        let stdout = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .map_err(|error| format!("failed to open the runtime log: {error}"))?;
        let stderr = stdout
            .try_clone()
            .map_err(|error| format!("failed to duplicate the runtime log handle: {error}"))?;
        let mut command = std::process::Command::new(program);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::from(stdout))
            .stderr(Stdio::from(stderr))
            .env("NO_COLOR", "1");
        for (key, value) in envs {
            command.env(key, value);
        }
        if let Some(path) = self.augmented_path() {
            command.env("PATH", path);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut command = tokio::process::Command::from(command);
        command.kill_on_drop(true);
        let mut child = command
            .spawn()
            .map_err(|error| format!("failed to start '{}': {error}", program.display()))?;
        let status = match tokio::time::timeout(timeout, child.wait()).await {
            Ok(Ok(status)) => status,
            Ok(Err(error)) => {
                return Err(format!(
                    "failed while waiting for '{}': {error}",
                    program.display()
                ));
            }
            Err(_) => {
                if let Some(pid) = child.id() {
                    let _ = terminate_process(pid, TerminateMode::GroupGraceful).await;
                }
                let _ = child.start_kill();
                let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
                let detail = read_log_tail_sync(&log_path, 20);
                return Err(format!(
                    "{label} timed out after {} seconds{}",
                    timeout.as_secs(),
                    if detail.is_empty() {
                        String::new()
                    } else {
                        format!(": {detail}")
                    }
                ));
            }
        };
        if status.success() {
            return Ok(());
        }
        let detail = read_log_tail_sync(&log_path, 20);
        Err(format!(
            "{label} exited with {}{}",
            status,
            if detail.is_empty() {
                String::new()
            } else {
                format!(": {detail}")
            }
        ))
    }

    async fn process_is_t3(&self, process: &PersistedProcess) -> bool {
        #[cfg(unix)]
        let mut command = {
            let mut command = tokio::process::Command::new("ps");
            command.args(["-p", &process.pid.to_string(), "-o", "command="]);
            command
        };
        #[cfg(windows)]
        let mut command = {
            let mut command = tokio::process::Command::new("powershell.exe");
            command.args(["-NoProfile", "-NonInteractive", "-Command", &format!(
                "Get-CimInstance Win32_Process -Filter 'ProcessId = {}' | Select-Object -ExpandProperty CommandLine", process.pid
            )]);
            command
        };
        #[cfg(any(unix, windows))]
        {
            command
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            tokio::time::timeout(PROBE_TIMEOUT, command.output())
                .await
                .is_ok_and(|output| {
                    output.is_ok_and(|output| {
                        output.status.success()
                            && managed_command_matches(
                                &String::from_utf8_lossy(&output.stdout),
                                &process.executable,
                            )
                    })
                })
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = process;
            false
        }
    }
}

async fn probe_t3_http(base_url: &str) -> bool {
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_millis(1500))
        .build()
    else {
        return false;
    };
    let root_response = client.get(base_url).send().await;
    if let Ok(response) = root_response
        && response.status().is_success()
    {
        use futures_util::StreamExt;
        let mut chunks = response.bytes_stream();
        let mut body = Vec::new();
        while let Some(Ok(chunk)) = chunks.next().await {
            let remaining = (64 * 1024usize).saturating_sub(body.len());
            body.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
            let html = String::from_utf8_lossy(&body);
            if let Some(title) = html
                .split("<title>")
                .nth(1)
                .and_then(|tail| tail.split("</title>").next())
            {
                if title == "T3 Code" || title.starts_with("T3 Code (") {
                    return true;
                }
                break;
            }
            if body.len() >= 64 * 1024 {
                break;
            }
        }
    }

    // The web shell can be unavailable briefly while T3 is starting, while
    // the MCP endpoint already provides a stable identity through its OAuth
    // challenge. This also handles T3 releases that change the page title.
    let mcp_url = format!("{}/mcp", base_url.trim_end_matches('/'));
    let Ok(response) = client.get(mcp_url).send().await else {
        return false;
    };
    let challenge = response
        .headers()
        .get(reqwest::header::WWW_AUTHENTICATE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    challenge.contains("oauth-protected-resource") && challenge.contains("/mcp")
}

fn managed_command_matches(command: &str, executable: &str) -> bool {
    let command = command.trim();
    let remainder = command
        .strip_prefix(executable)
        .or_else(|| command.strip_prefix(&format!("\"{executable}\"")));
    remainder.is_some_and(|args| {
        if !args.starts_with(char::is_whitespace) {
            return false;
        }
        let args = args.split_whitespace().collect::<Vec<_>>();
        args == ["serve", "--host", "127.0.0.1", "--port", "3773"]
    })
}

#[derive(Debug, Deserialize)]
struct ActiveRelease {
    version: String,
}

fn normalize_driver(driver: &str) -> AppResult<&'static str> {
    match driver
        .trim()
        .to_ascii_lowercase()
        .replace('_', "-")
        .as_str()
    {
        "codex" => Ok("codex"),
        "claude" | "claude-code" => Ok("claude"),
        "opencode" | "open-code" => Ok("opencode"),
        "kiro" | "kiro-cli" => Ok("kiro"),
        "pi" => Ok("pi"),
        "muse" | "muse-code" => Ok("muse"),
        "fx" => Ok("fx"),
        value => Err(AppError::BadRequest(format!(
            "unsupported coding agent '{value}'"
        ))),
    }
}

fn find_vendor(driver: &'static str) -> AppResult<&'static VendorSpec> {
    VENDORS
        .iter()
        .find(|vendor| vendor.driver_kind == driver)
        .ok_or_else(|| AppError::BadRequest(format!("unsupported coding agent '{driver}'")))
}

fn install_shell_command(
    unix: &'static str,
    windows: Option<&'static str>,
) -> AppResult<(PathBuf, Vec<String>)> {
    #[cfg(windows)]
    {
        let script = windows.ok_or_else(|| {
            AppError::BadRequest(
                "automatic installation is not supported on Windows for this provider".to_string(),
            )
        })?;
        Ok((
            PathBuf::from("powershell"),
            vec![
                "-NoProfile".to_string(),
                "-NonInteractive".to_string(),
                "-ExecutionPolicy".to_string(),
                "Bypass".to_string(),
                "-Command".to_string(),
                script.to_string(),
            ],
        ))
    }
    #[cfg(not(windows))]
    {
        let _ = windows;
        Ok((
            PathBuf::from("/bin/sh"),
            vec!["-c".to_string(), unix.to_string()],
        ))
    }
}

fn npm_owns_codex(active: &Path, root: &Path) -> bool {
    let Ok(active) = active.canonicalize() else {
        return false;
    };
    let package = root.join("@openai/codex");
    if cfg!(windows)
        && package.join("package.json").is_file()
        && let Some(prefix) = root.parent().and_then(|path| path.canonicalize().ok())
        && active.parent() == Some(prefix.as_path())
    {
        return true;
    }
    package
        .canonicalize()
        .is_ok_and(|dir| active.starts_with(dir))
}

fn parse_login_state(driver: &str, probe: &ProbeOutput) -> (String, Option<String>) {
    let output = format!("{}\n{}", probe.stdout, probe.stderr);
    let lower = output.to_ascii_lowercase();
    match driver {
        "codex" => {
            if lower.contains("not logged in")
                || lower.contains("not authenticated")
                || lower.contains("no api key")
                || lower.contains("run `codex login`")
            {
                return ("signed_out".to_string(), None);
            }
            if probe.success
                && (lower.contains("logged in")
                    || lower.contains("api key configured")
                    || lower.contains("chatgpt")
                    || lower.contains("authenticated"))
            {
                return ("signed_in".to_string(), None);
            }
            ("unknown".to_string(), None)
        }
        "claude" => {
            let json = output
                .find('{')
                .and_then(|start| output.rfind('}').map(|end| &output[start..=end]));
            if let Some(json) = json
                && let Ok(value) = serde_json::from_str::<serde_json::Value>(json)
                && let Some(logged_in) = value.get("loggedIn").and_then(serde_json::Value::as_bool)
            {
                return (
                    if logged_in {
                        "signed_in".to_string()
                    } else {
                        "signed_out".to_string()
                    },
                    None,
                );
            }
            ("unknown".to_string(), None)
        }
        "opencode" => {
            if !probe.success {
                return ("unknown".to_string(), None);
            }
            if lower.contains("0 credentials") {
                return ("signed_out".to_string(), None);
            }
            if lower.contains("credential") || lower.contains("provider") {
                return ("signed_in".to_string(), None);
            }
            ("unknown".to_string(), None)
        }
        _ => ("unknown".to_string(), None),
    }
}

fn first_line(primary: &str, fallback: &str) -> String {
    primary
        .lines()
        .chain(fallback.lines())
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| truncate_text(line, 200))
        .unwrap_or_default()
}

fn truncate_text(value: &str, max_chars: usize) -> String {
    let mut result = String::new();
    for character in value.chars().take(max_chars) {
        result.push(character);
    }
    if value.chars().count() > max_chars {
        result.push_str("...");
    }
    result
}

fn is_safe_version(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '+')
        })
}

fn parse_pairing_info(text: &str) -> (Option<String>, Option<String>) {
    let mut pairing_url = None;
    let mut pairing_token = None;
    for line in text.lines().rev() {
        let line = line.trim();
        if line.contains("] starting ") || line == "T3 Code server is ready." {
            break;
        }
        if pairing_url.is_none()
            && let Some(value) = line.strip_prefix("Pairing URL:")
        {
            let value = value.trim();
            if value.starts_with("http://") || value.starts_with("https://") {
                pairing_url = Some(value.to_string());
            }
            continue;
        }
        if pairing_token.is_none()
            && let Some(value) = line.strip_prefix("Token:")
        {
            let value = value.trim();
            if !value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_whitespace) {
                pairing_token = Some(value.to_string());
            }
        }
    }
    if let Some(url) = pairing_url.as_deref()
        && let Some((_, token)) = url.split_once("#token=")
        && !token.is_empty()
    {
        pairing_token = Some(token.to_string());
    }
    (pairing_url, pairing_token)
}

fn provider_version(line: &str) -> Option<semver::Version> {
    line.split_whitespace()
        .find_map(|part| semver::Version::parse(part.trim_start_matches(['v', 'V'])).ok())
}

fn provider_update_available(current: Option<semver::Version>, latest: Option<&str>) -> bool {
    current
        .zip(latest.and_then(provider_version))
        .is_some_and(|(current, latest)| current.cmp_precedence(&latest).is_lt())
}

fn parse_provider_release(body: &str) -> Option<String> {
    let metadata = serde_json::from_str::<serde_json::Value>(body).ok();
    let version = match &metadata {
        Some(value) => value
            .get("version")
            .or_else(|| value.get("tag_name"))?
            .as_str()?,
        None => body.trim(),
    };
    let version = version.strip_prefix("rust-").unwrap_or(version);
    semver::Version::parse(version.trim_start_matches('v'))
        .ok()
        .map(|v| v.to_string())
}

async fn fetch_provider_release(url: &str) -> Option<String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent("WeiAgent")
        .build()
        .ok()?;
    let response = client.get(url).send().await.ok()?.error_for_status().ok()?;
    parse_provider_release(&response.text().await.ok()?)
}

fn parse_version(value: &str) -> Option<(u64, u64, u64, bool)> {
    let token = value.split_whitespace().find(|part| {
        part.trim_start_matches(['v', 'V'])
            .chars()
            .next()
            .is_some_and(|character| character.is_ascii_digit())
    })?;
    let token = token.trim_start_matches(['v', 'V']);
    let core = token.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch, token.contains('-')))
}

fn semantic_version(value: &str) -> Option<semver::Version> {
    value.split_whitespace().find_map(|token| {
        let token = token.trim_start_matches(['v', 'V']);
        semver::Version::parse(token).ok().or_else(|| {
            let (major, minor, patch, _) = parse_version(token)?;
            (!token.contains(['-', '+'])).then(|| semver::Version::new(major, minor, patch))
        })
    })
}

fn compare_versions(left: &str, right: &str) -> std::cmp::Ordering {
    semantic_version(left)
        .cmp(&semantic_version(right))
        .then_with(|| left.cmp(right))
}

fn version_is_older(current: &str, latest: &str) -> bool {
    semantic_version(current)
        .zip(semantic_version(latest))
        .is_some_and(|(current, latest)| current < latest)
}

fn install_hint() -> String {
    #[cfg(windows)]
    {
        "irm https://t3.codes/install.ps1 | iex".to_string()
    }
    #[cfg(not(windows))]
    {
        "curl -fsSL https://t3.codes/install.sh | sh".to_string()
    }
}

fn executable_name(name: &str) -> String {
    #[cfg(windows)]
    {
        if name.ends_with(".exe") {
            name.to_string()
        } else {
            format!("{name}.exe")
        }
    }
    #[cfg(not(windows))]
    {
        name.to_string()
    }
}

fn executable_names(name: &str) -> Vec<String> {
    #[cfg(windows)]
    {
        if Path::new(name).extension().is_some() {
            return vec![name.to_string()];
        }
        vec![
            format!("{name}.exe"),
            format!("{name}.cmd"),
            format!("{name}.bat"),
            name.to_string(),
        ]
    }
    #[cfg(not(windows))]
    {
        vec![name.to_string()]
    }
}

fn codex_binary_name() -> String {
    executable_name("codex")
}

fn codex_platform_dir() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("macos-aarch64"),
        ("macos", "x86_64") => Some("macos-x86_64"),
        ("linux", "x86_64") => Some("linux-x86_64"),
        ("linux", "aarch64") => Some("linux-aarch64"),
        ("windows", "x86_64") => Some("windows-x86_64"),
        ("windows", "aarch64") => Some("windows-aarch64"),
        _ => None,
    }
}

fn append_log_header(path: &Path, message: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(file, "\n[{}] {message}", Utc::now().to_rfc3339())
}

fn read_log_tail_sync(path: &Path, limit: usize) -> String {
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(_) => return String::new(),
    };
    let mut buffer = Vec::new();
    let _ = file.read_to_end(&mut buffer);
    if buffer.len() > MAX_LOG_BYTES {
        buffer = buffer[buffer.len() - MAX_LOG_BYTES..].to_vec();
    }
    let text = String::from_utf8_lossy(&buffer);
    text.lines()
        .rev()
        .take(limit)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn runtime_probe_recognizes_t3_and_rejects_unrelated_http_listeners() {
        for (body, expected) in [
            ("<html><title>T3 Code (Beta)</title></html>", true),
            ("<html><title>Other app</title></html>", false),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let app = axum::Router::new().route(
                "/",
                axum::routing::get(move || async move { axum::response::Html(body) }),
            );
            let server = tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap();
            });
            assert_eq!(probe_t3_http(&url).await, expected);
            server.abort();
        }
    }

    #[test]
    fn persisted_process_must_match_the_managed_executable_and_arguments() {
        let executable = "/Applications/T3 Code/t3";
        assert!(managed_command_matches(
            "/Applications/T3 Code/t3 serve --host 127.0.0.1 --port 3773",
            executable
        ));
        assert!(managed_command_matches(
            "\"/Applications/T3 Code/t3\" serve --host 127.0.0.1 --port 3773",
            executable
        ));
        for command in [
            "/tmp/t3-helper serve --host 127.0.0.1 --port 3773",
            "/Applications/T3 Code/t3serve --host 127.0.0.1 --port 3773",
            "/Applications/T3 Code/t3 serve --port 4000",
        ] {
            assert!(!managed_command_matches(command, executable));
        }
    }

    #[test]
    fn managed_versions_and_prereleases_follow_semantic_order() {
        let mut versions = ["1.9.0", "1.10.0", "1.10.0-beta.2", "1.10.0-beta.10"];
        versions.sort_by(|a, b| compare_versions(a, b));
        assert_eq!(
            versions,
            ["1.9.0", "1.10.0-beta.2", "1.10.0-beta.10", "1.10.0"]
        );
        assert!(version_is_older("t3 v0.1.15-beta.2", "v0.1.15-beta.10"));
    }

    #[test]
    fn pairing_info_does_not_leak_from_previous_launch() {
        let old = "Token: OLD\nPairing URL: http://127.0.0.1:3773/pair#token=OLD\n";
        assert_eq!(
            parse_pairing_info(&format!("{old}[now] starting /bin/t3 serve\n")),
            (None, None)
        );
        assert_eq!(
            parse_pairing_info(&format!(
                "{old}T3 Code server is ready.\nPairing URL: http://127.0.0.1:3773/pair#token=NEW\n"
            ))
            .1,
            Some("NEW".into())
        );
    }

    #[test]
    fn parses_codex_login_states() {
        let signed_in = ProbeOutput {
            success: true,
            stdout: "Logged in using ChatGPT".to_string(),
            stderr: String::new(),
        };
        assert_eq!(
            parse_login_state("codex", &signed_in),
            ("signed_in".to_string(), None)
        );
        let api_key = ProbeOutput {
            success: true,
            stdout: "API key configured - sk-1234".to_string(),
            stderr: String::new(),
        };
        let (state, detail) = parse_login_state("codex", &api_key);
        assert_eq!(state, "signed_in");
        assert!(detail.is_none());
        let signed_out = ProbeOutput {
            success: false,
            stdout: "Not logged in".to_string(),
            stderr: String::new(),
        };
        assert_eq!(
            parse_login_state("codex", &signed_out),
            ("signed_out".to_string(), None)
        );
    }

    #[test]
    fn parses_claude_json_login_status() {
        let probe = ProbeOutput {
            success: true,
            stdout: r#"{"loggedIn":true,"authMethod":"claude.ai"}"#.to_string(),
            stderr: String::new(),
        };
        assert_eq!(
            parse_login_state("claude", &probe),
            ("signed_in".to_string(), None)
        );
    }

    #[test]
    fn rejects_unsafe_managed_versions() {
        assert!(is_safe_version("0.166.0"));
        assert!(is_safe_version("1.0.0-beta.1"));
        assert!(!is_safe_version("../escape"));
        assert!(!is_safe_version(""));
    }

    #[test]
    fn parses_latest_pairing_info_from_runtime_log() {
        let log = "T3 Code server is ready.\nConnection string: http://127.0.0.1:3773\nToken: OLDTOKEN\nPairing URL: http://127.0.0.1:3773/pair#token=OLDTOKEN\n...\nT3 Code server is ready.\nConnection string: http://127.0.0.1:3773\nToken: NEWTOKEN\nPairing URL: http://127.0.0.1:3773/pair#token=NEWTOKEN\n";
        assert_eq!(
            parse_pairing_info(log),
            (
                Some("http://127.0.0.1:3773/pair#token=NEWTOKEN".to_string()),
                Some("NEWTOKEN".to_string())
            )
        );
    }

    #[test]
    fn ignores_missing_pairing_info() {
        assert_eq!(
            parse_pairing_info("T3 Code server is ready.\n"),
            (None, None)
        );
    }

    #[test]
    fn derives_pairing_token_from_url_when_needed() {
        assert_eq!(
            parse_pairing_info("Pairing URL: http://127.0.0.1:3773/pair#token=ABC123\n"),
            (
                Some("http://127.0.0.1:3773/pair#token=ABC123".to_string()),
                Some("ABC123".to_string())
            )
        );
    }

    #[test]
    fn parses_t3_version_output() {
        assert_eq!(parse_version("t3 v0.1.15"), Some((0, 1, 15, false)));
        assert_eq!(parse_version("v0.1.15"), Some((0, 1, 15, false)));
        assert_eq!(parse_version("0.1.15-beta.2"), Some((0, 1, 15, true)));
        assert_eq!(parse_version("t3"), None);
    }

    #[test]
    fn compares_t3_versions() {
        assert!(version_is_older("t3 v0.1.14", "v0.1.15"));
        assert!(version_is_older("t3 v0.1.15", "v0.2.0"));
        assert!(!version_is_older("t3 v0.1.15", "v0.1.15"));
        assert!(!version_is_older("t3 v0.2.0", "v0.1.15"));
        assert!(version_is_older("t3 v0.1.15-beta.1", "v0.1.15"));
        assert!(!version_is_older("t3 v0.1.15", "v0.1.15-beta.1"));
    }

    #[test]
    fn normalizes_provider_names() {
        assert_eq!(normalize_driver("claude-code").unwrap(), "claude");
        assert_eq!(normalize_driver("codex").unwrap(), "codex");
        assert_eq!(normalize_driver("kiro-cli").unwrap(), "kiro");
        assert_eq!(normalize_driver("muse-code").unwrap(), "muse");
        assert_eq!(normalize_driver("pi").unwrap(), "pi");
        assert_eq!(normalize_driver("fx").unwrap(), "fx");
        assert!(normalize_driver("unknown").is_err());
    }

    #[test]
    fn provider_updates_require_a_confirmed_newer_release() {
        let current = || provider_version("codex-cli 0.180.0");
        for version in [
            None,
            Some("invalid"),
            Some("0.179.0"),
            Some("0.180.0"),
            Some("0.180.0+build.2"),
        ] {
            assert!(!provider_update_available(current(), version));
        }
        assert!(!provider_update_available(
            provider_version("error 403"),
            Some("1.0.0")
        ));
        assert!(provider_update_available(current(), Some("0.181.0")));
        assert!(provider_update_available(
            provider_version("v1.0.0-rc.1"),
            Some("1.0.0")
        ));
        assert_eq!(
            parse_provider_release(r#"{"tag_name":"rust-v0.180.0"}"#).as_deref(),
            Some("0.180.0")
        );
        assert_eq!(
            parse_provider_release(r#"{"version":"3.14.0"}"#).as_deref(),
            Some("3.14.0")
        );
        assert_eq!(
            parse_provider_release("v0.0.21\n").as_deref(),
            Some("0.0.21")
        );
        assert!(parse_provider_release("503 Service unavailable").is_none());
    }

    #[tokio::test]
    async fn provider_release_is_looked_up_once_in_background() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let count = Arc::new(AtomicUsize::new(0));
        let requests = count.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/latest", listener.local_addr().unwrap());
        let app = axum::Router::new().route(
            "/latest",
            axum::routing::get(move || {
                requests.fetch_add(1, Ordering::Relaxed);
                async { r#"{"version":"1.2.3"}"# }
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let tmp = tempfile::tempdir().unwrap();
        let manager = CodingAgentRuntimeManager::new(tmp.path()).unwrap();
        assert_eq!(manager.provider_release(url.clone()).await, None);
        let version = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let Some(version) = manager.provider_release(url.clone()).await {
                    break version;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(version, "1.2.3");
        assert_eq!(manager.provider_release(url).await, Some(version));
        assert_eq!(count.load(Ordering::Relaxed), 1);
        server.abort();
    }

    #[cfg(unix)]
    #[test]
    fn standalone_codex_updates_the_selected_launcher_even_with_an_npm_copy() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let manager = CodingAgentRuntimeManager::new(tmp.path()).unwrap();
        let vendor = find_vendor("codex").unwrap();
        let release = tmp
            .path()
            .join(".codex/packages/standalone/releases/0.177.1/bin");
        let root = tmp.path().join("node_modules");
        let package = root.join("@openai/codex/bin");
        std::fs::create_dir_all(&release).unwrap();
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(release.join("codex"), "").unwrap();
        std::fs::write(package.join("codex.js"), "").unwrap();
        let launcher = tmp.path().join("codex");
        symlink(release.join("codex"), &launcher).unwrap();
        let installed = (launcher.clone(), "path");
        let spec = vendor.install_spec(Some(&installed));
        assert!(manager.install_supported(spec));
        assert_eq!(manager.install_hint(spec), "codex update");
        let (program, args) = manager
            .provider_install_command(spec, Some(&installed))
            .unwrap();
        assert_eq!(program, launcher);
        assert_eq!(args, ["update"]);
        assert!(!npm_owns_codex(&launcher, &root));
        let npm_cli = tmp.path().join("npm-codex");
        symlink(package.join("codex.js"), &npm_cli).unwrap();
        assert!(npm_owns_codex(&npm_cli, &root));
        assert!(!npm_owns_codex(
            &npm_cli,
            &tmp.path().join("other/node_modules")
        ));
        assert!(matches!(
            vendor.install_spec(Some(&(npm_cli, "path"))),
            InstallSpec::Npm(_)
        ));
    }

    #[test]
    fn codex_install_and_managed_update_use_different_installers() {
        let vendor = find_vendor("codex").unwrap();
        assert!(matches!(
            vendor.install_spec(None),
            InstallSpec::Npm("@openai/codex@latest")
        ));
        for source in ["t3_managed", "vscode"] {
            assert!(matches!(
                vendor.install_spec(Some(&(PathBuf::from("codex"), source))),
                InstallSpec::Manual(_)
            ));
        }
    }

    #[test]
    fn every_vendor_has_install_and_sign_in_metadata() {
        for vendor in &VENDORS {
            assert!(!vendor.display_name.is_empty(), "{}", vendor.driver_kind);
            assert!(!vendor.login_command.is_empty(), "{}", vendor.driver_kind);
            assert!(
                matches!(
                    vendor.install,
                    InstallSpec::Npm(_) | InstallSpec::Shell { .. } | InstallSpec::Manual(_)
                ),
                "{}",
                vendor.driver_kind
            );
        }
        let codex = find_vendor("codex").unwrap();
        assert_eq!(codex.login_args, Some(&["login"][..]));
        assert_eq!(codex.logout_args, Some(&["logout"][..]));
        assert_eq!(find_vendor("pi").unwrap().login_args, None);
    }

    #[cfg(not(windows))]
    #[test]
    fn builds_shell_install_commands_on_unix() {
        let (program, args) = install_shell_command("echo hi", None).unwrap();
        assert_eq!(program, PathBuf::from("/bin/sh"));
        assert_eq!(args, vec!["-c".to_string(), "echo hi".to_string()]);
    }
}
