//! ClickUp comment fragments → Markdown (port of `convertClickUpTextItemsToToolCallResult`).

use serde_json::Value;

/// Converts comment fragments to Markdown. `member_name` resolves the name of a
/// mention stored without one (from the cached workspace members).
pub fn from_quill(items: &[Value], member_name: &dyn Fn(&str) -> Option<String>) -> String {
    let mut r = Reader::default();
    for (i, item) in items.iter().enumerate() {
        r.item(items, i, item, member_name);
    }
    r.close_code_fence();
    let line = std::mem::take(&mut r.line);
    r.block.push_str(&line);
    r.flush_block();
    r.blocks.join("\n\n")
}

/// Markdown for an image reference; brackets in the alt text and URLs with
/// spaces or parentheses are made safe.
pub fn markdown_image(alt: &str, url: &str) -> String {
    let safe_alt: String = alt.chars().map(|c| if matches!(c, '[' | ']' | '\r' | '\n') { ' ' } else { c }).collect();
    let safe_url = if url.chars().any(|c| c.is_whitespace() || c == '(' || c == ')') {
        format!("<{url}>")
    } else {
        url.to_string()
    };
    format!("![{}]({safe_url})", safe_alt.trim())
}

/// Markdown for a person mention: `[@Name](#user_mention#<id>)`.
pub fn user_mention_markdown(user_id: &str, name: &str) -> String {
    let bare = name.strip_prefix('@').unwrap_or(name).trim();
    let bare = if bare.is_empty() { user_id } else { bare };
    let mut label = String::new();
    for c in format!("@{bare}").chars() {
        if matches!(c, '\\' | '[' | ']') {
            label.push('\\');
        }
        label.push(c);
    }
    format!("[{label}](#user_mention#{user_id})")
}

fn is_true(v: Option<&Value>) -> bool {
    v == Some(&Value::Bool(true))
}

/// JavaScript truthiness of a JSON value (`undefined` being `None`).
fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// The user id of a mention fragment when it is usable (safe integer or digits).
fn mentioned_user_id(item: &Value) -> Option<String> {
    let id = item.pointer("/user/id").filter(|v| !v.is_null()).or_else(|| item.pointer("/user_mention/id"))?;
    match id {
        Value::Number(n) => n.as_u64().filter(|v| *v < (1 << 53)).map(|v| v.to_string()),
        Value::String(s) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => Some(s.clone()),
        _ => None,
    }
}

#[derive(Default)]
struct Reader {
    blocks: Vec<String>,
    block: String,
    line: String,
    bold: bool,
    italic: bool,
    strike: bool,
    in_code: bool,
    fence_lang: String,
}

impl Reader {
    fn close_code_fence(&mut self) {
        if self.in_code {
            self.block.push_str("```\n");
            self.in_code = false;
            self.fence_lang.clear();
        }
    }

    fn flush_block(&mut self) {
        let trimmed = self.block.trim();
        if !trimmed.is_empty() {
            self.blocks.push(trimmed.to_string());
        }
        self.block.clear();
    }

    fn end_line(&mut self) {
        let line = std::mem::take(&mut self.line);
        self.block.push_str(&line);
        self.block.push('\n');
    }

    fn item(&mut self, items: &[Value], i: usize, item: &Value, member_name: &dyn Fn(&str) -> Option<String>) {
        let kind = item.get("type").and_then(Value::as_str);
        let text = item.get("text").and_then(Value::as_str);
        let attributes = item.get("attributes").filter(|a| truthy(Some(a)));
        let image_url = item.pointer("/image/url").and_then(Value::as_str).filter(|u| !u.is_empty());

        if let (Some("image"), Some(url)) = (kind, image_url) {
            self.image(item, url, text);
        } else if let (Some("tag" | "user_mention"), Some(user_id)) = (kind, mentioned_user_id(item)) {
            let name = match item.get("text").filter(|v| !v.is_null()) {
                Some(v) => v.as_str().map(str::to_string),
                None => item.pointer("/user/username").and_then(Value::as_str).map(str::to_string),
            };
            let name = name.or_else(|| member_name(&user_id)).unwrap_or_default();
            self.line.push_str(&user_mention_markdown(&user_id, &name));
        } else if let Some(text) = text {
            if text == "\n"
                && let Some(attrs) = attributes
            {
                self.block_line(attrs);
                return;
            }
            self.inline_text(items, i, text, item.get("attributes"));
        } else if let (Some("task_mention"), Some(task_id)) =
            (kind, item.pointer("/task_mention/task_id").filter(|v| truthy(Some(v))))
        {
            let id = task_id.as_str().map(str::to_string).unwrap_or_else(|| task_id.to_string());
            self.line.push_str(&format!("https://app.clickup.com/t/{id}"));
        } else {
            self.block.push_str(&serde_json::to_string(item).unwrap_or_default());
        }
    }

