//! TCER Team Telemetry & Concept Alignment Server (`tcer-server`).
//!
//! Pure-Rust `axum` + `rusqlite` replacement for `server/backend/*`, sharing
//! `tcer-core` directly with the Tauri v2 desktop application while preserving
//! 100% SQLite schema, migrations, and `/api/*` wire compatibility.

pub mod analysis;
pub mod auth;
pub mod concepts;
pub mod config;
pub mod db;
pub mod diagnosis;
pub mod feishu;
pub mod insights;
pub mod personas;
pub mod projectview;
pub mod sha1;

use std::collections::HashMap;
use std::fs;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path as AxumPath, RawQuery, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use serde_json::{Map, Value, json};
use url::form_urlencoded;

use crate::auth::{DEFAULT_TTL_SECONDS, LOGIN, LoginRateLimiter, OAUTH_STATE};
use crate::concepts::pipeline::ConceptPipeline;
use crate::config::ServerConfig;
use crate::db::{CommonFilters, Db, SessionDetailResult};

pub const MAX_BODY_BYTES: usize = 64 * 1024 * 1024; // 64 MiB
pub const ANON_MAX_BODY_BYTES: usize = 4 * 1024 * 1024; // 4 MiB cap for unauthenticated uploads
const ANON_UPLOAD_MAX_PER_MIN: usize = 30;
const ANON_UPLOAD_WINDOW_SEC: u64 = 60;
const OAUTH_NONCE_COOKIE: &str = "tcer_oauth_nonce";

pub struct ServerState {
    pub cfg: ServerConfig,
    pub db: Db,
    pub rate_limiter: LoginRateLimiter,
    pub anon_upload_limiter: LoginRateLimiter,
    pub concepts_pipeline: Arc<ConceptPipeline>,
    /// Set `false` in tests to skip the 500ms failed-login brute-force tarpit sleep.
    pub login_fail_delay: bool,
}

impl ServerState {
    pub fn new(cfg: ServerConfig) -> Arc<Self> {
        let db = Db::new(cfg.db_path.clone());
        Arc::new(Self {
            cfg,
            db,
            rate_limiter: LoginRateLimiter::default(),
            anon_upload_limiter: LoginRateLimiter::with_limits(
                ANON_UPLOAD_MAX_PER_MIN,
                ANON_UPLOAD_WINDOW_SEC,
            ),
            concepts_pipeline: Arc::new(ConceptPipeline::new()),
            login_fail_delay: true,
        })
    }

    pub fn for_test(cfg: ServerConfig) -> Arc<Self> {
        let db = Db::new(cfg.db_path.clone());
        Arc::new(Self {
            cfg,
            db,
            rate_limiter: LoginRateLimiter::default(),
            anon_upload_limiter: LoginRateLimiter::with_limits(
                ANON_UPLOAD_MAX_PER_MIN,
                ANON_UPLOAD_WINDOW_SEC,
            ),
            concepts_pipeline: Arc::new(ConceptPipeline::new()),
            login_fail_delay: false,
        })
    }

    /// Authenticate either an interactive login HMAC token OR a long-lived `tcer_...` auth token.
    pub fn auth_user(&self, headers: &HeaderMap) -> Option<String> {
        let auth_hdr = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok());
        let token = auth::bearer_from_header(auth_hdr)?;
        if let Some(u) = auth::verify_token(&self.cfg.secret, &token, LOGIN) {
            return Some(u);
        }
        self.db.verify_auth_token(&token).ok().flatten()
    }

    /// Authenticate ONLY an interactive login HMAC token (required for `/api/tokens` management).
    pub fn session_user(&self, headers: &HeaderMap) -> Option<String> {
        let auth_hdr = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok());
        let token = auth::bearer_from_header(auth_hdr)?;
        auth::verify_token(&self.cfg.secret, &token, LOGIN)
    }
}

pub fn build_router(state: Arc<ServerState>) -> Router {
    Router::new()
        .route("/api/health", get(h_health))
        .route("/api/config", get(h_config))
        .route("/api/login", post(h_login))
        .route("/api/me", get(h_me))
        .route("/api/auth/feishu/start", get(h_feishu_start))
        .route("/api/auth/feishu/callback", get(h_feishu_callback))
        .route("/api/upload", post(h_upload))
        .route("/api/filters", get(h_filters))
        .route(
            "/api/tokens",
            get(h_list_tokens)
                .post(h_create_token)
                .delete(h_delete_token),
        )
        .route("/api/dimensions", get(h_dimensions))
        .route("/api/compare", get(h_compare))
        .route("/api/insights", get(h_insights))
        .route("/api/overview", get(h_overview))
        .route("/api/detail", get(h_detail))
        .route("/api/exec", get(h_exec))
        .route("/api/engineering", get(h_engineering))
        .route("/api/diagnosis", get(h_diagnosis))
        .route("/api/projects", get(h_projects))
        .route("/api/aliases", get(h_get_aliases).post(h_set_alias))
        .route("/api/sessions", get(h_sessions))
        .route("/api/session", get(h_session))
        .route("/api/group-summary", get(h_group_summary))
        .route("/api/visibility", post(h_set_visibility))
        .route(
            "/api/concepts/{*sub}",
            get(h_concepts_get).post(h_concepts_post),
        )
        .fallback(any(h_fallback))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .with_state(state)
}

