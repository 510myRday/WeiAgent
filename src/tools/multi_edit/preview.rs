use std::{path::Path, time::Duration};

use serde_json::{Value, json};
use similar::TextDiff;

use super::{MAX_CONTENT_BYTES, StagedFileOperation, decode_text, fsutil};

fn text(bytes: &[u8]) -> Option<String> {
    if bytes.len() > MAX_CONTENT_BYTES {
        return None;
    }
    let (value, _) = decode_text(bytes).ok()?;
    if value.contains('\0') || value.lines().take(50_001).count() > 50_000 {
        return None;
    }
    Some(value)
}

fn unified(before: &[u8], after: &[u8]) -> Option<String> {
    let old = text(before)?;
    let new = text(after)?;
    let diff = TextDiff::configure()
        .timeout(Duration::from_millis(50))
        .diff_lines(&old, &new);
    Some(diff.unified_diff().context_radius(2).to_string())
}

/// Stay below the serialized tool-result limit, even for escaped strings.
/// A plain move changes only the path. An overwrite compares both versions
/// of the destination so the displaced content is visible.
pub(super) fn build(cwd: &Path, staged: &[StagedFileOperation]) -> Value {
    let name = |path: &Path| fsutil::display_path(path.strip_prefix(cwd).unwrap_or(path));
    let mut remaining = 22_000usize;
    let mut diffs = Vec::new();
    for op in staged {
        let (path, kind, body) = match op {
            StagedFileOperation::Update {
                path,
                old_content,
                new_content,
                ..
            } => (name(path), "edit", unified(old_content, new_content)),
            StagedFileOperation::Create {
                path,
                previous_content,
                content,
                ..
            } => (
                name(path),
                if previous_content.is_some() {
                    "edit"
                } else {
                    "create"
                },
                unified(previous_content.as_deref().unwrap_or_default(), content),
            ),
            StagedFileOperation::Delete { path, content } => {
                (name(path), "delete", unified(content, &[]))
            }
            StagedFileOperation::Move {
                from,
                to,
                content,
                overwritten_content,
            } => (
                format!("{} → {}", name(from), name(to)),
                "move",
                match overwritten_content {
                    Some(previous) => unified(previous, content),
                    None => Some(String::new()),
                },
            ),
        };
        let mut diff = body.as_deref().unwrap_or_default();
        let mut truncated = body.is_none();
        loop {
            let entry = json!({"path": path, "kind": kind, "diff": diff, "truncated": truncated});
            let cost = entry.to_string().len() + 1;
            if cost <= remaining {
                remaining -= cost;
                diffs.push(entry);
                break;
            }
            if diff.is_empty() {
                break;
            }
            truncated = true;
            let keep = diff
                .len()
                .saturating_sub((cost - remaining).min(diff.len() / 2 + 1));
            diff = &diff[..diff.floor_char_boundary(keep)];
        }
        if remaining < 100 {
            break;
        }
    }
    json!({"omitted": staged.len() - diffs.len(), "diffs": diffs})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn displays_creates_deletes_and_overwritten_move_targets() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        let result = build(
            cwd,
            &[
                StagedFileOperation::Create {
                    path: cwd.join("a"),
                    previous_content: None,
                    content: b"abc\n".to_vec(),
                },
                StagedFileOperation::Delete {
                    path: cwd.join("b"),
                    content: b"xyz\n".to_vec(),
                },
                StagedFileOperation::Move {
                    from: cwd.join("c"),
                    to: cwd.join("d"),
                    content: b"src\n".to_vec(),
                    overwritten_content: Some(b"dst\n".to_vec()),
                },
            ],
        );
        let diffs = &result["diffs"];
        assert_eq!(diffs[0]["path"], "a");
        assert!(diffs[0]["diff"].as_str().unwrap().contains("+abc"));
        assert!(diffs[1]["diff"].as_str().unwrap().contains("-xyz"));
        assert_eq!(diffs[2]["path"], "c → d");
        assert!(diffs[2]["diff"].as_str().unwrap().contains("-dst\n+src"));
    }

    #[test]
    fn huge_unicode_and_binary_previews_are_bounded() {
        let result = build(
            Path::new("."),
            &[
                StagedFileOperation::Delete {
                    path: "binary".into(),
                    content: vec![0, 1, 2],
                },
                StagedFileOperation::Delete {
                    path: "huge".into(),
                    content: "你\t\"".repeat(100_000).into_bytes(),
                },
            ],
        );
        assert!(result.to_string().len() < 24_000);
        assert_eq!(result["diffs"][0]["truncated"], true);
        assert_eq!(result["diffs"][1]["truncated"], true);
    }
}
