//! Multi-source session readers for the 6 Native Execution Harnesses
//! (`claude`, `codex`, `opencode`, `omp`, `pi`, `antigravity`) and the
//! Orchestration Flow plane (`t3`).

pub mod antigravity;
pub mod claude;
pub mod codex;
pub mod omp;
pub mod opencode;
pub mod pi;
pub mod t3;

use crate::models::ProjectRef;
use chrono::{DateTime, Local, NaiveDateTime, TimeZone};
use serde_json::Value;

pub const TITLE_MAX_CHARS: usize = 80;

#[inline]
pub fn ms_from_number(n: i64) -> i64 {
    if n > 1_000_000_000_000 {
        n
    } else {
        n.saturating_mul(1000)
    }
}

/// Normalize a JSON timestamp value (int/float seconds or ms, numeric string, or ISO-8601/RFC3339) to epoch ms.
pub fn parse_timestamp_ms(val: Option<&Value>) -> Option<i64> {
    let v = val?;
    match v {
        Value::Null | Value::Bool(_) => None,
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Some(ms_from_number(i))
            } else if let Some(u) = n.as_u64() {
                Some(ms_from_number(u as i64))
            } else {
                n.as_f64().map(|f| ms_from_number(f as i64))
            }
        }
        Value::String(s) => parse_ts_str(s),
        _ => None,
    }
}

pub fn parse_ts_str(value: &str) -> Option<i64> {
    let s = value.trim();
    if s.is_empty() {
        return None;
    }
    if !s.contains(':') {
        if let Ok(i) = s.parse::<i64>() {
            return Some(ms_from_number(i));
        }
        if let Ok(f) = s.parse::<f64>() {
            if f.is_finite() {
                return Some(ms_from_number(f as i64));
            }
        }
    }
    let iso = if let Some(stripped) = s.strip_suffix('Z') {
        format!("{stripped}+00:00")
    } else if let Some(stripped) = s.strip_suffix('z') {
        format!("{stripped}+00:00")
    } else {
        s.to_string()
    };
    if let Ok(dt) = DateTime::parse_from_rfc3339(&iso) {
        return Some(dt.timestamp_millis());
    }
    // Python `datetime.fromisoformat` also accepts space separator or naive timestamps
    let normalized = iso.replace(' ', "T");
    if let Ok(dt) = DateTime::parse_from_rfc3339(&normalized) {
        return Some(dt.timestamp_millis());
    }
    for fmt in [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
    ] {
        if let Ok(ndt) = NaiveDateTime::parse_from_str(s, fmt) {
            if let Some(ldt) = Local
                .from_local_datetime(&ndt)
                .earliest()
                .or_else(|| Local.from_local_datetime(&ndt).latest())
            {
                return Some(ldt.timestamp_millis());
            }
        }
    }
    None
}

/// Truncate trimmed text to at most `max_chars` Unicode code points, appending `"..."` when truncated.
pub fn truncate_summary(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let prefix: String = trimmed.chars().take(max_chars).collect();
        format!("{prefix}...")
    }
}

/// Extract a flat text string from a Claude-shaped `message.content` JSON value.
pub fn extract_text(content: Option<&Value>) -> String {
    let Some(c) = content else {
        return String::new();
    };
    match c {
        Value::String(s) => s.clone(),
        Value::Array(arr) => {
            let mut parts: Vec<String> = Vec::new();
            for item in arr {
                let Some(obj) = item.as_object() else {
                    continue;
                };
                if let Some(t) = extract_text_from_item(obj) {
                    if !t.trim().is_empty() {
                        parts.push(t);
                    }
                }
            }
            parts.join("\n")
        }
        Value::Object(map) => map
            .get("text")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        _ => String::new(),
    }
}

fn extract_text_from_item(item: &serde_json::Map<String, Value>) -> Option<String> {
    let item_type = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if item_type == "tool_use" {
        let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("unknown");
        return Some(format!("[Tool: {name}]"));
    }
    if item_type == "tool_result" {
        let nested = extract_text(item.get("content"));
        return if nested.is_empty() { None } else { Some(nested) };
    }
    for key in ["text", "input_text", "output_text"] {
        if let Some(s) = item.get(key).and_then(|v| v.as_str()) {
            return Some(s.to_string());
        }
    }
    let nested = extract_text(item.get("content"));
    if nested.is_empty() {
        None
    } else {
        Some(nested)
    }
}

/// Recover malformed text without discarding the rest of a JSONL event.
pub fn parse_json_line_lossy(raw: &[u8]) -> Option<Value> {
    if let Ok(v) = serde_json::from_slice::<Value>(raw) {
        return Some(v);
    }
    let lossy = String::from_utf8_lossy(raw);
    let mut bytes = lossy.into_owned().into_bytes();
    // JS can serialize a string truncated between UTF-16 code units. Keep pairs
    // and escaped backslashes intact. Let serde reject any other syntax errors.
    fn unit(bytes: &[u8]) -> Option<u16> {
        let hex = bytes.strip_prefix(br"\u")?.get(..4)?;
        hex.iter().all(u8::is_ascii_hexdigit).then_some(())?;
        u16::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()
    }
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'\\' {
            i += 1;
            continue;
        }
        match unit(&bytes[i..]) {
            Some(0xd800..=0xdbff) if matches!(unit(&bytes[i + 6..]), Some(0xdc00..=0xdfff)) => {
                i += 12;
            }
            Some(0xd800..=0xdfff) => {
                bytes[i..i + 6].copy_from_slice(br"\ufffd");
                i += 6;
            }
            _ => i += 2,
        }
    }
    serde_json::from_slice(&bytes).ok()
}

// Wired to `readers::t3` Orchestration Flow reader.
pub(crate) fn t3_list_project_refs() -> Vec<ProjectRef> {
    t3::list_project_refs()
}

pub(crate) fn t3_has_sessions(r: &ProjectRef) -> bool {
    !t3::sessions_for_ref(r).is_empty()
}

pub(crate) fn t3_latest_activity_ms(r: &ProjectRef) -> Option<i64> {
    t3::latest_activity_ms_for_ref(r)
}
