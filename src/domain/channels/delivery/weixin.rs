use crate::{
    domain::channels::{Channel, ChannelDelivery},
    error::AppResult,
};
use serde_json::{Value, json};

// Provisional iLink request budget, independent of Feishu. No documented server limit.
const TEXT_BYTES: usize = 150 * 1024;

pub(crate) fn base_info() -> Value {
    json!({"channel_version":"3.0.0/weiagent-0.1.0","bot_agent":"WeiAgent/0.1.0"})
}

pub(crate) fn delivery_context<'a>(channel: &'a Channel, delivery: &'a ChannelDelivery) -> &'a str {
    if delivery.context_token.is_empty() {
        &channel.context_token
    } else {
        &delivery.context_token
    }
}

pub(crate) fn is_server_message_id(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
}

pub(crate) fn text_item(text: &str) -> Value {
    json!({"type":1,"text_item":{"text":text}})
}

pub(crate) fn request_body(
    channel: &Channel,
    id: &str,
    context: &str,
    quote: &str,
    item: Value,
) -> Value {
    let mut msg = json!({
        "from_user_id":"","to_user_id":channel.owner_id,"client_id":id,
        "message_type":2,"message_state":2,"context_token":context,
        "item_list":[item]
    });
    if is_server_message_id(quote) {
        msg["ref_msg"] = json!({"svr_id": quote});
    }
    json!({"msg":msg})
}

pub(super) fn parts(
    channel: &Channel,
    key: &str,
    text: &str,
    context: &str,
    quote: &str,
) -> AppResult<Vec<String>> {
    let context = if context.is_empty() {
        &channel.context_token
    } else {
        context
    };
    let size = |index: usize, body: &str| {
        let mut request = request_body(
            channel,
            &format!("{key}:{index}"),
            context,
            if index == 0 { quote } else { "" },
            text_item(body),
        );
        if !channel.token.is_empty() {
            request["base_info"] = base_info();
        }
        request.to_string().len()
    };
    super::split::parts(text, TEXT_BYTES, None, size, |s| {
        json!(s).to_string().len() - 2
    })
}