// ---------------------------------------------------------------------------
// Response & Query Helpers
// ---------------------------------------------------------------------------
fn json_resp(status: u16, val: Value) -> Response {
    let code = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let body = serde_json::to_vec(&val).unwrap_or_else(|_| b"{}".to_vec());
    (
        code,
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        body,
    )
        .into_response()
}

fn redirect_with_cookie_resp(location: &str, set_cookie: &str) -> Response {
    (
        StatusCode::FOUND,
        [
            (header::LOCATION, location),
            (header::SET_COOKIE, set_cookie),
        ],
    )
        .into_response()
}

fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    for val in headers.get_all(header::COOKIE) {
        let Ok(raw) = val.to_str() else {
            continue;
        };
        for part in raw.split(';') {
            if let Some((k, v)) = part.trim().split_once('=') {
                if k.trim() == name {
                    let trimmed = v.trim();
                    if !trimmed.is_empty() {
                        return Some(trimmed);
                    }
                }
            }
        }
    }
    None
}

fn unauthorized() -> Response {
    json_resp(401, json!({ "error": "unauthorized" }))
}

fn parse_query_map(raw: Option<&str>) -> HashMap<String, Vec<String>> {
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    let Some(q) = raw.filter(|s| !s.is_empty()) else {
        return map;
    };
    for (k, v) in form_urlencoded::parse(q.as_bytes()) {
        map.entry(k.into_owned()).or_default().push(v.into_owned());
    }
    map
}

fn qs_one<'a>(qs: &'a HashMap<String, Vec<String>>, key: &str) -> Option<&'a str> {
    qs.get(key).and_then(|v| v.first()).map(String::as_str)
}

fn qs_multi(qs: &HashMap<String, Vec<String>>, key: &str) -> Option<Vec<String>> {
    let vals = qs.get(key)?;
    let mut out = Vec::new();
    for v in vals {
        for x in v.split(',') {
            if !x.is_empty() {
                out.push(x.to_string());
            }
        }
    }
    if out.is_empty() { None } else { Some(out) }
}

fn common_filters_from_qs(qs: &HashMap<String, Vec<String>>) -> CommonFilters {
    let start_ts = qs_one(qs, "start")
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<i64>().ok());
    let end_ts = qs_one(qs, "end")
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<i64>().ok());
    CommonFilters {
        persons: qs_multi(qs, "persons"),
        projects: qs_multi(qs, "projects"),
        models: qs_multi(qs, "models"),
        start_ts,
        end_ts,
    }
}

fn parse_json_object(body: &Bytes) -> Option<Map<String, Value>> {
    if body.is_empty() || body.len() > MAX_BODY_BYTES {
        return None;
    }
    match serde_json::from_slice::<Value>(body).ok()? {
        Value::Object(m) => Some(m),
        _ => None,
    }
}

fn is_trusted_proxy(peer_ip: &str) -> bool {
    let Ok(raw) = std::env::var("TCER_TRUSTED_PROXIES") else {
        return false;
    };
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .any(|entry| entry == "*" || entry == peer_ip)
}

fn forwarded_ip(headers: &HeaderMap) -> Option<String> {
    if let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
        if let Some(first) = xff.split(',').next().map(str::trim).filter(|s| !s.is_empty()) {
            return Some(first.to_string());
        }
    }
    if let Some(real_ip) = headers.get("x-real-ip").and_then(|v| v.to_str().ok()) {
        let trimmed = real_ip.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    None
}

