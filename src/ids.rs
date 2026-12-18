//! Task, list and URL identifiers.

use crate::client::Api;
use crate::error::{CliError, Result};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskRef {
    /// ClickUp's own id (`86abc1234`).
    Internal(String),
    /// A custom task id (`PROJ-1234`), upper-cased.
    Custom(String),
}

/// Accepts an internal id, a custom id or a task URL.
pub fn parse_task_ref(s: &str) -> Result<TaskRef> {
    let s = s.trim();
    let id = if s.starts_with("http://") || s.starts_with("https://") {
        let rest = s.split_once("://").map(|(_, r)| r).unwrap_or(s);
        let rest = rest.split(['?', '#']).next().unwrap_or(rest);
        let mut parts = rest.split('/').filter(|p| !p.is_empty());
        if parts.next() != Some("app.clickup.com") || parts.next() != Some("t") {
            return Err(CliError::Usage(format!("not a ClickUp task URL: {s}")));
        }
        let segments: Vec<&str> = parts.collect();
        match segments.as_slice() {
            [id] => *id,
            [team, id] if team.bytes().all(|b| b.is_ascii_digit()) => *id,
            _ => return Err(CliError::Usage(format!("not a ClickUp task URL: {s}"))),
        }
    } else {
        s.strip_prefix('#').unwrap_or(s)
    };
    if is_internal_id(id) {
        Ok(TaskRef::Internal(id.to_string()))
    } else if is_custom_id(id) {
        Ok(TaskRef::Custom(id.to_ascii_uppercase()))
    } else {
        Err(CliError::Usage(format!(
            "invalid task id: {s} (expected an id like 86abc1234, a custom id like PROJ-123 or a task URL)"
        )))
    }
}

fn is_internal_id(s: &str) -> bool {
    (6..=16).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

fn is_custom_id(s: &str) -> bool {
    match s.split_once('-') {
        Some((prefix, number)) => {
            !prefix.is_empty()
                && prefix.bytes().all(|b| b.is_ascii_alphabetic())
                && !number.is_empty()
                && number.bytes().all(|b| b.is_ascii_digit())
        }
        None => false,
    }
}

impl TaskRef {
    pub fn as_str(&self) -> &str {
        match self {
            TaskRef::Internal(s) | TaskRef::Custom(s) => s,
        }
    }

    /// Path and query of the task endpoint (`task/<id>`), custom ids resolved
    /// through the workspace.
    pub fn path_and_query(&self, team_id: &str) -> (String, Vec<(&'static str, String)>) {
        match self {
            TaskRef::Internal(id) => (format!("task/{id}"), Vec::new()),
            TaskRef::Custom(id) => {
                (format!("task/{id}"), vec![("custom_task_ids", "true".to_string()), ("team_id", team_id.to_string())])
            }
        }
    }
}

/// The internal id of a task (a GET of the task for a custom id).
pub fn resolve_internal_id(api: &Api, r: &TaskRef) -> Result<String> {
    match r {
        TaskRef::Internal(id) => Ok(id.clone()),
        TaskRef::Custom(_) => {
            let (path, query) = r.path_and_query(api.team_id());
            let task = api.get(&path, &query)?;
            task.get("id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| CliError::Other(format!("no id in the task {}", r.as_str())))
        }
    }
}

/// A list id, or a list URL (`.../v/li/<id>`).
pub fn parse_list_id(s: &str) -> Result<String> {
    let s = s.trim();
    let id = match s.find("/v/li/") {
        Some(pos) => s[pos + 6..].split(['/', '?', '#']).next().unwrap_or(""),
        None => s,
    };
    if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) {
        Ok(id.to_string())
    } else {
        Err(CliError::Usage(format!("invalid list id: {s} (expected a number or a list URL)")))
    }
}

/// A folder id, or the folder id of a `.../v/f/<folder_id>/<space_id>` URL.
pub fn parse_folder_id(s: &str) -> Result<String> {
    let s = s.trim();
    let id = match s.find("/v/f/") {
        Some(pos) => s[pos + 5..].split(['/', '?', '#']).next().unwrap_or(""),
        None => s,
    };
    if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) {
        Ok(id.to_string())
    } else {
        Err(CliError::Usage(format!("invalid folder id: {s} (expected a number or a folder URL)")))
    }
}

pub fn task_url(id: &str) -> String {
    format!("https://app.clickup.com/t/{id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn internal(s: &str) -> TaskRef {
        TaskRef::Internal(s.into())
    }

    fn custom(s: &str) -> TaskRef {
        TaskRef::Custom(s.into())
    }

    #[test]
    fn parses_forms() {
        assert_eq!(parse_task_ref("86abc1234").unwrap(), internal("86abc1234"));
        assert_eq!(parse_task_ref("PROJ-1234").unwrap(), custom("PROJ-1234"));
        assert_eq!(parse_task_ref("proj-1234").unwrap(), custom("PROJ-1234"));
        assert_eq!(parse_task_ref("https://app.clickup.com/t/86abc1234").unwrap(), internal("86abc1234"));
        assert_eq!(parse_task_ref("https://app.clickup.com/t/9999999/PROJ-1234").unwrap(), custom("PROJ-1234"));
        assert_eq!(parse_task_ref("https://app.clickup.com/t/86abc1234?comment=99#x").unwrap(), internal("86abc1234"));
        assert_eq!(parse_task_ref(" #86abc1234 ").unwrap(), internal("86abc1234"));
        assert!(matches!(parse_task_ref("hello world"), Err(CliError::Usage(_))));
        assert!(matches!(parse_task_ref("https://example.com/t/86abc1234"), Err(CliError::Usage(_))));
    }

    #[test]
    fn custom_query() {
        let (path, query) = custom("PROJ-1").path_and_query("9999999");
        assert_eq!(path, "task/PROJ-1");
        assert_eq!(query, vec![("custom_task_ids", "true".to_string()), ("team_id", "9999999".to_string())]);
        let (path, query) = internal("86abc1234").path_and_query("9999999");
        assert_eq!(path, "task/86abc1234");
        assert!(query.is_empty());
    }

    #[test]
    fn list_url() {
        assert_eq!(parse_list_id("https://app.clickup.com/9999999/v/li/901200000001").unwrap(), "901200000001");
        assert_eq!(parse_list_id("https://app.clickup.com/9999999/v/li/901200000001/view").unwrap(), "901200000001");
        assert_eq!(parse_list_id("901200000001").unwrap(), "901200000001");
        assert!(parse_list_id("abc").is_err());
    }

    #[test]
    fn resolves_custom_id() {
        use crate::client::{Method, testing::FakeTransport};
        let fake = FakeTransport::new();
        fake.on(Method::Get, "task/PROJ-7?custom_task_ids=true&team_id=9999999", 200, r#"{"id":"86abc7777"}"#);
        assert_eq!(resolve_internal_id(&fake.api(), &custom("PROJ-7")).unwrap(), "86abc7777");
    }
}
