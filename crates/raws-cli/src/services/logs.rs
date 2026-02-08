//! `CloudWatch` Logs service-specific command handlers.
//!
//! Implements `raws logs tail` for tailing `CloudWatch` log events with
//! optional `--follow` mode for live streaming.

use std::collections::HashSet;
use std::io::Write;

use anyhow::{Context, Result};
use raws_core::AwsContext;
use tracing::debug;

/// Options for the `logs tail` command.
#[derive(Debug)]
pub struct LogsTailOptions {
    /// Log group name or ARN.
    pub log_group: String,
    /// Filter pattern for log events.
    pub filter_pattern: Option<String>,
    /// Follow mode: continuously poll for new events.
    pub follow: bool,
    /// How far back to start (e.g., "1h", "30m", "1d"). Default: "10m".
    pub since: String,
    /// Output format: "short" (timestamp + message) or "detailed" (includes stream name).
    pub format: LogsOutputFormat,
}

/// Output format for log events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogsOutputFormat {
    /// Show timestamp and message only.
    Short,
    /// Show log group, stream name, timestamp, and message.
    Detailed,
}

/// Handle `logs tail`.
pub async fn tail(ctx: &AwsContext, opts: &LogsTailOptions) -> Result<()> {
    debug!(
        log_group = %opts.log_group,
        follow = opts.follow,
        since = %opts.since,
        "executing logs tail"
    );

    let client = aws_sdk_cloudwatchlogs::Client::new(ctx.sdk_config());

    let start_time = parse_since(&opts.since)?;
    let mut seen_event_ids: HashSet<String> = HashSet::new();
    let mut last_timestamp = start_time;

    loop {
        let events = fetch_log_events(
            &client,
            &opts.log_group,
            opts.filter_pattern.as_deref(),
            last_timestamp,
        )
        .await?;

        let mut stdout = std::io::stdout().lock();
        for event in &events {
            let event_id = event.event_id().unwrap_or_default();

            if seen_event_ids.contains(event_id) {
                continue;
            }
            seen_event_ids.insert(event_id.to_string());

            let timestamp = event.timestamp().unwrap_or_default();
            let message = event.message().unwrap_or_default().trim_end();
            let log_stream = event.log_stream_name().unwrap_or_default();

            match opts.format {
                LogsOutputFormat::Short => {
                    let time_str = format_epoch_millis(timestamp);
                    writeln!(stdout, "{time_str} {message}")?;
                }
                LogsOutputFormat::Detailed => {
                    let time_str = format_epoch_millis(timestamp);
                    writeln!(stdout, "{time_str} {log_stream} {message}")?;
                }
            }

            if timestamp > last_timestamp {
                last_timestamp = timestamp;
            }
        }
        stdout.flush()?;

        if !opts.follow {
            break;
        }

        // Poll interval: 1 second in follow mode.
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }

    Ok(())
}

/// Fetch log events from `CloudWatch` Logs using `FilterLogEvents`.
async fn fetch_log_events(
    client: &aws_sdk_cloudwatchlogs::Client,
    log_group: &str,
    filter_pattern: Option<&str>,
    start_time: i64,
) -> Result<Vec<aws_sdk_cloudwatchlogs::types::FilteredLogEvent>> {
    let mut all_events = Vec::new();
    let mut next_token: Option<String> = None;

    loop {
        let mut builder = client
            .filter_log_events()
            .log_group_name(log_group)
            .start_time(start_time);

        if let Some(pattern) = filter_pattern {
            builder = builder.filter_pattern(pattern);
        }

        if let Some(ref token) = next_token {
            builder = builder.next_token(token);
        }

        let resp = builder
            .send()
            .await
            .context("failed to filter log events")?;

        all_events.extend(resp.events().iter().cloned());

        match resp.next_token() {
            Some(token) if !token.is_empty() => {
                next_token = Some(token.to_string());
            }
            _ => break,
        }
    }

    Ok(all_events)
}

