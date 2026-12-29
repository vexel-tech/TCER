//! Persistence for TCER UI preferences (`tcer_ui.json`), upload selection (`tcer_upload.json`),
//! upload server config (`tcer_ui.json["upload"]`), LLM config (`tcer_llm.json`), and saved
//! LLM interpretation reports (`tcer_llm_reports.json`).
//!
//! 100% JSON schema compatible with legacy TCER configuration files.

use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::app_dirs::{atomic_write, prefs_dir};

// ---------------------------------------------------------------------------
// 1. UI Preferences (`tcer_ui.json`)
// ---------------------------------------------------------------------------

pub mod ui {
    use super::*;

    /// Persisted desktop window geometry in physical pixels (multi-monitor safe).
    #[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
    pub struct WindowBounds {
        pub x: i32,
        pub y: i32,
        pub width: u32,
        pub height: u32,
        #[serde(default)]
        pub maximized: bool,
    }

    /// Typed view over optional Workbench appearance & shell preferences in `tcer_ui.json`.
    /// All fields are optional with `#[serde(default)]` and unknown/legacy keys are preserved
    /// via `#[serde(flatten)]` for 100% backward compatibility with existing `tcer_ui.json`.
    #[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
    pub struct UiPrefs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub sidebar_width: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub contrast_pct: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub glass_opacity_pct: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub chat_width: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub show_sidebar_backdrop: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub window_bounds: Option<WindowBounds>,
        #[serde(flatten)]
        pub extra: Map<String, Value>,
    }

    static GEOMETRY_RE: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"^\d{3,5}x\d{3,5}[+-]-?\d+[+-]-?\d+$").expect("valid regex"));

    pub fn prefs_path() -> PathBuf {
        prefs_dir().join("tcer_ui.json")
    }

    pub fn load() -> Map<String, Value> {
        let Ok(raw) = fs::read_to_string(prefs_path()) else {
            return Map::new();
        };
        match serde_json::from_str::<Value>(&raw) {
            Ok(Value::Object(m)) => m,
            _ => Map::new(),
        }
    }

    pub fn load_typed() -> UiPrefs {
        let map = load();
        if let Ok(parsed) = serde_json::from_value::<UiPrefs>(Value::Object(map.clone())) {
            return parsed;
        }
        // Resilient fallback if an individual legacy field has an unexpected JSON type.
        let window_bounds = map
            .get("window_bounds")
            .and_then(|v| serde_json::from_value::<WindowBounds>(v.clone()).ok());
        UiPrefs {
            sidebar_width: map.get("sidebar_width").and_then(Value::as_f64),
            contrast_pct: map.get("contrast_pct").and_then(Value::as_f64),
            glass_opacity_pct: map.get("glass_opacity_pct").and_then(Value::as_f64),
            chat_width: map.get("chat_width").cloned(),
            show_sidebar_backdrop: map.get("show_sidebar_backdrop").and_then(Value::as_bool),
            window_bounds,
            extra: map,
        }
    }

    pub fn load_window_bounds() -> Option<WindowBounds> {
        load()
            .get("window_bounds")
            .and_then(|v| serde_json::from_value::<WindowBounds>(v.clone()).ok())
    }

    pub fn save(prefs: &Map<String, Value>) {
        if let Ok(text) = serde_json::to_string_pretty(&Value::Object(prefs.clone())) {
            let _ = atomic_write(&prefs_path(), text.as_bytes());
        }
    }

    pub fn valid_geometry(geometry: &str) -> bool {
        GEOMETRY_RE.is_match(geometry)
    }

    pub fn get_termbase_path() -> Option<String> {
        load()
            .get("termbase_path")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    pub fn set_termbase_path(path: Option<&str>) {
        let mut prefs = load();
        match path.map(str::trim).filter(|s| !s.is_empty()) {
            Some(p) => {
                prefs.insert("termbase_path".to_string(), Value::String(p.to_string()));
            }
            None => {
                prefs.remove("termbase_path");
            }
        }
        save(&prefs);
    }
}

// ---------------------------------------------------------------------------
// 2. Upload Remembered Selection (`tcer_upload.json`)
// ---------------------------------------------------------------------------

pub mod upload_prefs {
    use super::*;

    #[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
    pub struct UploadPrefs {
        #[serde(default)]
        pub last_projects: Vec<String>,
        #[serde(default)]
        pub hidden_dirs: Vec<String>,
    }

