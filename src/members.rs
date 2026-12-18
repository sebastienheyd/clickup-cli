//! Workspace members, the current user and member search.

use crate::cache::Cache;
use crate::client::Api;
use crate::error::{CliError, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use unicode_normalization::UnicodeNormalization;

pub const MEMBERS_TTL_S: u64 = 3600;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Member {
    pub id: u64,
    pub username: String,
    pub email: Option<String>,
}

impl Member {
    fn from_user(user: &Value) -> Option<Member> {
        Some(Member {
            id: user.get("id")?.as_u64()?,
            username: user.get("username").and_then(Value::as_str).unwrap_or("").to_string(),
            email: user.get("email").and_then(Value::as_str).map(str::to_string),
        })
    }
}

/// The members of the configured workspace (cached one hour).
pub fn team_members(api: &Api, cache: &Cache, refresh: bool) -> Result<Vec<Member>> {
    let team_id = api.team_id().to_string();
    let value = cache.get_or_fetch(&format!("members-{team_id}"), MEMBERS_TTL_S, refresh, || {
        let data = api.get("team", &[])?;
        let team = data
            .get("teams")
            .and_then(Value::as_array)
            .and_then(|teams| teams.iter().find(|t| id_string(t.get("id")) == team_id))
            .ok_or_else(|| CliError::NotFound(format!("workspace {team_id} not found for this token")))?;
        let members: Vec<Member> = team
            .get("members")
            .and_then(Value::as_array)
            .map(|m| m.iter().filter_map(|m| m.get("user").and_then(Member::from_user)).collect())
            .unwrap_or_default();
        Ok(json!(members))
    })?;
    serde_json::from_value(value).map_err(|e| CliError::Other(format!("invalid member cache: {e}")))
}

/// The user who owns the token (cached one hour).
pub fn current_user(api: &Api, cache: &Cache, refresh: bool) -> Result<Member> {
    // Keyed by a hash of the token: another account must not reuse this entry.
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        api.auth.token.hash(&mut h);
        format!("user-{:016x}", h.finish())
    };
    let value = cache.get_or_fetch(&key, MEMBERS_TTL_S, refresh, || {
        let data = api.get("user", &[])?;
        let member = data
            .get("user")
            .and_then(Member::from_user)
            .ok_or_else(|| CliError::Other("no user in the response of GET /user".into()))?;
        Ok(json!(member))
    })?;
    serde_json::from_value(value).map_err(|e| CliError::Other(format!("invalid user cache: {e}")))
}

/// A JSON id (number or string) as a string.
pub fn id_string(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// Lower case, accents removed, trimmed: "Hélène " → "helene".
pub fn normalize(text: &str) -> String {
    text.nfd().filter(|c| !('\u{0300}'..='\u{036f}').contains(c)).collect::<String>().to_lowercase().trim().to_string()
}

/// Members whose name or e-mail equals the query, else those containing all its words.
pub fn find_members(query: &str, members: &[Member]) -> Vec<Member> {
    let trimmed = query.trim();
    let needle = normalize(trimmed.strip_prefix('@').unwrap_or(trimmed));
    if needle.is_empty() {
        return Vec::new();
    }
    let email = |m: &Member| normalize(m.email.as_deref().unwrap_or(""));
    let exact: Vec<Member> =
        members.iter().filter(|m| normalize(&m.username) == needle || email(m) == needle).cloned().collect();
    if !exact.is_empty() {
        return exact;
    }
    let words: Vec<&str> = needle.split_whitespace().collect();
    members
        .iter()
        .filter(|m| {
            let haystack = format!("{} {}", normalize(&m.username), email(m));
            words.iter().all(|w| haystack.contains(w))
        })
        .cloned()
        .collect()
}

/// `[@Name](#user_mention#<id>)`, the mention syntax of comments.
pub fn mention(id: u64, name: &str) -> String {
    crate::richtext::from_quill::user_mention_markdown(&id.to_string(), name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(id: u64, name: &str, email: &str) -> Member {
        Member { id, username: name.into(), email: Some(email.into()) }
    }

    #[test]
    fn accent_and_case_insensitive() {
        let members = vec![member(1, "Hélène DUPRÉ", "hd@example.com"), member(2, "Paul Martin", "pm@example.com")];
        assert_eq!(find_members("helene", &members), vec![members[0].clone()]);
        assert_eq!(find_members("@dupre", &members), vec![members[0].clone()]);
        assert_eq!(find_members("PM@EXAMPLE.COM", &members), vec![members[1].clone()]);
        assert!(find_members("  ", &members).is_empty());
    }

    #[test]
    fn exact_match_wins() {
        let members = vec![member(1, "Amar Ouali", "a@example.com"), member(2, "Amaro Oualid", "b@example.com")];
        assert_eq!(find_members("amar ouali", &members), vec![members[0].clone()]);
        assert_eq!(find_members("ouali", &members).len(), 2);
    }

    #[test]
    fn mention_escapes_brackets() {
        assert_eq!(mention(1, "a[b]"), "[@a\\[b\\]](#user_mention#1)");
        assert_eq!(mention(7, "Jean Dupont"), "[@Jean Dupont](#user_mention#7)");
    }

    #[test]
    fn current_user_cache_is_per_token() {
        use crate::client::{Method, testing::FakeTransport};
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/v2/user", 200, r#"{"user":{"id":1,"username":"A"}}"#);
        fake.on(Method::Get, "/v2/user", 200, r#"{"user":{"id":2,"username":"B"}}"#);
        let dir = tempfile::TempDir::new().unwrap();
        let cache = Cache::new(dir.path().to_path_buf());
        assert_eq!(current_user(&fake.api(), &cache, false).unwrap().id, 1);
        let mut other = fake.api();
        other.auth.token = "pk_other".into();
        assert_eq!(current_user(&other, &cache, false).unwrap().id, 2);
    }

    #[test]
    fn members_of_configured_team() {
        use crate::client::{Method, testing::FakeTransport};
        let fake = FakeTransport::new();
        fake.on(
            Method::Get,
            "/v2/team",
            200,
            r#"{"teams":[{"id":"1","members":[{"user":{"id":5,"username":"Other"}}]},
                {"id":"9999999","members":[{"user":{"id":10,"username":"Jean","email":"j@example.com"}},{"user":{}}]}]}"#,
        );
        let dir = tempfile::TempDir::new().unwrap();
        let cache = Cache::new(dir.path().to_path_buf());
        let members = team_members(&fake.api(), &cache, false).unwrap();
        assert_eq!(members, vec![member(10, "Jean", "j@example.com")]);
        // Second call from the cache: no new request.
        team_members(&fake.api(), &cache, false).unwrap();
        assert_eq!(fake.requests().len(), 1);
    }
}
