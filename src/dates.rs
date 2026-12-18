//! Dates and durations given on the command line.

use crate::error::{CliError, Result};
use chrono::{Local, NaiveDate, NaiveDateTime, TimeZone};

/// `YYYY-MM-DD` (local midnight, no time) or `YYYY-MM-DD HH:MM` (local time):
/// milliseconds since the epoch and whether a time was given.
pub fn parse_date(s: &str) -> Result<(i64, bool)> {
    let s = s.trim();
    let invalid = || CliError::Usage(format!("invalid date: {s} (expected YYYY-MM-DD or \"YYYY-MM-DD HH:MM\")"));
    let (naive, has_time) = if let Ok(dt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M") {
        (dt, true)
    } else {
        let d = NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| invalid())?;
        (d.and_hms_opt(0, 0, 0).ok_or_else(invalid)?, false)
    };
    let local = Local.from_local_datetime(&naive).earliest().ok_or_else(invalid)?;
    Ok((local.timestamp_millis(), has_time))
}

/// `2h30`, `2h`, `90m`, `1.5h`, `1h15m` → milliseconds.
pub fn parse_duration_ms(s: &str) -> Result<u64> {
    let invalid = || CliError::Usage(format!("invalid duration: {s} (examples: 2h30, 90m, 1.5h)"));
    let t = s.trim().to_ascii_lowercase().replace(',', ".");
    let number = |n: &str| -> Result<f64> {
        let v: f64 = n.parse().map_err(|_| invalid())?;
        if v.is_finite() && v >= 0.0 { Ok(v) } else { Err(invalid()) }
    };
    let minutes = if let Some((h, rest)) = t.split_once('h') {
        let rest = rest.strip_suffix('m').unwrap_or(rest);
        let m = if rest.is_empty() { 0.0 } else { number(rest)? };
        number(h)? * 60.0 + m
    } else if let Some(m) = t.strip_suffix('m') {
        number(m)?
    } else {
        return Err(invalid());
    };
    let ms = (minutes * 60_000.0).round();
    if ms <= 0.0 {
        return Err(invalid());
    }
    Ok(ms as u64)
}

/// Formats milliseconds as `Hh MMm`.
pub fn format_duration(ms: u64) -> String {
    let minutes = (ms + 30_000) / 60_000;
    format!("{}h {:02}m", minutes / 60, minutes % 60)
}

/// Formats a millisecond timestamp (number or numeric string) as local `YYYY-MM-DD HH:MM`.
pub fn format_timestamp(ms: &serde_json::Value) -> Option<String> {
    let ms = match ms {
        serde_json::Value::String(s) => s.parse::<i64>().ok()?,
        serde_json::Value::Number(n) => n.as_i64()?,
        _ => return None,
    };
    Local.timestamp_millis_opt(ms).single().map(|d| d.format("%Y-%m-%d %H:%M").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local_ms(y: i32, m: u32, d: u32, h: u32, min: u32) -> i64 {
        Local.with_ymd_and_hms(y, m, d, h, min, 0).single().unwrap().timestamp_millis()
    }

    #[test]
    fn date_only_has_no_time() {
        assert_eq!(parse_date("2026-12-18").unwrap(), (local_ms(2026, 12, 18, 0, 0), false));
    }

    #[test]
    fn date_time_has_time() {
        assert_eq!(parse_date("2026-12-18 09:30").unwrap(), (local_ms(2026, 12, 18, 9, 30), true));
        assert!(parse_date("18/12/2026").is_err());
        assert!(parse_date("2026-13-01").is_err());
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration_ms("2h30").unwrap(), 9_000_000);
        assert_eq!(parse_duration_ms("2h30m").unwrap(), 9_000_000);
        assert_eq!(parse_duration_ms("2h").unwrap(), 7_200_000);
        assert_eq!(parse_duration_ms("90m").unwrap(), 5_400_000);
        assert_eq!(parse_duration_ms("1.5h").unwrap(), 5_400_000);
        assert_eq!(parse_duration_ms("1,5h").unwrap(), 5_400_000);
        assert!(parse_duration_ms("abc").is_err());
        assert!(parse_duration_ms("").is_err());
        assert!(parse_duration_ms("2x").is_err());
    }

    #[test]
    fn formats_durations() {
        assert_eq!(format_duration(5_400_000), "1h 30m");
        assert_eq!(format_duration(0), "0h 00m");
    }
}
