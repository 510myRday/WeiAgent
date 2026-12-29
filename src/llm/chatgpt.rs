//! Sign in with ChatGPT for locally hosted clients. Credentials never enter the
//! provider table, the frontend, inference request bodies or diagnostic logs.
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use axum::{Router, extract::Query, http::StatusCode, routing::get};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::Utc;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header, jwk::JwkSet};
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::{
    fs,
    net::TcpListener,
    sync::{Mutex, oneshot},
    task::AbortHandle,
};
use uuid::Uuid;

use crate::{
    domain::ModelProvider,
    error::{AppError, AppResult},
    fsutil::{ensure_private_dir, write_atomic},
    http_client::{HttpClientConfig, build_reqwest_client},
};

pub const RESOURCE: &str = "https://api.openai.com/v1";
const ISSUER: &str = "https://auth.openai.com";
const AUTHORIZE: &str = "https://auth.openai.com/api/accounts/authorize";
const TOKEN: &str = "https://auth.openai.com/api/accounts/oauth/token";
const REVOKE: &str = "https://auth.openai.com/api/accounts/oauth/revoke";
const JWKS: &str = "https://auth.openai.com/.well-known/jwks.json";
const DYNAMIC: &str = "dynamic_agent_client";
const SCOPE: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";

fn invalid(message: &str) -> AppError {
    AppError::BadRequest(message.into())
}

fn client(provider: &ModelProvider) -> AppResult<Client> {
    build_reqwest_client(
        HttpClientConfig::new()
            .no_redirects()
            .user_agent(super::http::APP_USER_AGENT)
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(20))
            .proxy_url(provider.proxy_url.as_deref()),
    )
    .map_err(|_| invalid("ChatGPT proxy configuration failed"))
}

#[derive(Serialize, Deserialize)]
struct Account {
    client_id: String,
    subject: String,
    email: Option<String>,
    session: Option<Session>,
}

#[derive(Serialize, Deserialize)]
struct Session {
    access_token: String,
    refresh_token: String,
    expires_at: i64,
    scope: String,
}

#[derive(Deserialize)]
struct Grant {
    access_token: String,
    refresh_token: String,
    token_type: String,
    expires_in: i64,
    id_token: Option<String>,
    scope: Option<String>,
}

impl Grant {
    fn into_session(self, previous_scope: Option<&str>) -> AppResult<Session> {
        let scope = self.scope.as_deref().or(previous_scope).unwrap_or_default();
        if !scope
            .split_ascii_whitespace()
            .any(|s| s == "chatgpt.tokens.use.direct")
        {
            return Err(invalid("ChatGPT plan usage was not granted"));
        }
        if !self.token_type.eq_ignore_ascii_case("bearer")
            || self.access_token.trim().is_empty()
            || self.refresh_token.trim().is_empty()
            || self.expires_in <= 0
        {
            return Err(invalid("Invalid ChatGPT token response"));
        }
        Ok(Session {
            access_token: self.access_token,
            refresh_token: self.refresh_token,
            expires_at: Utc::now().timestamp().saturating_add(self.expires_in),
            scope: scope.into(),
        })
    }
}

#[derive(Deserialize)]
struct Identity {
    sub: String,
    email: Option<String>,
    nonce: String,
    azp: Option<String>,
}

fn verify_identity(
    token: &str,
    keys: &JwkSet,
    client_id: &str,
    nonce: &str,
) -> AppResult<Identity> {
    let bad = || invalid("ChatGPT identity verification failed");
    let header = decode_header(token).map_err(|_| bad())?;
    let key = keys
        .find(header.kid.as_deref().ok_or_else(bad)?)
        .ok_or_else(bad)?;
    let key = DecodingKey::from_jwk(key).map_err(|_| bad())?;
    let mut validation = Validation::new(Algorithm::RS256);
    validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
    validation.set_issuer(&[ISSUER]);
    validation.set_audience(&[client_id]);
    validation.leeway = 0;
    let claims = decode::<Identity>(token, &key, &validation)
        .map_err(|_| bad())?
        .claims;
    if claims.nonce != nonce
        || claims.sub.is_empty()
        || claims.azp.as_deref().is_some_and(|v| v != client_id)
    {
        return Err(bad());
    }
    Ok(claims)
}

