//! `clickup-cli list view`, `list tasks` and `list update`.

use super::task_search::task_line;
use super::{Ctx, to_json};
use crate::error::{CliError, Result};
use crate::ids::parse_list_id;
use crate::members::current_user;
use crate::members::id_string;
use serde_json::{Value, json};

pub fn view(ctx: &Ctx, list: &str) -> Result<String> {
    let id = parse_list_id(list)?;
    let mut data = ctx.api.get(&format!("list/{id}"), &[("include_markdown_description", "true".into())])?;
    let space_id = id_string(data.pointer("/space/id"));
    let tags: Vec<Value> = if space_id.is_empty() {
        Vec::new()
    } else {
        ctx.api
            .get(&format!("space/{space_id}/tag"), &[])?
            .get("tags")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    if ctx.json() {
        data["space_tags"] = json!(tags);
        return Ok(to_json(&data));
    }
    let s = |p: &str| data.pointer(p).and_then(Value::as_str).unwrap_or("").to_string();
    let mut out = format!("name: {}\nlist_id: {id}\n", s("/name"));
    if !space_id.is_empty() {
        out.push_str(&format!("space: {} (space_id: {space_id})\n", s("/space/name")));
    }
    if data.pointer("/folder/hidden") != Some(&Value::Bool(true)) && !s("/folder/name").is_empty() {
        out.push_str(&format!(
            "folder: {} (folder_id: {})\n",
            s("/folder/name"),
            id_string(data.pointer("/folder/id"))
        ));
    }
    let mut statuses: Vec<&Value> =
        data.get("statuses").and_then(Value::as_array).map(|v| v.iter().collect()).unwrap_or_default();
    statuses.sort_by_key(|st| st.get("orderindex").and_then(Value::as_i64).unwrap_or(0));
    out.push_str("\nstatuses:\n");
    for st in statuses {
        out.push_str(&format!(
            "  {}. {} ({})\n",
            id_string(st.get("orderindex")),
            st.get("status").and_then(Value::as_str).unwrap_or(""),
            st.get("type").and_then(Value::as_str).unwrap_or("")
        ));
    }
    let tag_names: Vec<&str> = tags.iter().filter_map(|t| t.get("name").and_then(Value::as_str)).collect();
    out.push_str(&format!(
        "\ntags: {}\n",
        if tag_names.is_empty() { "(none)".to_string() } else { tag_names.join(", ") }
    ));
    let description =
        [s("/markdown_description"), s("/markdown_content"), s("/content")].into_iter().find(|d| !d.trim().is_empty());
    if let Some(d) = description {
        out.push_str(&format!("\n## Description\n\n{}\n", d.trim_end()));
    }
    Ok(out)
}

#[derive(Debug, Clone)]
pub struct TasksArgs {
    pub list: String,
    pub statuses: Vec<String>,
    pub mine: bool,
    pub include_closed: bool,
    pub archived: bool,
    pub limit: usize,
}

pub const TASKS_PAGE_SIZE: usize = 100;
pub const TASKS_MAX_PAGES: usize = 50;

/// Tasks of a list, with their subtasks; `limit` 0 means all (up to 5000).
/// Returns (stdout, stderr).
pub fn tasks(ctx: &Ctx, args: &TasksArgs) -> Result<(String, String)> {
    let id = parse_list_id(&args.list)?;
    let mut base: Vec<(&str, String)> = vec![("subtasks", "true".into())];
    for s in &args.statuses {
        base.push(("statuses[]", s.clone()));
    }
    if args.mine {
        base.push(("assignees[]", current_user(&ctx.api, &ctx.cache, ctx.refresh)?.id.to_string()));
    }
    if args.include_closed {
        base.push(("include_closed", "true".into()));
    }
    if args.archived {
        base.push(("archived", "true".into()));
    }
    let limit = if args.limit == 0 { usize::MAX } else { args.limit };
    let mut all: Vec<Value> = Vec::new();
    let mut complete = false;
    for page in 0..TASKS_MAX_PAGES {
        let mut query = base.clone();
        query.push(("page", page.to_string()));
        let data = ctx.api.get(&format!("list/{id}/task"), &query)?;
        let batch = data.get("tasks").and_then(Value::as_array).cloned().unwrap_or_default();
        let count = batch.len();
        all.extend(batch);
        if all.len() >= limit || count < TASKS_PAGE_SIZE || data.get("last_page") == Some(&Value::Bool(true)) {
            complete = true;
            break;
        }
    }
    let mut stderr = String::new();
    if !complete {
        stderr = format!(
            "Warning: stopped after {} tasks ({TASKS_MAX_PAGES} pages); narrow with --status or --mine.\n",
            all.len()
        );
    }
    all.truncate(limit);
    if ctx.json() {
        return Ok((to_json(&Value::Array(all)), stderr));
    }
    if all.is_empty() {
        stderr.push_str("No task found.\n");
    }
    Ok((all.iter().map(task_line).collect(), stderr))
}

/// Replaces (`body`) or appends to (`append`, dated) the list description; returns (stdout, stderr).
pub fn update(
    ctx: &Ctx,
    list: &str,
    body: Option<&str>,
    append: Option<&str>,
    today: &str,
) -> Result<(String, String)> {
    if body.is_some() == append.is_some() {
        return Err(CliError::Usage("give either --body/--body-file or --append/--append-file".into()));
    }
    if body.or(append).is_some_and(|t| t.trim().is_empty()) {
        return Err(CliError::Usage("the new text is empty: nothing was changed".into()));
    }
    let id = parse_list_id(list)?;
    let data = ctx.api.get(&format!("list/{id}"), &[("include_markdown_description", "true".into())])?;
    let s = |k: &str| data.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let current = [s("markdown_description"), s("markdown_content"), s("content")]
        .into_iter()
        .find(|d| !d.trim().is_empty())
        .unwrap_or_default();
    let mut stderr = String::new();
    let new = match (body, append) {
        (Some(b), _) => {
            stderr = format!(
                "Previous description:\n{}\n",
                if current.trim().is_empty() { "(empty)" } else { current.trim_end() }
            );
            b.to_string()
        }
        (None, Some(more)) => {
            let separator = if current.trim().is_empty() { "" } else { "\n\n---\n" };
            format!("{current}{separator}**Edit ({today}):** {more}")
        }
        (None, None) => unreachable!("checked above"),
    };
    let updated = ctx.api.put(&format!("list/{id}"), &json!({ "markdown_content": new }))?;
    if ctx.json() {
        return Ok((to_json(&updated), stderr));
    }
    Ok((format!("Updated the description of list {} (list_id: {id})\n", s("name")), stderr))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{Method, testing::FakeTransport};
    use crate::commands::testing::ctx;
    use crate::output::OutputFormat;

    const LIST: &str = r#"{"id":"901200000001","name":"Tools & AI","markdown_content":"Internal tools.",
        "folder":{"id":"90120000020","name":"Projects","hidden":false},"space":{"id":"90120000009","name":"Engineering"},
        "statuses":[{"status":"done","type":"closed","orderindex":3},{"status":"to do","type":"open","orderindex":0},
                    {"status":"08. dev en cours","type":"custom","orderindex":1}]}"#;

    fn fake() -> FakeTransport {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/list/901200000001?include_markdown_description=true", 200, LIST);
        fake.on(Method::Get, "/space/90120000009/tag", 200, r#"{"tags":[{"name":"backend"},{"name":"bug"}]}"#);
        fake
    }

    fn task(id: &str) -> Value {
        json!({"id": id, "name": format!("Task {id}"), "status": {"status": "to do"}, "list": {"name": "L"}})
    }

    fn tasks_args() -> TasksArgs {
        TasksArgs {
            list: "901200000001".into(),
            statuses: vec![],
            mine: false,
            include_closed: false,
            archived: false,
            limit: 100,
        }
    }

    #[test]
    fn tasks_pages_and_filters() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/v2/user", 200, r#"{"user":{"id":42,"username":"Me"}}"#);
        let full: Vec<Value> = (0..100).map(|i| task(&format!("t{i}"))).collect();
        fake.on(Method::Get, "page=0", 200, &json!({"tasks": full, "last_page": false}).to_string());
        fake.on(Method::Get, "page=1", 200, &json!({"tasks": [task("last")], "last_page": true}).to_string());
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = tasks_args();
        a.mine = true;
        a.include_closed = true;
        a.statuses = vec!["to do".into()];
        a.limit = 0;
        let (out, err) = tasks(&ctx, &a).unwrap();
        assert_eq!(err, "");
        assert_eq!(out.lines().count(), 101);
        assert!(out.starts_with("t0 — Task t0 — to do — L — https://app.clickup.com/t/t0\n"), "{out}");
        let url = fake.requests()[1].url.clone();
        for part in [
            "/list/901200000001/task?",
            "subtasks=true",
            "include_closed=true",
            "statuses%5B%5D=to%20do",
            "assignees%5B%5D=42",
        ] {
            assert!(url.contains(part), "missing {part} in {url}");
        }
    }

    #[test]
    fn tasks_warns_when_the_page_cap_is_reached() {
        let fake = FakeTransport::new();
        let full: Vec<Value> = (0..100).map(|i| task(&format!("t{i}"))).collect();
        for _ in 0..TASKS_MAX_PAGES {
            fake.on(Method::Get, "/task?", 200, &json!({"tasks": full, "last_page": false}).to_string());
        }
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = tasks_args();
        a.limit = 0;
        let (out, err) = tasks(&ctx, &a).unwrap();
        assert_eq!(out.lines().count(), TASKS_MAX_PAGES * TASKS_PAGE_SIZE);
        assert!(err.contains("stopped after 5000 tasks"), "{err}");
    }

    #[test]
    fn tasks_limit_and_json() {
        let fake = FakeTransport::new();
        fake.on(
            Method::Get,
            "page=0",
            200,
            &json!({"tasks": [task("a"), task("b"), task("c")], "last_page": true}).to_string(),
        );
        let (ctx, _d) = ctx(&fake, OutputFormat::Json);
        let mut a = tasks_args();
        a.limit = 2;
        let v: Value = serde_json::from_str(&tasks(&ctx, &a).unwrap().0).unwrap();
        assert_eq!(v.as_array().unwrap().len(), 2);
    }

    #[test]
    fn update_replace_echoes_previous() {
        let fake = FakeTransport::new();
        fake.on(
            Method::Get,
            "/list/1?include_markdown_description=true",
            200,
            r#"{"id":"1","name":"L","markdown_content":"Old"}"#,
        );
        fake.on(Method::Put, "/list/1", 200, "{}");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let (out, err) = update(&ctx, "1", Some("New"), None, "2026-12-18").unwrap();
        assert_eq!(fake.bodies(Method::Put)[0], json!({"markdown_content": "New"}));
        assert_eq!(err, "Previous description:\nOld\n");
        assert_eq!(out, "Updated the description of list L (list_id: 1)\n");
    }

    #[test]
    fn update_append_is_dated() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/list/1?", 200, r#"{"id":"1","name":"L","markdown_content":"Old"}"#);
        fake.on(Method::Put, "/list/1", 200, "{}");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        update(&ctx, "1", None, Some("More"), "2026-12-18").unwrap();
        assert_eq!(fake.bodies(Method::Put)[0]["markdown_content"], "Old\n\n---\n**Edit (2026-12-18):** More");
    }

    #[test]
    fn update_needs_exactly_one_text() {
        let (ctx, _d) = ctx(&FakeTransport::new(), OutputFormat::Text);
        assert!(matches!(update(&ctx, "1", None, None, "d"), Err(CliError::Usage(_))));
        assert!(matches!(update(&ctx, "1", Some("a"), Some("b"), "d"), Err(CliError::Usage(_))));
    }

    #[test]
    fn statuses_in_order() {
        let fake = fake();
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = view(&ctx, "901200000001").unwrap();
        assert_eq!(
            out,
            "name: Tools & AI\nlist_id: 901200000001\nspace: Engineering (space_id: 90120000009)\n\
             folder: Projects (folder_id: 90120000020)\n\nstatuses:\n  0. to do (open)\n  1. 08. dev en cours (custom)\n  \
             3. done (closed)\n\ntags: backend, bug\n\n## Description\n\nInternal tools.\n"
        );
    }

    #[test]
    fn accepts_list_url() {
        let fake = fake();
        let (ctx, _d) = ctx(&fake, OutputFormat::Json);
        let out: Value =
            serde_json::from_str(&view(&ctx, "https://app.clickup.com/9999999/v/li/901200000001").unwrap()).unwrap();
        assert_eq!(out["id"], "901200000001");
        assert_eq!(out["space_tags"], json!([{"name":"backend"},{"name":"bug"}]));
    }

    #[test]
    fn update_refuses_an_empty_text() {
        let fake = FakeTransport::new();
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        for (body, append) in [(Some("  "), None), (None, Some("\n"))] {
            let err = update(&ctx, "901200000001", body, append, "2026-12-18").unwrap_err();
            assert!(matches!(err, CliError::Usage(_)), "{err}");
        }
        assert!(fake.requests().is_empty());
    }
}
