//! `clickup-cli time list` and `clickup-cli time add`.

use super::{Ctx, to_json};
use crate::dates::{format_duration, format_timestamp, parse_date};
use crate::error::{CliError, Result};
use crate::ids::{parse_list_id, parse_task_ref, resolve_internal_id, task_url};
use crate::members::{current_user, id_string, team_members};
use serde_json::{Value, json};

pub const DAY_MS: i64 = 24 * 3600 * 1000;

#[derive(Debug, Default, Clone)]
pub struct ListArgs {
    pub task: Option<String>,
    pub start: Option<String>,
    pub end: Option<String>,
    pub list: Option<String>,
    pub space: Option<String>,
    pub all_users: bool,
}

pub fn list(ctx: &Ctx, args: &ListArgs) -> Result<String> {
    let now = (ctx.api.now_ms)() as i64;
    let mut query: Vec<(&str, String)> = Vec::new();
    let task_id = match &args.task {
        Some(t) => Some(resolve_internal_id(&ctx.api, &parse_task_ref(t)?)?),
        None => None,
    };
    let start = match (&args.start, &task_id) {
        (Some(s), _) => parse_date(s)?.0,
        // A task's entries are listed whatever their age.
        (None, Some(_)) => 0,
        (None, None) => now - 30 * DAY_MS,
    };
    let end = match &args.end {
        Some(e) => {
            let (ms, has_time) = parse_date(e)?;
            if has_time { ms } else { end_of_day(e, ms) }
        }
        None => now,
    };
    if end < start {
        return Err(CliError::Usage("--end is before --start".into()));
    }
    query.push(("start_date", start.to_string()));
    query.push(("end_date", end.to_string()));
    if let Some(id) = &task_id {
        query.push(("task_id", id.clone()));
    }
    if let Some(l) = &args.list {
        query.push(("list_id", parse_list_id(l)?));
    }
    if let Some(s) = &args.space {
        query.push(("space_id", s.clone()));
    }
    query.push(("include_location_names", "true".into()));
    if args.all_users {
        let ids: Vec<String> =
            team_members(&ctx.api, &ctx.cache, ctx.refresh)?.iter().map(|m| m.id.to_string()).collect();
        query.push(("assignee", ids.join(",")));
    }
    let data = ctx.api.get("team/:team/time_entries", &query)?;
    let entries = data.get("data").and_then(Value::as_array).cloned().unwrap_or_default();
    if ctx.json() {
        return Ok(to_json(&Value::Array(entries)));
    }
    if entries.is_empty() {
        eprintln!("No time entry found.");
        return Ok(String::new());
    }
    Ok(render_tree(&entries, now))
}

/// The last millisecond of the day of `date` (no time given): 23:59:59.999 local.
fn end_of_day(date: &str, start_of_day: i64) -> i64 {
    // The next day's midnight is computed from the date, not by adding 24 h,
    // so that daylight saving changes are respected.
    chrono::NaiveDate::parse_from_str(date.trim(), "%Y-%m-%d")
        .ok()
        .and_then(|d| d.succ_opt())
        .and_then(|d| parse_date(&d.format("%Y-%m-%d").to_string()).ok())
        .map(|(ms, _)| ms - 1)
        .unwrap_or(start_of_day + DAY_MS - 1)
}

/// Duration of an entry; a running timer (negative duration) counts until now.
fn entry_ms(entry: &Value, now: i64) -> (u64, bool) {
    let num = |k: &str| match entry.get(k) {
        Some(Value::String(s)) => s.parse::<i64>().unwrap_or(0),
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        _ => 0,
    };
    let duration = num("duration");
    if duration < 0 { ((now - num("start")).max(0) as u64, true) } else { (duration as u64, false) }
}

struct Group<T> {
    key: String,
    label: String,
    total: u64,
    items: Vec<T>,
}

fn group_mut<T>(groups: &mut Vec<Group<T>>, key: String, label: String) -> &mut Group<T> {
    let i = match groups.iter().position(|g| g.key == key) {
        Some(i) => i,
        None => {
            groups.push(Group { key, label, total: 0, items: Vec::new() });
            groups.len() - 1
        }
    };
    &mut groups[i]
}

