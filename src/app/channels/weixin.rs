//! Small native iLink transport; no OpenClaw runtime or second LLM is involved.
use crate::{
    domain::channels::{Channel, ChannelDelivery, ChannelInput, ChannelPartialQuote, ChannelQuote},
    error::{AppError, AppResult},
    http_client::{HttpClientConfig, build_reqwest_client},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::{DateTime, Utc};
use md5::{Digest, Md5};
use reqwest::{Client, StatusCode, Url};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
use uuid::Uuid;

const MAX_LONG_POLL_MS: u64 = 120_000;
const LOGIN_POLL_MS: u64 = 35_000;
const API_TIMEOUT: Duration = Duration::from_secs(40);
const MAX_INBOUND_MEDIA: usize = 9;
const MAX_INBOUND_TOTAL_BYTES: usize = 200 * 1024 * 1024;
const MEDIA_PREPARE_TIMEOUT: Duration = Duration::from_secs(120);
const ACCTWEB_BASE_URL: &str = "https://weixin110.qq.com";
const ACCTWEB_CGI_PATH: &str = "/security/acct/botrealnameverifycgi";
const ACCTWEB_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_PLUGIN_VERSION: &str = "3.0.0";

pub struct SendResult {
    pub message_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotSpamTicket {
    pub ticket: String,
    pub auth_url: String,
    pub expires_at: DateTime<Utc>,
}

/// Parsed inbound metadata. Raw CDN references stay in memory and are never
/// persisted until their bytes have been downloaded into the workspace.
pub struct ParsedInput {
    pub input: ChannelInput,
    media_items: Vec<Value>,
    dropped_media: usize,
    quote_media: Option<Value>,
}

pub fn client() -> AppResult<Client> {
    build_reqwest_client(
        HttpClientConfig::new()
            .timeout(API_TIMEOUT)
            .connect_timeout(Duration::from_secs(10))
            .no_redirects(),
    )
    .map_err(AppError::Process)
}

pub fn trusted_base_url(raw: &str) -> AppResult<String> {
    let url =
        Url::parse(raw).map_err(|_| AppError::BadRequest("微信返回了无效的服务地址".into()))?;
    let host = url.host_str().unwrap_or_default();
    if url.scheme() != "https"
        || !(host == "ilinkai.weixin.qq.com" || host.ends_with(".weixin.qq.com"))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some_and(|p| p != 443)
    {
        return Err(AppError::BadRequest("微信返回了不受信任的服务地址".into()));
    }
    Ok(format!("https://{host}"))
}

fn route_tag() -> Option<String> {
    std::env::var("WEIAGENT_WEIXIN_ROUTE_TAG")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn append_route_tag(url: &mut Url) {
    if let Some(tag) = route_tag() {
        let cradle = if tag.starts_with('g') {
            tag
        } else {
            format!("g{tag}")
        };
        url.query_pairs_mut()
            .append_pair("_cradle_hostname", &cradle);
    }
}

fn endpoint(base: &str, path: &str) -> AppResult<Url> {
    let base = trusted_base_url(base)?;
    let mut url = Url::parse(&format!("{base}/ilink/bot/{path}"))
        .map_err(|_| AppError::BadRequest("微信服务地址无效".into()))?;
    append_route_tag(&mut url);
    Ok(url)
}

fn headers(request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    let request = request
        .header("iLink-App-Id", "bot")
        .header("iLink-App-ClientVersion", "196608");
    match route_tag() {
        Some(tag) => request.header("SKRouteTag", tag),
        None => request,
    }
}

async fn decode(response: Result<reqwest::Response, reqwest::Error>) -> AppResult<Value> {
    let response =
        response.map_err(|_| AppError::Process("微信连接失败，请检查网络后重试".into()))?;
    let status = response.status();
    let body = response
        .text()
        .await
        .map_err(|_| AppError::Process("微信返回了无法解析的数据".into()))?;
    parse_response_body(status, &body)
}

fn parse_response_body(status: StatusCode, body: &str) -> AppResult<Value> {
    if !status.is_success() {
        return Err(AppError::Process(format!(
            "微信服务请求失败（HTTP {}）",
            status.as_u16()
        )));
    }
    if body.trim().is_empty() {
        return Err(AppError::Process(
            "微信返回了空响应，接口或消息类型可能不受支持".into(),
        ));
    }
    let value: Value = serde_json::from_str(body)
        .map_err(|_| AppError::Process("微信返回了无法解析的数据".into()))?;
    check_api_error(&value)?;
    Ok(value)
}

fn check_api_error(value: &Value) -> AppResult<()> {
    for field in ["ret", "errcode"] {
        if let Some(code) = value[field].as_i64()
            && code != 0
        {
            if code == -14 {
                return Err(AppError::ChannelPaused(
                    "微信会话暂时暂停，服务端恢复后会自动继续".into(),
                ));
            }
            if code == -2
                && value["errmsg"]
                    .as_str()
                    .is_some_and(|message| message.trim().eq_ignore_ascii_case("prepare failed"))
            {
                return Err(AppError::Process(
                    "微信发送会话不可用，请在微信中向机器人发送一条消息后重试".into(),
                ));
            }
            return Err(AppError::Process(match value["errmsg"].as_str() {
                Some(message) if !message.trim().is_empty() => {
                    format!("微信服务暂不可用（错误码 {code}：{}）", message.trim())
                }
                _ => format!("微信服务暂不可用（错误码 {code}）"),
            }));
        }
    }
    Ok(())
}

pub(super) fn is_session_stale_error(error: &AppError) -> bool {
    matches!(
        error,
        AppError::Process(message)
            if message == "微信发送会话不可用，请在微信中向机器人发送一条消息后重试"
    )
}

fn request_headers(request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    headers(request)
        .header("AuthorizationType", "ilink_bot_token")
        .header("X-WECHAT-UIN", STANDARD.encode(random_uin().to_string()))
}

fn random_uin() -> u32 {
    u32::from_le_bytes(Uuid::new_v4().as_bytes()[..4].try_into().unwrap())
}

fn base_info() -> Value {
    json!({"channel_version":"3.0.0/weiagent-0.1.0","bot_agent":"WeiAgent/0.1.0"})
}

pub async fn post(
    client: &Client,
    base: &str,
    token: &str,
    path: &str,
    body: Value,
) -> AppResult<Value> {
    let url = endpoint(base, path)?;
    let mut body = body;
    if !token.is_empty() {
        body["base_info"] = base_info();
    }
    decode(send_request(client, token, url, body, None).await).await
}

pub async fn login_status(
    client: &Client,
    base: &str,
    qrcode: &str,
    pin: Option<&str>,
) -> AppResult<Value> {
    let mut url = endpoint(base, "get_qrcode_status")?;
    url.query_pairs_mut().append_pair("qrcode", qrcode);
    if let Some(pin) = pin {
        url.query_pairs_mut().append_pair("verify_code", pin);
    }
    let request = headers(client.get(url)).timeout(Duration::from_millis(LOGIN_POLL_MS));
    match request.send().await {
        Ok(response) => decode(Ok(response)).await,
        Err(error) if error.is_timeout() || error.is_connect() => Ok(json!({"status":"wait"})),
        Err(_) => Ok(json!({"status":"wait"})),
    }
}

pub async fn qrcode(
    client: &Client,
    base: &str,
    local_tokens: &[String],
    bot_spam_ticket: Option<&str>,
    verify_pin: bool,
) -> AppResult<(String, String)> {
    let mut body = json!({"local_token_list": local_tokens});
    if verify_pin {
        body["bot_spam_business_data"] = json!(STANDARD.encode(r#"{"verify_pin":1}"#));
    }
    if let Some(ticket) = bot_spam_ticket.filter(|ticket| !ticket.is_empty()) {
        if ticket.len() != 32 || !ticket.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(AppError::Process("微信绑定凭证格式无效".into()));
        }
        body["bot_spam_ticket"] = json!(ticket);
    }
    let value = post(client, base, "", "get_bot_qrcode?bot_type=3", body).await?;
    let code = value["qrcode"]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| AppError::Process("微信未返回绑定二维码，请重试".into()))?
        .to_string();
    let content = value["qrcode_img_content"]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| AppError::Process("微信未返回二维码内容，请重试".into()))?
        .to_string();
    Ok((code, content))
}

/// Fetch the real-name authorization ticket used by the "bind another
/// owner" flow. This endpoint intentionally has no bot credentials or
/// `base_info`; it only accepts JSON over HTTPS on WeChat's security origin.
pub async fn fetch_bot_spam_ticket(client: &Client) -> AppResult<BotSpamTicket> {
    let plugin_version = std::env::var("WEIAGENT_WEIXIN_PLUGIN_VERSION")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_PLUGIN_VERSION.into());
    let value = acctweb_get(
        client,
        "get_auth_url",
        &[("plugin_version", plugin_version.as_str())],
    )
    .await?;
    let body = response_body(&value);
    let ticket = body["bot_spam_ticket"]
        .as_str()
        .filter(|value| is_ticket(value))
        .ok_or_else(|| AppError::Process("无法获取微信实名绑定凭证，请重试".into()))?
        .to_string();
    let auth_url = body["auth_url"]
        .as_str()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| AppError::Process("微信没有返回实名授权地址".into()))?
        .to_string();
    let expire_time = body["expire_time"]
        .as_i64()
        .or_else(|| body["expire_time"].as_str()?.parse().ok())
        .ok_or_else(|| AppError::Process("微信没有返回实名凭证有效期".into()))?;
    let expires_at = DateTime::<Utc>::from_timestamp(expire_time, 0)
        .filter(|expires_at| *expires_at > Utc::now())
        .ok_or_else(|| AppError::Process("微信实名绑定凭证已过期，请重试".into()))?;
    Ok(BotSpamTicket {
        ticket,
        auth_url,
        expires_at,
    })
}

