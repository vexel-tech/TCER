//! TypeSafe AI (System One / Jev) client with 128-entry SHA-256 disk cache and billing usage ledger
//! (`core/typesafe_client.py` port).
//!
//! Endpoint: `POST {base_url}/v1/systemone`
//! Disk files (100% compatible with legacy JSON schemas in `prefs_dir()`):
//! - `tcer_typesafe_cache.json`: 128-entry content-addressed response cache
//! - `tcer_typesafe_usage.json`: cumulative real-network billing ledger (`$0.042/MTok` input)

use std::fmt;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use once_cell::sync::Lazy;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::app_dirs::{atomic_write, prefs_dir};
use crate::llm_prompts::{self, LlmDerived};
use crate::models::SessionReport;

pub const DEFAULT_BASE_URL: &str = "https://api.typesafe.ai";
pub const DEFAULT_MODEL: &str = "jev-latest";
pub const TIMEOUT_S: u64 = 25;

const CACHE_FILENAME: &str = "tcer_typesafe_cache.json";
const CACHE_MAX_ENTRIES: usize = 128;
const USAGE_FILENAME: &str = "tcer_typesafe_usage.json";
pub const USAGE_PRICE_PER_MTOK: f64 = 0.042;

#[derive(Debug, Clone)]
pub struct TypesafeError(pub String);

impl fmt::Display for TypesafeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TypesafeError {}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TypesafeUsageStats {
    pub requests: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
}

#[derive(Default)]
struct TypesafeStore {
    cache_loaded_dir: Option<PathBuf>,
    /// Ordered `(cache_key, entry_json)` list preserving insertion/MRU order up to 128 entries.
    cache_entries: Vec<(String, Value)>,
    usage_loaded_dir: Option<PathBuf>,
    usage: TypesafeUsageStats,
}

static STORE: Lazy<Mutex<TypesafeStore>> = Lazy::new(|| Mutex::new(TypesafeStore::default()));

fn usage_path() -> PathBuf {
    prefs_dir().join(USAGE_FILENAME)
}

fn cache_path() -> PathBuf {
    prefs_dir().join(CACHE_FILENAME)
}

fn ensure_usage_loaded(store: &mut TypesafeStore) {
    let cur_dir = prefs_dir();
    if store.usage_loaded_dir.as_ref() == Some(&cur_dir) {
        return;
    }
    store.usage_loaded_dir = Some(cur_dir.clone());
    store.usage = TypesafeUsageStats::default();
    if let Ok(raw) = fs::read_to_string(cur_dir.join(USAGE_FILENAME)) {
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) {
            store.usage.requests = map.get("requests").and_then(|v| v.as_i64()).unwrap_or(0);
            store.usage.input_tokens = map
                .get("input_tokens")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            store.usage.output_tokens = map
                .get("output_tokens")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
        }
    }
}

fn record_usage(data: &Value) {
    let Some(usage) = data.get("usage").and_then(|v| v.as_object()) else {
        return;
    };
    let in_tok = usage
        .get("input_tokens")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let out_tok = usage
        .get("output_tokens")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);

    let mut guard = STORE.lock().unwrap_or_else(|e| e.into_inner());
    ensure_usage_loaded(&mut guard);
    guard.usage.requests += 1;
    guard.usage.input_tokens += in_tok;
    guard.usage.output_tokens += out_tok;
    if let Ok(serialized) = serde_json::to_vec(&guard.usage) {
        let _ = atomic_write(&usage_path(), &serialized);
    }
}

/// Return cumulative real-network TypeSafe token billing stats.
pub fn usage_stats() -> TypesafeUsageStats {
    let mut guard = STORE.lock().unwrap_or_else(|e| e.into_inner());
    ensure_usage_loaded(&mut guard);
    guard.usage.clone()
}

