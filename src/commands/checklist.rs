//! `clickup-cli task checklist`: add, check, uncheck and remove checklist items.

use super::{Ctx, to_json};
use crate::error::{CliError, Result};
use crate::ids::{parse_task_ref, task_url};
use crate::members::{id_string, normalize};
use serde_json::{Value, json};

/// Name of the checklist created when a task has none and none is named.
pub const DEFAULT_CHECKLIST: &str = "Checklist";

/// The task (with its checklists) and its internal id.
fn load(ctx: &Ctx, task: &str) -> Result<(String, Value)> {
    let r = parse_task_ref(task)?;
    let (path, query) = r.path_and_query(ctx.api.team_id());
    let t = ctx.api.get(&path, &query)?;
    Ok((id_string(t.get("id")), t))
}

fn name_of(v: &Value) -> String {
    v.get("name").and_then(Value::as_str).unwrap_or("").to_string()
}

/// An item of a checklist: (checklist id, item).
struct Found {
    checklist_id: String,
    item: Value,
}

fn collect_items(checklist_id: &str, items: &[Value], out: &mut Vec<Found>) {
    for item in items {
        let id = id_string(item.get("id"));
        if out.iter().any(|f| id_string(f.item.get("id")) == id) {
            continue;
        }
        out.push(Found { checklist_id: checklist_id.to_string(), item: item.clone() });
        let children = item.get("children").and_then(Value::as_array).cloned().unwrap_or_default();
        collect_items(checklist_id, &children, out);
    }
}

/// Every wanted item, by id or name, or an error listing the items: nothing is
/// changed unless all of them are found.
fn find_items(task: &Value, wanted: &[String]) -> Result<Vec<Found>> {
    if wanted.is_empty() {
        return Err(CliError::Usage("give at least one item (id or name)".into()));
    }
    let mut all = Vec::new();
    for c in task.get("checklists").and_then(Value::as_array).cloned().unwrap_or_default() {
        let items = c.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
        collect_items(&id_string(c.get("id")), &items, &mut all);
    }
    let listing = || all.iter().map(|f| format!("\"{}\"", name_of(&f.item))).collect::<Vec<_>>().join(", ");
    let mut found = Vec::new();
    for w in wanted {
        let by_id: Vec<&Found> = all.iter().filter(|f| id_string(f.item.get("id")) == w.trim()).collect();
        let matches = if by_id.is_empty() {
            all.iter().filter(|f| normalize(&name_of(&f.item)) == normalize(w)).collect::<Vec<_>>()
        } else {
            by_id
        };
        match matches.as_slice() {
            // The same item named twice (by id and by name) is changed once.
            [one] if found.iter().any(|f: &Found| f.item.get("id") == one.item.get("id")) => {}
            [one] => found.push(Found { checklist_id: one.checklist_id.clone(), item: one.item.clone() }),
            [] => {
                return Err(CliError::Usage(format!(
                    "no checklist item \"{}\" on this task; items: {}",
                    w.trim(),
                    if all.is_empty() { "(none)".into() } else { listing() }
                )));
            }
            many => {
                return Err(CliError::Usage(format!(
                    "{} items are named \"{}\": use the item_id ({})",
                    many.len(),
                    w.trim(),
                    many.iter().map(|f| id_string(f.item.get("id"))).collect::<Vec<_>>().join(", ")
                )));
            }
        }
    }
    Ok(found)
}

/// Ids of every sub-item of `item`, at any depth.
fn descendant_ids(item: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for child in item.get("children").and_then(Value::as_array).into_iter().flatten() {
        out.push(id_string(child.get("id")));
        out.extend(descendant_ids(child));
    }
    out
}

fn label(item: &Value) -> String {
    format!("{} (item_id: {})", name_of(item), id_string(item.get("id")))
}

