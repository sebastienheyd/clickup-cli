//! HTTP client of the ClickUp API: authentication, rate limit, error mapping.

use crate::config::Auth;
use crate::error::{CliError, Result};
use serde_json::Value;
use std::time::Duration;

pub const DEFAULT_BASE: &str = "https://api.clickup.com/api";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
    Delete,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Delete => "DELETE",
        }
    }

    pub fn parse(s: &str) -> Result<Method> {
        match s.to_ascii_uppercase().as_str() {
            "GET" => Ok(Method::Get),
            "POST" => Ok(Method::Post),
            "PUT" => Ok(Method::Put),
            "DELETE" => Ok(Method::Delete),
            other => Err(CliError::Usage(format!("unsupported HTTP method: {other}"))),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Request {
    pub method: Method,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        find_header(&self.headers, name)
    }
}

#[derive(Debug, Clone)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        find_header(&self.headers, name)
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

fn find_header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

/// Sends one HTTP request; any status is a response, only transport failures are errors.
/// How many times a GET is sent again after a network failure.
pub const MAX_GET_RETRIES: u32 = 3;

pub trait Transport {
    fn send(&self, req: &Request) -> std::result::Result<Response, String>;
}

/// The real transport (ureq, rustls with ring, 30 s timeout).
pub struct HttpTransport {
    agent: ureq::Agent,
}

impl Default for HttpTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpTransport {
    // ring is deprecated by rustls only for lacking post-quantum key exchange;
    // aws-lc-rs would need a C toolchain with cmake to build.
    #[allow(deprecated)]
    pub fn new() -> Self {
        use std::sync::Arc;
        use ureq::tls::{TlsConfig, TlsProvider};
        let tls = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .build();
        let agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(30)))
            .user_agent(concat!("clickup-cli/", env!("CARGO_PKG_VERSION")))
            .build()
            .new_agent();
        HttpTransport { agent }
    }
}

impl Transport for HttpTransport {
    fn send(&self, req: &Request) -> std::result::Result<Response, String> {
        let mut builder = ureq::http::Request::builder().method(req.method.as_str()).uri(&req.url);
        for (k, v) in &req.headers {
            builder = builder.header(k, v);
        }
        let request = builder.body(req.body.clone().unwrap_or_default()).map_err(|e| e.to_string())?;
        let mut response = self.agent.run(request).map_err(|e| e.to_string())?;
        let status = response.status().as_u16();
        let headers =
            response.headers().iter().map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("").to_string())).collect();
        let body =
            response.body_mut().with_config().limit(100 * 1024 * 1024).read_to_vec().map_err(|e| e.to_string())?;
        Ok(Response { status, headers, body })
    }
}

/// The ClickUp API, authenticated.
pub struct Api {
    pub transport: Box<dyn Transport>,
    pub auth: Auth,
    pub sleep: Box<dyn Fn(Duration)>,
    pub now_ms: Box<dyn Fn() -> u64>,
    pub base: String,
    /// Why no token could be loaded: raised by the first request.
    pub auth_error: Option<String>,
}

pub fn system_now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Percent-encodes a query or path component (RFC 3986 unreserved kept).
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

impl Api {
    pub fn new(auth: Auth) -> Api {
        Api::with_transport(auth, Box::new(HttpTransport::new()))
    }

    pub fn with_transport(auth: Auth, transport: Box<dyn Transport>) -> Api {
        Api {
            transport,
            auth,
            sleep: Box::new(std::thread::sleep),
            now_ms: Box::new(system_now_ms),
            base: DEFAULT_BASE.to_string(),
            auth_error: None,
        }
    }

    pub fn team_id(&self) -> &str {
        &self.auth.team_id
    }

