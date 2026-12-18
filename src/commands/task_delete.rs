//! `clickup-cli task delete`: delete a task you created.

use super::{Ctx, to_json};
use crate::error::{CliError, Result};
use crate::ids::{parse_task_ref, task_url};
use crate::members::{current_user, id_string};
use serde_json::Value;

/// Deletes a task created by the token's user, with its subtasks, after
/// `confirm` accepted it. Prints what was deleted.
pub fn delete(ctx: &Ctx, task: &str, confirm: &dyn Fn(&str) -> Result<()>) -> Result<String> {
    let r = parse_task_ref(task)?;
    let (path, mut query) = r.path_and_query(ctx.api.team_id());
    query.push(("include_subtasks", "true".into()));
    let found = ctx.api.get(&path, &query)?;
    let id = id_string(found.get("id"));
    let s = |p: &str| found.pointer(p).and_then(Value::as_str).unwrap_or("").to_string();
    let label = if s("/custom_id").is_empty() { id.clone() } else { s("/custom_id") };
    let me = current_user(&ctx.api, &ctx.cache, ctx.refresh)?;
    let creator = id_string(found.pointer("/creator/id"));
    if creator != me.id.to_string() {
        return Err(CliError::Usage(format!(
            "{label} was created by {} (user_id: {creator}), not by you (user_id: {}): only tasks you created \
             can be deleted here; nothing was deleted",
            found.pointer("/creator/username").and_then(Value::as_str).unwrap_or("someone else"),
            me.id
        )));
    }
    let subs = found.get("subtasks").and_then(Value::as_array).cloned().unwrap_or_default();
    // ClickUp deletes the subtasks with their parent: each one must be yours too.
    let others: Vec<String> = subs
        .iter()
        .filter(|t| id_string(t.pointer("/creator/id")) != me.id.to_string())
        .map(|t| {
            let g = |p: &str| t.pointer(p).and_then(Value::as_str).unwrap_or("").to_string();
            let who = g("/creator/username");
            let who = if who.is_empty() { "unknown creator".to_string() } else { who };
            format!("{} \"{}\" ({who})", id_string(t.get("id")), g("/name"))
        })
        .collect();
    if !others.is_empty() {
        return Err(CliError::Usage(format!(
            "{label} has subtasks you did not create, which would be deleted with it: {}; nothing was deleted",
            others.join(", ")
        )));
    }
    let subtasks = subs.len();
    let what = format!(
        "{label} \"{}\" (list {}){}",
        s("/name"),
        s("/list/name"),
        match subtasks {
            0 => String::new(),
            1 => " and its subtask".into(),
            n => format!(" and its {n} subtasks"),
        }
    );
    confirm(&format!("Delete {what}?"))?;
    ctx.api.delete(&format!("task/{id}"))?;
    if ctx.json() {
        return Ok(to_json(&found));
    }
    Ok(format!("Deleted {what}: it can be restored from the Trash.\nwas: {}\n", task_url(&id)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{Method, testing::FakeTransport};
    use crate::commands::testing::ctx;
    use crate::output::OutputFormat;
    use serde_json::json;

    fn task_json(creator: u64, sub_creator: u64) -> String {
        json!({"id": "86abc1234", "custom_id": "PROJ-1", "name": "Old test", "creator": {"id": creator, "username": "Me"},
               "list": {"id": "901", "name": "Tools"},
               "subtasks": [{"id": "s1", "creator": {"id": creator}},
                            {"id": "s2", "name": "Colleague's", "creator": {"id": sub_creator, "username": "Jane"}}]})
        .to_string()
    }

    fn fake_for(creator: u64) -> FakeTransport {
        fake_with(creator, creator)
    }

    fn fake_with(creator: u64, sub_creator: u64) -> FakeTransport {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/PROJ-1?custom_task_ids=true", 200, &task_json(creator, sub_creator));
        fake.on(Method::Get, "/v2/user", 200, r#"{"user":{"id":42,"username":"Me"}}"#);
        fake
    }

    #[test]
    fn deletes_own_task_after_confirmation() {
        let fake = fake_for(42);
        fake.on(Method::Delete, "/v2/task/86abc1234", 200, "{}");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = delete(&ctx, "proj-1", &|q| {
            assert!(q.contains("PROJ-1 \"Old test\" (list Tools) and its 2 subtasks"), "{q}");
            Ok(())
        })
        .unwrap();
        assert_eq!(
            out,
            "Deleted PROJ-1 \"Old test\" (list Tools) and its 2 subtasks: it can be restored from the Trash.\n\
             was: https://app.clickup.com/t/86abc1234\n"
        );
        assert!(fake.requests()[0].url.contains("include_subtasks=true"), "{}", fake.requests()[0].url);
    }

    #[test]
    fn refuses_a_task_created_by_someone_else() {
        let fake = fake_for(7);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let err = delete(&ctx, "PROJ-1", &|_| Ok(())).unwrap_err();
        assert_eq!(err.exit_code(), 2);
        assert!(err.to_string().contains("created by Me (user_id: 7)"), "{err}");
        assert!(fake.requests().iter().all(|r| r.method != Method::Delete));
    }

    #[test]
    fn refuses_when_a_subtask_was_created_by_someone_else() {
        let fake = fake_with(42, 7);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let err = delete(&ctx, "PROJ-1", &|_| Ok(())).unwrap_err();
        assert_eq!(err.exit_code(), 2);
        assert!(err.to_string().contains("s2 \"Colleague's\" (Jane)"), "{err}");
        assert!(fake.requests().iter().all(|r| r.method != Method::Delete));
    }

    #[test]
    fn refused_confirmation_deletes_nothing() {
        let fake = fake_for(42);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        assert!(delete(&ctx, "PROJ-1", &|_| Err(CliError::Usage("cancelled".into()))).is_err());
        assert!(fake.requests().iter().all(|r| r.method != Method::Delete));
    }

    #[test]
    fn json_prints_the_deleted_task() {
        let fake = fake_for(42);
        fake.on(Method::Delete, "/task/86abc1234", 200, "{}");
        let (ctx, _d) = ctx(&fake, OutputFormat::Json);
        let v: Value = serde_json::from_str(&delete(&ctx, "PROJ-1", &|_| Ok(())).unwrap()).unwrap();
        assert_eq!(v["name"], "Old test");
    }
}
