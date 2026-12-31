use chrono::Utc;
use rusqlite::params;
use uuid::Uuid;

use super::*;
use crate::domain::agents::UpdateAgentWorkspaceRequest;
use crate::domain::{
    AgentToolsOverrides, ApiKeyStrategy, ChatMessage, ChatMessageStatus, ChatRole,
    ChatShortcutAction, ChatShortcutKind, ChatSystemEvent, CodingAgentRuntimeMode,
    CodingAgentThreadBinding, ContextCheckpoint, ContextCompactionEvent, ContextCompactionSource,
    CreateAgentRequest, CreateConversationRequest, CreateModelProviderRequest, ImageAttachment,
    ImageGenerationToolConfig, ImageGenerationToolOverrides, ImageSource, ModelConfig, ModelUsage,
    ProviderType, TokenUsage, UpdateAgentProfileRequest, UpdateAgentRequest,
    UpdateConversationRequest, UpdateModelProviderRequest,
};

use crate::test_support::provider_request;

fn tool_table_names(conn: &rusqlite::Connection) -> Vec<String> {
    let mut stmt = conn
        .prepare(
            "SELECT name FROM sqlite_master
             WHERE type = 'table'
               AND (name LIKE 'tool_%' OR name = 'task_plans')
             ORDER BY name",
        )
        .unwrap();
    stmt.query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
}

fn image_provider_request(name: &str, model: &str) -> CreateModelProviderRequest {
    CreateModelProviderRequest {
        provider_type: ProviderType::OpenAiImages,
        name: name.to_string(),
        base_url: "https://example.test/v1".to_string(),
        api_keys: vec!["sk-image".to_string()],
        api_key_labels: vec![],
        key_strategy: Default::default(),
        models: vec![model.to_string()],
        model_configs: Vec::new(),
        extra_body: serde_json::Value::Null,
        prompt_cache: Default::default(),
        cache_capabilities: None,
        proxy_url: None,
        image_generation_url: None,
        image_edit_url: None,
    }
}

#[tokio::test]
async fn initializes_settings_and_database() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();

    let settings = store.read_settings().await.unwrap();
    assert_eq!(settings.host, "127.0.0.1");
    assert!(temp_dir.path().join("settings.json").exists());
    assert!(temp_dir.path().join("weiagent.db").exists());
    assert!(store.list_model_providers().await.unwrap().is_empty());
    let defaults = store.read_tool_defaults().await.unwrap();
    assert_eq!(
        defaults.max_llm_iterations,
        crate::domain::tools::DEFAULT_MAX_LLM_ITERATIONS
    );
    assert!(defaults.terminal.enabled);
    assert!(defaults.web_search.enabled);
    assert!(defaults.task_planning.enabled);
    // Legacy storage remains populated, but the obsolete switch is absent from API JSON.
    assert!(defaults.task_memory.enabled);
    assert!(
        serde_json::to_value(&defaults)
            .unwrap()
            .get("task_memory")
            .is_none()
    );
    assert_eq!(
        defaults.task_planning.progress_interval,
        crate::domain::tools::DEFAULT_TASK_PLAN_PROGRESS_INTERVAL
    );
    assert_eq!(
        defaults
            .web_search
            .sources
            .iter()
            .filter(|source| source.enabled)
            .map(|source| source.id.as_str())
            .collect::<Vec<_>>(),
        vec!["keenable", "jina", "firecrawl"]
    );
    let conn = db::open_data_dir(temp_dir.path()).unwrap();
    let default_rows: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM tool_settings WHERE scope_type = 'default'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(default_rows, 1);
    let migration_versions = conn
        .prepare("SELECT version FROM app_schema_migrations ORDER BY version")
        .unwrap()
        .query_map([], |row| row.get::<_, i64>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        migration_versions,
        (1..=migrations::LATEST_SCHEMA_VERSION).collect::<Vec<_>>()
    );
    assert_eq!(
        tool_table_names(&conn),
        vec![
            "task_plans",
            "tool_mcp_agent_baselines",
            "tool_mcp_agent_seen_servers",
            "tool_mcp_agent_seen_tools",
            "tool_mcp_agent_servers",
            "tool_mcp_agent_tools",
            "tool_mcp_servers",
            "tool_mcp_tools",
            "tool_settings",
            "tool_terminal_approval_grants",
            "tool_web_search_agent_sources",
            "tool_web_search_api_keys",
            "tool_web_search_sources",
        ]
    );
}

#[test]
fn startup_migration_removes_legacy_stream_payloads() {
    let temp_dir = tempfile::tempdir().unwrap();
    let conn = db::open_data_dir(temp_dir.path()).unwrap();
    let stream_id = Uuid::new_v4().to_string();
    let regular_id = Uuid::new_v4().to_string();
    let now = Utc::now();

    for id in [&stream_id, &regular_id] {
        conn.execute(
            "INSERT INTO llm_requests (
                id, created_at, created_at_ms, agent_name, provider_name, model_id, has_payload
             ) VALUES (?1, ?2, ?3, 'Agent', 'Provider', 'model', 1)",
            params![id, now.to_rfc3339(), now.timestamp_millis()],
        )
        .unwrap();
    }
    conn.execute(
        "INSERT INTO llm_payloads (request_id, raw_request, raw_response)
         VALUES (?1, '', ?2)",
        params![
            stream_id,
            "data: {\"choices\":[{\"delta\":{\"content\":\"old\"}}]}\ndata: [DONE]"
        ],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO llm_payloads (request_id, raw_request, raw_response)
         VALUES (?1, '', ?2)",
        params![
            regular_id,
            "{\"choices\":[{\"message\":{\"content\":\"keep\"}}]}"
        ],
    )
    .unwrap();
    conn.execute("DELETE FROM app_schema_migrations WHERE version = 26", [])
        .unwrap();
    drop(conn);

    let conn = db::open_data_dir(temp_dir.path()).unwrap();
    let stream_payload_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM llm_payloads WHERE request_id = ?1",
            [&stream_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stream_payload_count, 0);
    assert_eq!(
        conn.query_row(
            "SELECT has_payload FROM llm_requests WHERE id = ?1",
            [&stream_id],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        0
    );
    assert_eq!(
        conn.query_row(
            "SELECT raw_response FROM llm_payloads WHERE request_id = ?1",
            [&regular_id],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "{\"choices\":[{\"message\":{\"content\":\"keep\"}}]}"
    );
}

#[tokio::test]
async fn upgrades_legacy_task_plans_before_creating_active_indexes() {
    let temp_dir = tempfile::tempdir().unwrap();
    let conversation_id = Uuid::new_v4();
    let planning_id = Uuid::new_v4();
    let now = Utc::now().to_rfc3339();
    let conn = db::open_data_dir(temp_dir.path()).unwrap();
    conn.execute_batch(
        "CREATE TABLE task_plans (
            conversation_id TEXT PRIMARY KEY NOT NULL,
            planning_id TEXT NOT NULL UNIQUE,
            explanation TEXT,
            plan_json TEXT NOT NULL
                CHECK (json_valid(plan_json) AND json_type(plan_json) = 'array'),
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        ) WITHOUT ROWID;",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO task_plans (
            conversation_id, planning_id, explanation, plan_json, created_at, updated_at
         ) VALUES (?1, ?2, 'Legacy plan', ?3, ?4, ?4)",
        params![
            conversation_id.to_string(),
            planning_id.to_string(),
            r#"[{"step":"Legacy task","status":"pending"}]"#,
            now,
        ],
    )
    .unwrap();
    drop(conn);

    let _store = Store::new(temp_dir.path()).await.unwrap();
    let conn = db::open_data_dir(temp_dir.path()).unwrap();
    let columns = conn
        .prepare("PRAGMA table_info(task_plans)")
        .unwrap()
        .query_map([], |row| row.get::<_, String>(1))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(columns.iter().any(|column| column == "active"));
    assert_eq!(
        conn.query_row(
            "SELECT active FROM task_plans WHERE planning_id = ?1",
            [planning_id.to_string()],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        1
    );
    assert!(
        conn.query_row(
            "SELECT 1 FROM sqlite_master
             WHERE type = 'index' AND name = 'idx_task_plans_one_active_conversation'",
            [],
            |_| Ok(()),
        )
        .is_ok()
    );
}

#[test]
fn upgrades_v3_messages_with_response_items_column() {
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE app_schema_migrations (
            version INTEGER PRIMARY KEY NOT NULL,
            name TEXT NOT NULL,
            applied_at TEXT NOT NULL
         );
         INSERT INTO app_schema_migrations (version, name, applied_at)
         VALUES (3, 'conversations_sqlite_v3', '2026-01-01T00:00:00Z');
         CREATE TABLE conversation_messages (
            seq INTEGER PRIMARY KEY,
            reasoning_content TEXT
         );",
    )
    .unwrap();

    conversation_db::migrate_conversations(&mut conn).unwrap();

    let columns = conn
        .prepare("PRAGMA table_info(conversation_messages)")
        .unwrap()
        .query_map([], |row| row.get::<_, String>(1))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(
        columns
            .iter()
            .any(|name| name == "openai_response_items_json")
    );
    let applied: bool = conn
        .query_row(
            "SELECT EXISTS(
                SELECT 1 FROM app_schema_migrations WHERE version = 4
             )",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(applied);
}

