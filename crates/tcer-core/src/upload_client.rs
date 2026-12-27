//! HTTP client for pushing TCER reports to the team server backend (`core/upload_client.py` port).
//!
//! Strictly opt-in: zero network activity unless explicitly invoked by user action or opt-in
//! `auto_upload` with a configured server URL. Mirrors the `/api/login` and `/api/upload` contract.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::blocking::Client;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::VERSION;
use crate::export;
use crate::models::SessionReport;
use crate::readers::{antigravity, claude, codex, omp, opencode, pi, t3};
use crate::user_input;

#[derive(Debug, Clone)]
pub struct UploadError(pub String);

impl fmt::Display for UploadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for UploadError {}

fn base_url(server_url: &str) -> Result<String, UploadError> {
    let trimmed = server_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(UploadError("未配置团队服务器地址".to_string()));
    }
    Ok(trimmed.to_string())
}

fn post_json(
    url: &str,
    payload: &Value,
    token: Option<&str>,
    timeout_secs: u64,
) -> Result<Value, UploadError> {
    let client = Client::builder()
        .timeout(Duration::from_secs(timeout_secs.max(1)))
        .build()
        .map_err(|e| UploadError(format!("初始化 HTTP 客户端失败：{e}")))?;

    let mut req = client
        .post(url)
        .header("Content-Type", "application/json; charset=utf-8");
    if let Some(tok) = token.map(str::trim).filter(|s| !s.is_empty()) {
        req = req.header("Authorization", format!("Bearer {tok}"));
    }

    let resp = req.json(payload).send().map_err(|e| {
        if e.is_timeout() {
            UploadError(format!("与服务器通信超时：{e}"))
        } else if e.is_connect() {
            UploadError(format!("无法连接服务器：{e}"))
        } else {
            UploadError(format!("与服务器通信中断：{e}"))
        }
    })?;

    let status = resp.status();
    let raw_bytes = resp
        .bytes()
        .map_err(|e| UploadError(format!("读取服务器响应中断：{e}")))?;

    if !status.is_success() {
        let detail = serde_json::from_slice::<Value>(&raw_bytes)
            .ok()
            .and_then(|v| {
                v.get("error")
                    .and_then(|e| e.as_str())
                    .map(|s| s.to_string())
            })
            .unwrap_or_default();
        let code = status.as_u16();
        if detail.is_empty() {
            return Err(UploadError(format!("HTTP {code}")));
        } else {
            return Err(UploadError(format!("HTTP {code}: {detail}")));
        }
    }

    if raw_bytes.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice::<Value>(&raw_bytes)
        .map_err(|_| UploadError("服务器返回了无法解析的响应".to_string()))
}

/// Stable pseudonym (`匿名-xxxxxxxx`) for anonymous uploads so one user's rows stay grouped
/// server-side without exposing their real identity.
pub fn anon_label(user: Option<&str>) -> String {
    let mut seed = user.unwrap_or("").trim().to_lowercase();
    if seed.is_empty() {
        seed = "anonymous".to_string();
    }
    let mut hasher = Sha256::new();
    hasher.update(seed.as_bytes());
    let hex = format!("{:x}", hasher.finalize());
    format!("匿名-{}", &hex[..8])
}

/// Stable local machine seed (`user@host`) used ONLY as input to `anon_label` SHA-256 hashing.
pub fn anon_seed() -> String {
    let who = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_default();
    let host = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .or_else(|_| {
            fs::read_to_string("/etc/hostname")
                .or_else(|_| fs::read_to_string("/proc/sys/kernel/hostname"))
                .map(|s| s.trim().to_string())
        })
        .unwrap_or_default();
    let combined = format!("{}@{}", who.trim(), host.trim());
    let stripped = combined.trim_matches('@');
    if stripped.is_empty() {
        "anonymous".to_string()
    } else {
        stripped.to_string()
    }
}

/// Exchange credentials for a bearer token (`POST /api/login`).
pub fn login(
    server_url: &str,
    username: &str,
    password: &str,
    timeout_secs: u64,
) -> Result<String, UploadError> {
    let url = format!("{}/api/login", base_url(server_url)?);
    let data = post_json(
        &url,
        &json!({
            "username": username,
            "password": password,
        }),
        None,
        timeout_secs,
    )?;
    let token = data
        .get("token")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| UploadError("登录失败：服务器未返回令牌".to_string()))?;
    Ok(token.to_string())
}

