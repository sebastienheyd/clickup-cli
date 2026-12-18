//! A small Markdown tree shaped like remark's mdast, built from pulldown-cmark.

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Heading {
        depth: u8,
        children: Vec<Inline>,
    },
    Paragraph(Vec<Inline>),
    Blockquote(Vec<Block>),
    List {
        ordered: bool,
        items: Vec<ListItem>,
    },
    Code {
        lang: Option<String>,
        value: String,
    },
    ThematicBreak,
    /// Rows of cells, the header row first.
    Table(Vec<Vec<Vec<Inline>>>),
    Html(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ListItem {
    pub checked: Option<bool>,
    pub children: Vec<Block>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Inline {
    Text(String),
    Strong(Vec<Inline>),
    Emphasis(Vec<Inline>),
    Delete(Vec<Inline>),
    InlineCode(String),
    Link { url: String, children: Vec<Inline> },
    Image { url: String, alt: String },
    Break,
    Html(String),
}

/// Parses Markdown (CommonMark + GFM tables, strikethrough, task lists and
/// literal autolinks) into a tree that matches what remark produces.
pub fn parse(markdown: &str) -> Vec<Block> {
    use pulldown_cmark::{Options, Parser};
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut builder = Builder { stack: vec![Frame::Root(Vec::new())] };
    for event in Parser::new_ext(markdown, options) {
        builder.event(event);
    }
    let mut blocks = match builder.stack.pop() {
        Some(Frame::Root(blocks)) => blocks,
        _ => Vec::new(),
    };
    for block in &mut blocks {
        autolink_block(block);
    }
    blocks
}

enum Frame {
    Root(Vec<Block>),
    Paragraph(Vec<Inline>),
    Heading(u8, Vec<Inline>),
    Blockquote(Vec<Block>),
    List(bool, Vec<ListItem>),
    /// A list item: its blocks, and the inline content of a tight item not yet
    /// wrapped in a paragraph.
    Item(Option<bool>, Vec<Block>, Vec<Inline>),
    Code(Option<String>, String),
    Html(String),
    Table(Vec<Vec<Vec<Inline>>>),
    Row(Vec<Vec<Inline>>),
    Cell(Vec<Inline>),
    Strong(Vec<Inline>),
    Emphasis(Vec<Inline>),
    Delete(Vec<Inline>),
    Link(String, Vec<Inline>),
    Image(String, String),
    /// Constructs remark does not know (footnotes, metadata): content dropped.
    Ignored,
}

struct Builder {
    stack: Vec<Frame>,
}

impl Builder {
    fn event(&mut self, event: pulldown_cmark::Event) {
        use pulldown_cmark::{CodeBlockKind, Event, LinkType, Tag};
        match event {
            Event::Start(tag) => {
                // Inside an image description, nested markup only contributes its text.
                if matches!(self.stack.last(), Some(Frame::Image(..))) {
                    self.stack.push(Frame::Image(String::new(), String::new()));
                    return;
                }
                let frame = match tag {
                    Tag::Paragraph => Frame::Paragraph(Vec::new()),
                    Tag::Heading { level, .. } => Frame::Heading(level as u8, Vec::new()),
                    Tag::BlockQuote(_) => Frame::Blockquote(Vec::new()),
                    Tag::CodeBlock(kind) => {
                        let lang = match kind {
                            CodeBlockKind::Fenced(info) => info.split_whitespace().next().map(str::to_string),
                            CodeBlockKind::Indented => None,
                        };
                        Frame::Code(lang, String::new())
                    }
                    Tag::HtmlBlock => Frame::Html(String::new()),
                    Tag::List(start) => Frame::List(start.is_some(), Vec::new()),
                    Tag::Item => Frame::Item(None, Vec::new(), Vec::new()),
                    Tag::Table(_) => Frame::Table(Vec::new()),
                    Tag::TableHead | Tag::TableRow => Frame::Row(Vec::new()),
                    Tag::TableCell => Frame::Cell(Vec::new()),
                    Tag::Emphasis => Frame::Emphasis(Vec::new()),
                    Tag::Strong => Frame::Strong(Vec::new()),
                    Tag::Strikethrough => Frame::Delete(Vec::new()),
                    Tag::Link { link_type, dest_url, .. } => {
                        let url = if link_type == LinkType::Email {
                            format!("mailto:{dest_url}")
                        } else {
                            dest_url.to_string()
                        };
                        Frame::Link(url, Vec::new())
                    }
                    Tag::Image { dest_url, .. } => Frame::Image(dest_url.to_string(), String::new()),
                    _ => Frame::Ignored,
                };
                self.stack.push(frame);
            }
            Event::End(_) => {
                let frame = self.stack.pop().expect("balanced events");
                self.close(frame);
            }
            Event::Text(t) => match self.stack.last_mut() {
                Some(Frame::Code(_, value) | Frame::Html(value)) => value.push_str(&t),
                Some(Frame::Image(_, alt)) => alt.push_str(&t),
                _ => self.push_inline(Inline::Text(t.to_string())),
            },
            Event::Code(t) => match self.stack.last_mut() {
                Some(Frame::Image(_, alt)) => alt.push_str(&t),
                _ => self.push_inline(Inline::InlineCode(t.to_string())),
            },
            Event::Html(t) => match self.stack.last_mut() {
                Some(Frame::Html(value)) => value.push_str(&t),
                _ => self.push_block(Block::Html(t.trim_end_matches('\n').to_string())),
            },
            Event::InlineHtml(t) => self.push_inline(Inline::Html(t.to_string())),
            Event::SoftBreak => match self.stack.last_mut() {
                Some(Frame::Image(_, alt)) => alt.push(' '),
                _ => {
                    self.trim_trailing_spaces();
                    self.push_inline(Inline::Text("\n".into()));
                }
            },
            Event::HardBreak => {
                self.trim_trailing_spaces();
                self.push_inline(Inline::Break);
            }
            Event::Rule => self.push_block(Block::ThematicBreak),
            Event::TaskListMarker(checked) => {
                if let Some(Frame::Item(c, _, _)) = self.stack.last_mut() {
                    *c = Some(checked);
                }
            }
            _ => {}
        }
    }

    fn close(&mut self, frame: Frame) {
        match frame {
            Frame::Paragraph(children) => self.push_block(Block::Paragraph(children)),
            Frame::Heading(depth, children) => self.push_block(Block::Heading { depth, children }),
            Frame::Blockquote(children) => self.push_block(Block::Blockquote(children)),
            Frame::List(ordered, items) => self.push_block(Block::List { ordered, items }),
            Frame::Item(checked, mut children, pending) => {
                if !pending.is_empty() {
                    children.push(Block::Paragraph(pending));
                }
                if let Some(Frame::List(_, items)) = self.stack.last_mut() {
                    items.push(ListItem { checked, children });
                }
            }
            Frame::Code(lang, mut value) => {
                if value.ends_with('\n') {
                    value.pop();
                }
                self.push_block(Block::Code { lang, value });
            }
            Frame::Html(value) => self.push_block(Block::Html(value.trim_end_matches('\n').to_string())),
            Frame::Table(rows) => self.push_block(Block::Table(rows)),
            Frame::Row(cells) => {
                if let Some(Frame::Table(rows)) = self.stack.last_mut() {
                    rows.push(cells);
                }
            }
            Frame::Cell(children) => {
                if let Some(Frame::Row(cells)) = self.stack.last_mut() {
                    cells.push(children);
                }
            }
            Frame::Strong(children) => self.push_inline(Inline::Strong(children)),
            Frame::Emphasis(children) => self.push_inline(Inline::Emphasis(children)),
            Frame::Delete(children) => self.push_inline(Inline::Delete(children)),
            Frame::Link(url, children) => self.push_inline(Inline::Link { url, children }),
            Frame::Image(url, alt) => match self.stack.last_mut() {
                // Markup inside an image description only contributes its text.
                Some(Frame::Image(_, outer)) => outer.push_str(&alt),
                _ => self.push_inline(Inline::Image { url, alt }),
            },
            Frame::Root(_) | Frame::Ignored => {}
        }
    }

    fn push_block(&mut self, block: Block) {
        match self.stack.last_mut() {
            Some(Frame::Root(blocks) | Frame::Blockquote(blocks)) => blocks.push(block),
            Some(Frame::Item(_, blocks, pending)) => {
                if !pending.is_empty() {
                    blocks.push(Block::Paragraph(std::mem::take(pending)));
                }
                blocks.push(block);
            }
            _ => {}
        }
    }

    fn inlines(&mut self) -> Option<&mut Vec<Inline>> {
        match self.stack.last_mut()? {
            Frame::Paragraph(v)
            | Frame::Heading(_, v)
            | Frame::Item(_, _, v)
            | Frame::Cell(v)
            | Frame::Strong(v)
            | Frame::Emphasis(v)
            | Frame::Delete(v)
            | Frame::Link(_, v) => Some(v),
            _ => None,
        }
    }

    fn push_inline(&mut self, inline: Inline) {
        let Some(v) = self.inlines() else { return };
        match (v.last_mut(), inline) {
            (Some(Inline::Text(last)), Inline::Text(t)) => last.push_str(&t),
            (_, inline) => v.push(inline),
        }
    }

    /// remark drops the spaces that end a line before a line break.
    fn trim_trailing_spaces(&mut self) {
        if let Some(v) = self.inlines()
            && let Some(Inline::Text(t)) = v.last_mut()
        {
            let len = t.trim_end_matches([' ', '\t']).len();
            t.truncate(len);
            if t.is_empty() {
                v.pop();
            }
        }
    }
}

fn autolink_block(block: &mut Block) {
    match block {
        Block::Heading { children, .. } | Block::Paragraph(children) => autolink_inlines(children),
        Block::Blockquote(blocks) => blocks.iter_mut().for_each(autolink_block),
        Block::List { items, .. } => items.iter_mut().flat_map(|i| i.children.iter_mut()).for_each(autolink_block),
        Block::Table(rows) => rows.iter_mut().flatten().for_each(autolink_inlines),
        Block::Code { .. } | Block::ThematicBreak | Block::Html(_) => {}
    }
}

/// Splits text nodes around GFM literal autolinks (never inside a link).
fn autolink_inlines(inlines: &mut Vec<Inline>) {
    let mut out = Vec::with_capacity(inlines.len());
    for inline in inlines.drain(..) {
        match inline {
            Inline::Text(t) => {
                let chars: Vec<char> = t.chars().collect();
                let mut last = 0;
                for f in super::autolink::find(&chars) {
                    if f.start > last {
                        out.push(Inline::Text(chars[last..f.start].iter().collect()));
                    }
                    let text: String = chars[f.start..f.end].iter().collect();
                    out.push(Inline::Link { url: f.url, children: vec![Inline::Text(text)] });
                    last = f.end;
                }
                if last < chars.len() {
                    out.push(Inline::Text(chars[last..].iter().collect()));
                }
            }
            Inline::Strong(mut c) => {
                autolink_inlines(&mut c);
                out.push(Inline::Strong(c));
            }
            Inline::Emphasis(mut c) => {
                autolink_inlines(&mut c);
                out.push(Inline::Emphasis(c));
            }
            Inline::Delete(mut c) => {
                autolink_inlines(&mut c);
                out.push(Inline::Delete(c));
            }
            other => out.push(other),
        }
    }
    *inlines = out;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Inline {
        Inline::Text(s.to_string())
    }

    #[test]
    fn soft_break_merges_text() {
        assert_eq!(parse("a\nb"), vec![Block::Paragraph(vec![text("a\nb")])]);
    }

    #[test]
    fn trailing_spaces_before_soft_break_are_dropped() {
        assert_eq!(parse("a \nb"), vec![Block::Paragraph(vec![text("a\nb")])]);
    }

    #[test]
    fn tight_list_items_get_paragraph() {
        let blocks = parse("- one\n- two\n  - nested");
        let Block::List { ordered, items } = &blocks[0] else { panic!("{blocks:?}") };
        assert!(!ordered);
        assert_eq!(items[0].children, vec![Block::Paragraph(vec![text("one")])]);
        assert_eq!(items[1].children[0], Block::Paragraph(vec![text("two")]));
        assert!(matches!(items[1].children[1], Block::List { .. }));
    }

    #[test]
    fn task_list_marker_sets_checked() {
        let blocks = parse("- [ ] a\n- [x] b\n- c");
        let Block::List { items, .. } = &blocks[0] else { panic!() };
        let checked: Vec<_> = items.iter().map(|i| i.checked).collect();
        assert_eq!(checked, vec![Some(false), Some(true), None]);
    }

    #[test]
    fn bare_url_becomes_link() {
        assert_eq!(
            parse("voir https://app.clickup.com/t/86abc1234."),
            vec![Block::Paragraph(vec![
                text("voir "),
                Inline::Link {
                    url: "https://app.clickup.com/t/86abc1234".into(),
                    children: vec![text("https://app.clickup.com/t/86abc1234")]
                },
                text("."),
            ])]
        );
    }

    #[test]
    fn escape_merges_text() {
        assert_eq!(parse("a\\*b"), vec![Block::Paragraph(vec![text("a*b")])]);
    }

    #[test]
    fn code_block_drops_final_newline() {
        assert_eq!(
            parse("```rust title\nfn x() {}\n```"),
            vec![Block::Code { lang: Some("rust".into()), value: "fn x() {}".into() }]
        );
    }

    #[test]
    fn table_rows_include_header() {
        let blocks = parse("| a | b |\n|---|---|\n| 1 | 2 |");
        let Block::Table(rows) = &blocks[0] else { panic!() };
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1][1], vec![text("2")]);
    }

    #[test]
    fn image_alt_is_plain_text() {
        assert_eq!(
            parse("![a *b*](https://x.y/i.png)"),
            vec![Block::Paragraph(vec![Inline::Image { url: "https://x.y/i.png".into(), alt: "a b".into() }])]
        );
    }
}
