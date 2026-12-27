//! Stateless HMAC-SHA256 bearer tokens, random helpers, and IP login rate limiter.
//!
//! 100% wire-compatible with `server/backend/auth.py`:
//! `token = "{p}.{sig}"` where `p = base64url_nopad(json({"u": username, "exp": epoch_s, "p": purpose}))`
//! and `sig = base64url_nopad(hmac_sha256(secret, p.as_bytes()))`.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};

pub const LOGIN: &str = "login";
pub const OAUTH_STATE: &str = "oauth-state";
pub const DEFAULT_TTL_SECONDS: i64 = 12 * 3600;

const LOGIN_MAX_ATTEMPTS: usize = 10;
const LOGIN_WINDOW_SEC: u64 = 300;

pub fn now_epoch_s() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn random_bytes(len: usize) -> Vec<u8> {
    let rng = SystemRandom::new();
    let mut buf = vec![0u8; len];
    rng.fill(&mut buf).expect("OS CSPRNG available");
    buf
}

pub fn random_hex(byte_len: usize) -> String {
    let bytes = random_bytes(byte_len);
    let mut out = String::with_capacity(byte_len * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

pub fn random_urlsafe(byte_len: usize) -> String {
    URL_SAFE_NO_PAD.encode(random_bytes(byte_len))
}

fn sign_b64_payload(secret: &[u8], payload_b64: &str) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret);
    let tag = hmac::sign(&key, payload_b64.as_bytes());
    URL_SAFE_NO_PAD.encode(tag.as_ref())
}

pub fn issue_token(secret: &[u8], username: &str, ttl: i64, purpose: &str) -> String {
    let payload = json!({
        "u": username,
        "exp": now_epoch_s() + ttl,
        "p": purpose,
    });
    let payload_bytes = serde_json::to_vec(&payload).expect("serialize token payload");
    let p = URL_SAFE_NO_PAD.encode(&payload_bytes);
    let sig = sign_b64_payload(secret, &p);
    format!("{p}.{sig}")
}

pub fn verify_token(secret: &[u8], token: &str, purpose: &str) -> Option<String> {
    let (p, sig) = token.split_once('.')?;
    if sig.contains('=') {
        return None;
    }
    let sig_bytes = URL_SAFE_NO_PAD.decode(sig).ok()?;
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret);
    if hmac::verify(&key, p.as_bytes(), &sig_bytes).is_err() {
        return None;
    }
    let decoded = decode_b64url(p)?;
    let payload: Value = serde_json::from_slice(&decoded).ok()?;
    let exp = payload.get("exp").and_then(|v| v.as_i64()).unwrap_or(0);
    if exp < now_epoch_s() {
        return None;
    }
    let tok_purpose = payload
        .get("p")
        .and_then(|v| v.as_str())
        .unwrap_or(LOGIN);
    if tok_purpose != purpose {
        return None;
    }
    payload
        .get("u")
        .and_then(|v| v.as_str())
        .map(ToString::to_string)
}

fn decode_b64url(s: &str) -> Option<Vec<u8>> {
    if let Ok(b) = URL_SAFE_NO_PAD.decode(s) {
        return Some(b);
    }
    let trimmed = s.trim_end_matches('=');
    URL_SAFE_NO_PAD.decode(trimmed).ok()
}

pub fn bearer_from_header(header: Option<&str>) -> Option<String> {
    let h = header?.trim();
    let mut parts = h.splitn(2, char::is_whitespace);
    let scheme = parts.next()?;
    let rest = parts.next()?.trim();
    if scheme.eq_ignore_ascii_case("bearer") && !rest.is_empty() {
        Some(rest.to_string())
    } else {
        None
    }
}

pub struct LoginRateLimiter {
    max_attempts: usize,
    window_sec: u64,
    failures: Mutex<HashMap<String, Vec<Instant>>>,
}

impl Default for LoginRateLimiter {
    fn default() -> Self {
        Self::with_limits(LOGIN_MAX_ATTEMPTS, LOGIN_WINDOW_SEC)
    }
}

impl LoginRateLimiter {
    pub fn with_limits(max_attempts: usize, window_sec: u64) -> Self {
        Self {
            max_attempts,
            window_sec,
            failures: Mutex::new(HashMap::new()),
        }
    }

    pub fn check_rate(&self, ip: &str) -> bool {
        let now = Instant::now();
        let win = Duration::from_secs(self.window_sec);
        let mut map = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() > 1024 {
            map.retain(|_, ts_vec| {
                ts_vec.retain(|&t| now.duration_since(t) < win);
                !ts_vec.is_empty()
            });
        }
        let Some(entry) = map.get_mut(ip) else {
            return true;
        };
        entry.retain(|&t| now.duration_since(t) < win);
        let ok = entry.len() < self.max_attempts;
        if entry.is_empty() {
            map.remove(ip);
        }
        ok
    }

    pub fn record_failure(&self, ip: &str) {
        let now = Instant::now();
        let win = Duration::from_secs(self.window_sec);
        let mut map = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        let entry = map.entry(ip.to_string()).or_default();
        entry.retain(|&t| now.duration_since(t) < win);
        entry.push(now);
    }

    pub fn check_and_record(&self, ip: &str) -> bool {
        let now = Instant::now();
        let win = Duration::from_secs(self.window_sec);
        let mut map = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() > 1024 {
            map.retain(|_, ts_vec| {
                ts_vec.retain(|&t| now.duration_since(t) < win);
                !ts_vec.is_empty()
            });
        }
        let entry = map.entry(ip.to_string()).or_default();
        entry.retain(|&t| now.duration_since(t) < win);
        if entry.len() >= self.max_attempts {
            return false;
        }
        entry.push(now);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hmac_token_roundtrip_and_purpose_isolation() {
        let secret = b"unit-test-secret";
        let login_tok = issue_token(secret, "alice", 3600, LOGIN);
        assert_eq!(verify_token(secret, &login_tok, LOGIN), Some("alice".into()));
        assert_eq!(verify_token(secret, &login_tok, OAUTH_STATE), None);
        assert_eq!(verify_token(b"wrong", &login_tok, LOGIN), None);

        let state_tok = issue_token(secret, "feishu-oauth-state", 600, OAUTH_STATE);
        assert_eq!(verify_token(secret, &state_tok, LOGIN), None);
        assert_eq!(
            verify_token(secret, &state_tok, OAUTH_STATE),
            Some("feishu-oauth-state".into())
        );

        let expired = issue_token(secret, "alice", -5, LOGIN);
        assert_eq!(verify_token(secret, &expired, LOGIN), None);
    }
}
