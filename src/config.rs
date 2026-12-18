//! Configuration file and environment variables.

use crate::error::{CliError, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenSource {
    Env,
    File,
}

#[derive(Debug, Clone)]
pub struct Auth {
    pub token: String,
    pub team_id: String,
    pub token_source: TokenSource,
}

pub type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

/// Reads a variable from the process environment, ignoring empty values.
pub fn process_env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

/// `$XDG_CONFIG_HOME/clickup-cli/config.toml`, else `$HOME/.config/clickup-cli/config.toml`.
pub fn config_path(env: Env) -> PathBuf {
    base_dir(env, "XDG_CONFIG_HOME", ".config").join("config.toml")
}

/// `$XDG_CACHE_HOME/clickup-cli`, else `$HOME/.cache/clickup-cli`.
pub fn cache_dir(env: Env) -> PathBuf {
    base_dir(env, "XDG_CACHE_HOME", ".cache")
}

fn base_dir(env: Env, xdg_var: &str, home_sub: &str) -> PathBuf {
    let base = match env(xdg_var) {
        Some(x) if !x.is_empty() => PathBuf::from(x),
        _ => PathBuf::from(env("HOME").unwrap_or_else(|| ".".into())).join(home_sub),
    };
    base.join("clickup-cli")
}

/// Loads the configuration file; a missing file is an empty configuration.
pub fn load_config(path: &Path) -> Result<Config> {
    match std::fs::read_to_string(path) {
        // The parser's message quotes the faulty line, which may hold the token:
        // only its line number is shown.
        Ok(s) => toml::from_str(&s).map_err(|e| {
            let line = e.span().map(|r| s[..r.start.min(s.len())].matches('\n').count() + 1).unwrap_or(1);
            CliError::Auth(format!(
                "invalid configuration file {} (line {line}): fix it or run `clickup-cli auth login`",
                path.display()
            ))
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(CliError::Other(format!("cannot read {}: {e}", path.display()))),
    }
}

/// Writes the configuration file with mode 0600, creating its directory.
pub fn save_config(path: &Path, c: &Config) -> Result<()> {
    let text = toml::to_string(c).map_err(|e| CliError::Other(e.to_string()))?;
    write_private(path, text.as_bytes())
}

/// Writes a file readable by its owner only (mode 0600), creating its directory.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    // The mode above only applies to new files.
    f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    f.write_all(bytes)?;
    Ok(())
}

/// Token: `CLICKUP_API_KEY`, else the file. Workspace: `CLICKUP_TEAM_ID`, else the file.
pub fn resolve_auth(env: Env, file: &Config) -> Result<Auth> {
    let (token, token_source) = match env("CLICKUP_API_KEY") {
        Some(t) => (Some(t), TokenSource::Env),
        None => (file.token.clone().filter(|t| !t.is_empty()), TokenSource::File),
    };
    let team_id = env("CLICKUP_TEAM_ID").or_else(|| file.team_id.clone().filter(|t| !t.is_empty()));
    match (token, team_id) {
        (Some(token), Some(team_id)) => Ok(Auth { token, team_id, token_source }),
        (None, _) => Err(CliError::Auth(
            "not authenticated: no ClickUp token found, run `clickup-cli auth login` or set CLICKUP_API_KEY".into(),
        )),
        (Some(_), None) => {
            Err(CliError::Auth("no workspace configured: run `clickup-cli auth login` or set CLICKUP_TEAM_ID".into()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        move |k: &str| map.get(k).cloned()
    }

    #[test]
    fn env_overrides_file() {
        let env = env_of(&[("CLICKUP_API_KEY", "pk_env")]);
        let file = Config { token: Some("pk_file".into()), team_id: Some("1".into()) };
        let auth = resolve_auth(&env, &file).unwrap();
        assert_eq!(auth.token, "pk_env");
        assert_eq!(auth.token_source, TokenSource::Env);
        assert_eq!(auth.team_id, "1");
    }

    #[test]
    fn file_token_when_no_env() {
        let env = env_of(&[("CLICKUP_TEAM_ID", "7")]);
        let file = Config { token: Some("pk_file".into()), team_id: Some("1".into()) };
        let auth = resolve_auth(&env, &file).unwrap();
        assert_eq!(auth.token, "pk_file");
        assert_eq!(auth.token_source, TokenSource::File);
        assert_eq!(auth.team_id, "7");
    }

    #[test]
    fn missing_team_is_auth_error() {
        let env = env_of(&[("CLICKUP_API_KEY", "pk_env")]);
        let err = resolve_auth(&env, &Config::default()).unwrap_err();
        assert!(matches!(err, CliError::Auth(_)));
        assert_eq!(err.exit_code(), 3);
        assert!(err.to_string().contains("clickup-cli auth login"));
    }

    #[test]
    fn save_sets_0600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("sub/config.toml");
        let c = Config { token: Some("pk_1".into()), team_id: Some("9".into()) };
        save_config(&path, &c).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(load_config(&path).unwrap(), c);
    }

    #[test]
    fn malformed_config_hides_the_token() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "token = pk_SECRET123\n").unwrap();
        let err = load_config(&path).unwrap_err();
        assert_eq!(err.exit_code(), 3, "{err}");
        assert!(!err.to_string().contains("pk_SECRET123"), "{err}");
        assert!(err.to_string().contains("line 1"), "{err}");
    }

    #[test]
    fn missing_file_is_default() {
        let dir = tempfile::TempDir::new().unwrap();
        assert_eq!(load_config(&dir.path().join("none.toml")).unwrap(), Config::default());
    }

    #[test]
    fn xdg_config_home_wins() {
        let env = env_of(&[("XDG_CONFIG_HOME", "/x"), ("HOME", "/home/u")]);
        assert_eq!(config_path(&env), PathBuf::from("/x/clickup-cli/config.toml"));
        let env = env_of(&[("HOME", "/home/u")]);
        assert_eq!(config_path(&env), PathBuf::from("/home/u/.config/clickup-cli/config.toml"));
    }
}