    fn image(&mut self, item: &Value, url: &str, text: Option<&str>) {
        self.close_code_fence();
        let name = ["/image/name", "/image/title"]
            .iter()
            .filter_map(|p| item.pointer(p).and_then(Value::as_str))
            .find(|s| !s.is_empty())
            .unwrap_or("image");
        let alt = text.unwrap_or(name);
        if url.starts_with("data:") {
            self.block.push_str(&format!("\nImage: {name} - [inline image data]"));
            self.flush_block();
            if !is_parsable_data_uri(url) {
                self.blocks.push(format!("[Image \"{alt}\" omitted: unsupported inline data URI]"));
            }
            return;
        }
        self.block.push_str(&format!("\n{}", markdown_image(alt, url)));
        // The MCP splits its output around images that have a thumbnail.
        let from_attachment = item
            .pointer("/attributes/data-attachment")
            .and_then(Value::as_str)
            .and_then(|s| serde_json::from_str::<Value>(s).ok());
        let has_thumbnail = ["thumbnail_large", "thumbnail_medium", "thumbnail_small"].iter().any(|k| {
            truthy(from_attachment.as_ref().and_then(|a| a.get(*k)))
                || truthy(item.get("image").and_then(|i| i.get(*k)))
        });
        if has_thumbnail {
            self.flush_block();
        }
    }

    /// A `\n` fragment carrying block attributes (code block, header, quote, list).
    fn block_line(&mut self, attrs: &Value) {
        if let Some(raw) = attrs.get("code-block").filter(|v| truthy(Some(v))) {
            let lang = match raw {
                Value::String(s) => s.clone(),
                other => other.get("code-block").and_then(Value::as_str).unwrap_or("").to_string(),
            };
            let fence_lang = if lang == "plain" { String::new() } else { lang };
            if self.in_code && fence_lang != self.fence_lang {
                self.close_code_fence();
            }
            if !self.in_code {
                self.block.push_str(&format!("```{fence_lang}\n"));
                self.in_code = true;
                self.fence_lang = fence_lang;
            }
            self.end_line();
            return;
        }
        self.close_code_fence();
        if let Some(level) = attrs.get("header").filter(|v| truthy(Some(v))) {
            let level = level.as_u64().unwrap_or(1) as usize;
            self.line = format!("{} {}", "#".repeat(level), self.line);
        } else if truthy(attrs.get("blockquote")) {
            self.line = format!("> {}", self.line);
        } else if truthy(attrs.get("list")) {
            let indent = attrs.get("indent").and_then(Value::as_u64).unwrap_or(0) as usize;
            let pad = "  ".repeat(indent);
            let marker = match attrs.pointer("/list/list").and_then(Value::as_str) {
                Some("bullet") => Some("- "),
                Some("ordered") => Some("1. "),
                Some("checked") => Some("- [x] "),
                Some("unchecked") => Some("- [ ] "),
                _ => None,
            };
            if let Some(marker) = marker {
                self.line = format!("{pad}{marker}{}", self.line);
            }
        }
        self.end_line();
    }

