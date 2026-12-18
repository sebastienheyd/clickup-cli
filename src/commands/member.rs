//! `clickup-cli member search`.

use super::{Ctx, to_json};
use crate::error::Result;
use crate::members::{find_members, mention, team_members};
use serde_json::json;

pub fn search(ctx: &Ctx, query: &str) -> Result<String> {
    let members = team_members(&ctx.api, &ctx.cache, ctx.refresh)?;
    let found = find_members(query, &members);
    if found.is_empty() && !ctx.json() {
        eprintln!("No workspace member matches \"{query}\".");
        return Ok(String::new());
    }
    if ctx.json() {
        let list: Vec<_> = found
            .iter()
            .map(|m| json!({ "id": m.id, "username": m.username, "email": m.email, "mention": mention(m.id, &m.username) }))
            .collect();
        return Ok(to_json(&json!(list)));
    }
    let mut out = String::new();
    for m in &found {
        let email = m.email.as_deref().map(|e| format!(" <{e}>")).unwrap_or_default();
        out.push_str(&format!("{} (user_id: {}){email} — {}\n", m.username, m.id, mention(m.id, &m.username)));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{Method, testing::FakeTransport};
    use crate::commands::testing::ctx;
    use crate::output::OutputFormat;

    const TEAM: &str = r#"{"teams":[{"id":"9999999","members":[
        {"user":{"id":11,"username":"Jean Dupont","email":"jean@example.com"}},
        {"user":{"id":12,"username":"Jeanne Roe","email":"jeanne@example.com"}}]}]}"#;

    #[test]
    fn text_lists_matches_with_mention() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/team", 200, TEAM);
        let (ctx, _dir) = ctx(&fake, OutputFormat::Text);
        let out = search(&ctx, "jean").unwrap();
        assert_eq!(
            out,
            "Jean Dupont (user_id: 11) <jean@example.com> — [@Jean Dupont](#user_mention#11)\n\
             Jeanne Roe (user_id: 12) <jeanne@example.com> — [@Jeanne Roe](#user_mention#12)\n"
        );
    }

    #[test]
    fn json_has_mention_field() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/team", 200, TEAM);
        let (ctx, _dir) = ctx(&fake, OutputFormat::Json);
        let out: serde_json::Value = serde_json::from_str(&search(&ctx, "jean dupont").unwrap()).unwrap();
        assert_eq!(out[0]["id"], 11);
        assert_eq!(out[0]["mention"], "[@Jean Dupont](#user_mention#11)");
        assert_eq!(out.as_array().unwrap().len(), 1);
    }

    #[test]
    fn no_match_is_empty() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/team", 200, TEAM);
        let (ctx, _dir) = ctx(&fake, OutputFormat::Text);
        assert_eq!(search(&ctx, "zorro").unwrap(), "");
    }
}
