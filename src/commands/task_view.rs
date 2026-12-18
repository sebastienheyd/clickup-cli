//! `clickup-cli task view`.

use super::{Ctx, to_json};
use crate::dates::{format_duration, format_timestamp};
use crate::error::{CliError, Result};
use crate::ids::{parse_task_ref, task_url};
use crate::members::{Member, id_string, team_members};
use crate::richtext::from_quill::from_quill;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::path::{Path, PathBuf};

pub const COMMENTS_PER_PAGE: usize = 25;
pub const MAX_COMMENT_PAGES: usize = 10;
pub const MAX_REPLY_THREADS: usize = 30;

#[derive(Debug, Default, Clone)]
pub struct ViewArgs {
    pub task: String,
    /// Only the N most recent comments.
    pub comments: Option<usize>,
    pub no_comments: bool,
    pub replies: bool,
    pub history: bool,
    pub download_images: Option<PathBuf>,
}

pub fn view(ctx: &Ctx, args: &ViewArgs) -> Result<String> {
    let task_ref = parse_task_ref(&args.task)?;
    let (path, mut query) = task_ref.path_and_query(ctx.api.team_id());
    query.push(("include_markdown_description", "true".into()));
    query.push(("include_subtasks", "true".into()));
    let mut task = ctx.api.get(&path, &query)?;
    let id = str_of(&task, "id").ok_or_else(|| CliError::Other("no id in the task".into()))?;

    // Mentions stored without a name are resolved from the cached members, once.
    let members: RefCell<Option<Vec<Member>>> = RefCell::new(None);
    let member_name = |user_id: &str| -> Option<String> {
        let mut cache = members.borrow_mut();
        let list = cache.get_or_insert_with(|| team_members(&ctx.api, &ctx.cache, ctx.refresh).unwrap_or_default());
        list.iter().find(|m| m.id.to_string() == user_id).map(|m| m.username.clone())
    };

    let wants_comments = !args.no_comments && args.comments != Some(0);
    let (mut comments, truncated) =
        if wants_comments { load_comments(ctx, &id, args.comments)? } else { (Vec::new(), false) };
    for c in &mut comments {
        let md = from_quill(c.get("comment").and_then(Value::as_array).map_or(&[][..], |v| v), &member_name);
        c["markdown"] = json!(md);
    }
    if args.replies {
        let threaded: Vec<usize> = (0..comments.len()).filter(|i| reply_count(&comments[*i]) > 0).collect();
        // Newest threads first, like the comment list.
        for i in threaded.into_iter().rev().take(MAX_REPLY_THREADS) {
            let cid = id_string(comments[i].get("id"));
            let data = ctx.api.get(&format!("comment/{cid}/reply"), &[])?;
            let mut replies: Vec<Value> = data.get("comments").and_then(Value::as_array).cloned().unwrap_or_default();
            replies.sort_by_key(date_ms);
            for r in &mut replies {
                let md = from_quill(r.get("comment").and_then(Value::as_array).map_or(&[][..], |v| v), &member_name);
                r["markdown"] = json!(md);
            }
            comments[i]["replies"] = json!(replies);
        }
    }
    let history = if args.history { load_history(ctx, &id)? } else { Vec::new() };

    if let Some(dir) = &args.download_images {
        let mut downloaded = Vec::new();
        let description = str_of(&task, "markdown_description").unwrap_or_default();
        task["markdown_description"] = json!(download_images(ctx, &description, dir, &mut downloaded)?);
        for c in &mut comments {
            let md = c["markdown"].as_str().unwrap_or("").to_string();
            c["markdown"] = json!(download_images(ctx, &md, dir, &mut downloaded)?);
            if let Some(replies) = c.get_mut("replies").and_then(Value::as_array_mut) {
                for r in replies {
                    let md = r["markdown"].as_str().unwrap_or("").to_string();
                    r["markdown"] = json!(download_images(ctx, &md, dir, &mut downloaded)?);
                }
            }
        }
    }

    if ctx.json() {
        if wants_comments {
            task["comments"] = json!(comments);
            task["comments_truncated"] = json!(truncated);
        }
        if args.history {
            task["status_history"] = json!(
                history
                    .iter()
                    .map(|(ms, status)| json!({"status": status, "since": ms.to_string()}))
                    .collect::<Vec<_>>()
            );
        }
        return Ok(to_json(&task));
    }
    Ok(render_text(&task, wants_comments.then_some(&comments[..]), truncated, &history))
}