fn extract_client_ip(req_ext_addr: Option<SocketAddr>, headers: &HeaderMap) -> String {
    if let Some(addr) = req_ext_addr {
        let peer = addr.ip().to_string();
        if is_trusted_proxy(&peer) {
            if let Some(fwd) = forwarded_ip(headers) {
                return fwd;
            }
        }
        return peer;
    }
    if is_trusted_proxy("127.0.0.1") {
        if let Some(fwd) = forwarded_ip(headers) {
            return fwd;
        }
    }
    "127.0.0.1".to_string()
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------
async fn h_health() -> Response {
    json_resp(200, json!({ "ok": true }))
}

async fn h_config(State(st): State<Arc<ServerState>>) -> Response {
    json_resp(
        200,
        json!({
            "password_login": feishu::password_enabled(&st.cfg),
            "feishu_login": feishu::feishu_login_enabled(&st.cfg),
        }),
    )
}

async fn h_login(
    State(st): State<Arc<ServerState>>,
    headers: HeaderMap,
    req: axum::extract::Request,
) -> Response {
    if !feishu::password_enabled(&st.cfg) {
        return json_resp(
            403,
            json!({ "error": "账号密码登录已关闭，请使用飞书登录" }),
        );
    }
    let ext_addr = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ci| ci.0);
    let ip = extract_client_ip(ext_addr, &headers);
    if !st.rate_limiter.check_rate(&ip) {
        return json_resp(
            429,
            json!({ "error": "登录尝试过于频繁，请稍后再试" }),
        );
    }

    let Ok(bytes) = axum::body::to_bytes(req.into_body(), MAX_BODY_BYTES).await else {
        return json_resp(400, json!({ "error": "username and password required" }));
    };
    let Some(data) = parse_json_object(&bytes) else {
        return json_resp(400, json!({ "error": "username and password required" }));
    };
    let (Some(u_val), Some(p_val)) = (data.get("username"), data.get("password")) else {
        return json_resp(400, json!({ "error": "username and password required" }));
    };
    let username = val_as_string(u_val);
    let password = val_as_string(p_val);

    if st.db.verify_user(&username, &password).unwrap_or(false) {
        let tok = auth::issue_token(&st.cfg.secret, &username, DEFAULT_TTL_SECONDS, LOGIN);
        json_resp(200, json!({ "token": tok }))
    } else {
        st.rate_limiter.record_failure(&ip);
        if st.login_fail_delay {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        json_resp(401, json!({ "error": "invalid credentials" }))
    }
}

fn val_as_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

async fn h_me(State(st): State<Arc<ServerState>>, headers: HeaderMap) -> Response {
    let Some(user) = st.auth_user(&headers) else {
        return unauthorized();
    };
    if let Some(oid) = user.strip_prefix("feishu:") {
        if let Ok(Some(prof)) = st.db.get_feishu_user(oid) {
            return json_resp(
                200,
                json!({
                    "username": user,
                    "name": prof["name"],
                    "avatar_url": prof["avatar_url"],
                    "kind": "feishu",
                }),
            );
        }
    }
    json_resp(
        200,
        json!({
            "username": user,
            "name": user,
            "avatar_url": "",
            "kind": "password",
        }),
    )
}

async fn h_feishu_start(State(st): State<Arc<ServerState>>, headers: HeaderMap) -> Response {
    if !feishu::feishu_login_enabled(&st.cfg) {
        return json_resp(404, json!({ "error": "飞书登录未启用" }));
    }
    let nonce = auth::random_hex(16);
    let subject = format!("feishu-oauth-state:{nonce}");
    let state_tok = auth::issue_token(&st.cfg.secret, &subject, 600, OAUTH_STATE);
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    let redirect = feishu::redirect_uri(&st.cfg, host);
    let cookie = format!(
        "{OAUTH_NONCE_COOKIE}={nonce}; Path=/api/auth/feishu; HttpOnly; SameSite=Lax; Max-Age=600"
    );
    redirect_with_cookie_resp(&feishu::authorize_url(&st.cfg, &state_tok, &redirect), &cookie)
}

async fn h_feishu_callback(
    State(st): State<Arc<ServerState>>,
    headers: HeaderMap,
    RawQuery(raw_q): RawQuery,
) -> Response {
    if !feishu::feishu_login_enabled(&st.cfg) {
        return json_resp(404, json!({ "error": "飞书登录未启用" }));
    }
    let qs = parse_query_map(raw_q.as_deref());
    let code = qs_one(&qs, "code").unwrap_or("");
    let state_param = qs_one(&qs, "state").unwrap_or("");
    let cookie_nonce = cookie_value(&headers, OAUTH_NONCE_COOKIE).unwrap_or("");
    let clear_cookie =
        format!("{OAUTH_NONCE_COOKIE}=; Path=/api/auth/feishu; HttpOnly; SameSite=Lax; Max-Age=0");

    let verified_sub = auth::verify_token(&st.cfg.secret, state_param, OAUTH_STATE);
    let valid_state = !state_param.is_empty()
        && !cookie_nonce.is_empty()
        && verified_sub
            .as_deref()
            .and_then(|s| s.strip_prefix("feishu-oauth-state:"))
            == Some(cookie_nonce);
    if !valid_state {
        let enc: String = form_urlencoded::byte_serialize("登录校验失败，请重试".as_bytes()).collect();
        return redirect_with_cookie_resp(&format!("/?feishu_error={enc}"), &clear_cookie);
    }
    if code.is_empty() {
        let enc: String = form_urlencoded::byte_serialize("未收到授权码".as_bytes()).collect();
        return redirect_with_cookie_resp(&format!("/?feishu_error={enc}"), &clear_cookie);
    }

    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    let redirect = feishu::redirect_uri(&st.cfg, host);
    let tok = match feishu::exchange_code(&st.cfg, code, &redirect).await {
        Ok(t) => t,
        Err(e) => {
            let enc: String = form_urlencoded::byte_serialize(e.as_bytes()).collect();
            return redirect_with_cookie_resp(&format!("/?feishu_error={enc}"), &clear_cookie);
        }
    };
    let info = match feishu::fetch_user_info(&tok).await {
        Ok(i) => i,
        Err(e) => {
            let enc: String = form_urlencoded::byte_serialize(e.as_bytes()).collect();
            return redirect_with_cookie_resp(&format!("/?feishu_error={enc}"), &clear_cookie);
        }
    };

    let _ = st
        .db
        .upsert_feishu_user(&info.open_id, &info.name, Some(&info.avatar_url));
    let username = db::feishu_username(&info.open_id);
    let login_token = auth::issue_token(&st.cfg.secret, &username, DEFAULT_TTL_SECONDS, LOGIN);
    let frag = form_urlencoded::Serializer::new(String::new())
        .append_pair("token", &login_token)
        .append_pair("name", &info.name)
        .finish();
    redirect_with_cookie_resp(&format!("/#feishu={frag}"), &clear_cookie)
}

async fn h_upload(
    State(st): State<Arc<ServerState>>,
    headers: HeaderMap,
    req: axum::extract::Request,
) -> Response {
    let user = st.auth_user(&headers);
    let ext_addr = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ci| ci.0);

    let body = if user.is_none() {
        let allow_anon = std::env::var("TCER_ALLOW_ANONYMOUS_UPLOAD")
            .ok()
            .map(|v| {
                !matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "0" | "false" | "no" | "off"
                )
            })
            .unwrap_or(true);
        if !allow_anon {
            return unauthorized();
        }
        if let Ok(expected_key) = std::env::var("TCER_UPLOAD_KEY") {
            let expected_trimmed = expected_key.trim();
            if !expected_trimmed.is_empty() {
                let supplied = headers
                    .get("x-tcer-upload-key")
                    .and_then(|v| v.to_str().ok())
                    .map(str::trim)
                    .unwrap_or("");
                if supplied != expected_trimmed {
                    return unauthorized();
                }
            }
        }
        let ip = extract_client_ip(ext_addr, &headers);
        if !st.anon_upload_limiter.check_and_record(&ip) {
            return json_resp(
                429,
                json!({ "error": "匿名上传过于频繁，请稍后再试" }),
            );
        }
        match axum::body::to_bytes(req.into_body(), ANON_MAX_BODY_BYTES).await {
            Ok(b) => b,
            Err(_) => {
                return json_resp(
                    413,
                    json!({ "error": "匿名上传载荷超出 4 MiB 上限" }),
                );
            }
        }
    } else {
        match axum::body::to_bytes(req.into_body(), MAX_BODY_BYTES).await {
            Ok(b) => b,
            Err(_) => {
                return json_resp(413, json!({ "error": "invalid or too-large body" }));
            }
        }
    };

    let Some(data) = parse_json_object(&body) else {
        return json_resp(400, json!({ "error": "invalid or too-large body" }));
    };
    let anonymous = data
        .get("anonymous")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if user.is_none() && !anonymous {
        return unauthorized();
    }

    let consent = data
        .get("semantic_consent")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        && user.is_some()
        && !anonymous;

    let payload_user = data
        .get("user")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let person_opt: Option<String> = match &user {
        None => payload_user.map(ToString::to_string),
        Some(auth_u) => {
            if anonymous {
                payload_user.map(ToString::to_string)
            } else if consent || !concepts::rbac::has_role(&st.db, Some(auth_u), "admin") {
                // Redline R3 & anti-spoofing: bind non-admin or semantic-consenting uploads
                // directly to the authenticated account so one account cannot spoof 5 persons.
                Some(auth_u.clone())
            } else {
                Some(payload_user.unwrap_or(auth_u.as_str()).to_string())
            }
        }
    };

    if anonymous {
        let valid_anon = person_opt
            .as_deref()
            .is_some_and(|p| p.starts_with("匿名-"));
        if !valid_anon && user.is_none() {
            return json_resp(
                400,
                json!({ "error": "anonymous uploads must use an 匿名- pseudonym" }),
            );
        }
        if let Some(ref p) = person_opt {
            if !p.starts_with("匿名-") {
                return json_resp(
                    400,
                    json!({ "error": "anonymous uploads must use an 匿名- pseudonym" }),
                );
            }
        }
    }

    let project = data
        .get("project")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty());
    let aggregate = data.get("aggregate").and_then(|v| v.as_object());

    let mut sessions_vec: Vec<Map<String, Value>> = Vec::new();
    let strip_convo = anonymous || !consent;
    if let Some(arr) = data.get("sessions").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(obj) = item.as_object() {
                let mut cloned = obj.clone();
                if strip_convo && anonymous {
                    cloned.remove("conversation");
                    cloned.remove("transcript");
                }
                sessions_vec.push(cloned);
            } else {
                return json_resp(
                    400,
                    json!({ "error": "insert failed: session row must be an object" }),
                );
            }
        }
    } else if let Some(single) = data.get("session").and_then(|v| v.as_object()) {
        let mut cloned = single.clone();
        if strip_convo && anonymous {
            cloned.remove("conversation");
            cloned.remove("transcript");
        }
        sessions_vec.push(cloned);
    }

    let generated_at = data.get("generated_at").and_then(|v| {
        v.as_i64()
            .or_else(|| v.as_f64().map(|f| f as i64))
            .or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok()))
    });

    let uploaded_by = if anonymous {
        "anonymous"
    } else {
        user.as_deref().unwrap_or("anonymous")
    };
    let sessions_slice = if sessions_vec.is_empty() {
        None
    } else {
        Some(sessions_vec.as_slice())
    };

    match st.db.insert_records(
        uploaded_by,
        person_opt.as_deref(),
        project,
        aggregate,
        sessions_slice,
        generated_at,
        consent,
    ) {
        Ok(n) => {
            if consent && !sessions_vec.is_empty() {
                st.concepts_pipeline.schedule(st.db.clone());
            }
            json_resp(200, json!({ "inserted": n }))
        }
        Err(e) => json_resp(400, json!({ "error": format!("insert failed: {e}") })),
    }
}

