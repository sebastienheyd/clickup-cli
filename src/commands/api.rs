//! `clickup-cli api`: any request to the ClickUp API, in the spirit of `glab api`.

use crate::client::{Api, Method, error_from_body};
use crate::error::{CliError, Result};
use crate::output::read_file_or_stdin;
use serde_json::{Map, Value};
use std::path::PathBuf;

pub struct ApiArgs {
    pub path: String,
    pub method: Option<String>,
    pub raw_fields: Vec<String>,
    pub fields: Vec<String>,
    pub input: Option<PathBuf>,
    pub headers: Vec<String>,
    /// Follow `page` numbers or `next_cursor` and merge the result arrays (GET only).
    pub paginate: bool,
}

/// What `clickup-cli api` prints, and the error that sets its exit code.
pub struct Outcome {
    pub stdout: String,
    pub error: Option<CliError>,
}

pub fn run(api: &Api, args: &ApiArgs) -> Result<Outcome> {
    let method = match &args.method {
        Some(m) => Method::parse(m)?,
        None => Method::Get,
    };
    let has_fields = !args.raw_fields.is_empty() || !args.fields.is_empty();
    if args.input.is_some() && has_fields {
        return Err(CliError::Usage("--input cannot be combined with -f/--raw-field or -F/--field".into()));
    }
    let mut fields: Vec<(String, Value)> = Vec::new();
    for f in &args.raw_fields {
        let (k, v) = split_field(f)?;
        fields.push((k, Value::String(v)));
    }
    for f in &args.fields {
        let (k, v) = split_field(f)?;
        fields.push((k, typed_value(&v)?));
    }
    let headers = args
        .headers
        .iter()
        .map(|h| {
            h.split_once(':')
                .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
                .ok_or_else(|| CliError::Usage(format!("invalid header: {h} (expected 'Name: value')")))
        })
        .collect::<Result<Vec<_>>>()?;

    let (query, body): (Vec<(&str, String)>, Option<Value>) = if let Some(input) = &args.input {
        let text = read_file_or_stdin(input)?;
        let body =
            serde_json::from_str(&text).map_err(|e| CliError::Usage(format!("--input is not valid JSON: {e}")))?;
        (Vec::new(), Some(body))
    } else if method == Method::Get || method == Method::Delete {
        let query = fields
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())))
            .collect();
        (query, None)
    } else if has_fields {
        (Vec::new(), Some(body_of(fields)?))
    } else {
        (Vec::new(), None)
    };

    if args.paginate {
        if method != Method::Get {
            return Err(CliError::Usage("--paginate works with GET requests only".into()));
        }
        return paginate(api, &args.path, query, &headers);
    }
    let resp = api.raw(method, &args.path, &query, body.as_ref(), &headers)?;
    let text = resp.text();
    let mut stdout = match serde_json::from_str::<Value>(&text) {
        Ok(v) => serde_json::to_string_pretty(&v).unwrap_or(text.clone()),
        Err(_) => text.clone(),
    };
    if !stdout.is_empty() && !stdout.ends_with('\n') {
        stdout.push('\n');
    }
    let error = (resp.status >= 400).then(|| error_from_body(resp.status, &text, &args.path));
    Ok(Outcome { stdout, error })
}

/// A JSON body: `key[]` fields build an array, a plain key given twice is an error.
fn body_of(fields: Vec<(String, Value)>) -> Result<Value> {
    let mut map = Map::new();
    for (k, v) in fields {
        if let Some(name) = k.strip_suffix("[]") {
            match map.entry(name.to_string()).or_insert_with(|| Value::Array(Vec::new())) {
                Value::Array(a) => a.push(v),
                _ => return Err(CliError::Usage(format!("field {name} given both as {name} and {name}[]"))),
            }
        } else if map.insert(k.clone(), v).is_some() {
            return Err(CliError::Usage(format!("field {k} given twice (use {k}[]=… for an array)")));
        }
    }
    Ok(Value::Object(map))
}

pub const MAX_PAGES: usize = 100;

