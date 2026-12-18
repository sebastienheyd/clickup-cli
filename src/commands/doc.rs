//! `clickup-cli doc view`, `clickup-cli doc create` and `clickup-cli doc edit`.

use super::{Ctx, to_json};
use crate::error::{CliError, Result};
use crate::members::id_string;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct DocEdit {
    pub old_str: String,
    pub new_str: String,
}

const PAGE_NOT_CHANGED: &str = "The page was NOT changed.";

/// Applies the edits in order, each on the result of the previous ones. Every
/// `old_str` must occur exactly once (overlaps counted) when it is applied.
pub fn apply_edits(content: &str, edits: &[DocEdit]) -> Result<String> {
    let mut current = content.to_string();
    for (i, edit) in edits.iter().enumerate() {
        let label = format!("edit {}", i + 1);
        if edit.old_str.is_empty() {
            return Err(CliError::Usage(format!("{label}: old_str is empty")));
        }
        match count_occurrences(&current, &edit.old_str) {
            0 => return Err(CliError::Usage(format!("{label}: old_str not found"))),
            1 => current = current.replacen(&edit.old_str, &edit.new_str, 1),
            n => {
                return Err(CliError::Usage(format!(
                    "{label}: old_str found {n} times, add surrounding text to make it unique"
                )));
            }
        }
    }
    Ok(current)
}

/// Counts overlapping occurrences too: "aa" occurs twice in "aaa".
fn count_occurrences(text: &str, search: &str) -> usize {
    let mut count = 0;
    let mut from = 0;
    while let Some(i) = text[from..].find(search) {
        count += 1;
        let at = from + i;
        // Restart one character further, on a character boundary.
        from = at + text[at..].chars().next().map_or(1, char::len_utf8);
    }
    count
}

/// The first raw HTML tag of the Markdown text, outside code.
pub fn find_raw_html(content: &str) -> Option<String> {
    // Verified live: ClickUp's Markdown import escapes raw HTML one level
    // deeper at each write, so a page holding some is damaged by every edit.
    let fences = regex::Regex::new(r"(?s)```.*?```|~~~.*?~~~").expect("valid regex");
    let inline = regex::Regex::new(r"`[^`\n]*`").expect("valid regex");
    // A tag name followed by whitespace, `/` or `>`: autolinks and comparisons do not match.
    let tag = regex::Regex::new(r"</?[A-Za-z][A-Za-z0-9-]*(?:\s[^<>]*)?/?>").expect("valid regex");
    let without_fences = fences.replace_all(content, "");
    let without_code = inline.replace_all(&without_fences, "");
    tag.find(&without_code).map(|m| m.as_str().to_string())
}

/// Lines of `expected` missing from `actual`, and lines of `actual` not in `expected` (as multisets).
pub fn compare_lines(expected: &str, actual: &str) -> (Vec<String>, Vec<String>) {
    let mut remaining: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for line in actual.split('\n') {
        *remaining.entry(line).or_default() += 1;
    }
    let mut missing = Vec::new();
    for line in expected.split('\n') {
        match remaining.get_mut(line) {
            Some(n) if *n > 0 => *n -= 1,
            _ => missing.push(line.to_string()),
        }
    }
    let mut unexpected = Vec::new();
    for line in actual.split('\n') {
        if let Some(n) = remaining.get_mut(line).filter(|n| **n > 0) {
            *n -= 1;
            unexpected.push(line.to_string());
        }
    }
    (missing, unexpected)
}

fn sample(lines: &[String]) -> String {
    let mut shown: Vec<String> = lines.iter().take(5).map(|l| format!("    {}", Value::String(l.clone()))).collect();
    if lines.len() > 5 {
        shown.push(format!("    ... and {} more", lines.len() - 5));
    }
    shown.join("\n")
}

