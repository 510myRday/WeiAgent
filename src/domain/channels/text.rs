//! Render public Markdown replies for a plain-text mobile chat surface.
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

#[derive(Default)]
struct Table {
    headings: Vec<String>,
    row: Vec<String>,
    cell: String,
    is_head: bool,
    rows: usize,
}

#[derive(Default)]
struct Renderer {
    output: String,
    lists: Vec<Option<u64>>,
    links: Vec<(String, usize)>,
    table: Option<Table>,
    quotes: usize,
}

impl Renderer {
    fn target(&mut self) -> &mut String {
        match &mut self.table {
            Some(table) => &mut table.cell,
            None => &mut self.output,
        }
    }

    fn break_lines(&mut self, count: usize) {
        let output = self.target();
        if !output.is_empty() {
            let existing = output.chars().rev().take_while(|c| *c == '\n').count();
            for _ in existing..count {
                output.push('\n');
            }
        }
    }

    fn table_row(&mut self) {
        let table = self.table.as_mut().unwrap();
        let row = std::mem::take(&mut table.row);
        if table.is_head {
            table.headings = row;
        } else {
            table.rows += 1;
            for (index, value) in row.iter().enumerate() {
                self.output.push_str(if index == 0 { "• " } else { "  " });
                if let Some(heading) = table.headings.get(index).filter(|s| !s.is_empty()) {
                    self.output.push_str(heading);
                    self.output.push('：');
                }
                self.output.push_str(value);
                self.output.push('\n');
            }
            self.output.push('\n');
        }
    }

    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => {
                    if self.lists.is_empty() {
                        self.break_lines(2);
                    }
                    if self.quotes > 0 {
                        self.target().push_str("▎ ");
                    }
                }
                Tag::Heading { .. } => {
                    self.break_lines(2);
                    self.target().push('【');
                }
                Tag::Strong => self.target().push('「'),
                Tag::Strikethrough => self.target().push_str("〔已划去："),
                Tag::BlockQuote(_) => {
                    self.break_lines(2);
                    self.quotes += 1;
                }
                Tag::CodeBlock(kind) => {
                    self.break_lines(2);
                    self.target().push_str("【代码");
                    if let CodeBlockKind::Fenced(language) = kind
                        && !language.is_empty()
                    {
                        self.target().push_str(" · ");
                        self.target().push_str(&language);
                    }
                    self.target().push_str("】\n");
                }
                Tag::List(start) => {
                    self.break_lines(if self.lists.is_empty() { 2 } else { 1 });
                    self.lists.push(start);
                }
                Tag::Item => {
                    self.break_lines(1);
                    let indent = "  ".repeat(self.lists.len().saturating_sub(1));
                    let marker = match self.lists.last_mut() {
                        Some(Some(number)) => {
                            let marker = format!("{number}. ");
                            *number = number.saturating_add(1);
                            marker
                        }
                        _ => "• ".into(),
                    };
                    self.target().push_str(&indent);
                    self.target().push_str(&marker);
                }
                Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                    let start = self.target().len();
                    self.links.push((dest_url.into_string(), start));
                }
                Tag::Table(_) => {
                    self.break_lines(2);
                    self.table = Some(Table::default());
                }
                Tag::TableHead => self.table.as_mut().unwrap().is_head = true,
                Tag::TableCell => self.table.as_mut().unwrap().cell.clear(),
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph => self.break_lines(if self.lists.is_empty() { 2 } else { 1 }),
                TagEnd::Heading(_) => {
                    self.target().push('】');
                    self.break_lines(2);
                }
                TagEnd::Strong => self.target().push('」'),
                TagEnd::Strikethrough => self.target().push('〕'),
                TagEnd::CodeBlock => self.break_lines(2),
                TagEnd::BlockQuote(_) => {
                    self.quotes = self.quotes.saturating_sub(1);
                    self.break_lines(2);
                }
                TagEnd::List(_) => {
                    self.lists.pop();
                    self.break_lines(if self.lists.is_empty() { 2 } else { 1 });
                }
                TagEnd::Link | TagEnd::Image => {
                    if let Some((url, start)) = self.links.pop() {
                        let target = self.target();
                        if target[start..] != url {
                            target.push_str(&format!("（{url}）"));
                        }
                    }
                }
                TagEnd::TableCell => {
                    let table = self.table.as_mut().unwrap();
                    table.row.push(std::mem::take(&mut table.cell));
                }
                TagEnd::TableHead => {
                    self.table_row();
                    self.table.as_mut().unwrap().is_head = false;
                }
                TagEnd::TableRow => self.table_row(),
                TagEnd::Table => {
                    // Keep a header-only table readable, too.
                    if let Some(table) = self.table.take()
                        && table.rows == 0
                    {
                        self.output.push_str(&table.headings.join(" · "));
                    }
                    self.break_lines(2);
                }
                _ => {}
            },
            Event::Text(text)
            | Event::Code(text)
            | Event::Html(text)
            | Event::InlineHtml(text)
            | Event::InlineMath(text)
            | Event::DisplayMath(text) => self.target().push_str(&text),
            Event::SoftBreak | Event::HardBreak => self.target().push('\n'),
            Event::Rule => {
                self.break_lines(2);
                self.target().push_str("────────");
                self.break_lines(2);
            }
            Event::TaskListMarker(checked) => {
                self.target().push_str(if checked { "☑ " } else { "☐ " })
            }
            Event::FootnoteReference(label) => self.target().push_str(&format!("[{label}]")),
        }
    }
}

