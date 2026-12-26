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

pub(crate) fn task_run_notice(task_title: &str, success: bool, detail: &str) -> String {
    let heading = if success {
        "🤖 AI 执行完成"
    } else {
        "⚠️ AI 执行未完成"
    };
    let title = task_title.trim();
    let mut text = format!("{heading}\n\n标题：{title}\n\n执行结果：");
    let detail = detail.trim();
    if detail.is_empty() {
        text.push_str("无返回内容");
    } else if success {
        text.push_str(detail);
    } else {
        let mut chars = detail.chars();
        text.extend(chars.by_ref().take(1200));
        if chars.next().is_some() {
            text.push('…');
        }
    }
    text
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

#[cfg(test)]
mod tests {
    use super::task_run_notice;

    #[test]
    fn task_run_notice_labels_title_and_preserves_the_result() {
        let title = "下载报销文件";
        let report = format!("{}最后一行", "详细结果".repeat(1800));
        assert!(task_run_notice(title, true, &report).ends_with(&report));
        assert_eq!(
            task_run_notice(title, true, "下载报销文件\n\n已保存到下载目录。"),
            "🤖 AI 执行完成\n\n标题：下载报销文件\n\n执行结果：下载报销文件\n\n已保存到下载目录。"
        );
        assert_eq!(
            task_run_notice(title, false, "登录已过期。"),
            "⚠️ AI 执行未完成\n\n标题：下载报销文件\n\n执行结果：登录已过期。"
        );
        assert_eq!(
            task_run_notice(title, true, "  "),
            "🤖 AI 执行完成\n\n标题：下载报销文件\n\n执行结果：无返回内容"
        );
    }
}