    pub fn prefs_path() -> PathBuf {
        prefs_dir().join("tcer_upload.json")
    }

    pub fn load() -> UploadPrefs {
        let Ok(raw) = fs::read_to_string(prefs_path()) else {
            return UploadPrefs::default();
        };
        let Ok(Value::Object(stored)) = serde_json::from_str::<Value>(&raw) else {
            return UploadPrefs::default();
        };
        let mut last_projects: Vec<String> = stored
            .get("last_projects")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        if last_projects.is_empty() {
            if let Some(single) = stored
                .get("last_project")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                last_projects.push(single.to_string());
            }
        }
        let hidden_dirs: Vec<String> = stored
            .get("hidden_dirs")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        UploadPrefs {
            last_projects,
            hidden_dirs,
        }
    }

    pub fn save(prefs: &UploadPrefs) -> std::io::Result<()> {
        let out = json!({
            "last_projects": prefs.last_projects,
            "hidden_dirs": prefs.hidden_dirs,
        });
        let text = serde_json::to_string_pretty(&out).unwrap_or_else(|_| "{}".to_string());
        atomic_write(&prefs_path(), text.as_bytes())
    }
}

// ---------------------------------------------------------------------------
// 3. Upload Endpoint & Consent Config (`tcer_ui.json["upload"]`)
// ---------------------------------------------------------------------------

pub mod upload_config {
    use super::*;

    pub const DEFAULT_URL: &str = "";
    pub const DEFAULT_DETAIL: bool = true;
    pub const DEFAULT_AUTO_UPLOAD: bool = false;
    pub const DEFAULT_SEMANTIC_CONSENT: bool = false;
    const SECTION: &str = "upload";

    #[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
    pub struct StoredUploadConfig {
        pub url: String,
        pub auth_token: String,
        pub detail: bool,
        pub auto_upload: bool,
        pub semantic_consent: bool,
        pub last_upload_ts: Option<i64>,
        pub default_url: String,
    }

    fn section() -> Map<String, Value> {
        ui::load()
            .get(SECTION)
            .and_then(|v| v.as_object())
            .cloned()
            .unwrap_or_default()
    }

    pub fn server_url() -> Option<String> {
        let sec = section();
        let v = sec
            .get("url")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .trim_end_matches('/');
        if !v.is_empty() {
            return Some(v.to_string());
        }
        let d = DEFAULT_URL.trim_end_matches('/');
        if !d.is_empty() {
            Some(d.to_string())
        } else {
            None
        }
    }

    pub fn auth_token() -> Option<String> {
        let sec = section();
        let v = sec
            .get("auth_token")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim();
        if v.is_empty() {
            None
        } else {
            Some(v.to_string())
        }
    }

    pub fn upload_detail() -> bool {
        section()
            .get("detail")
            .and_then(|v| v.as_bool())
            .unwrap_or(DEFAULT_DETAIL)
    }

    pub fn semantic_consent() -> bool {
        section()
            .get("semantic_consent")
            .and_then(|v| v.as_bool())
            .unwrap_or(DEFAULT_SEMANTIC_CONSENT)
    }

    pub fn upload_enabled() -> bool {
        true
    }

    pub fn auto_upload() -> bool {
        section()
            .get("auto_upload")
            .and_then(|v| v.as_bool())
            .unwrap_or(DEFAULT_AUTO_UPLOAD)
    }

