//! Shared boundary selection. Each transport owns its budget and wire encoding.
use crate::error::{AppError, AppResult};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag};
use std::ops::Range;

#[derive(Clone, Copy, PartialEq)]
enum Block {
    Table,
    Fence,
}

fn blocks(text: &str) -> Vec<(Range<usize>, Block)> {
    Parser::new_ext(text, Options::ENABLE_TABLES)
        .into_offset_iter()
        .filter_map(|(event, range)| match event {
            Event::Start(Tag::Table(_)) => Some((range, Block::Table)),
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(_))) => Some((range, Block::Fence)),
            _ => None,
        })
        .collect()
}

pub(super) fn parts(
    text: &str,
    limit: usize,
    table_limit: Option<usize>,
    size: impl Fn(usize, &str) -> usize,
    cost: impl Fn(&str) -> usize,
) -> AppResult<Vec<String>> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let blocks = table_limit.map(|_| blocks(text)).unwrap_or_default();
    let max_tables = table_limit.unwrap_or(usize::MAX);
    let tables = blocks
        .iter()
        .filter(|(_, kind)| *kind == Block::Table)
        .count();
    if text.len() <= limit && tables <= max_tables && size(0, text) <= limit {
        return Ok(vec![text.to_owned()]);
    }

    // The first request may be a reply, later ones a regular post. Reserve
    // enough digits for both the client ID and sequence label in either case.
    let n = text.len();
    let label = format!("[{n}/{n}]\n");
    let overhead = size(0, &label).max(size(n, &label));
    let budget = limit.saturating_sub(overhead);
    let too_large = || AppError::BadRequest("渠道消息超过单条发送容量".into());
    if budget < 16 {
        return Err(too_large());
    }
    let mut writer = Writer {
        budget,
        cost: &cost,
        used: 0,
        tables: 0,
        current: String::new(),
        parts: Vec::new(),
    };
    let mut cursor = 0;
    for (range, kind) in blocks {
        writer.plain(&text[cursor..range.start]);
        let block = &text[range.clone()];
        if kind == Block::Table && writer.tables == max_tables {
            writer.flush();
        }
        if cost(block) <= budget {
            writer.push(block);
            writer.tables += usize::from(kind == Block::Table);
        } else {
            match kind {
                Block::Table => writer.table(block),
                Block::Fence => {
                    writer.flush();
                    writer.code(block);
                }
            }
        }
        cursor = range.end;
    }
    writer.plain(&text[cursor..]);
    writer.flush();
    // The parser leaves separators (including the newline after a closing
    // fence) outside the block. Never deliver those as numbered empty cards.
    if table_limit.is_some() {
        writer.parts.retain(|part| !part.trim().is_empty());
    }
    let count = writer.parts.len();
    for (index, part) in writer.parts.iter_mut().enumerate() {
        if count > 1 {
            part.insert_str(0, &format!("[{}/{count}]\n", index + 1));
        }
        // Verify the final serialized request, including all generated Markdown.
        if size(index, part) > limit {
            return Err(too_large());
        }
    }
    Ok(writer.parts)
}

struct Writer<'a> {
    budget: usize,
    cost: &'a dyn Fn(&str) -> usize,
    used: usize,
    tables: usize,
    current: String,
    parts: Vec<String>,
}

impl Writer<'_> {
    fn flush(&mut self) {
        if !self.current.is_empty() {
            self.parts.push(std::mem::take(&mut self.current));
        }
        self.used = 0;
        self.tables = 0;
    }

    fn push(&mut self, unit: &str) {
        let len = (self.cost)(unit);
        if self.used + len > self.budget {
            self.flush();
        }
        self.current.push_str(unit);
        self.used += len;
    }

    fn plain(&mut self, text: &str) {
        for paragraph in text.split_inclusive("\n\n") {
            if (self.cost)(paragraph) <= self.budget {
                self.push(paragraph);
                continue;
            }
            for line in paragraph.split_inclusive('\n') {
                self.line(line);
            }
        }
    }

    fn line(&mut self, mut line: &str) {
        while !line.is_empty() {
            let mut end = line.floor_char_boundary(self.budget.min(line.len()));
            if (self.cost)(&line[..end]) > self.budget {
                let mut lo = 0;
                let mut hi = end;
                while lo + 1 < hi {
                    let mid = (lo + hi) / 2;
                    if (self.cost)(&line[..line.floor_char_boundary(mid)]) <= self.budget {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                end = line.floor_char_boundary(lo);
            }
            self.push(&line[..end]);
            line = &line[end..];
        }
    }

    fn table(&mut self, table: &str) {
        let Some((i, _)) = table.match_indices('\n').nth(1) else {
            return self.literal(table);
        };
        let (header, data) = table.split_at(i + 1);
        let h = (self.cost)(header);
        // A row wider than a whole card cannot be rendered as a valid table.
        // Preserve the source verbatim in fenced blocks, including every cell.
        if data.is_empty()
            || h >= self.budget
            || data
                .split_inclusive('\n')
                .any(|row| h + (self.cost)(row) > self.budget)
        {
            return self.literal(table);
        }
        // Keep an introductory title on the same card as the first row.
        let mut needs_header = true;
        for row in data.split_inclusive('\n') {
            let extra = if needs_header { h } else { 0 };
            if self.used + extra + (self.cost)(row) > self.budget {
                self.flush();
                needs_header = true;
            }
            if needs_header {
                self.push(header);
                self.tables += 1;
                needs_header = false;
            }
            self.push(row);
        }
    }

    fn code(&mut self, block: &str) {
        let Some((first, body)) = block.split_once('\n') else {
            return self.literal(block);
        };
        let marker = first.trim_start();
        let Some(ch @ ('`' | '~')) = marker.chars().next() else {
            return self.literal(block);
        };
        let width = marker.chars().take_while(|c| *c == ch).count();
        if width < 3 {
            return self.literal(block);
        }
        let fence = &marker[..width];
        let trimmed = body.trim_end_matches(['\n', '\r']);
        let last = trimmed.rsplit('\n').next().unwrap_or_default();
        let body = if last.trim().starts_with(fence) && last.trim().trim_matches(ch).is_empty() {
            &body[..trimmed.len() - last.len()]
        } else {
            body
        };
        self.wrapped(&format!("{first}\n"), body, fence);
    }

    fn literal(&mut self, text: &str) {
        self.flush();
        self.wrapped("```text\n", text, "```");
    }

    fn wrapped(&mut self, opening: &str, body: &str, closing: &str) {
        let overhead = (self.cost)(opening) + (self.cost)(closing) + (self.cost)("\n");
        if overhead + 16 > self.budget || body.is_empty() {
            self.plain(opening);
            self.plain(body);
            self.plain(closing);
            self.flush();
            return;
        }
        let from = self.parts.len();
        self.budget -= overhead;
        for line in body.split_inclusive('\n') {
            self.line(line);
        }
        self.flush();
        self.budget += overhead;
        for part in &mut self.parts[from..] {
            part.insert_str(0, opening);
            if !part.ends_with('\n') {
                part.push('\n');
            }
            part.push_str(closing);
        }
    }
}