/// 0 = pending, 1 = approved, 2 = rejected, 3 = invalid ticket.
pub async fn query_bot_spam_auth_status(client: &Client, ticket: &str) -> AppResult<i64> {
    if !is_ticket(ticket) {
        return Err(AppError::Process("微信实名绑定凭证格式无效".into()));
    }
    let value = acctweb_get(client, "query_auth_result", &[("bot_spam_ticket", ticket)]).await?;
    let body = response_body(&value);
    let status = body["auth_status"]
        .as_i64()
        .or_else(|| body["auth_status"].as_str()?.parse().ok())
        .ok_or_else(|| AppError::Process("微信没有返回实名授权状态".into()))?;
    if !(0..=3).contains(&status) {
        return Err(AppError::Process("微信返回了未知的实名授权状态".into()));
    }
    Ok(status)
}

fn response_body(value: &Value) -> &Value {
    value
        .get("data")
        .filter(|value| value.is_object())
        .unwrap_or(value)
}

fn is_ticket(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn trusted_acctweb_base_url(raw: &str) -> AppResult<String> {
    let url = Url::parse(raw).map_err(|_| AppError::BadRequest("微信实名服务地址无效".into()))?;
    let host = url.host_str().unwrap_or_default();
    if url.scheme() != "https"
        || host != "weixin110.qq.com"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some_and(|port| port != 443)
    {
        return Err(AppError::BadRequest(
            "微信实名服务地址不是受信任的 HTTPS 地址".into(),
        ));
    }
    Ok(format!("https://{host}"))
}

fn acctweb_base_url() -> String {
    std::env::var("WEIAGENT_WEIXIN_ACCTWEB_BASE_URL")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| ACCTWEB_BASE_URL.into())
}