/// Pages of a GET: `page=0,1,…` until `last_page` or an empty page, or `cursor` while
/// the answer has a `next_cursor`. The first array of each page is concatenated.
fn paginate(api: &Api, path: &str, query: Vec<(&str, String)>, headers: &[(String, String)]) -> Result<Outcome> {
    let mut merged: Option<Value> = None;
    let mut cursor: Option<String> = None;
    let mut previous: Option<Vec<Value>> = None;
    let mut complete = false;
    for page in 0..MAX_PAGES {
        let mut q = query.clone();
        match &cursor {
            Some(c) => q.push(("cursor", c.clone())),
            None if !path.starts_with("v3/") => q.push(("page", page.to_string())),
            None => {}
        }
        let resp = api.raw(Method::Get, path, &q, None, headers)?;
        let text = resp.text();
        if resp.status >= 400 {
            let mut stdout = text.clone();
            stdout.push('\n');
            return Ok(Outcome { stdout, error: Some(error_from_body(resp.status, &text, path)) });
        }
        let value: Value = serde_json::from_str(&text)
            .map_err(|e| CliError::Other(format!("invalid JSON from ClickUp for {path}: {e}")))?;
        let key = value.as_object().and_then(|o| o.iter().find(|(_, v)| v.is_array()).map(|(k, _)| k.clone()));
        let items = key.as_ref().and_then(|k| value.get(k)).and_then(Value::as_array).cloned().unwrap_or_default();
        let next = value.get("next_cursor").and_then(Value::as_str).filter(|c| !c.is_empty()).map(str::to_string);
        let last = value.get("last_page") == Some(&Value::Bool(true));
        // An endpoint that ignores `page` answers the same page again: stop there.
        if next.is_none() && !items.is_empty() && previous.as_ref() == Some(&items) {
            complete = true;
            break;
        }
        previous = Some(items.clone());
        match (&mut merged, &key) {
            (Some(m), Some(k)) => {
                if let Some(Value::Array(all)) = m.get_mut(k) {
                    all.extend(items.iter().cloned());
                }
            }
            _ => merged = Some(value.clone()),
        }
        let done = match &next {
            Some(_) => false,
            // v3 pages only by cursor.
            None if cursor.is_some() || value.get("next_cursor").is_some() || path.starts_with("v3/") => true,
            None => last || items.is_empty() || key.is_none(),
        };
        cursor = next;
        if done {
            complete = true;
            break;
        }
    }
    if !complete {
        eprintln!("warning: stopped after {MAX_PAGES} pages: the result is incomplete");
    }
    let mut merged = merged.unwrap_or(Value::Null);
    if let Some(o) = merged.as_object_mut()
        && complete
    {
        o.remove("next_cursor");
        if o.contains_key("last_page") {
            o.insert("last_page".into(), Value::Bool(true));
        }
    }
    let mut stdout = serde_json::to_string_pretty(&merged).unwrap_or_default();
    stdout.push('\n');
    Ok(Outcome { stdout, error: None })
}

fn split_field(f: &str) -> Result<(String, String)> {
    match f.split_once('=') {
        Some((k, v)) if !k.is_empty() => Ok((k.to_string(), v.to_string())),
        _ => Err(CliError::Usage(format!("invalid field: {f} (expected key=value)"))),
    }
}