fn scrub_identifying(row: &mut Map<String, Value>, project: &str) {
    let sid = row
        .get("session_id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("session")
        .to_string();
    row.insert("title".into(), Value::String(format!("{project}-{sid}")));
    row.insert("path".into(), Value::String(String::new()));
    row.insert("cwd".into(), Value::String(String::new()));
    for key in ["git_repository", "git_branch"] {
        if row
            .get(key)
            .and_then(|v| v.as_str())
            .is_some_and(|s| !s.is_empty())
        {
            row.insert(key.into(), Value::String(String::new()));
        }
    }
}

fn lazy_user_messages(report: &SessionReport) -> Vec<String> {
    let path_opt: Option<&Path> = if report.meta.path.as_os_str().is_empty() {
        None
    } else {
        Some(&report.meta.path)
    };
    user_input::read_user_messages(
        &report.meta.source,
        path_opt,
        report.meta.session_id.as_deref(),
    )
}

/// Full ordered conversation blocks for a session report (empty on any failure).
pub fn read_conversation(report: &SessionReport) -> Vec<Value> {
    let meta = &report.meta;
    let source = if meta.source.is_empty() {
        "claude"
    } else {
        meta.source.as_str()
    };

    if meta.path.as_os_str().is_empty() {
        return Vec::new();
    }

    match source {
        "opencode" => {
            let Some(sid) = meta.session_id.as_deref().filter(|s| !s.is_empty()) else {
                return Vec::new();
            };
            opencode::read_conversation(&meta.path, sid)
        }
        "t3" => {
            let Some(sid) = meta.session_id.as_deref().filter(|s| !s.is_empty()) else {
                return Vec::new();
            };
            t3::read_conversation(&meta.path, sid)
        }
        "codex" => codex::read_conversation(&meta.path),
        "omp" => omp::read_conversation(&meta.path),
        "pi" => pi::read_conversation(&meta.path),
        "antigravity" => antigravity::read_conversation(&meta.path),
        _ => {
            let (_, main, session_dir) = claude::session_artifacts(&meta.path);
            let mut paths: Vec<PathBuf> = Vec::new();
            if main.is_file() {
                paths.push(main);
            } else if meta.path.is_file() {
                paths.push(meta.path.clone());
            }
            let sub = session_dir.join("subagents");
            if sub.is_dir() {
                if let Ok(rd) = fs::read_dir(&sub) {
                    let mut subs: Vec<PathBuf> = rd
                        .flatten()
                        .map(|e| e.path())
                        .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("jsonl"))
                        .collect();
                    subs.sort();
                    paths.extend(subs);
                }
            }
            let mut convo = Vec::new();
            for p in paths {
                convo.extend(claude::read_conversation(&p));
            }
            convo
        }
    }
}

/// Build the `/api/upload` JSON envelope from an analyzed project.
#[allow(clippy::too_many_arguments)]
pub fn build_payload(
    aggregate: &SessionReport,
    reports: &[SessionReport],
    n_sessions: usize,
    project: &str,
    user: Option<&str>,
    anonymous: bool,
    detail: bool,
    semantic_consent: bool,
) -> Value {
    let person: Option<String> = if anonymous {
        Some(anon_label(user))
    } else {
        user.map(|s| s.to_string())
    };
    // Always scrub filesystem paths, git remotes, and titles when uploading anonymously,
    // regardless of whether session-level `detail` rows are included.
    let scrub = anonymous;

    let mut agg_map = export::report_row_dict(aggregate);
    agg_map.insert("sessions_counted".into(), json!(n_sessions));
    if scrub {
        scrub_identifying(&mut agg_map, project);
    }

    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);

    let effective_consent = semantic_consent && detail && !anonymous;

    let mut payload = Map::new();
    payload.insert(
        "client_version".into(),
        Value::String(format!("tcer {VERSION}")),
    );
    payload.insert("anonymous".into(), Value::Bool(anonymous));
    payload.insert(
        "user".into(),
        person.map(Value::String).unwrap_or(Value::Null),
    );
    payload.insert("project".into(), Value::String(project.to_string()));
    payload.insert("detail".into(), Value::Bool(detail));
    payload.insert(
        "semantic_consent".into(),
        Value::Bool(effective_consent),
    );
    payload.insert("generated_at".into(), json!(now_ms));
    payload.insert("aggregate".into(), Value::Object(agg_map));

    if !reports.is_empty() {
        let mut sessions = Vec::with_capacity(reports.len());
        for r in reports {
            let mut row = export::report_row_dict(r);
            if scrub {
                scrub_identifying(&mut row, project);
            }
            if detail && !anonymous {
                let texts = if !r.usage.user_message_texts.is_empty() {
                    r.usage.user_message_texts.clone()
                } else {
                    lazy_user_messages(r)
                };
                row.insert("user_messages".into(), json!(texts));
                if effective_consent {
                    row.insert("conversation".into(), Value::Array(read_conversation(r)));
                }
            }
            sessions.push(Value::Object(row));
        }
        payload.insert("sessions".into(), Value::Array(sessions));
    }

    Value::Object(payload)
}