    fn inline_text(&mut self, items: &[Value], i: usize, text: &str, attrs: Option<&Value>) {
        let attr = |k: &str| attrs.and_then(|a| a.get(k));
        let (has_bold, has_italic, has_strike) =
            (is_true(attr("bold")), is_true(attr("italic")), is_true(attr("strike")));
        let link = attr("link").filter(|v| truthy(Some(v)));

        // The formatting of the next fragment that is not a block line terminator.
        let (mut next_bold, mut next_italic, mut next_strike) = (false, false, false);
        for next in &items[i + 1..] {
            let next_attrs = next.get("attributes").filter(|a| truthy(Some(a)));
            if next.get("text").and_then(Value::as_str) != Some("\n") || next_attrs.is_none() {
                let a = |k: &str| is_true(next.get("attributes").and_then(|x| x.get(k)));
                (next_bold, next_italic, next_strike) = (a("bold"), a("italic"), a("strike"));
                break;
            }
        }

        let mut prefix = String::new();
        if has_bold && !self.bold {
            prefix.push_str("**");
        }
        if has_italic && !self.italic {
            prefix.push('*');
        }
        if has_strike && !self.strike {
            prefix.push_str("~~");
        }
        let mut suffix = String::new();
        if has_strike && !next_strike {
            suffix.push_str("~~");
        }
        if has_italic && !next_italic {
            suffix.push('*');
        }
        if has_bold && !next_bold {
            suffix.push_str("**");
        }
        let mut closing = String::new();
        if self.strike && !has_strike {
            closing.push_str("~~");
        }
        if self.bold && !has_bold {
            closing.push_str("**");
        }
        if self.italic && !has_italic {
            closing.push('*');
        }
        let mut formatted = format!("{closing}{prefix}{text}{suffix}");
        self.bold = has_bold && next_bold;
        self.italic = has_italic && next_italic;
        self.strike = has_strike && next_strike;

        if let Some(link) = link {
            let url = link.as_str().map(str::to_string).unwrap_or_else(|| link.to_string());
            formatted = format!("[{formatted}]({url})");
        }
        if truthy(attr("code")) {
            formatted = format!("`{formatted}`");
        }
        if text == "\n" {
            self.close_code_fence();
            self.end_line();
        } else {
            self.line.push_str(&formatted);
        }
    }
}

/// Whether the MCP could decode a data URI: `data:<mime>;base64,<payload>`.
fn is_parsable_data_uri(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("data:") else { return false };
    let Some((mime, payload)) = rest.split_once(";base64,") else { return false };
    !mime.is_empty() && !mime.contains(';') && payload.chars().any(|c| !c.is_whitespace())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn nameless_mention_uses_member_lookup() {
        let items = vec![json!({"type": "user_mention", "user_mention": {"id": "42"}})];
        let lookup = |id: &str| (id == "42").then(|| "Jean".to_string());
        assert_eq!(from_quill(&items, &lookup), "[@Jean](#user_mention#42)");
    }

    #[test]
    fn nameless_mention_without_member_uses_id() {
        let items = vec![json!({"type": "user_mention", "user_mention": {"id": "42"}})];
        assert_eq!(from_quill(&items, &|_| None), "[@42](#user_mention#42)");
    }

    #[test]
    fn image_renders_markdown() {
        let items = vec![
            json!({"text": "See", "attributes": {}}),
            json!({"type": "image", "text": "x", "image": {"url": "https://e.com/a b.png", "name": "a b.png"}}),
        ];
        assert_eq!(from_quill(&items, &|_| None), "\n![x](<https://e.com/a b.png>)See".trim_start());
    }

    #[test]
    fn data_uri_images_are_not_inlined() {
        let ok = vec![json!({"type": "image", "image": {"url": "data:image/png;base64,AAAA", "name": "p.png"}})];
        assert_eq!(from_quill(&ok, &|_| None), "Image: p.png - [inline image data]");
        let bad = vec![json!({"type": "image", "text": "x", "image": {"url": "data:image/png,AAAA", "name": "p.png"}})];
        assert_eq!(
            from_quill(&bad, &|_| None),
            "Image: p.png - [inline image data]\n\n[Image \"x\" omitted: unsupported inline data URI]"
        );
    }

    #[test]
    fn image_alt_falls_back_to_name() {
        let items = vec![json!({"type": "image", "image": {"url": "https://e.com/a.png", "name": "a[1].png"}})];
        assert_eq!(from_quill(&items, &|_| None), "![a 1 .png](https://e.com/a.png)");
    }
}