#[tokio::test]
async fn repairs_key_status_slots_to_match_saved_keys() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let mut defaults = store.read_tool_defaults().await.unwrap();
    let source = defaults
        .web_search
        .sources
        .iter_mut()
        .find(|source| source.id == "firecrawl")
        .unwrap();
    source.api_keys = vec!["key-a".to_string(), "key-b".to_string()];
    source.key_statuses = vec![
        Some(crate::domain::WebSearchKeyStatusRecord {
            status: "normal".to_string(),
            detail: "a".to_string(),
            checked_at: Utc::now().to_rfc3339(),
        }),
        Some(crate::domain::WebSearchKeyStatusRecord {
            status: "normal".to_string(),
            detail: "b".to_string(),
            checked_at: Utc::now().to_rfc3339(),
        }),
        Some(crate::domain::WebSearchKeyStatusRecord {
            status: "error".to_string(),
            detail: "stale".to_string(),
            checked_at: Utc::now().to_rfc3339(),
        }),
    ];
    store.update_tool_defaults(defaults).await.unwrap();

    let repaired = store.read_tool_defaults().await.unwrap();
    let source = repaired
        .web_search
        .sources
        .iter()
        .find(|source| source.id == "firecrawl")
        .unwrap();
    assert_eq!(source.api_keys.len(), 2);
    assert_eq!(source.key_statuses.len(), 2);
    assert_eq!(source.key_statuses[1].as_ref().unwrap().detail, "b");
}

#[tokio::test]
async fn source_without_key_is_forced_off_but_jina_stays_available() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let mut defaults = store.read_tool_defaults().await.unwrap();
    defaults
        .web_search
        .sources
        .iter_mut()
        .find(|source| source.id == "tavily")
        .unwrap()
        .enabled = true;

    let saved = store.update_tool_defaults(defaults).await.unwrap();
    let tavily = saved
        .web_search
        .sources
        .iter()
        .find(|source| source.id == "tavily")
        .unwrap();
    let jina = saved
        .web_search
        .sources
        .iter()
        .find(|source| source.id == "jina")
        .unwrap();
    assert!(!tavily.enabled);
    assert!(jina.enabled);
    assert!(jina.api_keys.is_empty());
}

#[tokio::test]
async fn restores_missing_builtin_web_search_sources_and_preserves_existing_keys() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let mut defaults = store.read_tool_defaults().await.unwrap();
    let firecrawl = defaults
        .web_search
        .sources
        .iter_mut()
        .find(|source| source.id == "firecrawl")
        .unwrap();
    firecrawl.api_keys = vec!["fc-secret".to_string()];
    store.update_tool_defaults(defaults).await.unwrap();

    let mut client_update = store.read_tool_defaults().await.unwrap().redact_secrets();
    client_update
        .web_search
        .sources
        .retain(|source| source.id != "firecrawl");
    let updated = store.update_tool_defaults(client_update).await.unwrap();
    let firecrawl = updated
        .web_search
        .sources
        .iter()
        .find(|source| source.id == "firecrawl")
        .unwrap();
    assert_eq!(firecrawl.api_keys, vec!["fc-secret".to_string()]);

    let persisted = store.read_tool_defaults().await.unwrap();
    assert!(
        persisted
            .web_search
            .sources
            .iter()
            .any(|source| source.id == "firecrawl")
    );
}

#[tokio::test]
async fn agent_tool_overrides_inherit_global_defaults() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let agent = store
        .list_agents()
        .await
        .unwrap()
        .into_iter()
        .find(|agent| agent.is_builtin)
        .unwrap();
    let mut defaults = store.read_tool_defaults().await.unwrap();
    defaults.max_llm_iterations = 12;
    defaults.terminal.default_timeout_ms = 45_000;
    defaults.task_planning.progress_interval = 5;
    store.update_tool_defaults(defaults).await.unwrap();

    let inherited = store.read_agent_tools_settings(agent.id).await.unwrap();
    assert_eq!(inherited.effective.max_llm_iterations, 12);
    assert_eq!(inherited.effective.terminal.default_timeout_ms, 45_000);
    assert_eq!(inherited.effective.task_planning.progress_interval, 5);

    let mut overrides = inherited.overrides;
    overrides.terminal.enabled = Some(false);
    overrides.task_planning.progress_interval = Some(7);
    let updated = store
        .update_agent_tools_overrides(agent.id, overrides)
        .await
        .unwrap();
    assert!(!updated.effective.terminal.enabled);
    assert_eq!(updated.effective.max_llm_iterations, 12);
    assert_eq!(updated.effective.terminal.default_timeout_ms, 45_000);
    assert_eq!(updated.effective.task_planning.progress_interval, 7);

    let mut explicit_empty_roots = updated.overrides;
    explicit_empty_roots.terminal.allowed_cwd_roots = Some(Vec::new());
    let saved = store
        .update_agent_tools_overrides(agent.id, explicit_empty_roots)
        .await
        .unwrap();
    assert_eq!(saved.overrides.terminal.allowed_cwd_roots, Some(Vec::new()));

    let mut inherited_roots = saved.overrides;
    inherited_roots.terminal.allowed_cwd_roots = None;
    let saved = store
        .update_agent_tools_overrides(agent.id, inherited_roots)
        .await
        .unwrap();
    assert_eq!(saved.overrides.terminal.allowed_cwd_roots, None);
}

#[tokio::test]
async fn agent_web_search_source_overrides_round_trip_without_secrets() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let agent = store
        .list_agents()
        .await
        .unwrap()
        .into_iter()
        .find(|agent| agent.is_builtin)
        .unwrap();
    let mut defaults = store.read_tool_defaults().await.unwrap();
    let jina = defaults
        .web_search
        .sources
        .iter_mut()
        .find(|source| source.id == "jina")
        .unwrap();
    jina.api_keys = vec!["global-secret".to_string()];
    let jina_roles = vec![crate::domain::WebSearchSourceRole::OfficialDocs];
    store.update_tool_defaults(defaults).await.unwrap();

    let mut overrides = store
        .read_agent_tools_settings(agent.id)
        .await
        .unwrap()
        .overrides;
    overrides.web_search.source_overrides = vec![crate::domain::tools::WebSearchSourceOverrides {
        source_id: "jina".to_string(),
        enabled: Some(false),
        deep_enabled: Some(false),
        extract_enabled: Some(true),
        priority: Some(1),
        roles: Some(jina_roles.clone()),
        proxy_url: None,
        proxy_url_override: true,
    }];

    let saved = store
        .update_agent_tools_overrides(agent.id, overrides)
        .await
        .unwrap();
    let source = saved
        .effective
        .web_search
        .sources
        .iter()
        .find(|source| source.id == "jina")
        .unwrap();
    assert!(!source.enabled);
    assert!(!source.deep_enabled);
    assert!(source.extract_enabled);
    assert_eq!(source.priority, 1);
    assert_eq!(source.roles, jina_roles);
    assert_eq!(source.proxy_url, None);
    assert_eq!(source.api_keys, vec!["global-secret".to_string()]);

    let mut reset = saved.overrides;
    reset.web_search.source_overrides.clear();
    let inherited = store
        .update_agent_tools_overrides(agent.id, reset)
        .await
        .unwrap();
    let source = inherited
        .effective
        .web_search
        .sources
        .iter()
        .find(|source| source.id == "jina")
        .unwrap();
    assert!(source.enabled);
    assert!(source.deep_enabled);
    assert_eq!(source.priority, 40);
    assert_ne!(
        source.roles,
        vec![crate::domain::WebSearchSourceRole::OfficialDocs]
    );
}

#[tokio::test]
async fn web_search_attempts_update_matching_key_statuses() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let mut defaults = store.read_tool_defaults().await.unwrap();
    let source = defaults
        .web_search
        .sources
        .iter_mut()
        .find(|source| source.id == "firecrawl")
        .unwrap();
    source.api_keys = vec!["firecrawl-a".to_string(), "firecrawl-b".to_string()];
    let tavily = defaults
        .web_search
        .sources
        .iter_mut()
        .find(|source| source.id == "tavily")
        .unwrap();
    tavily.api_keys = vec!["tvly-a".to_string()];
    store.update_tool_defaults(defaults).await.unwrap();

    let updates = vec![
        crate::domain::tools::WebSearchKeyStatusUpdate {
            operation: crate::domain::tools::WebSearchKeyOperation::Search,
            source_id: "firecrawl".to_string(),
            key_index: 0,
            api_key: "firecrawl-b".to_string(),
            record: crate::domain::WebSearchKeyStatusRecord {
                status: "quota_limited".to_string(),
                detail: "quota exceeded".to_string(),
                checked_at: "2026-07-22T00:00:00Z".to_string(),
            },
        },
        crate::domain::tools::WebSearchKeyStatusUpdate {
            operation: crate::domain::tools::WebSearchKeyOperation::Search,
            source_id: "firecrawl".to_string(),
            key_index: 0,
            api_key: "stale-key".to_string(),
            record: crate::domain::WebSearchKeyStatusRecord {
                status: "unauthorized".to_string(),
                detail: "stale".to_string(),
                checked_at: "2026-07-22T00:00:01Z".to_string(),
            },
        },
        crate::domain::tools::WebSearchKeyStatusUpdate {
            operation: crate::domain::tools::WebSearchKeyOperation::Search,
            source_id: "firecrawl".to_string(),
            key_index: 0,
            api_key: "firecrawl-a".to_string(),
            record: crate::domain::WebSearchKeyStatusRecord {
                status: "officially_blocked".to_string(),
                detail: "account is blocked".to_string(),
                checked_at: "2026-07-22T00:00:02Z".to_string(),
            },
        },
        crate::domain::tools::WebSearchKeyStatusUpdate {
            operation: crate::domain::tools::WebSearchKeyOperation::Extract,
            source_id: "tavily".to_string(),
            key_index: 0,
            api_key: "tvly-a".to_string(),
            record: crate::domain::WebSearchKeyStatusRecord {
                status: "normal".to_string(),
                detail: "request succeeded".to_string(),
                checked_at: "2026-07-22T00:00:03Z".to_string(),
            },
        },
    ];

    let updated = store
        .update_web_search_key_statuses(&updates)
        .await
        .unwrap();
    assert_eq!(updated, 3);

    let saved = store.read_tool_defaults().await.unwrap();
    let source = saved
        .web_search
        .sources
        .iter()
        .find(|source| source.id == "firecrawl")
        .unwrap();
    assert_eq!(
        source.key_statuses[0].as_ref().unwrap().status,
        "officially_blocked"
    );
    assert_eq!(
        source.key_statuses[1].as_ref().unwrap().status,
        "quota_limited"
    );
    assert!(source.is_api_key_blocked("firecrawl-a"));
    assert_eq!(
        source.api_keys,
        vec!["firecrawl-a".to_string(), "firecrawl-b".to_string()]
    );
    let tavily = saved
        .web_search
        .sources
        .iter()
        .find(|source| source.id == "tavily")
        .unwrap();
    assert_eq!(tavily.api_keys, vec!["tvly-a".to_string()]);
    assert!(tavily.key_statuses[0].is_none());
    assert_eq!(
        tavily.extract_key_statuses[0].as_ref().unwrap().status,
        "normal"
    );

    let mut client_update = saved.redact_secrets();
    let source = client_update
        .web_search
        .sources
        .iter_mut()
        .find(|source| source.id == "firecrawl")
        .unwrap();
    source.api_keys.clear();
    source.key_statuses.clear();
    store.update_tool_defaults(client_update).await.unwrap();
    let cleared = store.read_tool_defaults().await.unwrap();
    let source = cleared
        .web_search
        .sources
        .iter()
        .find(|source| source.id == "firecrawl")
        .unwrap();
    assert!(source.api_keys.is_empty());
    assert!(source.enabled);
    assert!(source.is_api_key_blocked("firecrawl-a"));
}