/// `true`, `false`, `null`, numbers and `@file` (the file content, `@-` for stdin).
fn typed_value(v: &str) -> Result<Value> {
    Ok(match v {
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        "null" => Value::Null,
        _ => {
            if let Some(path) = v.strip_prefix('@') {
                Value::String(read_file_or_stdin(&PathBuf::from(path))?)
            } else if let Ok(i) = v.parse::<i64>() {
                Value::from(i)
            } else if let Some(n) =
                v.parse::<f64>().ok().filter(|f| f.is_finite()).and_then(serde_json::Number::from_f64)
            {
                Value::Number(n)
            } else {
                Value::String(v.to_string())
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::testing::FakeTransport;

    fn args(path: &str) -> ApiArgs {
        ApiArgs {
            path: path.into(),
            method: None,
            raw_fields: vec![],
            fields: vec![],
            input: None,
            headers: vec![],
            paginate: false,
        }
    }

    #[test]
    fn repeated_body_key_is_usage_error() {
        let fake = FakeTransport::new();
        let mut a = args("task/x");
        a.method = Some("PUT".into());
        a.raw_fields = vec!["name=a".into(), "name=b".into()];
        assert!(matches!(run(&fake.api(), &a), Err(CliError::Usage(_))));
    }

    #[test]
    fn bracket_keys_build_arrays() {
        let fake = FakeTransport::new();
        fake.on(Method::Post, "/task/x/tag", 200, "{}");
        let mut a = args("task/x/tag");
        a.method = Some("POST".into());
        a.raw_fields = vec!["names[]=a".into(), "names[]=b".into()];
        a.fields = vec!["n=1".into()];
        run(&fake.api(), &a).unwrap();
        assert_eq!(fake.bodies(Method::Post)[0], serde_json::json!({"names": ["a", "b"], "n": 1}));
    }

    #[test]
    fn paginate_follows_page_numbers() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "page=0", 200, r#"{"tasks":[{"id":"a"},{"id":"b"}],"last_page":false}"#);
        fake.on(Method::Get, "page=1", 200, r#"{"tasks":[{"id":"c"}],"last_page":true}"#);
        let mut a = args("list/1/task");
        a.paginate = true;
        let out = run(&fake.api(), &a).unwrap();
        let v: Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(v["tasks"].as_array().unwrap().len(), 3);
        assert_eq!(fake.requests().len(), 2);
    }

    #[test]
    fn paginate_follows_cursor() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "parent_id=9", 200, r#"{"docs":[{"id":"a"}],"next_cursor":"CUR"}"#);
        fake.on(Method::Get, "cursor=CUR", 200, r#"{"docs":[{"id":"b"}],"next_cursor":""}"#);
        let mut a = args("v3/workspaces/:team/docs");
        a.paginate = true;
        a.raw_fields = vec!["parent_id=9".into()];
        let v: Value = serde_json::from_str(&run(&fake.api(), &a).unwrap().stdout).unwrap();
        assert_eq!(v["docs"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn paginate_stops_when_the_endpoint_ignores_pages() {
        let fake = FakeTransport::new();
        let same = r#"{"folders":[{"id":"f1"},{"id":"f2"}]}"#;
        fake.on(Method::Get, "page=0", 200, same);
        fake.on(Method::Get, "page=1", 200, same);
        let mut a = args("space/1/folder");
        a.paginate = true;
        let v: Value = serde_json::from_str(&run(&fake.api(), &a).unwrap().stdout).unwrap();
        assert_eq!(v["folders"].as_array().unwrap().len(), 2);
        assert_eq!(fake.requests().len(), 2);
    }

    #[test]
    fn paginate_does_not_claim_completeness_at_the_page_limit() {
        let fake = FakeTransport::new();
        for p in 0..MAX_PAGES {
            fake.on(
                Method::Get,
                &format!("page={p}"),
                200,
                &format!(r#"{{"tasks":[{{"id":"t{p}"}}],"last_page":false}}"#),
            );
        }
        let mut a = args("list/1/task");
        a.paginate = true;
        let v: Value = serde_json::from_str(&run(&fake.api(), &a).unwrap().stdout).unwrap();
        assert_eq!(v["tasks"].as_array().unwrap().len(), MAX_PAGES);
        assert_eq!(v["last_page"], false);
    }

    #[test]
    fn paginate_needs_get() {
        let mut a = args("task/x");
        a.method = Some("POST".into());
        a.paginate = true;
        assert!(matches!(run(&FakeTransport::new().api(), &a), Err(CliError::Usage(_))));
    }

    #[test]
    fn get_fields_become_query() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/abc", 200, r#"{"id":"abc"}"#);
        let mut a = args("task/abc");
        a.raw_fields = vec!["include_markdown_description=true".into()];
        let out = run(&fake.api(), &a).unwrap();
        let req = &fake.requests()[0];
        assert_eq!(req.url, "https://api.clickup.com/api/v2/task/abc?include_markdown_description=true");
        assert!(req.body.is_none());
        assert!(out.error.is_none());
        assert_eq!(out.stdout, "{\n  \"id\": \"abc\"\n}\n");
    }

    #[test]
    fn typed_fields_in_body() {
        let fake = FakeTransport::new();
        fake.on(Method::Put, "/task/abc", 200, "{}");
        let mut a = args("task/abc");
        a.method = Some("put".into());
        a.fields = vec!["points=3".into(), "archived=false".into(), "parent=null".into(), "ratio=1.5".into()];
        a.raw_fields = vec!["name=x".into(), "code=007".into()];
        run(&fake.api(), &a).unwrap();
        assert_eq!(
            fake.bodies(Method::Put)[0],
            serde_json::json!({"points":3,"archived":false,"parent":null,"ratio":1.5,"name":"x","code":"007"})
        );
    }

    #[test]
    fn field_from_file() {
        let dir = tempfile::TempDir::new().unwrap();
        let p = dir.path().join("d.md");
        std::fs::write(&p, "hello").unwrap();
        let fake = FakeTransport::new();
        fake.on(Method::Post, "/x", 200, "{}");
        let mut a = args("x");
        a.method = Some("POST".into());
        a.fields = vec![format!("markdown_description=@{}", p.display())];
        run(&fake.api(), &a).unwrap();
        assert_eq!(fake.bodies(Method::Post)[0], serde_json::json!({"markdown_description":"hello"}));
    }

    #[test]
    fn input_and_fields_are_exclusive() {
        let mut a = args("x");
        a.input = Some(PathBuf::from("-"));
        a.raw_fields = vec!["a=b".into()];
        assert!(matches!(run(&FakeTransport::new().api(), &a), Err(CliError::Usage(_))));
    }

    #[test]
    fn invalid_field_is_usage() {
        let mut a = args("x");
        a.raw_fields = vec!["novalue".into()];
        assert!(matches!(run(&FakeTransport::new().api(), &a), Err(CliError::Usage(_))));
    }

    #[test]
    fn headers_and_v3_and_team() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/v3/workspaces/9999999/docs", 200, "{}");
        let mut a = args("v3/workspaces/:team/docs");
        a.headers = vec!["X-Test: 1".into()];
        run(&fake.api(), &a).unwrap();
        assert_eq!(fake.requests()[0].header("x-test"), Some("1"));
    }

    #[test]
    fn error_status_prints_body_and_sets_code() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/zzz", 404, r#"{"err":"Task not found","ECODE":"ITEM_013"}"#);
        let out = run(&fake.api(), &args("task/zzz")).unwrap();
        assert!(out.stdout.contains("ITEM_013"));
        assert_eq!(out.error.unwrap().exit_code(), 4);
    }
}
