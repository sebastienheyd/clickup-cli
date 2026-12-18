//! Custom fields: find one by name, turn a typed value into the API's body,
//! and show a stored value as text.

use crate::client::Api;
use crate::dates::{format_timestamp, parse_date};
use crate::error::{CliError, Result};
use crate::members::{Member, find_members, id_string, normalize};
use serde_json::{Value, json};

/// The field whose id or name (accents, case and outer spaces ignored) is `key`.
pub fn find_field<'a>(fields: &'a [Value], key: &str) -> Result<&'a Value> {
    let wanted = normalize(key);
    // Names often carry an emoji or a trailing space: compare their words only.
    let words = |s: &str| -> String {
        normalize(s).split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
    };
    let by_id = fields.iter().find(|f| id_string(f.get("id")) == key.trim());
    if let Some(f) = by_id {
        return Ok(f);
    }
    let name = |f: &Value| f.get("name").and_then(Value::as_str).unwrap_or("").to_string();
    let matches: Vec<&Value> =
        fields.iter().filter(|f| normalize(&name(f)) == wanted || words(&name(f)) == words(key)).collect();
    match matches.as_slice() {
        [one] => Ok(one),
        [] => Err(CliError::Usage(format!(
            "no custom field named \"{}\"; fields: {}",
            key.trim(),
            fields.iter().map(|f| format!("\"{}\"", name(f).trim())).collect::<Vec<_>>().join(", ")
        ))),
        many => Err(CliError::Usage(format!(
            "{} custom fields are named \"{}\": use the field id ({})",
            many.len(),
            key.trim(),
            many.iter().map(|f| id_string(f.get("id"))).collect::<Vec<_>>().join(", ")
        ))),
    }
}

fn field_name(field: &Value) -> String {
    field.get("name").and_then(Value::as_str).unwrap_or("").trim().to_string()
}

fn options(field: &Value) -> Vec<Value> {
    field.pointer("/type_config/options").and_then(Value::as_array).cloned().unwrap_or_default()
}

/// An option's label: `name` for a drop-down, `label` for labels.
fn option_label(o: &Value) -> String {
    o.get("name").or_else(|| o.get("label")).and_then(Value::as_str).unwrap_or("").trim().to_string()
}

fn find_option(field: &Value, raw: &str) -> Result<String> {
    let opts = options(field);
    let wanted = normalize(raw);
    opts.iter()
        .find(|o| id_string(o.get("id")) == raw.trim() || normalize(&option_label(o)) == wanted)
        .map(|o| id_string(o.get("id")))
        .ok_or_else(|| {
            CliError::Usage(format!(
                "\"{}\" is not an option of {}; options: {}",
                raw.trim(),
                field_name(field),
                opts.iter().map(|o| format!("\"{}\"", option_label(o))).collect::<Vec<_>>().join(", ")
            ))
        })
}