/// Convert input token usage into USD at `$0.042/MTok` (output tokens and cache hits are free).
pub fn usage_cost_usd(stats: Option<&TypesafeUsageStats>) -> f64 {
    let owned;
    let s = match stats {
        Some(st) => st,
        None => {
            owned = usage_stats();
            &owned
        }
    };
    (s.input_tokens as f64) / 1_000_000.0 * USAGE_PRICE_PER_MTOK
}

fn ensure_cache_loaded(store: &mut TypesafeStore) {
    let cur_dir = prefs_dir();
    if store.cache_loaded_dir.as_ref() == Some(&cur_dir) {
        return;
    }
    store.cache_loaded_dir = Some(cur_dir.clone());
    store.cache_entries.clear();
    if let Ok(raw) = fs::read_to_string(cur_dir.join(CACHE_FILENAME)) {
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) {
            for (k, v) in map {
                if v.as_object().is_some_and(|o| o.contains_key("resp")) {
                    store.cache_entries.push((k, v));
                }
            }
        }
    }
}

fn save_cache(store: &mut TypesafeStore) {
    if store.cache_entries.len() > CACHE_MAX_ENTRIES {
        let excess = store.cache_entries.len() - CACHE_MAX_ENTRIES;
        store.cache_entries.drain(0..excess);
    }
    let mut obj = Map::new();
    for (k, v) in &store.cache_entries {
        obj.insert(k.clone(), v.clone());
    }
    if let Ok(bytes) = serde_json::to_vec(&Value::Object(obj)) {
        let _ = atomic_write(&cache_path(), &bytes);
    }
}

/// Deterministic sorted-key JSON serialization (independent of `serde_json` `preserve_order`).
fn write_canonical_json(v: &Value, out: &mut String) {
    match v {
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
            out.push_str(&serde_json::to_string(v).unwrap_or_else(|_| "null".to_string()));
        }
        Value::Array(arr) => {
            out.push('[');
            for (i, item) in arr.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical_json(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(k).unwrap_or_default());
                out.push(':');
                write_canonical_json(&map[k], out);
            }
            out.push('}');
        }
    }
}

pub fn cache_key(base_url: &str, model: &str, state: &Value, questions: &Value) -> String {
    let envelope = json!({
        "m": model,
        "q": questions,
        "s": state,
        "u": base_url,
    });
    let mut canonical = String::new();
    write_canonical_json(&envelope, &mut canonical);
    let mut hasher = Sha256::new();
    hasher.update(canonical.as_bytes());
    format!("{:x}", hasher.finalize())
}

pub fn cache_clear() {
    {
        let mut guard = STORE.lock().unwrap_or_else(|e| e.into_inner());
        guard.cache_entries.clear();
        guard.cache_loaded_dir = None;
    }
    let _ = fs::remove_file(cache_path());
}

/// `strip` -> trim trailing `/` -> strip `/v1` suffix (`evaluate_url` appends `/v1/systemone`).
pub fn normalize_base_url(raw: &str) -> String {
    let mut url = raw.trim().trim_end_matches('/');
    if url.is_empty() {
        return DEFAULT_BASE_URL.to_string();
    }
    if let Some(stripped) = url.strip_suffix("/v1") {
        url = stripped.trim_end_matches('/');
    }
    if url.is_empty() {
        DEFAULT_BASE_URL.to_string()
    } else {
        url.to_string()
    }
}

pub fn evaluate_url(base_url: &str) -> String {
    format!("{}/v1/systemone", normalize_base_url(base_url))
}

