//! `clickup-cli task search`: the API's filters, then a local text filter.

use super::{Ctx, to_json};
use crate::error::Result;
use crate::ids::{TaskRef, parse_list_id, parse_task_ref, task_url};
use crate::members::{current_user, id_string, normalize};
use serde_json::Value;

pub const PAGE_SIZE: usize = 100;
pub const MAX_PAGES: usize = 5;

#[derive(Debug, Clone)]
pub struct SearchArgs {
    pub terms: Vec<String>,
    pub lists: Vec<String>,
    pub spaces: Vec<String>,
    pub statuses: Vec<String>,
    pub mine: bool,
    pub todo: bool,
    pub include_closed: bool,
    pub archived: bool,
    pub limit: usize,
}

impl Default for SearchArgs {
    fn default() -> Self {
        SearchArgs {
            terms: vec![],
            lists: vec![],
            spaces: vec![],
            statuses: vec![],
            mine: false,
            todo: false,
            include_closed: false,
            archived: false,
            limit: 20,
        }
    }
}

pub fn search(ctx: &Ctx, args: &SearchArgs) -> Result<String> {
    let list_ids: Vec<String> = args.lists.iter().map(|l| parse_list_id(l)).collect::<Result<_>>()?;
    let me = if args.mine { Some(current_user(&ctx.api, &ctx.cache, ctx.refresh)?.id.to_string()) } else { None };
    let mut base: Vec<(&str, String)> = vec![("order_by", "updated".into()), ("subtasks", "true".into())];
    for l in &list_ids {
        base.push(("list_ids[]", l.clone()));
    }
    for s in &args.spaces {
        base.push(("space_ids[]", s.clone()));
    }
    for s in &args.statuses {
        base.push(("statuses[]", s.clone()));
    }
    if let Some(me) = &me {
        base.push(("assignees[]", me.clone()));
    }
    if args.include_closed {
        base.push(("include_closed", "true".into()));
    }
    if args.archived {
        base.push(("archived", "true".into()));
    }

    let mut results: Vec<Value> = Vec::new();
    // A term that is a task id is fetched directly and comes first, if it passes the filters.
    for term in &args.terms {
        let Ok(task_ref) = parse_task_ref(term) else { continue };
        if matches!(&task_ref, TaskRef::Internal(id) if !id.bytes().any(|b| b.is_ascii_digit())) {
            continue;
        }
        let (path, query) = task_ref.path_and_query(ctx.api.team_id());
        // A word that only looks like an id: any failure just means "not a task".
        if let Ok(task) = ctx.api.get(&path, &query)
            && passes_filters(&task, args, &list_ids, me.as_deref())
        {
            push_unique(&mut results, task);
        }
    }

    let terms: Vec<String> = args.terms.iter().map(|t| normalize(t)).filter(|t| !t.is_empty()).collect();

    for page in 0..MAX_PAGES {
        if results.len() >= args.limit {
            break;
        }
        let mut query = base.clone();
        query.push(("page", page.to_string()));
        let data = ctx.api.get("team/:team/task", &query)?;
        let tasks = data.get("tasks").and_then(Value::as_array).cloned().unwrap_or_default();
        let count = tasks.len();
        for task in tasks {
            if args.todo && args.statuses.is_empty() {
                let kind = task.pointer("/status/type").and_then(Value::as_str).unwrap_or("");
                if kind == "done" || kind == "closed" {
                    continue;
                }
            }
            if terms.is_empty() || matches_terms(&task, &terms) {
                push_unique(&mut results, task);
            }
        }
        if count < PAGE_SIZE || data.get("last_page") == Some(&Value::Bool(true)) {
            break;
        }
    }
    results.truncate(args.limit);

    if ctx.json() {
        return Ok(to_json(&Value::Array(results)));
    }
    if results.is_empty() {
        eprintln!("No task found.");
    }
    Ok(results.iter().map(task_line).collect())
}

/// The API filters, applied to a task fetched directly by its id.
fn passes_filters(task: &Value, args: &SearchArgs, list_ids: &[String], me: Option<&str>) -> bool {
    let kind = task.pointer("/status/type").and_then(Value::as_str).unwrap_or("");
    let status = task.pointer("/status/status").and_then(Value::as_str).unwrap_or("");
    if !list_ids.is_empty() && !list_ids.contains(&id_string(task.pointer("/list/id"))) {
        return false;
    }
    if !args.spaces.is_empty() && !args.spaces.contains(&id_string(task.pointer("/space/id"))) {
        return false;
    }
    if !args.statuses.is_empty() && !args.statuses.iter().any(|s| s.eq_ignore_ascii_case(status)) {
        return false;
    }
    if args.todo && args.statuses.is_empty() && (kind == "done" || kind == "closed") {
        return false;
    }
    if !args.include_closed && args.statuses.is_empty() && kind == "closed" {
        return false;
    }
    if let Some(me) = me {
        let assigned = task
            .get("assignees")
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().any(|u| id_string(u.get("id")) == me));
        if !assigned {
            return false;
        }
    }
    true
}