async fn h_filters(State(st): State<Arc<ServerState>>, headers: HeaderMap) -> Response {
    if st.auth_user(&headers).is_none() {
        return unauthorized();
    }
    match st.db.distinct_values() {
        Ok(v) => json_resp(200, v),
        Err(e) => json_resp(500, json!({ "error": e.to_string() })),
    }
}

async fn h_list_tokens(State(st): State<Arc<ServerState>>, headers: HeaderMap) -> Response {
    let Some(user) = st.session_user(&headers) else {
        return unauthorized();
    };
    let tokens = st.db.list_auth_tokens(&user).unwrap_or_default();
    json_resp(200, json!({ "tokens": tokens }))
}

async fn h_create_token(
    State(st): State<Arc<ServerState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(user) = st.session_user(&headers) else {
        return unauthorized();
    };
    let data = parse_json_object(&body).unwrap_or_default();
    let label = data
        .get("label")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty());
    match st.db.create_auth_token(&user, label) {
        Ok(raw) => json_resp(200, json!({ "token": raw })),
        Err(e) => json_resp(500, json!({ "error": e.to_string() })),
    }
}

async fn h_delete_token(
    State(st): State<Arc<ServerState>>,
    headers: HeaderMap,
    RawQuery(raw_q): RawQuery,
) -> Response {
    let Some(user) = st.session_user(&headers) else {
        return unauthorized();
    };
    let qs = parse_query_map(raw_q.as_deref());
    let Some(tid) = qs_one(&qs, "id").and_then(|s| s.parse::<i64>().ok()) else {
        return json_resp(400, json!({ "error": "invalid id" }));
    };
    let ok = st.db.delete_auth_token(&user, tid).unwrap_or(false);
    json_resp(200, json!({ "ok": ok }))
}

