//! `clickup-cli task create`, and the task fields shared with `task update`.

use super::{Ctx, to_json};
use crate::client::encode;
use crate::dates::{parse_date, parse_duration_ms};
use crate::error::{CliError, Result};
use crate::ids::{parse_list_id, parse_task_ref, resolve_internal_id, task_url};
use crate::members::{current_user, id_string};
use serde_json::{Map, Value, json};

#[derive(Debug, Default, Clone)]
pub struct CreateArgs {
    pub list: String,
    pub name: String,
    pub body: Option<String>,
    pub status: Option<String>,
    pub priority: Option<String>,
    pub due: Option<String>,
    pub start: Option<String>,
    pub estimate: Option<String>,
    pub points: Option<String>,
    pub tags: Vec<String>,
    pub parent: Option<String>,
    pub assignees: Vec<u64>,
    /// `Name=value` custom fields.
    pub fields: Vec<String>,
}

/// `urgent|high|normal|low` (or 1 to 4) → the API's priority number.
pub fn parse_priority(s: &str) -> Result<u8> {
    match s.trim().to_ascii_lowercase().as_str() {
        "urgent" | "1" => Ok(1),
        "high" | "2" => Ok(2),
        "normal" | "3" => Ok(3),
        "low" | "4" => Ok(4),
        other => Err(CliError::Usage(format!("invalid priority: {other} (urgent, high, normal or low)"))),
    }
}

/// Sprint points as a JSON number (integer when possible); never checked
/// against the workspace scale, ClickUp refuses what it does not accept.
pub fn parse_points(s: &str) -> Result<Value> {
    let s = s.trim().replace(',', ".");
    if let Ok(i) = s.parse::<i64>() {
        return Ok(json!(i));
    }
    s.parse::<f64>()
        .ok()
        .filter(|f| f.is_finite())
        .and_then(serde_json::Number::from_f64)
        .map(Value::Number)
        .ok_or_else(|| CliError::Usage(format!("invalid points: {s}")))
}

/// Sets `<field>` and `<field>_time` from a date argument.
pub fn set_date(body: &mut Map<String, Value>, field: &str, value: &str) -> Result<()> {
    let (ms, has_time) = parse_date(value)?;
    body.insert(field.into(), json!(ms));
    body.insert(format!("{field}_time"), json!(has_time));
    Ok(())
}

/// Adds tags one by one (`POST task/<id>/tag/<name>`); failures are warnings.
pub fn add_tags(ctx: &Ctx, task_id: &str, tags: &[String]) -> Vec<String> {
    let mut warnings = Vec::new();
    for tag in tags {
        if let Err(e) = ctx.api.post(&format!("task/{task_id}/tag/{}", encode(tag)), &json!({})) {
            warnings.push(format!("could not add tag {tag}: {e}"));
        }
    }
    warnings
}

