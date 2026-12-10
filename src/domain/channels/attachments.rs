//! Pull local media markers out of a public reply before it is rendered for chat.
use super::{ChannelMedia, MediaKind};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::ops::Range;

/// A single reply may reference at most this many local files.
pub(crate) const MAX_MEDIA: usize = 3;
/// Keep one outbound upload bounded in memory; encryption and retry bodies copy it.
pub(crate) const MAX_OUTBOUND_BYTES: u64 = 100 * 1024 * 1024;

/// Why an attachment never made it into the outbox.
///
/// Deliberately no size ceiling: the live iLink endpoint accepted a 30 MB image
/// and a 60 MB file in probing, so if the platform ever does impose a limit it
/// will answer with an error and the delivery loop reports that error to the
/// user instead of us guessing a number.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum MediaSkip {
    Missing,
    OutsideWorkspace,
    Empty,
    InvalidImage,
    TooLarge,
}

impl MediaSkip {
    /// One bullet line for the fallback notice, naming the file.
    pub(crate) fn describe(&self, raw: &str) -> String {
        let name = std::path::Path::new(raw)
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or(raw);
        match self {
            Self::Missing => format!("{name}（找不到文件）"),
            Self::OutsideWorkspace => format!("{name}（不在可发送的 attachments 目录内）"),
            Self::Empty => format!("{name}（空文件）"),
            Self::InvalidImage => format!("{name}（不是有效图片，未发送）"),
            Self::TooLarge => format!("{name}（超过 100MB 上限，未发送）"),
        }
    }
}

/// The fallback message that replaces attachments the bot refused to send.
pub(crate) fn skipped_notice(lines: &[String]) -> String {
    let mut out = String::from("⚠️ 这些附件没能发出：");
    for line in lines {
        out.push_str("\n· ");
        out.push_str(line);
    }
    out.push_str("\n处理完可以重发。");
    out
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Extraction {
    pub text: String,
    pub media: Vec<ChannelMedia>,
    /// Attachments that were cut because a reply may only carry [`MAX_MEDIA`].
    pub dropped: usize,
}

pub(crate) fn extract(content: &str) -> Extraction {
    // Collect every attachment with its span so the media list keeps the order the
    // reply used, no matter which syntax (marker or markdown image) produced it.
    let mut found: Vec<(usize, usize, ChannelMedia)> = Vec::new();
    let protected = protected_ranges(content);
    collect_markers(content, &protected, &mut found);
    collect_markdown_images(content, &protected, &mut found);
    found.sort_by_key(|(start, _, _)| *start);

    let mut text = String::with_capacity(content.len());
    let mut cursor = 0;
    for (start, end, _) in &found {
        if *start < cursor {
            continue;
        }
        let mut stop = *end;
        // A marker alone on its line should not leave a blank line behind.
        if content[..*start].ends_with('\n') && content[stop..].starts_with('\n') {
            stop += 1;
        }
        text.push_str(&content[cursor..*start]);
        cursor = stop;
    }
    text.push_str(&content[cursor..]);

    let mut media = Vec::with_capacity(found.len().min(MAX_MEDIA));
    let mut dropped = 0usize;
    for (_, _, item) in found {
        if media.len() < MAX_MEDIA {
            media.push(item);
        } else {
            dropped += 1;
        }
    }
    Extraction {
        text: tidy(&text),
        media,
        dropped,
    }
}

/// Code blocks and inline code are documentation, not delivery instructions.
fn protected_ranges(content: &str) -> Vec<Range<usize>> {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH;
    let mut ranges = Vec::new();
    let mut code_block_start = None;
    for (event, range) in Parser::new_ext(content, options).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(_)) => code_block_start = Some(range.start),
            Event::End(TagEnd::CodeBlock) => {
                if let Some(start) = code_block_start.take() {
                    ranges.push(start..range.end);
                }
            }
            Event::Code(_) | Event::Html(_) | Event::InlineHtml(_) => ranges.push(range),
            _ => {}
        }
    }
    ranges
}

fn is_protected(start: usize, protected: &[Range<usize>]) -> bool {
    protected
        .iter()
        .any(|range| range.start <= start && start < range.end)
}

fn is_escaped(content: &str, start: usize) -> bool {
    let mut slashes = 0usize;
    for byte in content[..start].bytes().rev() {
        if byte != b'\\' {
            break;
        }
        slashes += 1;
    }
    slashes % 2 == 1
}

/// Removing a marker usually leaves an empty line behind; collapse those runs.
fn tidy(text: &str) -> String {
    let mut lines: Vec<&str> = Vec::new();
    for line in text.split('\n') {
        let line = line.trim_end();
        if line.is_empty() && lines.last().is_none_or(|last| last.is_empty()) {
            continue;
        }
        lines.push(line);
    }
    while lines.last() == Some(&"") {
        lines.pop();
    }
    lines.join("\n")
}

/// `[[image:path]]`, `[[video:path]]`, `[[voice:path]]`, and `[[file:path]]`
/// are explicit attachments.
fn collect_markers(
    content: &str,
    protected: &[Range<usize>],
    found: &mut Vec<(usize, usize, ChannelMedia)>,
) {
    let mut cursor = 0;
    while let Some((offset, kind, prefix)) = find_marker(&content[cursor..]) {
        let start = cursor + offset;
        if is_escaped(content, start) || is_protected(start, protected) {
            cursor = start + prefix;
            continue;
        }
        let after = &content[start + prefix..];
        let Some(end) = after.find("]]") else {
            return;
        };
        let path = after[..end].trim();
        let stop = start + prefix + end + 2;
        if !path.is_empty() {
            found.push((
                start,
                stop,
                ChannelMedia {
                    path: path.to_string(),
                    kind,
                },
            ));
        }
        cursor = stop;
    }
}

