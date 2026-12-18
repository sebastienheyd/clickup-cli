//! Markdown → ClickUp comment fragments (port of `convertMarkdownToClickUpBlocks`).

use super::mdast::{Block, Inline};
use serde_json::{Map, Value, json};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum RichTextError {
    /// An image whose source is not an attachment of the task.
    #[error("image {0} is not an attachment of this task: add it with `clickup-cli task attach`, then use its URL")]
    UnsupportedImage(String),
}

/// Converts Markdown to comment fragments. `attachments` maps an image URL to
/// the attachment object of the task it belongs to.
pub fn to_quill(markdown: &str, attachments: &HashMap<String, Value>) -> Result<Vec<Value>, RichTextError> {
    let blocks = super::mdast::parse(markdown);
    let mut out = Vec::new();
    let mut w = Writer { out: &mut out, attachments };
    w.blocks(&blocks, 0)?;
    Ok(out)
}

/// Matches a plain ClickUp task URL, with or without the team segment.
const TASK_URL_PATTERN: &str = r"^https?://app\.clickup\.com/t/(?:\d+/)?([a-z0-9]{6,16})/?$";
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// The task id of a ClickUp task URL (custom ids and deep links excluded).
pub fn parse_task_url(url: &str) -> Option<String> {
    use std::sync::OnceLock;
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(TASK_URL_PATTERN).expect("valid regex"));
    re.captures(url).map(|c| c[1].to_string())
}

/// The user id of a `#user_mention#<id>` link destination.
pub fn parse_user_mention_url(url: &str) -> Option<u64> {
    let digits = url.strip_prefix("#user_mention#")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u64>().ok().filter(|id| *id <= MAX_SAFE_INTEGER)
}

/// The image fragment ClickUp needs to render an existing attachment inline.
/// An attachment URL without its query: ClickUp signs the URLs it returns with an
/// `authz_token` that changes at each read and expires.
pub fn attachment_key(url: &str) -> &str {
    url.split(['?', '#']).next().unwrap_or(url)
}

pub fn build_image_fragment(attachment: &Value, caption: &str) -> Value {
    let name = attachment.get("name").and_then(Value::as_str).filter(|n| !n.is_empty());
    let label = if !caption.is_empty() { caption } else { name.unwrap_or("image") };
    let mut image = Map::new();
    for key in [
        "id",
        "name",
        "title",
        "extension",
        "url",
        "thumbnail_small",
        "thumbnail_medium",
        "thumbnail_large",
        "width",
        "height",
    ] {
        if key == "title" {
            image.insert(key.into(), json!(label));
        } else if let Some(url) = attachment
            .get(key)
            .and_then(Value::as_str)
            .filter(|_| key.starts_with("url") || key.starts_with("thumbnail"))
        {
            // The stored image keeps a URL that does not expire.
            image.insert(key.into(), json!(attachment_key(url)));
        } else if let Some(v) = attachment.get(key) {
            image.insert(key.into(), v.clone());
        }
    }
    let mut fragment = Map::new();
    fragment.insert("type".into(), json!("image"));
    fragment.insert("text".into(), json!(label));
    fragment.insert("image".into(), Value::Object(image));
    if !caption.is_empty() {
        fragment.insert("attributes".into(), json!({ "alt": caption }));
    }
    Value::Object(fragment)
}

fn newline(attributes: Value) -> Value {
    json!({ "text": "\n", "attributes": attributes })
}

fn text_fragment(text: &str, attributes: &Map<String, Value>) -> Value {
    json!({ "text": text, "attributes": Value::Object(attributes.clone()) })
}

fn is_flow(b: &Block) -> bool {
    matches!(b, Block::Paragraph(_) | Block::List { .. })
}

fn is_code(b: &Block) -> bool {
    matches!(b, Block::Code { .. } | Block::Table(_))
}

/// ClickUp has no paragraph margins: adjacent flow blocks, and adjacent code
/// blocks (Quill would fuse them), need an empty line in between.
fn needs_blank_line_between(prev: &Block, next: &Block) -> bool {
    (is_flow(prev) && is_flow(next)) || (is_code(prev) && is_code(next))
}

struct Writer<'a> {
    out: &'a mut Vec<Value>,
    attachments: &'a HashMap<String, Value>,
}