#[tokio::test]
async fn stores_provider_type_and_merges_key_pool_updates() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let provider = store
        .create_model_provider(CreateModelProviderRequest {
            name: "OpenAI".to_string(),
            api_keys: vec!["sk-test-secret".to_string()],
            models: vec!["gpt-4o-mini".to_string()],
            ..provider_request("OpenAI", "gpt-4o-mini")
        })
        .await
        .unwrap();

    assert_eq!(provider.provider_type, ProviderType::OpenAiCompatible);
    assert!(provider.has_api_key);
    assert_eq!(provider.masked_api_keys, vec!["****cret".to_string()]);
    assert_eq!(provider.key_strategy, ApiKeyStrategy::Failover);

    // Omitting api_keys leaves the stored pool untouched.
    let updated = store
        .update_model_provider(
            provider.id,
            UpdateModelProviderRequest {
                provider_type: Some(ProviderType::OpenAiCompatible),
                name: Some("OpenAI Compatible".to_string()),
                base_url: None,
                api_keys: None,
                api_key_labels: None,
                key_strategy: None,
                models: None,
                model_configs: None,
                extra_body: None,
                prompt_cache: None,
                cache_capabilities: None,
                proxy_url: None,
                image_generation_url: None,
                image_edit_url: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.name, "OpenAI Compatible");
    assert_eq!(updated.provider_type, ProviderType::OpenAiCompatible);
    assert!(updated.has_api_key);

    // Masked entries keep their stored key; plaintext entries append.
    let expanded = store
        .update_model_provider(
            provider.id,
            UpdateModelProviderRequest {
                provider_type: None,
                name: None,
                base_url: None,
                api_keys: Some(vec!["****cret".to_string(), "sk-added-key".to_string()]),
                api_key_labels: Some(vec!["primary".to_string(), "backup".to_string()]),
                key_strategy: Some(ApiKeyStrategy::RoundRobin),
                models: None,
                model_configs: None,
                extra_body: None,
                prompt_cache: None,
                cache_capabilities: None,
                proxy_url: None,
                image_generation_url: None,
                image_edit_url: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        expanded.masked_api_keys,
        vec!["****cret".to_string(), "****-key".to_string()]
    );
    assert_eq!(expanded.key_strategy, ApiKeyStrategy::RoundRobin);
    assert_eq!(expanded.api_key_labels, vec!["primary", "backup"]);

    // The merged pool survives a reload from the database.
    let reloaded = store.get_model_provider(provider.id).await.unwrap();
    assert_eq!(
        reloaded.api_keys,
        vec!["sk-test-secret".to_string(), "sk-added-key".to_string()]
    );
    assert_eq!(reloaded.key_strategy, ApiKeyStrategy::RoundRobin);
    assert_eq!(reloaded.api_key_labels, vec!["primary", "backup"]);
}

#[tokio::test]
async fn stores_provider_without_an_api_key_and_can_clear_a_key_pool() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let provider = store
        .create_model_provider(CreateModelProviderRequest {
            name: "Anonymous provider".to_string(),
            api_keys: Vec::new(),
            models: vec!["public-model".to_string()],
            ..provider_request("Anonymous provider", "public-model")
        })
        .await
        .unwrap();

    assert!(!provider.has_api_key);
    assert!(provider.masked_api_keys.is_empty());
    assert!(
        store
            .get_model_provider(provider.id)
            .await
            .unwrap()
            .api_keys
            .is_empty()
    );

    let with_key = store
        .update_model_provider(
            provider.id,
            UpdateModelProviderRequest {
                provider_type: None,
                name: None,
                base_url: None,
                api_keys: Some(vec!["sk-temporary".to_string()]),
                api_key_labels: None,
                key_strategy: None,
                models: None,
                model_configs: None,
                extra_body: None,
                prompt_cache: None,
                cache_capabilities: None,
                proxy_url: None,
                image_generation_url: None,
                image_edit_url: None,
            },
        )
        .await
        .unwrap();
    assert!(with_key.has_api_key);

    let cleared = store
        .update_model_provider(
            provider.id,
            UpdateModelProviderRequest {
                provider_type: None,
                name: None,
                base_url: None,
                api_keys: Some(Vec::new()),
                api_key_labels: Some(Vec::new()),
                key_strategy: None,
                models: None,
                model_configs: None,
                extra_body: None,
                prompt_cache: None,
                cache_capabilities: None,
                proxy_url: None,
                image_generation_url: None,
                image_edit_url: None,
            },
        )
        .await
        .unwrap();
    assert!(!cleared.has_api_key);
    assert!(
        store
            .get_model_provider(provider.id)
            .await
            .unwrap()
            .api_keys
            .is_empty()
    );
}

#[tokio::test]
async fn image_generation_defaults_are_disabled_and_require_a_complete_binding() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let defaults = store.read_tool_defaults().await.unwrap();
    assert!(!defaults.image_generation.enabled);
    assert!(defaults.image_generation.provider_id.is_none());
    assert!(defaults.image_generation.model_id.is_none());

    let provider = store
        .create_model_provider(image_provider_request("Images", "image-model"))
        .await
        .unwrap();
    let mut partial = defaults.clone();
    partial.image_generation.provider_id = Some(provider.id);
    let error = store.update_tool_defaults(partial).await.unwrap_err();
    assert!(error.to_string().contains("must be selected together"));

    let mut configured = defaults;
    configured.image_generation = ImageGenerationToolConfig {
        enabled: true,
        provider_id: Some(provider.id),
        model_id: Some("image-model".to_string()),
    };
    let saved = store.update_tool_defaults(configured).await.unwrap();
    assert!(saved.image_generation.enabled);
    assert_eq!(saved.image_generation.provider_id, Some(provider.id));
    assert_eq!(
        saved.image_generation.model_id.as_deref(),
        Some("image-model")
    );
}

#[tokio::test]
async fn deleting_an_image_provider_clears_global_and_agent_bindings() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let chat_provider = store
        .create_model_provider(provider_request("Chat", "chat-model"))
        .await
        .unwrap();
    let agent = store
        .create_agent(CreateAgentRequest {
            name: "Chat agent".to_string(),
            description: "Chats.".to_string(),
            model_provider_id: chat_provider.id,
            model_id: "chat-model".to_string(),
            avatar_icon: Some("bot".to_string()),
            avatar_color: Some("#22c55e".to_string()),
        })
        .await
        .unwrap();
    let image_provider = store
        .create_model_provider(image_provider_request("Images", "image-model"))
        .await
        .unwrap();
    let mut defaults = store.read_tool_defaults().await.unwrap();
    defaults.image_generation = ImageGenerationToolConfig {
        enabled: true,
        provider_id: Some(image_provider.id),
        model_id: Some("image-model".to_string()),
    };
    store.update_tool_defaults(defaults).await.unwrap();
    store
        .update_agent_tools_overrides(
            agent.id,
            AgentToolsOverrides {
                image_generation: ImageGenerationToolOverrides {
                    enabled: Some(true),
                    provider_id: Some(image_provider.id),
                    model_id: Some("image-model".to_string()),
                },
                ..Default::default()
            },
        )
        .await
        .unwrap();

    store
        .delete_model_provider(image_provider.id)
        .await
        .unwrap();

    let defaults = store.read_tool_defaults().await.unwrap();
    assert!(!defaults.image_generation.enabled);
    assert!(defaults.image_generation.provider_id.is_none());
    assert!(defaults.image_generation.model_id.is_none());
    let settings = store.read_agent_tools_settings(agent.id).await.unwrap();
    assert!(!settings.effective.image_generation.enabled);
    assert!(settings.overrides.image_generation.provider_id.is_none());
    assert!(settings.overrides.image_generation.model_id.is_none());
}