fn str_of(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

fn date_ms(v: &Value) -> u64 {
    match v.get("date") {
        Some(Value::String(s)) => s.parse().unwrap_or(0),
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0),
        _ => 0,
    }
}

fn reply_count(c: &Value) -> u64 {
    match c.get("reply_count") {
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0),
        Some(Value::String(s)) => s.parse().unwrap_or(0),
        _ => 0,
    }
}

/// Top-level comments, oldest first, and whether older ones were left out.
/// The API pages 25 comments, newest first, continued with `start` + `start_id`.
pub fn load_comments(ctx: &Ctx, id: &str, limit: Option<usize>) -> Result<(Vec<Value>, bool)> {
    let mut comments: Vec<Value> = Vec::new();
    let mut cursor: Option<(String, String)> = None;
    let mut last_full = false;
    let mut pages = 0;
    while pages < MAX_COMMENT_PAGES {
        let query: Vec<(&str, String)> = match &cursor {
            Some((start, start_id)) => vec![("start", start.clone()), ("start_id", start_id.clone())],
            None => Vec::new(),
        };
        let data = ctx.api.get(&format!("task/{id}/comment"), &query)?;
        pages += 1;
        let page = data.get("comments").and_then(Value::as_array).cloned().unwrap_or_default();
        last_full = page.len() >= COMMENTS_PER_PAGE;
        let Some(oldest) = page.last() else { break };
        cursor = Some((date_ms(oldest).to_string(), id_string(oldest.get("id"))));
        comments.extend(page);
        if limit.is_some_and(|n| comments.len() >= n) || !last_full {
            break;
        }
    }
    let mut truncated = last_full && pages >= MAX_COMMENT_PAGES;
    if let Some(n) = limit {
        if comments.len() > n {
            comments.truncate(n);
        }
        truncated = false;
    }
    comments.reverse();
    Ok((comments, truncated))
}

/// Status changes `(since_ms, status)`, oldest first, without duplicates.
fn load_history(ctx: &Ctx, id: &str) -> Result<Vec<(u64, String)>> {
    let data = ctx.api.get(&format!("task/{id}/time_in_status"), &[])?;
    let mut entries: Vec<&Value> =
        data.get("status_history").and_then(Value::as_array).map(|v| v.iter().collect()).unwrap_or_default();
    if let Some(current) = data.get("current_status") {
        entries.push(current);
    }
    let mut events: Vec<(u64, String)> = Vec::new();
    for e in entries {
        let since = e.pointer("/total_time/since").map(|v| id_string(Some(v))).and_then(|s| s.parse::<u64>().ok());
        if let (Some(since), Some(status)) = (since, e.get("status").and_then(Value::as_str)) {
            let event = (since, status.to_string());
            if !events.contains(&event) {
                events.push(event);
            }
        }
    }
    events.sort();
    Ok(events)
}

/// Downloads the images of a Markdown text into `dir` and points the links at the files.
/// Writes `bytes` to `dir/name`, or `dir/<n>-name` when that file exists:
/// a file already on disk is never overwritten.
fn write_new_file(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    use std::io::Write;
    for n in 0..1000 {
        let path = if n == 0 { dir.join(name) } else { dir.join(format!("{n}-{name}")) };
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                f.write_all(bytes)?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other(format!("too many files named like {name}")))
}

fn download_images(
    ctx: &Ctx,
    markdown: &str,
    dir: &std::path::Path,
    done: &mut Vec<(String, PathBuf)>,
) -> Result<String> {
    use std::sync::OnceLock;
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"!\[([^\]]*)\]\((<[^>]+>|[^)\s]+)\)").expect("valid regex"));
    let mut out = String::new();
    let mut last = 0;
    for caps in re.captures_iter(markdown) {
        let whole = caps.get(0).expect("match");
        let raw = &caps[2];
        let url = raw.strip_prefix('<').and_then(|u| u.strip_suffix('>')).unwrap_or(raw);
        if !url.starts_with("http://") && !url.starts_with("https://") {
            continue;
        }
        let local = match done.iter().find(|(u, _)| u == url) {
            Some((_, p)) => p.clone(),
            None => {
                std::fs::create_dir_all(dir)?;
                let name = url.split(['?', '#']).next().unwrap_or("").rsplit('/').next().unwrap_or("");
                let name = name.replace(['\\', ':'], "_");
                let name = if name.is_empty() || name == "." || name == ".." { "image".to_string() } else { name };
                let bytes = match ctx.api.download(url) {
                    Ok(b) => b,
                    Err(e) => {
                        eprintln!("warning: image not downloaded, link kept: {e}");
                        continue;
                    }
                };
                let path = match write_new_file(dir, &name, &bytes) {
                    Ok(p) => p,
                    Err(e) => {
                        eprintln!("warning: image not saved in {}, link kept: {e}", dir.display());
                        continue;
                    }
                };
                done.push((url.to_string(), path.clone()));
                path
            }
        };
        out.push_str(&markdown[last..whole.start()]);
        out.push_str(&crate::richtext::from_quill::markdown_image(&caps[1], &local.display().to_string()));
        last = whole.end();
    }
    out.push_str(&markdown[last..]);
    Ok(out)
}

