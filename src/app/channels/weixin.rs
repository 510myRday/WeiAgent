//! Small native iLink transport; no OpenClaw runtime or second LLM is involved.
use crate::{
    domain::channels::{Channel, ChannelDelivery, ChannelInput},
    error::{AppError, AppResult},
    http_client::{HttpClientConfig, build_reqwest_client},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::{Client, Url};
use serde_json::{Value, json};
use std::time::Duration;
use uuid::Uuid;

pub fn client() -> AppResult<Client> {
    build_reqwest_client(
        HttpClientConfig::new()
            .timeout(Duration::from_secs(40))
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

fn headers(request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    request
        .header("iLink-App-Id", "bot")
        .header("iLink-App-ClientVersion", "196608")
}

async fn decode(response: Result<reqwest::Response, reqwest::Error>) -> AppResult<Value> {
    let response =
        response.map_err(|_| AppError::Process("微信连接失败，请检查网络后重试".into()))?;
    if !response.status().is_success() {
        return Err(AppError::Process(format!(
            "微信服务请求失败（HTTP {}）",
            response.status().as_u16()
        )));
    }
    let value: Value = response
        .json()
        .await
        .map_err(|_| AppError::Process("微信返回了无法解析的数据".into()))?;
    for field in ["ret", "errcode"] {
        if let Some(code) = value[field].as_i64()
            && code != 0
        {
            if code == -14 {
                return Err(AppError::Conflict("微信登录已过期，请重新扫码连接".into()));
            }
            return Err(AppError::Process(format!(
                "微信服务暂不可用（错误码 {code}）"
            )));
        }
    }
    Ok(value)
}

pub async fn post(
    client: &Client,
    base: &str,
    token: &str,
    path: &str,
    mut body: Value,
) -> AppResult<Value> {
    let base = trusted_base_url(base)?;
    if !token.is_empty() {
        body["base_info"] =
            json!({"channel_version":"3.0.0/weiagent-0.1.0","bot_agent":"WeiAgent/0.1.0"});
    }
    let uin = u32::from_le_bytes(Uuid::new_v4().as_bytes()[..4].try_into().unwrap());
    let mut request = headers(client.post(format!("{base}/ilink/bot/{path}")))
        .header("AuthorizationType", "ilink_bot_token")
        .header("X-WECHAT-UIN", STANDARD.encode(uin.to_string()))
        .json(&body);
    if !token.is_empty() {
        request = request.bearer_auth(token);
    }
    decode(request.send().await).await
}

pub async fn login_status(
    client: &Client,
    base: &str,
    qrcode: &str,
    pin: Option<&str>,
) -> AppResult<Value> {
    let base = trusted_base_url(base)?;
    let mut request = headers(client.get(format!("{base}/ilink/bot/get_qrcode_status")))
        .query(&[("qrcode", qrcode)]);
    if let Some(pin) = pin {
        request = request.query(&[("verify_code", pin)]);
    }
    decode(request.send().await).await
}

pub async fn updates(client: &Client, channel: &Channel) -> AppResult<Value> {
    post(
        client,
        &channel.base_url,
        &channel.token,
        "getupdates",
        json!({"get_updates_buf":channel.sync_cursor}),
    )
    .await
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

pub async fn send(client: &Client, channel: &Channel, delivery: &ChannelDelivery) -> AppResult<()> {
    let context = if channel.context_token.is_empty() {
        &delivery.context_token
    } else {
        &channel.context_token
    };
    if context.is_empty() {
        return Err(AppError::Conflict(
            "请先在微信中向机器人发送一条消息".into(),
        ));
    }
    // Reuse the persisted client ID on retries. Never attach internal reasoning/tool events.
    post(
        client,
        &channel.base_url,
        &channel.token,
        "sendmessage",
        json!({"msg":{
            "from_user_id":"","to_user_id":channel.owner_id,"client_id":delivery.id,
            "message_type":2,"message_state":2,"context_token":context,
            "item_list":[{"type":1,"text_item":{"text":delivery.text}}]
        }}),
    )
    .await?;
    Ok(())
}

pub fn parse_input(message: &Value, owner: &str) -> Option<ChannelInput> {
    if message["message_type"].as_u64() != Some(1)
        || message["from_user_id"].as_str() != Some(owner)
        || message["group_id"].as_str().is_some_and(|s| !s.is_empty())
    {
        return None;
    }
    // Never round a uint64 ID through f64. serde_json retains integer precision.
    let key = message
        .get("message_id")
        .filter(|v| !v.is_null())
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| v.to_string())
        })
        .or_else(|| {
            message["client_id"]
                .as_str()
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
        })?;
    let items = message["item_list"].as_array()?;
    let mut text = Vec::new();
    let mut unsupported = false;
    for item in items {
        match item["type"].as_u64() {
            Some(1) => {
                if let Some(value) = item["text_item"]["text"].as_str() {
                    text.push(value.to_string())
                }
            }
            Some(3) => {
                if let Some(value) = item["voice_item"]["text"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                {
                    text.push(value.to_string())
                } else {
                    unsupported = true
                }
            }
            _ => unsupported = true,
        }
    }
    Some(ChannelInput {
        key,
        text: text.join("\n"),
        context_token: message["context_token"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        conversation_id: None,
        unsupported,
        run_id: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn isolates_sender_and_preserves_uint64_ids() {
        let message:Value=serde_json::from_str(r#"{"message_type":1,"message_id":18446744073709551615,"from_user_id":"owner","context_token":"ctx","item_list":[{"type":1,"text_item":{"text":"@成员 你好"}}]}"#).unwrap();
        let input = parse_input(&message, "owner").unwrap();
        assert_eq!(input.key, "18446744073709551615");
        assert_eq!(input.text, "@成员 你好");
        assert!(parse_input(&message, "other").is_none());
        let mut message = message;
        message["group_id"] = json!("group");
        assert!(parse_input(&message, "owner").is_none());
    }
    #[test]
    fn rejects_credential_exfiltration_redirects() {
        for url in [
            "https://ilinkai.weixin.qq.com.evil.test",
            "http://ilinkai.weixin.qq.com",
            "https://user@ilinkai.weixin.qq.com",
            "https://127.0.0.1",
            "https://ilinkai.weixin.qq.com:8443",
        ] {
            assert!(trusted_base_url(url).is_err(), "{url}");
        }
        assert!(trusted_base_url("https://ilinkai.weixin.qq.com").is_ok());
    }
}