/// POST the upload payload to `/api/upload` and return the number of inserted rows.
pub fn upload(
    server_url: &str,
    token: Option<&str>,
    payload: &Value,
    timeout_secs: u64,
) -> Result<i64, UploadError> {
    let url = format!("{}/api/upload", base_url(server_url)?);
    let data = post_json(&url, payload, token, timeout_secs)?;
    Ok(data.get("inserted").and_then(|v| v.as_i64()).unwrap_or(0))
}

/// Build and upload a project's report using config-driven auth (`auth_token` or anonymous).
#[allow(clippy::too_many_arguments)]
pub fn token_upload(
    server_url: &str,
    auth_token: Option<&str>,
    aggregate: &SessionReport,
    reports: &[SessionReport],
    n_sessions: usize,
    project: &str,
    detail: bool,
    semantic_consent: bool,
) -> Result<i64, UploadError> {
    let clean_tok = auth_token.map(str::trim).filter(|s| !s.is_empty());
    let anonymous = clean_tok.is_none();
    let seed = if anonymous { Some(anon_seed()) } else { None };
    let payload = build_payload(
        aggregate,
        reports,
        n_sessions,
        project,
        seed.as_deref(),
        anonymous,
        detail,
        semantic_consent,
    );
    upload(server_url, clean_tok, &payload, 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{SessionMeta, TokenUsage};

    #[test]
    fn test_anon_label_and_scrubbing_contract() {
        let lbl1 = anon_label(Some("Alice"));
        let lbl2 = anon_label(Some("  alice  "));
        assert_eq!(lbl1, lbl2);
        assert!(lbl1.starts_with("匿名-"));
        assert_eq!(anon_label(None), anon_label(Some("")));

        let mut rep = SessionReport::default();
        rep.meta = SessionMeta {
            session_id: Some("sess-42".into()),
            title: Some("Secret task title".into()),
            cwd: Some("/home/alice/secret-repo".into()),
            path: PathBuf::from("/home/alice/.claude/projects/p/sess-42.jsonl"),
            git_repository: Some("https://github.com/alice/secret-repo".into()),
            git_branch: Some("alice/feature".into()),
            ..Default::default()
        };
        rep.usage = TokenUsage::default();

        // Anonymous + detail=true -> STILL scrubbed, zero raw paths/conversation leaked
        let p_anon_detail = build_payload(&rep, &[rep.clone()], 1, "TCER", Some("alice"), true, true, true);
        assert_eq!(p_anon_detail["anonymous"], true);
        assert_eq!(p_anon_detail["semantic_consent"], false);
        assert_eq!(p_anon_detail["user"], Value::String(lbl1));
        assert_eq!(p_anon_detail["sessions"][0]["title"], "TCER-sess-42");
        assert_eq!(p_anon_detail["sessions"][0]["cwd"], "");
        assert_eq!(p_anon_detail["sessions"][0]["path"], "");
        assert_eq!(p_anon_detail["sessions"][0]["git_repository"], "");
        assert_eq!(p_anon_detail["sessions"][0]["git_branch"], "");
        assert!(p_anon_detail["sessions"][0].get("conversation").is_none());

        // Named + detail=true + semantic_consent=false -> paths kept for owner, raw conversation omitted
        let p_named_no_consent = build_payload(&rep, &[rep.clone()], 1, "TCER", Some("alice"), false, true, false);
        assert_eq!(p_named_no_consent["semantic_consent"], false);
        assert!(p_named_no_consent["sessions"][0].get("conversation").is_none());

        // Named + detail=true + semantic_consent=true -> unscrubbed, semantic_consent=true, conversation attached
        let p_named = build_payload(&rep.clone(), &[rep], 1, "TCER", Some("alice"), false, true, true);
        assert_eq!(p_named["anonymous"], false);
        assert_eq!(p_named["semantic_consent"], true);
        assert_eq!(p_named["sessions"][0]["title"], "Secret task title");
        assert_eq!(p_named["sessions"][0]["cwd"], "/home/alice/secret-repo");
        assert!(p_named["sessions"][0].get("conversation").is_some());
    }
}
