use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::HashMap;
use uuid::Uuid;

use crate::{
    domain::{
        ApiKeyStrategy, CreateModelProviderRequest, DEFAULT_CONTEXT_SIZE, ImageModelConfig,
        ModelConfig, ModelProvider, ModelProviderResponse, ProviderType,
        UpdateModelProviderRequest,
        merge_api_keys_with_labels,
    },
    error::{AppError, AppResult},
    storage::{
        sql_util::enum_value,
        store::Store,
        validation::{normalize_models, validate_non_empty},
    },
};

fn validate_subscription(provider: &ModelProvider) -> AppResult<()> {
    if provider.provider_type == ProviderType::ChatGptSubscription
        && (provider.base_url != crate::llm::chatgpt::RESOURCE || !provider.api_keys.is_empty())
    {
        return Err(AppError::BadRequest(
            "ChatGPT requires the official endpoint and OAuth sign-in".into(),
        ));
    }
    Ok(())
}

// Before sign-in and when all models are disabled, a subscription can have
// an empty selection. API providers still require at least one model.
fn enabled_models(models: Vec<String>, kind: &ProviderType) -> AppResult<Vec<String>> {
    if *kind == ProviderType::ChatGptSubscription && models.is_empty() {
        return Ok(models);
    }
    normalize_models(models)
}

impl Store {
    pub async fn list_model_providers(&self) -> AppResult<Vec<ModelProviderResponse>> {
        let providers = self.read_providers().await?;
        Ok(providers
            .iter()
            .map(ModelProviderResponse::from)
            .collect::<Vec<_>>())
    }

    pub async fn create_model_provider(
        &self,
        request: CreateModelProviderRequest,
    ) -> AppResult<ModelProviderResponse> {
        let provider_type = request.provider_type;
        let name = validate_non_empty("provider name", &request.name)?;
        let base_url = validate_non_empty("base_url", &request.base_url)?;
        let (api_keys, api_key_labels) =
            merge_api_keys_with_labels(&[], &[], &request.api_keys, &request.api_key_labels);
        let models = enabled_models(request.models, &provider_type)?;
        let model_configs =
            normalize_model_configs_for_provider(&models, request.model_configs, &provider_type)?;
        validate_extra_body(&request.extra_body)?;
        let proxy_url = normalize_provider_proxy_url(request.proxy_url)?;
        let image_generation_url = normalize_optional_url(request.image_generation_url)?;
        let image_edit_url = normalize_optional_url(request.image_edit_url)?;

        let _guard = self.provider_lock.lock().await;
        let now = Utc::now();
        let provider = ModelProvider {
            id: Uuid::new_v4(),
            provider_type,
            name,
            base_url,
            image_generation_url,
            image_edit_url,
            api_keys,
            api_key_labels,
            key_strategy: request.key_strategy,
            models,
            model_configs,
            extra_body: request.extra_body,
            prompt_cache: request.prompt_cache,
            cache_capabilities: request.cache_capabilities,
            proxy_url,
            created_at: now,
            updated_at: now,
        };
        validate_subscription(&provider)?;
        let stored = provider.clone();
        self.database
            .call(move |connection| upsert_provider_conn(connection, &stored))
            .await?;
        Ok(ModelProviderResponse::from(&provider))
    }