#[tokio::test]
async fn removing_an_image_model_or_converting_the_provider_clears_bindings() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let chat_provider = store
        .create_model_provider(provider_request("Chat", "chat-model"))
        .await
        .unwrap();
    let agent = store
        .create_agent(CreateAgentRequest {
            name: "Chat agent".to_string(),
            description: "Chats.".to_string(),
            model_provider_id: chat_provider.id,
            model_id: "chat-model".to_string(),
            avatar_icon: None,
            avatar_color: None,
        })
        .await
        .unwrap();
    let mut image_request = image_provider_request("Images", "image-a");
    image_request.models = vec!["image-a".to_string(), "image-b".to_string()];
    let image_provider = store.create_model_provider(image_request).await.unwrap();
    let mut defaults = store.read_tool_defaults().await.unwrap();
    defaults.image_generation = ImageGenerationToolConfig {
        enabled: true,
        provider_id: Some(image_provider.id),
        model_id: Some("image-a".to_string()),
    };
    store.update_tool_defaults(defaults).await.unwrap();
    store
        .update_agent_tools_overrides(
            agent.id,
            AgentToolsOverrides {
                image_generation: ImageGenerationToolOverrides {
                    enabled: Some(true),
                    provider_id: Some(image_provider.id),
                    model_id: Some("image-b".to_string()),
                },
                ..Default::default()
            },
        )
        .await
        .unwrap();

    store
        .update_model_provider(
            image_provider.id,
            serde_json::from_value(serde_json::json!({
                "models": ["image-a"]
            }))
            .unwrap(),
        )
        .await
        .unwrap();

    let defaults = store.read_tool_defaults().await.unwrap();
    assert!(defaults.image_generation.enabled);
    assert_eq!(
        defaults.image_generation.model_id.as_deref(),
        Some("image-a")
    );
    let settings = store.read_agent_tools_settings(agent.id).await.unwrap();
    assert!(settings.overrides.image_generation.provider_id.is_none());
    assert!(settings.overrides.image_generation.model_id.is_none());
    assert_eq!(settings.overrides.image_generation.enabled, Some(false));

    store
        .update_model_provider(
            image_provider.id,
            serde_json::from_value(serde_json::json!({
                "provider_type": "openai_compatible",
                "models": ["image-a"]
            }))
            .unwrap(),
        )
        .await
        .unwrap();

    let defaults = store.read_tool_defaults().await.unwrap();
    assert!(!defaults.image_generation.enabled);
    assert!(defaults.image_generation.provider_id.is_none());
    assert!(defaults.image_generation.model_id.is_none());
}

#[tokio::test]
async fn migrates_an_image_only_agent_to_a_multimodal_chat_model_and_enables_the_tool() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let mut chat_request = provider_request("Chat", "text-model");
    chat_request.models = vec!["text-model".to_string(), "vision-model".to_string()];
    chat_request.model_configs = vec![ModelConfig {
        model_id: "vision-model".to_string(),
        multimodal: true,
        thinking: false,
        context_size: 128_000,
        input_price: None,
        output_price: None,
        cache_write_price: None,
        cache_read_price: None,
        image_options: None,
    }];
    let chat_provider = store.create_model_provider(chat_request).await.unwrap();
    let agent = store
        .create_agent(CreateAgentRequest {
            name: "Legacy image agent".to_string(),
            description: "Used to generate images.".to_string(),
            model_provider_id: chat_provider.id,
            model_id: "text-model".to_string(),
            avatar_icon: Some("image".to_string()),
            avatar_color: Some("#f59e0b".to_string()),
        })
        .await
        .unwrap();
    let image_provider = store
        .create_model_provider(image_provider_request("Images", "image-model"))
        .await
        .unwrap();
    let conn = db::open_data_dir(temp_dir.path()).unwrap();
    conn.execute(
        "UPDATE agents SET model_provider_id = ?1, model_id = ?2 WHERE id = ?3",
        params![
            image_provider.id.to_string(),
            "image-model",
            agent.id.to_string()
        ],
    )
    .unwrap();
    drop(conn);

    store.migrate_image_only_agents_to_chat().await.unwrap();

    let migrated = store.get_agent(agent.id).await.unwrap();
    assert_eq!(migrated.model_provider_id, chat_provider.id);
    assert_eq!(migrated.model_id, "vision-model");
    let settings = store.read_agent_tools_settings(agent.id).await.unwrap();
    assert!(settings.effective.image_generation.enabled);
    assert_eq!(
        settings.effective.image_generation.provider_id,
        Some(image_provider.id)
    );
    assert_eq!(
        settings.effective.image_generation.model_id.as_deref(),
        Some("image-model")
    );
}

#[tokio::test]
async fn deleting_provider_clears_agent_model_selection() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let provider = store
        .create_model_provider(provider_request("OpenAI", "gpt-4o-mini"))
        .await
        .unwrap();
    let agent = store
        .create_agent(CreateAgentRequest {
            name: "Planner".to_string(),
            description: "Plans the work.".to_string(),
            model_provider_id: provider.id,
            model_id: "gpt-4o-mini".to_string(),
            avatar_icon: Some("sparkles".to_string()),
            avatar_color: Some("#3b82f6".to_string()),
        })
        .await
        .unwrap();

    store.delete_model_provider(provider.id).await.unwrap();

    let updated_agent = store.get_agent(agent.id).await.unwrap();
    assert_eq!(updated_agent.model_provider_id, Uuid::nil());
    assert!(updated_agent.model_id.is_empty());
    assert!(store.list_model_providers().await.unwrap().is_empty());
}

#[tokio::test]
async fn validates_agent_provider_and_stores_conversations() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let provider = store
        .create_model_provider(provider_request("OpenAI", "gpt-4o-mini"))
        .await
        .unwrap();
    let agent = store
        .create_agent(CreateAgentRequest {
            name: "Planner".to_string(),
            description: "Plans the work.".to_string(),
            model_provider_id: provider.id,
            model_id: "gpt-4o-mini".to_string(),
            avatar_icon: Some("sparkles".to_string()),
            avatar_color: Some("#3b82f6".to_string()),
        })
        .await
        .unwrap();
    let conversation = store
        .create_conversation(agent.id, CreateConversationRequest { title: None })
        .await
        .unwrap();
    let message = ChatMessage {
        id: Uuid::new_v4(),
        agent_id: agent.id,
        conversation_id: conversation.id,
        role: ChatRole::User,
        content: "hello".to_string(),
        reasoning_content: None,
        openai_response_items: vec![serde_json::json!({
            "type": "reasoning",
            "encrypted_content": "opaque-state"
        })],
        status: ChatMessageStatus::Done,
        created_at: Utc::now(),
        tool_calls: None,
        tool_call_id: None,
        attachments: Vec::new(),
        usage: None,
        shortcut_actions: vec![ChatShortcutAction {
            coding: None,
            kind: ChatShortcutKind::Skill,
            id: "research".to_string(),
            name: "research".to_string(),
        }],
        system_event: Some(ChatSystemEvent::ContextCompacted(ContextCompactionEvent {
            source: ContextCompactionSource::Manual,
            threshold_percent: 80,
            before_tokens: 1000,
            after_tokens: 200,
            created_at: Utc::now(),
        })),
    };
    store
        .append_conversation_messages(conversation.id, std::slice::from_ref(&message))
        .await
        .unwrap();

    assert_eq!(
        store
            .read_conversation_messages(conversation.id)
            .await
            .unwrap(),
        vec![message]
    );
}

#[tokio::test]
async fn repairs_missing_tool_outputs_idempotently() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let agent = store
        .list_agents()
        .await
        .unwrap()
        .into_iter()
        .find(|agent| agent.is_builtin)
        .unwrap();
    let conversation = store
        .create_conversation(agent.id, CreateConversationRequest { title: None })
        .await
        .unwrap();
    let assistant = ChatMessage {
        id: Uuid::new_v4(),
        agent_id: agent.id,
        conversation_id: conversation.id,
        role: ChatRole::Assistant,
        content: String::new(),
        reasoning_content: None,
        openai_response_items: Vec::new(),
        status: ChatMessageStatus::Done,
        created_at: Utc::now(),
        tool_calls: Some(serde_json::json!([
            {
                "id": "call-missing",
                "type": "function",
                "function": {"name": "execute_terminal", "arguments": "{}"}
            },
            {
                "id": "call-complete",
                "type": "function",
                "function": {"name": "execute_terminal", "arguments": "{}"}
            }
        ])),
        tool_call_id: None,
        attachments: Vec::new(),
        usage: None,
        shortcut_actions: Vec::new(),
        system_event: None,
    };
    let completed = ChatMessage {
        id: Uuid::new_v4(),
        agent_id: agent.id,
        conversation_id: conversation.id,
        role: ChatRole::Tool,
        content: serde_json::json!({"status": "completed"}).to_string(),
        reasoning_content: None,
        openai_response_items: Vec::new(),
        status: ChatMessageStatus::Done,
        created_at: Utc::now(),
        tool_calls: None,
        tool_call_id: Some("call-complete".to_string()),
        attachments: Vec::new(),
        usage: None,
        shortcut_actions: Vec::new(),
        system_event: None,
    };
    store
        .append_conversation_messages(conversation.id, &[assistant, completed])
        .await
        .unwrap();

    store
        .repair_incomplete_tool_calls(conversation.id)
        .await
        .unwrap();
    store
        .repair_incomplete_tool_calls(conversation.id)
        .await
        .unwrap();

    let messages = store
        .read_conversation_messages(conversation.id)
        .await
        .unwrap();
    assert_eq!(messages.len(), 3);
    let interrupted = messages.last().unwrap();
    assert_eq!(interrupted.role, ChatRole::Tool);
    assert_eq!(interrupted.tool_call_id.as_deref(), Some("call-missing"));
    let result: serde_json::Value = serde_json::from_str(&interrupted.content).unwrap();
    assert_eq!(result["status"], "interrupted");
    assert!(result["reason"].as_str().unwrap().contains("interrupted"));
}

#[tokio::test]
async fn conversation_append_preserves_context_checkpoint() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let agent = store
        .list_agents()
        .await
        .unwrap()
        .into_iter()
        .find(|agent| agent.is_builtin)
        .unwrap();
    let conversation = store
        .create_conversation(agent.id, CreateConversationRequest { title: None })
        .await
        .unwrap();
    let old = ChatMessage {
        id: Uuid::new_v4(),
        agent_id: agent.id,
        conversation_id: conversation.id,
        role: ChatRole::User,
        content: "old".to_string(),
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
    store
        .append_conversation_messages(conversation.id, std::slice::from_ref(&old))
        .await
        .unwrap();
    let checkpoint = ContextCheckpoint {
        summary: "old state".to_string(),
        covers_until_message_id: old.id,
        created_at: Utc::now(),
        generation: 1,
        source_tokens_estimate: 100,
        task_plan_snapshot: None,
    };
    store
        .write_context_checkpoint(conversation.id, checkpoint.clone())
        .await
        .unwrap();
    let new_message = ChatMessage {
        id: Uuid::new_v4(),
        content: "new".to_string(),
        ..old
    };

    store
        .append_conversation_messages(conversation.id, &[new_message])
        .await
        .unwrap();

    assert_eq!(
        store
            .read_context_checkpoint(conversation.id)
            .await
            .unwrap(),
        Some(checkpoint)
    );
}