impl Writer<'_> {
    fn blocks(&mut self, nodes: &[Block], depth: u64) -> Result<(), RichTextError> {
        let empty = Map::new();
        for (i, node) in nodes.iter().enumerate() {
            if i > 0 && needs_blank_line_between(&nodes[i - 1], node) {
                self.out.push(newline(json!({})));
            }
            match node {
                Block::Heading { depth: level, children } => {
                    self.phrasing(children, &empty)?;
                    self.out.push(newline(json!({ "header": level })));
                }
                Block::Paragraph(children) => {
                    self.phrasing(children, &empty)?;
                    if i < nodes.len() - 1 {
                        self.out.push(newline(json!({})));
                    }
                }
                Block::Blockquote(children) => {
                    // ClickUp quotes hold paragraphs only: other content is dropped.
                    for child in children {
                        if let Block::Paragraph(inlines) = child {
                            self.phrasing(inlines, &empty)?;
                            self.out.push(newline(json!({ "blockquote": {} })));
                        }
                    }
                }
                Block::List { ordered, items } => {
                    let list_type = if *ordered { "ordered" } else { "bullet" };
                    for item in items {
                        let item_type = match item.checked {
                            Some(true) => "checked",
                            Some(false) => "unchecked",
                            None => list_type,
                        };
                        for child in &item.children {
                            match child {
                                Block::Paragraph(inlines) => {
                                    self.phrasing(inlines, &empty)?;
                                    let mut attrs = json!({ "list": { "list": item_type } });
                                    if depth > 0 {
                                        attrs["indent"] = json!(depth);
                                    }
                                    self.out.push(newline(attrs));
                                }
                                Block::List { .. } => self.blocks(std::slice::from_ref(child), depth + 1)?,
                                // Code, quotes, tables… are written as their own blocks
                                // rather than dropped (clickup-mcp drops them).
                                _ => self.blocks(std::slice::from_ref(child), depth)?,
                            }
                        }
                    }
                }
                Block::Code { lang, value } => {
                    if !value.is_empty() {
                        self.code_lines(value, lang.as_deref().unwrap_or("plain"));
                    }
                }
                Block::ThematicBreak => self.out.push(newline(json!({}))),
                Block::Table(rows) => {
                    let text = table_as_aligned_pipes(rows);
                    if !text.is_empty() {
                        self.code_lines(&text, "plain");
                    }
                }
                Block::Html(value) => self.out.push(text_fragment(value, &empty)),
            }
        }
        Ok(())
    }

    /// Block attributes apply per line: every code line needs its own `\n`.
    fn code_lines(&mut self, code: &str, lang: &str) {
        for line in code.split('\n') {
            if !line.is_empty() {
                self.out.push(json!({ "text": line, "attributes": {} }));
            }
            self.out.push(newline(json!({ "code-block": { "code-block": lang } })));
        }
    }

    fn phrasing(&mut self, nodes: &[Inline], inherited: &Map<String, Value>) -> Result<(), RichTextError> {
        for node in nodes {
            let mut attrs = inherited.clone();
            match node {
                Inline::Image { url, alt } => match self.attachments.get(attachment_key(url)) {
                    Some(attachment) => self.out.push(build_image_fragment(attachment, alt)),
                    None => return Err(RichTextError::UnsupportedImage(url.clone())),
                },
                Inline::Text(t) | Inline::Html(t) => {
                    if !t.is_empty() {
                        self.out.push(text_fragment(t, &attrs));
                    }
                }
                Inline::Strong(children) => {
                    attrs.insert("bold".into(), json!(true));
                    self.phrasing(children, &attrs)?;
                }
                Inline::Emphasis(children) => {
                    attrs.insert("italic".into(), json!(true));
                    self.phrasing(children, &attrs)?;
                }
                Inline::Delete(children) => {
                    attrs.insert("strike".into(), json!(true));
                    self.phrasing(children, &attrs)?;
                }
                Inline::InlineCode(code) => {
                    if !code.is_empty() {
                        attrs.insert("code".into(), json!(true));
                        self.out.push(text_fragment(code, &attrs));
                    }
                }
                Inline::Link { url, children } => {
                    if let Some(task_id) = parse_task_url(url) {
                        self.out.push(json!({ "type": "task_mention", "task_mention": { "task_id": task_id } }));
                    } else if let Some(user_id) = parse_user_mention_url(url) {
                        let plain = plain_text(children);
                        let name = plain.strip_prefix('@').unwrap_or(&plain).trim();
                        let name = if name.is_empty() { user_id.to_string() } else { name.to_string() };
                        self.out.push(json!({ "type": "tag", "text": format!("@{name}"), "user": { "id": user_id } }));
                    } else {
                        attrs.insert("link".into(), json!(url));
                        self.phrasing(children, &attrs)?;
                    }
                }
                Inline::Break => self.out.push(newline(json!({}))),
            }
        }
        Ok(())
    }
}