async fn h_dimensions(State(st): State<Arc<ServerState>>, headers: HeaderMap) -> Response {
    if st.auth_user(&headers).is_none() {
        return unauthorized();
    }
    json_resp(200, analysis::dimensions_payload())
}

async fn h_compare(
    State(st): State<Arc<ServerState>>,
    headers: HeaderMap,
    RawQuery(raw_q): RawQuery,
) -> Response {
    if st.auth_user(&headers).is_none() {
        return unauthorized();
    }
    let qs = parse_query_map(raw_q.as_deref());
    let f = common_filters_from_qs(&qs);
    let dimension = qs_one(&qs, "dimension")
        .filter(|s| !s.is_empty())
        .unwrap_or("model");
    let metric = qs_one(&qs, "metric")
        .filter(|s| !s.is_empty())
        .unwrap_or(analysis::PRIMARY_METRIC);
    let rows = st.db.fetch_analysis_rows(&f).unwrap_or_default();
    match analysis::compare(&rows, dimension, metric) {
        Ok(res) => json_resp(200, res),
        Err(e) => json_resp(400, json!({ "error": e })),
    }
}

async fn h_insights(
    State(st): State<Arc<ServerState>>,
    headers: HeaderMap,
    RawQuery(raw_q): RawQuery,
) -> Response {
    if st.auth_user(&headers).is_none() {
        return unauthorized();
    }
    let qs = parse_query_map(raw_q.as_deref());
    let rows = st
        .db
        .fetch_analysis_rows(&common_filters_from_qs(&qs))
        .unwrap_or_default();
    json_resp(200, insights::generate(&rows))
}