#[tokio::test]
async fn history_restart_only_invalidates_intersected_checkpoint() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let agent = store
        .list_agents()
        .await
        .unwrap()
        .into_iter()
        .find(|agent| agent.is_builtin)
        .unwrap();
    let conversation = store
        .create_conversation(agent.id, CreateConversationRequest { title: None })
        .await
        .unwrap();
    let make_message = |role, content: &str| ChatMessage {
        id: Uuid::new_v4(),
        agent_id: agent.id,
        conversation_id: conversation.id,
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
    };
    let first_user = make_message(ChatRole::User, "first");
    let first_assistant = make_message(ChatRole::Assistant, "answer");
    let second_user = make_message(ChatRole::User, "second");
    let second_assistant = make_message(ChatRole::Assistant, "answer two");
    store
        .append_conversation_messages(
            conversation.id,
            &[
                first_user.clone(),
                first_assistant.clone(),
                second_user.clone(),
                second_assistant,
            ],
        )
        .await
        .unwrap();
    let checkpoint = ContextCheckpoint {
        summary: "first turn".to_string(),
        covers_until_message_id: first_assistant.id,
        created_at: Utc::now(),
        generation: 1,
        source_tokens_estimate: 100,
        task_plan_snapshot: None,
    };
    store
        .write_context_checkpoint(conversation.id, checkpoint.clone())
        .await
        .unwrap();

    store
        .truncate_conversation_from_message(conversation.id, second_user.id)
        .await
        .unwrap();
    assert_eq!(
        store
            .read_context_checkpoint(conversation.id)
            .await
            .unwrap(),
        Some(checkpoint)
    );

    store
        .truncate_conversation_from_message(conversation.id, first_user.id)
        .await
        .unwrap();
    assert!(
        store
            .read_context_checkpoint(conversation.id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn image_queries_keep_order_ambiguity_and_child_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path()).await.unwrap();
    let agent_id = store.list_agents().await.unwrap()[0].id;
    let id = store
        .create_conversation(agent_id, CreateConversationRequest { title: None })
        .await
        .unwrap()
        .id;
    let message = |role, key: &str| -> ChatMessage {
        serde_json::from_value(serde_json::json!({
            "id": Uuid::new_v4(), "agent_id": agent_id, "conversation_id": id,
            "created_at": Utc::now(), "content": key, "role": role,
            "attachments": [{"id":key, "name":"same.png","media_type":"image/png","source_type":"base64","data":"aGVsbG8="}]
        })).unwrap()
    };
    let user = message(ChatRole::User, "start");
    let start = Some(user.id);
    let mut last = message(ChatRole::Assistant, "tool");
    last.tool_calls = Some(serde_json::json!([{"id":"call"}]));
    let reported_at = last.created_at;
    store
        .append_conversation_messages(
            id,
            &[
                message(ChatRole::Assistant, "old"),
                user,
                message(ChatRole::Assistant, "new"),
                last,
            ],
        )
        .await
        .unwrap();
    let recent = store
        .recent_images(id, ["tool".into()].into(), 2)
        .await
        .unwrap();
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].1.id, "new");
    let named = store
        .matching_images(id, ["same.png".into()].into())
        .await
        .unwrap();
    assert_eq!(named.len(), 4);
    let matched = store
        .matching_images(id, ["new".into()].into())
        .await
        .unwrap();
    assert_eq!(matched, named[2..3]);
    assert_eq!(store.dispatch_images(id, start).await.unwrap(), named[2..]);
    assert_eq!(
        store.dispatch_reply(id, start).await.unwrap(),
        (Some("new".into()), Some(reported_at))
    );
}

#[tokio::test]
async fn history_restart_removes_deleted_generated_images() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let agent = store
        .list_agents()
        .await
        .unwrap()
        .into_iter()
        .find(|agent| agent.is_builtin)
        .unwrap();
    let conversation = store
        .create_conversation(agent.id, CreateConversationRequest { title: None })
        .await
        .unwrap();
    let generated_dir = store
        .attachments_dir
        .join("generated")
        .join(conversation.id.to_string());
    tokio::fs::create_dir_all(&generated_dir).await.unwrap();
    let generated_path = generated_dir.join("generated.png");
    tokio::fs::write(&generated_path, b"generated")
        .await
        .unwrap();
    let retained_path = store.attachments_dir.join("retained.png");
    tokio::fs::write(&retained_path, b"retained").await.unwrap();

    let user = |content: &str| ChatMessage {
        id: Uuid::new_v4(),
        agent_id: agent.id,
        conversation_id: conversation.id,
        role: ChatRole::User,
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
    };
    let first_user = user("first");
    let second_user = user("second");
    let removed_assistant = ChatMessage {
        id: Uuid::new_v4(),
        agent_id: agent.id,
        conversation_id: conversation.id,
        role: ChatRole::Assistant,
        content: String::new(),
        reasoning_content: None,
        openai_response_items: Vec::new(),
        status: ChatMessageStatus::Done,
        created_at: Utc::now(),
        tool_calls: None,
        tool_call_id: None,
        attachments: vec![
            ImageAttachment {
                id: "generated".to_string(),
                name: "generated.png".to_string(),
                media_type: "image/png".to_string(),
                is_mask: false,
                source: ImageSource::Local {
                    path: generated_path.to_string_lossy().into_owned(),
                },
            },
            ImageAttachment {
                id: "retained".to_string(),
                name: "retained.png".to_string(),
                media_type: "image/png".to_string(),
                is_mask: false,
                source: ImageSource::Local {
                    path: retained_path.to_string_lossy().into_owned(),
                },
            },
        ],
        usage: None,
        shortcut_actions: Vec::new(),
        system_event: None,
    };
    store
        .append_conversation_messages(
            conversation.id,
            &[first_user, second_user.clone(), removed_assistant],
        )
        .await
        .unwrap();

    store
        .truncate_conversation_from_message(conversation.id, second_user.id)
        .await
        .unwrap();

    assert!(!generated_path.exists());
    assert!(retained_path.exists());
}

#[tokio::test]
async fn deleting_a_conversation_removes_generated_images() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let agent = store
        .list_agents()
        .await
        .unwrap()
        .into_iter()
        .find(|agent| agent.is_builtin)
        .unwrap();
    let conversation = store
        .create_conversation(agent.id, CreateConversationRequest { title: None })
        .await
        .unwrap();
    let generated_dir = store
        .attachments_dir
        .join("generated")
        .join(conversation.id.to_string());
    tokio::fs::create_dir_all(&generated_dir).await.unwrap();
    let generated_path = generated_dir.join("generated.png");
    tokio::fs::write(&generated_path, b"generated")
        .await
        .unwrap();
    let message = ChatMessage {
        id: Uuid::new_v4(),
        agent_id: agent.id,
        conversation_id: conversation.id,
        role: ChatRole::Assistant,
        content: String::new(),
        reasoning_content: None,
        openai_response_items: Vec::new(),
        status: ChatMessageStatus::Done,
        created_at: Utc::now(),
        tool_calls: None,
        tool_call_id: None,
        attachments: vec![ImageAttachment {
            id: "generated".to_string(),
            name: "generated.png".to_string(),
            media_type: "image/png".to_string(),
            is_mask: false,
            source: ImageSource::Local {
                path: generated_path.to_string_lossy().into_owned(),
            },
        }],
        usage: None,
        shortcut_actions: Vec::new(),
        system_event: None,
    };
    store
        .append_conversation_messages(conversation.id, &[message])
        .await
        .unwrap();

    store.delete_conversation(conversation.id).await.unwrap();

    assert!(!generated_path.exists());
    assert!(!generated_dir.exists());
}

