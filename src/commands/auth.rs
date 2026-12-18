//! `clickup-cli auth login|status|token`.

use super::to_json;
use crate::client::Api;
use crate::config::{self, Config, Env, TokenSource};
use crate::error::{CliError, Result};
use crate::members::id_string;
use serde_json::{Value, json};
use std::path::Path;

/// Chooses a workspace among `(id, name)` pairs, interactively.
pub type Chooser<'a> = &'a dyn Fn(&[(String, String)]) -> Result<String>;

/// Validates the token held by `api`, picks the workspace and writes the configuration.
pub fn login(api: &Api, path: &Path, team: Option<&str>, choose: Option<Chooser>) -> Result<String> {
    let user = api.get("user", &[])?;
    let user = user.get("user").cloned().unwrap_or(Value::Null);
    let teams = workspaces(api)?;
    let team_id = match team {
        Some(t) => teams.iter().find(|(id, _)| id == t).map(|(id, _)| id.clone()).ok_or_else(|| {
            CliError::Usage(format!("this token has no access to workspace {t}; available: {}", list(&teams)))
        })?,
        None => match teams.as_slice() {
            [] => return Err(CliError::Auth("this token has access to no workspace".into())),
            [(id, _)] => id.clone(),
            _ => match choose {
                Some(choose) => choose(&teams)?,
                None => {
                    return Err(CliError::Usage(format!(
                        "this token has access to several workspaces, choose one with --team: {}",
                        list(&teams)
                    )));
                }
            },
        },
    };
    let name = teams.iter().find(|(id, _)| *id == team_id).map(|(_, n)| n.clone()).unwrap_or_default();
    config::save_config(path, &Config { token: Some(api.auth.token.clone()), team_id: Some(team_id.clone()) })?;
    Ok(format!(
        "Logged in as {} (user_id: {}), workspace {name} ({team_id})\n",
        user.get("username").and_then(Value::as_str).unwrap_or(""),
        id_string(user.get("id"))
    ))
}

/// The workspaces the token can access: `(id, name)`.
fn workspaces(api: &Api) -> Result<Vec<(String, String)>> {
    let data = api.get("team", &[])?;
    Ok(data
        .get("teams")
        .and_then(Value::as_array)
        .map(|teams| {
            teams
                .iter()
                .map(|t| (id_string(t.get("id")), t.get("name").and_then(Value::as_str).unwrap_or("").to_string()))
                .collect()
        })
        .unwrap_or_default())
}

fn list(teams: &[(String, String)]) -> String {
    teams.iter().map(|(id, name)| format!("{id} ({name})")).collect::<Vec<_>>().join(", ")
}

/// The logged in user, the workspace and the source of the token.
pub fn status(api: &Api, path: &Path, json_output: bool) -> Result<String> {
    let user = api.get("user", &[])?;
    let user = user.get("user").cloned().unwrap_or(Value::Null);
    let team_id = api.team_id().to_string();
    let name = workspaces(api)?.into_iter().find(|(id, _)| *id == team_id).map(|(_, n)| n);
    let source = match api.auth.token_source {
        TokenSource::Env => "environment (CLICKUP_API_KEY)".to_string(),
        TokenSource::File => format!("config file {}", path.display()),
    };
    if json_output {
        return Ok(to_json(&json!({
            "user": user,
            "workspace": { "id": team_id, "name": name },
            "token_source": match api.auth.token_source { TokenSource::Env => "environment", TokenSource::File => "config_file" },
            "config_path": path.display().to_string(),
        })));
    }
    let workspace = match name {
        Some(n) => format!("{n} ({team_id})"),
        None => format!("{team_id} (not accessible with this token)"),
    };
    Ok(format!(
        "Logged in as {} (user_id: {})\nWorkspace: {workspace}\nToken: {source}\n",
        user.get("username").and_then(Value::as_str).unwrap_or(""),
        id_string(user.get("id"))
    ))
}