/// list → task → user → entries, each level with its total, in the API order.
fn render_tree(entries: &[Value], now: i64) -> String {
    let mut lists: Vec<Group<Group<Group<String>>>> = Vec::new();
    let mut total = 0;
    for e in entries {
        let (ms, running) = entry_ms(e, now);
        total += ms;
        let s = |p: &str| e.pointer(p).and_then(Value::as_str).unwrap_or("").to_string();
        let list_id = id_string(e.pointer("/task_location/list_id"));
        let list_name =
            if s("/task_location/list_name").is_empty() { "No list".into() } else { s("/task_location/list_name") };
        let task_id = id_string(e.pointer("/task/id"));
        let task_name = if s("/task/name").is_empty() { "No task".into() } else { s("/task/name") };
        let user_id = id_string(e.pointer("/user/id"));
        let line = format!(
            "{} — {}{} — entry_id: {}{}",
            format_timestamp(e.get("start").unwrap_or(&Value::Null)).unwrap_or_default(),
            format_duration(ms),
            if running { " (running)" } else { "" },
            id_string(e.get("id")),
            match e.get("description").and_then(Value::as_str) {
                Some(d) if !d.trim().is_empty() => format!(" — {}", d.trim()),
                _ => String::new(),
            }
        );
        let list = group_mut(&mut lists, list_id.clone(), format!("{list_name} (list_id: {list_id})"));
        list.total += ms;
        let task = group_mut(&mut list.items, task_id.clone(), format!("{task_name} (task_id: {task_id})"));
        task.total += ms;
        let user = group_mut(&mut task.items, user_id.clone(), format!("{} (user_id: {user_id})", s("/user/username")));
        user.total += ms;
        user.items.push(line);
    }
    let mut out = String::new();
    for list in &lists {
        out.push_str(&format!("{} — {}\n", list.label, format_duration(list.total)));
        for task in &list.items {
            out.push_str(&format!("  {} — {}\n", task.label, format_duration(task.total)));
            for user in &task.items {
                out.push_str(&format!("    {} — {}\n", user.label, format_duration(user.total)));
                for line in &user.items {
                    out.push_str(&format!("      {line}\n"));
                }
            }
        }
    }
    out.push_str(&format!("Total: {}\n", format_duration(total)));
    out
}

pub fn add(ctx: &Ctx, task: &str, hours: f64, start: Option<&str>, description: Option<&str>) -> Result<String> {
    if !(hours > 0.0 && hours <= 24.0) {
        return Err(CliError::Usage("--hours must be greater than 0 and at most 24".into()));
    }
    let duration = (hours * 3_600_000.0).round() as i64;
    let task_id = resolve_internal_id(&ctx.api, &parse_task_ref(task)?)?;
    let start_ms = match start {
        Some(s) => parse_date(s)?.0,
        None => (ctx.api.now_ms)() as i64 - duration,
    };
    // start, end and duration go together: ClickUp keeps them consistent only then.
    let mut body = json!({ "tid": task_id, "start": start_ms, "end": start_ms + duration, "duration": duration });
    if let Some(d) = description.filter(|d| !d.trim().is_empty()) {
        body["description"] = json!(d);
    }
    let created = ctx.api.post("team/:team/time_entries", &body)?;
    if ctx.json() {
        return Ok(to_json(&created));
    }
    Ok(format!(
        "Booked {} on {} (entry_id: {})\n",
        format_duration(duration as u64),
        task_url(&task_id),
        id_string(created.pointer("/data/id"))
    ))
}

/// Starts the ClickUp timer on a task; refused while another timer runs.
pub fn start(ctx: &Ctx, task: &str, description: Option<&str>) -> Result<String> {
    if let Some(running) = running_timer(ctx)? {
        return Err(CliError::Usage(format!(
            "a timer is already running: {}; stop it first with `clickup-cli time stop`",
            entry_summary(&with_elapsed(ctx, &running))
        )));
    }
    let tid = resolve_internal_id(&ctx.api, &parse_task_ref(task)?)?;
    let mut body = json!({ "tid": tid });
    if let Some(d) = description.filter(|d| !d.trim().is_empty()) {
        body["description"] = json!(d);
    }
    let resp = ctx.api.post("team/:team/time_entries/start", &body)?;
    if ctx.json() {
        return Ok(to_json(&resp));
    }
    let data = resp.get("data").cloned().unwrap_or(Value::Null);
    Ok(format!(
        "Timer started on {} (task_id: {tid}) — entry_id: {}\n",
        data.pointer("/task/name").and_then(Value::as_str).unwrap_or(&tid),
        id_string(data.get("id"))
    ))
}