async fn h_overview(
    State(st): State<Arc<ServerState>>,
    headers: HeaderMap,
    RawQuery(raw_q): RawQuery,
) -> Response {
    if st.auth_user(&headers).is_none() {
        return unauthorized();
    }
    let qs = parse_query_map(raw_q.as_deref());
    let f = common_filters_from_qs(&qs);
    let metric = qs_one(&qs, "metric")
        .filter(|s| !s.is_empty())
        .unwrap_or("tcer");
    match st.db.overview(&f, metric) {
        Ok(res) => json_resp(200, res),
        Err(e) => json_resp(400, json!({ "error": e })),
    }
}

async fn h_detail(
    State(st): State<Arc<ServerState>>,
    headers: HeaderMap,
    RawQuery(raw_q): RawQuery,
) -> Response {
    if st.auth_user(&headers).is_none() {
        return unauthorized();
    }
    let qs = parse_query_map(raw_q.as_deref());
    let f = common_filters_from_qs(&qs);
    let dimension = qs_one(&qs, "dimension")
        .filter(|s| !s.is_empty())
        .unwrap_or("project");
    match st.db.aggregate_by(dimension, &f) {
        Ok(res) => json_resp(200, res),
        Err(e) => json_resp(400, json!({ "error": e })),
    }
}

async fn h_exec(
    State(st): State<Arc<ServerState>>,
    headers: HeaderMap,
    RawQuery(raw_q): RawQuery,
) -> Response {
    if st.auth_user(&headers).is_none() {
        return unauthorized();
    }
    let qs = parse_query_map(raw_q.as_deref());
    match personas::executive(&st.db, &common_filters_from_qs(&qs)) {
        Ok(res) => json_resp(200, res),
        Err(e) => json_resp(500, json!({ "error": e.to_string() })),
    }
}

async fn h_engineering(
    State(st): State<Arc<ServerState>>,
    headers: HeaderMap,
    RawQuery(raw_q): RawQuery,
) -> Response {
    if st.auth_user(&headers).is_none() {
        return unauthorized();
    }
    let qs = parse_query_map(raw_q.as_deref());
    match personas::engineering(&st.db, &common_filters_from_qs(&qs)) {
        Ok(res) => json_resp(200, res),
        Err(e) => json_resp(500, json!({ "error": e.to_string() })),
    }
}

async fn h_diagnosis(
    State(st): State<Arc<ServerState>>,
    headers: HeaderMap,
    RawQuery(raw_q): RawQuery,
) -> Response {
    if st.auth_user(&headers).is_none() {
        return unauthorized();
    }
    let qs = parse_query_map(raw_q.as_deref());
    match diagnosis::diagnose(&st.db, &common_filters_from_qs(&qs)) {
        Ok(res) => json_resp(200, res),
        Err(e) => json_resp(500, json!({ "error": e.to_string() })),
    }
}

async fn h_projects(
    State(st): State<Arc<ServerState>>,
    headers: HeaderMap,
    RawQuery(raw_q): RawQuery,
) -> Response {
    if st.auth_user(&headers).is_none() {
        return unauthorized();
    }
    let qs = parse_query_map(raw_q.as_deref());
    match projectview::project_board(&st.db, &common_filters_from_qs(&qs)) {
        Ok(res) => json_resp(200, res),
        Err(e) => json_resp(500, json!({ "error": e.to_string() })),
    }
}

async fn h_get_aliases(
    State(st): State<Arc<ServerState>>,
    headers: HeaderMap,
    RawQuery(raw_q): RawQuery,
) -> Response {
    if st.auth_user(&headers).is_none() {
        return unauthorized();
    }
    let qs = parse_query_map(raw_q.as_deref());
    let kind = qs_one(&qs, "kind")
        .filter(|s| !s.is_empty())
        .unwrap_or("project");
    match st.db.get_aliases(kind) {
        Ok(aliases) => json_resp(200, json!({ "kind": kind, "aliases": aliases })),
        Err(e) => json_resp(400, json!({ "error": e })),
    }
}

