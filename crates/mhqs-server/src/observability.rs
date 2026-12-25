// SPDX-License-Identifier: Apache-2.0
//! Structured, redacted, sampled and rate-limited server logging (M5).
//!
//! * routine tick logs are sampled at 1% (`should_sample_tick`);
//! * error/event logs are always attempted, subject to the per-room byte cap;
//! * every log line is JSON, redacts IPv4 addresses, e-mail addresses, long
//!   hex tokens and `token=`/`secret=`/`password=`/`authorization=` values;
//! * output is capped at `LOG_RATE_LIMIT_BYTES_PER_SEC` bytes per second and
//!   rotated at `max_bytes`.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

/// 1% of 30 Hz ticks: every 100th tick is sampled.
pub const LOG_TICK_SAMPLE_INTERVAL: u64 = 100;
/// Per-room log budget from docs/ARCHITECTURE.md §5.
pub const LOG_RATE_LIMIT_BYTES_PER_SEC: usize = 2048;
/// Hard cap for one serialized line.
pub const LOG_MAX_LINE_BYTES: usize = 480;
/// Default rotation threshold.
pub const DEFAULT_LOG_MAX_BYTES: u64 = 1024 * 1024;

/// Whether a routine tick log should be emitted (1% sampling).
pub fn should_sample_tick(tick: u64) -> bool {
    tick > 0 && tick.is_multiple_of(LOG_TICK_SAMPLE_INTERVAL)
}

/// Redact sensitive values from a free-form string.
///
/// Handles IPv4 addresses, e-mail addresses, `key=value` pairs whose key
/// contains token/secret/password/authorization, and long hex tokens (>= 32
/// hex chars, e.g. reconnect tokens).
pub fn sanitize(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if is_token_start(c) {
            let start = i;
            while i < chars.len() && is_token_char(chars[i]) {
                i += 1;
            }
            let token: String = chars[start..i].iter().collect();
            if i < chars.len() && chars[i] == '=' && is_sensitive_key(&token) {
                out.push_str(&token);
                out.push_str("=<redacted>");
                i += 1;
                while i < chars.len() && chars[i].is_whitespace() {
                    i += 1;
                }
                let value_start = i;
                while i < chars.len() && !is_delimiter(chars[i]) {
                    i += 1;
                }
                let value: String = chars[value_start..i].iter().collect();
                if matches!(
                    value.to_ascii_lowercase().as_str(),
                    "bearer" | "basic" | "token"
                ) {
                    while i < chars.len() && chars[i].is_whitespace() {
                        i += 1;
                    }
                    while i < chars.len() && !is_delimiter(chars[i]) {
                        i += 1;
                    }
                }
                continue;
            }
            if is_email(&token) {
                out.push_str("<redacted-email>");
            } else if is_long_hex(&token) {
                out.push_str("<redacted-hex>");
            } else if is_ipv4(&token) {
                out.push_str("<redacted-ip>");
            } else {
                out.push_str(&token);
            }
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

fn is_token_start(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '@' | '_' | '-')
}

fn is_delimiter(c: char) -> bool {
    c.is_whitespace() || matches!(c, ',' | ';' | '}' | ']' | '"' | '\'')
}

fn is_sensitive_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    ["token", "secret", "password", "authorization", "credential"]
        .iter()
        .any(|needle| lower.contains(needle))
}

fn is_email(token: &str) -> bool {
    let mut parts = token.split('@');
    let Some(local) = parts.next() else {
        return false;
    };
    let Some(domain) = parts.next() else {
        return false;
    };
    parts.next().is_none()
        && !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
}

fn is_long_hex(token: &str) -> bool {
    token.len() >= 32 && token.chars().all(|c| c.is_ascii_hexdigit())
}

fn is_ipv4(token: &str) -> bool {
    let parts: Vec<&str> = token.split('.').collect();
    parts.len() == 4
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.len() <= 3 && part.parse::<u8>().is_ok())
}

fn sanitize_value(value: Value) -> Value {
    match value {
        Value::String(text) => Value::String(sanitize(&text)),
        Value::Array(items) => Value::Array(items.into_iter().map(sanitize_value).collect()),
        Value::Object(map) => {
            let mut clean = Map::new();
            for (key, value) in map {
                // Drop values under obviously sensitive keys entirely.
                if is_sensitive_key(&key) {
                    clean.insert(key, Value::String("<redacted>".into()));
                } else {
                    clean.insert(key, sanitize_value(value));
                }
            }
            Value::Object(clean)
        }
        other => other,
    }
}

/// A size-rotated JSON-lines log with sampling/rate caps.
#[derive(Debug)]
pub struct RollingLog {
    dir: PathBuf,
    path: PathBuf,
    file: File,
    max_bytes: u64,
    current_bytes: u64,
    window_second: u64,
    window_bytes: usize,
    written: u64,
    dropped: u64,
}