/// The running timer of the token's user, if any.
fn running_timer(ctx: &Ctx) -> Result<Option<Value>> {
    let data = ctx.api.get("team/:team/time_entries/current", &[])?;
    Ok(data.get("data").filter(|d| !d.is_null()).cloned())
}

/// A running entry with its elapsed time as duration (ClickUp gives `-start`).
fn with_elapsed(ctx: &Ctx, entry: &Value) -> Value {
    let mut e = entry.clone();
    let elapsed = ((ctx.api.now_ms)() as i64 - num(entry, "start")).max(0);
    e["duration"] = json!(elapsed);
    e
}

/// Stops the running timer.
pub fn stop(ctx: &Ctx) -> Result<String> {
    if running_timer(ctx)?.is_none() {
        return Err(CliError::NotFound("no timer is running".into()));
    }
    let resp = ctx.api.post("team/:team/time_entries/stop", &json!({}))?;
    if ctx.json() {
        return Ok(to_json(&resp));
    }
    let data = resp.get("data").cloned().unwrap_or(Value::Null);
    Ok(format!("Timer stopped: {} — entry_id: {}\n", entry_summary(&data), id_string(data.get("id"))))
}

/// The running timer, if any.
pub fn current(ctx: &Ctx) -> Result<String> {
    let running = running_timer(ctx)?;
    if ctx.json() {
        return Ok(to_json(&running.map(|e| with_elapsed(ctx, &e)).unwrap_or(Value::Null)));
    }
    let Some(entry) = running else {
        eprintln!("No timer running.");
        return Ok(String::new());
    };
    let e = with_elapsed(ctx, &entry);
    let summary = entry_summary(&e);
    Ok(format!("Timer running since {summary} — entry_id: {}\n", id_string(e.get("id"))))
}

#[derive(Debug, Default, Clone)]
pub struct EditArgs {
    pub entry: String,
    pub hours: Option<f64>,
    pub start: Option<String>,
    pub description: Option<String>,
    pub task: Option<String>,
}

/// Changes one of your time entries: start, end and duration are always sent together.
pub fn edit(ctx: &Ctx, args: &EditArgs) -> Result<String> {
    if args.hours.is_none() && args.start.is_none() && args.description.is_none() && args.task.is_none() {
        return Err(CliError::Usage("nothing to change: give --hours, --start, --description or --task".into()));
    }
    if let Some(h) = args.hours
        && !(h > 0.0 && h <= 24.0)
    {
        return Err(CliError::Usage("--hours must be greater than 0 and at most 24".into()));
    }
    let existing = own_entry(ctx, &args.entry, "updated")?;
    let start = match &args.start {
        Some(s) => parse_date(s)?.0,
        None => readable(&existing, "start", &args.entry)?,
    };
    let duration = match args.hours {
        Some(h) => (h * 3_600_000.0).round() as i64,
        None => readable(&existing, "duration", &args.entry)?,
    };
    let mut body = json!({ "start": start, "end": start + duration, "duration": duration });
    if let Some(d) = &args.description {
        body["description"] = json!(d);
    }
    if let Some(t) = &args.task {
        body["tid"] = json!(resolve_internal_id(&ctx.api, &parse_task_ref(t)?)?);
    }
    let resp = ctx.api.put(&format!("team/:team/time_entries/{}", args.entry.trim()), &body)?;
    if ctx.json() {
        return Ok(to_json(&resp));
    }
    let mut shown = existing.clone();
    shown["start"] = json!(start);
    shown["duration"] = json!(duration);
    if let Some(d) = &args.description {
        shown["description"] = json!(d);
    }
    if let Some(t) = &args.task {
        shown["task"] = json!({ "id": body["tid"], "name": t });
    }
    Ok(format!("Time entry {} updated: {}\n", args.entry.trim(), entry_summary(&shown)))
}