    pub async fn update_model_provider(
        &self,
        id: Uuid,
        request: UpdateModelProviderRequest,
    ) -> AppResult<ModelProviderResponse> {
        let _guard = self.provider_lock.lock().await;
        let _agents_guard = self.agents_lock.lock().await;
        let mut providers = self
            .database
            .call(|connection| read_providers_conn(connection))
            .await?;
        let mut agents = self.read_agents_unlocked().await?;
        let mut agents_changed = false;
        let provider = providers
            .iter_mut()
            .find(|provider| provider.id == id)
            .ok_or(AppError::NotFound)?;
        if request.provider_type == Some(crate::domain::ProviderType::OpenAiImages)
            && agents
                .iter()
                .any(|agent| agent.model_provider_id == provider.id)
        {
            return Err(AppError::BadRequest(
                "cannot convert a provider used by agent chat models into an image provider"
                    .to_string(),
            ));
        }
        let previous_models = provider.models.clone();

        if let Some(provider_type) = request.provider_type {
            if provider_type != provider.provider_type
                && (provider_type == ProviderType::ChatGptSubscription
                    || provider.provider_type == ProviderType::ChatGptSubscription)
            {
                return Err(AppError::BadRequest(
                    "Create a separate ChatGPT subscription provider".into(),
                ));
            }
            provider.provider_type = provider_type;
        }
        if let Some(name) = request.name {
            provider.name = validate_non_empty("provider name", &name)?;
        }
        if let Some(base_url) = request.base_url {
            provider.base_url = validate_non_empty("base_url", &base_url)?;
        }
        if let Some(image_generation_url) = request.image_generation_url {
            provider.image_generation_url = normalize_optional_url(image_generation_url)?;
        }
        if let Some(image_edit_url) = request.image_edit_url {
            provider.image_edit_url = normalize_optional_url(image_edit_url)?;
        }
        if let Some(submitted) = request.api_keys {
            let submitted_labels = request.api_key_labels.as_deref().unwrap_or_default();
            let (api_keys, api_key_labels) = merge_api_keys_with_labels(
                &provider.api_keys,
                &provider.api_key_labels,
                &submitted,
                submitted_labels,
            );
            provider.api_keys = api_keys;
            provider.api_key_labels = api_key_labels;
        } else if let Some(labels) = request.api_key_labels {
            provider.api_key_labels = labels
                .into_iter()
                .map(|label| label.trim().to_string())
                .chain(std::iter::repeat(String::new()))
                .take(provider.api_keys.len())
                .collect();
        }
        if let Some(key_strategy) = request.key_strategy {
            provider.key_strategy = key_strategy;
        }
        let requested_model_configs = request.model_configs;
        if let Some(models) = request.models {
            let models = enabled_models(models, &provider.provider_type)?;
            for agent in agents
                .iter_mut()
                .filter(|agent| agent.model_provider_id == provider.id)
            {
                if !models.contains(&agent.model_id) {
                    agent.model_id = String::new();
                    agent.updated_at = Utc::now();
                    agents_changed = true;
                }
            }
            provider.models = models;
        }
        provider.model_configs = normalize_model_configs_for_provider(
            &provider.models,
            requested_model_configs.unwrap_or_else(|| provider.model_configs.clone()),
            &provider.provider_type,
        )?;
        if let Some(extra_body) = request.extra_body {
            validate_extra_body(&extra_body)?;
            provider.extra_body = extra_body;
        }
        if let Some(prompt_cache) = request.prompt_cache {
            provider.prompt_cache = prompt_cache;
        }
        if let Some(cache_capabilities) = request.cache_capabilities {
            provider.cache_capabilities = cache_capabilities;
        }
        if let Some(proxy_url) = request.proxy_url {
            provider.proxy_url = normalize_provider_proxy_url(proxy_url)?;
        }

        validate_subscription(provider)?;
        provider.updated_at = Utc::now();
        let removed_models = previous_models
            .into_iter()
            .filter(|model| !provider.models.contains(model))
            .collect::<Vec<_>>();
        let clear_all_bindings = provider.provider_type != ProviderType::OpenAiImages;
        let updated = provider.clone();
        let stored = updated.clone();
        self.database
            .call(move |connection| {
                let tx = connection.transaction()?;
                if clear_all_bindings {
                    crate::storage::tool_settings::clear_image_generation_bindings_conn(
                        &tx, id, None,
                    )?;
                } else {
                    for model_id in &removed_models {
                        crate::storage::tool_settings::clear_image_generation_bindings_conn(
                            &tx,
                            id,
                            Some(model_id),
                        )?;
                    }
                }
                if agents_changed {
                    crate::storage::agents::write_agents_tx(&tx, &agents)?;
                }
                upsert_provider_conn(&tx, &stored)?;
                tx.commit()?;
                Ok(())
            })
            .await?;
        Ok(ModelProviderResponse::from(&updated))
    }