fn user_label(u: &Value) -> String {
    format!("{} (user_id: {})", u.get("username").and_then(Value::as_str).unwrap_or("unknown"), id_string(u.get("id")))
}

fn ids_of(list: Option<&Value>, f: impl Fn(&Value) -> Option<String>) -> Vec<String> {
    list.and_then(Value::as_array).map(|v| v.iter().filter_map(f).collect()).unwrap_or_default()
}

/// `2 KB`, `1.4 MB`.
fn format_size(bytes: u64) -> String {
    match bytes {
        b if b < 1024 => format!("{b} B"),
        b if b < 1024 * 1024 => format!("{} KB", (b + 512) / 1024),
        b => format!("{:.1} MB", b as f64 / (1024.0 * 1024.0)),
    }
}

fn sorted_by_orderindex(items: Option<&Value>) -> Vec<Value> {
    let mut v = items.and_then(Value::as_array).cloned().unwrap_or_default();
    v.sort_by_key(|i| i.get("orderindex").and_then(Value::as_f64).map(|f| (f * 1000.0) as i64).unwrap_or(0));
    v
}

fn render_items(items: &[Value], depth: usize, out: &mut String) {
    for item in items {
        let mark = if item.get("resolved") == Some(&Value::Bool(true)) { "x" } else { " " };
        let assignee =
            item.pointer("/assignee/username").and_then(Value::as_str).map(|n| format!(" — {n}")).unwrap_or_default();
        out.push_str(&format!(
            "{}- [{mark}] {} (item_id: {}){assignee}\n",
            "  ".repeat(depth),
            item.get("name").and_then(Value::as_str).unwrap_or(""),
            id_string(item.get("id"))
        ));
        render_items(&sorted_by_orderindex(item.get("children")), depth + 1, out);
    }
}

/// The task's checklists, items checked `[x]`, with their ids for `task checklist`.
fn render_checklists(task: &Value, out: &mut String) {
    let checklists = sorted_by_orderindex(task.get("checklists"));
    if checklists.is_empty() {
        return;
    }
    out.push_str("\n## Checklists\n");
    for c in &checklists {
        let done = c.get("resolved").and_then(Value::as_u64).unwrap_or(0);
        let total = done + c.get("unresolved").and_then(Value::as_u64).unwrap_or(0);
        out.push_str(&format!(
            "\n### {} (checklist_id: {}) — {done}/{total}\n\n",
            c.get("name").and_then(Value::as_str).unwrap_or(""),
            id_string(c.get("id"))
        ));
        render_items(&sorted_by_orderindex(c.get("items")), 0, out);
    }
}

