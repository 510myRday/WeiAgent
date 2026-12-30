mod app;
mod cli;
mod config;
mod domain;
mod error;
mod fsutil;
mod http_client;
mod image_util;
mod llm;
mod skills;
mod storage;
#[cfg(test)]
mod test_support;
mod textutil;
mod tools;

use std::{io::ErrorKind, process::Stdio, sync::Arc};

use app::{ApiSecurity, AppState, build_router, build_router_dev};
use clap::Parser;
use config::{
    AppConfig, acquire_service_instance, log_level_filter, remove_runtime_api_token,
    write_runtime_api_token,
};
use error::{AppError, AppResult};
use llm::registry::DefaultLlmRegistry;
use storage::{LlmLogger, Store};
use tokio::{
    net::TcpListener,
    process::{Child, Command},
};

#[tokio::main]
async fn main() -> AppResult<()> {
    let cli = cli::Cli::parse();
    if !cli.is_server_command() {
        return cli.run().await;
    }

    let is_dev = cli.is_dev();
    cli.apply_server_environment()?;
    let config = AppConfig::load(is_dev).await?;

    let mut settings = config.settings.clone();
    cli.apply_settings(&mut settings)?;
    config::validate_settings(&settings)?;
    let config = AppConfig { settings, ..config };

    let log_filter = format!(
        "{},html5ever=error",
        log_level_filter(&config.settings.log_level)
    );
    tracing_subscriber::fmt().with_env_filter(log_filter).init();

    let addr = config.socket_addr()?;
    let _instance_guard = acquire_service_instance(
        &config.data_dir,
        addr,
        if is_dev { "development" } else { "production" },
    )
    .await?;
    let listener = TcpListener::bind(addr).await.map_err(|error| {
        if error.kind() == ErrorKind::AddrInUse {
            AppError::AddressInUse(addr)
        } else {
            AppError::Storage(error)
        }
    })?;
    let api_security = Arc::new(ApiSecurity::new(addr, is_dev));
    write_runtime_api_token(&config.data_dir, api_security.token()).await?;
    // Commands launched through the built-in terminal should target this exact
    // service instance instead of guessing between development and production
    // data directories.
    unsafe {
        std::env::set_var("WEIAGENT_API_TOKEN", api_security.token());
        std::env::set_var("WEIAGENT_DATA_DIR", &config.data_dir);
        std::env::set_var("WEIAGENT_SERVER_URL", format!("http://{addr}"));
    }
    let store = Arc::new(Store::new(&config.data_dir).await?);
    let database = store.database();
    let tool_defaults = store.read_tool_defaults().await?;
    if tool_defaults.evidence_storage.enabled
        && let Err(error) = tools::web_search::evidence::cleanup_evidence_store(
            &config.data_dir,
            &tool_defaults.evidence_storage,
        )
        .await
    {
        tracing::warn!(error = %error, "failed to clean evidence store during startup");
    }
    let llm_logger = Arc::new(LlmLogger::with_database(
        database.clone(),
        config.settings.llm_log_enabled,
    )?);
    let llm_registry =
        Arc::new(DefaultLlmRegistry::new(llm_logger.clone()).with_chatgpt(store.chatgpt.clone()));
    let approval_manager = Arc::new(tools::approval::ApprovalManager::new());
    let environment_runtime = Arc::new(tools::runtime::EnvironmentRuntimeManager::new(
        &config.data_dir,
    )?);
    let environment_status = environment_runtime.initialize().await?;
    tracing::info!(
        components = environment_status.components.len(),
        "Local environment status"
    );
    let coding_agent_runtime = Arc::new(
        tools::coding_agent_runtime::CodingAgentRuntimeManager::new(&config.data_dir)?,
    );
    // T3 Code is a local companion service. Keep it available whenever its
    // executable is installed, while leaving installation itself user-driven.
    // The task is detached so a slow T3 startup never prevents WeiAgent from
    // serving its own API.
    let coding_agent_runtime_startup = coding_agent_runtime.clone();
    tokio::spawn(async move {
        if let Err(error) = coding_agent_runtime_startup.start().await {
            tracing::warn!(error = %error, "failed to start T3 Code automatically");
        }
    });
    let terminal_manager = tools::terminal::TerminalManager::new(environment_runtime.clone());
    let terminal_cleanup = tokio::spawn(terminal_manager.clone().cleanup_loop());
    let tool_registry = Arc::new(tools::registry::ToolRegistry::with_builtin_tools());
    let mcp_manager = Arc::new(tools::mcp::McpManager::new(
        store.clone(),
        environment_runtime.clone(),
    ));
    let mcp_cleanup = tokio::spawn(mcp_manager.clone().cleanup_loop());
    mcp_manager.load_cached().await?;
    let skill_manager = Arc::new(skills::SkillManager::new(store.clone()).await?);
    let skill_monitor = skill_manager.clone().start_monitor();
    let state = AppState {
        api_security: api_security.clone(),
        store,
        llm_registry,
        llm_logger: llm_logger.clone(),
        terminal_manager,
        approval_manager,
        environment_runtime,
        coding_agent_runtime,
        tool_registry,
        mcp_manager,
        skill_manager,
        run_manager: Arc::new(app::RunManager::new()),
    };
    let scheduler = app::scheduler::start(state.clone());
    let coding_worker = app::delegations::start(state.clone());
    let group_worker = app::groups::start(state.clone());
    let channel_worker = app::channels::start(state.clone());
    let app = if is_dev {
        build_router_dev(state.clone())
    } else {
        build_router(state.clone())
    };
    let _vite_child = if is_dev {
        Some(start_vite_dev_server(api_security.token()).await?)
    } else {
        None
    };

    tracing::info!(data_dir = %config.data_dir.display(), "WeiAgent data directory");
    tracing::info!(terminal_workspace_dir = %config.terminal_workspace_dir.display(), "WeiAgent terminal workspace directory");
    tracing::info!("WeiAgent listening on http://{addr}");
    if is_dev {
        tracing::info!("WeiAgent dev frontend listening on http://127.0.0.1:5173");
    }
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    app::channels::notify_shutdown(&state).await;
    scheduler.abort();
    group_worker.abort();
    coding_worker.abort();
    let _ = coding_worker.await;
    channel_worker.abort();
    skill_monitor.abort();
    mcp_cleanup.abort();
    terminal_cleanup.abort();
    state.run_manager.cancel_all_and_wait().await?;
    state.terminal_manager.stop_all().await;
    llm_logger.shutdown().await?;
    tracing::info!(
        failed_writes = llm_logger.failed_write_count(),
        "LLM logger stopped"
    );
    database.shutdown().await?;
    remove_runtime_api_token(&config.data_dir).await?;

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
    }
}

async fn start_vite_dev_server(api_token: &str) -> AppResult<Child> {
    tracing::info!("starting Vite dev server...");
    Ok(Command::new("node")
        .args(["node_modules/vite/bin/vite.js"])
        .current_dir("frontend")
        .env("VITE_WEIAGENT_API_TOKEN", api_token)
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()?)
}