    pub async fn delete_model_provider(&self, id: Uuid) -> AppResult<()> {
        let _guard = self.provider_lock.lock().await;
        let _agents_guard = self.agents_lock.lock().await;
        let mut agents = self.read_agents_unlocked().await?;
        let mut agents_changed = false;
        for agent in agents
            .iter_mut()
            .filter(|agent| agent.model_provider_id == id)
        {
            agent.model_provider_id = Uuid::nil();
            agent.model_id.clear();
            agent.updated_at = Utc::now();
            agents_changed = true;
        }

        let deleted = self
            .database
            .call(move |connection| {
                let tx = connection.transaction()?;
                crate::storage::tool_settings::clear_image_generation_bindings_conn(&tx, id, None)?;
                let deleted = delete_provider_conn(&tx, id)?;
                if !deleted {
                    return Err(AppError::NotFound);
                }
                if agents_changed {
                    crate::storage::agents::write_agents_tx(&tx, &agents)?;
                }
                tx.commit()?;
                Ok(deleted)
            })
            .await?;
        debug_assert!(deleted);
        self.chatgpt.forget(id).await?;
        Ok(())
    }

    pub async fn get_model_provider(&self, id: Uuid) -> AppResult<ModelProvider> {
        self.database
            .read(move |connection| get_provider_conn(connection, id))
            .await
    }
}

#[cfg(test)]
fn normalize_model_configs(
    models: &[String],
    configs: Vec<ModelConfig>,
) -> AppResult<Vec<ModelConfig>> {
    normalize_model_configs_for_provider(models, configs, &ProviderType::OpenAiCompatible)
}

fn normalize_model_configs_for_provider(
    models: &[String],
    configs: Vec<ModelConfig>,
    provider_type: &ProviderType,
) -> AppResult<Vec<ModelConfig>> {
    let mut configs_by_id = configs
        .into_iter()
        .map(|mut config| {
            config.model_id = config.model_id.trim().to_string();
            (config.model_id.clone(), config)
        })
        .filter(|(model_id, _)| !model_id.is_empty())
        .collect::<HashMap<_, _>>();

    // A subscription keeps its full catalog in model_configs, including
    // disabled models and their preferences. Only models can be selected.
    let mut catalog = models.to_vec();
    if *provider_type == ProviderType::ChatGptSubscription {
        catalog.extend(configs_by_id.keys().cloned());
        catalog.sort();
        catalog.dedup();
    }
    catalog
        .iter()
        .map(|model_id| {
            let mut config = configs_by_id
                .remove(model_id)
                .unwrap_or_else(|| default_model_config(model_id, provider_type));
            validate_context_size(config.context_size)?;
            validate_model_price("input_price", config.input_price)?;
            validate_model_price("output_price", config.output_price)?;
            validate_model_price("cache_write_price", config.cache_write_price)?;
            validate_model_price("cache_read_price", config.cache_read_price)?;
            normalize_image_options(&mut config.image_options)?;
            Ok(config)
        })
        .collect()
}

fn default_model_config(model_id: &str, provider_type: &ProviderType) -> ModelConfig {
    ModelConfig {
        model_id: model_id.to_string(),
        multimodal: false,
        thinking: false,
        context_size: DEFAULT_CONTEXT_SIZE,
        input_price: None,
        output_price: None,
        cache_write_price: None,
        cache_read_price: None,
        image_options: (*provider_type == ProviderType::OpenAiImages).then(|| ImageModelConfig {
            size: Some("auto".to_string()),
            quality: Some("auto".to_string()),
            n: Some(1),
            output_format: None,
            output_compression: None,
            background: Some("auto".to_string()),
            moderation: Some("auto".to_string()),
            style: None,
            response_format: None,
            input_fidelity: None,
        }),
    }
}

fn normalize_optional_url(value: Option<String>) -> AppResult<Option<String>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let value = value.trim().to_string();
    if value.is_empty() {
        return Ok(None);
    }
    let parsed = reqwest::Url::parse(&value)
        .map_err(|_| AppError::BadRequest("image endpoint URL must be valid".to_string()))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(AppError::BadRequest(
            "image endpoint URL must use http or https".to_string(),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(AppError::BadRequest(
            "image endpoint URL cannot contain credentials".to_string(),
        ));
    }
    Ok(Some(value))
}

