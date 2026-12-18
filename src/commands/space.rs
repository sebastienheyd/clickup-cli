//! `clickup-cli space search` and `clickup-cli space view`.

use super::{Ctx, to_json};
use crate::error::Result;
use crate::members::{id_string, normalize};
use serde_json::{Value, json};

pub fn search(ctx: &Ctx, query: &str, archived: bool) -> Result<String> {
    let data = ctx.api.get("team/:team/space", &[("archived", archived.to_string())])?;
    let needle = normalize(query);
    let found: Vec<Value> = data
        .get("spaces")
        .and_then(Value::as_array)
        .map(|spaces| {
            spaces
                .iter()
                .filter(|s| {
                    id_string(s.get("id")) == query.trim()
                        || (!needle.is_empty()
                            && normalize(s.get("name").and_then(Value::as_str).unwrap_or("")).contains(&needle))
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    if found.is_empty() && !ctx.json() {
        eprintln!("No space matches \"{query}\".");
        return Ok(String::new());
    }
    if ctx.json() {
        return Ok(to_json(&Value::Array(found)));
    }
    Ok(found
        .iter()
        .map(|s| {
            format!("{} (space_id: {})\n", s.get("name").and_then(Value::as_str).unwrap_or(""), id_string(s.get("id")))
        })
        .collect())
}

/// Objects of `key` from `path`; with `archived`, the archived ones too, marked.
fn fetch_all(ctx: &Ctx, path: &str, key: &str, archived: bool) -> Result<Vec<Value>> {
    let mut all: Vec<Value> = ctx
        .api
        .get(path, &[("archived", "false".into())])?
        .get(key)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if archived {
        let old = ctx
            .api
            .get(path, &[("archived", "true".into())])?
            .get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for mut o in old {
            o["archived"] = json!(true);
            all.push(o);
        }
    }
    Ok(all)
}

pub fn view(ctx: &Ctx, space_id: &str, archived: bool) -> Result<String> {
    let mut folders = fetch_all(ctx, &format!("space/{space_id}/folder"), "folders", archived)?;
    for f in &mut folders {
        if f.get("lists").and_then(Value::as_array).is_none() {
            let id = id_string(f.get("id"));
            let lists = ctx.api.get(&format!("folder/{id}/list"), &[])?.get("lists").cloned().unwrap_or(json!([]));
            f["lists"] = lists;
        }
    }
    let lists = fetch_all(ctx, &format!("space/{space_id}/list"), "lists", archived)?;
    // The docs come from API v3: a failure there must not hide the rest.
    let docs = match ctx.api.get("v3/workspaces/:team/docs", &[("parent_id", space_id.to_string())]) {
        Ok(d) => d.get("docs").and_then(Value::as_array).cloned().unwrap_or_default(),
        Err(e) => {
            eprintln!("warning: docs not listed: {e}");
            Vec::new()
        }
    };
    if ctx.json() {
        return Ok(to_json(&json!({ "space_id": space_id, "folders": folders, "lists": lists, "docs": docs })));
    }
    let label = |o: &Value, kind: &str| {
        format!(
            "{} ({kind}_id: {}){}",
            o.get("name").and_then(Value::as_str).unwrap_or(""),
            id_string(o.get("id")),
            if o.get("archived") == Some(&Value::Bool(true)) { " [archived]" } else { "" }
        )
    };
    let mut out = String::new();
    if !folders.is_empty() {
        out.push_str("folders:\n");
        for f in &folders {
            out.push_str(&format!("  {}\n", label(f, "folder")));
            for l in f.get("lists").and_then(Value::as_array).into_iter().flatten() {
                out.push_str(&format!("    {}\n", label(l, "list")));
            }
        }
    }
    if !lists.is_empty() {
        out.push_str("lists:\n");
        for l in &lists {
            out.push_str(&format!("  {}\n", label(l, "list")));
        }
    }
    if !docs.is_empty() {
        out.push_str("docs:\n");
        for d in &docs {
            out.push_str(&format!("  {}\n", label(d, "doc")));
        }
    }
    if out.is_empty() {
        out.push_str("(empty space)\n");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{Method, testing::FakeTransport};
    use crate::commands::testing::ctx;
    use crate::output::OutputFormat;

    const SPACES: &str =
        r#"{"spaces":[{"id":"90120000009","name":"Engineering Solution"},{"id":"48000001","name":"Internal"}]}"#;

    #[test]
    fn search_by_id_or_name() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/team/9999999/space", 200, SPACES);
        fake.on(Method::Get, "/team/9999999/space", 200, SPACES);
        fake.on(Method::Get, "/team/9999999/space", 200, SPACES);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        assert_eq!(search(&ctx, "engineering sol", false).unwrap(), "Engineering Solution (space_id: 90120000009)\n");
        assert_eq!(search(&ctx, "48000001", false).unwrap(), "Internal (space_id: 48000001)\n");
        assert_eq!(search(&ctx, "nope", false).unwrap(), "");
    }

    #[test]
    fn view_survives_docs_failure() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/space/1/folder", 200, r#"{"folders":[]}"#);
        fake.on(Method::Get, "/space/1/list", 200, r#"{"lists":[{"id":"31","name":"L"}]}"#);
        fake.on(Method::Get, "/docs", 500, r#"{"err":"boom"}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        assert!(view(&ctx, "1", false).unwrap().contains("L (list_id: 31)"));
    }

    #[test]
    fn view_tree_has_folders_lists_docs() {
        let fake = FakeTransport::new();
        fake.on(
            Method::Get,
            "/space/90120000009/folder",
            200,
            r#"{"folders":[{"id":"90120000020","name":"Sprints","lists":[{"id":"901200000031","name":"Sprint 1"}]}]}"#,
        );
        fake.on(Method::Get, "/space/90120000009/list", 200, r#"{"lists":[{"id":"901200000001","name":"Backlog"}]}"#);
        fake.on(
            Method::Get,
            "/v3/workspaces/9999999/docs?parent_id=90120000009",
            200,
            r#"{"docs":[{"id":"2abc-123","name":"Handbook"}]}"#,
        );
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = view(&ctx, "90120000009", false).unwrap();
        assert_eq!(
            out,
            "folders:\n  Sprints (folder_id: 90120000020)\n    Sprint 1 (list_id: 901200000031)\n\
             lists:\n  Backlog (list_id: 901200000001)\n\
             docs:\n  Handbook (doc_id: 2abc-123)\n"
        );
    }

    #[test]
    fn view_fetches_folder_lists_when_missing_and_archived() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/space/1/folder?archived=false", 200, r#"{"folders":[{"id":"20","name":"F"}]}"#);
        fake.on(
            Method::Get,
            "/space/1/folder?archived=true",
            200,
            r#"{"folders":[{"id":"21","name":"Old","lists":[]}]}"#,
        );
        fake.on(Method::Get, "/folder/20/list", 200, r#"{"lists":[{"id":"31","name":"L"}]}"#);
        fake.on(Method::Get, "/space/1/list?archived=false", 200, r#"{"lists":[]}"#);
        fake.on(Method::Get, "/space/1/list?archived=true", 200, r#"{"lists":[{"id":"32","name":"Gone"}]}"#);
        fake.on(Method::Get, "/docs", 200, r#"{"docs":[]}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = view(&ctx, "1", true).unwrap();
        assert!(out.contains("    L (list_id: 31)"), "{out}");
        assert!(out.contains("  Old (folder_id: 21) [archived]"), "{out}");
        assert!(out.contains("  Gone (list_id: 32) [archived]"), "{out}");
    }
}
