//! `clickup-cli field list` and `clickup-cli tag list`.

use super::{Ctx, to_json};
use crate::error::Result;
use crate::ids::parse_list_id;
use crate::members::id_string;
use serde_json::Value;

/// The custom fields of a list, with their type and options.
pub fn list_fields(ctx: &Ctx, list: &str) -> Result<String> {
    let id = parse_list_id(list)?;
    let data = ctx.api.get(&format!("list/{id}/field"), &[])?;
    let fields = data.get("fields").and_then(Value::as_array).cloned().unwrap_or_default();
    if ctx.json() {
        return Ok(to_json(&Value::Array(fields)));
    }
    if fields.is_empty() {
        eprintln!("No custom field on this list.");
    }
    let mut out = String::new();
    for f in &fields {
        out.push_str(&format!(
            "{} ({}, field_id: {})",
            f.get("name").and_then(Value::as_str).unwrap_or("").trim(),
            f.get("type").and_then(Value::as_str).unwrap_or(""),
            id_string(f.get("id"))
        ));
        let options: Vec<String> = f
            .pointer("/type_config/options")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|o| o.get("name").or_else(|| o.get("label")).and_then(Value::as_str))
                    .map(|n| n.trim().to_string())
                    .collect()
            })
            .unwrap_or_default();
        if !options.is_empty() {
            out.push_str(&format!(" — options: {}", options.join(", ")));
        }
        out.push('\n');
    }
    Ok(out)
}

/// The tags of a space.
pub fn list_tags(ctx: &Ctx, space: &str) -> Result<String> {
    let data = ctx.api.get(&format!("space/{}/tag", space.trim()), &[])?;
    let mut tags = data.get("tags").and_then(Value::as_array).cloned().unwrap_or_default();
    tags.sort_by_key(|t| t.get("name").and_then(Value::as_str).unwrap_or("").to_lowercase());
    if ctx.json() {
        return Ok(to_json(&Value::Array(tags)));
    }
    if tags.is_empty() {
        eprintln!("No tag in this space.");
    }
    Ok(tags.iter().filter_map(|t| t.get("name").and_then(Value::as_str)).map(|n| format!("{n}\n")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{Method, testing::FakeTransport};
    use crate::commands::testing::ctx;
    use crate::output::OutputFormat;

    #[test]
    fn fields_with_options() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/list/901/field", 200, r#"{"fields":[
            {"id":"f1","name":"Sub-project","type":"drop_down","type_config":{"options":[{"id":"o1","name":"Billing"},{"id":"o2","name":"Quotes"}]}},
            {"id":"f2","name":"Areas","type":"labels","type_config":{"options":[{"id":"l1","label":"Front"}]}},
            {"id":"f3","name":"Notes ","type":"text","type_config":{}}]}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        assert_eq!(
            list_fields(&ctx, "901").unwrap(),
            "Sub-project (drop_down, field_id: f1) — options: Billing, Quotes\n\
             Areas (labels, field_id: f2) — options: Front\n\
             Notes (text, field_id: f3)\n"
        );
    }

    #[test]
    fn tags_of_a_space() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/space/90/tag", 200, r#"{"tags":[{"name":"payments"},{"name":"billing"}]}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Text);
        assert_eq!(list_tags(&ctx, "90").unwrap(), "billing\npayments\n");
    }

    #[test]
    fn no_tags_is_empty() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/space/90/tag", 200, r#"{"tags":[]}"#);
        let (ctx, _d) = ctx(&fake, OutputFormat::Json);
        assert_eq!(list_tags(&ctx, "90").unwrap().trim(), "[]");
    }
}