/// What ClickUp's Markdown import changed beyond the requested edits.
fn verification_warnings(expected: &str, actual: &str, edits: &[DocEdit]) -> Vec<String> {
    let mut warnings = Vec::new();
    for (i, edit) in edits.iter().enumerate() {
        // A new_str rewritten by a later edit is absent from `expected` too: not ClickUp's doing.
        if !edit.new_str.is_empty() && expected.contains(&edit.new_str) && !actual.contains(&edit.new_str) {
            warnings.push(format!(
                "edit {}: new_str not found verbatim after the write - ClickUp's Markdown import rewrote it \
                 (e.g. *italic* is stored as _italic_). Check the page.",
                i + 1
            ));
        }
    }
    let (missing, unexpected) = compare_lines(expected, actual);
    if !missing.is_empty() || !unexpected.is_empty() {
        let mut parts = vec![
            "ClickUp's Markdown import changed the page beyond the requested edits. This typically happens on the \
             first API write of a page edited in the UI; later edits of the same page are stable. Check the page."
                .to_string(),
        ];
        if !missing.is_empty() {
            parts.push(format!("  {} line(s) expected but missing:\n{}", missing.len(), sample(&missing)));
        }
        if !unexpected.is_empty() {
            parts.push(format!("  {} line(s) not expected:\n{}", unexpected.len(), sample(&unexpected)));
        }
        warnings.push(parts.join("\n"));
    }
    warnings
}

fn page_path(doc: &str, page: &str) -> String {
    format!("v3/workspaces/:team/docs/{doc}/pages/{page}")
}

fn fetch_page(ctx: &Ctx, doc: &str, page: &str) -> Result<Value> {
    ctx.api.get(&page_path(doc, page), &[("content_format", "text/md".into())])
}

fn page_tree(pages: &[Value], depth: usize, out: &mut String) {
    for p in pages {
        out.push_str(&format!(
            "{}{} (page_id: {})\n",
            "  ".repeat(depth + 1),
            p.get("name").and_then(Value::as_str).unwrap_or(""),
            id_string(p.get("id"))
        ));
        if let Some(children) = p.get("pages").and_then(Value::as_array) {
            page_tree(children, depth + 1, out);
        }
    }
}

/// A doc id, or the doc id of a `.../v/dc/<doc_id>[/<page_id>]` URL.
pub fn parse_doc_id(s: &str) -> String {
    let s = s.trim();
    match s.split_once("/v/dc/") {
        Some((_, rest)) => rest.split(['/', '?', '#']).next().unwrap_or("").to_string(),
        None => s.to_string(),
    }
}

pub fn doc_url(team: &str, doc: &str, page: Option<&str>) -> String {
    match page {
        Some(p) => format!("https://app.clickup.com/{team}/v/dc/{doc}/{p}"),
        None => format!("https://app.clickup.com/{team}/v/dc/{doc}"),
    }
}

pub fn view(ctx: &Ctx, doc: &str, page: Option<&str>) -> Result<String> {
    let team = ctx.api.team_id().to_string();
    if let Some(page) = page {
        let data = fetch_page(ctx, doc, page)?;
        if ctx.json() {
            return Ok(to_json(&data));
        }
        let content = data.get("content").and_then(Value::as_str).unwrap_or("");
        return Ok(format!(
            "page: {} (page_id: {page})\ndate_updated: {}\nurl: {}\n\n{}\n",
            data.get("name").and_then(Value::as_str).unwrap_or(""),
            id_string(data.get("date_updated")),
            doc_url(&team, doc, Some(page)),
            if content.trim().is_empty() { "(empty page)" } else { content.trim_end() }
        ));
    }
    let mut meta = ctx.api.get(&format!("v3/workspaces/:team/docs/{doc}"), &[])?;
    let listing = ctx.api.get(&format!("v3/workspaces/:team/docs/{doc}/pageListing"), &[])?;
    let pages = match &listing {
        Value::Array(a) => a.clone(),
        other => other.get("pages").and_then(Value::as_array).cloned().unwrap_or_default(),
    };
    if ctx.json() {
        meta["pages"] = Value::Array(pages);
        return Ok(to_json(&meta));
    }
    let parent_type = match id_string(meta.pointer("/parent/type")).as_str() {
        "4" => "space",
        "5" => "folder",
        "6" => "list",
        "7" => "everything",
        "12" => "workspace",
        _ => "parent",
    };
    let mut out = format!(
        "name: {}\ndoc_id: {doc}\nparent: {parent_type} {}\nurl: {}\n\n",
        meta.get("name").and_then(Value::as_str).unwrap_or(""),
        id_string(meta.pointer("/parent/id")),
        doc_url(&team, doc, None)
    );
    if pages.is_empty() {
        out.push_str("pages: none yet (add one with clickup-cli doc create --doc <doc_id>)\n");
    } else {
        out.push_str("pages:\n");
        page_tree(&pages, 0, &mut out);
    }
    Ok(out)
}