/// Adds items to a checklist of the task, found by id or name, created if missing.
pub fn add(ctx: &Ctx, task: &str, checklist: Option<&str>, items: &[String]) -> Result<String> {
    let items: Vec<&str> = items.iter().map(|i| i.trim()).filter(|i| !i.is_empty()).collect();
    if items.is_empty() {
        return Err(CliError::Usage("give at least one --item".into()));
    }
    let (task_id, t) = load(ctx, task)?;
    let checklists = t.get("checklists").and_then(Value::as_array).cloned().unwrap_or_default();
    let existing = match checklist {
        Some(key) => {
            let matches: Vec<&Value> = checklists
                .iter()
                .filter(|c| id_string(c.get("id")) == key.trim() || normalize(&name_of(c)) == normalize(key))
                .collect();
            if matches.len() > 1 {
                return Err(CliError::Usage(format!(
                    "{} checklists are named \"{}\": use the checklist_id ({})",
                    matches.len(),
                    key.trim(),
                    matches.iter().map(|c| id_string(c.get("id"))).collect::<Vec<_>>().join(", ")
                )));
            }
            matches.first().map(|c| (*c).clone())
        }
        None => match checklists.as_slice() {
            [] => None,
            [one] => Some(one.clone()),
            many => {
                return Err(CliError::Usage(format!(
                    "this task has {} checklists ({}): choose one with --checklist",
                    many.len(),
                    many.iter().map(|c| format!("\"{}\"", name_of(c))).collect::<Vec<_>>().join(", ")
                )));
            }
        },
    };
    let target = match existing {
        Some(c) => c,
        None => {
            let name = checklist.map(str::trim).unwrap_or(DEFAULT_CHECKLIST);
            let created = ctx.api.post(&format!("task/{task_id}/checklist"), &json!({ "name": name }))?;
            created.get("checklist").cloned().unwrap_or(created)
        }
    };
    let checklist_id = id_string(target.get("id"));
    let mut known: Vec<String> = target
        .get("items")
        .and_then(Value::as_array)
        .map(|a| a.iter().map(|i| id_string(i.get("id"))).collect())
        .unwrap_or_default();
    let mut added: Vec<Value> = Vec::new();
    for name in &items {
        let resp = ctx.api.post(&format!("checklist/{checklist_id}/checklist_item"), &json!({ "name": name }))?;
        let new = resp
            .pointer("/checklist/items")
            .and_then(Value::as_array)
            .and_then(|a| a.iter().find(|i| !known.contains(&id_string(i.get("id"))) && name_of(i) == *name).cloned())
            .unwrap_or_else(|| json!({ "name": name }));
        known.push(id_string(new.get("id")));
        added.push(new);
    }
    if ctx.json() {
        return Ok(to_json(&json!({ "checklist_id": checklist_id, "items": added })));
    }
    let n = added.len();
    let mut out = format!(
        "Added {n} item{} to checklist {} (checklist_id: {checklist_id}) on {}\n",
        if n == 1 { "" } else { "s" },
        if name_of(&target).is_empty() { checklist.unwrap_or(DEFAULT_CHECKLIST).to_string() } else { name_of(&target) },
        task_url(&task_id)
    );
    for i in &added {
        out.push_str(&format!("- [ ] {}\n", label(i)));
    }
    Ok(out)
}

/// Checks (`resolved` true) or unchecks items, found by id or name.
pub fn set_resolved(ctx: &Ctx, task: &str, items: &[String], resolved: bool) -> Result<String> {
    let (_, t) = load(ctx, task)?;
    let found = find_items(&t, items)?;
    let mut out = String::new();
    let mut done = Vec::new();
    for f in &found {
        let iid = id_string(f.item.get("id"));
        ctx.api.put(&format!("checklist/{}/checklist_item/{iid}", f.checklist_id), &json!({ "resolved": resolved }))?;
        out.push_str(&format!("{}: {}\n", if resolved { "Checked" } else { "Unchecked" }, label(&f.item)));
        done.push(json!({ "id": iid, "name": name_of(&f.item), "resolved": resolved }));
    }
    if ctx.json() {
        return Ok(to_json(&Value::Array(done)));
    }
    Ok(out)
}