#[tokio::test]
async fn paginates_messages_on_user_turn_boundaries() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let provider = store
        .create_model_provider(provider_request("OpenAI", "gpt-4o-mini"))
        .await
        .unwrap();
    let agent = store
        .create_agent(CreateAgentRequest {
            name: "Planner".to_string(),
            description: "Plans the work.".to_string(),
            model_provider_id: provider.id,
            model_id: "gpt-4o-mini".to_string(),
            avatar_icon: Some("sparkles".to_string()),
            avatar_color: Some("#3b82f6".to_string()),
        })
        .await
        .unwrap();
    let conversation = store
        .create_conversation(agent.id, CreateConversationRequest { title: None })
        .await
        .unwrap();
    let mut messages = Vec::new();
    for turn in 0..6 {
        for role in [ChatRole::User, ChatRole::Assistant] {
            messages.push(ChatMessage {
                id: Uuid::new_v4(),
                agent_id: agent.id,
                conversation_id: conversation.id,
                role,
                content: format!("turn {turn}"),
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
    }
    store
        .append_conversation_messages(conversation.id, &messages)
        .await
        .unwrap();

    let latest = store
        .read_conversation_message_page(conversation.id, None, 5, false)
        .await
        .unwrap();
    assert_eq!(latest.messages.len(), 6);
    assert_eq!(latest.messages[0].role, ChatRole::User);
    assert!(latest.has_more);

    let older = store
        .read_conversation_message_page(conversation.id, latest.next_cursor, 5, false)
        .await
        .unwrap();
    assert_eq!(older.messages.len(), 6);
    assert_eq!(older.messages[0].role, ChatRole::User);
    assert!(!older.has_more);
    assert_eq!(
        older
            .messages
            .iter()
            .chain(latest.messages.iter())
            .map(|message| message.id)
            .collect::<Vec<_>>(),
        messages
            .iter()
            .map(|message| message.id)
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn conversation_list_derives_title_and_message_count_from_messages() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let provider = store
        .create_model_provider(provider_request("OpenAI", "gpt-4o-mini"))
        .await
        .unwrap();
    let agent = store
        .create_agent(CreateAgentRequest {
            name: "Planner".to_string(),
            description: "Plans conversations.".to_string(),
            model_provider_id: provider.id,
            model_id: "gpt-4o-mini".to_string(),
            avatar_icon: Some("sparkles".to_string()),
            avatar_color: Some("#3b82f6".to_string()),
        })
        .await
        .unwrap();
    let conversation = store
        .create_conversation(
            agent.id,
            CreateConversationRequest {
                title: Some("New Conversation".to_string()),
            },
        )
        .await
        .unwrap();
    let message = ChatMessage {
        id: Uuid::new_v4(),
        agent_id: agent.id,
        conversation_id: conversation.id,
        role: ChatRole::User,
        content: "  这是第一条用户消息\n用于生成标题  ".to_string(),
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

    store
        .append_conversation_messages(conversation.id, std::slice::from_ref(&message))
        .await
        .unwrap();

    let listed = store.list_conversations(agent.id).await.unwrap();
    let listed_conversation = listed
        .iter()
        .find(|item| item.id == conversation.id)
        .unwrap();
    assert_eq!(listed_conversation.message_count, 1);
    assert_eq!(listed_conversation.title, "这是第一条用户消息 用于生成标题");
}

#[tokio::test]
async fn conversation_lists_do_not_reparse_message_history() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let provider = store
        .create_model_provider(provider_request("Fast List", "fast-model"))
        .await
        .unwrap();
    let agent = store
        .create_agent(CreateAgentRequest {
            name: "Fast List Agent".to_string(),
            description: "Exercises metadata-only conversation listing.".to_string(),
            model_provider_id: provider.id,
            model_id: "fast-model".to_string(),
            avatar_icon: Some("rocket".to_string()),
            avatar_color: Some("#ef4444".to_string()),
        })
        .await
        .unwrap();
    let conversation = store
        .create_conversation(agent.id, CreateConversationRequest { title: None })
        .await
        .unwrap();

    assert_eq!(store.list_conversations(agent.id).await.unwrap().len(), 1);
    assert_eq!(
        store.list_conversation_ids(agent.id).await.unwrap(),
        vec![conversation.id]
    );
}

#[tokio::test]
async fn pinned_conversations_sort_first_and_persist() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let agent = store
        .list_agents()
        .await
        .unwrap()
        .into_iter()
        .find(|agent| agent.is_builtin)
        .unwrap();
    let pinned = store
        .create_conversation(
            agent.id,
            CreateConversationRequest {
                title: Some("Pinned".to_string()),
            },
        )
        .await
        .unwrap();
    let recent = store
        .create_conversation(
            agent.id,
            CreateConversationRequest {
                title: Some("Recent".to_string()),
            },
        )
        .await
        .unwrap();

    let updated = store
        .update_conversation(
            pinned.id,
            UpdateConversationRequest {
                is_pinned: true,
                title: None,
                goal_mode: Some(true),
            },
        )
        .await
        .unwrap();
    assert!(updated.is_pinned);
    assert!(updated.goal_mode);

    let listed = store.list_conversations(agent.id).await.unwrap();
    assert_eq!(listed[0].id, pinned.id);
    assert_eq!(listed[1].id, recent.id);

    drop(store);
    let reopened = Store::new(temp_dir.path()).await.unwrap();
    let persisted = reopened.list_conversations(agent.id).await.unwrap();
    assert_eq!(persisted[0].id, pinned.id);
    assert!(persisted[0].is_pinned);
}

#[tokio::test]
async fn initializes_builtin_agent_workspace_and_blocks_delete() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();

    let agents = store.list_agents().await.unwrap();
    let builtin = agents.iter().find(|agent| agent.is_builtin).unwrap();

    assert_eq!(builtin.name, "Wei Sir");
    assert_eq!(
        builtin.description,
        "Coordinates tasks, delegates work, and drives complex jobs to completion."
    );
    assert!(builtin.is_builtin);
    assert!(
        temp_dir
            .path()
            .join("agents")
            .join(builtin.id.to_string())
            .exists()
    );
    assert!(store.delete_agent(builtin.id).await.is_err());

    let provider = store
        .create_model_provider(provider_request("Core", "core-model"))
        .await
        .unwrap();
    let updated = store
        .update_agent(
            builtin.id,
            UpdateAgentRequest {
                name: Some("Renamed".to_string()),
                description: Some("Changed description".to_string()),
                model_provider_id: Some(provider.id),
                model_id: Some("core-model".to_string()),
                avatar_icon: None,
                avatar_color: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.name, "Renamed");
    assert_eq!(updated.description, "Changed description");

    let reopened = Store::new(temp_dir.path()).await.unwrap();
    let persisted = reopened.get_agent(builtin.id).await.unwrap();
    assert_eq!(persisted.name, "Renamed");
    assert_eq!(persisted.description, "Changed description");
}

#[tokio::test]
async fn creates_workspace_and_composes_markdown_prompt() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let provider = store
        .create_model_provider(provider_request("Local", "local-model"))
        .await
        .unwrap();
    let agent = store
        .create_agent(CreateAgentRequest {
            name: "Operator".to_string(),
            description: "Operates local tools.".to_string(),
            model_provider_id: provider.id,
            model_id: "local-model".to_string(),
            avatar_icon: Some("brain".to_string()),
            avatar_color: Some("#8b5cf6".to_string()),
        })
        .await
        .unwrap();

    store
        .update_agent_profile(
            agent.id,
            UpdateAgentProfileRequest {
                agent: UpdateAgentRequest {
                    name: None,
                    description: None,
                    model_provider_id: None,
                    model_id: None,
                    avatar_icon: None,
                    avatar_color: None,
                },
                workspace: UpdateAgentWorkspaceRequest {
                    personality: "Calm and direct.".to_string(),
                    memory: "User prefers concise plans.".to_string(),
                    instructions: "Ask only important questions.".to_string(),
                },
            },
        )
        .await
        .unwrap();

    let stored = store.get_agent(agent.id).await.unwrap();
    let mut tools_config = crate::domain::AgentToolsConfig::default();
    let prompt = store
        .build_agent_system_prompt(&stored, &tools_config)
        .await
        .unwrap();
    assert!(prompt.starts_with("## Environment"));
    assert!(prompt.contains("## Agent"));
    assert!(prompt.contains(
        "The agent handling this conversation receives user messages, calls tools, and replies:"
    ));
    assert!(prompt.contains(&format!("- Name: {}", stored.name)));
    assert!(prompt.contains(&format!("- ID: {}", stored.id)));
    assert!(prompt.contains("## Runtime"));
    assert!(prompt.contains("## Task Planning Policy"));
    assert!(prompt.contains("## File Discovery and Reading Policy"));
    assert!(prompt.contains("node_modules"));
    assert!(prompt.contains("target"));
    assert!(prompt.contains(".venv"));
    let planning_tool = crate::tools::task_planning::TASK_PLANNING_TOOL_NAME;
    assert!(prompt.contains(&format!("exact function name `{planning_tool}`")));
    assert!(prompt.contains("even for one step"));
    assert!(prompt.contains("action=create, explanation and plan. Omit planning_id"));
    assert!(prompt.contains("same six-character planning_id"));
    assert!(prompt.contains("action=set_status, planning_id, item (1-based) and status"));
    assert!(prompt.contains(&format!("- Date: {}", crate::tools::prompt::today_date())));
    assert!(prompt.contains("The current local system date is today's date and is authoritative."));
    assert!(!prompt.contains("Trust: absolute"));
    assert!(prompt.contains("## Personality"));
    assert!(prompt.find("## Environment").unwrap() < prompt.find("## Agent").unwrap());
    assert!(prompt.find("## Agent").unwrap() < prompt.find("## Runtime").unwrap());
    assert!(prompt.find("## Runtime").unwrap() < prompt.find("## Personality").unwrap());
    assert!(prompt.contains("Calm and direct."));
    assert!(prompt.contains("User prefers concise plans."));
    assert!(prompt.contains("Ask only important questions."));
    let again = store
        .build_agent_system_prompt(&stored, &tools_config)
        .await
        .unwrap();
    assert_eq!(prompt, again);
    assert!(prompt.contains(
        "Use web search for current or source-backed information, verify important claims with original pages, and cite the supporting links."
    ));

    tools_config.web_search.enabled = false;
    let no_search_prompt = store
        .build_agent_system_prompt(&stored, &tools_config)
        .await
        .unwrap();
    assert!(!no_search_prompt.contains(
        "Use web search for current or source-backed information, verify important claims with original pages, and cite the supporting links."
    ));
    assert!(no_search_prompt.contains("Task Planning Policy"));

    tools_config.task_planning.enabled = false;
    let no_planning_prompt = store
        .build_agent_system_prompt(&stored, &tools_config)
        .await
        .unwrap();
    assert!(!no_planning_prompt.contains("Task Planning Policy"));

    tools_config.terminal.enabled = false;
    let no_terminal_prompt = store
        .build_agent_system_prompt(&stored, &tools_config)
        .await
        .unwrap();
    assert!(!no_terminal_prompt.contains("## File Discovery and Reading Policy"));

    tools_config.task_planning.enabled = true;
    tools_config.terminal.enabled = true;
    tools_config.web_search.enabled = true;
    let search_prompt = store
        .build_agent_system_prompt(&stored, &tools_config)
        .await
        .unwrap();
    assert!(search_prompt.contains(
        "Use web search for current or source-backed information, verify important claims with original pages, and cite the supporting links."
    ));
    let search_hash = crate::llm::cache::system_prompt_hash(&search_prompt);
    tools_config.web_search.sources[0].api_keys = vec!["dynamic-key".to_string()];
    tools_config.web_search.sources[0].priority = 999;
    tools_config.web_search.sources[0].key_statuses =
        vec![Some(crate::domain::WebSearchKeyStatusRecord {
            status: "normal".to_string(),
            detail: "dynamic health".to_string(),
            checked_at: chrono::Utc::now().to_rfc3339(),
        })];
    for source in &mut tools_config.web_search.sources {
        source.enabled = false;
    }
    let source_changed_prompt = store
        .build_agent_system_prompt(&stored, &tools_config)
        .await
        .unwrap();
    assert_eq!(
        search_hash,
        crate::llm::cache::system_prompt_hash(&source_changed_prompt)
    );
}

#[tokio::test]
async fn updates_agent_profile_and_workspace_together() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let provider = store
        .create_model_provider(provider_request("Local", "local-model"))
        .await
        .unwrap();
    let agent = store
        .create_agent(CreateAgentRequest {
            name: "Operator".to_string(),
            description: "Original description".to_string(),
            model_provider_id: provider.id,
            model_id: "local-model".to_string(),
            avatar_icon: Some("brain".to_string()),
            avatar_color: Some("#8b5cf6".to_string()),
        })
        .await
        .unwrap();

    let updated = store
        .update_agent_profile(
            agent.id,
            UpdateAgentProfileRequest {
                agent: UpdateAgentRequest {
                    name: Some("Planner".to_string()),
                    description: Some("Updated description".to_string()),
                    model_provider_id: None,
                    model_id: None,
                    avatar_icon: None,
                    avatar_color: None,
                },
                workspace: UpdateAgentWorkspaceRequest {
                    personality: "Calm".to_string(),
                    memory: "Project context".to_string(),
                    instructions: "Make a plan".to_string(),
                },
            },
        )
        .await
        .unwrap();

    assert_eq!(updated.agent.name, "Planner");
    assert_eq!(updated.workspace.instructions, "Make a plan");
    assert_eq!(
        store.read_agent_workspace(agent.id).await.unwrap(),
        updated.workspace
    );

    let rejected = store
        .update_agent_profile(
            agent.id,
            UpdateAgentProfileRequest {
                agent: UpdateAgentRequest {
                    name: Some("Invalid".to_string()),
                    description: None,
                    model_provider_id: None,
                    model_id: Some("missing-model".to_string()),
                    avatar_icon: None,
                    avatar_color: None,
                },
                workspace: UpdateAgentWorkspaceRequest {
                    personality: "Should not persist".to_string(),
                    memory: String::new(),
                    instructions: String::new(),
                },
            },
        )
        .await;
    assert!(rejected.is_err());
    assert_eq!(store.get_agent(agent.id).await.unwrap().name, "Planner");
    assert_eq!(
        store
            .read_agent_workspace(agent.id)
            .await
            .unwrap()
            .personality,
        "Calm"
    );
}

