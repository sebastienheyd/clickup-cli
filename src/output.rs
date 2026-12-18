//! Output format, stdout writing and body reading helpers.

use crate::error::{CliError, Result};
use std::io::Write;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum, Default)]
pub enum OutputFormat {
    #[default]
    Text,
    Json,
}

/// Writes to the given writer; a closed pipe (`| head`) is not an error.
pub fn write_out(w: &mut dyn Write, s: &str) -> Result<()> {
    match w.write_all(s.as_bytes()).and_then(|_| w.flush()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Writes to stdout, see [`write_out`].
pub fn print(s: &str) -> Result<()> {
    write_out(&mut std::io::stdout().lock(), s)
}

/// Prints a value as indented JSON on stdout.
pub fn print_json(v: &serde_json::Value) -> Result<()> {
    let mut s = serde_json::to_string_pretty(v).map_err(|e| CliError::Other(e.to_string()))?;
    s.push('\n');
    print(&s)
}

/// Reads a long text from `--body` or `--body-file` (`-` is stdin).
pub fn read_body(inline: Option<String>, file: Option<PathBuf>) -> Result<Option<String>> {
    let text = match (inline, file) {
        (Some(_), Some(_)) => {
            return Err(CliError::Usage("--body and --body-file cannot be used together".into()));
        }
        (Some(s), None) => s,
        (None, Some(p)) => read_file_or_stdin(&p)?,
        (None, None) => return Ok(None),
    };
    Ok(Some(normalize_newlines(&text)))
}

/// Reads a file, or stdin when the path is `-`.
pub fn read_file_or_stdin(p: &std::path::Path) -> Result<String> {
    use std::io::Read;
    if p.as_os_str() == "-" {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s)?;
        Ok(s)
    } else {
        std::fs::read_to_string(p).map_err(|e| CliError::Usage(format!("cannot read {}: {e}", p.display())))
    }
}

/// Converts Windows line endings to `\n`.
pub fn normalize_newlines(s: &str) -> String {
    s.replace("\r\n", "\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    struct ClosedPipe;
    impl Write for ClosedPipe {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
        }
    }

    #[test]
    fn broken_pipe_is_ok() {
        assert!(write_out(&mut ClosedPipe, "hello\n").is_ok());
    }

    #[test]
    fn writes_text() {
        let mut buf = Vec::new();
        write_out(&mut buf, "hi\n").unwrap();
        assert_eq!(buf, b"hi\n");
    }

    #[test]
    fn read_body_normalizes_crlf() {
        let dir = tempfile::TempDir::new().unwrap();
        let p = dir.path().join("b.md");
        std::fs::write(&p, "a\r\nb\r\n").unwrap();
        assert_eq!(read_body(None, Some(p)).unwrap(), Some("a\nb\n".to_string()));
        assert_eq!(read_body(Some("x\r\ny".into()), None).unwrap(), Some("x\ny".to_string()));
        assert_eq!(read_body(None, None).unwrap(), None);
    }

    #[test]
    fn body_and_file_are_exclusive() {
        let err = read_body(Some("a".into()), Some(PathBuf::from("b"))).unwrap_err();
        assert!(matches!(err, CliError::Usage(_)));
    }
}