/// The body of `POST task/<id>/field/<field_id>` that sets `raw` in `field`.
/// `members` resolves names for a users field.
pub fn value_body(field: &Value, raw: &str, members: &dyn Fn() -> Result<Vec<Member>>) -> Result<Value> {
    let kind = field.get("type").and_then(Value::as_str).unwrap_or("");
    let name = field_name(field);
    let bad = |what: &str| CliError::Usage(format!("{name}: \"{}\" is not {what}", raw.trim()));
    let raw_t = raw.trim();
    let value = match kind {
        "text" | "short_text" | "email" | "url" | "phone" => json!(raw),
        "number" | "currency" => {
            json!(raw_t.replace(',', ".").parse::<f64>().ok().filter(|n| n.is_finite()).ok_or_else(|| bad("a number"))?)
        }
        "checkbox" => match normalize(raw_t).as_str() {
            "true" | "yes" | "oui" | "1" | "x" => json!(true),
            "false" | "no" | "non" | "0" | "" => json!(false),
            _ => return Err(bad("yes or no")),
        },
        "date" => {
            let (ms, has_time) = parse_date(raw_t)?;
            return Ok(json!({ "value": ms, "value_options": { "time": has_time } }));
        }
        "drop_down" => json!(find_option(field, raw_t)?),
        "labels" => {
            let ids: Result<Vec<String>> =
                raw_t.split(',').map(str::trim).filter(|p| !p.is_empty()).map(|p| find_option(field, p)).collect();
            json!(ids?)
        }
        "emoji" => {
            let max = field.pointer("/type_config/count").and_then(Value::as_u64).unwrap_or(5);
            let n = raw_t
                .parse::<u64>()
                .ok()
                .filter(|n| *n <= max)
                .ok_or_else(|| bad(&format!("a number from 0 to {max}")))?;
            json!(n)
        }
        "users" => {
            let mut wanted: Vec<u64> = Vec::new();
            let mut all: Option<Vec<Member>> = None;
            for part in raw_t.split(',').map(str::trim).filter(|p| !p.is_empty()) {
                if let Ok(id) = part.parse::<u64>() {
                    wanted.push(id);
                    continue;
                }
                if all.is_none() {
                    all = Some(members()?);
                }
                match find_members(part, all.as_deref().unwrap_or(&[])).as_slice() {
                    [one] => wanted.push(one.id),
                    [] => return Err(CliError::Usage(format!("{name}: no member matches \"{part}\""))),
                    many => {
                        return Err(CliError::Usage(format!(
                            "{name}: \"{part}\" matches {} members ({}): give a user id",
                            many.len(),
                            many.iter().map(|m| format!("{} {}", m.username, m.id)).collect::<Vec<_>>().join(", ")
                        )));
                    }
                }
            }
            // The field is replaced: the current users that are not wanted are removed.
            let current: Vec<u64> = field
                .get("value")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|u| u.get("id").and_then(Value::as_u64)).collect())
                .unwrap_or_default();
            let rem: Vec<u64> = current.iter().copied().filter(|id| !wanted.contains(id)).collect();
            let add: Vec<u64> = wanted.iter().copied().filter(|id| !current.contains(id)).collect();
            json!({ "add": add, "rem": rem })
        }
        other => {
            return Err(CliError::Usage(format!(
                "{name} is a field of type {other}, which cannot be set here: use `clickup-cli api`"
            )));
        }
    };
    Ok(json!({ "value": value }))
}

/// A stored value as text, or None when the field is empty.
pub fn display_value(field: &Value) -> Option<String> {
    let v = field.get("value").filter(|v| !v.is_null())?;
    let kind = field.get("type").and_then(Value::as_str).unwrap_or("");
    let text = match kind {
        "drop_down" => {
            let opts = options(field);
            let found = match v {
                Value::Number(n) => opts.iter().find(|o| o.get("orderindex").and_then(Value::as_u64) == n.as_u64()),
                Value::String(s) => opts.iter().find(|o| id_string(o.get("id")) == *s),
                _ => None,
            };
            found.map(option_label).unwrap_or_else(|| v.to_string())
        }
        "labels" => {
            let opts = options(field);
            v.as_array()?
                .iter()
                .map(|id| {
                    let id = id_string(Some(id));
                    opts.iter().find(|o| id_string(o.get("id")) == id).map(option_label).unwrap_or(id)
                })
                .collect::<Vec<_>>()
                .join(", ")
        }
        "users" => v
            .as_array()?
            .iter()
            .map(|u| {
                format!(
                    "{} (user_id: {})",
                    u.get("username").and_then(Value::as_str).unwrap_or(""),
                    id_string(u.get("id"))
                )
            })
            .collect::<Vec<_>>()
            .join(", "),
        "tasks" => v
            .as_array()?
            .iter()
            .map(|t| format!("{} ({})", t.get("name").and_then(Value::as_str).unwrap_or(""), id_string(t.get("id"))))
            .collect::<Vec<_>>()
            .join(", "),
        "checkbox" => {
            if v == &json!(true) || v == &json!("true") {
                "yes".into()
            } else {
                "no".into()
            }
        }
        "date" => format_timestamp(v)?,
        "automatic_progress" | "manual_progress" => {
            format!("{}%", v.get("percent_complete").or_else(|| v.get("current")).map(|p| id_string(Some(p)))?)
        }
        "location" => v.get("formatted_address").and_then(Value::as_str)?.to_string(),
        _ => match v {
            Value::String(s) => s.clone(),
            Value::Array(a) if a.is_empty() => return None,
            other => other.to_string(),
        },
    };
    if text.trim().is_empty() { None } else { Some(text) }
}