#[tokio::test]
async fn rejects_duplicate_agent_avatar_combination() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let provider = store
        .create_model_provider(provider_request("Avatar Test", "avatar-model"))
        .await
        .unwrap();

    store
        .create_agent(CreateAgentRequest {
            name: "One".to_string(),
            description: "First avatar test agent.".to_string(),
            model_provider_id: provider.id,
            model_id: "avatar-model".to_string(),
            avatar_icon: Some("compass".to_string()),
            avatar_color: Some("#06b6d4".to_string()),
        })
        .await
        .unwrap();
    let duplicate = store
        .create_agent(CreateAgentRequest {
            name: "Two".to_string(),
            description: "Second avatar test agent.".to_string(),
            model_provider_id: provider.id,
            model_id: "avatar-model".to_string(),
            avatar_icon: Some("compass".to_string()),
            avatar_color: Some("#06b6d4".to_string()),
        })
        .await;

    assert!(duplicate.is_err());
}

#[tokio::test]
async fn compaction_marker_updates_conversation_usage_until_next_model_turn() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let provider = store
        .create_model_provider(provider_request("Usage", "usage-model"))
        .await
        .unwrap();
    let agent = store
        .create_agent(CreateAgentRequest {
            name: "Usage Agent".to_string(),
            description: "Tracks context usage.".to_string(),
            model_provider_id: provider.id,
            model_id: "usage-model".to_string(),
            avatar_icon: Some("sparkles".to_string()),
            avatar_color: Some("#3b82f6".to_string()),
        })
        .await
        .unwrap();
    let conversation = store
        .create_conversation(agent.id, CreateConversationRequest { title: None })
        .await
        .unwrap();

    let base = |id: Uuid, content: &str| ChatMessage {
        id,
        agent_id: agent.id,
        conversation_id: conversation.id,
        role: ChatRole::Assistant,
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
    };

    let mut before = base(Uuid::new_v4(), "before compaction");
    before.usage = Some(ModelUsage {
        estimated_context_tokens: None,
        context_fixed_tokens: None,
        tokens: TokenUsage {
            total_prompt_tokens: 90_000,
            input_tokens: 90_000,
            output_tokens: 5_000,
            ..TokenUsage::default()
        },
        total_tokens: 95_000,
        cost_usd: None,
        image_count: None,
        provider_id: provider.id,
        model_id: "usage-model".to_string(),
    });
    store
        .append_conversation_messages(conversation.id, std::slice::from_ref(&before))
        .await
        .unwrap();
    assert_eq!(
        store
            .read_conversation_usage(conversation.id)
            .await
            .unwrap()
            .total_tokens,
        95_000
    );

    let mut marker = base(Uuid::new_v4(), "");
    marker.system_event = Some(ChatSystemEvent::ContextCompacted(ContextCompactionEvent {
        source: ContextCompactionSource::Automatic,
        threshold_percent: 85,
        before_tokens: 95_000,
        after_tokens: 18_000,
        created_at: Utc::now(),
    }));
    store
        .append_conversation_messages(conversation.id, std::slice::from_ref(&marker))
        .await
        .unwrap();
    assert_eq!(
        store
            .read_conversation_usage(conversation.id)
            .await
            .unwrap()
            .total_tokens,
        18_000
    );
    assert_eq!(
        store
            .read_conversation_message_page(conversation.id, None, 50, false)
            .await
            .unwrap()
            .usage
            .total_tokens,
        18_000
    );

    let mut after = base(Uuid::new_v4(), "after compaction");
    after.usage = Some(ModelUsage {
        estimated_context_tokens: None,
        context_fixed_tokens: None,
        tokens: TokenUsage {
            total_prompt_tokens: 25_000,
            input_tokens: 25_000,
            output_tokens: 1_000,
            ..TokenUsage::default()
        },
        total_tokens: 26_000,
        cost_usd: None,
        image_count: None,
        provider_id: provider.id,
        model_id: "usage-model".to_string(),
    });
    store
        .append_conversation_messages(conversation.id, std::slice::from_ref(&after))
        .await
        .unwrap();
    assert_eq!(
        store
            .read_conversation_usage(conversation.id)
            .await
            .unwrap()
            .total_tokens,
        26_000
    );
}

#[test]
fn storage_indexes_and_channel_media_columns_survive_reopen() {
    let temp_dir = tempfile::tempdir().unwrap();
    let expected_indexes = [
        "idx_conversation_messages_user_seq",
        "idx_conversation_messages_snapshot_seq",
        "idx_conversation_attachments",
        "idx_message_image_digest",
        "idx_assistant_message_time",
        "idx_task_runs_running",
        "idx_task_runs_conversation",
        "idx_llm_requests_created_at_ms",
        "idx_conversations_agent_list",
        "idx_group_dispatch_child",
        "idx_group_direct_child",
        "idx_channel_subscriptions_conversation",
        "idx_scheduled_tasks_agent",
        "idx_scheduled_tasks_source",
        "idx_scheduled_executions_conversation",
    ];
    let conn = db::open_data_dir(temp_dir.path()).unwrap();
    let marker: String = conn
        .query_row(
            "SELECT name FROM app_schema_migrations WHERE version = 31",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(marker, "storage_query_indexes_v31");
    for index in expected_indexes {
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='index' AND name=?1)",
                [index],
                |row| row.get(0),
            )
            .unwrap();
        assert!(exists, "missing storage index {index}");
    }
    for (table, columns) in [
        (
            "channel_outbox",
            &["media_kind", "media_path", "quote_id"][..],
        ),
        (
            "channel_subscriptions",
            &[
                "quote_message_key",
                "quote_after_seq",
                "reply_context_token",
            ][..],
        ),
    ] {
        let actual = conn
            .prepare(&format!("PRAGMA table_info({table})"))
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        for column in columns {
            assert!(
                actual.iter().any(|name| name == column),
                "missing {table}.{column}"
            );
        }
    }

    // Reproduce the short-lived v31 collision and verify startup repairs both the
    // marker and any indexes that were skipped behind the bad marker.
    conn.execute(
        "UPDATE app_schema_migrations SET name='channels_media' WHERE version=31",
        [],
    )
    .unwrap();
    conn.execute("DROP INDEX idx_conversation_messages_user_seq", [])
        .unwrap();
    drop(conn);

    let repaired = db::open_data_dir(temp_dir.path()).unwrap();
    let marker: String = repaired
        .query_row(
            "SELECT name FROM app_schema_migrations WHERE version = 31",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(marker, "storage_query_indexes_v31");
    let reply_context_migration: String = repaired
        .query_row(
            "SELECT name FROM app_schema_migrations WHERE version = 34",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(reply_context_migration, "channels_reply_context");
    let exists: bool = repaired
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='index' AND name='idx_conversation_messages_user_seq')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(exists);
}