    /// `v3/...` paths go to API v3, others to v2; `:team` is the workspace id.
    pub fn url(&self, path: &str, query: &[(&str, String)]) -> String {
        let path = path.trim_start_matches('/').replace(":team", &self.auth.team_id);
        let mut url = match path.strip_prefix("v3/") {
            Some(rest) => format!("{}/v3/{rest}", self.base),
            None => format!("{}/v2/{path}", self.base),
        };
        if !query.is_empty() {
            let q: Vec<String> = query.iter().map(|(k, v)| format!("{}={}", encode(k), encode(v))).collect();
            url.push(if url.contains('?') { '&' } else { '?' });
            url.push_str(&q.join("&"));
        }
        url
    }

    /// Sends a request and returns the response whatever its status (a 429 is
    /// retried once when the limit resets within 60 seconds).
    pub fn raw(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
        extra_headers: &[(String, String)],
    ) -> Result<Response> {
        if let Some(e) = &self.auth_error {
            return Err(CliError::Auth(e.clone()));
        }
        let mut headers = vec![("Authorization".to_string(), self.auth.token.clone())];
        if body.is_some() {
            headers.push(("Content-Type".into(), "application/json".into()));
        }
        headers.extend(extra_headers.iter().cloned());
        let req =
            Request { method, url: self.url(path, query), headers, body: body.map(|b| b.to_string().into_bytes()) };
        self.send(&req)
    }

    /// Uploads one file as `multipart/form-data`, under the form field `field`.
    pub fn post_file(
        &self,
        path: &str,
        field: &str,
        file_name: &str,
        content_type: &str,
        bytes: &[u8],
    ) -> Result<Value> {
        if let Some(e) = &self.auth_error {
            return Err(CliError::Auth(e.clone()));
        }
        let boundary = format!("clickup-cli-{:x}-{}", (self.now_ms)(), std::process::id());
        let safe_name: String = file_name.chars().map(|c| if c == '"' || c.is_control() { '_' } else { c }).collect();
        let mut body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{safe_name}\"\r\n\
             Content-Type: {content_type}\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(bytes);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let headers = vec![
            ("Authorization".to_string(), self.auth.token.clone()),
            ("Content-Type".to_string(), format!("multipart/form-data; boundary={boundary}")),
        ];
        let req = Request { method: Method::Post, url: self.url(path, &[]), headers, body: Some(body) };
        check(path, self.send(&req)?)
    }

    /// Sends a request: a GET is tried again after a network failure, and a
    /// rate limited request once after the reset time.
    fn send(&self, req: &Request) -> Result<Response> {
        let method = req.method;
        let mut retried = false;
        let mut network_failures = 0;
        loop {
            let resp = match self.transport.send(req) {
                Ok(resp) => resp,
                // A read can be sent again safely: ClickUp sometimes cuts a large
                // answer short. A write is never sent twice (it could post twice).
                // A timeout already waited 30 s: it is not tried again.
                Err(e) if method == Method::Get && network_failures < MAX_GET_RETRIES && !e.contains("timeout") => {
                    network_failures += 1;
                    eprintln!("Network error ({e}), retrying ({network_failures}/{MAX_GET_RETRIES})...");
                    (self.sleep)(Duration::from_millis(500 * network_failures as u64));
                    continue;
                }
                Err(e) => return Err(CliError::Other(format!("request to ClickUp failed: {e}"))),
            };
            if resp.status != 429 {
                return Ok(resp);
            }
            let wait_ms = resp
                .header("X-RateLimit-Reset")
                .and_then(|v| v.trim().parse::<u64>().ok())
                .map(|reset_s| (reset_s * 1000).saturating_sub((self.now_ms)()));
            match wait_ms {
                Some(ms) if !retried && ms <= 60_000 => {
                    let secs = ms.div_ceil(1000);
                    eprintln!("ClickUp rate limit reached, waiting {secs}s before retrying...");
                    (self.sleep)(Duration::from_millis(ms));
                    retried = true;
                }
                _ => {
                    return Err(CliError::RateLimited(
                        "ClickUp rate limit reached (100 requests per minute), try again later".into(),
                    ));
                }
            }
        }
    }

    pub fn get(&self, path: &str, query: &[(&str, String)]) -> Result<Value> {
        let resp = self.raw(Method::Get, path, query, None, &[])?;
        check(path, resp)
    }

    pub fn post(&self, path: &str, body: &Value) -> Result<Value> {
        let resp = self.raw(Method::Post, path, &[], Some(body), &[])?;
        check(path, resp)
    }

    pub fn put(&self, path: &str, body: &Value) -> Result<Value> {
        let resp = self.raw(Method::Put, path, &[], Some(body), &[])?;
        check(path, resp)
    }

    pub fn delete(&self, path: &str) -> Result<Value> {
        let resp = self.raw(Method::Delete, path, &[], None, &[])?;
        check(path, resp)
    }

    /// Downloads a file (an image). The token goes only to ClickUp's own hosts.
    pub fn download(&self, url: &str) -> Result<Vec<u8>> {
        if let Some(e) = &self.auth_error {
            return Err(CliError::Auth(e.clone()));
        }
        let headers =
            if is_clickup_host(url) { vec![("Authorization".into(), self.auth.token.clone())] } else { Vec::new() };
        let req = Request { method: Method::Get, url: url.to_string(), headers, body: None };
        // Attachment URLs carry a signature in their query: keep it out of messages.
        let shown = url.split(['?', '#']).next().unwrap_or(url);
        let resp = self
            .transport
            .send(&req)
            .map_err(|e| CliError::Other(format!("download of {shown} failed: {}", e.replace(url, shown))))?;
        if !(200..300).contains(&resp.status) {
            return Err(CliError::Other(format!("download of {shown} failed: HTTP {}", resp.status)));
        }
        Ok(resp.body)
    }
}