    pub fn last_upload_ts() -> Option<i64> {
        let sec = section();
        let ts = sec.get("last_upload_ts").and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_f64().map(|f| f as i64))
        })?;
        if ts > 0 { Some(ts) } else { None }
    }

    pub fn set_last_upload_ts(ts: i64) {
        let mut prefs = ui::load();
        let mut sec = prefs
            .get(SECTION)
            .and_then(|v| v.as_object())
            .cloned()
            .unwrap_or_default();
        sec.insert("last_upload_ts".to_string(), Value::Number(ts.into()));
        prefs.insert(SECTION.to_string(), Value::Object(sec));
        ui::save(&prefs);
    }

    pub fn stored_config() -> StoredUploadConfig {
        let sec = section();
        StoredUploadConfig {
            url: sec
                .get("url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string(),
            auth_token: sec
                .get("auth_token")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string(),
            detail: sec
                .get("detail")
                .and_then(|v| v.as_bool())
                .unwrap_or(DEFAULT_DETAIL),
            auto_upload: sec
                .get("auto_upload")
                .and_then(|v| v.as_bool())
                .unwrap_or(DEFAULT_AUTO_UPLOAD),
            semantic_consent: semantic_consent(),
            last_upload_ts: last_upload_ts(),
            default_url: DEFAULT_URL.to_string(),
        }
    }

    pub fn save(
        url: &str,
        auth_token: &str,
        detail: bool,
        auto_upload: bool,
        last_upload_ts_opt: Option<i64>,
        semantic_consent_opt: Option<bool>,
    ) {
        let mut prefs = ui::load();
        let old_sec = prefs
            .get(SECTION)
            .and_then(|v| v.as_object())
            .cloned()
            .unwrap_or_default();
        let out_ts = last_upload_ts_opt.or_else(|| {
            old_sec
                .get("last_upload_ts")
                .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
        });
        let sem = semantic_consent_opt.unwrap_or_else(|| {
            old_sec
                .get("semantic_consent")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
        });
        let mut sec_data = Map::new();
        sec_data.insert("url".into(), Value::String(url.trim().to_string()));
        sec_data.insert(
            "auth_token".into(),
            Value::String(auth_token.trim().to_string()),
        );
        sec_data.insert("detail".into(), Value::Bool(detail));
        sec_data.insert("auto_upload".into(), Value::Bool(auto_upload));
        sec_data.insert("semantic_consent".into(), Value::Bool(sem));
        if let Some(ts) = out_ts {
            sec_data.insert("last_upload_ts".into(), Value::Number(ts.into()));
        }
        prefs.insert(SECTION.to_string(), Value::Object(sec_data));
        ui::save(&prefs);
    }
}

// ---------------------------------------------------------------------------
// 4. LLM & TypeSafe Config (`tcer_llm.json`)
// ---------------------------------------------------------------------------

pub mod llm {
    use super::*;

    pub const SCOPES: &[&str] = &["metrics", "dialog", "tools"];
    pub const DEFAULT_SCOPE: &str = "full";
    pub const DIALOG_DETAILS: &[&str] = &["standard", "rich", "full"];
    pub const DEFAULT_DIALOG_DETAIL: &str = "full";

    #[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
    pub struct LlmPrefs {
        pub base_url: String,
        pub api_key: String,
        pub model: String,
        pub scopes: Vec<String>,
        pub scope: String,
        pub dialog_detail: String,
        pub typesafe_key: String,
        pub typesafe_base_url: String,
        pub typesafe_model: String,
    }

    impl Default for LlmPrefs {
        fn default() -> Self {
            Self {
                base_url: String::new(),
                api_key: String::new(),
                model: String::new(),
                scopes: SCOPES.iter().map(|s| (*s).to_string()).collect(),
                scope: DEFAULT_SCOPE.to_string(),
                dialog_detail: DEFAULT_DIALOG_DETAIL.to_string(),
                typesafe_key: String::new(),
                typesafe_base_url: "https://api.typesafe.ai".to_string(),
                typesafe_model: "jev-latest".to_string(),
            }
        }
    }

    pub fn prefs_path() -> PathBuf {
        prefs_dir().join("tcer_llm.json")
    }

    pub fn normalize_scopes_from_value(raw: Option<&Value>) -> Vec<String> {
        let default_vec = || SCOPES.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        match raw {
            None | Some(Value::Null) => default_vec(),
            Some(Value::Array(arr)) => {
                let mut out: Vec<String> = Vec::new();
                for item in arr {
                    let s = item
                        .as_str()
                        .map(|x| x.trim().to_lowercase())
                        .unwrap_or_default();
                    if s == "full" {
                        for &k in SCOPES {
                            if !out.iter().any(|e| e == k) {
                                out.push(k.to_string());
                            }
                        }
                    } else if SCOPES.contains(&s.as_str()) && !out.iter().any(|e| e == &s) {
                        out.push(s);
                    }
                }
                if out.is_empty() { default_vec() } else { out }
            }
            Some(Value::String(st)) => normalize_scopes_str(st),
            _ => default_vec(),
        }
    }

