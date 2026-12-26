use crate::{
    domain::channels::{Channel, text::markdown},
    error::AppResult,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const TEXT_BYTES: usize = 150 * 1024;
pub(crate) const CARD_BYTES: usize = 30 * 1024;
const TABLES_PER_COMPONENT: usize = 4;

pub(crate) fn valid_id(value: &str, prefix: &str) -> bool {
    value.starts_with(prefix)
        && value.len() > prefix.len()
        && value.len() <= 160
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn delivery_uuid(channel: Uuid, key: &str) -> String {
    let hash = Sha256::digest(format!("{channel}:{key}"));
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&hash[..16]);
    Uuid::from_bytes(bytes).to_string()
}

pub(crate) fn card(text: &str, action: Option<(Uuid, &str, &str)>) -> Value {
    let Some((channel, conversation, approval)) = action else {
        return json!({"schema":"2.0","config":{"update_multi":true},
            "body":{"elements":[{"tag":"markdown","content":text.replace("<at ","&lt;at ")}]}});
    };
    // Approval commands are untrusted text: never interpret Markdown or links.
    let mut elements = vec![json!({"tag":"div","text":{"tag":"plain_text","content":text}})];
    let buttons=[("reject","拒绝","danger"),("approve","允许本次","primary")].map(|(decision,label,style)|json!({
            "tag":"button","text":{"tag":"plain_text","content":label},"type":style,
            "value":{"channel":channel,"conversation":conversation,"approval":approval,"decision":decision}
        }));
    elements.push(json!({"tag":"action","actions":buttons}));
    json!({"config":{"wide_screen_mode":true,"update_multi":true},"elements":elements})
}

pub(crate) fn request_body(
    channel: Uuid,
    id: &str,
    recipient: Option<&str>,
    topic: bool,
    ty: &str,
    content: Value,
) -> Value {
    let mut body =
        json!({"msg_type":ty,"content":content.to_string(),"uuid":delivery_uuid(channel,id)});
    if let Some(recipient) = recipient {
        body["receive_id"] = recipient.into();
    } else if topic {
        body["reply_in_thread"] = true.into();
    }
    body
}

pub(crate) fn approval_action<'a>(
    channel: Uuid,
    id: &'a str,
    text: &str,
) -> Option<(Uuid, &'a str, &'a str)> {
    id.strip_prefix("approval:")
        .filter(|_| !text.starts_with("[1/"))
        .and_then(|s| s.strip_suffix(":0"))
        .and_then(|s| s.split_once(':'))
        .map(|(cid, aid)| (channel, cid, aid))
}

pub(crate) fn use_card(id: &str, action: bool) -> bool {
    action || id.starts_with("reply:") || id.starts_with("task-run:") || id.starts_with("cron:")
}

pub(super) fn reply(channel: &Channel, title: &str, agent: &str, text: &str) -> String {
    if channel.feishu.as_ref().is_some_and(|f| f.options.cards) {
        format!("💬 {title}\n🤖 {agent}\n\n{text}")
    } else {
        crate::domain::channels::text::reply(title, agent, text)
    }
}

pub(super) fn parts(
    channel: &Channel,
    key: &str,
    text: &str,
    context: &str,
    quote: &str,
) -> AppResult<Vec<String>> {
    let f = channel.feishu.as_ref();
    let cards = f.is_some_and(|f| f.options.cards);
    let topic = f.is_some_and(|f| f.is_topic(context));
    let chat = f.and_then(|f| f.recipient(context)).unwrap_or(context);
    let recipient = |index| (!(valid_id(quote, "om_") && (index == 0 || topic))).then_some(chat);
    // Approvals always have a plain command fallback. Add buttons only if
    // the full command fits a single interactive card at send time.
    let rich = cards && use_card(key, false);
    let notice;
    let text = if key.starts_with("task-run:") {
        // Start the result in a new block so a leading table is recognized.
        notice = text.replacen("\n\n执行结果：", "\n\n执行结果：\n\n", 1);
        &notice
    } else {
        text
    };
    let plain;
    let text = if !rich
        && (key.starts_with("task-run:")
            || context.starts_with("member:chat:") && key.starts_with("reply:"))
    {
        plain = markdown(text);
        &plain
    } else {
        text
    };
    let size = |index, body: &str| {
        let (ty, content) = if rich {
            ("interactive", card(body, None))
        } else {
            ("text", json!({"text":body}))
        };
        request_body(
            channel.id,
            &format!("{key}:{index}"),
            recipient(index),
            topic,
            ty,
            content,
        )
        .to_string()
        .len()
    };
    // The API embeds serialized content in a second JSON string.
    let encoded_len = |s: &str| {
        let inner = if rich {
            json!(s.replace("<at ", "&lt;at "))
        } else {
            json!(s)
        };
        json!(inner.to_string()).to_string().len()
    };
    let quotes = encoded_len("");
    super::split::parts(
        text,
        if rich { CARD_BYTES } else { TEXT_BYTES },
        rich.then_some(TABLES_PER_COMPONENT),
        size,
        |s| encoded_len(s) - quotes,
    )
}