pub fn create(ctx: &Ctx, args: &CreateArgs) -> Result<String> {
    let list_id = parse_list_id(&args.list)?;
    if args.name.trim().is_empty() {
        return Err(CliError::Usage("--name is required".into()));
    }
    // Custom fields are checked against the list before the task is created.
    let field_changes = if args.fields.is_empty() {
        Vec::new()
    } else {
        let data = ctx.api.get(&format!("list/{list_id}/field"), &[])?;
        let fields = data.get("fields").and_then(Value::as_array).cloned().unwrap_or_default();
        crate::fields::resolve_changes(&fields, &args.fields, &[], &|| {
            crate::members::team_members(&ctx.api, &ctx.cache, ctx.refresh)
        })?
    };
    let mut body = Map::new();
    body.insert("name".into(), json!(args.name));
    if let Some(md) = &args.body {
        body.insert("markdown_description".into(), json!(md));
    }
    if let Some(s) = &args.status {
        body.insert("status".into(), json!(s));
    }
    if let Some(p) = &args.priority {
        body.insert("priority".into(), json!(parse_priority(p)?));
    }
    if let Some(d) = &args.due {
        set_date(&mut body, "due_date", d)?;
    }
    if let Some(d) = &args.start {
        set_date(&mut body, "start_date", d)?;
    }
    if let Some(e) = &args.estimate {
        body.insert("time_estimate".into(), json!(parse_duration_ms(e)?));
    }
    if let Some(p) = &args.points {
        body.insert("points".into(), parse_points(p)?);
    }
    if let Some(parent) = &args.parent {
        body.insert("parent".into(), json!(resolve_internal_id(&ctx.api, &parse_task_ref(parent)?)?));
    }
    let assignees = if args.assignees.is_empty() {
        vec![current_user(&ctx.api, &ctx.cache, ctx.refresh)?.id]
    } else {
        args.assignees.clone()
    };
    body.insert("assignees".into(), json!(assignees));

    let created = ctx.api.post(&format!("list/{list_id}/task"), &Value::Object(body))?;
    let id = id_string(created.get("id"));
    for w in
        add_tags(ctx, &id, &args.tags).into_iter().chain(crate::fields::apply_changes(&ctx.api, &id, &field_changes))
    {
        eprintln!("warning: {w}");
    }
    if ctx.json() {
        // Tags and fields are set after creation: the creation answer does not hold them.
        if args.tags.is_empty() && field_changes.is_empty() {
            return Ok(to_json(&created));
        }
        return Ok(match ctx.api.get(&format!("task/{id}"), &[]) {
            Ok(fresh) => to_json(&fresh),
            Err(e) => {
                eprintln!("warning: the task was created but could not be read back: {e}");
                to_json(&created)
            }
        });
    }
    let shown = created.get("custom_id").and_then(Value::as_str).filter(|c| !c.is_empty()).unwrap_or(&id);
    let url = created.get("url").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| task_url(&id));
    Ok(format!("Created {shown} — {} — {url}\n", args.name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{Method, testing::FakeTransport};
    use crate::commands::testing::ctx;
    use crate::output::OutputFormat;

    const CREATED: &str =
        r#"{"id":"86abc1111","custom_id":"PROJ-77","name":"New task","url":"https://app.clickup.com/t/86abc1111"}"#;

    fn args() -> CreateArgs {
        CreateArgs { list: "901200000001".into(), name: "New task".into(), ..Default::default() }
    }

    #[test]
    fn sets_custom_fields_after_creation() {
        let fake = FakeTransport::new();
        fake.on(
            Method::Get,
            "/list/901200000001/field",
            200,
            r#"{"fields":[{"id":"f-num","name":"Count","type":"number","type_config":{}}]}"#,
        );
        fake.on(Method::Get, "/v2/user", 200, r#"{"user":{"id":42,"username":"Me"}}"#);
        fake.on(Method::Post, "/list/901200000001/task", 200, CREATED);
        fake.on(Method::Post, "/task/86abc1111/field/f-num", 200, "{}");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = args();
        a.fields = vec!["Count=3".into()];
        create(&ctx, &a).unwrap();
        assert_eq!(fake.bodies(Method::Post)[1], json!({"value": 3.0}));
    }

    #[test]
    fn json_is_read_back_after_setting_fields() {
        let fake = FakeTransport::new();
        fake.on(
            Method::Get,
            "/list/901200000001/field",
            200,
            r#"{"fields":[{"id":"f-num","name":"Count","type":"number","type_config":{}}]}"#,
        );
        fake.on(Method::Get, "/v2/user", 200, r#"{"user":{"id":42,"username":"Me"}}"#);
        fake.on(Method::Post, "/list/901200000001/task", 200, CREATED);
        fake.on(Method::Post, "/task/86abc1111/field/f-num", 200, "{}");
        fake.on(
            Method::Get,
            "/v2/task/86abc1111",
            200,
            r#"{"id":"86abc1111","custom_fields":[{"id":"f-num","value":"3"}]}"#,
        );
        let (ctx, _d) = ctx(&fake, OutputFormat::Json);
        let mut a = args();
        a.fields = vec!["Count=3".into()];
        let v: Value = serde_json::from_str(&create(&ctx, &a).unwrap()).unwrap();
        assert_eq!(v["custom_fields"][0]["value"], "3");
    }

    #[test]
    fn bad_field_creates_nothing() {
        let fake = FakeTransport::new();
        fake.on(
            Method::Get,
            "/list/901200000001/field",
            200,
            r#"{"fields":[{"id":"f-num","name":"Count","type":"number","type_config":{}}]}"#,
        );
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = args();
        a.fields = vec!["Count=abc".into()];
        assert!(matches!(create(&ctx, &a), Err(CliError::Usage(_))));
        assert!(fake.requests().iter().all(|r| r.method == Method::Get));
    }

    #[test]
    fn defaults_assignee_to_me() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/v2/user", 200, r#"{"user":{"id":42,"username":"Me"}}"#);
        fake.on(Method::Post, "/list/901200000001/task", 200, CREATED);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = create(&ctx, &args()).unwrap();
        assert_eq!(out, "Created PROJ-77 — New task — https://app.clickup.com/t/86abc1111\n");
        let body = &fake.bodies(Method::Post)[0];
        assert_eq!(body["assignees"], json!([42]));
        assert_eq!(body["name"], "New task");
        assert!(body.get("markdown_description").is_none());
    }

    #[test]
    fn explicit_assignees_skip_current_user() {
        let fake = FakeTransport::new();
        fake.on(Method::Post, "/list/901200000001/task", 200, CREATED);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = args();
        a.assignees = vec![7, 8];
        a.body = Some("Some **markdown**".into());
        create(&ctx, &a).unwrap();
        let body = &fake.bodies(Method::Post)[0];
        assert_eq!(body["assignees"], json!([7, 8]));
        assert_eq!(body["markdown_description"], "Some **markdown**");
        assert_eq!(fake.requests().len(), 1);
    }

    #[test]
    fn due_with_time_sets_flag() {
        let fake = FakeTransport::new();
        fake.on(Method::Post, "/task", 200, CREATED);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = args();
        a.assignees = vec![1];
        a.due = Some("2026-12-18 17:00".into());
        a.start = Some("2026-12-15".into());
        a.estimate = Some("2h30".into());
        a.points = Some("3".into());
        create(&ctx, &a).unwrap();
        let body = &fake.bodies(Method::Post)[0];
        assert_eq!(body["due_date_time"], true);
        assert_eq!(body["start_date_time"], false);
        assert_eq!(body["due_date"], json!(parse_date("2026-12-18 17:00").unwrap().0));
        assert_eq!(body["time_estimate"], 9_000_000);
        assert_eq!(body["points"], 3);
    }

    #[test]
    fn custom_parent_is_resolved() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/PROJ-5?custom_task_ids=true", 200, r#"{"id":"86abc0005"}"#);
        fake.on(Method::Post, "/list/901200000001/task", 200, CREATED);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = args();
        a.assignees = vec![1];
        a.parent = Some("PROJ-5".into());
        create(&ctx, &a).unwrap();
        assert_eq!(fake.bodies(Method::Post)[0]["parent"], "86abc0005");
    }

    #[test]
    fn priority_names_map_to_numbers() {
        assert_eq!(parse_priority("urgent").unwrap(), 1);
        assert_eq!(parse_priority("High").unwrap(), 2);
        assert_eq!(parse_priority("normal").unwrap(), 3);
        assert_eq!(parse_priority("low").unwrap(), 4);
        assert!(parse_priority("asap").is_err());
        let fake = FakeTransport::new();
        fake.on(Method::Post, "/task", 200, CREATED);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = args();
        a.assignees = vec![1];
        a.priority = Some("low".into());
        create(&ctx, &a).unwrap();
        assert_eq!(fake.bodies(Method::Post)[0]["priority"], 4);
    }

    #[test]
    fn tags_are_added_after_creation() {
        let fake = FakeTransport::new();
        fake.on(Method::Post, "/list/901200000001/task", 200, CREATED);
        fake.on(Method::Post, "/task/86abc1111/tag/back%20end", 200, "{}");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = args();
        a.assignees = vec![1];
        a.tags = vec!["back end".into()];
        create(&ctx, &a).unwrap();
        assert_eq!(fake.requests().len(), 2);
        assert!(fake.bodies(Method::Post)[0].get("tags").is_none());
    }

    #[test]
    fn json_shows_tags_added_after_creation() {
        let fake = FakeTransport::new();
        fake.on(Method::Post, "/list/901200000001/task", 200, CREATED);
        fake.on(Method::Post, "/task/86abc1111/tag/backend", 200, "{}");
        fake.on(Method::Get, "/task/86abc1111", 200, r#"{"id":"86abc1111","tags":[{"name":"backend"}]}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Json);
        let mut a = args();
        a.assignees = vec![1];
        a.tags = vec!["backend".into()];
        let out: serde_json::Value = serde_json::from_str(&create(&ctx, &a).unwrap()).unwrap();
        assert_eq!(out["tags"][0]["name"], "backend");
    }

    #[test]
    fn list_url_is_accepted() {
        let fake = FakeTransport::new();
        fake.on(Method::Post, "/list/901200000001/task", 200, CREATED);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let mut a = args();
        a.assignees = vec![1];
        a.list = "https://app.clickup.com/9999999/v/li/901200000001".into();
        create(&ctx, &a).unwrap();
    }
}