fn push_unique(results: &mut Vec<Value>, task: Value) {
    if !results.iter().any(|t| t.get("id") == task.get("id")) {
        results.push(task);
    }
}

/// Whether one of the terms is in the name, ids or description text.
fn matches_terms(task: &Value, terms: &[String]) -> bool {
    let haystack = ["name", "id", "custom_id", "text_content"]
        .iter()
        .filter_map(|k| task.get(*k).and_then(Value::as_str))
        .map(normalize)
        .collect::<Vec<_>>()
        .join("\n");
    terms.iter().any(|t| haystack.contains(t.as_str()))
}

/// `<custom_id|id> — <name> — <status> — <list> — <url>`
pub fn task_line(task: &Value) -> String {
    let id = id_string(task.get("id"));
    let shown = task.get("custom_id").and_then(Value::as_str).filter(|c| !c.is_empty()).unwrap_or(&id);
    let url = task.get("url").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| task_url(&id));
    format!(
        "{shown} — {} — {} — {} — {url}\n",
        task.get("name").and_then(Value::as_str).unwrap_or(""),
        task.pointer("/status/status").and_then(Value::as_str).unwrap_or(""),
        task.pointer("/list/name").and_then(Value::as_str).unwrap_or("")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{Method, testing::FakeTransport};
    use crate::commands::testing::ctx;
    use crate::output::OutputFormat;
    use serde_json::json;

    fn task(id: &str, name: &str, status_type: &str) -> Value {
        json!({
            "id": id, "custom_id": null, "name": name,
            "status": {"status": status_type, "type": status_type},
            "list": {"id": "1", "name": "Sprint"},
            "url": format!("https://app.clickup.com/t/{id}"),
            "text_content": ""
        })
    }

    fn page(tasks: Vec<Value>, last: bool) -> String {
        json!({ "tasks": tasks, "last_page": last }).to_string()
    }

    #[test]
    fn id_term_respects_filters() {
        let fake = FakeTransport::new();
        fake.on(
            Method::Get,
            "/task/PROJ-3?custom_task_ids=true",
            200,
            &json!({"id":"86abc0003","custom_id":"PROJ-3","name":"Done one","status":{"status":"done","type":"done"},
                    "list":{"id":"7","name":"L"}})
            .to_string(),
        );
        fake.on(Method::Get, "/team/9999999/task", 200, &page(vec![], true));
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let todo = SearchArgs { terms: vec!["PROJ-3".into()], todo: true, ..Default::default() };
        assert_eq!(search(&ctx, &todo).unwrap(), "");

        let fake = FakeTransport::new();
        fake.on(
            Method::Get,
            "/task/PROJ-3?custom_task_ids=true",
            200,
            &json!({"id":"86abc0003","name":"T","status":{"status":"open","type":"open"},"list":{"id":"7"}})
                .to_string(),
        );
        fake.on(Method::Get, "/team/9999999/task", 200, &page(vec![], true));
        let (ctx2, _d2) = crate::commands::testing::ctx(&fake, OutputFormat::Text);
        let other_list = SearchArgs { terms: vec!["PROJ-3".into()], lists: vec!["8".into()], ..Default::default() };
        assert_eq!(search(&ctx2, &other_list).unwrap(), "");
    }

    #[test]
    fn id_term_fetched_first() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/PROJ-3?custom_task_ids=true", 200, &json!({"id":"86abc0003","custom_id":"PROJ-3","name":"Direct","status":{"status":"open"},"list":{"name":"L"}}).to_string());
        fake.on(
            Method::Get,
            "/team/9999999/task",
            200,
            &page(vec![task("86abc0001", "Other PROJ-3 mention", "open")], true),
        );
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let args = SearchArgs { terms: vec!["proj-3".into()], ..Default::default() };
        let out = search(&ctx, &args).unwrap();
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], "PROJ-3 — Direct — open — L — https://app.clickup.com/t/86abc0003");
        assert!(lines[1].starts_with("86abc0001 — Other PROJ-3 mention"), "{out}");
    }

    #[test]
    fn unknown_id_term_is_ignored() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/86zzz9999", 404, r#"{"err":"Task not found"}"#);
        fake.on(Method::Get, "/team/9999999/task", 200, &page(vec![], true));
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let args = SearchArgs { terms: vec!["86zzz9999".into()], ..Default::default() };
        assert_eq!(search(&ctx, &args).unwrap(), "");
    }

    #[test]
    fn id_lookup_errors_are_ignored() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/invoice2026", 401, r#"{"err":"Team not authorized","ECODE":"OAUTH_027"}"#);
        fake.on(Method::Get, "/team/9999999/task", 200, &page(vec![task("a1", "Invoice2026 review", "open")], true));
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let args = SearchArgs { terms: vec!["invoice2026".into()], ..Default::default() };
        assert!(search(&ctx, &args).unwrap().contains("Invoice2026 review"));
    }

    #[test]
    fn accent_insensitive_or_terms() {
        let fake = FakeTransport::new();
        fake.on(
            Method::Get,
            "/team/9999999/task",
            200,
            &page(
                vec![
                    task("a1", "Créer la facture", "open"),
                    task("a2", "Payment page", "open"),
                    task("a3", "Nothing", "open"),
                ],
                true,
            ),
        );
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let args = SearchArgs { terms: vec!["CREER".into(), "payment".into()], ..Default::default() };
        let out = search(&ctx, &args).unwrap();
        assert_eq!(out.lines().count(), 2, "{out}");
        assert!(out.contains("Créer la facture") && out.contains("Payment page"));
    }

    #[test]
    fn stops_on_short_page() {
        let fake = FakeTransport::new();
        let full: Vec<Value> = (0..100).map(|i| task(&format!("t{i}"), "x", "open")).collect();
        fake.on(Method::Get, "page=0", 200, &page(full, false));
        fake.on(Method::Get, "page=1", 200, &page(vec![task("last", "x", "open")], false));
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let args = SearchArgs { terms: vec!["nomatch".into()], ..Default::default() };
        search(&ctx, &args).unwrap();
        assert_eq!(fake.requests().len(), 2);
    }

    #[test]
    fn filters_are_sent() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/v2/user", 200, r#"{"user":{"id":42,"username":"Me"}}"#);
        fake.on(Method::Get, "/team/9999999/task", 200, &page(vec![], true));
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let args = SearchArgs {
            lists: vec!["https://app.clickup.com/9999999/v/li/901200000001".into()],
            spaces: vec!["90120000009".into()],
            statuses: vec!["to do".into()],
            mine: true,
            include_closed: true,
            ..Default::default()
        };
        search(&ctx, &args).unwrap();
        let url = fake.requests().last().unwrap().url.clone();
        for part in [
            "order_by=updated",
            "subtasks=true",
            "list_ids%5B%5D=901200000001",
            "space_ids%5B%5D=90120000009",
            "statuses%5B%5D=to%20do",
            "assignees%5B%5D=42",
            "include_closed=true",
            "page=0",
        ] {
            assert!(url.contains(part), "missing {part} in {url}");
        }
    }

    #[test]
    fn todo_excludes_done_and_closed() {
        let fake = FakeTransport::new();
        fake.on(
            Method::Get,
            "/team/9999999/task",
            200,
            &page(
                vec![
                    task("a1", "A", "open"),
                    task("a2", "B", "done"),
                    task("a3", "C", "closed"),
                    task("a4", "D", "custom"),
                ],
                true,
            ),
        );
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let args = SearchArgs { todo: true, ..Default::default() };
        let out = search(&ctx, &args).unwrap();
        assert_eq!(out.lines().count(), 2, "{out}");
        assert!(!out.contains("— B —") && !out.contains("— C —"));
    }

    #[test]
    fn limit_applies() {
        let fake = FakeTransport::new();
        let tasks: Vec<Value> = (0..10).map(|i| task(&format!("t{i}"), "x", "open")).collect();
        fake.on(Method::Get, "/team/9999999/task", 200, &page(tasks, true));
        let (ctx, _d) = ctx(&fake, OutputFormat::Json);
        let args = SearchArgs { limit: 3, ..Default::default() };
        let out: Value = serde_json::from_str(&search(&ctx, &args).unwrap()).unwrap();
        assert_eq!(out.as_array().unwrap().len(), 3);
        assert_eq!(out[0]["id"], "t0");
    }
}