#[derive(Debug, Default, Clone)]
pub struct CreateArgs {
    pub space: Option<String>,
    pub list: Option<String>,
    pub doc: Option<String>,
    pub parent_page: Option<String>,
    pub name: String,
    pub body: Option<String>,
}

pub fn create(ctx: &Ctx, args: &CreateArgs) -> Result<String> {
    let locations = [&args.space, &args.list, &args.doc].iter().filter(|l| l.is_some()).count();
    if locations != 1 {
        return Err(CliError::Usage("give exactly one of --space, --list (new doc) or --doc (new page)".into()));
    }
    if args.parent_page.is_some() && args.doc.is_none() {
        return Err(CliError::Usage("--parent-page needs --doc".into()));
    }
    let team = ctx.api.team_id().to_string();
    let content = args.body.clone().unwrap_or_default();
    let mut page_body = json!({ "name": args.name, "content": content, "content_format": "text/md" });

    let (doc_id, created_doc) = match &args.doc {
        Some(d) => (d.clone(), None),
        None => {
            let (parent, kind) = match (&args.space, &args.list) {
                (Some(s), _) => (s.clone(), 4),
                (None, Some(l)) => (crate::ids::parse_list_id(l)?, 6),
                (None, None) => unreachable!("checked above"),
            };
            let body = json!({ "name": args.name, "create_page": false, "parent": { "id": parent, "type": kind } });
            // No retry: a timed-out creation may still have happened.
            let doc = ctx.api.post("v3/workspaces/:team/docs", &body).map_err(|e| {
                let text = e.to_string();
                let lower = text.to_lowercase();
                if lower.contains("deadline exceeded")
                    || lower.contains("timed out")
                    || lower.contains("request to clickup failed")
                {
                    CliError::Other(format!(
                        "{text} — the document may have been created; check with clickup-cli space view before retrying"
                    ))
                } else {
                    e
                }
            })?;
            (id_string(doc.get("id")), Some(doc))
        }
    };
    if let Some(parent) = &args.parent_page {
        page_body["parent_page_id"] = json!(parent);
    }
    let page =
        ctx.api.post(&format!("v3/workspaces/:team/docs/{doc_id}/pages"), &page_body).map_err(
            |e| match &created_doc {
                Some(_) => CliError::Other(format!("document {doc_id} created, but not its first page: {e}")),
                None => e,
            },
        )?;
    let page = page.get("page").cloned().unwrap_or(page);
    let page_id = id_string(page.get("id"));
    if ctx.json() {
        return Ok(to_json(&json!({ "doc": created_doc, "page": page, "doc_id": doc_id, "page_id": page_id })));
    }
    Ok(match created_doc {
        Some(_) => format!(
            "Created doc {doc_id} — {}\nfirst page: {page_id} — {}\n",
            doc_url(&team, &doc_id, None),
            doc_url(&team, &doc_id, Some(&page_id))
        ),
        None => format!("Created page {page_id} — {}\n", doc_url(&team, &doc_id, Some(&page_id))),
    })
}