/// Whether an `https` URL points at ClickUp (app, API or attachment storage).
pub fn is_clickup_host(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return false;
    }
    let host = authority.split(':').next().unwrap_or("").to_ascii_lowercase();
    host == "clickup.com" || host.ends_with(".clickup.com") || host.ends_with(".clickup-attachments.com")
}

/// Maps a response to its JSON value or to the error matching its status.
pub fn check(path: &str, resp: Response) -> Result<Value> {
    let text = resp.text();
    if (200..300).contains(&resp.status) {
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        return serde_json::from_str(&text)
            .map_err(|e| CliError::Other(format!("invalid JSON from ClickUp for {path}: {e}")));
    }
    Err(error_from_body(resp.status, &text, path))
}

/// The error matching a failed response: its ClickUp message and `ECODE`.
pub fn error_from_body(status: u16, text: &str, path: &str) -> CliError {
    let body: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let ecode = body.get("ECODE").and_then(Value::as_str).map(str::to_string);
    let message = ["err", "error", "message"]
        .iter()
        .find_map(|k| body.get(*k).and_then(Value::as_str))
        .map(str::to_string)
        .unwrap_or_else(|| {
            let t = text.trim();
            if t.is_empty() { format!("HTTP {status}") } else { t.chars().take(300).collect() }
        });
    let detail = match &ecode {
        Some(e) => format!("{message} ({e})"),
        None => message.clone(),
    };
    // ClickUp also answers 401 for objects out of the token's reach ("Team not
    // authorized", ACCESS_* codes): only a token problem means "log in again".
    let token_problem = ecode.is_none() || message.to_ascii_lowercase().contains("token");
    match status {
        401 if token_problem => CliError::Auth(format!(
            "ClickUp rejected the token: {detail}; run `clickup-cli auth login` or check CLICKUP_API_KEY"
        )),
        // Verified live: an unknown task id gets 401 OAUTH_027, not 404.
        401 if path.starts_with("task/") && ecode.as_deref() == Some("OAUTH_027") => {
            CliError::NotFound(format!("task not found or not visible with this token: {path}: {detail}"))
        }
        404 => CliError::NotFound(format!("not found: {path}: {detail}")),
        _ => CliError::Api { status, ecode, message },
    }
}

#[cfg(test)]
pub mod testing {
    //! A transport that answers from canned responses and records requests.

    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    pub struct Rule {
        method: Method,
        url_contains: String,
        status: u16,
        headers: Vec<(String, String)>,
        body: String,
    }

