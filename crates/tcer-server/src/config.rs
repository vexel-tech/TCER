//! Environment & `.env` configuration for `tcer-server`.

use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use crate::auth::random_hex;

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
    pub db_path: PathBuf,
    pub secret: Vec<u8>,
    pub frontend_dir: PathBuf,
    pub login_mode: String,
    pub feishu_app_id: Option<String>,
    pub feishu_app_secret: Option<String>,
    pub feishu_redirect_uri: Option<String>,
    pub admin_list: String,
}

impl ServerConfig {
    /// Load `.env` candidates (`server/.env` > repo `.env` > cwd `.env`), with real
    /// process environment variables always winning over `.env` entries.
    pub fn from_env() -> Self {
        let dotenv = load_dotenv_map();
        let get_var = |key: &str| -> Option<String> {
            if let Ok(v) = env::var(key) {
                if !v.is_empty() {
                    return Some(v);
                }
            }
            dotenv.get(key).cloned().filter(|v| !v.is_empty())
        };

        let host = get_var("TCER_SERVER_HOST").unwrap_or_else(|| "127.0.0.1".to_string());
        let port = get_var("TCER_SERVER_PORT")
            .and_then(|s| s.trim().parse::<u16>().ok())
            .unwrap_or(8890);

        let db_path = get_var("TCER_SERVER_DB")
            .map(PathBuf::from)
            .unwrap_or_else(default_db_path);

        let secret = match get_var("TCER_SERVER_SECRET") {
            Some(s) if !s.is_empty() => s.into_bytes(),
            _ => random_hex(32).into_bytes(),
        };

        let frontend_dir = get_var("TCER_SERVER_FRONTEND")
            .map(PathBuf::from)
            .unwrap_or_else(default_frontend_dir);

        let login_mode = normalize_login_mode(
            get_var("TCER_LOGIN_MODE")
                .as_deref()
                .unwrap_or("password"),
        );

        let feishu_app_id = get_var("TCER_FEISHU_APP_ID")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let feishu_app_secret = get_var("TCER_FEISHU_APP_SECRET")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let feishu_redirect_uri = get_var("TCER_FEISHU_REDIRECT_URI")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let admin_list = get_var("TCER_ADMIN").unwrap_or_default();

        Self {
            host,
            port,
            db_path,
            secret,
            frontend_dir,
            login_mode,
            feishu_app_id,
            feishu_app_secret,
            feishu_redirect_uri,
            admin_list,
        }
    }

    pub fn for_test(db_path: PathBuf) -> Self {
        Self {
            host: "127.0.0.1".to_string(),
            port: 0,
            db_path,
            secret: b"tcer-test-secret-key-0123456789abcdef".to_vec(),
            frontend_dir: PathBuf::new(),
            login_mode: "password".to_string(),
            feishu_app_id: None,
            feishu_app_secret: None,
            feishu_redirect_uri: None,
            admin_list: String::new(),
        }
    }
}

pub fn normalize_login_mode(raw: &str) -> String {
    let m = raw.trim().to_lowercase();
    match m.as_str() {
        "password" | "feishu" | "both" => m,
        _ => "password".to_string(),
    }
}

fn default_db_path() -> PathBuf {
    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let legacy = cwd.join("server/backend/tcer_server.db");
    if legacy.exists() {
        return legacy;
    }
    let server_dir = cwd.join("server");
    if server_dir.is_dir() {
        return server_dir.join("tcer_server.db");
    }
    cwd.join("tcer_server.db")
}

fn default_frontend_dir() -> PathBuf {
    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    for cand in [
        cwd.join("web/apps/server/dist"),
        cwd.join("server/frontend/dist"),
        cwd.join("server/frontend"),
        cwd.join("frontend"),
    ] {
        if cand.join("index.html").is_file() {
            return cand;
        }
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            for cand in [dir.join("frontend"), dir.join("../web/apps/server/dist")] {
                if cand.join("index.html").is_file() {
                    return cand;
                }
            }
        }
    }
    cwd.join("web/apps/server/dist")
}

fn load_dotenv_map() -> HashMap<String, String> {
    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut candidates = vec![cwd.join("server/.env"), cwd.join(".env")];
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(".env"));
            candidates.push(dir.join("server/.env"));
        }
    }

    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut map: HashMap<String, String> = HashMap::new();
    for path in candidates {
        let canon = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !path.is_file() || !seen.insert(canon) {
            continue;
        }
        if let Some(parsed) = parse_dotenv_file(&path) {
            for (k, v) in parsed {
                map.entry(k).or_insert(v);
            }
        }
    }
    map
}

fn parse_dotenv_file(path: &Path) -> Option<Vec<(String, String)>> {
    let raw = fs::read_to_string(path).ok()?;
    let text = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let mut out = Vec::new();
    for mut line in text.lines() {
        line = line.trim();
        if line.is_empty() || line.starts_with('#') || !line.contains('=') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("export ") {
            line = rest.trim_start();
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        if key.is_empty() {
            continue;
        }
        let mut val = v.trim();
        if val.len() >= 2
            && ((val.starts_with('"') && val.ends_with('"'))
                || (val.starts_with('\'') && val.ends_with('\'')))
        {
            val = &val[1..val.len() - 1];
        }
        out.push((key.to_string(), val.to_string()));
    }
    Some(out)
}