fn render_text(task: &Value, comments: Option<&[Value]>, truncated: bool, history: &[(u64, String)]) -> String {
    let mut out = String::new();
    let mut line = |k: &str, v: String| {
        if !v.is_empty() {
            out.push_str(&format!("{k}: {v}\n"));
        }
    };
    let id = str_of(task, "id").unwrap_or_default();
    line("task_id", id.clone());
    line("custom_id", str_of(task, "custom_id").unwrap_or_default());
    line("url", str_of(task, "url").unwrap_or_else(|| task_url(&id)));
    line("name", str_of(task, "name").unwrap_or_default());
    line("status", task.pointer("/status/status").and_then(Value::as_str).unwrap_or("").to_string());
    if let Some(list) = task.get("list") {
        line(
            "list",
            format!(
                "{} (list_id: {})",
                list.get("name").and_then(Value::as_str).unwrap_or(""),
                id_string(list.get("id"))
            ),
        );
    }
    if let Some(folder) =
        task.get("folder").filter(|f| f.get("hidden") != Some(&Value::Bool(true)) && f.get("name").is_some())
    {
        line(
            "folder",
            format!(
                "{} (folder_id: {})",
                folder.get("name").and_then(Value::as_str).unwrap_or(""),
                id_string(folder.get("id"))
            ),
        );
    }
    line("space_id", id_string(task.pointer("/space/id")));
    line("priority", task.pointer("/priority/priority").and_then(Value::as_str).unwrap_or("").to_string());
    line("assignees", ids_of(task.get("assignees"), |u| Some(user_label(u))).join(", "));
    if let Some(c) = task.get("creator").filter(|c| c.is_object()) {
        line("creator", user_label(c));
    }
    line("tags", ids_of(task.get("tags"), |t| t.get("name").and_then(Value::as_str).map(str::to_string)).join(", "));
    for key in ["date_created", "date_updated", "start_date", "due_date", "date_done", "date_closed"] {
        let mut shown = task.get(key).and_then(format_timestamp).unwrap_or_default();
        // A date set without a time (due_date_time / start_date_time false) is shown without one.
        if task.get(format!("{key}_time")) == Some(&Value::Bool(false)) {
            shown.truncate("YYYY-MM-DD".len());
        }
        line(key, shown);
    }
    if let Some(p) = task.get("points").filter(|p| !p.is_null()) {
        line("points", p.to_string());
    }
    if let Some(ms) = task.get("time_estimate").and_then(Value::as_u64).filter(|ms| *ms > 0) {
        line("time_estimate", format_duration(ms));
    }
    if let Some(ms) = task.get("time_spent").and_then(Value::as_u64).filter(|ms| *ms > 0) {
        line("time_spent", format_duration(ms));
    }
    line("parent_task_id", str_of(task, "parent").unwrap_or_default());
    let deps = task.get("dependencies");
    line(
        "waiting_on",
        ids_of(deps, |d| (str_of(d, "task_id").as_deref() == Some(&id)).then(|| str_of(d, "depends_on")).flatten())
            .join(", "),
    );
    line(
        "blocking",
        ids_of(deps, |d| (str_of(d, "depends_on").as_deref() == Some(&id)).then(|| str_of(d, "task_id")).flatten())
            .join(", "),
    );
    line(
        "linked_tasks",
        ids_of(task.get("linked_tasks"), |l| {
            if str_of(l, "task_id").as_deref() == Some(&id) { str_of(l, "link_id") } else { str_of(l, "task_id") }
        })
        .join(", "),
    );
    if task.get("archived") == Some(&Value::Bool(true)) {
        line("archived", "true".into());
    }
    let subtasks = ids_of(task.get("subtasks"), |s| {
        Some(format!(
            "  {} — {} — {}",
            str_of(s, "id").unwrap_or_default(),
            str_of(s, "name").unwrap_or_default(),
            s.pointer("/status/status").and_then(Value::as_str).unwrap_or("")
        ))
    });
    if !subtasks.is_empty() {
        out.push_str("subtasks:\n");
        for s in subtasks {
            out.push_str(&s);
            out.push('\n');
        }
    }

    let fields: Vec<String> = task
        .get("custom_fields")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|f| {
                    let v = crate::fields::display_value(f)?;
                    Some(format!("  {}: {v}", f.get("name").and_then(Value::as_str).unwrap_or("").trim()))
                })
                .collect()
        })
        .unwrap_or_default();
    if !fields.is_empty() {
        out.push_str("fields:\n");
        for f in fields {
            out.push_str(&f);
            out.push('\n');
        }
    }
    let attachments = task.get("attachments").and_then(Value::as_array).cloned().unwrap_or_default();
    if !attachments.is_empty() {
        out.push_str("attachments:\n");
        for a in &attachments {
            let url = a.get("url").and_then(Value::as_str).unwrap_or("");
            let size =
                a.get("size").and_then(Value::as_u64).map(|b| format!(" ({})", format_size(b))).unwrap_or_default();
            out.push_str(&format!(
                "  {}{size} — {}\n",
                a.get("title").and_then(Value::as_str).unwrap_or(""),
                crate::richtext::to_quill::attachment_key(url)
            ));
        }
    }

    let description = str_of(task, "markdown_description").filter(|d| !d.trim().is_empty());
    out.push_str("\n## Description\n\n");
    out.push_str(description.as_deref().map(str::trim_end).unwrap_or("(no description)"));
    out.push('\n');
    render_checklists(task, &mut out);

    let Some(comments) = comments else {
        if !history.is_empty() {
            out.push_str("\n## Status history\n");
            for (ms, status) in history {
                let when = format_timestamp(&json!(ms)).unwrap_or_default();
                out.push_str(&format!("\n### Status set to '{status}' — {when}\n"));
            }
        }
        return out;
    };
    out.push_str(&format!("\n## Comments ({})\n", comments.len()));
    if truncated {
        out.push_str("\n… older comments not loaded (more than 10 pages)\n");
    }
    // Comments and status changes, oldest first.
    let mut events: Vec<(u64, String)> = history
        .iter()
        .map(|(ms, status)| {
            let when = format_timestamp(&json!(ms)).unwrap_or_default();
            (*ms, format!("\n### Status set to '{status}' — {when}\n"))
        })
        .collect();
    for c in comments {
        let mut text = format!(
            "\n### {} — {} — comment_id: {}",
            c.get("user").map(user_label).unwrap_or_default(),
            c.get("date").and_then(format_timestamp).unwrap_or_default(),
            id_string(c.get("id"))
        );
        let n = reply_count(c);
        if n > 0 {
            text.push_str(&format!(" — {n} {}", if n == 1 { "reply" } else { "replies" }));
        }
        text.push_str(&format!("\n\n{}\n", c["markdown"].as_str().unwrap_or("")));
        if let Some(replies) = c.get("replies").and_then(Value::as_array) {
            for r in replies {
                text.push_str(&format!(
                    "\n#### ↳ {} — {} — comment_id: {}\n\n{}\n",
                    r.get("user").map(user_label).unwrap_or_default(),
                    r.get("date").and_then(format_timestamp).unwrap_or_default(),
                    id_string(r.get("id")),
                    r["markdown"].as_str().unwrap_or("")
                ));
            }
        }
        events.push((date_ms(c), text));
    }
    events.sort_by_key(|(ms, _)| *ms);
    for (_, text) in events {
        out.push_str(&text);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{Method, testing::FakeTransport};
    use crate::commands::testing::ctx;
    use crate::output::OutputFormat;

    fn task_json() -> String {
        json!({
            "id": "86abc1234",
            "custom_id": "PROJ-12",
            "name": "Fix the VAT rounding",
            "url": "https://app.clickup.com/t/86abc1234",
            "status": {"status": "in progress", "type": "custom"},
            "markdown_description": "The **VAT** is wrong.",
            "list": {"id": "901200000001", "name": "Sprint 4"},
            "space": {"id": "90120000009"},
            "priority": {"priority": "high"},
            "assignees": [{"id": 11, "username": "Jean Dupont"}],
            "creator": {"id": 12, "username": "Jane Roe"},
            "tags": [{"name": "backend"}],
            "points": 3,
            "time_estimate": 5400000,
            "parent": "86abc0001",
            "subtasks": [{"id": "86abc2222", "name": "Write the test", "status": {"status": "to do"}}],
            "dependencies": [
                {"task_id": "86abc1234", "depends_on": "86abc3333"},
                {"task_id": "86abc4444", "depends_on": "86abc1234"}
            ],
            "linked_tasks": [{"task_id": "86abc1234", "link_id": "86abc5555"}],
            "date_created": "1765000000000",
            "date_updated": "1765100000000"
        })
        .to_string()
    }

    fn comment(id: u64, date: u64, text: &str, replies: u64) -> Value {
        json!({
            "id": id.to_string(),
            "comment": [{"text": text, "attributes": {}}],
            "user": {"id": 11, "username": "Jean Dupont"},
            "date": date.to_string(),
            "reply_count": replies
        })
    }

    /// `n` comments, newest first, ids and dates decreasing from `first`.
    fn page(first: u64, n: u64) -> String {
        let comments: Vec<Value> =
            (0..n).map(|i| comment(first - i, 1_765_000_000_000 + first - i, &format!("c{}", first - i), 0)).collect();
        json!({ "comments": comments }).to_string()
    }

    fn view_args(task: &str) -> ViewArgs {
        ViewArgs { task: task.into(), ..Default::default() }
    }

    #[test]
    fn shows_fields_attachments_and_checklists() {
        let task = json!({"id": "x", "name": "T",
            "custom_fields": [
                {"id": "f1", "name": "🧰 Sub-project", "type": "drop_down", "value": 1,
                 "type_config": {"options": [{"id": "o0", "name": "Billing", "orderindex": 0},
                                             {"id": "o1", "name": "Quotes", "orderindex": 1}]}},
                {"id": "f2", "name": "Empty", "type": "short_text", "type_config": {}}
            ],
            "attachments": [{"id": "a.png", "title": "shot.png", "size": 2048,
                             "url": "https://t9999999.p.clickup-attachments.com/t9999999/a/shot.png?authz_token=x"}],
            "checklists": [{"id": "c1", "name": "Acceptance", "resolved": 1, "unresolved": 1, "items": [
                {"id": "i1", "name": "Tests pass", "resolved": true, "orderindex": 0, "children": []},
                {"id": "i2", "name": "Docs", "resolved": false, "orderindex": 1,
                 "assignee": {"id": 7, "username": "Jo"}, "children": [
                    {"id": "i3", "name": "README", "resolved": false, "orderindex": 0, "children": []}]}
            ]}]
        });
        let out = render_text(&task, None, false, &[]);
        assert!(out.contains("fields:\n  🧰 Sub-project: Quotes\n"), "{out}");
        assert!(!out.contains("Empty"), "{out}");
        assert!(
            out.contains(
                "attachments:\n  shot.png (2 KB) — https://t9999999.p.clickup-attachments.com/t9999999/a/shot.png\n"
            ),
            "{out}"
        );
        assert!(
            out.contains(
                "\n## Checklists\n\n### Acceptance (checklist_id: c1) — 1/2\n\n\
                 - [x] Tests pass (item_id: i1)\n\
                 - [ ] Docs (item_id: i2) — Jo\n\
                 \x20 - [ ] README (item_id: i3)\n"
            ),
            "{out}"
        );
        let checklists = out.find("## Checklists").unwrap();
        assert!(checklists > out.find("## Description").unwrap(), "after the description");
    }

    #[test]
    fn date_only_due_date_has_no_time() {
        let task = json!({"id": "x", "name": "T", "due_date": "1797634800000", "due_date_time": false,
                          "start_date": "1797634800000", "start_date_time": true});
        let out = render_text(&task, None, false, &[]);
        let due = out.lines().find(|l| l.starts_with("due_date: ")).unwrap();
        assert_eq!(due.len(), "due_date: YYYY-MM-DD".len(), "{due}");
        let start = out.lines().find(|l| l.starts_with("start_date: ")).unwrap();
        assert_eq!(start.len(), "start_date: YYYY-MM-DD HH:MM".len(), "{start}");
    }

    #[test]
    fn custom_id_uses_team_params() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/PROJ-12?", 200, &task_json());
        fake.on(Method::Get, "/task/86abc1234/comment", 200, r#"{"comments":[]}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        view(&ctx, &view_args("proj-12")).unwrap();
        let reqs = fake.requests();
        assert!(reqs[0].url.contains("custom_task_ids=true&team_id=9999999"), "{}", reqs[0].url);
        assert!(reqs[0].url.contains("include_markdown_description=true"));
        assert!(reqs[0].url.contains("include_subtasks=true"));
        assert!(reqs[1].url.ends_with("/task/86abc1234/comment"), "{}", reqs[1].url);
    }

    #[test]
    fn paginates_comments_with_start_id() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/86abc1234?", 200, &task_json());
        fake.on(Method::Get, "/comment", 200, &page(100, 25));
        fake.on(Method::Get, "/comment", 200, &page(75, 3));
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = view(&ctx, &view_args("86abc1234")).unwrap();
        let reqs = fake.requests();
        assert_eq!(reqs.len(), 3);
        assert!(reqs[2].url.ends_with("comment?start=1765000000076&start_id=76"), "{}", reqs[2].url);
        assert!(out.contains("## Comments (28)"), "{out}");
        // Oldest first.
        assert!(out.find("c73").unwrap() < out.find("c100").unwrap());
        assert!(!out.contains("older comments not loaded"));
    }

    #[test]
    fn stops_after_ten_pages() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/86abc1234?", 200, &task_json());
        for p in 0..11u64 {
            fake.on(Method::Get, "/comment", 200, &page(1000 - p * 25, 25));
        }
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = view(&ctx, &view_args("86abc1234")).unwrap();
        assert_eq!(fake.requests().len(), 11);
        assert!(out.contains("older comments not loaded"), "{out}");
    }

    #[test]
    fn comments_limit() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/86abc1234?", 200, &task_json());
        fake.on(Method::Get, "/comment", 200, &page(10, 5));
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = view_args("86abc1234");
        a.comments = Some(2);
        let out = view(&ctx, &a).unwrap();
        assert!(out.contains("c9") && out.contains("c10") && !out.contains("c8"), "{out}");
        assert!(out.find("c9").unwrap() < out.find("c10").unwrap());
    }

    #[test]
    fn no_comments_skips_request() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/86abc1234?", 200, &task_json());
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = view_args("86abc1234");
        a.no_comments = true;
        let out = view(&ctx, &a).unwrap();
        assert_eq!(fake.requests().len(), 1);
        assert!(!out.contains("## Comments"));
    }

    #[test]
    fn dependencies_directions() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/86abc1234?", 200, &task_json());
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = view_args("86abc1234");
        a.no_comments = true;
        let out = view(&ctx, &a).unwrap();
        assert!(out.contains("waiting_on: 86abc3333\n"), "{out}");
        assert!(out.contains("blocking: 86abc4444\n"), "{out}");
        assert!(out.contains("linked_tasks: 86abc5555\n"), "{out}");
    }

    #[test]
    fn text_header_has_ids() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/86abc1234?", 200, &task_json());
        fake.on(
            Method::Get,
            "/comment",
            200,
            &json!({"comments": [comment(7, 1_765_000_000_000, "Hello", 2)]}).to_string(),
        );
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = view(&ctx, &view_args("86abc1234")).unwrap();
        for line in [
            "task_id: 86abc1234\n",
            "custom_id: PROJ-12\n",
            "url: https://app.clickup.com/t/86abc1234\n",
            "name: Fix the VAT rounding\n",
            "status: in progress\n",
            "list: Sprint 4 (list_id: 901200000001)\n",
            "priority: high\n",
            "assignees: Jean Dupont (user_id: 11)\n",
            "creator: Jane Roe (user_id: 12)\n",
            "tags: backend\n",
            "points: 3\n",
            "time_estimate: 1h 30m\n",
            "parent_task_id: 86abc0001\n",
            "  86abc2222 — Write the test — to do\n",
            "## Description\n\nThe **VAT** is wrong.\n",
            "comment_id: 7 — 2 replies\n\nHello\n",
        ] {
            assert!(out.contains(line), "missing {line:?} in:\n{out}");
        }
    }

    #[test]
    fn replies_and_history() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/86abc1234?", 200, &task_json());
        fake.on(
            Method::Get,
            "/task/86abc1234/comment",
            200,
            &json!({"comments": [comment(7, 1_765_000_000_000, "Hello", 1)]}).to_string(),
        );
        fake.on(
            Method::Get,
            "/comment/7/reply",
            200,
            &json!({"comments": [comment(8, 1_765_000_100_000, "Reply!", 0)]}).to_string(),
        );
        fake.on(
            Method::Get,
            "/time_in_status",
            200,
            r#"{"current_status":{"status":"in progress","total_time":{"since":"1765000050000"}},
                "status_history":[{"status":"to do","total_time":{"since":"1764000000000"}},
                                  {"status":"in progress","total_time":{"since":"1765000050000"}}]}"#,
        );
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = view_args("86abc1234");
        a.replies = true;
        a.history = true;
        let out = view(&ctx, &a).unwrap();
        let todo = out.find("Status set to 'to do'").expect(&out);
        let hello = out.find("Hello").unwrap();
        let progress = out.find("Status set to 'in progress'").unwrap();
        let reply = out.find("Reply!").unwrap();
        assert!(todo < hello && hello < progress && hello < reply, "{out}");
        assert_eq!(out.matches("Status set to 'in progress'").count(), 1, "{out}");
    }

    #[test]
    fn json_adds_comments_with_markdown() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/86abc1234?", 200, &task_json());
        fake.on(
            Method::Get,
            "/comment",
            200,
            &json!({"comments": [comment(7, 1_765_000_000_000, "Hello", 0)]}).to_string(),
        );
        let (ctx, _d) = ctx(&fake, OutputFormat::Json);
        let out: Value = serde_json::from_str(&view(&ctx, &view_args("86abc1234")).unwrap()).unwrap();
        assert_eq!(out["custom_id"], "PROJ-12");
        assert_eq!(out["comments"][0]["markdown"], "Hello");
        assert_eq!(out["comments"][0]["id"], "7");
    }

    #[test]
    fn download_sends_token_only_to_clickup_hosts() {
        let dir = tempfile::TempDir::new().unwrap();
        let fake = FakeTransport::new();
        let mut task: Value = serde_json::from_str(&task_json()).unwrap();
        task["markdown_description"] =
            json!("![a](https://t9999999.p.clickup-attachments.com/t9999999/a.png) ![b](https://img.shields.io/b.svg)");
        fake.on(Method::Get, "/task/86abc1234?", 200, &task.to_string());
        fake.on(Method::Get, "clickup-attachments.com", 200, "A");
        fake.on(Method::Get, "img.shields.io", 200, "B");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = view_args("86abc1234");
        a.no_comments = true;
        a.download_images = Some(dir.path().to_path_buf());
        view(&ctx, &a).unwrap();
        let reqs = fake.requests();
        let auth = |host: &str| {
            reqs.iter().find(|r| r.url.contains(host)).unwrap().headers.iter().any(|(k, _)| k == "Authorization")
        };
        assert!(auth("clickup-attachments.com"));
        assert!(!auth("img.shields.io"), "token sent to a third-party host");
    }

    #[test]
    fn failed_image_download_keeps_the_link() {
        let dir = tempfile::TempDir::new().unwrap();
        let fake = FakeTransport::new();
        let mut task: Value = serde_json::from_str(&task_json()).unwrap();
        task["markdown_description"] = json!("See ![x](https://files.example.com/gone.png)");
        fake.on(Method::Get, "/task/86abc1234?", 200, &task.to_string());
        fake.on(Method::Get, "files.example.com/gone.png", 404, "");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = view_args("86abc1234");
        a.no_comments = true;
        a.download_images = Some(dir.path().to_path_buf());
        let out = view(&ctx, &a).unwrap();
        assert!(out.contains("![x](https://files.example.com/gone.png)"), "{out}");
    }

    #[test]
    fn history_shown_without_comments() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/86abc1234?", 200, &task_json());
        fake.on(
            Method::Get,
            "/time_in_status",
            200,
            r#"{"status_history":[{"status":"to do","total_time":{"since":"1764000000000"}}]}"#,
        );
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = view_args("86abc1234");
        a.no_comments = true;
        a.history = true;
        let out = view(&ctx, &a).unwrap();
        assert!(out.contains("Status set to 'to do'"), "{out}");
    }

    #[test]
    fn download_images_rewrites_links() {
        let dir = tempfile::TempDir::new().unwrap();
        let fake = FakeTransport::new();
        let mut task: Value = serde_json::from_str(&task_json()).unwrap();
        task["markdown_description"] = json!("See ![shot](https://files.example.com/a/shot.png) here");
        fake.on(Method::Get, "/task/86abc1234?", 200, &task.to_string());
        fake.on(Method::Get, "files.example.com/a/shot.png", 200, "PNGDATA");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = view_args("86abc1234");
        a.no_comments = true;
        a.download_images = Some(dir.path().to_path_buf());
        let out = view(&ctx, &a).unwrap();
        let local = dir.path().join("shot.png");
        assert_eq!(std::fs::read(&local).unwrap(), b"PNGDATA");
        assert!(out.contains(&format!("![shot]({})", local.display())), "{out}");
    }

    #[test]
    fn download_images_never_overwrites_a_file() {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(dir.path().join("shot.png"), b"MINE").unwrap();
        let fake = FakeTransport::new();
        let mut task: Value = serde_json::from_str(&task_json()).unwrap();
        task["markdown_description"] = json!("![shot](https://files.example.com/a/shot.png)");
        fake.on(Method::Get, "/task/86abc1234?", 200, &task.to_string());
        fake.on(Method::Get, "files.example.com/a/shot.png", 200, "PNGDATA");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = view_args("86abc1234");
        a.no_comments = true;
        a.download_images = Some(dir.path().to_path_buf());
        let out = view(&ctx, &a).unwrap();
        assert_eq!(std::fs::read(dir.path().join("shot.png")).unwrap(), b"MINE");
        let local = dir.path().join("1-shot.png");
        assert_eq!(std::fs::read(&local).unwrap(), b"PNGDATA");
        assert!(out.contains(&format!("![shot]({})", local.display())), "{out}");
    }

    #[test]
    fn unwritable_image_keeps_the_link() {
        let dir = tempfile::TempDir::new().unwrap();
        let fake = FakeTransport::new();
        let mut task: Value = serde_json::from_str(&task_json()).unwrap();
        let long = "a".repeat(300);
        task["markdown_description"] = json!(format!("![x](https://files.example.com/{long}.png)"));
        fake.on(Method::Get, "/task/86abc1234?", 200, &task.to_string());
        fake.on(Method::Get, "files.example.com/", 200, "PNGDATA");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = view_args("86abc1234");
        a.no_comments = true;
        a.download_images = Some(dir.path().to_path_buf());
        let out = view(&ctx, &a).unwrap();
        assert!(out.contains("](https://files.example.com/"), "{out}");
    }
}