fn normalize_image_options(options: &mut Option<ImageModelConfig>) -> AppResult<()> {
    let Some(config) = options.as_mut() else {
        return Ok(());
    };
    config.size = normalized_optional_string(config.size.take());
    config.quality = normalized_enum(
        "image quality",
        config.quality.take(),
        &[
            "auto", "low", "medium", "high", "xhigh", "max", "standard", "hd",
        ],
    )?;
    config.output_format = normalized_enum(
        "image output_format",
        config.output_format.take(),
        &["png", "jpeg", "webp", "gif", "svg"],
    )?;
    config.background = normalized_enum(
        "image background",
        config.background.take(),
        &["auto", "opaque", "transparent"],
    )?;
    config.moderation = normalized_enum(
        "image moderation",
        config.moderation.take(),
        &["auto", "low"],
    )?;
    config.style = normalized_enum("image style", config.style.take(), &["vivid", "natural"])?;
    config.response_format = normalized_enum(
        "image response_format",
        config.response_format.take(),
        &["b64_json", "url"],
    )?;
    config.input_fidelity = normalized_enum(
        "image input_fidelity",
        config.input_fidelity.take(),
        &["low", "high"],
    )?;
    if config.n.is_some_and(|value| !(1..=10).contains(&value)) {
        return Err(AppError::BadRequest(
            "image n must be between 1 and 10".to_string(),
        ));
    }
    if config.output_compression.is_some_and(|value| value > 100) {
        return Err(AppError::BadRequest(
            "image output_compression must be between 0 and 100".to_string(),
        ));
    }
    if config == &ImageModelConfig::default() {
        *options = None;
    }
    Ok(())
}

fn normalized_optional_string(value: Option<String>) -> Option<String> {
    value.and_then(|value| {
        let value = value.trim().to_string();
        (!value.is_empty()).then_some(value)
    })
}

fn normalized_enum(
    field: &str,
    value: Option<String>,
    allowed: &[&str],
) -> AppResult<Option<String>> {
    let value = normalized_optional_string(value);
    if value
        .as_deref()
        .is_some_and(|value| !allowed.contains(&value))
    {
        return Err(AppError::BadRequest(format!(
            "{field} has an unsupported value"
        )));
    }
    Ok(value)
}

fn validate_context_size(context_size: u32) -> AppResult<()> {
    if context_size == 0 {
        return Err(AppError::BadRequest(
            "context_size must be a positive integer".to_string(),
        ));
    }
    Ok(())
}

fn validate_model_price(field: &str, price: Option<f64>) -> AppResult<()> {
    if price.is_none_or(|value| value.is_finite() && value >= 0.0) {
        return Ok(());
    }
    Err(AppError::BadRequest(format!(
        "{field} must be a non-negative finite number"
    )))
}

fn normalize_provider_proxy_url(value: Option<String>) -> AppResult<Option<String>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    if !(value.starts_with("http://")
        || value.starts_with("https://")
        || value.starts_with("socks4://")
        || value.starts_with("socks4a://")
        || value.starts_with("socks5://")
        || value.starts_with("socks5h://")
        || value.starts_with("socks://"))
    {
        return Err(AppError::BadRequest(
            "provider proxy_url must start with http://, https://, socks4://, socks4a://, socks5:// or socks5h://"
                .to_string(),
        ));
    }
    Ok(Some(value.to_string()))
}

fn validate_extra_body(extra_body: &serde_json::Value) -> AppResult<()> {
    if extra_body.is_null() || extra_body.is_object() {
        return Ok(());
    }
    Err(AppError::BadRequest(
        "extra_body must be a JSON object".to_string(),
    ))
}

const API_KEY_SEPARATOR: char = '\n';

