//! `clickup-cli comment add`, `comment edit` and `comment delete`.

use super::{Ctx, to_json};
use crate::error::{CliError, Result};
use crate::ids::{TaskRef, parse_task_ref, resolve_internal_id, task_url};
use crate::members::{current_user, id_string};
use crate::richtext::to_quill::{RichTextError, attachment_key, to_quill};
use serde_json::{Value, json};
use std::collections::HashMap;

pub fn add(ctx: &Ctx, task: &str, body: &str, reply_to: Option<&str>) -> Result<String> {
    if body.trim().is_empty() {
        return Err(CliError::Usage("the comment body is empty".into()));
    }
    let task_ref = parse_task_ref(task)?;
    // The task itself is only needed for a custom id or for embedded images.
    let mut task_obj: Option<Value> = None;
    let fetch_task = |ctx: &Ctx| -> Result<Value> {
        let (path, query) = task_ref.path_and_query(ctx.api.team_id());
        ctx.api.get(&path, &query)
    };
    if matches!(task_ref, TaskRef::Custom(_)) {
        task_obj = Some(fetch_task(ctx)?);
    }
    let fragments = match to_quill(body, &HashMap::new()) {
        Ok(f) => f,
        Err(RichTextError::UnsupportedImage(_)) => {
            if task_obj.is_none() {
                task_obj = Some(fetch_task(ctx)?);
            }
            let attachments: HashMap<String, Value> = task_obj
                .as_ref()
                .and_then(|t| t.get("attachments"))
                .and_then(Value::as_array)
                .map(|list| {
                    list.iter()
                        .filter_map(|a| Some((attachment_key(a.get("url")?.as_str()?).to_string(), a.clone())))
                        .collect()
                })
                .unwrap_or_default();
            to_quill(body, &attachments).map_err(|e| CliError::Usage(e.to_string()))?
        }
    };
    let task_id = match &task_obj {
        Some(t) => id_string(t.get("id")),
        None => task_ref.as_str().to_string(),
    };
    let payload = json!({ "comment": fragments, "notify_all": true });
    if let Some(parent) = reply_to {
        // The reply endpoint ignores the task: the parent must be a top-level
        // comment of this task, or the reply would land elsewhere.
        let (comments, truncated) = super::task_view::load_comments(ctx, &task_id, None)?;
        if !comments.iter().any(|c| id_string(c.get("id")) == parent.trim()) {
            return Err(CliError::Usage(if truncated {
                format!("comment {parent} is not among the newest top-level comments of the task: no reply was posted")
            } else {
                format!(
                    "comment {parent} is not a top-level comment of this task (a reply id or a comment of \
                     another task): no reply was posted"
                )
            }));
        }
    }
    let resp = match reply_to {
        Some(parent) => ctx.api.post(&format!("comment/{parent}/reply"), &payload)?,
        None => ctx.api.post(&format!("task/{task_id}/comment"), &payload)?,
    };
    if ctx.json() {
        return Ok(to_json(&resp));
    }
    let id = id_string(resp.get("id"));
    Ok(match reply_to {
        Some(parent) => format!("Reply {id} added to comment {parent} on {}\n", task_url(&task_id)),
        None => format!("Comment {id} added to {}\n", task_url(&task_id)),
    })
}

/// How long after its creation a comment may be edited or deleted, by default.
pub const DEFAULT_EDIT_WINDOW_HOURS: f64 = 24.0;

/// Replaces the text of one of your top-level comments; returns (stdout, stderr).
pub fn edit(ctx: &Ctx, task: &str, comment_id: &str, body: &str, window_hours: f64) -> Result<(String, String)> {
    if body.trim().is_empty() {
        return Err(CliError::Usage("the comment body is empty".into()));
    }
    let (task_id, existing) = own_comment(ctx, task, comment_id, window_hours, "edited")?;
    // ClickUp keeps only the images already in this comment: they are the only ones mapped.
    let images: HashMap<String, Value> = fragments_of(&existing)
        .iter()
        .filter(|f| f.get("type").and_then(Value::as_str) == Some("image"))
        .filter_map(|f| {
            let image = f.get("image")?;
            Some((attachment_key(image.get("url")?.as_str()?).to_string(), image.clone()))
        })
        .collect();
    let fragments = to_quill(body, &images).map_err(|e| match e {
        RichTextError::UnsupportedImage(src) => CliError::Usage(format!(
            "ClickUp refuses new images in an edited comment ({src}): only the images already in it can be kept. \
             The comment was NOT changed."
        )),
    })?;
    let previous = previous_text(&existing);
    let resp = ctx.api.put(&format!("comment/{comment_id}"), &json!({ "comment": fragments }))?;
    let stderr = format!("Previous text:\n{previous}\n");
    if ctx.json() {
        return Ok((to_json(&resp), stderr));
    }
    Ok((format!("Comment {comment_id} edited on {}\n", task_url(&task_id)), stderr))
}