    #[derive(Default)]
    pub struct State {
        rules: RefCell<Vec<Rule>>,
        pub requests: RefCell<Vec<Request>>,
    }

    /// Each rule answers one request whose method matches and whose URL
    /// contains the given text; rules are tried in the order they were added.
    #[derive(Clone, Default)]
    pub struct FakeTransport(pub Rc<State>);

    impl FakeTransport {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn on(&self, method: Method, url_contains: &str, status: u16, body: &str) -> &Self {
            self.on_with_headers(method, url_contains, status, &[], body)
        }

        pub fn on_with_headers(
            &self,
            method: Method,
            url_contains: &str,
            status: u16,
            headers: &[(&str, &str)],
            body: &str,
        ) -> &Self {
            self.0.rules.borrow_mut().push(Rule {
                method,
                url_contains: url_contains.to_string(),
                status,
                headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
                body: body.to_string(),
            });
            self
        }

        pub fn requests(&self) -> Vec<Request> {
            self.0.requests.borrow().clone()
        }

        /// JSON bodies of the requests sent with the given method.
        pub fn bodies(&self, method: Method) -> Vec<Value> {
            self.requests()
                .iter()
                .filter(|r| r.method == method)
                .map(|r| serde_json::from_slice(r.body.as_deref().unwrap_or(b"null")).unwrap())
                .collect()
        }

        pub fn api(&self) -> Api {
            let auth = Auth {
                token: "pk_test".into(),
                team_id: "9999999".into(),
                token_source: crate::config::TokenSource::File,
            };
            let mut api = Api::with_transport(auth, Box::new(self.clone()));
            api.sleep = Box::new(|_| {});
            api.now_ms = Box::new(|| 1_800_000_000_000);
            api
        }
    }

    impl Transport for FakeTransport {
        fn send(&self, req: &Request) -> std::result::Result<Response, String> {
            self.0.requests.borrow_mut().push(req.clone());
            let mut rules = self.0.rules.borrow_mut();
            let pos = rules
                .iter()
                .position(|r| r.method == req.method && req.url.contains(&r.url_contains))
                .ok_or_else(|| format!("unexpected request: {} {}", req.method.as_str(), req.url))?;
            let rule = rules.remove(pos);
            // Status 0 stands for a network failure; the body is its message.
            if rule.status == 0 {
                return Err(rule.body);
            }
            Ok(Response { status: rule.status, headers: rule.headers, body: rule.body.into_bytes() })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::FakeTransport;
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[test]
    fn get_is_retried_after_a_network_failure() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/user", 0, "io: cannot decrypt peer's message");
        fake.on(Method::Get, "/user", 200, r#"{"user":{"id":1}}"#);
        assert_eq!(fake.api().get("user", &[]).unwrap()["user"]["id"], 1);
        assert_eq!(fake.requests().len(), 2);
    }

    #[test]
    fn timeouts_are_not_retried() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/user", 0, "timeout: global");
        fake.on(Method::Get, "/user", 200, "{}");
        assert!(fake.api().get("user", &[]).is_err());
        assert_eq!(fake.requests().len(), 1);
    }

    #[test]
    fn writes_are_not_retried_after_a_network_failure() {
        let fake = FakeTransport::new();
        fake.on(Method::Post, "/task/x/comment", 0, "connection reset");
        fake.on(Method::Post, "/task/x/comment", 200, "{}");
        assert!(fake.api().post("task/x/comment", &serde_json::json!({})).is_err());
        assert_eq!(fake.requests().len(), 1);
    }

    #[test]
    fn clickup_hosts() {
        assert!(is_clickup_host("https://t9999999.p.clickup-attachments.com/a.png"));
        assert!(is_clickup_host("https://app.clickup.com/x"));
        assert!(!is_clickup_host("https://clickup.com.evil.example/x"));
        assert!(!is_clickup_host("https://app.clickup.com@evil.example/x"));
        assert!(!is_clickup_host("http://app.clickup.com/x"));
        assert!(!is_clickup_host("https://img.shields.io/b.svg"));
    }