fn format_http_error(code: u16, raw_bytes: &[u8]) -> TypesafeError {
    let detail = serde_json::from_slice::<Value>(raw_bytes).ok();
    let err_msg = detail
        .as_ref()
        .and_then(|d| d.as_object())
        .and_then(|o| o.get("error").or_else(|| o.get("message")))
        .map(|v| {
            if let Some(s) = v.as_str() {
                s.to_string()
            } else if let Some(m) = v.get("message").and_then(|x| x.as_str()) {
                m.to_string()
            } else {
                v.to_string()
            }
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            String::from_utf8_lossy(raw_bytes)
                .chars()
                .take(300)
                .collect()
        });

    let msg = match code {
        401 => format!("TypeSafe 鉴权失败 (HTTP 401)：API Key 无效或缺失。{err_msg}")
            .trim()
            .to_string(),
        422 => format!(
            "TypeSafe 请求校验失败 (HTTP 422)：{}",
            if err_msg.is_empty() {
                "参数格式不符合 Schema 规范"
            } else {
                &err_msg
            }
        ),
        429 => format!(
            "TypeSafe 请求过于频繁 (HTTP 429)：触发速率限制，请稍后重试。{err_msg}"
        )
        .trim()
        .to_string(),
        529 => format!("TypeSafe 服务暂时过载 (HTTP 529)：请稍后重试。{err_msg}")
            .trim()
            .to_string(),
        _ => format!(
            "TypeSafe 服务异常 (HTTP {code})：{}",
            if err_msg.is_empty() {
                "请求失败"
            } else {
                &err_msg
            }
        ),
    };
    TypesafeError(msg)
}

/// Issue a single-request parallel fan-out evaluation against TypeSafe System One (`/v1/systemone`).
pub fn evaluate(
    state: &Value,
    questions: &Value,
    api_key: &str,
    base_url: &str,
    model: &str,
    timeout_secs: u64,
    use_cache: bool,
) -> Result<Value, TypesafeError> {
    let key = api_key.trim();
    if key.is_empty() {
        return Err(TypesafeError("未提供 TypeSafe API Key".to_string()));
    }
    let q_empty = questions.as_object().map(|o| o.is_empty()).unwrap_or(true);
    if q_empty {
        return Err(TypesafeError("问题字典 (questions) 不能为空".to_string()));
    }

    let eff_base = if base_url.trim().is_empty() {
        DEFAULT_BASE_URL
    } else {
        base_url
    };
    let eff_model = if model.trim().is_empty() {
        DEFAULT_MODEL
    } else {
        model.trim()
    };

    let ckey = if use_cache {
        let ck = cache_key(eff_base, eff_model, state, questions);
        let mut guard = STORE.lock().unwrap_or_else(|e| e.into_inner());
        ensure_cache_loaded(&mut guard);
        if let Some((_, hit)) = guard.cache_entries.iter().find(|(k, _)| k == &ck) {
            if let Some(resp) = hit.get("resp") {
                return Ok(resp.clone());
            }
        }
        Some(ck)
    } else {
        None
    };

    let url = evaluate_url(eff_base);
    let payload = json!({
        "state": state,
        "model": eff_model,
        "questions": questions,
    });

    let client = Client::builder()
        .timeout(Duration::from_secs(timeout_secs.max(1)))
        .build()
        .map_err(|e| TypesafeError(format!("TypeSafe 请求初始化失败：{e}")))?;

    let resp = client
        .post(&url)
        .header("Content-Type", "application/json; charset=utf-8")
        .header("Accept", "application/json")
        .header("Authorization", format!("Bearer {key}"))
        .header("Connection", "close")
        .json(&payload)
        .send()
        .map_err(|e| TypesafeError(format!("无法连接 TypeSafe 服务：{e}")))?;

    let status = resp.status();
    let raw = resp
        .bytes()
        .map_err(|e| TypesafeError(format!("TypeSafe 请求失败：{e}")))?;

    if !status.is_success() {
        return Err(format_http_error(status.as_u16(), &raw));
    }

    let data: Value = serde_json::from_slice(&raw)
        .map_err(|_| TypesafeError("TypeSafe 返回了无法解析的响应数据".to_string()))?;

    if !data.as_object().is_some_and(|o| o.contains_key("answers")) {
        return Err(TypesafeError(
            "TypeSafe 返回数据缺少 'answers' 字段".to_string(),
        ));
    }

    // Record real network billing usage only (cache hits returned early above)
    record_usage(&data);

    if let Some(ck) = ckey {
        let now_s = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let mut guard = STORE.lock().unwrap_or_else(|e| e.into_inner());
        ensure_cache_loaded(&mut guard);
        guard.cache_entries.retain(|(k, _)| k != &ck);
        guard.cache_entries.push((
            ck,
            json!({
                "resp": data,
                "cached_at": now_s,
            }),
        ));
        save_cache(&mut guard);
    }

    Ok(data)
}