/// The plain text of inline nodes, formatting dropped.
fn plain_text(nodes: &[Inline]) -> String {
    nodes
        .iter()
        .map(|n| match n {
            Inline::Text(t) | Inline::InlineCode(t) | Inline::Html(t) => t.clone(),
            Inline::Strong(c) | Inline::Emphasis(c) | Inline::Delete(c) | Inline::Link { children: c, .. } => {
                plain_text(c)
            }
            Inline::Image { .. } | Inline::Break => String::new(),
        })
        .collect()
}

/// Inline nodes back to compact Markdown, for table cells rendered in a code block.
fn phrasing_to_markdown(nodes: &[Inline]) -> String {
    let mut out = String::new();
    for n in nodes {
        match n {
            Inline::Text(t) | Inline::Html(t) => out.push_str(t),
            Inline::Strong(c) => out.push_str(&format!("**{}**", phrasing_to_markdown(c))),
            Inline::Emphasis(c) => out.push_str(&format!("*{}*", phrasing_to_markdown(c))),
            Inline::Delete(c) => out.push_str(&format!("~~{}~~", phrasing_to_markdown(c))),
            Inline::InlineCode(c) => out.push_str(&format!("`{c}`")),
            Inline::Link { url, children } => out.push_str(&format!("[{}]({url})", phrasing_to_markdown(children))),
            Inline::Image { url, alt } => out.push_str(if alt.is_empty() { url } else { alt }),
            Inline::Break => out.push(' '),
        }
    }
    out
}

/// Widths are counted in UTF-16 units, like JavaScript's `length`.
fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn table_as_aligned_pipes(table: &[Vec<Vec<Inline>>]) -> String {
    let rows: Vec<Vec<String>> = table
        .iter()
        .map(|row| row.iter().map(|cell| phrasing_to_markdown(cell).replace('|', "\\|").trim().to_string()).collect())
        .collect();
    if rows.is_empty() {
        return String::new();
    }
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    let widths: Vec<usize> = (0..cols)
        .map(|c| rows.iter().map(|r| r.get(c).map_or(0, |s| utf16_len(s))).max().unwrap_or(0).max(3))
        .collect();
    let render = |cells: &[String]| {
        let parts: Vec<String> = widths
            .iter()
            .enumerate()
            .map(|(c, w)| {
                let cell = cells.get(c).map_or("", String::as_str);
                format!("{cell}{}", " ".repeat(w.saturating_sub(utf16_len(cell))))
            })
            .collect();
        format!("| {} |", parts.join(" | "))
    };
    let mut lines = vec![render(&rows[0])];
    let rule: Vec<String> = widths.iter().map(|w| "-".repeat(*w)).collect();
    lines.push(format!("| {} |", rule.join(" | ")));
    lines.extend(rows[1..].iter().map(|r| render(r)));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_without_attachment_is_refused() {
        let err = to_quill("![shot](https://example.com/a.png)", &HashMap::new()).unwrap_err();
        assert_eq!(err, RichTextError::UnsupportedImage("https://example.com/a.png".into()));
    }

    #[test]
    fn image_with_attachment_builds_fragment() {
        let url = "https://t9999999.p.clickup-attachments.com/t9999999/abc/shot.png";
        let attachment = json!({"id": "abc", "name": "shot.png", "url": url, "extension": "png", "title": "ignored"});
        let attachments = HashMap::from([(url.to_string(), attachment)]);
        let fragments = to_quill(&format!("![My caption]({url})"), &attachments).unwrap();
        assert_eq!(
            fragments,
            vec![json!({
                "type": "image",
                "text": "My caption",
                "image": {"id": "abc", "name": "shot.png", "title": "My caption", "extension": "png", "url": url},
                "attributes": {"alt": "My caption"}
            })]
        );
    }

    #[test]
    fn image_without_caption_uses_name() {
        let url = "https://example.com/x.png";
        let attachments = HashMap::from([(url.to_string(), json!({"name": "x.png", "url": url}))]);
        let fragments = to_quill(&format!("![]({url})"), &attachments).unwrap();
        assert_eq!(fragments[0]["text"], "x.png");
        assert!(fragments[0].get("attributes").is_none());
    }

    #[test]
    fn code_inside_a_list_item_is_kept() {
        let out = to_quill("- Install:\n\n  ```sh\n  npm install\n  ```\n- Done\n", &HashMap::new()).unwrap();
        let text: String = out.iter().filter_map(|f| f.get("text").and_then(Value::as_str)).collect();
        assert!(text.contains("npm install"), "{out:?}");
        assert!(out.iter().any(|f| f.pointer("/attributes/code-block").is_some()), "{out:?}");
    }
}