/// Returns (stdout, stderr).
pub fn edit(
    ctx: &Ctx,
    doc: &str,
    page: &str,
    edits: &[DocEdit],
    expected_date_updated: Option<&str>,
    dry_run: bool,
) -> Result<(String, String)> {
    if edits.is_empty() {
        return Err(CliError::Usage("the edits file holds no edit".into()));
    }
    let team = ctx.api.team_id().to_string();
    let current = fetch_page(ctx, doc, page)?;
    let content = current.get("content").and_then(Value::as_str).unwrap_or("");
    let label = format!("page \"{}\" (page_id: {page})", current.get("name").and_then(Value::as_str).unwrap_or(""));
    let date_updated = id_string(current.get("date_updated"));
    if let Some(expected) = expected_date_updated
        && expected.trim() != date_updated
    {
        return Err(CliError::Conflict(format!(
            "{label} changed since {expected} (date_updated is now {date_updated}): read it again with clickup-cli doc view and redo the edits. {PAGE_NOT_CHANGED}"
        )));
    }
    if let Some(html) = find_raw_html(content) {
        let shown: String = html.chars().take(80).collect();
        return Err(CliError::Usage(format!(
            "{label} contains raw HTML ({shown}), which ClickUp escapes one level deeper at each write: \
             edit it in the ClickUp UI. {PAGE_NOT_CHANGED}"
        )));
    }
    let edited = apply_edits(content, edits).map_err(|e| CliError::Usage(format!("{e}. {PAGE_NOT_CHANGED}")))?;
    let count = if edits.len() == 1 { "1 edit".to_string() } else { format!("{} edits", edits.len()) };
    let url = doc_url(&team, doc, Some(page));
    if dry_run {
        return Ok((
            format!(
                "Dry run: {count} would be applied to {label}, every old_str matches exactly once. Nothing was written.\n{url}\n"
            ),
            String::new(),
        ));
    }
    ctx.api.put(
        &page_path(doc, page),
        &json!({ "content": edited, "content_edit_mode": "replace", "content_format": "text/md" }),
    )?;
    // The write succeeded: a failing read-back must not look like a failed edit.
    match fetch_page(ctx, doc, page) {
        Ok(written) => {
            let stored = written.get("content").and_then(Value::as_str).unwrap_or("");
            let warnings: String =
                verification_warnings(&edited, stored, edits).iter().map(|w| format!("warning: {w}\n")).collect();
            if ctx.json() {
                return Ok((to_json(&written), warnings));
            }
            Ok((
                format!(
                    "{count} applied to {label}\ndate_updated: {}\n{url}\n",
                    id_string(written.get("date_updated"))
                ),
                warnings,
            ))
        }
        Err(e) => Ok((
            format!("{count} applied to {label}\n{url}\n"),
            format!("warning: the write succeeded but could not be verified ({e}); do NOT repeat the edits\n"),
        )),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WriteMode {
    Replace,
    Append,
    Prepend,
}

/// Renames a page and/or writes its whole content; returns (stdout, stderr).
/// Replacing prints the previous content on stderr.
pub fn write(
    ctx: &Ctx,
    doc: &str,
    page: &str,
    name: Option<&str>,
    content: Option<&str>,
    mode: WriteMode,
) -> Result<(String, String)> {
    if name.is_none() && content.is_none() {
        return Err(CliError::Usage("nothing to write: give --name and/or --body/--body-file".into()));
    }
    let mut stderr = String::new();
    let mut body = serde_json::Map::new();
    if let Some(n) = name {
        body.insert("name".into(), json!(n));
    }
    if let Some(c) = content {
        if mode == WriteMode::Replace {
            let current = fetch_page(ctx, doc, page)?;
            let previous = current.get("content").and_then(Value::as_str).unwrap_or("");
            stderr = format!(
                "Previous content:\n{}\n",
                if previous.trim().is_empty() { "(empty)" } else { previous.trim_end() }
            );
        }
        let edit_mode = match mode {
            WriteMode::Replace => "replace",
            WriteMode::Append => "append",
            WriteMode::Prepend => "prepend",
        };
        body.insert("content".into(), json!(c));
        body.insert("content_edit_mode".into(), json!(edit_mode));
        body.insert("content_format".into(), json!("text/md"));
    }
    let resp = ctx.api.put(&page_path(doc, page), &Value::Object(body))?;
    if ctx.json() {
        return Ok((to_json(&resp), stderr));
    }
    let what = match (content, mode) {
        (None, _) => "renamed",
        (Some(_), WriteMode::Replace) => "written (replace)",
        (Some(_), WriteMode::Append) => "written (append)",
        (Some(_), WriteMode::Prepend) => "written (prepend)",
    };
    Ok((format!("Page {page} {what} — {}\n", doc_url(ctx.api.team_id(), doc, Some(page))), stderr))
}

/// Deletes a doc you created, after `confirm` accepted it; prints its name and page tree.
pub fn delete(ctx: &Ctx, doc: &str, confirm: &dyn Fn(&str) -> Result<()>) -> Result<String> {
    // A doc is a view of type "doc" in API v2, which gives its creator.
    let view = ctx.api.get(&format!("view/{doc}"), &[])?.get("view").cloned().unwrap_or(Value::Null);
    let kind = view.get("type").and_then(Value::as_str).unwrap_or("");
    let name = view.get("name").and_then(Value::as_str).unwrap_or("").to_string();
    if kind != "doc" {
        return Err(CliError::Usage(format!(
            "{doc} is not a doc but a view of type \"{kind}\" (\"{name}\"): nothing was deleted"
        )));
    }
    let me = crate::members::current_user(&ctx.api, &ctx.cache, ctx.refresh)?;
    let creator = id_string(view.get("creator"));
    if creator != me.id.to_string() {
        return Err(CliError::Usage(format!(
            "\"{name}\" (doc_id: {doc}) was created by user {creator}: only docs you created can be deleted; nothing was deleted"
        )));
    }
    let listing = ctx.api.get(&format!("v3/workspaces/:team/docs/{doc}/pageListing"), &[])?;
    let pages = match &listing {
        Value::Array(a) => a.clone(),
        other => other.get("pages").and_then(Value::as_array).cloned().unwrap_or_default(),
    };
    confirm(&format!("Delete doc \"{name}\" (doc_id: {doc}) and its {} top-level page(s)?", pages.len()))?;
    ctx.api.delete(&format!("view/{doc}"))?;
    if ctx.json() {
        return Ok(to_json(&json!({ "deleted": view, "pages": pages })));
    }
    let mut out = format!(
        "Deleted doc \"{name}\" (doc_id: {doc}): ClickUp flags it as deleted, it can be restored from the Trash.\npages:\n"
    );
    if pages.is_empty() {
        out.push_str("  (none)\n");
    }
    page_tree(&pages, 0, &mut out);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{Method, testing::FakeTransport};
    use crate::commands::testing::ctx;
    use crate::output::OutputFormat;

    fn e(old: &str, new: &str) -> DocEdit {
        DocEdit { old_str: old.into(), new_str: new.into() }
    }

    fn msg(r: Result<String>) -> String {
        r.unwrap_err().to_string()
    }

    #[test]
    fn doc_id_from_url() {
        assert_eq!(parse_doc_id("2abc-123"), "2abc-123");
        assert_eq!(parse_doc_id("https://app.clickup.com/9999999/v/dc/2abc-123/2abc-456?x=1"), "2abc-123");
        assert_eq!(parse_doc_id("https://app.clickup.com/9999999/v/dc/2abc-123"), "2abc-123");
    }

    #[test]
    fn apply_edits_in_order() {
        assert_eq!(apply_edits("a b c", &[e("a", "x"), e("x b", "y")]).unwrap(), "y c");
        assert_eq!(apply_edits("a b", &[e("b", "")]).unwrap(), "a ");
    }

    #[test]
    fn edit_not_found() {
        assert!(msg(apply_edits("abc", &[e("a", "b"), e("z", "y")])).contains("edit 2: old_str not found"));
        assert!(msg(apply_edits("abc", &[e("", "y")])).contains("edit 1: old_str is empty"));
    }

    #[test]
    fn edit_ambiguous_counts() {
        assert!(
            msg(apply_edits("aaa", &[e("aa", "b")]))
                .contains("edit 1: old_str found 2 times, add surrounding text to make it unique")
        );
    }

    #[test]
    fn new_str_is_literal() {
        assert_eq!(apply_edits("price", &[e("price", "$1 $& \\1")]).unwrap(), "$1 $& \\1");
    }

    #[test]
    fn raw_html_detected_outside_code() {
        assert_eq!(find_raw_html("text <div class=\"x\">hi</div>").as_deref(), Some("<div class=\"x\">"));
        assert_eq!(find_raw_html("a `<b>` c"), None);
        assert_eq!(find_raw_html("```\n<div>\n```\nok"), None);
        assert_eq!(find_raw_html("~~~\n<br/>\n~~~"), None);
        assert_eq!(find_raw_html("see <https://example.com> and a < b > c"), None);
        assert_eq!(find_raw_html("line<br/>break").as_deref(), Some("<br/>"));
    }

    #[test]
    fn compare_lines_multisets() {
        let (missing, unexpected) = compare_lines("a\nb\nb\nc", "b\na\nd");
        assert_eq!(missing, vec!["b", "c"]);
        assert_eq!(unexpected, vec!["d"]);
    }

    const PAGE: &str = r#"{"id":"p1","name":"Intro","content":"Hello world\n","date_updated":1765000000000}"#;

    #[test]
    fn stale_page_is_refused() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/v3/workspaces/9999999/docs/d1/pages/p1", 200, PAGE);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let err = edit(&ctx, "d1", "p1", &[e("world", "there")], Some("1764000000000"), false).unwrap_err();
        assert_eq!(err.exit_code(), 6, "{err}");
        assert!(err.to_string().contains("changed since 1764000000000"), "{err}");
        assert!(fake.bodies(Method::Put).is_empty());
    }

    #[test]
    fn edit_writes_and_verifies() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/docs/d1/pages/p1", 200, PAGE);
        fake.on(Method::Put, "/v3/workspaces/9999999/docs/d1/pages/p1", 200, "{}");
        fake.on(
            Method::Get,
            "/docs/d1/pages/p1",
            200,
            r#"{"id":"p1","name":"Intro","content":"Hello there\n","date_updated":1765000009999}"#,
        );
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let (out, err) = edit(&ctx, "d1", "p1", &[e("world", "there")], Some("1765000000000"), false).unwrap();
        assert_eq!(
            fake.bodies(Method::Put)[0],
            json!({"content": "Hello there\n", "content_edit_mode": "replace", "content_format": "text/md"})
        );
        assert_eq!(
            out,
            "1 edit applied to page \"Intro\" (page_id: p1)\ndate_updated: 1765000009999\nhttps://app.clickup.com/9999999/v/dc/d1/p1\n"
        );
        assert_eq!(err, "");
        assert!(fake.requests()[0].url.contains("content_format=text%2Fmd"));
    }

    #[test]
    fn edit_json_prints_the_written_page() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/docs/d1/pages/p1", 200, PAGE);
        fake.on(Method::Put, "/docs/d1/pages/p1", 200, "{}");
        fake.on(Method::Get, "/docs/d1/pages/p1", 200, r#"{"id":"p1","content":"Hello there\n","date_updated":7}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Json);
        let (out, _) = edit(&ctx, "d1", "p1", &[e("world", "there")], None, false).unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["date_updated"], 7);
    }

    #[test]
    fn rewritten_lines_are_warned() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/docs/d1/pages/p1", 200, PAGE);
        fake.on(Method::Put, "/docs/d1/pages/p1", 200, "{}");
        fake.on(Method::Get, "/docs/d1/pages/p1", 200, r#"{"content":"Hello _there_\n","date_updated":2}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let (_, err) = edit(&ctx, "d1", "p1", &[e("world", "*there*")], None, false).unwrap();
        assert!(err.contains("edit 1: new_str not found verbatim after the write"), "{err}");
        assert!(err.contains("1 line(s) expected but missing"), "{err}");
    }

    #[test]
    fn raw_html_page_is_refused() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/docs/d1/pages/p1", 200, r#"{"name":"P","content":"a <span>b</span>","date_updated":1}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let err = edit(&ctx, "d1", "p1", &[e("a", "b")], None, false).unwrap_err();
        assert!(err.to_string().contains("raw HTML (<span>)"), "{err}");
    }

    #[test]
    fn dry_run_writes_nothing() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/docs/d1/pages/p1", 200, PAGE);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let (out, _) = edit(&ctx, "d1", "p1", &[e("world", "x")], None, true).unwrap();
        assert!(out.starts_with("Dry run: 1 edit would be applied"), "{out}");
        assert_eq!(fake.requests().len(), 1);
    }

    #[test]
    fn create_in_space_uses_type_4() {
        let fake = FakeTransport::new();
        fake.on(Method::Post, "/v3/workspaces/9999999/docs", 200, r#"{"id":"d9"}"#);
        fake.on(Method::Post, "/v3/workspaces/9999999/docs/d9/pages", 200, r#"{"id":"p9"}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let args = CreateArgs {
            space: Some("90120000009".into()),
            name: "Notes".into(),
            body: Some("# Hi".into()),
            ..Default::default()
        };
        let out = create(&ctx, &args).unwrap();
        let bodies = fake.bodies(Method::Post);
        assert_eq!(
            bodies[0],
            json!({"name": "Notes", "create_page": false, "parent": {"id": "90120000009", "type": 4}})
        );
        assert_eq!(bodies[1], json!({"name": "Notes", "content": "# Hi", "content_format": "text/md"}));
        assert_eq!(
            out,
            "Created doc d9 — https://app.clickup.com/9999999/v/dc/d9\nfirst page: p9 — https://app.clickup.com/9999999/v/dc/d9/p9\n"
        );
    }

    #[test]
    fn create_list_doc_and_subpage() {
        let fake = FakeTransport::new();
        fake.on(Method::Post, "/docs", 200, r#"{"id":"d9"}"#);
        fake.on(Method::Post, "/docs/d9/pages", 200, r#"{"page":{"id":"p9"}}"#);
        fake.on(Method::Post, "/docs/d1/pages", 200, r#"{"id":"p2"}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        create(&ctx, &CreateArgs { list: Some("901200000001".into()), name: "N".into(), ..Default::default() })
            .unwrap();
        let out = create(
            &ctx,
            &CreateArgs {
                doc: Some("d1".into()),
                parent_page: Some("p1".into()),
                name: "Sub".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let bodies = fake.bodies(Method::Post);
        assert_eq!(bodies[0]["parent"]["type"], 6);
        assert_eq!(
            bodies[2],
            json!({"name": "Sub", "content": "", "content_format": "text/md", "parent_page_id": "p1"})
        );
        assert_eq!(out, "Created page p2 — https://app.clickup.com/9999999/v/dc/d1/p2\n");
    }

    #[test]
    fn create_needs_exactly_one_location() {
        let (ctx, _d) = ctx(&FakeTransport::new(), OutputFormat::Text);
        let none = CreateArgs { name: "N".into(), ..Default::default() };
        assert!(matches!(create(&ctx, &none), Err(CliError::Usage(_))));
        let two = CreateArgs { space: Some("1".into()), doc: Some("d".into()), name: "N".into(), ..Default::default() };
        assert!(matches!(create(&ctx, &two), Err(CliError::Usage(_))));
        let orphan = CreateArgs {
            space: Some("1".into()),
            parent_page: Some("p".into()),
            name: "N".into(),
            ..Default::default()
        };
        assert!(matches!(create(&ctx, &orphan), Err(CliError::Usage(_))));
    }

    #[test]
    fn deadline_exceeded_is_not_retried() {
        let fake = FakeTransport::new();
        fake.on(Method::Post, "/docs", 500, r#"{"err":"context deadline exceeded","ECODE":"DOC_001"}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let args = CreateArgs { space: Some("1".into()), name: "N".into(), ..Default::default() };
        let err = create(&ctx, &args).unwrap_err().to_string();
        assert!(
            err.contains("the document may have been created; check with clickup-cli space view before retrying"),
            "{err}"
        );
        assert_eq!(fake.requests().len(), 1);
    }

    #[test]
    fn view_lists_page_tree() {
        let fake = FakeTransport::new();
        fake.on(
            Method::Get,
            "/v3/workspaces/9999999/docs/d1/pageListing",
            200,
            r#"[{"id":"p1","name":"Intro","pages":[{"id":"p2","name":"Details"}]},{"id":"p3","name":"FAQ"}]"#,
        );
        fake.on(
            Method::Get,
            "/v3/workspaces/9999999/docs/d1",
            200,
            r#"{"id":"d1","name":"Handbook","parent":{"id":"90120000009","type":4}}"#,
        );
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = view(&ctx, "d1", None).unwrap();
        assert_eq!(
            out,
            "name: Handbook\ndoc_id: d1\nparent: space 90120000009\nurl: https://app.clickup.com/9999999/v/dc/d1\n\npages:\n  \
             Intro (page_id: p1)\n    Details (page_id: p2)\n  FAQ (page_id: p3)\n"
        );
    }

    #[test]
    fn view_page_shows_content_and_date() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/docs/d1/pages/p1", 200, PAGE);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = view(&ctx, "d1", Some("p1")).unwrap();
        assert_eq!(
            out,
            "page: Intro (page_id: p1)\ndate_updated: 1765000000000\nurl: https://app.clickup.com/9999999/v/dc/d1/p1\n\nHello world\n"
        );
    }

    #[test]
    fn write_replace_echoes_previous() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/docs/d1/pages/p1", 200, PAGE);
        fake.on(Method::Put, "/v3/workspaces/9999999/docs/d1/pages/p1", 200, "{}");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let (out, err) = write(&ctx, "d1", "p1", None, Some("# New"), WriteMode::Replace).unwrap();
        assert_eq!(
            fake.bodies(Method::Put)[0],
            json!({"content": "# New", "content_edit_mode": "replace", "content_format": "text/md"})
        );
        assert_eq!(err, "Previous content:\nHello world\n");
        assert_eq!(out, "Page p1 written (replace) — https://app.clickup.com/9999999/v/dc/d1/p1\n");
    }

    #[test]
    fn write_append_and_rename_skip_the_read() {
        let fake = FakeTransport::new();
        fake.on(Method::Put, "/docs/d1/pages/p1", 200, "{}");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let (_, err) = write(&ctx, "d1", "p1", Some("Renamed"), Some("more"), WriteMode::Prepend).unwrap();
        assert_eq!(err, "");
        assert_eq!(
            fake.bodies(Method::Put)[0],
            json!({"name": "Renamed", "content": "more", "content_edit_mode": "prepend", "content_format": "text/md"})
        );
        assert_eq!(fake.requests().len(), 1);
    }

    #[test]
    fn write_needs_something() {
        let (ctx, _d) = ctx(&FakeTransport::new(), OutputFormat::Text);
        assert!(matches!(write(&ctx, "d1", "p1", None, None, WriteMode::Replace), Err(CliError::Usage(_))));
    }

    fn view_json(creator: u64, kind: &str) -> String {
        json!({"view": {"id": "d1", "name": "Notes", "type": kind, "creator": creator, "parent": {"id": "9", "type": 4}}})
            .to_string()
    }

    #[test]
    fn delete_own_doc_with_its_tree() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/v2/view/d1", 200, &view_json(42, "doc"));
        fake.on(Method::Get, "/v2/user", 200, r#"{"user":{"id":42,"username":"Me"}}"#);
        fake.on(Method::Get, "/docs/d1/pageListing", 200, r#"[{"id":"p1","name":"Intro"}]"#);
        fake.on(Method::Delete, "/v2/view/d1", 200, "{}");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = delete(&ctx, "d1", &|what| {
            assert!(what.contains("\"Notes\""), "{what}");
            Ok(())
        })
        .unwrap();
        assert!(out.starts_with("Deleted doc \"Notes\" (doc_id: d1)"), "{out}");
        assert!(out.contains("Intro (page_id: p1)"), "{out}");
    }

    #[test]
    fn delete_refuses_other_creators_and_views() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/v2/view/d1", 200, &view_json(7, "doc"));
        fake.on(Method::Get, "/v2/user", 200, r#"{"user":{"id":42,"username":"Me"}}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        assert!(delete(&ctx, "d1", &|_| Ok(())).unwrap_err().to_string().contains("created by user 7"));

        let fake = FakeTransport::new();
        fake.on(Method::Get, "/v2/view/d1", 200, &view_json(42, "list"));
        let (ctx, _d) = crate::commands::testing::ctx(&fake, OutputFormat::Text);
        assert!(delete(&ctx, "d1", &|_| Ok(())).unwrap_err().to_string().contains("not a doc"));
        assert!(fake.requests().iter().all(|r| r.method != Method::Delete));
    }
}
