use super::*;
use crate::http_client::{HttpClientConfig, build_reqwest_client};
use reqwest::{RequestBuilder, Response};
use std::time::Instant;

pub(in crate::app::channels) struct Client {
    pub(super) http: reqwest::Client,
    pub(super) origin: String,
    access: Mutex<Option<(Uuid, Instant, String)>>,
    pub(super) progress: Mutex<std::collections::HashMap<String, super::delivery::Progress>>,
}

pub(super) fn network(_: reqwest::Error) -> AppError {
    AppError::Process("飞书网络请求失败，请检查网络连接".into())
}

pub(super) fn api_error(code: i64) -> AppError {
    let hint = match code {
        10003 | 10014 | 10013 | 514 | 99991661 | 99991663 => "请核对 App ID 和 App Secret",
        99991672 | 99991679 | 230027 => "请检查应用权限、机器人可用范围及发布状态",
        429 | 99991400 | 230020 => "请求过于频繁，稍后重试",
        _ => "请检查应用凭据、权限及发布状态",
    };
    AppError::Process(format!("飞书接口错误 {code}，{hint}"))
}

async fn decode(resp: Response) -> AppResult<Value> {
    let status = resp.status();
    let data = resp
        .json::<Value>()
        .await
        .map_err(|_| api_error(status.as_u16() as i64))?;
    let code = data["code"].as_i64().unwrap_or(-1);
    if code != 0 || !status.is_success() {
        return Err(api_error(code));
    }
    Ok(data)
}

impl Client {
    pub(in crate::app::channels) fn new() -> AppResult<Self> {
        let http = build_reqwest_client(
            HttpClientConfig::new()
                .timeout(Duration::from_secs(30))
                .connect_timeout(Duration::from_secs(8))
                .no_redirects(),
        )
        .map_err(AppError::Process)?;
        Ok(Self {
            http,
            origin: "https://open.feishu.cn".into(),
            access: Mutex::new(None),
            progress: Mutex::new(Default::default()),
        })
    }

    pub(super) fn url(&self, path: &str) -> String {
        format!("{}/open-apis/{path}", self.origin)
    }

    pub(super) async fn token(
        &self,
        state: &AppState,
        id: Uuid,
        f: &FeishuConfig,
    ) -> AppResult<String> {
        let mut cache = self.access.lock().await;
        if let Some((generation, until, token)) = &*cache
            && f.generation == *generation
            && *until > Instant::now()
        {
            return Ok(token.clone());
        }
        let secret = auth::open(&state.store.data_dir, id, &f.encrypted_secret).await?;
        let data = decode(
            self.http
                .post(self.url("auth/v3/tenant_access_token/internal"))
                .json(&json!({"app_id":f.app_id,"app_secret":secret}))
                .send()
                .await
                .map_err(network)?,
        )
        .await?;
        let token = data["tenant_access_token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| api_error(-1))?
            .to_string();
        let ttl = data["expire"]
            .as_u64()
            .or_else(|| data["expires_in"].as_u64())
            .unwrap_or(120)
            .clamp(1, 7200);
        *cache = Some((
            f.generation,
            Instant::now() + Duration::from_secs(ttl - 60.min(ttl / 2)),
            token.clone(),
        ));
        Ok(token)
    }

    pub(super) async fn bot(&self, token: &str) -> AppResult<String> {
        let data = decode(
            self.http
                .get(self.url("bot/v3/info"))
                .bearer_auth(token)
                .send()
                .await
                .map_err(network)?,
        )
        .await?;
        data["bot"]["open_id"]
            .as_str()
            .filter(|s| valid_id(s, "ou_"))
            .map(String::from)
            .ok_or_else(|| AppError::Process("请在飞书应用中开启机器人能力".into()))
    }

    pub(super) async fn api(
        &self,
        state: &AppState,
        c: &Channel,
        req: RequestBuilder,
    ) -> AppResult<Value> {
        let f = c.feishu.as_ref().ok_or(AppError::NotFound)?;
        let token = self.token(state, c.id, f).await?;
        let result = decode(req.bearer_auth(token).send().await.map_err(network)?).await;
        if result.is_err() {
            *self.access.lock().await = None;
        }
        result
    }

    pub(in crate::app::channels) async fn run(&self, state: AppState, id: Uuid) {
        tokio::join!(
            self.listen(&state, id),
            self.prepare_loop(&state, id),
            self.progress_loop(&state, id)
        );
    }
}