/// Deletes one of your time entries after `confirm` accepted it; prints what was deleted.
pub fn delete(ctx: &Ctx, entry: &str, confirm: &dyn Fn(&str) -> Result<()>) -> Result<String> {
    let existing = own_entry(ctx, entry, "deleted")?;
    confirm(&format!(
        "Delete time entry {} ({} on {})?",
        entry.trim(),
        format_duration(num(&existing, "duration").max(0) as u64),
        existing.pointer("/task/name").and_then(Value::as_str).unwrap_or("no task")
    ))?;
    ctx.api.delete(&format!("team/:team/time_entries/{}", entry.trim()))?;
    if ctx.json() {
        return Ok(to_json(&existing));
    }
    Ok(format!("Time entry {} deleted: {}\n", entry.trim(), entry_summary(&existing)))
}

/// A positive number of the entry, or an error: start, end and duration are always sent together.
fn readable(entry: &Value, k: &str, id: &str) -> Result<i64> {
    let n = num(entry, k);
    if n > 0 {
        Ok(n)
    } else {
        Err(CliError::Other(format!(
            "time entry {} has no readable {k}: give it explicitly (--{}); nothing was changed",
            id.trim(),
            if k == "start" { "start" } else { "hours" }
        )))
    }
}

fn num(v: &Value, k: &str) -> i64 {
    match v.get(k) {
        Some(Value::String(s)) => s.parse().unwrap_or(0),
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        _ => 0,
    }
}

/// `start — duration — task (task_id) — description`
fn entry_summary(e: &Value) -> String {
    let mut out = format!(
        "{} — {} — {} (task_id: {})",
        format_timestamp(e.get("start").unwrap_or(&Value::Null)).unwrap_or_default(),
        format_duration(num(e, "duration").max(0) as u64),
        e.pointer("/task/name").and_then(Value::as_str).unwrap_or("no task"),
        id_string(e.pointer("/task/id"))
    );
    if let Some(d) = e.get("description").and_then(Value::as_str).filter(|d| !d.trim().is_empty()) {
        out.push_str(&format!(" — {}", d.trim()));
    }
    out
}