    pub fn normalize_scopes_str(raw: &str) -> Vec<String> {
        let s = raw.trim().to_lowercase();
        match s.as_str() {
            "full" => vec!["metrics".into(), "dialog".into(), "tools".into()],
            "dialog" => vec!["metrics".into(), "dialog".into()],
            "metrics" => vec!["metrics".into()],
            _ if SCOPES.contains(&s.as_str()) => vec![s],
            _ => SCOPES.iter().map(|k| (*k).to_string()).collect(),
        }
    }

    pub fn scopes_summary(scopes: &[String]) -> String {
        let has = |k: &str| scopes.iter().any(|s| s == k);
        if has("metrics") && has("dialog") && has("tools") {
            return "full".to_string();
        }
        if has("dialog") && !has("tools") && has("metrics") {
            return "dialog".to_string();
        }
        if scopes.len() == 1 && has("metrics") {
            return "metrics".to_string();
        }
        let mut parts = Vec::new();
        for &(k, lbl) in &[("metrics", "指标"), ("dialog", "对话"), ("tools", "工具")] {
            if has(k) {
                parts.push(lbl);
            }
        }
        if parts.is_empty() {
            "无".to_string()
        } else {
            parts.join("+")
        }
    }

    pub fn has_scope(target: &str, scopes_opt: Option<&[String]>) -> bool {
        let owned;
        let active: &[String] = match scopes_opt {
            Some(s) => s,
            None => {
                owned = load().scopes;
                &owned
            }
        };
        if target == "full" {
            active.iter().any(|s| s == "tools" || s == "full")
        } else {
            active.iter().any(|s| s == target)
        }
    }

    pub fn scope_level(scopes: &[String]) -> i32 {
        if scopes.iter().any(|s| s == "tools" || s == "full") {
            2
        } else if scopes.iter().any(|s| s == "dialog") {
            1
        } else {
            0
        }
    }

    pub fn normalize_dialog_detail(raw: Option<&str>) -> String {
        let s = raw.unwrap_or("").trim().to_lowercase();
        if DIALOG_DETAILS.contains(&s.as_str()) {
            s
        } else {
            DEFAULT_DIALOG_DETAIL.to_string()
        }
    }

    pub fn load() -> LlmPrefs {
        let mut prefs = LlmPrefs::default();
        let Ok(raw) = fs::read_to_string(prefs_path()) else {
            return prefs;
        };
        let Ok(Value::Object(stored)) = serde_json::from_str::<Value>(&raw) else {
            return prefs;
        };
        if let Some(v) = stored.get("base_url").and_then(|x| x.as_str()) {
            prefs.base_url = v.trim().to_string();
        }
        if let Some(v) = stored.get("api_key").and_then(|x| x.as_str()) {
            prefs.api_key = v.trim().to_string();
        }
        if let Some(v) = stored.get("model").and_then(|x| x.as_str()) {
            prefs.model = v.trim().to_string();
        }
        if let Some(v) = stored.get("typesafe_key").and_then(|x| x.as_str()) {
            prefs.typesafe_key = v.trim().to_string();
        }
        if let Some(v) = stored.get("typesafe_base_url").and_then(|x| x.as_str()) {
            let t = v.trim();
            if !t.is_empty() {
                prefs.typesafe_base_url = t.to_string();
            }
        }
        if let Some(v) = stored.get("typesafe_model").and_then(|x| x.as_str()) {
            let t = v.trim();
            if !t.is_empty() {
                prefs.typesafe_model = t.to_string();
            }
        }
        let raw_scopes = if stored.contains_key("scopes") {
            stored.get("scopes")
        } else {
            stored.get("scope")
        };
        prefs.scopes = normalize_scopes_from_value(raw_scopes);
        prefs.scope = scopes_summary(&prefs.scopes);
        prefs.dialog_detail =
            normalize_dialog_detail(stored.get("dialog_detail").and_then(|x| x.as_str()));
        prefs
    }

    pub fn save(cfg: &LlmPrefs) -> std::io::Result<()> {
        let mut normalized = cfg.clone();
        if normalized.typesafe_base_url.trim().is_empty() {
            normalized.typesafe_base_url = "https://api.typesafe.ai".to_string();
        }
        if normalized.typesafe_model.trim().is_empty() {
            normalized.typesafe_model = "jev-latest".to_string();
        }
        normalized.scope = scopes_summary(&normalized.scopes);
        normalized.dialog_detail = normalize_dialog_detail(Some(&normalized.dialog_detail));
        let text = serde_json::to_string_pretty(&normalized).unwrap_or_else(|_| "{}".to_string());
        atomic_write(&prefs_path(), text.as_bytes())
    }