pub fn read_providers_conn(conn: &Connection) -> AppResult<Vec<ModelProvider>> {
    let mut stmt = conn.prepare(
        "SELECT id, provider_type, name, base_url, api_key, key_strategy, models_json,
                model_configs_json, extra_body_json, prompt_cache_json, cache_capabilities_json, proxy_url,
                image_generation_url, image_edit_url, api_key_labels_json, created_at, updated_at
         FROM model_providers
         ORDER BY created_at ASC, id ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(ProviderRow {
            id: row.get(0)?,
            provider_type: row.get(1)?,
            name: row.get(2)?,
            base_url: row.get(3)?,
            api_key: row.get(4)?,
            key_strategy: row.get(5)?,
            models_json: row.get(6)?,
            model_configs_json: row.get(7)?,
            extra_body_json: row.get(8)?,
            prompt_cache_json: row.get(9)?,
            cache_capabilities_json: row.get(10)?,
            proxy_url: row.get(11)?,
            image_generation_url: row.get(12)?,
            image_edit_url: row.get(13)?,
            api_key_labels_json: row.get(14)?,
            created_at: row.get(15)?,
            updated_at: row.get(16)?,
        })
    })?;

    let mut providers = Vec::new();
    for row in rows {
        providers.push(row_to_provider(row?)?);
    }
    Ok(providers)
}

pub(super) fn get_provider_conn(conn: &Connection, id: Uuid) -> AppResult<ModelProvider> {
    let mut statement = conn.prepare(
        "SELECT id, provider_type, name, base_url, api_key, key_strategy, models_json,
                model_configs_json, extra_body_json, prompt_cache_json, cache_capabilities_json, proxy_url,
                image_generation_url, image_edit_url, api_key_labels_json, created_at, updated_at
         FROM model_providers WHERE id = ?1",
    )?;
    let row = statement
        .query_row([id.to_string()], |row| {
            Ok(ProviderRow {
                id: row.get(0)?,
                provider_type: row.get(1)?,
                name: row.get(2)?,
                base_url: row.get(3)?,
                api_key: row.get(4)?,
                key_strategy: row.get(5)?,
                models_json: row.get(6)?,
                model_configs_json: row.get(7)?,
                extra_body_json: row.get(8)?,
                prompt_cache_json: row.get(9)?,
                cache_capabilities_json: row.get(10)?,
                proxy_url: row.get(11)?,
                image_generation_url: row.get(12)?,
                image_edit_url: row.get(13)?,
                api_key_labels_json: row.get(14)?,
                created_at: row.get(15)?,
                updated_at: row.get(16)?,
            })
        })
        .optional()?;
    row.map(row_to_provider)
        .transpose()?
        .ok_or(AppError::NotFound)
}

pub(super) fn upsert_provider_conn(conn: &Connection, provider: &ModelProvider) -> AppResult<()> {
    let provider_type = enum_value(&provider.provider_type)?;
    let key_strategy = enum_value(&provider.key_strategy)?;
    let api_key = join_api_keys(&provider.api_keys);
    let models_json = serde_json::to_string(&provider.models)?;
    let model_configs_json = serde_json::to_string(&provider.model_configs)?;
    let extra_body_json = serde_json::to_string(&provider.extra_body)?;
    let prompt_cache_json = serde_json::to_string(&provider.prompt_cache)?;
    let cache_capabilities_json = serde_json::to_string(&provider.cache_capabilities)?;
    let api_key_labels_json = serde_json::to_string(&provider.api_key_labels)?;
    conn.execute(
        "INSERT INTO model_providers (
            id, provider_type, name, base_url, api_key, key_strategy, models_json,
            model_configs_json, extra_body_json, prompt_cache_json, cache_capabilities_json, proxy_url,
            image_generation_url, image_edit_url, api_key_labels_json, created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
         ON CONFLICT(id) DO UPDATE SET
            provider_type = excluded.provider_type,
            name = excluded.name,
            base_url = excluded.base_url,
            api_key = excluded.api_key,
            key_strategy = excluded.key_strategy,
            models_json = excluded.models_json,
            model_configs_json = excluded.model_configs_json,
            extra_body_json = excluded.extra_body_json,
            prompt_cache_json = excluded.prompt_cache_json,
            cache_capabilities_json = excluded.cache_capabilities_json,
            proxy_url = excluded.proxy_url,
            image_generation_url = excluded.image_generation_url,
            image_edit_url = excluded.image_edit_url,
            api_key_labels_json = excluded.api_key_labels_json,
            updated_at = excluded.updated_at",
        params![
            provider.id.to_string(),
            provider_type,
            provider.name,
            provider.base_url,
            api_key,
            key_strategy,
            models_json,
            model_configs_json,
            extra_body_json,
            prompt_cache_json,
            cache_capabilities_json,
            provider.proxy_url,
            provider.image_generation_url,
            provider.image_edit_url,
            api_key_labels_json,
            provider.created_at.to_rfc3339(),
            provider.updated_at.to_rfc3339(),
        ],
    )?;
    Ok(())
}