/// Deletes one of your top-level comments after `confirm` accepted it; prints the deleted text.
pub fn delete(
    ctx: &Ctx,
    task: &str,
    comment_id: &str,
    window_hours: f64,
    confirm: &dyn Fn(&str) -> Result<()>,
) -> Result<String> {
    let (task_id, existing) = own_comment(ctx, task, comment_id, window_hours, "deleted")?;
    let previous = previous_text(&existing);
    let first_line: String = previous.lines().next().unwrap_or("").chars().take(60).collect();
    confirm(&format!("Delete comment {comment_id} (\"{first_line}\") from {}?", task_url(&task_id)))?;
    ctx.api.delete(&format!("comment/{comment_id}"))?;
    if ctx.json() {
        return Ok(to_json(&json!({ "deleted": existing, "markdown": previous })));
    }
    Ok(format!("Comment {comment_id} deleted from {}\nDeleted text:\n{previous}\n", task_url(&task_id)))
}

fn fragments_of(comment: &Value) -> Vec<Value> {
    comment.get("comment").and_then(Value::as_array).cloned().unwrap_or_default()
}

fn previous_text(comment: &Value) -> String {
    crate::richtext::from_quill::from_quill(&fragments_of(comment), &|_| None)
}

/// The top-level comment `comment_id` of the task, if the token's user wrote it
/// within the edit window. Returns the internal task id and the comment.
fn own_comment(ctx: &Ctx, task: &str, comment_id: &str, window_hours: f64, action: &str) -> Result<(String, Value)> {
    if window_hours <= 0.0 {
        return Err(CliError::Usage(format!(
            "comments cannot be {action}: CLICKUP_COMMENT_EDIT_WINDOW_HOURS is {window_hours}"
        )));
    }
    let task_id = resolve_internal_id(&ctx.api, &parse_task_ref(task)?)?;
    let (comments, truncated) = super::task_view::load_comments(ctx, &task_id, None)?;
    let Some(comment) = comments.into_iter().find(|c| id_string(c.get("id")) == comment_id.trim()) else {
        return Err(CliError::NotFound(format!(
            "comment {comment_id} is not a top-level comment of this task{}",
            if truncated { " among its newest comments" } else { "" }
        )));
    };
    let me = current_user(&ctx.api, &ctx.cache, ctx.refresh)?;
    let author = id_string(comment.pointer("/user/id"));
    if author != me.id.to_string() {
        return Err(CliError::Usage(format!(
            "comment {comment_id} was written by {} (user_id: {author}), not by you (user_id: {}): \
             only your own comments can be {action}",
            comment.pointer("/user/username").and_then(Value::as_str).unwrap_or("someone else"),
            me.id
        )));
    }
    let created = match comment.get("date") {
        Some(Value::String(s)) => s.parse::<i64>().unwrap_or(0),
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        _ => 0,
    };
    let age_hours = ((ctx.api.now_ms)() as i64 - created) as f64 / 3_600_000.0;
    if age_hours > window_hours {
        return Err(CliError::Usage(format!(
            "comment {comment_id} was created {age_hours:.1} hours ago, outside the {window_hours} hour edit window \
             (CLICKUP_COMMENT_EDIT_WINDOW_HOURS): post a new comment instead"
        )));
    }
    Ok((task_id, comment))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{Method, testing::FakeTransport};
    use crate::commands::testing::ctx;
    use crate::output::{OutputFormat, normalize_newlines};

    #[test]
    fn posts_fragments_with_mention() {
        let fake = FakeTransport::new();
        fake.on(Method::Post, "/task/86abc1234/comment", 200, r#"{"id":90120001,"date":1765000000000}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = add(&ctx, "86abc1234", "Hello [@Jean](#user_mention#42)", None).unwrap();
        assert_eq!(out, "Comment 90120001 added to https://app.clickup.com/t/86abc1234\n");
        let body = &fake.bodies(Method::Post)[0];
        assert_eq!(body["notify_all"], true);
        assert_eq!(body["comment"][1], json!({"type": "tag", "text": "@Jean", "user": {"id": 42}}));
        assert_eq!(fake.requests().len(), 1);
    }

    #[test]
    fn custom_id_is_resolved() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/PROJ-9?custom_task_ids=true", 200, r#"{"id":"86abc9999","attachments":[]}"#);
        fake.on(Method::Post, "/task/86abc9999/comment", 200, r#"{"id":1}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        add(&ctx, "PROJ-9", "ok", None).unwrap();
        assert_eq!(fake.requests().len(), 2);
    }

    #[test]
    fn reply_to_comment_of_another_task_is_refused() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/86abc1234/comment", 200, r#"{"comments":[{"id":"776"}]}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let err = add(&ctx, "86abc1234", "Thanks", Some("777")).unwrap_err();
        assert!(matches!(err, CliError::Usage(_)), "{err}");
        assert!(err.to_string().contains("not a top-level comment"), "{err}");
        assert!(fake.bodies(Method::Post).is_empty());
    }

    #[test]
    fn reply_uses_reply_endpoint() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/86abc1234/comment", 200, r#"{"comments":[{"id":"777"}]}"#);
        fake.on(Method::Post, "/comment/777/reply", 200, r#"{"id":778}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = add(&ctx, "86abc1234", "Thanks", Some("777")).unwrap();
        assert_eq!(out, "Reply 778 added to comment 777 on https://app.clickup.com/t/86abc1234\n");
        assert_eq!(fake.bodies(Method::Post)[0]["comment"][0]["text"], "Thanks");
    }

    #[test]
    fn unknown_image_is_usage_error() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/86abc1234", 200, r#"{"id":"86abc1234","attachments":[]}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let err = add(&ctx, "86abc1234", "![x](/tmp/shot.png)", None).unwrap_err();
        assert!(matches!(err, CliError::Usage(_)));
        assert!(err.to_string().starts_with("image /tmp/shot.png is not an attachment of this task"), "{err}");
        assert!(fake.requests().iter().all(|r| r.method != Method::Post));
    }

    #[test]
    fn attached_image_is_embedded() {
        let url = "https://t9999999.p.clickup-attachments.com/t9999999/abc/shot.png";
        let fake = FakeTransport::new();
        fake.on(
            Method::Get,
            "/task/86abc1234",
            200,
            &json!({"id":"86abc1234","attachments":[{"id":"abc","url":url,"name":"shot.png"}]}).to_string(),
        );
        fake.on(Method::Post, "/task/86abc1234/comment", 200, r#"{"id":5}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        add(&ctx, "86abc1234", &format!("![shot]({url})"), None).unwrap();
        assert_eq!(fake.bodies(Method::Post)[0]["comment"][0]["type"], "image");
    }

    #[test]
    fn stdin_body() {
        // A body read from stdin goes through read_body, which drops CRLF.
        let body = normalize_newlines("First\r\n\r\nSecond\r\n");
        let fake = FakeTransport::new();
        fake.on(Method::Post, "/comment", 200, r#"{"id":5}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        add(&ctx, "86abc1234", &body, None).unwrap();
        let sent = fake.bodies(Method::Post)[0].to_string();
        assert!(!sent.contains("\\r"), "{sent}");
    }

    #[test]
    fn empty_body_is_usage() {
        let (ctx, _d) = ctx(&FakeTransport::new(), OutputFormat::Text);
        assert!(matches!(add(&ctx, "86abc1234", "  \n", None), Err(CliError::Usage(_))));
    }

    #[test]
    fn image_matches_a_signed_attachment_url() {
        let fake = FakeTransport::new();
        let signed = "https://t9999999.p.clickup-attachments.com/t9999999/abc/shot.png?authz_token=eyJ.x.y";
        fake.on(
            Method::Get,
            "/task/86abc1234",
            200,
            &json!({"id":"86abc1234","attachments":[{"id":"abc.png","url":signed,"title":"shot.png","extension":"png"}]})
                .to_string(),
        );
        fake.on(Method::Post, "/task/86abc1234/comment", 200, r#"{"id":"1"}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let body = "Look: ![shot](https://t9999999.p.clickup-attachments.com/t9999999/abc/shot.png)";
        add(&ctx, "86abc1234", body, None).unwrap();
        let image = &fake.bodies(Method::Post)[0]["comment"][1];
        assert_eq!(image["type"], "image");
        assert_eq!(image["image"]["url"], "https://t9999999.p.clickup-attachments.com/t9999999/abc/shot.png");
    }

    // FakeTransport's clock: 1_800_000_000_000 ms; 1h earlier:
    const RECENT: u64 = 1_799_996_400_000;

    fn comments(user: u64, date: u64) -> String {
        json!({"comments": [{
            "id": "500", "date": date.to_string(), "user": {"id": user, "username": "Me"},
            "comment": [
                {"text": "Old ", "attributes": {}},
                {"type": "image", "text": "shot", "image": {"url": "https://t9999999.p.clickup-attachments.com/s.png", "name": "s.png"}}
            ]
        }]})
        .to_string()
    }

    fn fake_for(user: u64, date: u64) -> FakeTransport {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/86abc1234/comment", 200, &comments(user, date));
        fake.on(Method::Get, "/v2/user", 200, r#"{"user":{"id":42,"username":"Me"}}"#);
        fake
    }

    #[test]
    fn edit_replaces_and_keeps_own_image() {
        let fake = fake_for(42, RECENT);
        fake.on(Method::Put, "/comment/500", 200, "{}");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let body = "New ![shot](https://t9999999.p.clickup-attachments.com/s.png)";
        let (out, err) = edit(&ctx, "86abc1234", "500", body, 24.0).unwrap();
        let sent = &fake.bodies(Method::Put)[0]["comment"];
        assert_eq!(sent[0]["text"], "New ");
        assert_eq!(sent[1]["type"], "image");
        assert_eq!(out, "Comment 500 edited on https://app.clickup.com/t/86abc1234\n");
        assert!(err.starts_with("Previous text:\n") && err.contains("Old"), "{err}");
    }

    #[test]
    fn edit_refuses_new_images() {
        let fake = fake_for(42, RECENT);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let err = edit(&ctx, "86abc1234", "500", "![x](https://example.com/x.png)", 24.0).unwrap_err();
        assert!(matches!(err, CliError::Usage(_)), "{err}");
        assert!(fake.bodies(Method::Put).is_empty());
    }

    #[test]
    fn edit_refuses_other_authors_and_old_comments() {
        let fake = fake_for(7, RECENT);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let err = edit(&ctx, "86abc1234", "500", "x", 24.0).unwrap_err();
        assert!(err.to_string().contains("written by Me (user_id: 7)"), "{err}");

        let fake = fake_for(42, RECENT - 48 * 3_600_000);
        let (ctx2, _d2) = crate::commands::testing::ctx(&fake, OutputFormat::Text);
        let err = edit(&ctx2, "86abc1234", "500", "x", 24.0).unwrap_err();
        assert!(err.to_string().contains("outside the 24 hour edit window"), "{err}");
    }

    #[test]
    fn unknown_comment_is_not_found() {
        let fake = fake_for(42, RECENT);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        assert_eq!(edit(&ctx, "86abc1234", "999", "x", 24.0).unwrap_err().exit_code(), 4);
    }

    #[test]
    fn delete_asks_then_prints_the_text() {
        let fake = fake_for(42, RECENT);
        fake.on(Method::Delete, "/comment/500", 200, "{}");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = delete(&ctx, "86abc1234", "500", 24.0, &|what| {
            assert!(what.contains("comment 500"), "{what}");
            Ok(())
        })
        .unwrap();
        assert!(
            out.starts_with("Comment 500 deleted from https://app.clickup.com/t/86abc1234\nDeleted text:\n"),
            "{out}"
        );
        assert!(out.contains("Old"), "{out}");
    }

    #[test]
    fn delete_refused_confirmation_deletes_nothing() {
        let fake = fake_for(42, RECENT);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let r = delete(&ctx, "86abc1234", "500", 24.0, &|_| Err(CliError::Usage("no".into())));
        assert!(r.is_err());
        assert!(fake.requests().iter().all(|r| r.method != Method::Delete));
    }
}