/// Parse a "since" duration string into epoch milliseconds.
///
/// Supported formats: `<number>s`, `<number>m`, `<number>h`, `<number>d`.
fn parse_since(since: &str) -> Result<i64> {
    let since = since.trim();

    if since.is_empty() {
        return Ok(now_millis() - 10 * 60 * 1000); // Default: 10 minutes ago
    }

    let (num_str, unit) = since.split_at(since.len() - 1);
    let num: i64 = num_str
        .parse()
        .with_context(|| format!("invalid number in --since '{since}'"))?;

    let millis = match unit {
        "s" => num * 1000,
        "m" => num * 60 * 1000,
        "h" => num * 60 * 60 * 1000,
        "d" => num * 24 * 60 * 60 * 1000,
        _ => anyhow::bail!("invalid --since unit '{unit}': expected s, m, h, or d"),
    };

    Ok(now_millis() - millis)
}

/// Get current time in epoch milliseconds.
fn now_millis() -> i64 {
    // Truncation is safe: i64 millis can represent dates until year 292,277,026.
    #[allow(clippy::cast_possible_truncation)]
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    millis
}

/// Format epoch milliseconds into a human-readable timestamp.
fn format_epoch_millis(millis: i64) -> String {
    // Simple UTC timestamp formatting without pulling in chrono.
    let secs = millis / 1000;
    let ms_part = millis % 1000;

    // Calculate date/time components from epoch seconds.
    let (year, month, day, hour, minute, second) = epoch_to_datetime(secs);

    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{ms_part:03}Z")
}

/// Convert epoch seconds to (year, month, day, hour, minute, second).
///
/// Simplified UTC calculation; handles dates from 1970 onwards correctly.
fn epoch_to_datetime(epoch_secs: i64) -> (i64, i64, i64, i64, i64, i64) {
    let secs_per_day: i64 = 86400;
    let days = epoch_secs / secs_per_day;
    let remaining_secs = epoch_secs % secs_per_day;

    let hour = remaining_secs / 3600;
    let minute = (remaining_secs % 3600) / 60;
    let second = remaining_secs % 60;

    // Civil date from days since epoch (algorithm from Howard Hinnant).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };

    (y, m, d, hour, minute, second)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_should_parse_since_seconds() {
        let now = now_millis();
        let result = parse_since("30s").unwrap();
        let expected = now - 30_000;
        // Allow 100ms tolerance for test execution time.
        assert!((result - expected).abs() < 100);
    }

    #[test]
    fn test_should_parse_since_minutes() {
        let now = now_millis();
        let result = parse_since("5m").unwrap();
        let expected = now - 5 * 60 * 1000;
        assert!((result - expected).abs() < 100);
    }

    #[test]
    fn test_should_parse_since_hours() {
        let now = now_millis();
        let result = parse_since("2h").unwrap();
        let expected = now - 2 * 60 * 60 * 1000;
        assert!((result - expected).abs() < 100);
    }

    #[test]
    fn test_should_parse_since_days() {
        let now = now_millis();
        let result = parse_since("1d").unwrap();
        let expected = now - 24 * 60 * 60 * 1000;
        assert!((result - expected).abs() < 100);
    }

    #[test]
    fn test_should_reject_invalid_since_unit() {
        let result = parse_since("5x");
        assert!(result.is_err());
    }

    #[test]
    fn test_should_use_default_for_empty_since() {
        let now = now_millis();
        let result = parse_since("").unwrap();
        let expected = now - 10 * 60 * 1000;
        assert!((result - expected).abs() < 100);
    }

    #[test]
    fn test_should_format_epoch_millis() {
        // 2024-01-15T09:50:45.123Z in epoch millis
        let epoch_millis = 1_705_312_245_123_i64;
        let formatted = format_epoch_millis(epoch_millis);
        assert_eq!(formatted, "2024-01-15T09:50:45.123Z");
    }

    #[test]
    fn test_should_format_epoch_zero() {
        let formatted = format_epoch_millis(0);
        assert_eq!(formatted, "1970-01-01T00:00:00.000Z");
    }

    #[test]
    fn test_should_convert_epoch_to_datetime() {
        // Unix epoch
        let (year, month, day, hour, min, sec) = epoch_to_datetime(0);
        assert_eq!((year, month, day, hour, min, sec), (1970, 1, 1, 0, 0, 0));
    }

    #[test]
    fn test_should_convert_known_date() {
        // 2024-01-15 09:50:45 UTC = 1705312245
        let (year, month, day, hour, min, sec) = epoch_to_datetime(1_705_312_245);
        assert_eq!((year, month, day, hour, min, sec), (2024, 1, 15, 9, 50, 45));
    }
}