async fn acctweb_get(client: &Client, step: &str, params: &[(&str, &str)]) -> AppResult<Value> {
    let base = trusted_acctweb_base_url(&acctweb_base_url())?;
    let mut url = Url::parse(&format!("{base}{ACCTWEB_CGI_PATH}"))
        .map_err(|_| AppError::BadRequest("微信实名服务地址无效".into()))?;
    url.query_pairs_mut().append_pair("step", step);
    for (key, value) in params {
        url.query_pairs_mut().append_pair(key, value);
    }
    append_route_tag(&mut url);
    let response = client
        .get(url)
        .timeout(ACCTWEB_TIMEOUT)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|_| AppError::Process("无法连接微信实名服务，请检查网络后重试".into()))?;
    let status = response.status();
    let body = response
        .text()
        .await
        .map_err(|_| AppError::Process("微信实名服务返回了无法解析的数据".into()))?;
    if !status.is_success() {
        return Err(AppError::Process(format!(
            "微信实名服务请求失败（HTTP {}）",
            status.as_u16()
        )));
    }
    let value: Value = serde_json::from_str(&body)
        .map_err(|_| AppError::Process("微信实名服务返回了无法解析的数据".into()))?;
    for field in ["ret", "errcode"] {
        if let Some(code) = value[field].as_i64()
            && code != 0
        {
            return Err(AppError::Process(format!(
                "微信实名服务暂不可用（错误码 {code}）"
            )));
        }
    }
    Ok(value)
}