/// A custom field to set (`body`) or to empty (`None`).
pub struct FieldChange {
    pub id: String,
    pub name: String,
    pub body: Option<Value>,
}

/// Every `Name=value` of `set` and every name of `clear`, checked against the
/// fields before anything is written.
pub fn resolve_changes(
    fields: &[Value],
    set: &[String],
    clear: &[String],
    members: &dyn Fn() -> Result<Vec<Member>>,
) -> Result<Vec<FieldChange>> {
    let mut changes = Vec::new();
    for assignment in set {
        let (key, raw) = split_assignment(assignment)?;
        let field = find_field(fields, key)?;
        changes.push(FieldChange {
            id: id_string(field.get("id")),
            name: field_name(field),
            body: Some(value_body(field, raw, members)?),
        });
    }
    for key in clear {
        let field = find_field(fields, key)?;
        changes.push(FieldChange { id: id_string(field.get("id")), name: field_name(field), body: None });
    }
    Ok(changes)
}

/// Writes the changes one by one; the failures are returned as warnings.
pub fn apply_changes(api: &Api, task_id: &str, changes: &[FieldChange]) -> Vec<String> {
    let mut warnings = Vec::new();
    for c in changes {
        let path = format!("task/{task_id}/field/{}", c.id);
        let result = match &c.body {
            Some(body) => api.post(&path, body),
            None => api.delete(&path),
        };
        if let Err(e) = result {
            warnings.push(format!(
                "could not {} custom field {}: {e}",
                if c.body.is_some() { "set" } else { "clear" },
                c.name
            ));
        }
    }
    warnings
}

/// `custom fields (A, B)`.
pub fn changes_label(changes: &[FieldChange]) -> String {
    format!("custom fields ({})", changes.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", "))
}