/// A time entry of the token's user that is not a running timer.
fn own_entry(ctx: &Ctx, entry: &str, action: &str) -> Result<Value> {
    // GET answers 200 with {"data": null} for an unknown or deleted id.
    let data = ctx.api.get(&format!("team/:team/time_entries/{}", entry.trim()), &[])?;
    let Some(existing) = data.get("data").filter(|d| !d.is_null()).cloned() else {
        return Err(CliError::NotFound(format!("time entry {} not found (see clickup-cli time list)", entry.trim())));
    };
    let me = current_user(&ctx.api, &ctx.cache, ctx.refresh)?;
    let owner = id_string(existing.pointer("/user/id"));
    if owner != me.id.to_string() {
        return Err(CliError::Usage(format!(
            "time entry {} belongs to {} (user_id: {owner}), not to you (user_id: {}): only your own entries can be {action}",
            entry.trim(),
            existing.pointer("/user/username").and_then(Value::as_str).unwrap_or("someone else"),
            me.id
        )));
    }
    if num(&existing, "duration") < 0 {
        return Err(CliError::Usage(format!(
            "time entry {} is a running timer: stop it before it can be {action}",
            entry.trim()
        )));
    }
    Ok(existing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{Method, testing::FakeTransport};
    use crate::commands::testing::ctx;
    use crate::output::OutputFormat;

    // FakeTransport's clock: 1_800_000_000_000 ms.
    const NOW: i64 = 1_800_000_000_000;

    fn query_param(url: &str, key: &str) -> Option<String> {
        url.split_once('?')?.1.split('&').find_map(|kv| kv.strip_prefix(&format!("{key}=")).map(str::to_string))
    }

    #[test]
    fn add_sends_start_end_duration() {
        let fake = FakeTransport::new();
        fake.on(Method::Post, "/team/9999999/time_entries", 200, r#"{"data":{"id":"4500000000001"}}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = add(&ctx, "86abc1234", 1.5, Some("2026-12-18 09:00"), Some("Review")).unwrap();
        let body = &fake.bodies(Method::Post)[0];
        let start = parse_date("2026-12-18 09:00").unwrap().0;
        assert_eq!(body["tid"], "86abc1234");
        assert_eq!(body["duration"], 5_400_000);
        assert_eq!(body["start"], start);
        assert_eq!(body["end"], start + 5_400_000);
        assert_eq!(body["description"], "Review");
        assert_eq!(out, "Booked 1h 30m on https://app.clickup.com/t/86abc1234 (entry_id: 4500000000001)\n");
    }

    #[test]
    fn add_default_start_is_now_minus_duration() {
        let fake = FakeTransport::new();
        fake.on(Method::Post, "/time_entries", 200, r#"{"data":{"id":"1"}}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        add(&ctx, "86abc1234", 2.0, None, None).unwrap();
        let body = &fake.bodies(Method::Post)[0];
        assert_eq!(body["end"], NOW);
        assert_eq!(body["start"], NOW - 7_200_000);
        assert!(body.get("description").is_none());
    }

    #[test]
    fn add_refuses_bad_hours() {
        let (ctx, _d) = ctx(&FakeTransport::new(), OutputFormat::Text);
        assert!(matches!(add(&ctx, "86abc1234", 0.0, None, None), Err(CliError::Usage(_))));
        assert!(matches!(add(&ctx, "86abc1234", 25.0, None, None), Err(CliError::Usage(_))));
    }

    #[test]
    fn list_default_window_30_days() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/team/9999999/time_entries", 200, r#"{"data":[]}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        list(&ctx, &ListArgs::default()).unwrap();
        let url = fake.requests()[0].url.clone();
        assert_eq!(query_param(&url, "start_date").unwrap(), (NOW - 30 * DAY_MS).to_string());
        assert_eq!(query_param(&url, "end_date").unwrap(), NOW.to_string());
        assert!(query_param(&url, "assignee").is_none());
        assert_eq!(query_param(&url, "include_location_names").as_deref(), Some("true"));
    }

    #[test]
    fn list_end_date_includes_the_whole_day() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/time_entries", 200, r#"{"data":[]}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let args = ListArgs { start: Some("2026-12-01".into()), end: Some("2026-12-18".into()), ..Default::default() };
        list(&ctx, &args).unwrap();
        let url = fake.requests()[0].url.clone();
        assert_eq!(query_param(&url, "start_date").unwrap(), parse_date("2026-12-01").unwrap().0.to_string());
        assert_eq!(query_param(&url, "end_date").unwrap(), (parse_date("2026-12-19").unwrap().0 - 1).to_string());
    }

    #[test]
    fn list_groups_and_totals() {
        let entries = json!({"data": [
            {"id": "e1", "task": {"id": "t1", "name": "Task one"}, "task_location": {"list_id": "l1", "list_name": "Sprint"},
             "user": {"id": 11, "username": "Jean"}, "start": "1765000000000", "duration": "3600000", "description": "dev"},
            {"id": "e2", "task": {"id": "t1", "name": "Task one"}, "task_location": {"list_id": "l1", "list_name": "Sprint"},
             "user": {"id": 11, "username": "Jean"}, "start": "1765100000000", "duration": "1800000", "description": ""},
            {"id": "e3", "task": {"id": "t2", "name": "Task two"}, "task_location": {"list_id": "l1", "list_name": "Sprint"},
             "user": {"id": 12, "username": "Jane"}, "start": "1765200000000", "duration": "900000"}
        ]});
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/time_entries", 200, &entries.to_string());
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = list(&ctx, &ListArgs::default()).unwrap();
        let expected_start = format_timestamp(&json!("1765000000000")).unwrap();
        for line in [
            "Sprint (list_id: l1) — 1h 45m\n",
            "  Task one (task_id: t1) — 1h 30m\n",
            "    Jean (user_id: 11) — 1h 30m\n",
            &format!("      {expected_start} — 1h 00m — entry_id: e1 — dev\n"),
            "  Task two (task_id: t2) — 0h 15m\n",
            "Total: 1h 45m\n",
        ] {
            assert!(out.contains(line), "missing {line:?} in\n{out}");
        }
    }

    #[test]
    fn all_users_sends_member_ids() {
        let fake = FakeTransport::new();
        fake.on(
            Method::Get,
            "/v2/team",
            200,
            r#"{"teams":[{"id":"9999999","members":[{"user":{"id":11}},{"user":{"id":12}}]}]}"#,
        );
        fake.on(Method::Get, "/time_entries", 200, r#"{"data":[]}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        list(&ctx, &ListArgs { all_users: true, ..Default::default() }).unwrap();
        let url = fake.requests()[1].url.clone();
        assert_eq!(query_param(&url, "assignee").as_deref(), Some("11%2C12"));
    }

    #[test]
    fn task_filter_covers_all_time() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/PROJ-1?custom_task_ids=true", 200, r#"{"id":"86abc0001"}"#);
        fake.on(Method::Get, "/time_entries", 200, r#"{"data":[]}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        list(&ctx, &ListArgs { task: Some("PROJ-1".into()), ..Default::default() }).unwrap();
        let url = fake.requests()[1].url.clone();
        assert_eq!(query_param(&url, "task_id").as_deref(), Some("86abc0001"));
        assert_eq!(query_param(&url, "start_date").as_deref(), Some("0"));
    }

    fn entry(user: u64, duration: i64) -> String {
        json!({"data": {"id": "77", "user": {"id": user, "username": "Me"}, "start": "1799990000000",
                        "duration": duration.to_string(), "description": "dev", "task": {"id": "86abc1234", "name": "T"}}})
        .to_string()
    }

    fn fake_for(user: u64, duration: i64) -> FakeTransport {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/v2/user", 200, r#"{"user":{"id":42,"username":"Me"}}"#);
        fake.on(Method::Get, "/team/9999999/time_entries/77", 200, &entry(user, duration));
        fake
    }

    #[test]
    fn edit_keeps_start_and_recomputes_end() {
        let fake = fake_for(42, 3_600_000);
        fake.on(Method::Put, "/team/9999999/time_entries/77", 200, "{}");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = edit(&ctx, &EditArgs { entry: "77".into(), hours: Some(0.5), ..Default::default() }).unwrap();
        assert_eq!(
            fake.bodies(Method::Put)[0],
            json!({"start": 1_799_990_000_000_i64, "end": 1_799_991_800_000_i64, "duration": 1_800_000})
        );
        assert!(out.starts_with("Time entry 77 updated: "), "{out}");
    }

    #[test]
    fn edit_moves_to_another_task() {
        let fake = fake_for(42, 3_600_000);
        fake.on(Method::Get, "/task/PROJ-2?custom_task_ids=true", 200, r#"{"id":"86abc2222"}"#);
        fake.on(Method::Put, "/time_entries/77", 200, "{}");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let a = EditArgs {
            entry: "77".into(),
            task: Some("PROJ-2".into()),
            description: Some("".into()),
            ..Default::default()
        };
        edit(&ctx, &a).unwrap();
        let body = &fake.bodies(Method::Put)[0];
        assert_eq!(body["tid"], "86abc2222");
        assert_eq!(body["description"], "");
        assert_eq!(body["duration"], 3_600_000);
    }

    #[test]
    fn edit_refuses_others_running_and_nothing() {
        let (ctx, _d) = ctx(&FakeTransport::new(), OutputFormat::Text);
        assert!(matches!(edit(&ctx, &EditArgs { entry: "77".into(), ..Default::default() }), Err(CliError::Usage(_))));

        let fake = fake_for(7, 3_600_000);
        let (ctx, _d) = crate::commands::testing::ctx(&fake, OutputFormat::Text);
        let err = edit(&ctx, &EditArgs { entry: "77".into(), hours: Some(1.0), ..Default::default() }).unwrap_err();
        assert!(err.to_string().contains("belongs to Me (user_id: 7)"), "{err}");

        let fake = fake_for(42, -1_799_990_000_000);
        let (ctx, _d) = crate::commands::testing::ctx(&fake, OutputFormat::Text);
        let err = edit(&ctx, &EditArgs { entry: "77".into(), hours: Some(1.0), ..Default::default() }).unwrap_err();
        assert!(err.to_string().contains("running timer"), "{err}");
    }

    #[test]
    fn edit_refuses_an_unreadable_entry() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/v2/user", 200, r#"{"user":{"id":42,"username":"Me"}}"#);
        fake.on(Method::Get, "/time_entries/77", 200, r#"{"data":{"id":"77","user":{"id":42},"duration":"3600000"}}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let err = edit(&ctx, &EditArgs { entry: "77".into(), description: Some("x".into()), ..Default::default() })
            .unwrap_err();
        assert!(err.to_string().contains("no readable start"), "{err}");
        assert!(fake.requests().iter().all(|r| r.method != Method::Put));
    }

    #[test]
    fn unknown_entry_is_not_found() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/time_entries/77", 200, r#"{"data":null}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        assert_eq!(delete(&ctx, "77", &|_| Ok(())).unwrap_err().exit_code(), 4);
    }

    #[test]
    fn delete_confirms_and_echoes() {
        let fake = fake_for(42, 3_600_000);
        fake.on(Method::Delete, "/team/9999999/time_entries/77", 200, "{}");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = delete(&ctx, "77", &|what| {
            assert!(what.contains("1h 00m on T"), "{what}");
            Ok(())
        })
        .unwrap();
        assert!(out.starts_with("Time entry 77 deleted: "), "{out}");
        assert!(out.contains("1h 00m — T (task_id: 86abc1234) — dev"), "{out}");
    }

    const RUNNING: &str = r#"{"data":{"id":"88","start":"1799996400000","duration":"-1799996400000","description":"dev",
        "user":{"id":42},"task":{"id":"86abc1234","name":"T"}}}"#;

    #[test]
    fn start_sends_the_task() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/time_entries/current", 200, r#"{"data":null}"#);
        fake.on(Method::Get, "/task/PROJ-1?custom_task_ids=true", 200, r#"{"id":"86abc1234"}"#);
        fake.on(Method::Post, "/team/9999999/time_entries/start", 200, RUNNING);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = start(&ctx, "PROJ-1", Some("dev")).unwrap();
        assert_eq!(fake.bodies(Method::Post)[0], json!({"tid": "86abc1234", "description": "dev"}));
        assert!(out.starts_with("Timer started on T (task_id: 86abc1234)"), "{out}");
    }

    #[test]
    fn start_refused_while_a_timer_runs() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/time_entries/current", 200, RUNNING);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let err = start(&ctx, "86abc1234", None).unwrap_err();
        assert_eq!(err.exit_code(), 2);
        assert!(err.to_string().contains("1h 00m"), "elapsed time shown: {err}");
        assert!(err.to_string().contains("time stop"), "{err}");
    }

    #[test]
    fn stop_prints_the_entry() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/time_entries/current", 200, RUNNING);
        fake.on(
            Method::Post,
            "/team/9999999/time_entries/stop",
            200,
            r#"{"data":{"id":"88","start":"1799996400000","duration":"3600000","task":{"id":"86abc1234","name":"T"}}}"#,
        );
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = stop(&ctx).unwrap();
        assert!(out.starts_with("Timer stopped: ") && out.contains("1h 00m — T (task_id: 86abc1234)"), "{out}");
    }

    #[test]
    fn stop_without_timer_is_not_found() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/time_entries/current", 200, r#"{"data":null}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        assert_eq!(stop(&ctx).unwrap_err().exit_code(), 4);
    }

    #[test]
    fn current_shows_elapsed_time() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/time_entries/current", 200, RUNNING);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = current(&ctx).unwrap();
        assert!(out.contains("1h 00m — T (task_id: 86abc1234) — dev"), "{out}");
        assert!(out.starts_with("Timer running since "), "{out}");

        let fake = FakeTransport::new();
        fake.on(Method::Get, "/time_entries/current", 200, r#"{"data":null}"#);
        let (ctx, _d) = crate::commands::testing::ctx(&fake, OutputFormat::Text);
        assert_eq!(current(&ctx).unwrap(), "");
    }
}
