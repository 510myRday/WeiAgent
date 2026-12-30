use std::ops::Range;

pub(super) struct Match {
    pub range: Range<usize>,
    pub replacement: String,
    pub line: usize,
}

fn indent(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

fn common_indent(text: &str) -> &str {
    let mut lines = text
        .split('\n')
        .filter(|s| !s.trim().is_empty())
        .map(indent);
    let Some(first) = lines.next() else { return "" };
    lines.fold(first, |prefix, line| {
        let len = prefix
            .bytes()
            .zip(line.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        &prefix[..len]
    })
}

// Only accept whole lines with the same relative indentation. A candidate
// with different internal whitespace (e.g. a Python block) is a hint only.
pub(super) fn whitespace_match(
    content: &str,
    old: &str,
    new: &str,
) -> Result<Option<Match>, String> {
    if old.trim().is_empty() {
        return Ok(None);
    }
    let old_indent = common_indent(old);
    let pattern: Vec<_> = old
        .split_terminator('\n')
        .map(|s| {
            s.trim_end_matches([' ', '\t'])
                .strip_prefix(old_indent)
                .unwrap_or("")
        })
        .collect();
    let mut lines = content.split_inclusive('\n').peekable();
    let mut offset = 0;
    let mut line_number = 0;
    let mut budget = content.len().saturating_mul(8);
    let mut best = None;
    let mut best_rank = 0;
    let mut ambiguous = false;
    while let Some(&first) = lines.peek() {
        line_number += 1;
        let start = offset;
        offset += first.len();
        let mut window = lines.clone();
        lines.next();
        let mut actual_indent = None;
        let mut len = 0;
        let mut matches = true;
        for expected in &pattern {
            let Some(line) = window.next() else {
                matches = false;
                break;
            };
            budget = budget
                .checked_sub(line.len())
                .ok_or("too many possible whitespace matches; provide more specific context")?;
            len += line.len();
            let body = line.trim_end_matches([' ', '\t', '\n']);
            if expected.is_empty() && body.is_empty() {
                continue;
            }
            let Some(prefix) = body.strip_suffix(expected) else {
                matches = false;
                break;
            };
            if prefix != indent(prefix) || actual_indent.is_some_and(|p| p != prefix) {
                matches = false;
                break;
            }
            actual_indent = Some(prefix);
        }
        if !matches {
            continue;
        }
        let Some(prefix) = actual_indent else {
            continue;
        };
        let has_lf = content.as_bytes()[start + len - 1] == b'\n';
        if old.ends_with('\n') && !has_lf {
            continue;
        }
        let end = start + len - usize::from(has_lf && !old.ends_with('\n'));
        // Prefer trailing whitespace differences over an indentation shift.
        let rank = if prefix == old_indent { 2 } else { 1 };
        if rank == best_rank {
            ambiguous = true;
            continue;
        }
        if rank < best_rank {
            continue;
        }
        best_rank = rank;
        ambiguous = false;
        best = Some((start..end, prefix, line_number));
    }
    if ambiguous {
        return Err("multiple whitespace matches; provide unique exact context".into());
    }
    let Some((range, prefix, line)) = best else {
        return Ok(None);
    };
    let replacement = if prefix == old_indent {
        new.to_owned()
    } else {
        let mut result = String::new();
        for part in new.split_inclusive('\n') {
            if !part.trim().is_empty() {
                let rest = part
                    .strip_prefix(old_indent)
                    .ok_or("cannot preserve indentation; provide exact context")?;
                if result.len() + prefix.len() + rest.len() > super::MAX_CONTENT_BYTES {
                    return Err("adjusted replacement exceeds the size limit".into());
                }
                result.push_str(prefix);
                result.push_str(rest);
            } else {
                result.push_str(part);
            }
        }
        result
    };
    Ok(Some(Match {
        range,
        replacement,
        line,
    }))
}

/// Similarity is diagnostic only. Cap both work and disclosed source text.
pub(super) fn hint(content: &str, old: &str) -> String {
    let Some(anchor) = old
        .lines()
        .map(str::trim)
        .max_by_key(|s| s.len())
        .filter(|s| !s.is_empty())
    else {
        return String::new();
    };
    let anchor: String = anchor.chars().take(120).collect();
    let mut best = None;
    let mut score = 0.72;
    for (i, line) in content
        .lines()
        .enumerate()
        .filter(|(_, s)| !s.trim().is_empty())
        .take(10_000)
    {
        let snippet: String = line.trim().chars().take(120).collect();
        let similarity = strsim::jaro(&anchor, &snippet);
        if similarity > score {
            score = similarity;
            best = Some((i + 1, line));
            if score == 1.0 {
                break;
            }
        }
    }
    best.map_or_else(String::new, |(number, line)| {
        let snippet: String = line.chars().take(180).collect();
        format!("; similar line {number}: {snippet:?}. Re-read the surrounding lines and retry with exact text")
    })
}

#[cfg(test)]
mod tests {
    use super::super::{MultiEditFileEdit, apply_edits_to_lf};

    fn edit(
        content: &str,
        old: &str,
        new: &str,
        all: bool,
    ) -> Result<(String, Vec<String>), String> {
        let mut warnings = Vec::new();
        let edit = MultiEditFileEdit {
            old_string: old.to_string(),
            new_string: new.to_string(),
            replace_all: all,
            start_line: None,
        };
        let (text, _) = apply_edits_to_lf(content, &[edit], "demo.py", 1, &mut warnings)?;
        Ok((text, warnings))
    }

    #[test]
    fn unique_block_rebases_indentation_and_keeps_surrounding_newlines() {
        let (result, warnings) = edit(
            "start\n    if ok:  \n        work()\nend\n",
            "  if ok:\n      work()",
            "  if ok:\n      log()\n      run()",
            false,
        )
        .unwrap();
        assert_eq!(
            result,
            "start\n    if ok:\n        log()\n        run()\nend\n"
        );
        assert!(warnings[0].contains("demo.py:2"));
        assert_eq!(edit("ok  \nnext\n", "ok\n", "", false).unwrap().0, "next\n");
    }

    #[test]
    fn exact_match_beats_whitespace_and_replace_all_stays_exact() {
        let (result, warnings) = edit("ok  \nok\n", "ok\n", "yes\n", false).unwrap();
        assert_eq!(result, "ok  \nyes\n");
        assert!(warnings.is_empty());
        assert!(edit("ok  \n", "ok\n", "yes\n", true).is_err());
        let (result, _) = edit("ok \nok\nok \n", "ok \n", "yes\n", true).unwrap();
        assert_eq!(result, "yes\nok\nyes\n");
    }

    #[test]
    fn ambiguous_or_nonuniform_indentation_cannot_auto_edit() {
        let error = edit("  ok\n  ok\n", "    ok", "    yes", false).unwrap_err();
        assert!(error.contains("multiple whitespace matches"));
        assert!(edit("if ok:\nwork()\n", "if ok:\n    work()", "pass", false).is_err());
        assert!(edit("a + b\n", "a+b", "a-b", false).is_err());
    }

    #[test]
    fn approximate_unicode_hint_is_diagnostic_only() {
        let error = edit("开头\n标题：欢迎回来\n", "标题：欢迎回家", "替换", false).unwrap_err();
        assert!(error.contains("similar line 2"));
        assert!(error.contains("标题：欢迎回来"));
    }
}
