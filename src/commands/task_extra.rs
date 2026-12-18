//! `clickup-cli task move` and `clickup-cli task time-in-status`.

use super::{Ctx, to_json};
use crate::dates::format_timestamp;
use crate::error::{CliError, Result};
use crate::ids::{parse_list_id, parse_task_ref, task_url};
use crate::members::id_string;
use serde_json::{Value, json};

/// Moves a task to another home list (API v3).
pub fn move_task(ctx: &Ctx, task: &str, list: &str) -> Result<String> {
    let target = parse_list_id(list)?;
    let r = parse_task_ref(task)?;
    let (path, query) = r.path_and_query(ctx.api.team_id());
    let t = ctx.api.get(&path, &query)?;
    let id = id_string(t.get("id"));
    let s = |p: &str| t.pointer(p).and_then(Value::as_str).unwrap_or("").to_string();
    let label = if s("/custom_id").is_empty() { id.clone() } else { s("/custom_id") };
    if id_string(t.pointer("/list/id")) == target {
        return Err(CliError::Usage(format!("{label} is already in list {} ({target})", s("/list/name"))));
    }
    let resp = ctx.api.put(&format!("v3/workspaces/:team/tasks/{id}/home_list/{target}"), &json!({}))?;
    if ctx.json() {
        return Ok(to_json(&resp));
    }
    let to = ctx
        .api
        .get(&format!("list/{target}"), &[])
        .ok()
        .and_then(|l| l.get("name").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| format!("list {target}"));
    Ok(format!("Moved {label} \"{}\" from {} to {to} — {}\n", s("/name"), s("/list/name"), task_url(&id)))
}

/// `90` → `1h 30m`, `2497` → `1d 17h 37m`.
pub fn format_minutes(minutes: u64) -> String {
    let (d, h, m) = (minutes / 1440, minutes % 1440 / 60, minutes % 60);
    if d > 0 { format!("{d}d {h}h {m:02}m") } else { format!("{h}h {m:02}m") }
}

/// How long the task stayed in each status.
pub fn time_in_status(ctx: &Ctx, task: &str) -> Result<String> {
    let r = parse_task_ref(task)?;
    let (path, query) = r.path_and_query(ctx.api.team_id());
    let data = ctx.api.get(&format!("{path}/time_in_status"), &query).map_err(|e| match e {
        CliError::Api { status, ecode, message } => CliError::Api {
            status,
            ecode,
            message: format!("{message} (the Time in Status ClickApp must be enabled in the workspace)"),
        },
        other => other,
    })?;
    if ctx.json() {
        return Ok(to_json(&data));
    }
    let current = data.pointer("/current_status/status").and_then(Value::as_str).unwrap_or("");
    let mut out = String::new();
    for h in data.get("status_history").and_then(Value::as_array).cloned().unwrap_or_default() {
        let status = h.get("status").and_then(Value::as_str).unwrap_or("");
        let minutes = h.pointer("/total_time/by_minute").and_then(Value::as_u64).unwrap_or(0);
        let since = h.pointer("/total_time/since").and_then(format_timestamp).unwrap_or_default();
        out.push_str(&format!(
            "{status} — {} (since {since}){}\n",
            format_minutes(minutes),
            if status == current { " [current]" } else { "" }
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{Method, testing::FakeTransport};
    use crate::commands::testing::ctx;
    use crate::output::OutputFormat;

    const TASK: &str = r#"{"id":"86abc1234","custom_id":"PROJ-1","name":"T","list":{"id":"901","name":"Sprint 1"}}"#;

    #[test]
    fn moves_with_the_v3_endpoint() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/PROJ-1?custom_task_ids=true", 200, TASK);
        fake.on(Method::Put, "/v3/workspaces/9999999/tasks/86abc1234/home_list/902", 200, "{}");
        fake.on(Method::Get, "/v2/list/902", 200, r#"{"id":"902","name":"Sprint 2"}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = move_task(&ctx, "PROJ-1", "https://app.clickup.com/9999999/v/li/902").unwrap();
        assert_eq!(out, "Moved PROJ-1 \"T\" from Sprint 1 to Sprint 2 — https://app.clickup.com/t/86abc1234\n");
    }

    #[test]
    fn moving_to_the_same_list_does_nothing() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/86abc1234", 200, TASK);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let err = move_task(&ctx, "86abc1234", "901").unwrap_err();
        assert_eq!(err.exit_code(), 2);
        assert_eq!(fake.requests().len(), 1);
    }

    #[test]
    fn minutes() {
        assert_eq!(format_minutes(0), "0h 00m");
        assert_eq!(format_minutes(90), "1h 30m");
        assert_eq!(format_minutes(2497), "1d 17h 37m");
    }

    #[test]
    fn time_in_status_lines() {
        let fake = FakeTransport::new();
        fake.on(
            Method::Get,
            "/task/86abc1234/time_in_status",
            200,
            &json!({
            "current_status": {"status": "review", "total_time": {"by_minute": 304, "since": "1799990000000"}},
            "status_history": [
                {"status": "dev", "total_time": {"by_minute": 2497, "since": "1799800000000"}, "orderindex": 1},
                {"status": "review", "total_time": {"by_minute": 304, "since": "1799990000000"}, "orderindex": 2}
            ]})
            .to_string(),
        );
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = time_in_status(&ctx, "86abc1234").unwrap();
        let lines: Vec<&str> = out.lines().collect();
        assert!(lines[0].starts_with("dev — 1d 17h 37m (since "), "{out}");
        assert!(lines[1].starts_with("review — 5h 04m (since ") && lines[1].ends_with(") [current]"), "{out}");
    }

    #[test]
    fn time_in_status_disabled_is_explained() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/time_in_status", 401, r#"{"err":"Time in Status is not enabled","ECODE":"TIS_001"}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let err = time_in_status(&ctx, "86abc1234").unwrap_err();
        assert!(err.to_string().contains("Time in Status"), "{err}");
    }
}