fn join_api_keys(api_keys: &[String]) -> String {
    api_keys
        .iter()
        .map(|key| key.trim())
        .filter(|key| !key.is_empty())
        .collect::<Vec<_>>()
        .join(&API_KEY_SEPARATOR.to_string())
}

fn split_api_keys(api_key: &str) -> Vec<String> {
    api_key
        .split(API_KEY_SEPARATOR)
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(ToString::to_string)
        .collect()
}

pub(super) fn delete_provider_conn(conn: &Connection, id: Uuid) -> AppResult<bool> {
    Ok(conn.execute(
        "DELETE FROM model_providers WHERE id = ?1",
        [id.to_string()],
    )? > 0)
}

struct ProviderRow {
    id: String,
    provider_type: String,
    name: String,
    base_url: String,
    api_key: String,
    key_strategy: String,
    models_json: String,
    model_configs_json: String,
    extra_body_json: String,
    prompt_cache_json: String,
    cache_capabilities_json: String,
    proxy_url: Option<String>,
    image_generation_url: Option<String>,
    image_edit_url: Option<String>,
    api_key_labels_json: String,
    created_at: String,
    updated_at: String,
}

fn row_to_provider(row: ProviderRow) -> AppResult<ModelProvider> {
    let provider_type: ProviderType =
        serde_json::from_value(serde_json::Value::String(row.provider_type))?;
    // Tolerate unknown strategy values so a listing never bricks on bad data.
    let key_strategy: ApiKeyStrategy =
        serde_json::from_value(serde_json::Value::String(row.key_strategy)).unwrap_or_default();
    let models: Vec<String> = serde_json::from_str(&row.models_json)?;
    let model_configs: Vec<ModelConfig> = serde_json::from_str(&row.model_configs_json)?;
    let extra_body: serde_json::Value = serde_json::from_str(&row.extra_body_json)?;
    let prompt_cache = serde_json::from_str(&row.prompt_cache_json)?;
    let cache_capabilities = serde_json::from_str(&row.cache_capabilities_json)?;
    let api_key_labels = serde_json::from_str(&row.api_key_labels_json).unwrap_or_default();
    let created_at = chrono::DateTime::parse_from_rfc3339(&row.created_at)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|error| crate::error::AppError::Database(error.to_string()))?;
    let updated_at = chrono::DateTime::parse_from_rfc3339(&row.updated_at)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|error| crate::error::AppError::Database(error.to_string()))?;
    Ok(ModelProvider {
        id: Uuid::parse_str(&row.id)
            .map_err(|error| crate::error::AppError::Database(error.to_string()))?,
        provider_type,
        name: row.name,
        base_url: row.base_url,
        api_keys: split_api_keys(&row.api_key),
        api_key_labels,
        key_strategy,
        models,
        model_configs,
        extra_body,
        prompt_cache,
        cache_capabilities,
        proxy_url: row.proxy_url,
        image_generation_url: row.image_generation_url,
        image_edit_url: row.image_edit_url,
        created_at,
        updated_at,
    })
}

#[cfg(test)]
mod tests {
    use super::{normalize_model_configs, normalize_optional_url, validate_extra_body};
    use crate::domain::{ImageModelConfig, ModelConfig};

    #[test]
    fn extra_body_accepts_objects_and_null() {
        assert!(validate_extra_body(&serde_json::Value::Null).is_ok());
        assert!(validate_extra_body(&serde_json::json!({"temperature": 0.2})).is_ok());
    }

    #[test]
    fn extra_body_rejects_non_objects() {
        assert!(validate_extra_body(&serde_json::json!(["invalid"])).is_err());
    }

