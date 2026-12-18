//! `clickup-cli task attach`: upload files to a task.

use super::{Ctx, to_json};
use crate::error::{CliError, Result};
use crate::ids::{parse_task_ref, resolve_internal_id, task_url};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The MIME type sent for a file, from its extension.
pub fn content_type(path: &Path) -> &'static str {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "csv" => "text/csv",
        "json" => "application/json",
        "html" | "htm" => "text/html",
        "xml" => "application/xml",
        "zip" => "application/zip",
        "gz" => "application/gzip",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into())
}

/// `![name](url)` for an image, `[name](url)` otherwise.
fn markdown(name: &str, url: &str, is_image: bool) -> String {
    format!("{}[{}]({url})", if is_image { "!" } else { "" }, name.replace(['[', ']'], ""))
}

/// The error of a failed upload, with the uploads that already went through.
fn with_done(err: CliError, file: &str, done: &[(String, String)]) -> CliError {
    if done.is_empty() {
        return err;
    }
    let already: Vec<String> = done.iter().map(|(n, u)| format!("{n} ({u})")).collect();
    let note = format!(" — {file} was not attached; already attached: {}", already.join(", "));
    match err {
        CliError::Api { status, ecode, message } => CliError::Api { status, ecode, message: message + &note },
        CliError::Usage(m) => CliError::Usage(m + &note),
        CliError::Auth(m) => CliError::Auth(m + &note),
        CliError::NotFound(m) => CliError::NotFound(m + &note),
        CliError::RateLimited(m) => CliError::RateLimited(m + &note),
        CliError::Conflict(m) => CliError::Conflict(m + &note),
        CliError::Other(m) => CliError::Other(m + &note),
    }
}