async fn h_set_alias(
    State(st): State<Arc<ServerState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(user) = st.auth_user(&headers) else {
        return unauthorized();
    };
    if !concepts::rbac::has_role(&st.db, Some(&user), "admin") {
        return json_resp(403, json!({ "error": "需要「系统管理员」权限" }));
    }
    let Some(data) = parse_json_object(&body) else {
        return json_resp(400, json!({ "error": "kind and raw/raws required" }));
    };
    let Some(kind_val) = data.get("kind") else {
        return json_resp(400, json!({ "error": "kind and raw/raws required" }));
    };
    if !data.contains_key("raw") && !data.contains_key("raws") {
        return json_resp(400, json!({ "error": "kind and raw/raws required" }));
    }
    let kind = val_as_string(kind_val);
    let raws: Vec<String> = match data.get("raws") {
        Some(Value::Null) | None => vec![val_as_string(&data["raw"])],
        Some(Value::Array(arr)) => arr.iter().map(val_as_string).collect(),
        Some(_) => return json_resp(400, json!({ "error": "raws must be a list" })),
    };
    let canonical = data.get("canonical").and_then(|v| match v {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    });

    for raw in raws {
        if let Err(e) = st.db.set_alias(&kind, &raw, canonical.as_deref()) {
            return json_resp(400, json!({ "error": e }));
        }
    }
    json_resp(200, json!({ "ok": true }))
}

async fn h_sessions(
    State(st): State<Arc<ServerState>>,
    headers: HeaderMap,
    RawQuery(raw_q): RawQuery,
) -> Response {
    let Some(user) = st.auth_user(&headers) else {
        return unauthorized();
    };
    let qs = parse_query_map(raw_q.as_deref());
    let f = common_filters_from_qs(&qs);
    match st.db.sessions_list(&f, Some(&user), 1000) {
        Ok(res) => json_resp(200, res),
        Err(e) => json_resp(500, json!({ "error": e.to_string() })),
    }
}

async fn h_session(
    State(st): State<Arc<ServerState>>,
    headers: HeaderMap,
    RawQuery(raw_q): RawQuery,
) -> Response {
    let Some(user) = st.auth_user(&headers) else {
        return unauthorized();
    };
    let qs = parse_query_map(raw_q.as_deref());
    let Some(sid_raw) = qs_one(&qs, "id").filter(|s| !s.is_empty()) else {
        return json_resp(400, json!({ "error": "id required" }));
    };
    let Ok(sid) = sid_raw.parse::<i64>() else {
        return json_resp(400, json!({ "error": "invalid id" }));
    };
    match st.db.session_detail(sid, Some(&user)) {
        Ok(SessionDetailResult::NotFound) => json_resp(404, json!({ "error": "not found" })),
        Ok(SessionDetailResult::Forbidden) => {
            json_resp(403, json!({ "error": "无权查看该会话（私有）" }))
        }
        Ok(SessionDetailResult::Found(detail)) => json_resp(200, detail),
        Err(e) => json_resp(500, json!({ "error": e.to_string() })),
    }
}

async fn h_group_summary(
    State(st): State<Arc<ServerState>>,
    headers: HeaderMap,
    RawQuery(raw_q): RawQuery,
) -> Response {
    let Some(user) = st.auth_user(&headers) else {
        return unauthorized();
    };
    let qs = parse_query_map(raw_q.as_deref());
    let Some(project) = qs_one(&qs, "project").filter(|s| !s.is_empty()) else {
        return json_resp(400, json!({ "error": "project required" }));
    };
    let f = common_filters_from_qs(&qs);
    match st.db.project_group_summary(project, Some(&user), &f) {
        Ok(res) => json_resp(200, res),
        Err(e) => json_resp(500, json!({ "error": e.to_string() })),
    }
}