    #[test]
    fn model_configs_follow_the_model_list_and_fill_defaults() {
        let configs = normalize_model_configs(
            &["model-a".to_string(), "model-b".to_string()],
            vec![ModelConfig {
                model_id: "model-b".to_string(),
                multimodal: true,
                thinking: false,
                context_size: 200_000,
                input_price: Some(0.25),
                output_price: Some(1.5),
                cache_write_price: Some(0.08),
                cache_read_price: Some(0.05),
                image_options: None,
            }],
        )
        .unwrap();

        assert_eq!(configs.len(), 2);
        assert_eq!(configs[0].model_id, "model-a");
        assert!(!configs[0].multimodal);
        assert_eq!(configs[0].context_size, 256_000);
        assert_eq!(configs[1].model_id, "model-b");
        assert!(configs[1].multimodal);
        assert_eq!(configs[1].context_size, 200_000);
        assert_eq!(configs[1].output_price, Some(1.5));
        assert_eq!(configs[1].cache_write_price, Some(0.08));
        assert_eq!(configs[1].cache_read_price, Some(0.05));
    }

    #[test]
    fn model_configs_reject_invalid_prices() {
        let result = normalize_model_configs(
            &["model-a".to_string()],
            vec![ModelConfig {
                model_id: "model-a".to_string(),
                multimodal: false,
                thinking: false,
                context_size: 128_000,
                input_price: Some(-0.01),
                output_price: None,
                cache_write_price: None,
                cache_read_price: None,
                image_options: None,
            }],
        );

        assert!(result.is_err());
    }

    #[test]
    fn model_configs_reject_zero_context_size() {
        let result = normalize_model_configs(
            &["model-a".to_string()],
            vec![ModelConfig {
                model_id: "model-a".to_string(),
                multimodal: false,
                thinking: false,
                context_size: 0,
                input_price: None,
                output_price: None,
                cache_write_price: None,
                cache_read_price: None,
                image_options: None,
            }],
        );

        assert!(result.is_err());
    }

    #[test]
    fn image_options_reject_invalid_ranges_and_values() {
        let result = normalize_model_configs(
            &["image-model".to_string()],
            vec![ModelConfig {
                model_id: "image-model".to_string(),
                multimodal: false,
                thinking: false,
                context_size: 128_000,
                input_price: None,
                output_price: None,
                cache_write_price: None,
                cache_read_price: None,
                image_options: Some(ImageModelConfig {
                    n: Some(11),
                    ..Default::default()
                }),
            }],
        );
        assert!(result.is_err());

        let result = normalize_model_configs(
            &["image-model".to_string()],
            vec![ModelConfig {
                model_id: "image-model".to_string(),
                multimodal: false,
                thinking: false,
                context_size: 128_000,
                input_price: None,
                output_price: None,
                cache_write_price: None,
                cache_read_price: None,
                image_options: Some(ImageModelConfig {
                    style: Some("unsupported".to_string()),
                    ..Default::default()
                }),
            }],
        );
        assert!(result.is_err());
    }

    #[test]
    fn image_options_accept_current_quality_and_output_formats() {
        for (quality, output_format) in [
            ("xhigh", "gif"),
            ("max", "svg"),
            ("auto", "png"),
            ("high", "webp"),
        ] {
            let result = normalize_model_configs(
                &["image-model".to_string()],
                vec![ModelConfig {
                    model_id: "image-model".to_string(),
                    multimodal: false,
                    thinking: false,
                    context_size: 128_000,
                    input_price: None,
                    output_price: None,
                    cache_write_price: None,
                    cache_read_price: None,
                    image_options: Some(ImageModelConfig {
                        quality: Some(quality.to_string()),
                        output_format: Some(output_format.to_string()),
                        ..Default::default()
                    }),
                }],
            )
            .unwrap();
            let options = result[0].image_options.as_ref().unwrap();
            assert_eq!(options.quality.as_deref(), Some(quality));
            assert_eq!(options.output_format.as_deref(), Some(output_format));
        }
    }

    #[test]
    fn image_endpoint_urls_require_http_or_https_without_credentials() {
        assert!(normalize_optional_url(Some("file:///tmp/image".to_string())).is_err());
        assert!(
            normalize_optional_url(Some("https://user:pass@example.test/images".to_string()))
                .is_err()
        );
        assert!(
            normalize_optional_url(Some("https://api.example.test/images".to_string())).is_ok()
        );
    }
}
