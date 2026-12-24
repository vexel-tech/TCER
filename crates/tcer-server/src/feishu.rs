//! Feishu (Lark) OAuth 2.0 opt-in login helper.
//!
//! 1:1 port of `server/backend/feishu.py`. Completely dormant (zero network calls)
//! when `TCER_FEISHU_APP_ID` / `TCER_FEISHU_APP_SECRET` are unset.

use std::time::Duration;

use serde_json::{Value, json};
use url::Url;

use crate::config::{ServerConfig, normalize_login_mode};

const AUTH_BASE: &str = "https://accounts.feishu.cn/open-apis/authen/v1/authorize";
const TOKEN_URL: &str = "https://open.feishu.cn/open-apis/authen/v2/oauth/token";
const USERINFO_URL: &str = "https://open.feishu.cn/open-apis/authen/v1/user_info";
const TIMEOUT_SECS: u64 = 10;

#[derive(Debug, Clone)]
pub struct FeishuUserInfo {
    pub open_id: String,
    pub name: String,
    pub avatar_url: String,
}

pub fn enabled(cfg: &ServerConfig) -> bool {
    cfg.feishu_app_id
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
        && cfg
            .feishu_app_secret
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
}

pub fn login_mode(cfg: &ServerConfig) -> String {
    normalize_login_mode(&cfg.login_mode)
}

pub fn password_enabled(cfg: &ServerConfig) -> bool {
    let mode = login_mode(cfg);
    if mode == "feishu" && !enabled(cfg) {
        return true;
    }
    mode == "password" || mode == "both"
}

pub fn feishu_login_enabled(cfg: &ServerConfig) -> bool {
    let mode = login_mode(cfg);
    enabled(cfg) && (mode == "feishu" || mode == "both")
}

pub fn redirect_uri(cfg: &ServerConfig, host: Option<&str>) -> String {
    if let Some(ov) = cfg.feishu_redirect_uri.as_deref() {
        let trimmed = ov.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    let h = host.unwrap_or("127.0.0.1:8890").trim();
    let h = if h.is_empty() { "127.0.0.1:8890" } else { h };
    let host_only = h.split(':').next().unwrap_or(h);
    let local = matches!(host_only, "127.0.0.1" | "localhost" | "0.0.0.0");
    let scheme = if local { "http" } else { "https" };
    format!("{scheme}://{h}/api/auth/feishu/callback")
}

pub fn authorize_url(cfg: &ServerConfig, state: &str, redirect: &str) -> String {
    let mut u = Url::parse(AUTH_BASE).expect("valid AUTH_BASE URL");
    u.query_pairs_mut()
        .append_pair("client_id", cfg.feishu_app_id.as_deref().unwrap_or(""))
        .append_pair("redirect_uri", redirect)
        .append_pair("response_type", "code")
        .append_pair("state", state);
    u.to_string()
}

pub async fn exchange_code(
    cfg: &ServerConfig,
    code: &str,
    redirect: &str,
) -> Result<String, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(TIMEOUT_SECS))
        .build()
        .map_err(|e| format!("网络请求失败：{e}"))?;

    let payload = json!({
        "grant_type": "authorization_code",
        "client_id": cfg.feishu_app_id.as_deref().unwrap_or(""),
        "client_secret": cfg.feishu_app_secret.as_deref().unwrap_or(""),
        "code": code,
        "redirect_uri": redirect,
    });

    let resp = client
        .post(TOKEN_URL)
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("网络请求失败：{e}"))?;

    let status = resp.status();
    let body_bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("网络请求失败：{e}"))?;
    let data: Value = serde_json::from_slice(&body_bytes).map_err(|_| {
        format!(
            "HTTP {} from {TOKEN_URL}",
            status.as_u16()
        )
    })?;

    if let Some(tok) = data
        .get("access_token")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    {
        return Ok(tok.to_string());
    }

    let msg = data
        .get("error_description")
        .and_then(|v| v.as_str())
        .or_else(|| data.get("error").and_then(|v| v.as_str()))
        .or_else(|| data.get("msg").and_then(|v| v.as_str()))
        .map(ToString::to_string)
        .unwrap_or_else(|| data.to_string());
    Err(format!("换取 token 失败：{msg}"))
}

pub async fn fetch_user_info(user_access_token: &str) -> Result<FeishuUserInfo, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(TIMEOUT_SECS))
        .build()
        .map_err(|e| format!("网络请求失败：{e}"))?;

    let resp = client
        .get(USERINFO_URL)
        .header("Authorization", format!("Bearer {user_access_token}"))
        .send()
        .await
        .map_err(|e| format!("网络请求失败：{e}"))?;

    let status = resp.status();
    let body_bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("网络请求失败：{e}"))?;
    let data: Value = serde_json::from_slice(&body_bytes)
        .map_err(|_| format!("HTTP {} from {USERINFO_URL}", status.as_u16()))?;

    let code = data.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
    if code != 0 {
        let msg = data
            .get("msg")
            .and_then(|v| v.as_str())
            .map(ToString::to_string)
            .unwrap_or_else(|| data.to_string());
        return Err(format!("获取用户信息失败：{msg}"));
    }

    let d = data.get("data").unwrap_or(&Value::Null);
    let open_id = d
        .get("open_id")
        .and_then(|v| v.as_str())
        .or_else(|| d.get("union_id").and_then(|v| v.as_str()))
        .or_else(|| d.get("user_id").and_then(|v| v.as_str()))
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "用户信息缺少 open_id".to_string())?;

    let name = d
        .get("name")
        .and_then(|v| v.as_str())
        .or_else(|| d.get("en_name").and_then(|v| v.as_str()))
        .filter(|s| !s.is_empty())
        .unwrap_or("飞书用户")
        .to_string();

    let avatar_url = d
        .get("avatar_url")
        .and_then(|v| v.as_str())
        .or_else(|| d.get("avatar_big").and_then(|v| v.as_str()))
        .or_else(|| d.get("avatar_thumb").and_then(|v| v.as_str()))
        .unwrap_or("")
        .to_string();

    Ok(FeishuUserInfo {
        open_id: open_id.to_string(),
        name,
        avatar_url,
    })
}
