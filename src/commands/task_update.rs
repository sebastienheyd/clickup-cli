//! `clickup-cli task update`.

use super::task_create::{add_tags, parse_points, parse_priority, set_date};
use super::{Ctx, to_json};
use crate::client::encode;
use crate::dates::parse_duration_ms;
use crate::error::{CliError, Result};
use crate::ids::{parse_task_ref, resolve_internal_id, task_url};
use crate::members::id_string;
use serde_json::{Map, Value, json};

#[derive(Debug, Default, Clone)]
pub struct UpdateArgs {
    pub task: String,
    pub name: Option<String>,
    pub status: Option<String>,
    pub priority: Option<String>,
    pub due: Option<String>,
    pub start: Option<String>,
    pub estimate: Option<String>,
    pub points: Option<String>,
    /// Replaces the tags of the task (empty: tags untouched).
    pub tags: Vec<String>,
    pub parent: Option<String>,
    /// Replaces the description.
    pub body: Option<String>,
    /// Appended to the description as a dated edit.
    pub append: Option<String>,
    pub add_assignees: Vec<u64>,
    pub remove_assignees: Vec<u64>,
    pub waiting_on: Vec<String>,
    pub blocking: Vec<String>,
    pub links: Vec<String>,
    /// `due`, `start`, `points` or `estimate`.
    pub clear: Vec<String>,
    /// `Name=value` custom fields to set.
    pub fields: Vec<String>,
    /// Custom fields to empty, by name or id.
    pub clear_fields: Vec<String>,
}