    #[test]
    fn unknown_task_401_is_not_found() {
        // Verified live: ClickUp answers 401 OAUTH_027 for an unknown task id.
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/PROJ-99999", 401, r#"{"err":"Team not authorized","ECODE":"OAUTH_027"}"#);
        let err = fake.api().get("task/PROJ-99999", &[]).unwrap_err();
        assert_eq!(err.exit_code(), 4, "{err}");
        assert!(err.to_string().contains("not found or not visible"), "{err}");
    }

    #[test]
    fn non_token_401_is_api_error() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/list/x", 401, r#"{"err":"Team not authorized","ECODE":"OAUTH_027"}"#);
        let err = fake.api().get("list/x", &[]).unwrap_err();
        assert_eq!(err.exit_code(), 1, "{err}");
        assert!(!err.to_string().contains("auth login"), "{err}");
    }

    #[test]
    fn v2_and_v3_urls() {
        let api = FakeTransport::new().api();
        assert_eq!(api.url("task/abc", &[]), "https://api.clickup.com/api/v2/task/abc");
        assert_eq!(api.url("v3/workspaces/:team/docs", &[]), "https://api.clickup.com/api/v3/workspaces/9999999/docs");
        assert_eq!(
            api.url("team/:team/task", &[("statuses[]", "to do".into()), ("page", "0".into())]),
            "https://api.clickup.com/api/v2/team/9999999/task?statuses%5B%5D=to%20do&page=0"
        );
        assert_eq!(api.url("/task/abc", &[]), "https://api.clickup.com/api/v2/task/abc");
    }

