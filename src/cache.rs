//! Disk cache with a time to live, for data that rarely changes.

use crate::error::Result;
use serde_json::{Value, json};
use std::path::PathBuf;

pub struct Cache {
    pub dir: PathBuf,
    pub now_s: Box<dyn Fn() -> u64>,
}

impl Cache {
    pub fn new(dir: PathBuf) -> Cache {
        Cache { dir, now_s: Box::new(|| crate::client::system_now_ms() / 1000) }
    }

    /// The cached value of `key` if younger than `ttl_s` (and `refresh` is false),
    /// else the fetched value, stored for next time.
    pub fn get_or_fetch(
        &self,
        key: &str,
        ttl_s: u64,
        refresh: bool,
        fetch: impl FnOnce() -> Result<Value>,
    ) -> Result<Value> {
        let path = self.dir.join(format!("{key}.json"));
        let now = (self.now_s)();
        if !refresh
            && let Some(entry) =
                std::fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok())
            && let (Some(stored_at), Some(value)) = (entry.get("stored_at").and_then(Value::as_u64), entry.get("value"))
            && now.saturating_sub(stored_at) < ttl_s
        {
            return Ok(value.clone());
        }
        let value = fetch()?;
        let entry = json!({ "stored_at": now, "value": value });
        // The cache is an optimisation: failing to write it is not an error.
        let _ = crate::config::write_private(&path, entry.to_string().as_bytes());
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    fn cache_at(dir: &std::path::Path, now: Rc<Cell<u64>>) -> Cache {
        Cache { dir: dir.to_path_buf(), now_s: Box::new(move || now.get()) }
    }

    #[test]
    fn fresh_value_skips_fetch() {
        let dir = tempfile::TempDir::new().unwrap();
        let now = Rc::new(Cell::new(1000));
        let cache = cache_at(dir.path(), now.clone());
        assert_eq!(cache.get_or_fetch("k", 3600, false, || Ok(json!(1))).unwrap(), json!(1));
        now.set(1000 + 3599);
        let v = cache.get_or_fetch("k", 3600, false, || panic!("should not fetch")).unwrap();
        assert_eq!(v, json!(1));
    }

    #[test]
    fn expired_value_refetches() {
        let dir = tempfile::TempDir::new().unwrap();
        let now = Rc::new(Cell::new(1000));
        let cache = cache_at(dir.path(), now.clone());
        cache.get_or_fetch("k", 3600, false, || Ok(json!(1))).unwrap();
        now.set(1000 + 3601);
        assert_eq!(cache.get_or_fetch("k", 3600, false, || Ok(json!(2))).unwrap(), json!(2));
    }

    #[test]
    fn refresh_forces_fetch() {
        let dir = tempfile::TempDir::new().unwrap();
        let cache = cache_at(dir.path(), Rc::new(Cell::new(1000)));
        cache.get_or_fetch("k", 3600, false, || Ok(json!(1))).unwrap();
        assert_eq!(cache.get_or_fetch("k", 3600, true, || Ok(json!(3))).unwrap(), json!(3));
    }

    #[test]
    fn cache_file_is_private_and_corrupt_file_refetches() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::TempDir::new().unwrap();
        let cache = cache_at(&dir.path().join("sub"), Rc::new(Cell::new(1000)));
        cache.get_or_fetch("k", 3600, false, || Ok(json!(1))).unwrap();
        let file = dir.path().join("sub/k.json");
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        std::fs::write(&file, "not json").unwrap();
        assert_eq!(cache.get_or_fetch("k", 3600, false, || Ok(json!(4))).unwrap(), json!(4));
    }
}