impl RollingLog {
    /// Open (creating the directory if needed) `server.log` in append mode.
    pub fn open(dir: impl AsRef<Path>, max_bytes: u64) -> Result<Self, std::io::Error> {
        let dir = dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("server.log");
        let current_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        Ok(Self {
            dir,
            path,
            file,
            max_bytes: max_bytes.max(1024),
            current_bytes,
            window_second: 0,
            window_bytes: 0,
            written: 0,
            dropped: 0,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn written(&self) -> u64 {
        self.written
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Emit one JSON log line. Returns `false` when the per-second byte cap
    /// or rotation logic drops the line (dropped lines are counted).
    pub fn write(&mut self, now_ms: u64, level: &str, event: &str, fields: Value) -> bool {
        let line = self.format_line(now_ms, level, event, fields);
        let second = now_ms / 1000;
        if second != self.window_second {
            self.window_second = second;
            self.window_bytes = 0;
        }
        if self.window_bytes + line.len() > LOG_RATE_LIMIT_BYTES_PER_SEC {
            self.dropped += 1;
            return false;
        }
        if self.file.write_all(line.as_bytes()).is_err() || self.file.write_all(b"\n").is_err() {
            self.dropped += 1;
            return false;
        }
        let _ = self.file.flush();
        self.window_bytes += line.len() + 1;
        self.current_bytes += line.len() as u64 + 1;
        self.written += 1;
        if self.current_bytes >= self.max_bytes {
            let _ = self.rotate();
        }
        true
    }

    fn format_line(&self, now_ms: u64, level: &str, event: &str, fields: Value) -> String {
        let fields = sanitize_value(fields);
        let mut record = Map::new();
        record.insert("ts_ms".into(), Value::from(now_ms));
        record.insert("level".into(), Value::from(level));
        record.insert("event".into(), Value::from(sanitize(event)));
        record.insert("fields".into(), fields);
        let mut line = serde_json::to_string(&Value::Object(record))
            .unwrap_or_else(|_| "{\"level\":\"error\",\"event\":\"log_encode_failed\"}".into());
        if line.len() > LOG_MAX_LINE_BYTES {
            line = serde_json::to_string(&serde_json::json!({
                "ts_ms": now_ms,
                "level": level,
                "event": sanitize(event),
                "fields": {"truncated": true},
            }))
            .unwrap_or_else(|_| "{\"level\":\"error\",\"event\":\"log_encode_failed\"}".into());
        }
        line
    }

    fn rotate(&mut self) -> std::io::Result<()> {
        let rotated = self.dir.join("server.log.1");
        let _ = std::fs::remove_file(&rotated);
        std::fs::rename(&self.path, &rotated)?;
        self.file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        self.current_bytes = 0;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mhqs-obs-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn sanitize_redacts_ips_emails_tokens_and_hex() {
        assert_eq!(sanitize("plain text 食客42"), "plain text 食客42");
        assert_eq!(
            sanitize("peer 127.0.0.1:7777 connected"),
            "peer <redacted-ip>:7777 connected"
        );
        assert_eq!(
            sanitize("mail chef@example.com ok"),
            "mail <redacted-email> ok"
        );
        assert_eq!(
            sanitize("token=abc123 reconnect_token=xyz"),
            "token=<redacted> reconnect_token=<redacted>"
        );
        assert_eq!(
            sanitize("reconnect abcdef0123456789abcdef0123456789 done"),
            "reconnect <redacted-hex> done"
        );
        assert_eq!(
            sanitize("Authorization=Bearer xyz"),
            "Authorization=<redacted>"
        );
        // JSON values are sanitized recursively.
        let cleaned = sanitize_value(json!({"ip": "10.0.0.5", "token": "abc", "note": "a@b.co"}));
        assert_eq!(cleaned["ip"], "<redacted-ip>");
        assert_eq!(cleaned["token"], "<redacted>");
        assert_eq!(cleaned["note"], "<redacted-email>");
    }

    #[test]
    fn tick_sampling_is_one_percent() {
        let sampled = (1..=1000u64)
            .filter(|tick| should_sample_tick(*tick))
            .count();
        assert_eq!(sampled, 10);
        assert!(!should_sample_tick(1));
        assert!(should_sample_tick(100));
        assert!(should_sample_tick(1000));
    }

    #[test]
    fn rolling_log_enforces_rate_cap_redaction_and_rotation() {
        let dir = temp_dir("rate");
        let mut log = RollingLog::open(&dir, 1024 * 1024).unwrap();
        // 100 error lines in the same second would exceed 2 KB/s: cap applies.
        let mut accepted = 0;
        for i in 0..100 {
            if log.write(
                1_000 + i,
                "error",
                "upload_rejected",
                json!({"token": "abc", "ip": "10.1.2.3"}),
            ) {
                accepted += 1;
            }
        }
        assert!(accepted > 0 && accepted < 100, "accepted={accepted}");
        assert!(log.dropped() > 0);
        let text = std::fs::read_to_string(log.path()).unwrap();
        assert!(!text.contains("abc"));
        assert!(!text.contains("10.1.2.3"));
        assert!(text.contains("<redacted>"));
        let per_second_bytes: usize = text.lines().map(|l| l.len() + 1).sum();
        assert!(per_second_bytes <= LOG_RATE_LIMIT_BYTES_PER_SEC);

        // Next second has a fresh budget.
        assert!(log.write(2_000, "info", "tick_sample", json!({"tick": 100})));

        // Small rotation threshold leaves server.log.1 with the older lines.
        let rotate_dir = temp_dir("rotate");
        let mut rotating = RollingLog::open(&rotate_dir, 1024).unwrap();
        for i in 0..20 {
            rotating.write(10_000 + i * 100, "info", "tick_sample", json!({"tick": i}));
        }
        assert!(rotate_dir.join("server.log.1").is_file());
        assert!(std::fs::metadata(rotating.path()).unwrap().len() < 1024);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&rotate_dir);
    }
}