/// Removes items after `confirm` accepted it.
pub fn remove(ctx: &Ctx, task: &str, items: &[String], confirm: &dyn Fn(&str) -> Result<()>) -> Result<String> {
    let (task_id, t) = load(ctx, task)?;
    let found = find_items(&t, items)?;
    // A sub-item goes with its parent: deleting it again would fail.
    let inside: Vec<String> = found.iter().flat_map(|f| descendant_ids(&f.item)).collect();
    let found: Vec<Found> = found.into_iter().filter(|f| !inside.contains(&id_string(f.item.get("id")))).collect();
    let described: Vec<String> = found
        .iter()
        .map(|f| {
            let children = f.item.get("children").and_then(Value::as_array).map_or(0, Vec::len);
            match children {
                0 => format!("\"{}\"", name_of(&f.item)),
                1 => format!("\"{}\" and its 1 sub-item", name_of(&f.item)),
                n => format!("\"{}\" and its {n} sub-items", name_of(&f.item)),
            }
        })
        .collect();
    confirm(&format!("Remove the checklist items {} from {}?", described.join(", "), task_url(&task_id)))?;
    let mut out = String::new();
    for f in &found {
        let iid = id_string(f.item.get("id"));
        ctx.api.delete(&format!("checklist/{}/checklist_item/{iid}", f.checklist_id))?;
        out.push_str(&format!("Removed: {}\n", label(&f.item)));
    }
    if ctx.json() {
        return Ok(to_json(&Value::Array(found.into_iter().map(|f| f.item).collect())));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{Method, testing::FakeTransport};
    use crate::commands::testing::ctx;
    use crate::output::OutputFormat;

    fn task(checklists: Value) -> String {
        json!({"id": "86abc1234", "custom_id": "PROJ-1", "name": "T", "checklists": checklists}).to_string()
    }

    fn acceptance() -> Value {
        json!([{"id": "c1", "name": "Acceptance", "items": [
            {"id": "i1", "name": "Tests pass", "resolved": false, "children": []},
            {"id": "i2", "name": "Docs", "resolved": true, "children": [
                {"id": "i3", "name": "README", "resolved": false, "children": []}]}
        ]}])
    }

    #[test]
    fn add_to_the_only_checklist() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/PROJ-1?custom_task_ids=true", 200, &task(acceptance()));
        fake.on(
            Method::Post,
            "/checklist/c1/checklist_item",
            200,
            r#"{"checklist":{"id":"c1","items":[{"id":"i1","name":"Tests pass"},{"id":"i9","name":"Deploy"}]}}"#,
        );
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = add(&ctx, "PROJ-1", None, &["Deploy".into()]).unwrap();
        assert_eq!(fake.bodies(Method::Post)[0], json!({"name": "Deploy"}));
        assert_eq!(
            out,
            "Added 1 item to checklist Acceptance (checklist_id: c1) on https://app.clickup.com/t/86abc1234\n\
             - [ ] Deploy (item_id: i9)\n"
        );
    }

    #[test]
    fn add_creates_a_missing_checklist() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/86abc1234", 200, &task(json!([])));
        fake.on(
            Method::Post,
            "/task/86abc1234/checklist",
            200,
            r#"{"checklist":{"id":"c7","name":"Checklist","items":[]}}"#,
        );
        fake.on(
            Method::Post,
            "/checklist/c7/checklist_item",
            200,
            r#"{"checklist":{"id":"c7","items":[{"id":"i1","name":"A"}]}}"#,
        );
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        add(&ctx, "86abc1234", None, &["A".into()]).unwrap();
        assert_eq!(fake.bodies(Method::Post)[0], json!({"name": "Checklist"}));
    }

    #[test]
    fn add_needs_a_name_when_there_are_several() {
        let fake = FakeTransport::new();
        let two = json!([{"id": "c1", "name": "A", "items": []}, {"id": "c2", "name": "B", "items": []}]);
        fake.on(Method::Get, "/task/86abc1234", 200, &task(two));
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let err = add(&ctx, "86abc1234", None, &["x".into()]).unwrap_err();
        assert!(err.to_string().contains("--checklist"), "{err}");
        assert!(fake.requests().iter().all(|r| r.method == Method::Get));
    }

    #[test]
    fn check_by_name_and_id_including_children() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/86abc1234", 200, &task(acceptance()));
        fake.on(Method::Put, "/checklist/c1/checklist_item/i1", 200, "{}");
        fake.on(Method::Put, "/checklist/c1/checklist_item/i3", 200, "{}");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = set_resolved(&ctx, "86abc1234", &["tests pass".into(), "i3".into()], true).unwrap();
        assert_eq!(fake.bodies(Method::Put), vec![json!({"resolved": true}), json!({"resolved": true})]);
        assert_eq!(out, "Checked: Tests pass (item_id: i1)\nChecked: README (item_id: i3)\n");
    }

    #[test]
    fn unknown_item_changes_nothing() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/86abc1234", 200, &task(acceptance()));
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let err = set_resolved(&ctx, "86abc1234", &["Docs".into(), "Nope".into()], false).unwrap_err();
        assert_eq!(err.exit_code(), 2);
        assert!(err.to_string().contains("Tests pass"), "lists the items: {err}");
        assert!(fake.requests().iter().all(|r| r.method == Method::Get));
    }

    #[test]
    fn remove_confirms_then_deletes() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/86abc1234", 200, &task(acceptance()));
        fake.on(Method::Delete, "/checklist/c1/checklist_item/i2", 200, "{}");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = remove(&ctx, "86abc1234", &["Docs".into()], &|q| {
            assert!(q.contains("Docs") && q.contains("1 sub-item"), "{q}");
            Ok(())
        })
        .unwrap();
        assert_eq!(out, "Removed: Docs (item_id: i2)\n");
    }

    #[test]
    fn remove_skips_items_deleted_with_their_parent() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/86abc1234", 200, &task(acceptance()));
        fake.on(Method::Delete, "/checklist/c1/checklist_item/i2", 200, "{}");
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let out = remove(&ctx, "86abc1234", &["README".into(), "Docs".into(), "i2".into()], &|_| Ok(())).unwrap();
        let deletes: Vec<String> =
            fake.requests().into_iter().filter(|r| r.method == Method::Delete).map(|r| r.url).collect();
        assert_eq!(deletes.len(), 1, "{deletes:?}");
        assert_eq!(out, "Removed: Docs (item_id: i2)\n");
    }

    #[test]
    fn add_refuses_an_ambiguous_checklist_name() {
        let fake = FakeTransport::new();
        let two = json!([{"id": "c1", "name": "Todo", "items": []}, {"id": "c2", "name": "todo", "items": []}]);
        fake.on(Method::Get, "/task/86abc1234", 200, &task(two));
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        let err = add(&ctx, "86abc1234", Some("TODO"), &["A".into()]).unwrap_err();
        assert!(matches!(err, CliError::Usage(_)), "{err}");
        assert!(err.to_string().contains("c1, c2"), "{err}");
        assert!(fake.requests().iter().all(|r| r.method == Method::Get));
    }

    #[test]
    fn remove_refused_deletes_nothing() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/86abc1234", 200, &task(acceptance()));
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        assert!(remove(&ctx, "86abc1234", &["Docs".into()], &|_| Err(CliError::Usage("no".into()))).is_err());
        assert!(fake.requests().iter().all(|r| r.method == Method::Get));
    }
}