fn find_marker(text: &str) -> Option<(usize, MediaKind, usize)> {
    const IMAGE: &str = "[[image:";
    const VIDEO: &str = "[[video:";
    const FILE: &str = "[[file:";
    const VOICE: &str = "[[voice:";
    [
        (IMAGE, MediaKind::Image),
        (VIDEO, MediaKind::Video),
        (FILE, MediaKind::File),
        (VOICE, MediaKind::Voice),
    ]
    .into_iter()
    .filter_map(|(prefix, kind)| text.find(prefix).map(|offset| (offset, kind, prefix.len())))
    .min_by_key(|(offset, _, _)| *offset)
}

/// `![alt](path)` counts as an image attachment when the path is local.
fn collect_markdown_images(
    content: &str,
    protected: &[Range<usize>],
    found: &mut Vec<(usize, usize, ChannelMedia)>,
) {
    let mut cursor = 0;
    while let Some(offset) = content[cursor..].find("![") {
        let start = cursor + offset;
        if is_escaped(content, start) || is_protected(start, protected) {
            cursor = start + 2;
            continue;
        }
        let Some(label_offset) = content[start..].find("](") else {
            return;
        };
        let label_end = start + label_offset;
        let Some(close_offset) = content[label_end..].find(')') else {
            return;
        };
        let close = label_end + close_offset;
        let path = content[label_end + 2..close].trim();
        let local = !path.is_empty()
            && !path.starts_with("http://")
            && !path.starts_with("https://")
            && !path.starts_with("data:");
        if local {
            found.push((
                start,
                close + 1,
                ChannelMedia {
                    path: path.to_string(),
                    kind: MediaKind::Image,
                },
            ));
        }
        cursor = close + 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pulls_explicit_markers_out_of_the_text() {
        let extraction =
            extract("图在下面\n[[image:attachments/a.png]]\n报告[[file:out/report.html]]");
        assert_eq!(extraction.text, "图在下面\n报告");
        assert_eq!(
            extraction.media,
            vec![
                ChannelMedia {
                    path: "attachments/a.png".into(),
                    kind: MediaKind::Image
                },
                ChannelMedia {
                    path: "out/report.html".into(),
                    kind: MediaKind::File
                },
            ]
        );
    }

    #[test]
    fn treats_local_markdown_images_as_attachments_but_keeps_remote_ones() {
        let extraction = extract(
            "看这张 ![走势](attachments/chart.webp)，参考 ![站点](https://example.com/a.png)",
        );
        assert_eq!(extraction.media.len(), 1);
        assert_eq!(extraction.media[0].path, "attachments/chart.webp");
        assert_eq!(extraction.media[0].kind, MediaKind::Image);
        assert!(extraction.text.contains("https://example.com/a.png"));
        assert!(!extraction.text.contains("attachments/chart.webp"));
    }

    #[test]
    fn keeps_media_in_the_order_the_reply_used_them() {
        let extraction =
            extract("![走势](attachments/chart.png)\n\n[[file:attachments/report.html]]");
        assert_eq!(extraction.text, "");
        assert_eq!(extraction.media[0].kind, MediaKind::Image);
        assert_eq!(extraction.media[1].kind, MediaKind::File);
    }

    #[test]
    fn caps_attachments_and_tolerates_broken_markers() {
        let extraction = extract("[[image:a.png]][[image:b.png]][[file:c.pdf]][[file:d.docx]]");
        assert_eq!(extraction.media.len(), MAX_MEDIA);
        assert_eq!(extraction.text, "");

        let broken = extract("保留 [[image:");
        assert!(broken.media.is_empty());
        assert_eq!(broken.dropped, 0);
        assert_eq!(broken.text, "保留 [[image:");
    }

    #[test]
    fn ignores_markers_inside_code_blocks_inline_code_html_and_escapes() {
        let content = concat!(
            "```md\n",
            "[[file:code.pdf]]\n",
            "![code](code.png)\n",
            "```\n\n",
            "`[[file:inline.pdf]]` and `![inline](inline.png)`\n\n",
            "\\[[file:escaped.pdf]]\n\n",
            "<!-- [[file:comment.pdf]] -->",
        );
        let extraction = extract(content);
        assert!(extraction.media.is_empty());
        assert_eq!(extraction.text, content);
    }

    #[test]
    fn explicit_file_marker_wins_over_an_image_extension() {
        let extraction = extract("[[file:attachments/chart.png]]");
        assert_eq!(
            extraction.media,
            vec![ChannelMedia {
                path: "attachments/chart.png".into(),
                kind: MediaKind::File,
            }]
        );
    }

    #[test]
    fn describes_each_skip_reason_for_the_user() {
        assert_eq!(
            MediaSkip::OutsideWorkspace.describe("/etc/passwd"),
            "passwd（不在可发送的 attachments 目录内）"
        );
        assert_eq!(
            MediaSkip::Missing.describe("a/b.pdf"),
            "b.pdf（找不到文件）"
        );
        assert_eq!(MediaSkip::Empty.describe("x.txt"), "x.txt（空文件）");
        assert_eq!(
            MediaSkip::InvalidImage.describe("attachments/fake.png"),
            "fake.png（不是有效图片，未发送）"
        );
        assert_eq!(
            MediaSkip::TooLarge.describe("attachments/large.bin"),
            "large.bin（超过 100MB 上限，未发送）"
        );
    }

    #[test]
    fn notice_lists_every_skipped_file() {
        let notice = skipped_notice(&["big.png（找不到文件）".to_string()]);
        assert!(notice.starts_with("⚠️ 这些附件没能发出："));
        assert!(notice.contains("· big.png"));
        assert!(notice.ends_with("处理完可以重发。"));
    }
}