#[tokio::test]
async fn coding_agent_defaults_are_opt_in_and_validate_safe_bindings() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let defaults = store.read_tool_defaults().await.unwrap();
    assert!(!defaults.coding_agent.enabled);
    assert_eq!(
        defaults.coding_agent.runtime_mode,
        CodingAgentRuntimeMode::ApprovalRequired
    );
    assert_eq!(
        defaults.coding_agent.timeout_seconds,
        crate::domain::coding_agent::DEFAULT_CODING_AGENT_TIMEOUT_SECONDS
    );

    let mut config = defaults.clone();
    config.coding_agent.enabled = true;
    assert!(store.update_tool_defaults(config.clone()).await.is_err());

    config.coding_agent.mcp_server_id = Some(Uuid::new_v4());
    config.coding_agent.timeout_seconds = 59;
    assert!(store.update_tool_defaults(config.clone()).await.is_err());

    config.coding_agent.timeout_seconds = 900;
    config.coding_agent.provider_instance_id = Some("codex".to_string());
    assert!(store.update_tool_defaults(config.clone()).await.is_ok());

    config.coding_agent.model = Some("gpt-5".to_string());
    config.coding_agent.runtime_mode = CodingAgentRuntimeMode::FullAccess;
    assert!(store.update_tool_defaults(config.clone()).await.is_err());

    config.coding_agent.allow_full_access = true;
    let saved = store.update_tool_defaults(config.clone()).await.unwrap();
    assert!(saved.coding_agent.enabled);
    assert_eq!(
        saved.coding_agent.mcp_server_id,
        config.coding_agent.mcp_server_id
    );
    assert_eq!(
        saved.coding_agent.runtime_mode,
        CodingAgentRuntimeMode::FullAccess
    );
    assert!(saved.coding_agent.allow_full_access);
}

#[tokio::test]
async fn coding_agent_thread_bindings_can_be_read_updated_and_deleted() {
    let temp_dir = tempfile::tempdir().unwrap();
    let store = Store::new(temp_dir.path()).await.unwrap();
    let conversation_id = Uuid::new_v4();
    let mcp_server_id = Uuid::new_v4();
    assert!(
        store
            .read_coding_agent_thread(conversation_id, mcp_server_id, "project-a")
            .await
            .unwrap()
            .is_none()
    );

    let mut binding = CodingAgentThreadBinding {
        conversation_id,
        mcp_server_id,
        project_id: "project-a".to_string(),
        thread_id: "thread-a".to_string(),
        title: "Implement feature".to_string(),
        last_run_id: Some("run-a".to_string()),
        last_status: Some("running".to_string()),
    };
    store.upsert_coding_agent_thread(&binding).await.unwrap();
    assert_eq!(
        store
            .read_coding_agent_thread(conversation_id, mcp_server_id, "project-a")
            .await
            .unwrap(),
        Some(binding.clone())
    );

    binding.last_run_id = Some("run-b".to_string());
    binding.last_status = Some("completed".to_string());
    binding.title = "Updated title".to_string();
    store.upsert_coding_agent_thread(&binding).await.unwrap();
    let updated = store
        .read_coding_agent_thread(conversation_id, mcp_server_id, "project-a")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(updated.last_run_id.as_deref(), Some("run-b"));
    assert_eq!(updated.last_status.as_deref(), Some("completed"));
    assert_eq!(updated.title, "Updated title");

    assert!(
        store
            .delete_coding_agent_thread(conversation_id, mcp_server_id, "project-a")
            .await
            .unwrap()
    );
    assert!(
        !store
            .delete_coding_agent_thread(conversation_id, mcp_server_id, "project-a")
            .await
            .unwrap()
    );
    assert!(
        store
            .read_coding_agent_thread(conversation_id, mcp_server_id, "project-a")
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn shared_image_bodies_and_revision_tokens_follow_committed_message_changes() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path()).await.unwrap();
    let agent = store.list_agents().await.unwrap()[0].id;
    let key = agent.to_string();
    let initial = store.conversation_revisions(vec![]).await.unwrap();
    let id = store
        .create_conversation(agent, CreateConversationRequest { title: None })
        .await
        .unwrap()
        .id;
    let created = store.conversation_revisions(vec![]).await.unwrap();
    assert_ne!(initial[&key], created[&key]);
    assert_ne!(
        created[&key],
        store
            .conversation_revisions(vec![(id, Uuid::new_v4())])
            .await
            .unwrap()[&key]
    );
    let first: ChatMessage = serde_json::from_value(serde_json::json!({
        "id":Uuid::new_v4(),"agent_id":agent,"conversation_id":id,"role":"user","content":"image",
        "created_at":Utc::now(),"attachments":[{"id":"photo","name":"image.png","media_type":"image/png",
        "source_type":"base64","data":"AQID".repeat(100_000)}]
    })).unwrap();
    let mut second = first.clone();
    second.id = Uuid::new_v4();
    second.role = ChatRole::Tool;
    let counts = || {
        store.database.read(|conn| {
            Ok(conn.query_row(
                "SELECT (SELECT count(*) FROM image_blobs), (SELECT count(*) FROM message_image_refs)",
                [],
                |r| Ok((r.get::<_, usize>(0)?, r.get::<_, usize>(1)?)),
            )?)
        })
    };
    assert!(
        store
            .append_conversation_messages(id, &[first.clone(), first.clone()])
            .await
            .is_err()
    );
    assert_eq!(counts().await.unwrap(), (0, 0));
    assert_eq!(store.conversation_revisions(vec![]).await.unwrap(), created);
    store
        .append_conversation_messages(id, &[first.clone(), second.clone()])
        .await
        .unwrap();
    assert_eq!(counts().await.unwrap(), (1, 2));
    assert_ne!(store.conversation_revisions(vec![]).await.unwrap(), created);
    second.attachments.clear();
    store.upsert_conversation_message(id, second).await.unwrap();
    assert_eq!(counts().await.unwrap(), (1, 1));
    assert_eq!(
        store
            .matching_images(id, ["photo".into()].into_iter().collect())
            .await
            .unwrap(),
        first.attachments
    );
    let reopened = Store::new(dir.path()).await.unwrap();
    assert_eq!(
        reopened.read_conversation_messages(id).await.unwrap()[0],
        first
    );
    let before = reopened.conversation_revisions(vec![]).await.unwrap();
    reopened.delete_conversation(id).await.unwrap();
    assert_ne!(store.conversation_revisions(vec![]).await.unwrap(), before);
    assert_eq!(counts().await.unwrap(), (0, 0));
}

#[tokio::test]
async fn older_heartbeat_previews_do_not_drift_with_newer_replies() {
    use crate::domain::scheduling::ExecutionPage;
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path()).await.unwrap();
    let agent = store.list_agents().await.unwrap()[0].id;
    let id = store
        .create_conversation(agent, CreateConversationRequest { title: None })
        .await
        .unwrap()
        .id;
    store
        .database
        .call(move |conn| {
            let start = Utc::now();
            for i in 0..3 {
                let at = start + chrono::Duration::minutes(i);
                let end = at + chrono::Duration::seconds(30);
                let message: ChatMessage = serde_json::from_value(serde_json::json!({
                    "id":Uuid::new_v4(),"agent_id":agent,"conversation_id":id,"role":"assistant",
                    "content":format!("reply {i}"),"created_at":at
                }))?;
                conversation_db::append_messages_conn(conn, id, &[message])?;
                conn.execute(
                    "INSERT INTO conversation_heartbeat_executions
                (id,conversation_id,scheduled_at,started_at,finished_at,status)
                VALUES(?1,?2,?3,?3,?4,'completed')",
                    params![
                        Uuid::new_v4().to_string(),
                        id.to_string(),
                        at.to_rfc3339(),
                        end.to_rfc3339()
                    ],
                )?;
            }
            let latest = scheduling::list_heartbeat_executions_conn(
                conn,
                id,
                ExecutionPage {
                    before: None,
                    limit: Some(1),
                },
            )?;
            let earlier = scheduling::list_heartbeat_executions_conn(
                conn,
                id,
                ExecutionPage {
                    before: Some(latest[0].id),
                    limit: Some(2),
                },
            )?;
            assert_eq!(latest[0].output_preview.as_deref(), Some("reply 2"));
            assert_eq!(earlier[0].output_preview.as_deref(), Some("reply 1"));
            assert_eq!(earlier[1].output_preview.as_deref(), Some("reply 0"));
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn large_history_reads_only_the_requested_tail_and_reuses_repair_progress() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path()).await.unwrap();
    let agent = store.list_agents().await.unwrap()[0].id;
    let id = store
        .create_conversation(agent, CreateConversationRequest { title: None })
        .await
        .unwrap()
        .id;
    store.database.call(move |conn| {
        conn.execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<20000)
             INSERT INTO conversation_messages
                (id,conversation_id,agent_id,role,content,status,created_at,tool_calls_json,tool_call_id)
             SELECT printf('00000000-0000-0000-0000-%012d',i), ?1, ?2,
                CASE i%4 WHEN 1 THEN 'user' WHEN 3 THEN 'tool' ELSE 'assistant' END, 'ok', 'done', ?3,
                CASE WHEN i%4=2 THEN json_array(json_object('id',cast(i as text))) END,
                CASE WHEN i%4=3 THEN cast(i-1 as text) END FROM n",
            params![id.to_string(), agent.to_string(), Utc::now().to_rfc3339()],
        )?;
        conn.execute("UPDATE conversations SET message_count=20000 WHERE id=?1", [id.to_string()])?;
        conversation_db::repair_incomplete_tool_calls_conn(conn, id)?;
        // Even an empty image history should not visit 20,000 message rows.
        let mut stmt = conn.prepare(conversation_attachments::RECENT_IMAGES_SQL)?;
        assert!(stmt.query([id.to_string()])?.next()?.is_none());
        assert!(stmt.get_status(rusqlite::StatementStatus::VmStep) < 100);
        drop(stmt);
        let checked: i64 = conn.query_row(
            "SELECT checked_seq FROM conversation_repair_progress WHERE conversation_id=?1",
            [id.to_string()],
            |r| r.get(0),
        )?;
        assert_eq!(checked, 20000);
        conversation_db::repair_incomplete_tool_calls_conn(conn, id)?;
        let page = conversation_db::read_message_page_conn(conn, id, None, 80, true)?;
        assert_eq!(page.messages.len(), 80);
        let older = conversation_db::read_message_page_conn(conn, id, page.next_cursor, 80, true)?;
        assert_eq!(older.messages.len(), 80);
        assert_eq!(
            older.messages.last().unwrap().id.to_string(),
            "00000000-0000-0000-0000-000000019920"
        );
        Ok(())
    }).await.unwrap();
}
