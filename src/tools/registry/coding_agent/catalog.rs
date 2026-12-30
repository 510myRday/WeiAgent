//! T3's MCP capabilities response is a shortlist. For the local server its
//! provider snapshots contain the full catalog, including legacy models.
use super::*;
use crate::domain::{CodingAgentModel, McpServer, McpTransport};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

fn settings_url(server: &McpServer) -> Option<reqwest::Url> {
    let (McpTransport::StreamableHttp { url, .. } | McpTransport::Sse { url, .. }) =
        &server.transport
    else {
        return None;
    };
    let mut url = reqwest::Url::parse(url).ok()?;
    let host = url
        .host_str()?
        .trim_matches(['[', ']'])
        .trim_end_matches('.');
    let local = host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    if !local
        || !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    url.set_path("/settings/providers");
    url.set_query(None);
    url.set_fragment(None);
    Some(url)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    instance_id: String,
    driver: String,
    models: Vec<Model>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Model {
    slug: String,
    name: Option<String>,
    #[serde(default)]
    is_custom: bool,
    capabilities: Option<Options>,
}
#[derive(Deserialize)]
struct Options {
    #[serde(default, rename = "optionDescriptors")]
    descriptors: Vec<Value>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Preferences {
    hidden_models: HashSet<String>,
    model_order: Vec<String>,
}
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Settings {
    provider_model_preferences: HashMap<String, Preferences>,
}

fn option(desc: &Value) -> Option<Value> {
    let id = desc["id"].as_str()?;
    let mut default = desc.get("defaultValue");
    let values = if desc["type"] == "boolean" {
        json!([false, true])
    } else {
        let mut values = Vec::new();
        for choice in desc["options"].as_array()? {
            let value = choice.get("id")?;
            if choice["isDefault"] == true {
                default = Some(value);
            }
            values.push(value.clone());
        }
        Value::Array(values)
    };
    let mut result = json!({"id":id,"values":values});
    if let Some(d) = default
        && values.as_array()?.contains(d)
    {
        result["default"] = d.clone();
    }
    Some(result)
}

fn apply_snapshot(provider: &mut CodingAgentProvider, snapshot: Snapshot, prefs: &Preferences) {
    if snapshot.instance_id != provider.provider_instance_id
        || snapshot.driver != provider.driver_kind
    {
        return;
    }
    let mut ids = HashSet::new();
    let mut models: Vec<_> = snapshot
        .models
        .into_iter()
        .filter(|m| {
            !m.slug.is_empty()
                && (m.is_custom || !prefs.hidden_models.contains(&m.slug))
                && ids.insert(m.slug.clone())
        })
        .collect();
    // Ignore stale snapshots. Never replace live model metadata or mix accounts.
    if models.len() as u64 != (provider.models.len() as u64).saturating_add(provider.omitted_models)
        || !provider.models.iter().all(|m| ids.contains(&m.id))
    {
        return;
    }
    let order: HashMap<_, _> = prefs
        .model_order
        .iter()
        .enumerate()
        .map(|(i, k)| (k, i))
        .collect();
    models.sort_by_key(|m| order.get(&m.slug).copied().unwrap_or(usize::MAX));
    let mut live: HashMap<_, _> = std::mem::take(&mut provider.models)
        .into_iter()
        .map(|m| (m.id.clone(), m))
        .collect();
    provider.models = models
        .into_iter()
        .map(|model| {
            live.remove(&model.slug)
                .unwrap_or_else(|| CodingAgentModel {
                    label: model
                        .name
                        .filter(|name| !name.eq_ignore_ascii_case(&model.slug)),
                    id: model.slug,
                    favorite: false,
                    options: model
                        .capabilities
                        .map(|c| c.descriptors.iter().filter_map(option).collect())
                        .unwrap_or_default(),
                })
        })
        .collect();
    provider.omitted_models = 0;
}

async fn read_json<T: serde::de::DeserializeOwned>(path: PathBuf) -> Option<T> {
    let meta = tokio::fs::symlink_metadata(&path).await.ok()?;
    if !meta.is_file() || meta.len() > 16 * 1024 * 1024 {
        return None;
    }
    serde_json::from_slice(&tokio::fs::read(path).await.ok()?).ok()
}

async fn local_models(root: &Path, port: u16, providers: &mut [CodingAgentProvider]) {
    #[derive(Deserialize)]
    struct Runtime {
        port: u16,
    }
    let Some(runtime) = read_json::<Runtime>(root.join("userdata/server-runtime.json")).await
    else {
        return;
    };
    if runtime.port != port {
        return;
    }
    let settings = read_json::<Settings>(root.join("userdata/settings.json"))
        .await
        .unwrap_or_default();
    for provider in providers.iter_mut().filter(|p| p.omitted_models > 0) {
        let key = &provider.provider_instance_id;
        if key.is_empty() || key.contains(['/', '\\', ':']) || key == "." || key == ".." {
            continue;
        }
        let path = root.join("caches").join(format!("{key}.json"));
        if let Some(snapshot) = read_json::<Snapshot>(path).await {
            let prefs = settings.provider_model_preferences.get(key);
            apply_snapshot(provider, snapshot, prefs.unwrap_or(&Preferences::default()));
        }
    }
}

pub(crate) async fn load(
    manager: &crate::tools::mcp::McpManager,
    server: &McpServer,
    selected: Option<&str>,
) -> AppResult<CodingAgentCapabilities> {
    let mut caps = load_capabilities(manager, server.id).await?;
    if let Some(url) = settings_url(server) {
        caps.providers_url = Some(url.to_string());
        if caps.providers.iter().any(|p| p.omitted_models > 0)
            && let Some(port) = url.port_or_known_default()
            && let Some(root) = std::env::var_os("T3CODE_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .or_else(|| crate::fsutil::home_dir().map(|h| h.join(".t3")))
        {
            local_models(&root, port, &mut caps.providers).await;
        }
    }
    // A custom server may not have local snapshots. Recover the selected model
    // and additional pages from MCP without making the user type a query.
    if caps.providers.iter().any(|p| p.omitted_models > 0) {
        let mut terms = Vec::<String>::new();
        if let Some(id) = selected.filter(|s| !s.is_empty() && s.chars().count() <= 200) {
            terms.push(id.into());
        }
        for p in caps.providers.iter().filter(|p| p.omitted_models > 0) {
            // T3 caps an individual query too. Start with a family, then narrow by version.
            for model in &p.models {
                for prefix in [model.id.split_once('-'), model.id.rsplit_once('-')]
                    .into_iter()
                    .flatten()
                    .map(|(key, _)| key)
                {
                    if !prefix.is_empty()
                        && prefix.chars().count() <= 200
                        && !terms.iter().any(|s| s == prefix)
                    {
                        terms.push(prefix.into());
                    }
                }
                if terms.len() >= 8 {
                    break;
                }
            }
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
        for term in terms.into_iter().take(8) {
            if caps.providers.iter().all(|p| p.omitted_models == 0) {
                break;
            }
            if !matches!(
                tokio::time::timeout_at(deadline, supplement(manager, server.id, &mut caps, &term))
                    .await,
                Ok(Ok(()))
            ) {
                break;
            }
        }
    }
    Ok(caps)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider() -> CodingAgentProvider {
        parse_capabilities(
            &json!({"providers":[{"providerInstanceId":"codex","driverKind":"codex",
            "models":[{"id":"new","favorite":true},{"id":"new"}],"omittedModels":1}]}),
            &json!({"projects":[]}),
        )
        .unwrap()
        .providers
        .remove(0)
    }

    #[tokio::test]
    async fn complete_catalog_matches_server_instance_and_visibility() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("userdata")).unwrap();
        std::fs::create_dir(root.join("caches")).unwrap();
        std::fs::write(
            root.join("userdata/server-runtime.json"),
            r#"{"port":3773}"#,
        )
        .unwrap();
        std::fs::write(root.join("userdata/settings.json"),r#"{"providerModelPreferences":{"codex":{"modelOrder":["old"],"hiddenModels":["hidden"]}}}"#).unwrap();
        let path = root.join("caches/codex.json");
        let mut cache = json!({"instanceId":"other","driver":"codex","models":[
            {"slug":"new"},{"slug":"hidden"},{"slug":"old","name":"Legacy","capabilities":{"optionDescriptors":[
                {"id":"effort","type":"select","options":[{"id":"low"},{"id":"high","isDefault":true}]},
                {"id":"fast","type":"boolean"}
            ]}},{"slug":"old"}
        ]});
        let mut providers = [provider()];
        std::fs::write(&path, cache.to_string()).unwrap();
        local_models(root, 3773, &mut providers).await;
        assert_eq!(providers[0].models.len(), 1);
        cache["instanceId"] = json!("codex");
        std::fs::write(&path, cache.to_string()).unwrap();
        local_models(root, 1234, &mut providers).await;
        assert_eq!(providers[0].omitted_models, 1);
        local_models(root, 3773, &mut providers).await;
        let p = &providers[0];
        assert_eq!(p.omitted_models, 0);
        assert_eq!(p.models.len(), 2);
        assert_eq!(p.models[0].id, "old");
        assert_eq!(p.models[0].label.as_deref(), Some("Legacy"));
        assert_eq!(p.models[0].options[0]["default"], "high");
        assert_eq!(p.models[0].options[1]["values"], json!([false, true]));
        assert!(p.models[1].favorite);
    }

    #[test]
    fn ignores_stale_or_mismatched_catalogs() {
        let mut p = provider();
        for snapshot in [
            json!({"instanceId":"codex","driver":"codex","models":[{"slug":"gone"},{"slug":"old"}]}),
            json!({"instanceId":"codex","driver":"codex","models":[{"slug":"new"}]}),
            json!({"instanceId":"codex","driver":"other","models":[{"slug":"new"},{"slug":"old"}]}),
        ] {
            apply_snapshot(
                &mut p,
                serde_json::from_value(snapshot).unwrap(),
                &Preferences::default(),
            );
            assert_eq!(p.models.len(), 1);
            assert_eq!(p.omitted_models, 1);
        }
    }
}