pub(crate) fn markdown(text: &str) -> String {
    let mut renderer = Renderer::default();
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH;
    for event in Parser::new_ext(text, options) {
        renderer.event(event);
    }
    renderer.output.trim().to_owned()
}

pub(crate) fn reply(title: &str, agent: &str, content: &str) -> String {
    format!("💬 {title}\n🤖 {agent}\n\n{}", markdown(content))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_headings_emphasis_nested_lists_and_tasks() {
        let output = markdown(
            "## 下一步\n\n先做 **重点**。\n\n3. 检查\n   - 子任务\n4. 发布\n\n- [x] 完成\n- [ ] 待办",
        );
        assert!(output.starts_with("【下一步】\n\n先做 「重点」。\n\n"));
        assert!(output.contains("3. 检查\n  • 子任务\n4. 发布"));
        assert!(output.contains("• ☑ 完成\n• ☐ 待办"));
    }

    #[test]
    fn preserves_links_code_and_literal_markdown_characters() {
        let code = "if x < 3 {\n    println!(\"**raw** _value_ `code`\");\n}\n";
        let output = markdown(&format!(
            "[文档](https://example.com/a?q=1&v=2)\n\n<https://example.com>\n\n```rust\n{code}```\n\n使用 `snake_case`，计算 2 * 3。"
        ));
        assert!(output.contains("文档（https://example.com/a?q=1&v=2）"));
        assert!(!output.contains("https://example.com（https://example.com）"));
        assert!(output.contains(&format!("【代码 · rust】\n{code}")));
        assert!(output.contains("使用 snake_case，计算 2 * 3。"));
    }

    #[test]
    fn stacks_table_fields_for_phone_reading_without_losing_values() {
        assert_eq!(
            markdown("| 项目 | 状态 |\n| --- | --- |\n| 搜索 | **可用** |\n| 日程 | 待配置 |"),
            "• 项目：搜索\n  状态：「可用」\n\n• 项目：日程\n  状态：待配置"
        );
    }

    #[test]
    fn preserves_quote_and_deleted_text_meaning_and_header_only_tables() {
        assert_eq!(
            markdown("> 提示\n\n~~旧方案~~\n\n| 名称 | 状态 |\n| --- | --- |"),
            "▎ 提示\n\n〔已划去：旧方案〕\n\n名称 · 状态"
        );
    }

    #[test]
    fn keeps_plain_text_paragraphs_and_separates_reply_identity() {
        assert_eq!(
            reply("测试", "助手", "第一段。\n\n第二段。"),
            "💬 测试\n🤖 助手\n\n第一段。\n\n第二段。"
        );
    }
}