    #[test]
    fn sends_token_header() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/user", 200, r#"{"user":{"id":1}}"#);
        let v = fake.api().get("user", &[]).unwrap();
        assert_eq!(v["user"]["id"], 1);
        assert_eq!(fake.requests()[0].header("authorization"), Some("pk_test"));
    }

    #[test]
    fn json_body_has_content_type() {
        let fake = FakeTransport::new();
        fake.on(Method::Post, "/task/abc/comment", 200, r#"{"id":"1"}"#);
        fake.api().post("task/abc/comment", &serde_json::json!({"a": 1})).unwrap();
        let req = &fake.requests()[0];
        assert_eq!(req.header("content-type"), Some("application/json"));
        assert_eq!(req.body.as_deref(), Some(r#"{"a":1}"#.as_bytes()));
    }

    #[test]
    fn multipart_upload_sends_the_file_bytes() {
        let fake = FakeTransport::new();
        fake.on(Method::Post, "/task/abc/attachment", 200, r#"{"id":"x.png","url":"https://u"}"#);
        let bytes = [0x89, b'P', b'N', b'G', 0xFF, 0x00, 0x01];
        let v = fake.api().post_file("task/abc/attachment", "attachment", "a b.png", "image/png", &bytes).unwrap();
        assert_eq!(v["url"], "https://u");
        let req = &fake.requests()[0];
        let ct = req.header("content-type").unwrap().to_string();
        let boundary = ct.strip_prefix("multipart/form-data; boundary=").expect(&ct);
        let body = req.body.clone().unwrap();
        let head = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"attachment\"; filename=\"a b.png\"\r\n\
             Content-Type: image/png\r\n\r\n"
        );
        let mut expected = head.into_bytes();
        expected.extend_from_slice(&bytes);
        expected.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        assert_eq!(body, expected);
    }

    #[test]
    fn empty_body_is_null() {
        let fake = FakeTransport::new();
        fake.on(Method::Delete, "/tag/x", 200, "");
        assert_eq!(fake.api().delete("task/a/tag/x").unwrap(), Value::Null);
    }

    #[test]
    fn retries_once_after_429() {
        let fake = FakeTransport::new();
        let reset = (1_800_000_000_000u64 / 1000 + 10).to_string();
        fake.on_with_headers(Method::Get, "/user", 429, &[("X-RateLimit-Reset", &reset)], r#"{"err":"Rate limit"}"#);
        fake.on(Method::Get, "/user", 200, "{}");
        let slept = Rc::new(RefCell::new(Vec::new()));
        let mut api = fake.api();
        let s = slept.clone();
        api.sleep = Box::new(move |d| s.borrow_mut().push(d));
        assert!(api.get("user", &[]).is_ok());
        assert_eq!(slept.borrow().len(), 1);
        let secs = slept.borrow()[0].as_secs();
        assert!((10..=11).contains(&secs), "slept {secs}s");
        assert_eq!(fake.requests().len(), 2);
    }

    #[test]
    fn status_429_far_reset_is_rate_limited() {
        let fake = FakeTransport::new();
        let reset = (1_800_000_000_000u64 / 1000 + 120).to_string();
        fake.on_with_headers(Method::Get, "/user", 429, &[("X-RateLimit-Reset", &reset)], "{}");
        let slept = Rc::new(RefCell::new(0));
        let mut api = fake.api();
        let s = slept.clone();
        api.sleep = Box::new(move |_| *s.borrow_mut() += 1);
        let err = api.get("user", &[]).unwrap_err();
        assert!(matches!(err, CliError::RateLimited(_)));
        assert_eq!(err.exit_code(), 5);
        assert_eq!(*slept.borrow(), 0);
    }

    #[test]
    fn status_429_twice_is_rate_limited() {
        let fake = FakeTransport::new();
        let reset = (1_800_000_000_000u64 / 1000 + 5).to_string();
        fake.on_with_headers(Method::Get, "/user", 429, &[("X-RateLimit-Reset", &reset)], "{}");
        fake.on_with_headers(Method::Get, "/user", 429, &[("X-RateLimit-Reset", &reset)], "{}");
        let err = fake.api().get("user", &[]).unwrap_err();
        assert_eq!(err.exit_code(), 5);
        assert_eq!(fake.requests().len(), 2);
    }

    #[test]
    fn status_401_is_auth_error() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/user", 401, r#"{"err":"Token invalid","ECODE":"OAUTH_019"}"#);
        let err = fake.api().get("user", &[]).unwrap_err();
        assert!(matches!(err, CliError::Auth(_)));
        assert_eq!(err.exit_code(), 3);
        assert!(err.to_string().contains("clickup-cli auth login"), "{err}");
        assert!(err.to_string().contains("OAUTH_019"), "{err}");
    }

    #[test]
    fn status_404_is_not_found() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/zzz", 404, r#"{"err":"Task not found","ECODE":"ITEM_013"}"#);
        let err = fake.api().get("task/zzz", &[]).unwrap_err();
        assert_eq!(err.exit_code(), 4);
        assert!(err.to_string().contains("Task not found"));
    }

    #[test]
    fn api_error_keeps_ecode() {
        let fake = FakeTransport::new();
        fake.on(Method::Put, "/task/a", 400, r#"{"err":"x","ECODE":"ITEM_222"}"#);
        let err = fake.api().put("task/a", &serde_json::json!({})).unwrap_err();
        match err {
            CliError::Api { status, ecode, message } => {
                assert_eq!(status, 400);
                assert_eq!(ecode.as_deref(), Some("ITEM_222"));
                assert_eq!(message, "x");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn transport_failure_is_other() {
        let fake = FakeTransport::new();
        let err = fake.api().get("user", &[]).unwrap_err();
        assert_eq!(err.exit_code(), 1);
    }

    #[test]
    fn failed_download_hides_the_signed_query() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "a.png?authz_token=SECRET", 404, "");
        let err =
            fake.api().download("https://t1.p.clickup-attachments.com/t1/x/a.png?authz_token=SECRET").unwrap_err();
        assert!(!err.to_string().contains("SECRET"), "{err}");
        assert!(err.to_string().contains("a.png"), "{err}");
    }
}