pub async fn updates(client: &Client, channel: &Channel, timeout_ms: u64) -> AppResult<Value> {
    let timeout = Duration::from_millis(timeout_ms.clamp(1_000, MAX_LONG_POLL_MS));
    let url = endpoint(&channel.base_url, "getupdates")?;
    let response = send_request(
        client,
        &channel.token,
        url,
        json!({"get_updates_buf":channel.sync_cursor}),
        Some(timeout),
    )
    .await;
    match response {
        Ok(response) => decode(Ok(response)).await,
        Err(error) if error.is_timeout() => Ok(json!({
            "msgs": [],
            "get_updates_buf": channel.sync_cursor,
            "longpolling_timeout_ms": timeout_ms,
        })),
        Err(error) => decode(Err(error)).await,
    }
}

async fn send_request(
    client: &Client,
    token: &str,
    url: Url,
    mut body: Value,
    timeout: Option<Duration>,
) -> Result<reqwest::Response, reqwest::Error> {
    if !token.is_empty() {
        body["base_info"] = base_info();
    }
    let mut request = request_headers(client.post(url)).json(&body);
    if !token.is_empty() {
        request = request.bearer_auth(token);
    }
    if let Some(timeout) = timeout {
        request = request.timeout(timeout);
    }
    request.send().await
}

pub async fn typing_ticket(client: &Client, channel: &Channel) -> AppResult<Option<String>> {
    let value = post(
        client,
        &channel.base_url,
        &channel.token,
        "getconfig",
        json!({"ilink_user_id":channel.owner_id,"context_token":channel.context_token}),
    )
    .await?;
    Ok(value["typing_ticket"]
        .as_str()
        .filter(|ticket| !ticket.is_empty())
        .map(str::to_owned))
}

pub async fn send_typing(
    client: &Client,
    channel: &Channel,
    ticket: &str,
    typing: bool,
) -> AppResult<()> {
    post(
        client,
        &channel.base_url,
        &channel.token,
        "sendtyping",
        json!({"ilink_user_id":channel.owner_id,"typing_ticket":ticket,"status":if typing {1} else {2}}),
    )
    .await?;
    Ok(())
}

pub async fn notify_start(client: &Client, channel: &Channel) -> AppResult<()> {
    if channel.token.is_empty() || channel.base_url.is_empty() {
        return Ok(());
    }
    post(
        client,
        &channel.base_url,
        &channel.token,
        "msg/notifystart",
        json!({}),
    )
    .await
    .map(|_| ())
}

pub async fn notify_stop(client: &Client, channel: &Channel) -> AppResult<()> {
    if channel.token.is_empty() || channel.base_url.is_empty() {
        return Ok(());
    }
    post(
        client,
        &channel.base_url,
        &channel.token,
        "msg/notifystop",
        json!({}),
    )
    .await
    .map(|_| ())
}

pub async fn send(
    client: &Client,
    channel: &Channel,
    delivery: &ChannelDelivery,
) -> AppResult<SendResult> {
    let context = delivery_context(channel, delivery);
    if context.is_empty() {
        return Err(AppError::Conflict(
            "请先在微信中向机器人发送一条消息".into(),
        ));
    }
    // One item per message: text and media always go out as separate messages.
    let item = match &delivery.media {
        Some(media) => super::media::item(client, channel, media).await?,
        None => json!({"type":1,"text_item":{"text":delivery.text}}),
    };
    let mut msg = json!({
        "from_user_id":"","to_user_id":channel.owner_id,"client_id":delivery.id,
        "message_type":2,"message_state":2,"context_token":context,
        "item_list":[item]
    });
    if is_server_message_id(&delivery.quote) {
        msg["ref_msg"] = json!({"svr_id": delivery.quote});
    }
    // Reuse the persisted client ID on retries. Never attach internal reasoning/tool events.
    let response = post(
        client,
        &channel.base_url,
        &channel.token,
        "sendmessage",
        json!({"msg": msg}),
    )
    .await?;
    Ok(SendResult {
        message_id: json_id(&response["message_id"]),
    })
}

fn delivery_context<'a>(channel: &'a Channel, delivery: &'a ChannelDelivery) -> &'a str {
    if delivery.context_token.is_empty() {
        &channel.context_token
    } else {
        &delivery.context_token
    }
}