/// Updates a task; returns what goes to stdout and to stderr. `today` is the
/// `YYYY-MM-DD` date of an appended edit.
pub fn update(ctx: &Ctx, args: &UpdateArgs, today: &str) -> Result<(String, String)> {
    if args.body.is_some() && args.append.is_some() {
        return Err(CliError::Usage("--body/--body-file and --append/--append-file cannot be used together".into()));
    }
    for c in &args.clear {
        let conflict = match c.as_str() {
            "due" => args.due.is_some(),
            "start" => args.start.is_some(),
            "points" => args.points.is_some(),
            "estimate" => args.estimate.is_some(),
            other => return Err(CliError::Usage(format!("cannot clear {other}: use due, start, points or estimate"))),
        };
        if conflict {
            return Err(CliError::Usage(format!("--clear {c} conflicts with --{c}")));
        }
    }
    let nothing = args.name.is_none()
        && args.status.is_none()
        && args.priority.is_none()
        && args.due.is_none()
        && args.start.is_none()
        && args.estimate.is_none()
        && args.points.is_none()
        && args.tags.is_empty()
        && args.parent.is_none()
        && args.body.is_none()
        && args.append.is_none()
        && args.add_assignees.is_empty()
        && args.remove_assignees.is_empty()
        && args.waiting_on.is_empty()
        && args.blocking.is_empty()
        && args.links.is_empty()
        && args.clear.is_empty()
        && args.fields.is_empty()
        && args.clear_fields.is_empty();
    if nothing {
        return Err(CliError::Usage("nothing to update: give at least one option".into()));
    }

    let task_ref = parse_task_ref(&args.task)?;
    let (path, mut query) = task_ref.path_and_query(ctx.api.team_id());
    query.push(("include_markdown_description", "true".into()));
    let task = ctx.api.get(&path, &query)?;
    let id = id_string(task.get("id"));
    // Custom fields are checked before anything is written.
    let task_fields = task.get("custom_fields").and_then(Value::as_array).cloned().unwrap_or_default();
    let field_changes = crate::fields::resolve_changes(&task_fields, &args.fields, &args.clear_fields, &|| {
        crate::members::team_members(&ctx.api, &ctx.cache, ctx.refresh)
    })?;
    let fields_label = crate::fields::changes_label(&field_changes);
    let mut changed: Vec<&str> = Vec::new();
    let mut stderr = String::new();

    let mut body = Map::new();
    if let Some(v) = &args.name {
        body.insert("name".into(), json!(v));
        changed.push("name");
    }
    if let Some(v) = &args.status {
        body.insert("status".into(), json!(v));
        changed.push("status");
    }
    if let Some(v) = &args.priority {
        body.insert("priority".into(), json!(parse_priority(v)?));
        changed.push("priority");
    }
    if let Some(v) = &args.due {
        set_date(&mut body, "due_date", v)?;
        changed.push("due_date");
    }
    if let Some(v) = &args.start {
        set_date(&mut body, "start_date", v)?;
        changed.push("start_date");
    }
    if let Some(v) = &args.estimate {
        body.insert("time_estimate".into(), json!(parse_duration_ms(v)?));
        changed.push("time_estimate");
    }
    if let Some(v) = &args.points {
        body.insert("points".into(), parse_points(v)?);
        changed.push("points");
    }
    for c in &args.clear {
        // The API clears dates and points with null but ignores a null estimate.
        match c.as_str() {
            "due" => body.insert("due_date".into(), Value::Null),
            "start" => body.insert("start_date".into(), Value::Null),
            "points" => body.insert("points".into(), Value::Null),
            _ => body.insert("time_estimate".into(), json!(0)),
        };
        changed.push(match c.as_str() {
            "due" => "due_date (cleared)",
            "start" => "start_date (cleared)",
            "points" => "points (cleared)",
            _ => "time_estimate (cleared)",
        });
    }
    if let Some(parent) = &args.parent {
        body.insert("parent".into(), json!(resolve_internal_id(&ctx.api, &parse_task_ref(parent)?)?));
        changed.push("parent");
    }
    let current = task.get("markdown_description").and_then(Value::as_str).unwrap_or("");
    if let Some(new) = &args.body {
        stderr.push_str(&format!(
            "Previous description:\n{}\n",
            if current.trim().is_empty() { "(empty)" } else { current.trim_end() }
        ));
        body.insert("markdown_description".into(), json!(new));
        changed.push("description");
    } else if let Some(more) = &args.append {
        let separator = if current.trim().is_empty() { "" } else { "\n\n---\n" };
        body.insert("markdown_description".into(), json!(format!("{current}{separator}**Edit ({today}):** {more}")));
        changed.push("description (appended)");
    }
    if !args.add_assignees.is_empty() || !args.remove_assignees.is_empty() {
        // The API needs both keys, even when one is empty.
        body.insert("assignees".into(), json!({ "add": args.add_assignees, "rem": args.remove_assignees }));
        changed.push("assignees");
    }

    // Every id is resolved before the first write: a mistyped one changes nothing.
    let resolve = |list: &[String]| -> Result<Vec<String>> {
        list.iter().map(|t| resolve_internal_id(&ctx.api, &parse_task_ref(t)?)).collect()
    };
    let wanted_waiting_on = resolve(&args.waiting_on)?;
    let wanted_blocking = resolve(&args.blocking)?;
    let wanted_links = resolve(&args.links)?;

    // The fields first: a refused value (unknown status...) leaves tags and relations alone.
    let updated = if body.is_empty() { None } else { Some(ctx.api.put(&format!("task/{id}"), &Value::Object(body))?) };
    let mut warnings: Vec<String> = Vec::new();
    if !field_changes.is_empty() {
        warnings.extend(crate::fields::apply_changes(&ctx.api, &id, &field_changes));
        changed.push(&fields_label);
    }
    if !args.tags.is_empty() {
        let current: Vec<String> = task
            .get("tags")
            .and_then(Value::as_array)
            .map(|t| t.iter().filter_map(|t| t.get("name").and_then(Value::as_str).map(str::to_string)).collect())
            .unwrap_or_default();
        for tag in current.iter().filter(|t| !args.tags.contains(t)) {
            if let Err(e) = ctx.api.delete(&format!("task/{id}/tag/{}", encode(tag))) {
                warnings.push(format!("could not remove tag {tag}: {e}"));
            }
        }
        let to_add: Vec<String> = args.tags.iter().filter(|t| !current.contains(t)).cloned().collect();
        warnings.extend(add_tags(ctx, &id, &to_add));
        changed.push("tags");
    }
    let deps = task.get("dependencies").and_then(Value::as_array).cloned().unwrap_or_default();
    let field = |v: &Value, k: &str| id_string(v.get(k));
    if !args.waiting_on.is_empty() {
        let wanted = &wanted_waiting_on;
        let current: Vec<String> =
            deps.iter().filter(|d| field(d, "task_id") == id).map(|d| field(d, "depends_on")).collect();
        for other in wanted.iter().filter(|w| !current.contains(w)) {
            warn(
                &mut warnings,
                ctx.api.post(&format!("task/{id}/dependency"), &json!({ "depends_on": other, "dependency_type": 1 })),
            );
        }
        for other in current.iter().filter(|c| !wanted.contains(c)) {
            let path = format!("task/{id}/dependency?depends_on={}", encode(other));
            warn(&mut warnings, ctx.api.delete(&path));
        }
        changed.push("waiting_on");
    }
    if !args.blocking.is_empty() {
        let wanted = &wanted_blocking;
        let current: Vec<String> =
            deps.iter().filter(|d| field(d, "depends_on") == id).map(|d| field(d, "task_id")).collect();
        // A task blocked by this one depends on it.
        for other in wanted.iter().filter(|w| !current.contains(w)) {
            warn(
                &mut warnings,
                ctx.api.post(&format!("task/{other}/dependency"), &json!({ "depends_on": id, "dependency_type": 1 })),
            );
        }
        for other in current.iter().filter(|c| !wanted.contains(c)) {
            let path = format!("task/{other}/dependency?depends_on={}", encode(&id));
            warn(&mut warnings, ctx.api.delete(&path));
        }
        changed.push("blocking");
    }
    if !args.links.is_empty() {
        let wanted = &wanted_links;
        let current: Vec<String> = task
            .get("linked_tasks")
            .and_then(Value::as_array)
            .map(|l| {
                l.iter()
                    .map(|l| if field(l, "task_id") == id { field(l, "link_id") } else { field(l, "task_id") })
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        for other in wanted.iter().filter(|w| !current.contains(w)) {
            warn(&mut warnings, ctx.api.post(&format!("task/{id}/link/{other}"), &json!({})));
        }
        for other in current.iter().filter(|c| !wanted.contains(c)) {
            warn(&mut warnings, ctx.api.delete(&format!("task/{id}/link/{other}")));
        }
        changed.push("linked_tasks");
    }

    for w in &warnings {
        stderr.push_str(&format!("warning: {w}\n"));
    }
    if ctx.json() {
        // The PUT answer does not reflect tags and relations changed by other calls.
        let relations = !args.tags.is_empty()
            || !args.waiting_on.is_empty()
            || !args.blocking.is_empty()
            || !args.links.is_empty()
            || !field_changes.is_empty();
        let fresh = match updated {
            Some(u) if !relations && !u.is_null() => u,
            // The update is done: a failed read-back is a warning, not an error.
            other => ctx.api.get(&format!("task/{id}"), &[]).unwrap_or_else(|e| {
                stderr.push_str(&format!("warning: the task was updated but could not be read back: {e}\n"));
                other.filter(|u| !u.is_null()).unwrap_or_else(|| json!({ "id": id }))
            }),
        };
        return Ok((to_json(&fresh), stderr));
    }
    let shown = task.get("custom_id").and_then(Value::as_str).filter(|c| !c.is_empty()).unwrap_or(&id);
    let url = task.get("url").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| task_url(&id));
    Ok((format!("Updated {shown} — {url}\nchanged: {}\n", changed.join(", ")), stderr))
}

fn warn(warnings: &mut Vec<String>, r: Result<Value>) {
    if let Err(e) = r {
        warnings.push(e.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{Method, testing::FakeTransport};
    use crate::commands::testing::ctx;
    use crate::output::OutputFormat;

    fn task(description: &str) -> String {
        json!({
            "id": "86abc1234", "custom_id": "PROJ-12", "name": "T", "url": "https://app.clickup.com/t/86abc1234",
            "markdown_description": description,
            "tags": [{"name": "a"}, {"name": "b"}],
            "dependencies": [{"task_id": "86abc1234", "depends_on": "86abc3333"}],
            "linked_tasks": []
        })
        .to_string()
    }

    fn args() -> UpdateArgs {
        UpdateArgs { task: "86abc1234".into(), ..Default::default() }
    }

    fn fake_with_task(description: &str) -> FakeTransport {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/86abc1234?include_markdown_description=true", 200, &task(description));
        fake
    }

    fn fake_with_fields() -> FakeTransport {
        let fake = FakeTransport::new();
        let task = json!({"id": "86abc1234", "name": "T", "custom_fields": [
            {"id": "f-drop", "name": "Sub-project", "type": "drop_down",
             "type_config": {"options": [{"id": "o1", "name": "Billing", "orderindex": 0}]}},
            {"id": "f-text", "name": "Notes", "type": "text", "type_config": {}, "value": "old"}]});
        fake.on(Method::Get, "/task/86abc1234?include_markdown_description=true", 200, &task.to_string());
        fake
    }

    #[test]
    fn sets_and_clears_custom_fields() {
        let fake = fake_with_fields();
        fake.on(Method::Post, "/task/86abc1234/field/f-drop", 200, "{}");
        fake.on(Method::Delete, "/task/86abc1234/field/f-text", 200, "{}");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = args();
        a.fields = vec!["sub-project=billing".into()];
        a.clear_fields = vec!["Notes".into()];
        let (out, err) = update(&ctx, &a, "2026-12-18").unwrap();
        assert_eq!(fake.bodies(Method::Post), vec![json!({"value": "o1"})]);
        assert!(out.contains("changed: custom fields (Sub-project, Notes)"), "{out}");
        assert_eq!(err, "");
    }

    #[test]
    fn json_is_read_back_after_field_changes() {
        let fake = fake_with_fields();
        fake.on(Method::Put, "/task/86abc1234", 200, r#"{"id":"86abc1234","name":"New","custom_fields":[]}"#);
        fake.on(Method::Post, "/task/86abc1234/field/f-drop", 200, "{}");
        fake.on(
            Method::Get,
            "/v2/task/86abc1234",
            200,
            r#"{"id":"86abc1234","custom_fields":[{"id":"f-drop","value":0}]}"#,
        );
        let (ctx, _d) = ctx(&fake, OutputFormat::Json);
        let mut a = args();
        a.name = Some("New".into());
        a.fields = vec!["Sub-project=Billing".into()];
        let (out, _) = update(&ctx, &a, "2026-12-18").unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["custom_fields"][0]["value"], 0, "{out}");
    }

    #[test]
    fn unknown_field_value_writes_nothing() {
        let fake = fake_with_fields();
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = args();
        a.name = Some("New name".into());
        a.fields = vec!["Sub-project=Nope".into()];
        assert!(matches!(update(&ctx, &a, "2026-12-18"), Err(CliError::Usage(_))));
        assert!(fake.requests().iter().all(|r| r.method == Method::Get));
    }

    #[test]
    fn body_and_append_are_exclusive() {
        let (ctx, _d) = ctx(&FakeTransport::new(), OutputFormat::Text);
        let mut a = args();
        a.body = Some("x".into());
        a.append = Some("y".into());
        assert!(matches!(update(&ctx, &a, "2026-12-18"), Err(CliError::Usage(_))));
    }

    #[test]
    fn replace_echoes_previous_description_on_stderr() {
        let fake = fake_with_task("Old text");
        fake.on(Method::Put, "/task/86abc1234", 200, &task("New text"));
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = args();
        a.body = Some("New text".into());
        let (out, err) = update(&ctx, &a, "2026-12-18").unwrap();
        assert_eq!(err, "Previous description:\nOld text\n");
        assert_eq!(fake.bodies(Method::Put)[0], json!({"markdown_description": "New text"}));
        assert_eq!(out, "Updated PROJ-12 — https://app.clickup.com/t/86abc1234\nchanged: description\n");
    }

    #[test]
    fn append_adds_dated_block() {
        let fake = fake_with_task("Old text");
        fake.on(Method::Put, "/task/86abc1234", 200, "{}");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = args();
        a.append = Some("More".into());
        update(&ctx, &a, "2026-12-18").unwrap();
        assert_eq!(fake.bodies(Method::Put)[0]["markdown_description"], "Old text\n\n---\n**Edit (2026-12-18):** More");

        let fake = fake_with_task("");
        fake.on(Method::Put, "/task/86abc1234", 200, "{}");
        let (ctx2, _d2) = crate::commands::testing::ctx(&fake, OutputFormat::Text);
        update(&ctx2, &a, "2026-12-18").unwrap();
        assert_eq!(fake.bodies(Method::Put)[0]["markdown_description"], "**Edit (2026-12-18):** More");
    }

    #[test]
    fn clear_estimate_sends_zero() {
        let fake = fake_with_task("");
        fake.on(Method::Put, "/task/86abc1234", 200, "{}");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = args();
        a.clear = vec!["estimate".into()];
        update(&ctx, &a, "2026-12-18").unwrap();
        assert_eq!(fake.bodies(Method::Put)[0], json!({"time_estimate": 0}));
    }

    #[test]
    fn clear_due_sends_null() {
        let fake = fake_with_task("");
        fake.on(Method::Put, "/task/86abc1234", 200, "{}");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = args();
        a.clear = vec!["due".into(), "start".into(), "points".into()];
        update(&ctx, &a, "2026-12-18").unwrap();
        assert_eq!(fake.bodies(Method::Put)[0], json!({"due_date": null, "start_date": null, "points": null}));
    }

    #[test]
    fn clear_conflicts_and_unknown() {
        let (ctx, _d) = ctx(&FakeTransport::new(), OutputFormat::Text);
        let mut a = args();
        a.clear = vec!["due".into()];
        a.due = Some("2026-12-18".into());
        assert!(matches!(update(&ctx, &a, "2026-12-18"), Err(CliError::Usage(_))));
        let mut a = args();
        a.clear = vec!["name".into()];
        assert!(matches!(update(&ctx, &a, "2026-12-18"), Err(CliError::Usage(_))));
    }

    #[test]
    fn assignees_always_send_add_and_rem() {
        let fake = fake_with_task("");
        fake.on(Method::Put, "/task/86abc1234", 200, "{}");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = args();
        a.add_assignees = vec![42];
        update(&ctx, &a, "2026-12-18").unwrap();
        assert_eq!(fake.bodies(Method::Put)[0], json!({"assignees": {"add": [42], "rem": []}}));
    }

    #[test]
    fn tags_diff() {
        let fake = fake_with_task("");
        fake.on(Method::Delete, "/task/86abc1234/tag/a", 200, "{}");
        fake.on(Method::Post, "/task/86abc1234/tag/c", 200, "{}");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = args();
        a.tags = vec!["b".into(), "c".into()];
        let (out, _) = update(&ctx, &a, "2026-12-18").unwrap();
        let reqs = fake.requests();
        assert_eq!(reqs.len(), 3, "{reqs:?}");
        assert!(reqs.iter().all(|r| r.method != Method::Put));
        assert!(out.contains("changed: tags"));
    }

    #[test]
    fn dependencies_replace_same_kind() {
        let fake = fake_with_task("");
        fake.on(Method::Get, "/task/PROJ-4?custom_task_ids=true", 200, r#"{"id":"86abc4444"}"#);
        fake.on(Method::Post, "/task/86abc1234/dependency", 200, "{}");
        fake.on(Method::Delete, "/task/86abc1234/dependency?depends_on=86abc3333", 200, "{}");
        fake.on(Method::Post, "/task/86abc5555/dependency", 200, "{}");
        fake.on(Method::Post, "/task/86abc1234/link/86abc6666", 200, "{}");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = args();
        a.waiting_on = vec!["PROJ-4".into()];
        a.blocking = vec!["86abc5555".into()];
        a.links = vec!["86abc6666".into()];
        update(&ctx, &a, "2026-12-18").unwrap();
        let posts = fake.bodies(Method::Post);
        assert_eq!(posts[0], json!({"depends_on": "86abc4444", "dependency_type": 1}));
        assert_eq!(posts[1], json!({"depends_on": "86abc1234", "dependency_type": 1}));
    }

    #[test]
    fn unknown_relation_writes_nothing() {
        let fake = fake_with_task("");
        fake.on(Method::Get, "/task/PROJ-9999?custom_task_ids=true", 404, r#"{"err":"Task not found"}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = args();
        a.tags = vec!["c".into()];
        a.links = vec!["PROJ-9999".into()];
        assert!(update(&ctx, &a, "2026-12-18").is_err());
        assert!(fake.requests().iter().all(|r| r.method == Method::Get), "{:?}", fake.requests());
    }

    #[test]
    fn failed_put_writes_no_tags() {
        let fake = fake_with_task("");
        fake.on(Method::Put, "/task/86abc1234", 400, r#"{"err":"Status not found","ECODE":"ITEM_015"}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = args();
        a.status = Some("nope".into());
        a.tags = vec!["c".into()];
        assert!(update(&ctx, &a, "2026-12-18").is_err());
        assert!(fake.requests().iter().all(|r| r.method != Method::Post && r.method != Method::Delete));
    }

    #[test]
    fn json_refetch_failure_keeps_previous_description() {
        let fake = fake_with_task("Old text");
        fake.on(Method::Put, "/task/86abc1234", 200, "{}");
        fake.on(Method::Post, "/task/86abc1234/tag/c", 200, "{}");
        fake.on(Method::Delete, "/tag/", 200, "{}");
        fake.on(Method::Delete, "/tag/", 200, "{}");
        fake.on(Method::Get, "/task/86abc1234", 500, r#"{"err":"boom"}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Json);
        let mut a = args();
        a.body = Some("New".into());
        a.tags = vec!["c".into()];
        let (_, err) = update(&ctx, &a, "2026-12-18").unwrap();
        assert!(err.contains("Previous description:\nOld text"), "{err}");
        assert!(err.contains("warning:"), "{err}");
    }

    #[test]
    fn nothing_to_do_is_usage() {
        let (ctx, _d) = ctx(&FakeTransport::new(), OutputFormat::Text);
        assert!(matches!(update(&ctx, &args(), "2026-12-18"), Err(CliError::Usage(_))));
    }

    #[test]
    fn simple_fields() {
        let fake = fake_with_task("");
        fake.on(Method::Put, "/task/86abc1234", 200, "{}");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = args();
        a.name = Some("New".into());
        a.status = Some("in review".into());
        a.priority = Some("urgent".into());
        a.points = Some("5".into());
        a.estimate = Some("90m".into());
        update(&ctx, &a, "2026-12-18").unwrap();
        assert_eq!(
            fake.bodies(Method::Put)[0],
            json!({"name": "New", "status": "in review", "priority": 1, "points": 5, "time_estimate": 5_400_000})
        );
    }
}
