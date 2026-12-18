//! One module per command; each returns what it prints on stdout.

pub mod api;
pub mod auth;
pub mod checklist;
pub mod comment;
pub mod doc;
pub mod field;
pub mod folder;
pub mod list;
pub mod member;
pub mod space;
pub mod task_attach;
pub mod task_create;
pub mod task_delete;
pub mod task_extra;
pub mod task_search;
pub mod task_update;
pub mod task_view;
pub mod time;

use crate::cache::Cache;
use crate::client::Api;
use crate::config;
use crate::error::Result;
use crate::output::OutputFormat;

/// What an authenticated command needs.
pub struct Ctx {
    pub api: Api,
    pub cache: Cache,
    pub output: OutputFormat,
    pub refresh: bool,
}

impl Ctx {
    /// Builds the context from the environment and the configuration file.
    pub fn from_env(output: OutputFormat, refresh: bool) -> Result<Ctx> {
        Ctx::from_env_with(&config::process_env, output, refresh)
    }

    /// A missing or unreadable configuration is reported at the first request,
    /// so that argument errors (exit 2) come first.
    pub fn from_env_with(env: config::Env, output: OutputFormat, refresh: bool) -> Result<Ctx> {
        let auth = config::load_config(&config::config_path(env)).and_then(|file| config::resolve_auth(env, &file));
        let api = match auth {
            Ok(auth) => Api::new(auth),
            Err(e) => {
                let empty = config::Auth {
                    token: String::new(),
                    team_id: String::new(),
                    token_source: config::TokenSource::File,
                };
                let mut api = Api::new(empty);
                api.auth_error = Some(e.to_string());
                api
            }
        };
        Ok(Ctx { api, cache: Cache::new(config::cache_dir(env)), output, refresh })
    }

    pub fn json(&self) -> bool {
        self.output == OutputFormat::Json
    }
}

/// Pretty JSON followed by a newline.
pub fn to_json(v: &serde_json::Value) -> String {
    let mut s = serde_json::to_string_pretty(v).unwrap_or_default();
    s.push('\n');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_token_fails_at_the_first_request() {
        let dir = tempfile::TempDir::new().unwrap();
        let home = dir.path().to_string_lossy().to_string();
        let env =
            move |k: &str| if k == "XDG_CONFIG_HOME" || k == "XDG_CACHE_HOME" { Some(home.clone()) } else { None };
        let ctx = Ctx::from_env_with(&env, OutputFormat::Text, false).expect("no error before a request");
        let err = ctx.api.get("user", &[]).unwrap_err();
        assert_eq!(err.exit_code(), 3, "{err}");
        assert!(err.to_string().contains("auth login"), "{err}");
    }
}

#[cfg(test)]
pub mod testing {
    use super::*;
    use crate::client::testing::FakeTransport;

    /// A context on a fake transport, with a private cache directory.
    pub fn ctx(fake: &FakeTransport, output: OutputFormat) -> (Ctx, tempfile::TempDir) {
        let dir = tempfile::TempDir::new().unwrap();
        let mut cache = Cache::new(dir.path().to_path_buf());
        cache.now_s = Box::new(|| 1_800_000_000);
        (Ctx { api: fake.api(), cache, output, refresh: false }, dir)
    }
}