/// The token alone, for scripts.
pub fn token(env: Env, path: &Path) -> Result<String> {
    let token = match env("CLICKUP_API_KEY") {
        Some(t) => t,
        None => config::load_config(path)?
            .token
            .filter(|t| !t.is_empty())
            .ok_or_else(|| CliError::Auth("not authenticated: run `clickup-cli auth login`".into()))?,
    };
    Ok(format!("{token}\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{Method, testing::FakeTransport};

    const USER: &str = r#"{"user":{"id":42,"username":"Jean Dupont","email":"j@example.com"}}"#;

    #[test]
    fn single_team_is_selected() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/user", 200, USER);
        fake.on(Method::Get, "/team", 200, r#"{"teams":[{"id":"1234567","name":"Acme"}]}"#);
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("config.toml");
        let out = login(&fake.api(), &path, None, None).unwrap();
        assert_eq!(out, "Logged in as Jean Dupont (user_id: 42), workspace Acme (1234567)\n");
        let c = config::load_config(&path).unwrap();
        assert_eq!(c, Config { token: Some("pk_test".into()), team_id: Some("1234567".into()) });
    }

    #[test]
    fn several_teams_need_choice_when_not_interactive() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/user", 200, USER);
        fake.on(Method::Get, "/team", 200, r#"{"teams":[{"id":"111","name":"A"},{"id":"222","name":"B"}]}"#);
        let dir = tempfile::TempDir::new().unwrap();
        let err = login(&fake.api(), &dir.path().join("c.toml"), None, None).unwrap_err();
        assert!(matches!(err, CliError::Usage(_)));
        let msg = err.to_string();
        assert!(msg.contains("111") && msg.contains("222") && msg.contains("--team"), "{msg}");
    }

    #[test]
    fn team_option_and_chooser() {
        let teams = r#"{"teams":[{"id":"111","name":"A"},{"id":"222","name":"B"}]}"#;
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("c.toml");

        let fake = FakeTransport::new();
        fake.on(Method::Get, "/user", 200, USER);
        fake.on(Method::Get, "/team", 200, teams);
        login(&fake.api(), &path, Some("222"), None).unwrap();
        assert_eq!(config::load_config(&path).unwrap().team_id.as_deref(), Some("222"));

        let fake = FakeTransport::new();
        fake.on(Method::Get, "/user", 200, USER);
        fake.on(Method::Get, "/team", 200, teams);
        let chooser = |t: &[(String, String)]| Ok(t[0].0.clone());
        login(&fake.api(), &path, None, Some(&chooser)).unwrap();
        assert_eq!(config::load_config(&path).unwrap().team_id.as_deref(), Some("111"));

        let fake = FakeTransport::new();
        fake.on(Method::Get, "/user", 200, USER);
        fake.on(Method::Get, "/team", 200, teams);
        assert!(matches!(login(&fake.api(), &path, Some("333"), None), Err(CliError::Usage(_))));
    }

    #[test]
    fn invalid_token_is_auth_error() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/user", 401, r#"{"err":"Token invalid","ECODE":"OAUTH_019"}"#);
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("c.toml");
        assert_eq!(login(&fake.api(), &path, None, None).unwrap_err().exit_code(), 3);
        assert!(!path.exists());
    }

    #[test]
    fn status_shows_user_workspace_and_source() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/user", 200, USER);
        fake.on(Method::Get, "/team", 200, r#"{"teams":[{"id":"9999999","name":"Acme"}]}"#);
        let out = status(&fake.api(), Path::new("/cfg/config.toml"), false).unwrap();
        assert_eq!(
            out,
            "Logged in as Jean Dupont (user_id: 42)\nWorkspace: Acme (9999999)\nToken: config file /cfg/config.toml\n"
        );
    }

    #[test]
    fn token_prints_token_only() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("c.toml");
        config::save_config(&path, &Config { token: Some("pk_file".into()), team_id: None }).unwrap();
        assert_eq!(token(&|_| None, &path).unwrap(), "pk_file\n");
        assert_eq!(token(&|k| (k == "CLICKUP_API_KEY").then(|| "pk_env".into()), &path).unwrap(), "pk_env\n");
        let empty = dir.path().join("none.toml");
        assert_eq!(token(&|_| None, &empty).unwrap_err().exit_code(), 3);
    }
}