/// Uploads each file to the task, in order, and prints its URL with the
/// Markdown to paste in a comment (`![name](url)` for an image).
pub fn attach(ctx: &Ctx, task: &str, files: &[PathBuf]) -> Result<String> {
    if files.is_empty() {
        return Err(CliError::Usage("give at least one file to attach".into()));
    }
    // Every file is read before the first upload: a bad path attaches nothing.
    let mut contents = Vec::with_capacity(files.len());
    for path in files {
        if !path.is_file() {
            return Err(CliError::Usage(format!("{} is not a file", path.display())));
        }
        let bytes = std::fs::read(path).map_err(|e| CliError::Usage(format!("cannot read {}: {e}", path.display())))?;
        if bytes.is_empty() {
            return Err(CliError::Usage(format!("{} is empty: ClickUp refuses empty files", path.display())));
        }
        contents.push((file_name(path), content_type(path), bytes));
    }
    let task_id = resolve_internal_id(&ctx.api, &parse_task_ref(task)?)?;
    let mut done: Vec<(String, String)> = Vec::new();
    let mut results = Vec::new();
    for (name, mime, bytes) in &contents {
        let mut resp = ctx
            .api
            .post_file(&format!("task/{task_id}/attachment"), "attachment", name, mime, bytes)
            .map_err(|e| with_done(e, name, &done))?;
        let url = resp.get("url").and_then(Value::as_str).unwrap_or("").to_string();
        let md = markdown(name, &url, mime.starts_with("image/"));
        resp["markdown"] = Value::String(md.clone());
        done.push((name.clone(), url));
        results.push((md, resp));
    }
    if ctx.json() {
        return Ok(to_json(&Value::Array(results.into_iter().map(|(_, v)| v).collect())));
    }
    let n = results.len();
    let mut out = format!("Attached {n} file{} to {}\n", if n == 1 { "" } else { "s" }, task_url(&task_id));
    for (md, _) in &results {
        out.push_str(md);
        out.push('\n');
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{Method, testing::FakeTransport};
    use crate::commands::testing::ctx;
    use crate::output::OutputFormat;
    use serde_json::json;

    fn file(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    }

    const URL: &str = "https://t9999999.p.clickup-attachments.com/t9999999/0f0f/";

    #[test]
    fn content_types() {
        assert_eq!(content_type(Path::new("a.PNG")), "image/png");
        assert_eq!(content_type(Path::new("a.jpeg")), "image/jpeg");
        assert_eq!(content_type(Path::new("a.pdf")), "application/pdf");
        assert_eq!(content_type(Path::new("notes")), "application/octet-stream");
    }

    #[test]
    fn attaches_files_and_prints_markdown() {
        let fake = FakeTransport::new();
        fake.on(Method::Get, "/task/PROJ-1?custom_task_ids=true", 200, r#"{"id":"86abc1234"}"#);
        fake.on(
            Method::Post,
            "/task/86abc1234/attachment",
            200,
            &json!({"id":"a","url": format!("{URL}shot.png")}).to_string(),
        );
        fake.on(
            Method::Post,
            "/task/86abc1234/attachment",
            200,
            &json!({"id":"b","url": format!("{URL}log.pdf")}).to_string(),
        );
        let (ctx, dir) = ctx(&fake, OutputFormat::Text);
        let files = [file(dir.path(), "shot.png", b"\x89PNG"), file(dir.path(), "log.pdf", b"%PDF")];
        let out = attach(&ctx, "PROJ-1", &files).unwrap();
        assert_eq!(
            out,
            format!(
                "Attached 2 files to https://app.clickup.com/t/86abc1234\n\
                 ![shot.png]({URL}shot.png)\n[log.pdf]({URL}log.pdf)\n"
            )
        );
        let posts: Vec<_> = fake.requests().into_iter().filter(|r| r.method == Method::Post).collect();
        assert!(String::from_utf8_lossy(posts[0].body.as_ref().unwrap()).contains("Content-Type: image/png"));
        assert!(String::from_utf8_lossy(posts[1].body.as_ref().unwrap()).contains("filename=\"log.pdf\""));
    }

    #[test]
    fn missing_file_sends_nothing() {
        let fake = FakeTransport::new();
        let (ctx, dir) = ctx(&fake, OutputFormat::Text);
        let files = [file(dir.path(), "ok.png", b"x"), dir.path().join("missing.png")];
        let err = attach(&ctx, "86abc1234", &files).unwrap_err();
        assert_eq!(err.exit_code(), 2, "{err}");
        assert!(err.to_string().contains("missing.png"), "{err}");
        assert!(fake.requests().is_empty());
    }

    #[test]
    fn directory_and_empty_file_are_refused() {
        let fake = FakeTransport::new();
        let (ctx, dir) = ctx(&fake, OutputFormat::Text);
        assert_eq!(attach(&ctx, "86abc1234", &[dir.path().to_path_buf()]).unwrap_err().exit_code(), 2);
        assert_eq!(attach(&ctx, "86abc1234", &[file(dir.path(), "empty.png", b"")]).unwrap_err().exit_code(), 2);
        assert!(attach(&ctx, "86abc1234", &[]).is_err());
    }

    #[test]
    fn json_lists_the_attachments() {
        let fake = FakeTransport::new();
        fake.on(Method::Post, "/task/86abc1234/attachment", 200, r#"{"id":"a","url":"https://u/a.png"}"#);
        let (ctx, dir) = ctx(&fake, OutputFormat::Json);
        let out = attach(&ctx, "86abc1234", &[file(dir.path(), "a.png", b"x")]).unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v[0]["url"], "https://u/a.png");
        assert_eq!(v[0]["markdown"], "![a.png](https://u/a.png)");
    }

    #[test]
    fn failure_after_an_upload_names_what_was_attached() {
        let fake = FakeTransport::new();
        fake.on(Method::Post, "/task/86abc1234/attachment", 200, r#"{"id":"a","url":"https://u/a.png"}"#);
        fake.on(Method::Post, "/task/86abc1234/attachment", 400, r#"{"err":"too big","ECODE":"ATTCH_1"}"#);
        let (ctx, dir) = ctx(&fake, OutputFormat::Text);
        let files = [file(dir.path(), "a.png", b"x"), file(dir.path(), "b.png", b"y")];
        let err = attach(&ctx, "86abc1234", &files).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("b.png") && msg.contains("already attached: a.png (https://u/a.png)"), "{msg}");
    }
}