    pub fn enabled() -> bool {
        let cfg = load();
        !cfg.base_url.is_empty() && !cfg.model.is_empty()
    }

    pub fn typesafe_enabled() -> bool {
        !load().typesafe_key.is_empty()
    }
}

// ---------------------------------------------------------------------------
// 5. Saved LLM Interpretation Reports (`tcer_llm_reports.json`)
// ---------------------------------------------------------------------------

pub mod llm_reports {
    use super::*;

    pub const MAX_REPORTS: usize = 200;
    static LOCK: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));

    pub fn reports_path() -> PathBuf {
        prefs_dir().join("tcer_llm_reports.json")
    }

    fn created_at_of(v: &Value) -> i64 {
        v.get("created_at")
            .and_then(|x| x.as_i64().or_else(|| x.as_f64().map(|f| f as i64)))
            .unwrap_or(0)
    }

    pub fn load() -> Vec<Value> {
        let Ok(raw) = fs::read_to_string(reports_path()) else {
            return Vec::new();
        };
        let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(&raw) else {
            return Vec::new();
        };
        let mut reports: Vec<Value> = arr.into_iter().filter(|v| v.is_object()).collect();
        reports.sort_by_key(|r| std::cmp::Reverse(created_at_of(r)));
        reports
    }

    pub fn save(reports: &[Value]) -> std::io::Result<()> {
        let text = serde_json::to_string_pretty(reports).unwrap_or_else(|_| "[]".to_string());
        atomic_write(&reports_path(), text.as_bytes())
    }

    pub fn append(entry: Value) -> std::io::Result<()> {
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut reports = load();
        reports.push(entry);
        reports.sort_by_key(|r| std::cmp::Reverse(created_at_of(r)));
        if reports.len() > MAX_REPORTS {
            reports.truncate(MAX_REPORTS);
        }
        save(&reports)
    }

    pub fn delete(report_id: &str) -> std::io::Result<()> {
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let kept: Vec<Value> = load()
            .into_iter()
            .filter(|r| r.get("id").and_then(|v| v.as_str()) != Some(report_id))
            .collect();
        save(&kept)
    }

    pub fn clear() -> std::io::Result<()> {
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        save(&[])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_geometry_and_llm_scope_normalization() {
        assert!(ui::valid_geometry("1600x900+160+40"));
        assert!(ui::valid_geometry("1920x1080+-1920+0"));
        assert!(!ui::valid_geometry("invalid"));

        assert_eq!(
            llm::normalize_scopes_str("dialog"),
            vec!["metrics".to_string(), "dialog".to_string()]
        );
        assert_eq!(
            llm::scopes_summary(&["metrics".into(), "tools".into()]),
            "指标+工具"
        );
        assert_eq!(
            llm::scopes_summary(&["metrics".into(), "dialog".into(), "tools".into()]),
            "full"
        );

        let legacy_json = json!({
            "geometry": "1600x900+100+50",
            "sidebar_width": 280,
            "contrast_pct": 110,
            "glass_opacity_pct": 85,
            "chat_width": "wide",
            "show_sidebar_backdrop": false,
            "window_bounds": { "x": 120, "y": 80, "width": 1440, "height": 900, "maximized": false },
            "upload": { "url": "http://localhost:8890" }
        });
        let parsed: ui::UiPrefs = serde_json::from_value(legacy_json.clone()).expect("UiPrefs");
        assert_eq!(parsed.sidebar_width, Some(280.0));
        assert_eq!(parsed.contrast_pct, Some(110.0));
        assert_eq!(parsed.glass_opacity_pct, Some(85.0));
        assert_eq!(parsed.show_sidebar_backdrop, Some(false));
        assert_eq!(
            parsed.window_bounds,
            Some(ui::WindowBounds {
                x: 120,
                y: 80,
                width: 1440,
                height: 900,
                maximized: false,
            })
        );
        assert_eq!(
            parsed.extra.get("geometry").and_then(Value::as_str),
            Some("1600x900+100+50")
        );
        let roundtrip = serde_json::to_value(&parsed).expect("roundtrip");
        assert_eq!(roundtrip.get("upload"), legacy_json.get("upload"));
    }
}
