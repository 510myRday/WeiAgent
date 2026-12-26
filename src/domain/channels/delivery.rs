//! Plan each text delivery before persisting it. Retries reuse the same parts and IDs.
pub(crate) mod feishu;
mod split;
pub(crate) mod weixin;

use super::{Channel, ChannelKind};
use crate::error::AppResult;

pub(crate) fn reply(channel: &Channel, title: &str, agent: &str, text: &str) -> String {
    match channel.kind {
        ChannelKind::Weixin => super::text::reply(title, agent, text),
        ChannelKind::Feishu => feishu::reply(channel, title, agent, text),
    }
}

pub(crate) fn parts(
    channel: &Channel,
    key: &str,
    text: &str,
    context: &str,
    quote: &str,
) -> AppResult<Vec<String>> {
    match channel.kind {
        ChannelKind::Weixin => weixin::parts(channel, key, text, context, quote),
        ChannelKind::Feishu => feishu::parts(channel, key, text, context, quote),
    }
}