/// Splits `Name=value` at the first `=`.
pub fn split_assignment(s: &str) -> Result<(&str, &str)> {
    s.split_once('=')
        .map(|(k, v)| (k.trim(), v.trim()))
        .filter(|(k, _)| !k.is_empty())
        .ok_or_else(|| CliError::Usage(format!("expected NAME=VALUE, got \"{s}\"")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields() -> Vec<Value> {
        serde_json::from_str(
            r#"[
            {"id":"f-text","name":"Équipe concernée ","type":"short_text","type_config":{}},
            {"id":"f-num","name":"Count","type":"number","type_config":{}},
            {"id":"f-check","name":"Done","type":"checkbox","type_config":{}},
            {"id":"f-date","name":"Deadline","type":"date","type_config":{}},
            {"id":"f-drop","name":"🧰 Sub-project","type":"drop_down","type_config":{"options":[
                {"id":"o-1","name":"Billing","orderindex":0},{"id":"o-2","name":"Quotes and invoices","orderindex":1}]}},
            {"id":"f-labels","name":"Areas","type":"labels","type_config":{"options":[
                {"id":"l-1","label":"Front"},{"id":"l-2","label":"Back"}]}},
            {"id":"f-users","name":"Participants","type":"users","type_config":{},
             "value":[{"id":7,"username":"Old One"}]},
            {"id":"f-rating","name":"Score","type":"emoji","type_config":{"count":5}},
            {"id":"f-auto","name":"PROGRESS","type":"automatic_progress","type_config":{}}
        ]"#,
        )
        .unwrap()
    }

    fn members() -> Result<Vec<Member>> {
        Ok(vec![Member { id: 42, username: "Jane Roe".into(), email: None }])
    }

    #[test]
    fn finds_by_name_ignoring_case_accents_and_spaces() -> Result<()> {
        let f = fields();
        assert_eq!(find_field(&f, "equipe concernee")?.get("id").unwrap(), "f-text");
        assert_eq!(find_field(&f, "f-num")?.get("id").unwrap(), "f-num");
        assert_eq!(find_field(&f, "sub project")?.get("id").unwrap(), "f-drop");
        let err = find_field(&f, "nope").unwrap_err();
        assert!(err.to_string().contains("Count"), "lists the fields: {err}");
        Ok(())
    }

    #[test]
    fn values_by_type() {
        let f = fields();
        let body = |k: &str, v: &str| value_body(find_field(&f, k).unwrap(), v, &members);
        assert_eq!(body("Count", "3.5").unwrap(), json!({"value": 3.5}));
        assert_eq!(body("Done", "oui").unwrap(), json!({"value": true}));
        assert_eq!(body("Sub-project", "quotes and invoices").unwrap(), json!({"value": "o-2"}));
        assert_eq!(body("Areas", "back, Front").unwrap(), json!({"value": ["l-2", "l-1"]}));
        assert_eq!(body("Participants", "Jane Roe").unwrap(), json!({"value": {"add": [42], "rem": [7]}}));
        assert_eq!(body("Score", "4").unwrap(), json!({"value": 4}));
        assert_eq!(body("Équipe concernée", "CRM").unwrap(), json!({"value": "CRM"}));
        let date = body("Deadline", "2026-12-24").unwrap();
        assert_eq!(date["value_options"], json!({"time": false}));
        assert!(date["value"].is_i64());
    }

    #[test]
    fn bad_values_are_usage_errors() {
        let f = fields();
        let body = |k: &str, v: &str| value_body(find_field(&f, k).unwrap(), v, &members);
        for (k, v) in [
            ("Count", "abc"),
            ("Count", "NaN"),
            ("Count", "inf"),
            ("Count", "1e999"),
            ("Done", "maybe"),
            ("Sub-project", "Nope"),
            ("Score", "9"),
            ("PROGRESS", "1"),
        ] {
            assert!(matches!(body(k, v), Err(CliError::Usage(_))), "{k}={v}");
        }
        assert!(body("Sub-project", "Nope").unwrap_err().to_string().contains("Billing"));
    }

    #[test]
    fn displays_stored_values() {
        let field = |t: &str, v: Value, cfg: Value| json!({"name": "F", "type": t, "value": v, "type_config": cfg});
        let opts = json!({"options":[{"id":"o-1","name":"Billing","orderindex":0},{"id":"o-2","name":"Quotes","orderindex":1}]});
        assert_eq!(display_value(&field("drop_down", json!(1), opts.clone())), Some("Quotes".into()));
        let labels = json!({"options":[{"id":"l-1","label":"Front"},{"id":"l-2","label":"Back"}]});
        assert_eq!(display_value(&field("labels", json!(["l-2", "l-1"]), labels)), Some("Back, Front".into()));
        assert_eq!(
            display_value(&field("users", json!([{"id":7,"username":"Jo"}]), json!({}))),
            Some("Jo (user_id: 7)".into())
        );
        assert_eq!(display_value(&field("checkbox", json!("true"), json!({}))), Some("yes".into()));
        assert_eq!(
            display_value(&field("automatic_progress", json!({"percent_complete": 40}), json!({}))),
            Some("40%".into())
        );
        assert_eq!(display_value(&field("short_text", json!("CRM"), json!({}))), Some("CRM".into()));
        assert_eq!(display_value(&field("short_text", Value::Null, json!({}))), None);
        assert_eq!(display_value(&field("drop_down", Value::Null, opts)), None);
        assert!(display_value(&field("date", json!("1797634800000"), json!({}))).unwrap().starts_with("2026-12-"));
    }

    #[test]
    fn assignment() {
        assert_eq!(split_assignment("A = b=c").unwrap(), ("A", "b=c"));
        assert!(split_assignment("nothing").is_err());
    }
}