#[derive(Deserialize)]
struct Callback {
    state: String,
    code: Option<String>,
    client_id: Option<String>,
    error: Option<String>,
    iss: Option<String>,
}

struct Login {
    state: String,
    nonce: String,
    verifier: String,
    redirect: String,
    registration: Option<(String, String)>,
}

impl Login {
    fn new(port: u16, account: Option<Account>) -> Self {
        Self {
            state: Uuid::new_v4().to_string(),
            nonce: Uuid::new_v4().to_string(),
            verifier: format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple()),
            redirect: format!("http://127.0.0.1:{port}/auth/callback"),
            registration: account.map(|a| (a.client_id, a.subject)),
        }
    }

    fn url(&self, host: &str) -> Url {
        let mut url = Url::parse(AUTHORIZE).expect("official OAuth URL");
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(self.verifier.as_bytes()));
        url.query_pairs_mut().extend_pairs([
            (
                "client_id",
                self.registration
                    .as_ref()
                    .map_or(DYNAMIC, |(id, _)| id.as_str()),
            ),
            ("ext_agent_host_id", host),
            ("response_type", "code"),
            ("redirect_uri", &self.redirect),
            ("scope", SCOPE),
            ("resource", RESOURCE),
            ("state", &self.state),
            ("nonce", &self.nonce),
            ("code_challenge_method", "S256"),
            ("code_challenge", &challenge),
        ]);
        if self.registration.is_none() {
            url.query_pairs_mut()
                .append_pair("agent_name_hint", "WeiAgent");
        }
        url
    }

    fn validate(&self, cb: Callback) -> AppResult<(String, String)> {
        if cb.state != self.state || cb.iss.as_deref().is_some_and(|iss| iss != ISSUER) {
            return Err(invalid("ChatGPT callback verification failed"));
        }
        if cb.error.is_some() {
            return Err(invalid("ChatGPT authorization was declined"));
        }
        let code = cb
            .code
            .filter(|c| !c.is_empty())
            .ok_or_else(|| invalid("Missing authorization code"))?;
        let id = match &self.registration {
            Some((saved, _)) if cb.client_id.as_ref().is_none_or(|id| id == saved) => saved.clone(),
            None => cb
                .client_id
                .filter(|id| !id.is_empty() && id != DYNAMIC)
                .ok_or_else(|| invalid("Missing ChatGPT client registration"))?,
            _ => return Err(invalid("ChatGPT registration changed")),
        };
        Ok((code, id))
    }

    async fn finish(self, callback: Callback, http: Client) -> AppResult<Account> {
        let (code, client_id) = self.validate(callback)?;
        let grant = exchange(
            &http,
            &client_id,
            &[
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("code_verifier", &self.verifier),
                ("redirect_uri", &self.redirect),
            ],
        )
        .await?
        .ok_or_else(|| invalid("ChatGPT authorization expired. Sign in again."))?;
        let token = grant
            .id_token
            .as_deref()
            .ok_or_else(|| invalid("Missing ChatGPT identity"))?;
        let keys = send_auth_request(|| http.get(JWKS))
            .await?
            .error_for_status()
            .map_err(|_| invalid("Could not load OpenAI signing keys"))?
            .json::<JwkSet>()
            .await
            .map_err(|_| invalid("Invalid OpenAI signing keys"))?;
        let identity = verify_identity(token, &keys, &client_id, &self.nonce)?;
        if self
            .registration
            .is_some_and(|(_, subject)| subject != identity.sub)
        {
            return Err(invalid("Sign in with the original ChatGPT account"));
        }
        Ok(Account {
            subject: identity.sub,
            email: identity.email,
            client_id,
            session: Some(grant.into_session(None)?),
        })
    }
}

// Both paths deliver to the same single-use channel. Never navigate to, log,
// or fetch a caller-provided callback URL.
struct CallbackInbox {
    redirect: String,
    state: String,
    sender: Mutex<Option<oneshot::Sender<Callback>>>,
}