/// Execute the 2-pass hierarchical Jev phase-space dynamics cascade
/// (Pass 1 macro topology + Pass 2 micro forensic autopsy -> authoritative Markdown + telemetry JSON).
#[allow(clippy::too_many_arguments)]
pub fn evaluate_dynamics_cascade<F>(
    report: &SessionReport,
    derived: &LlmDerived,
    api_key: &str,
    base_url: &str,
    model: &str,
    dialogue: Option<&[String]>,
    timeout_secs: u64,
    mut on_progress: Option<F>,
) -> Result<(String, Value), TypesafeError>
where
    F: FnMut(&str),
{
    if let Some(cb) = on_progress.as_mut() {
        cb("正在提取关键里程碑节点…");
    }
    let singularities = llm_prompts::detect_phase_singularities(report, derived, 16);

    if let Some(cb) = on_progress.as_mut() {
        cb(&format!(
            "阶段 1/2：全局形态与关键节点判定（共 {} 个节点）…",
            singularities.len()
        ));
    }
    let (s1_state, s1_questions) = llm_prompts::build_jev_pass1_topology_payload(
        report,
        derived,
        dialogue,
        Some(&singularities),
    );
    let pass1_resp = evaluate(
        &s1_state,
        &s1_questions,
        api_key,
        base_url,
        model,
        timeout_secs,
        true,
    )?;

    if let Some(cb) = on_progress.as_mut() {
        cb("阶段 2/2：分析关键转折点原因…");
    }
    let (s2_state, s2_questions) = llm_prompts::build_jev_pass2_autopsy_payload(
        report,
        derived,
        &pass1_resp,
        dialogue,
        Some(&singularities),
    );

    let pass2_resp = if s2_questions
        .as_object()
        .is_some_and(|o| !o.is_empty())
    {
        // Graceful fallback to Pass 1 if Pass 2 encounters a transient edge failure
        evaluate(
            &s2_state,
            &s2_questions,
            api_key,
            base_url,
            model,
            timeout_secs,
            true,
        )
        .ok()
    } else {
        None
    };

    if let Some(cb) = on_progress.as_mut() {
        cb("正在结合本地遥测合成分析报告…");
    }
    let (text, dyn_data) = llm_prompts::synthesize_authoritative_dynamics_report(
        report,
        derived,
        &pass1_resp,
        pass2_resp.as_ref(),
        Some(&singularities),
    );
    Ok((text, dyn_data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_typesafe_url_and_canonical_cache_key() {
        assert_eq!(
            evaluate_url("https://api.typesafe.ai/v1/"),
            "https://api.typesafe.ai/v1/systemone"
        );
        assert_eq!(evaluate_url(""), "https://api.typesafe.ai/v1/systemone");

        // Regardless of insertion order under preserve_order, cache_key must be identical
        let s1 = json!({"b": 2, "a": 1});
        let s2 = json!({"a": 1, "b": 2});
        let q1 = json!({"q2": {"type": "noul"}, "q1": {"type": "choice"}});
        let q2 = json!({"q1": {"type": "choice"}, "q2": {"type": "noul"}});
        assert_eq!(
            cache_key(DEFAULT_BASE_URL, DEFAULT_MODEL, &s1, &q1),
            cache_key(DEFAULT_BASE_URL, DEFAULT_MODEL, &s2, &q2),
        );

        let stats = TypesafeUsageStats {
            requests: 2,
            input_tokens: 1_000_000,
            output_tokens: 50_000,
        };
        assert!((usage_cost_usd(Some(&stats)) - 0.042).abs() < 1e-12);
    }
}
