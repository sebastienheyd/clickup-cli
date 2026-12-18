//! `clickup-cli folder view` and `clickup-cli sprint current`.

use super::{Ctx, to_json};
use crate::error::{CliError, Result};
use crate::ids::parse_folder_id;
use crate::members::id_string;
use chrono::{Local, TimeZone};
use serde_json::{Value, json};

fn ms(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n.as_i64(),
        _ => None,
    }
}

fn day(ms: i64) -> String {
    Local.timestamp_millis_opt(ms).single().map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default()
}

/// Whether the list's start and due dates frame `now`.
fn is_current(list: &Value, now: i64) -> bool {
    matches!((ms(list.get("start_date")), ms(list.get("due_date"))), (Some(s), Some(d)) if s <= now && now <= d)
}

fn lists_of(ctx: &Ctx, folder_id: &str, archived: bool) -> Result<Vec<Value>> {
    let data = ctx.api.get(&format!("folder/{folder_id}/list"), &[("archived", archived.to_string())])?;
    Ok(data.get("lists").and_then(Value::as_array).cloned().unwrap_or_default())
}

pub fn list_url(team: &str, list_id: &str) -> String {
    format!("https://app.clickup.com/{team}/v/li/{list_id}")
}

pub fn view(ctx: &Ctx, folder: &str, archived: bool) -> Result<String> {
    let id = parse_folder_id(folder)?;
    let mut data = ctx.api.get(&format!("folder/{id}"), &[])?;
    let lists = lists_of(ctx, &id, archived)?;
    if ctx.json() {
        data["lists"] = json!(lists);
        return Ok(to_json(&data));
    }
    let now = (ctx.api.now_ms)() as i64;
    let s = |p: &str| data.pointer(p).and_then(Value::as_str).unwrap_or("").to_string();
    let mut out = format!("name: {}\nfolder_id: {id}\n", s("/name"));
    if !s("/space/name").is_empty() {
        out.push_str(&format!("space: {} (space_id: {})\n", s("/space/name"), id_string(data.pointer("/space/id"))));
    }
    out.push_str("\nlists:\n");
    if lists.is_empty() {
        out.push_str("  (none)\n");
    }
    for l in &lists {
        out.push_str(&format!(
            "  {} (list_id: {})",
            l.get("name").and_then(Value::as_str).unwrap_or(""),
            id_string(l.get("id"))
        ));
        if let Some(n) = l.get("task_count").and_then(Value::as_u64) {
            out.push_str(&format!(" — {n} task{}", if n == 1 { "" } else { "s" }));
        }
        if let (Some(start), Some(due)) = (ms(l.get("start_date")), ms(l.get("due_date"))) {
            out.push_str(&format!(" — {} → {}", day(start), day(due)));
        }
        if is_current(l, now) {
            out.push_str(" [current]");
        }
        if l.get("archived") == Some(&Value::Bool(true)) {
            out.push_str(" [archived]");
        }
        out.push('\n');
    }
    Ok(out)
}

/// The list of the folder whose start and due dates frame now.
pub fn current_sprint(ctx: &Ctx, folder: &str) -> Result<String> {
    let id = parse_folder_id(folder)?;
    let now = (ctx.api.now_ms)() as i64;
    let lists = lists_of(ctx, &id, false)?;
    let Some(list) = lists.into_iter().find(|l| is_current(l, now)) else {
        return Err(CliError::NotFound(format!("no list of folder {id} has dates that include today")));
    };
    if ctx.json() {
        return Ok(to_json(&list));
    }
    let list_id = id_string(list.get("id"));
    let mut out = format!("{} (list_id: {list_id})\n", list.get("name").and_then(Value::as_str).unwrap_or(""));
    if let (Some(start), Some(due)) = (ms(list.get("start_date")), ms(list.get("due_date"))) {
        out.push_str(&format!("dates: {} → {}\n", day(start), day(due)));
    }
    out.push_str(&format!("url: {}\n", list_url(ctx.api.team_id(), &list_id)));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{Method, testing::FakeTransport};
    use crate::commands::testing::ctx;
    use crate::output::OutputFormat;

    // FakeTransport's clock: 1_800_000_000_000 ms.
    const LISTS: &str = r#"{"lists":[
        {"id":"31","name":"Sprint 1","start_date":"1799000000000","due_date":"1799999999999","task_count":12},
        {"id":"32","name":"Sprint 2","start_date":"1800000000000","due_date":"1800604799999","task_count":3},
        {"id":"33","name":"Backlog","task_count":40}]}"#;

    #[test]
    fn folder_id_from_url() {
        assert_eq!(
            parse_folder_id("https://app.clickup.com/9999999/v/f/90120000020/90120000009").unwrap(),
            "90120000020"
        );
        assert_eq!(parse_folder_id("90120000020").unwrap(), "90120000020");
        assert!(parse_folder_id("abc").is_err());
    }

    #[test]
    fn current_sprint_frames_now() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/folder/90120000020/list", 200, LISTS);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = current_sprint(&ctx, "https://app.clickup.com/9999999/v/f/90120000020/9").unwrap();
        assert!(out.starts_with("Sprint 2 (list_id: 32)\n"), "{out}");
        assert!(out.contains("url: https://app.clickup.com/9999999/v/li/32\n"), "{out}");
    }

    #[test]
    fn current_sprint_json_is_the_list() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/folder/1/list", 200, LISTS);
        let (ctx, _d) = ctx(&fake, OutputFormat::Json);
        let v: Value = serde_json::from_str(&current_sprint(&ctx, "1").unwrap()).unwrap();
        assert_eq!(v["id"], "32");
    }

    #[test]
    fn no_current_sprint_is_not_found() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/folder/1/list", 200, r#"{"lists":[{"id":"33","name":"Backlog"}]}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        assert_eq!(current_sprint(&ctx, "1").unwrap_err().exit_code(), 4);
    }

    #[test]
    fn folder_view_lists_with_dates() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/folder/1/list", 200, LISTS);
        fake.on(Method::Get, "/folder/1", 200, r#"{"id":"1","name":"Sprints","space":{"id":"9","name":"Eng"}}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = view(&ctx, "1", false).unwrap();
        assert!(out.starts_with("name: Sprints\nfolder_id: 1\nspace: Eng (space_id: 9)\n\nlists:\n"), "{out}");
        assert!(out.contains("  Sprint 2 (list_id: 32) — 3 tasks — "), "{out}");
        assert!(out.contains(" [current]\n"), "{out}");
        assert!(out.contains("  Backlog (list_id: 33) — 40 tasks\n"), "{out}");
    }
}