async fn h_set_visibility(
    State(st): State<Arc<ServerState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(user) = st.auth_user(&headers) else {
        return unauthorized();
    };
    let data = parse_json_object(&body).unwrap_or_default();
    let vis = data
        .get("visibility")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !matches!(vis, "private" | "public") {
        return json_resp(
            400,
            json!({ "error": "visibility must be private|public" }),
        );
    }

    let has_project = data.get("project").is_some_and(|v| !v.is_null());
    let has_id = data.get("id").is_some_and(|v| !v.is_null());

    if has_project && !has_id {
        let project = val_as_string(&data["project"]);
        let persons = data.get("persons").and_then(|v| v.as_array()).map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(ToString::to_string))
                .collect::<Vec<_>>()
        });
        let models = data.get("models").and_then(|v| v.as_array()).map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(ToString::to_string))
                .collect::<Vec<_>>()
        });
        let start_ts = data
            .get("start")
            .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())));
        let end_ts = data
            .get("end")
            .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())));
        let f = CommonFilters {
            persons: persons.filter(|v| !v.is_empty()),
            projects: None,
            models: models.filter(|v| !v.is_empty()),
            start_ts,
            end_ts,
        };
        return match st.db.set_project_visibility(&user, &project, vis, &f) {
            Ok(n) => json_resp(200, json!({ "ok": true, "updated": n })),
            Err(e) => json_resp(400, json!({ "error": e })),
        };
    }

    let Some(row_id) = data
        .get("id")
        .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
    else {
        return json_resp(400, json!({ "error": "invalid id" }));
    };

    match st.db.set_session_visibility(row_id, &user, vis) {
        Ok("not_found") => json_resp(404, json!({ "error": "not found" })),
        Ok("forbidden") => json_resp(403, json!({ "error": "只能设置自己上传的会话" })),
        Ok(_) => json_resp(200, json!({ "ok": true })),
        Err(e) => json_resp(400, json!({ "error": e })),
    }
}

async fn h_concepts_get(
    State(st): State<Arc<ServerState>>,
    headers: HeaderMap,
    AxumPath(sub): AxumPath<String>,
    RawQuery(raw_q): RawQuery,
) -> Response {
    let Some(user) = st.auth_user(&headers) else {
        return unauthorized();
    };
    let qs = parse_query_map(raw_q.as_deref());
    let sub_route = format!("/{}", sub.trim_start_matches('/'));
    match concepts::api::handle_get(&st.db, &st.concepts_pipeline, &sub_route, &qs, &user) {
        Ok(res) => json_resp(200, res),
        Err(err) => json_resp(err.status, json!({ "error": err.message })),
    }
}

async fn h_concepts_post(
    State(st): State<Arc<ServerState>>,
    headers: HeaderMap,
    AxumPath(sub): AxumPath<String>,
    body: Bytes,
) -> Response {
    let Some(user) = st.auth_user(&headers) else {
        return unauthorized();
    };
    let Some(data) = parse_json_object(&body) else {
        return json_resp(400, json!({ "error": "invalid or too-large body" }));
    };
    let sub_route = format!("/{}", sub.trim_start_matches('/'));
    match concepts::api::handle_post(&st.db, &st.concepts_pipeline, &sub_route, &data, &user) {
        Ok(res) => json_resp(200, res),
        Err(err) => json_resp(err.status, json!({ "error": err.message })),
    }
}

async fn h_fallback(
    State(st): State<Arc<ServerState>>,
    method: axum::http::Method,
    uri: Uri,
) -> Response {
    let path = uri.path();
    if path.starts_with("/api/") || path == "/api" || method != axum::http::Method::GET {
        return json_resp(404, json!({ "error": "not found" }));
    }
    serve_static_file(&st.cfg.frontend_dir, path)
}

mod embedded_frontend {
    include!(concat!(env!("OUT_DIR"), "/embedded_frontend.rs"));
}

fn serve_embedded_static(route: &str) -> Option<Response> {
    let rel = route.trim_start_matches('/');
    let rel = if rel.is_empty() { "index.html" } else { rel };
    if let Some(bytes) = embedded_frontend::get_embedded_asset(rel) {
        let mime = content_type_for(Path::new(rel));
        return Some((StatusCode::OK, [(header::CONTENT_TYPE, mime)], bytes).into_response());
    }
    if let Some(index_bytes) = embedded_frontend::get_embedded_asset("index.html") {
        return Some(
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                index_bytes,
            )
                .into_response(),
        );
    }
    None
}

fn serve_static_file(frontend_dir: &Path, route: &str) -> Response {
    let rel = route.trim_start_matches('/');
    let rel = if rel.is_empty() { "index.html" } else { rel };

    if !frontend_dir.as_os_str().is_empty() {
        if let Ok(base) = fs::canonicalize(frontend_dir) {
            let candidate = base.join(rel);
            let target_opt = match fs::canonicalize(&candidate) {
                Ok(p) if p.starts_with(&base) && p.is_file() => Some(p),
                _ => {
                    let fallback = base.join("index.html");
                    if fallback.is_file() {
                        Some(fallback)
                    } else {
                        None
                    }
                }
            };
            if let Some(target) = target_opt {
                if let Ok(bytes) = fs::read(&target) {
                    let mime = content_type_for(&target);
                    return (StatusCode::OK, [(header::CONTENT_TYPE, mime)], bytes).into_response();
                }
            }
        }
    }

    if let Some(resp) = serve_embedded_static(route) {
        return resp;
    }
    json_resp(404, json!({ "error": "not found" }))
}

fn content_type_for(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase()
        .as_str()
    {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}