impl CallbackInbox {
    fn new(login: &Login) -> (Arc<Self>, oneshot::Receiver<Callback>) {
        let (sender, receiver) = oneshot::channel();
        (
            Arc::new(Self {
                redirect: login.redirect.clone(),
                state: login.state.clone(),
                sender: Mutex::new(Some(sender)),
            }),
            receiver,
        )
    }

    async fn deliver(&self, cb: Callback) -> AppResult<()> {
        if cb.state != self.state || cb.iss.as_deref().is_some_and(|iss| iss != ISSUER) {
            return Err(invalid("ChatGPT callback verification failed"));
        }
        let expired = || invalid("ChatGPT callback already received or expired");
        self.sender
            .lock()
            .await
            .take()
            .ok_or_else(expired)?
            .send(cb)
            .map_err(|_| expired())
    }

    async fn submit_url(&self, url: &str) -> AppResult<()> {
        let bad = || invalid("Invalid ChatGPT callback for this sign-in");
        let (base, query) = url.trim().split_once('?').ok_or_else(bad)?;
        if base != self.redirect || query.len() > 8192 || query.contains('#') {
            return Err(bad());
        }
        let uri = format!("/auth/callback?{query}")
            .parse()
            .map_err(|_| bad())?;
        let Query(cb) = Query::<Callback>::try_from_uri(&uri).map_err(|_| bad())?;
        if cb.error.is_some()
            || cb.code.as_deref().is_none_or(|v| v.trim().is_empty())
            || cb
                .client_id
                .as_deref()
                .is_some_and(|v| v.is_empty() || !v.is_ascii() || v == DYNAMIC)
        {
            return Err(bad());
        }
        self.deliver(cb).await
    }
}