fn is_server_message_id(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn json_id(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or_else(|| (!value.is_null()).then(|| value.to_string()))
}

pub fn parse_input(message: &Value, owner: &str) -> Option<ParsedInput> {
    if message["message_type"].as_u64() != Some(1)
        || message["from_user_id"].as_str() != Some(owner)
        || message["group_id"].as_str().is_some_and(|s| !s.is_empty())
        || message["delete_time_ms"]
            .as_u64()
            .is_some_and(|value| value > 0)
        || message["message_state"].as_u64() == Some(1)
    {
        return None;
    }
    let items = message["item_list"].as_array()?;
    let reply_to_id = json_id(message.get("message_id").unwrap_or(&Value::Null))
        .or_else(|| {
            items
                .iter()
                .find_map(|item| json_id(item.get("msg_id").unwrap_or(&Value::Null)))
        })
        .unwrap_or_default();
    // Never round a uint64 ID through f64. serde_json retains integer precision.
    let key = json_id(message.get("message_id").unwrap_or(&Value::Null))
        .or_else(|| {
            message["client_id"]
                .as_str()
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
        })
        // Newer clients can omit the message-level ID and only stamp each item.
        .or_else(|| {
            items
                .iter()
                .find_map(|item| json_id(item.get("msg_id").unwrap_or(&Value::Null)))
        })?;
    let mut text = Vec::new();
    let mut media_items = Vec::new();
    let mut dropped_media = 0usize;
    let mut quote = None;
    let mut quote_media = None;
    let mut unsupported = false;
    for item in items {
        if quote.is_none()
            && let Some((parsed, media)) = parse_quote(item)
        {
            quote = Some(parsed);
            quote_media = media;
        }
        match item["type"].as_u64() {
            Some(1) => {
                if let Some(value) = item["text_item"]["text"].as_str() {
                    text.push(value.to_string())
                }
            }
            Some(2 | 4 | 5) => {
                if media_items.len() < MAX_INBOUND_MEDIA {
                    media_items.push(item.clone());
                } else {
                    dropped_media += 1;
                }
            }
            Some(3) => {
                if let Some(value) = item["voice_item"]["text"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                {
                    text.push(value.to_string())
                } else if item["voice_item"]["media"].is_object() {
                    if media_items.len() < MAX_INBOUND_MEDIA {
                        media_items.push(item.clone());
                    } else {
                        dropped_media += 1;
                    }
                } else {
                    unsupported = true
                }
            }
            // Tool-call items are part of the protocol but do not carry user
            // content. Unknown item types are reported rather than silently lost.
            Some(11 | 12) => {}
            _ => unsupported = true,
        }
    }
    Some(ParsedInput {
        input: ChannelInput {
            key,
            reply_to_id,
            text: text.join("\n"),
            context_token: message["context_token"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            conversation_id: None,
            unsupported,
            attachments: Vec::new(),
            quote,
            run_id: None,
            queued_notice_sent: false,
        },
        media_items,
        dropped_media,
        quote_media,
    })
}

fn parse_quote(item: &Value) -> Option<(ChannelQuote, Option<Value>)> {
    let reference = &item["ref_msg"];
    if !reference.is_object() {
        return None;
    }
    let message_item = &reference["message_item"];
    let message_id = json_id(&reference["svr_id"])
        .or_else(|| json_id(&message_item["msg_id"]))
        .unwrap_or_default();
    let title = reference["title"].as_str().unwrap_or_default().trim();
    let body = quote_body(message_item).unwrap_or_default();
    let partial = parse_partial(reference);
    let selected = partial
        .as_ref()
        .and_then(|partial| resolve_partial_quote(&body, partial));
    let selected_text = selected.as_deref().unwrap_or(&body);
    let text = match (title.is_empty(), selected_text.is_empty()) {
        (true, true) => String::new(),
        (true, false) => selected_text.to_string(),
        (false, true) => title.to_string(),
        (false, false) => format!("{title} | {selected_text}"),
    };
    let media =
        matches!(message_item["type"].as_u64(), Some(2 | 3 | 4 | 5)).then(|| message_item.clone());
    Some((
        ChannelQuote {
            message_id,
            text,
            partial_text: selected,
            media: Vec::new(),
        },
        media,
    ))
}

fn quote_body(item: &Value) -> Option<String> {
    match item["type"].as_u64() {
        Some(1) => item["text_item"]["text"].as_str().map(str::to_owned),
        Some(3) => item["voice_item"]["text"].as_str().map(str::to_owned),
        Some(2) => Some("[图片]".into()),
        Some(4) => Some("[文件]".into()),
        Some(5) => Some("[视频]".into()),
        _ => None,
    }
}

fn parse_partial(reference: &Value) -> Option<ChannelPartialQuote> {
    let partial = &reference["partial_text"];
    if !partial.is_object() {
        return None;
    }
    Some(ChannelPartialQuote {
        start: partial["start"].as_str()?.to_string(),
        end: partial["end"].as_str()?.to_string(),
        startindex: partial["startindex"].as_u64()? as usize,
        endindex: partial["endindex"].as_u64()? as usize,
        quotemd5: partial["quotemd5"].as_str().unwrap_or_default().to_string(),
    })
}

fn nth_index(text: &str, value: &str, occurrence: usize, from: usize) -> Option<usize> {
    if value.is_empty() {
        return None;
    }
    let mut position = from;
    for index in 0..=occurrence {
        let found = text.get(position..)?.find(value)?;
        position += found;
        if index < occurrence {
            position += value.len();
        }
    }
    Some(position)
}

fn partial_candidate(
    text: &str,
    partial: &ChannelPartialQuote,
    relative_end: bool,
) -> Option<String> {
    let start = nth_index(text, &partial.start, partial.startindex, 0)?;
    let end_from = if relative_end {
        start + partial.start.len()
    } else {
        0
    };
    let end = nth_index(text, &partial.end, partial.endindex, end_from)?;
    if end < start {
        return None;
    }
    text.get(start..end + partial.end.len()).map(str::to_owned)
}

pub(super) fn resolve_partial_quote(text: &str, partial: &ChannelPartialQuote) -> Option<String> {
    if text.is_empty() || partial.start.is_empty() || partial.end.is_empty() {
        return None;
    }
    let candidates: Vec<String> = [
        partial_candidate(text, partial, false),
        partial_candidate(text, partial, true),
    ]
    .into_iter()
    .flatten()
    .collect();
    if partial.quotemd5.is_empty() {
        return candidates.into_iter().next();
    }
    let expected = partial.quotemd5.to_ascii_lowercase();
    candidates
        .into_iter()
        .find(|candidate| format!("{:x}", Md5::digest(candidate.as_bytes())) == expected)
}

/// Materialize every downloadable item into the agent workspace and merge any
/// cached quote content. Download failures become a visible note on the turn
/// instead of dropping the user's text or dispatching an empty attachment.
pub async fn prepare_input(
    client: &Client,
    workspace: &Path,
    channel_id: Uuid,
    mut parsed: ParsedInput,
    cached_quote: Option<ChannelQuote>,
) -> ChannelInput {
    let mut warnings = Vec::new();
    let mut attachments = Vec::new();
    let mut remaining = MAX_INBOUND_TOTAL_BYTES;
    let mut timed_out = false;
    for item in std::mem::take(&mut parsed.media_items) {
        if remaining == 0 {
            warnings.push("附件总量超过单条消息 200MB 上限".into());
            break;
        }
        match tokio::time::timeout(
            MEDIA_PREPARE_TIMEOUT,
            super::media::download_item(client, workspace, channel_id, &item, remaining),
        )
        .await
        {
            Ok(Ok(Some(media))) => {
                let size = std::fs::metadata(&media.path)
                    .map(|metadata| metadata.len() as usize)
                    .unwrap_or(remaining);
                remaining = remaining.saturating_sub(size);
                attachments.push(media);
            }
            Ok(Ok(None)) => {}
            Ok(Err(error)) => warnings.push(error.to_string()),
            Err(_) => {
                warnings.push("微信附件下载超时".into());
                timed_out = true;
                break;
            }
        }
    }
    if parsed.dropped_media > 0 {
        warnings.push(format!(
            "一条消息最多处理 {MAX_INBOUND_MEDIA} 个附件，另有 {} 个已忽略",
            parsed.dropped_media
        ));
    }

    let mut quote = parsed.input.quote.take();
    if let Some(cached) = cached_quote {
        match &mut quote {
            Some(quote) => {
                if quote.text.is_empty() {
                    quote.text = cached.text;
                }
                quote.message_id = if quote.message_id.is_empty() {
                    cached.message_id
                } else {
                    quote.message_id.clone()
                };
                if quote.media.is_empty() {
                    quote.media = cached.media;
                }
            }
            None => quote = Some(cached),
        }
    }
    if let Some(quote) = &mut quote {
        if quote.text.is_empty() {
            quote.text = "[引用消息内容未缓存]".into();
        }
        for media in quote.media.clone() {
            if Path::new(&media.path).is_file()
                && !attachments.iter().any(|item| item.path == media.path)
            {
                attachments.push(media);
            }
        }
        if quote.media.is_empty()
            && !timed_out
            && remaining > 0
            && let Some(item) = parsed.quote_media.take()
        {
            match tokio::time::timeout(
                MEDIA_PREPARE_TIMEOUT,
                super::media::download_item(client, workspace, channel_id, &item, remaining),
            )
            .await
            {
                Ok(Ok(Some(media))) => {
                    quote.media = vec![media.clone()];
                    attachments.push(media);
                }
                Ok(Ok(None)) => {}
                Ok(Err(error)) => {
                    warnings.push(error.to_string());
                    quote.text = format!("{}\n[引用附件暂不可用]", quote.text);
                }
                Err(_) => {
                    warnings.push("引用附件下载超时".into());
                    quote.text = format!("{}\n[引用附件暂不可用]", quote.text);
                }
            }
        }
    }

    parsed.input.attachments = attachments;
    parsed.input.quote = quote;
    if !warnings.is_empty() {
        let detail = warnings.join("；");
        let note = format!("[微信附件下载失败：{detail}]");
        parsed.input.text = if parsed.input.text.trim().is_empty() {
            note
        } else {
            format!("{}\n{note}", parsed.input.text.trim_end())
        };
    }
    parsed.input
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolates_sender_and_preserves_uint64_ids() {
        let message:Value=serde_json::from_str(r#"{"message_type":1,"message_id":18446744073709551615,"from_user_id":"owner","context_token":"ctx","item_list":[{"type":1,"text_item":{"text":"@成员 你好"}}]}"#).unwrap();
        let parsed = parse_input(&message, "owner").unwrap();
        assert_eq!(parsed.input.key, "18446744073709551615");
        assert_eq!(parsed.input.text, "@成员 你好");
        assert!(parse_input(&message, "other").is_none());
        let mut message = message;
        message["group_id"] = json!("group");
        assert!(parse_input(&message, "owner").is_none());
    }

    #[test]
    fn prefers_each_deliverys_inbound_context_token() {
        let channel: Channel = serde_json::from_value(json!({
            "id": Uuid::new_v4(),
            "name": "test",
            "group_id": Uuid::new_v4(),
            "conversation_id": Uuid::new_v4(),
            "enabled": true,
            "status": "connected",
            "last_error": null,
            "created_at": Utc::now(),
            "updated_at": Utc::now(),
            "token": "bot-token",
            "owner_id": "owner",
            "context_token": "latest-context"
        }))
        .unwrap();
        let mut delivery = ChannelDelivery {
            id: "delivery".into(),
            text: "reply".into(),
            context_token: "inbound-context".into(),
            quote: String::new(),
            media: None,
        };
        assert_eq!(delivery_context(&channel, &delivery), "inbound-context");
        delivery.context_token.clear();
        assert_eq!(delivery_context(&channel, &delivery), "latest-context");
    }

    #[test]
    fn rejects_empty_or_paused_api_responses() {
        assert!(parse_response_body(StatusCode::OK, "").is_err());
        assert!(matches!(
            parse_response_body(StatusCode::OK, r#"{"ret":-14,"errmsg":"paused"}"#),
            Err(AppError::ChannelPaused(_))
        ));
        assert!(is_session_stale_error(
            &parse_response_body(StatusCode::OK, r#"{"ret":-2,"errmsg":"prepare failed"}"#)
                .unwrap_err()
        ));
        assert!(parse_response_body(StatusCode::OK, r#"{"ret":0}"#).is_ok());
    }

    #[test]
    fn ignores_deleted_and_generating_messages_and_bounds_media() {
        let mut message = json!({
            "message_type": 1,
            "message_id": "1",
            "from_user_id": "owner",
            "message_state": 2,
            "item_list": [{"type": 1, "text_item": {"text": "hi"}}]
        });
        message["delete_time_ms"] = json!(123);
        assert!(parse_input(&message, "owner").is_none());
        message["delete_time_ms"] = json!(0);
        message["message_state"] = json!(1);
        assert!(parse_input(&message, "owner").is_none());

        message["message_state"] = json!(2);
        message["item_list"] = Value::Array(
            (0..12)
                .map(|index| {
                    json!({
                        "type": 2,
                        "msg_id": format!("media-{index}"),
                        "image_item": {"media": {"encrypt_query_param": format!("p-{index}")}}
                    })
                })
                .collect(),
        );
        let parsed = parse_input(&message, "owner").unwrap();
        assert_eq!(parsed.media_items.len(), MAX_INBOUND_MEDIA);
        assert_eq!(parsed.dropped_media, 3);
    }

    #[test]
    fn falls_back_to_item_message_ids() {
        let message = json!({
            "message_type": 1,
            "client_id": "",
            "from_user_id": "owner",
            "item_list": [{"type": 1, "msg_id": "18446744073709551614", "text_item": {"text": "hi"}}]
        });
        let parsed = parse_input(&message, "owner").unwrap();
        assert_eq!(parsed.input.key, "18446744073709551614");
    }

    #[test]
    fn client_ids_are_only_used_for_deduplication_not_reply_quotes() {
        let message = json!({
            "message_type": 1,
            "client_id": "123",
            "from_user_id": "owner",
            "item_list": [{
                "type": 1,
                "msg_id": "7536082586269357578",
                "text_item": {"text": "hello"}
            }]
        });
        let parsed = parse_input(&message, "owner").unwrap();
        assert_eq!(parsed.input.key, "123");
        assert_eq!(parsed.input.reply_to_id, "7536082586269357578");
    }

    #[test]
    fn only_quotes_numeric_server_message_ids() {
        assert!(is_server_message_id("18446744073709551615"));
        assert!(!is_server_message_id(""));
        assert!(!is_server_message_id("client-message"));
        assert!(!is_server_message_id("123:456"));
    }

    #[test]
    fn parses_media_and_inline_quotes() {
        let message = json!({
            "message_type": 1,
            "message_id": "7536082586269357575",
            "from_user_id": "owner",
            "context_token": "ctx",
            "item_list": [
                {"type": 1, "text_item": {"text": "看看这个"}, "ref_msg": {
                    "svr_id": "7536082586269357500",
                    "title": "之前的问题",
                    "message_item": {"type": 1, "text_item": {"text": "原始内容"}}
                }},
                {"type": 2, "image_item": {"media": {"encrypt_query_param": "x"}}},
                {"type": 4, "file_item": {"file_name": "a.pdf", "media": {"full_url": "https://weixin.qq.com/a"}}}
            ]
        });
        let parsed = parse_input(&message, "owner").unwrap();
        assert_eq!(parsed.input.text, "看看这个");
        assert_eq!(parsed.media_items.len(), 2);
        let quote = parsed.input.quote.unwrap();
        assert_eq!(quote.message_id, "7536082586269357500");
        assert_eq!(quote.text, "之前的问题 | 原始内容");
    }

    #[test]
    fn resolves_both_partial_quote_index_interpretations() {
        let body = "abcedfabcgh";
        let partial = ChannelPartialQuote {
            start: "a".into(),
            end: "c".into(),
            startindex: 1,
            endindex: 1,
            quotemd5: format!("{:x}", Md5::digest(b"abc")),
        };
        assert_eq!(
            resolve_partial_quote(body, &partial).as_deref(),
            Some("abc")
        );

        let body = "x-end start first-end second-end";
        let selected = "start first-end second-end";
        let partial = ChannelPartialQuote {
            start: "start".into(),
            end: "end".into(),
            startindex: 0,
            endindex: 1,
            quotemd5: format!("{:x}", Md5::digest(selected.as_bytes())),
        };
        assert_eq!(
            resolve_partial_quote(body, &partial).as_deref(),
            Some(selected)
        );
    }

    #[test]
    fn validates_realname_tickets_and_unwraps_data() {
        assert!(is_ticket("0123456789abcdef0123456789abcdef"));
        assert!(!is_ticket("0123"));
        assert!(!is_ticket("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"));
        let value = json!({"data":{"bot_spam_ticket":"0123456789abcdef0123456789abcdef"}});
        assert_eq!(
            response_body(&value)["bot_spam_ticket"].as_str(),
            Some("0123456789abcdef0123456789abcdef")
        );
    }

    #[test]
    fn only_trusts_the_wechat_security_origin() {
        assert_eq!(
            trusted_acctweb_base_url("https://weixin110.qq.com").unwrap(),
            "https://weixin110.qq.com"
        );
        assert!(trusted_acctweb_base_url("https://weixin110.qq.com.evil.test").is_err());
        assert!(trusted_acctweb_base_url("https://evil.qq.com").is_err());
        assert!(trusted_acctweb_base_url("https://qq.com").is_err());
        assert!(trusted_acctweb_base_url("http://weixin110.qq.com").is_err());
        assert!(trusted_acctweb_base_url("https://user@weixin110.qq.com").is_err());
    }

    #[test]
    fn rejects_credential_exfiltration_redirects() {
        for url in [
            "https://ilinkai.weixin.qq.com.evil.test",
            "http://ilinkai.weixin.qq.com",
            "https://user@ilinkai.weixin.qq.com",
            "https://ilinkai.weixin.qq.com:8443",
        ] {
            assert!(trusted_base_url(url).is_err(), "{url}");
        }
    }
}