async fn receive_callback(
    listener: TcpListener,
    inbox: Arc<CallbackInbox>,
    rx: oneshot::Receiver<Callback>,
) -> AppResult<Callback> {
    let router = Router::new().route(
        "/auth/callback",
        get(move |Query(cb): Query<Callback>| async move {
            let (status, message) = if inbox.deliver(cb).await.is_ok() {
                (StatusCode::OK, "已收到授权回调，请返回 WeiAgent 查看登录结果。Callback received. Return to WeiAgent.")
            } else {
                (StatusCode::BAD_REQUEST, "此链接已失效或与本次登录不匹配。Return to WeiAgent and sign in again.")
            };
            (status, [("cache-control","no-store"), ("referrer-policy","no-referrer"), ("connection","close")],
                axum::response::Html(format!(r#"<!doctype html><meta charset="utf-8"><title>WeiAgent</title><script>history.replaceState(null,"","/auth/callback")</script><p>{message}</p>"#)))
        }),
    );

    // Stop accepting connections as soon as the callback is delivered. Waiting
    // for graceful shutdown here lets an unrelated idle socket block exchange.
    tokio::select! {
        cb = rx => cb.map_err(|_| invalid("ChatGPT callback failed")),
        result = axum::serve(listener, router) => {
            result?;
            Err(invalid("ChatGPT callback listener stopped"))
        }
    }
}

// Authorization codes and rotating refresh tokens are single use. Retry only
// connection establishment, never an ambiguous failure after sending the body.
async fn send_auth_request(
    request: impl Fn() -> reqwest::RequestBuilder,
) -> AppResult<reqwest::Response> {
    let mut retries = 0;
    loop {
        match request().send().await {
            Ok(response) => return Ok(response),
            Err(error) if error.is_connect() && retries < 2 => {
                retries += 1;
                tokio::time::sleep(Duration::from_millis(400 * retries)).await;
            }
            Err(error) if error.is_timeout() => {
                return Err(invalid("OpenAI authorization request timed out"));
            }
            Err(error) if error.is_connect() => {
                return Err(invalid("Could not connect to auth.openai.com"));
            }
            Err(_) => return Err(invalid("OpenAI authorization request interrupted")),
        }
    }
}

// None means the grant is permanently unusable. Transient failures must keep
// the last session intact, especially when renewing rotating refresh tokens.
async fn exchange(http: &Client, id: &str, params: &[(&str, &str)]) -> AppResult<Option<Grant>> {
    let mut fields = vec![("client_id", id), ("resource", RESOURCE)];
    fields.extend_from_slice(params);
    let response = send_auth_request(|| http.post(TOKEN).form(&fields)).await?;
    if !response.status().is_success() {
        let status = response.status();
        let value = response
            .json::<serde_json::Value>()
            .await
            .unwrap_or_default();
        let code = value["error"]
            .as_str()
            .or_else(|| value["error"]["code"].as_str());
        if status.is_client_error()
            && matches!(
                code,
                Some(
                    "invalid_grant"
                        | "invalid_refresh_token"
                        | "token_expired"
                        | "refresh_token_expired"
                        | "refresh_token_invalidated"
                        | "refresh_token_reused"
                )
            )
        {
            return Ok(None);
        }
        return Err(invalid(&format!("ChatGPT authorization failed ({status})")));
    }
    response
        .json()
        .await
        .map(Some)
        .map_err(|_| invalid("Incomplete ChatGPT grant. Check plan permissions."))
}

#[derive(Serialize)]
pub struct CatalogModel {
    pub slug: String,
    display_name: String,
    multimodal: bool,
    thinking: bool,
    context_size: Option<u64>,
}

fn visible_models(value: &serde_json::Value) -> Vec<CatalogModel> {
    value["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry["visibility"] == "list")
        .filter_map(|entry| {
            let slug = entry["slug"].as_str()?.trim();
            if slug.is_empty() {
                return None;
            }
            Some(CatalogModel {
                slug: slug.into(),
                display_name: entry["display_name"].as_str().unwrap_or(slug).into(),
                multimodal: entry["input_modalities"]
                    .as_array()
                    .is_some_and(|m| m.iter().any(|v| v == "image")),
                thinking: entry["supported_reasoning_levels"]
                    .as_array()
                    .is_some_and(|a| !a.is_empty()),
                context_size: entry["context_window"]
                    .as_u64()
                    .filter(|n| *n > 0 && *n <= u32::MAX as u64),
            })
        })
        .collect()
}

#[derive(Serialize)]
pub struct Status {
    signed_in: bool,
    email: Option<String>,
    pending: bool,
    exchanging: bool,
    error: Option<String>,
}

enum Attempt {
    Pending(AbortHandle, Arc<CallbackInbox>),
    Failed(String),
}

pub struct ChatGptAuth {
    dir: PathBuf,
    // WeiAgent already holds the exclusive data-directory service lock.
    // Serialize credential updates, including refresh rotation and sign-out.
    attempts: Mutex<HashMap<Uuid, Attempt>>,
}

impl ChatGptAuth {
    pub fn new(root: &Path) -> Self {
        Self {
            dir: root.join("chatgpt"),
            attempts: Mutex::default(),
        }
    }

    fn path(&self, id: Uuid) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    async fn read(&self, id: Uuid) -> AppResult<Option<Account>> {
        match fs::read(self.path(id)).await {
            Ok(bytes) => Ok(Some(
                serde_json::from_slice(&bytes)
                    .map_err(|_| invalid("Unreadable ChatGPT account"))?,
            )),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    async fn save(&self, id: Uuid, account: &Account) -> AppResult<()> {
        write_atomic(&self.path(id), serde_json::to_vec(account)?).await
    }

    async fn host_id(&self) -> AppResult<String> {
        ensure_private_dir(&self.dir).await?;
        let path = self.dir.join("host-id");
        match fs::read_to_string(&path).await {
            Ok(value) => Ok(value),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let host = Uuid::new_v4().urn().to_string();
                write_atomic(&path, &host).await?;
                Ok(host)
            }
            Err(e) => Err(e.into()),
        }
    }

    pub async fn status(&self, id: Uuid) -> AppResult<Status> {
        let attempts = self.attempts.lock().await;
        let account = self.read(id).await?;
        Ok(Status {
            signed_in: account.as_ref().is_some_and(|a| a.session.is_some()),
            email: account.and_then(|a| a.email),
            pending: matches!(attempts.get(&id), Some(Attempt::Pending(..))),
            exchanging: match attempts.get(&id) {
                Some(Attempt::Pending(_, inbox)) => inbox.sender.lock().await.is_none(),
                _ => false,
            },
            error: match attempts.get(&id) {
                Some(Attempt::Failed(message)) => Some(message.clone()),
                _ => None,
            },
        })
    }

    pub async fn start(self: &Arc<Self>, provider: &ModelProvider) -> AppResult<String> {
        let id = provider.id;
        let mut attempts = self.attempts.lock().await;
        let http = client(provider)?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let login = Login::new(listener.local_addr()?.port(), self.read(id).await?);
        let url = login.url(&self.host_id().await?);
        let (inbox, rx) = CallbackInbox::new(&login);
        let receiver = inbox.clone();
        let auth = self.clone();
        let task = tokio::spawn(async move {
            let callback = tokio::time::timeout(
                Duration::from_secs(300),
                receive_callback(listener, receiver, rx),
            )
            .await;
            let result = match callback {
                Ok(Ok(cb)) => login.finish(cb, http).await,
                Ok(Err(error)) => Err(error),
                Err(_) => Err(invalid("ChatGPT callback timed out")),
            };
            let mut attempts = auth.attempts.lock().await;
            // A cancelled / superseded attempt cannot replace an active session.
            if !matches!(attempts.get(&id), Some(Attempt::Pending(handle, _)) if handle.id() == tokio::task::id())
            {
                return;
            }
            let saved = match result {
                Ok(account) => auth.save(id, &account).await,
                Err(e) => Err(e),
            };
            attempts.remove(&id);
            if let Err(error) = saved {
                attempts.insert(id, Attempt::Failed(error.to_string()));
            }
        });
        if let Some(Attempt::Pending(old, _)) =
            attempts.insert(id, Attempt::Pending(task.abort_handle(), inbox))
        {
            old.abort();
        }
        Ok(url.to_string())
    }

    pub async fn submit_callback(&self, id: Uuid, url: &str) -> AppResult<()> {
        let attempts = self.attempts.lock().await;
        let Some(Attempt::Pending(_, inbox)) = attempts.get(&id) else {
            return Err(invalid("No pending ChatGPT sign-in"));
        };
        inbox.submit_url(url).await
    }

    pub async fn cancel(&self, id: Uuid) {
        if let Some(Attempt::Pending(task, _)) = self.attempts.lock().await.remove(&id) {
            task.abort();
        }
    }

    pub async fn catalog(&self, provider: &ModelProvider) -> AppResult<Vec<CatalogModel>> {
        let token = self.access_token(provider).await?;
        let response = client(provider)?
            .get(format!("{RESOURCE}/models"))
            .bearer_auth(token)
            .send()
            .await
            .map_err(|_| invalid("Could not connect to OpenAI"))?;
        if !response.status().is_success() {
            return Err(invalid(&format!(
                "Unable to load ChatGPT models ({})",
                response.status()
            )));
        }
        let body =
            super::http::read_response_body_limited(response, Duration::from_secs(20)).await?;
        let models = visible_models(&serde_json::from_str(&body)?);
        if models.is_empty() {
            return Err(invalid("No visible ChatGPT models for this account"));
        }
        Ok(models)
    }

    pub async fn access_token(&self, provider: &ModelProvider) -> AppResult<String> {
        let _guard = self.attempts.lock().await;
        let id = provider.id;
        let login = || invalid("Sign in to ChatGPT in provider settings");
        let mut account = self.read(id).await?.ok_or_else(login)?;
        let session = account.session.as_ref().ok_or_else(login)?;
        if session.expires_at > Utc::now().timestamp() + 90 {
            return Ok(session.access_token.clone());
        }
        let grant = exchange(
            &client(provider)?,
            &account.client_id,
            &[
                ("grant_type", "refresh_token"),
                ("refresh_token", &session.refresh_token),
            ],
        )
        .await?;
        account.session = match grant {
            Some(g) => match g.into_session(Some(&session.scope)) {
                Ok(updated) => Some(updated),
                Err(error) => {
                    account.session = None;
                    self.save(id, &account).await?;
                    return Err(error);
                }
            },
            None => None,
        };
        self.save(id, &account).await?;
        Ok(account.session.ok_or_else(login)?.access_token)
    }

    pub async fn logout(&self, provider: &ModelProvider) -> AppResult<bool> {
        let id = provider.id;
        let mut attempts = self.attempts.lock().await;
        if let Some(Attempt::Pending(task, _)) = attempts.remove(&id) {
            task.abort();
        }
        let Some(mut account) = self.read(id).await? else {
            return Ok(true);
        };
        let Some(session) = account.session.take() else {
            return Ok(true);
        };
        let revoked = if let Ok(http) = client(provider) {
            revoke(&http, &account.client_id, &session.refresh_token).await
        } else {
            false
        };
        self.save(id, &account).await?;
        Ok(revoked)
    }

    pub async fn forget(&self, id: Uuid) -> AppResult<()> {
        let mut attempts = self.attempts.lock().await;
        if let Some(Attempt::Pending(task, _)) = attempts.remove(&id) {
            task.abort();
        }
        match fs::remove_file(self.path(id)).await {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
}

async fn revoke(http: &Client, id: &str, token: &str) -> bool {
    for attempt in 0..2 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        if let Ok(resp) = http
            .post(REVOKE)
            .timeout(Duration::from_secs(6))
            .form(&[
                ("client_id", id),
                ("token", token),
                ("token_type_hint", "refresh_token"),
            ])
            .send()
            .await
            && !resp.status().is_server_error()
        {
            return resp.status() == StatusCode::OK;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn callback(login: &Login, client_id: Option<&str>) -> Callback {
        Callback {
            state: login.state.clone(),
            code: Some("code".into()),
            error: None,
            client_id: client_id.map(String::from),
            iss: Some(ISSUER.into()),
        }
    }

    #[tokio::test]
    async fn callback_is_delivered_while_another_browser_connection_is_open() {
        use tokio::io::AsyncWriteExt;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let login = Login::new(addr.port(), None);
        let (inbox, rx) = CallbackInbox::new(&login);
        let receiver = tokio::spawn(receive_callback(listener, inbox, rx));
        // Browsers may establish additional connections before navigation.
        let mut idle = tokio::net::TcpStream::connect(addr).await.unwrap();
        idle.write_all(b"GET / HTTP/1.1\r\n").await.unwrap();
        let url = format!(
            "{}?code=test&scope=openid+profile&state={}&iss=https%3A%2F%2Fauth.openai.com&client_id=issued",
            login.redirect, login.state
        );
        let http = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let response = http.get(url).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let page = response.text().await.unwrap();
        assert!(page.contains("Callback received"));
        assert!(!page.contains(&login.state));
        let cb = tokio::time::timeout(Duration::from_secs(2), receiver)
            .await
            .expect("callback blocked by idle browser connection")
            .unwrap()
            .unwrap();
        assert_eq!(
            login.validate(cb).unwrap(),
            ("test".into(), "issued".into())
        );
        drop(idle);
    }

    #[tokio::test]
    async fn pasted_callback_is_bound_to_the_current_login_and_consumed_once() {
        let login = Login::new(3345, None);
        let (inbox, rx) = CallbackInbox::new(&login);
        let url = format!(
            "{}?code=example&state={}&client_id=issued",
            login.redirect, login.state
        );
        for wrong in [
            url.replace("3345", "3346"),
            url.replace(&login.state, "stale"),
            url.replace("127.0.0.1", "example.org"),
            url.replace("code=example", "code="),
        ] {
            assert!(inbox.submit_url(&wrong).await.is_err());
        }
        inbox.submit_url(&url).await.unwrap();
        assert!(inbox.submit_url(&url).await.is_err());
        assert_eq!(login.validate(rx.await.unwrap()).unwrap().1, "issued");
    }

    #[test]
    fn login_binds_state_registration_and_pkce_to_one_attempt() {
        let first = Login::new(1234, None);
        let url = first.url("urn:uuid:example");
        let query: HashMap<_, _> = url.query_pairs().collect();
        assert_eq!(query["client_id"], DYNAMIC);
        assert_eq!(query["agent_name_hint"], "WeiAgent");
        assert_eq!(query["redirect_uri"], "http://127.0.0.1:1234/auth/callback");
        assert_eq!(
            query["code_challenge"],
            URL_SAFE_NO_PAD.encode(Sha256::digest(first.verifier.as_bytes()))
        );
        assert!(!url.as_str().contains(&first.verifier));
        assert!(first.validate(callback(&first, None)).is_err());
        assert!(first.validate(callback(&first, Some(DYNAMIC))).is_err());
        assert!(first.validate(callback(&first, Some("issued"))).is_ok());

        let next = Login::new(
            4321,
            Some(Account {
                client_id: "issued".into(),
                subject: "user".into(),
                email: None,
                session: None,
            }),
        );
        assert_ne!(next.nonce, first.nonce);
        assert!(
            !next
                .url("urn:uuid:example")
                .as_str()
                .contains("agent_name_hint")
        );
        assert!(next.validate(callback(&first, Some("issued"))).is_err());
        assert!(next.validate(callback(&next, Some("another"))).is_err());
        assert_eq!(next.validate(callback(&next, None)).unwrap().1, "issued");
    }

    #[test]
    fn identity_only_login_cannot_authorize_inference() {
        let grant = || Grant {
            access_token: "access".into(),
            refresh_token: "rotated".into(),
            token_type: "Bearer".into(),
            expires_in: 3600,
            id_token: None,
            scope: None,
        };
        assert!(grant().into_session(None).is_err());
        assert!(grant().into_session(Some("openid profile email")).is_err());
        let renewed = grant().into_session(Some(SCOPE)).unwrap();
        assert_eq!(renewed.refresh_token, "rotated");
        assert!(renewed.expires_at > Utc::now().timestamp());
        let keys = JwkSet { keys: vec![] };
        assert!(verify_identity("malformed", &keys, "client", "nonce").is_err());
    }

    #[test]
    fn catalog_preserves_visible_model_order_and_slugs() {
        let models = visible_models(&json!({"models":[
            {"visibility":"list","slug":"z","display_name":"Model Z","input_modalities":["text","image"]},
            {"visibility":"hidden","slug":"hidden"},
            {"visibility":"list","slug":"a","supported_reasoning_levels":[{}]},
            {"visibility":"list","display_name":"missing"}
        ]}));
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].display_name, "Model Z");
        assert!(models[0].multimodal);
        assert_eq!(models[1].slug, "a");
        assert!(models[1].thinking);
    }

    #[tokio::test]
    async fn credential_status_is_private_and_isolated_after_restart() {
        let root = tempfile::tempdir().unwrap();
        let auth = ChatGptAuth::new(root.path());
        let host = auth.host_id().await.unwrap();
        let id = Uuid::new_v4();
        auth.save(
            id,
            &Account {
                client_id: "issued".into(),
                subject: "user".into(),
                email: Some("demo@example.org".into()),
                session: Some(Session {
                    access_token: "access".into(),
                    refresh_token: "secret".into(),
                    expires_at: 123,
                    scope: SCOPE.into(),
                }),
            },
        )
        .await
        .unwrap();
        let reopened = ChatGptAuth::new(root.path());
        assert_eq!(reopened.host_id().await.unwrap(), host);
        let status = reopened.status(id).await.unwrap();
        assert!(status.signed_in);
        let data = serde_json::to_string(&status).unwrap();
        assert!(!data.contains("secret") && !data.contains("access") && !data.contains("issued"));
        assert!(!reopened.status(Uuid::new_v4()).await.unwrap().signed_in);
        reopened.forget(id).await.unwrap();
        assert!(!reopened.status(id).await.unwrap().signed_in);
    }
}
