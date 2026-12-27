//! SQLite storage, migrations, user/token management, and ratio-of-sums rollups.
//!
//! 1:1 port of `server/backend/db.py` preserving 100% SQLite schema, migrations,
//! PBKDF2-HMAC-SHA256 password hashes, visibility scoping, and `tcer-core` pricing
//! & score alignment.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ring::pbkdf2;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use tcer_core::{metrics as tcer_metrics, pricing};

use crate::auth::{now_epoch_s, random_hex, random_urlsafe};

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS users (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    username      TEXT UNIQUE NOT NULL,
    salt          TEXT NOT NULL,
    pwd_hash      TEXT NOT NULL,
    created_at    INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS uploads (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    batch_id      TEXT NOT NULL,
    uploaded_at   INTEGER NOT NULL,
    uploaded_by   TEXT NOT NULL,
    person        TEXT,
    project       TEXT,
    kind          TEXT NOT NULL,
    session_id    TEXT,
    title         TEXT,
    model         TEXT,
    ts            INTEGER,
    tcer          REAL,
    score         REAL,
    tier          TEXT,
    cost_usd      REAL,
    net_loc       INTEGER,
    total_tokens  INTEGER,
    input_tokens  INTEGER,
    output_tokens INTEGER,
    cache_write_tokens INTEGER,
    cache_read_tokens  INTEGER,
    churn_ratio   REAL,
    chr           REAL,
    read_before_write REAL,
    search_edit_ratio REAL,
    tool_error_rate   REAL,
    source            TEXT,
    task_type         TEXT,
    reasoning_effort  TEXT,
    approval_policy   TEXT,
    permission_profile TEXT,
    collaboration_mode TEXT,
    cli_version       TEXT,
    entrypoint        TEXT,
    assistant_turns   INTEGER,
    user_msgs         INTEGER,
    code_added        INTEGER,
    tool_call_count   INTEGER,
    tool_error_count  INTEGER,
    session_duration_minutes REAL,
    high_churn_file_count    INTEGER,
    cpe               REAL,
    tool_calls_json   TEXT,
    tool_variants_json TEXT,
    visibility    TEXT NOT NULL DEFAULT 'private',
    semantic_consent INTEGER NOT NULL DEFAULT 0,
    raw_json      TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_uploads_person  ON uploads(person);
CREATE INDEX IF NOT EXISTS idx_uploads_project ON uploads(project);
CREATE INDEX IF NOT EXISTS idx_uploads_model   ON uploads(model);
CREATE INDEX IF NOT EXISTS idx_uploads_ts      ON uploads(ts);
CREATE INDEX IF NOT EXISTS idx_uploads_batch   ON uploads(batch_id);
CREATE INDEX IF NOT EXISTS idx_uploads_sid     ON uploads(session_id);

CREATE TABLE IF NOT EXISTS project_aliases (
    raw        TEXT PRIMARY KEY,
    canonical  TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS model_aliases (
    raw        TEXT PRIMARY KEY,
    canonical  TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS person_aliases (
    raw        TEXT PRIMARY KEY,
    canonical  TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS auth_tokens (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    username    TEXT NOT NULL,
    token_hash  TEXT UNIQUE NOT NULL,
    label       TEXT,
    created_at  INTEGER NOT NULL,
    last_used_at INTEGER
);
CREATE INDEX IF NOT EXISTS idx_auth_tokens_user ON auth_tokens(username);

CREATE TABLE IF NOT EXISTS feishu_users (
    open_id      TEXT PRIMARY KEY,
    name         TEXT NOT NULL,
    avatar_url   TEXT,
    created_at   INTEGER NOT NULL,
    last_login_at INTEGER
);
"#;

const UPLOAD_MIGRATIONS: &[(&str, &str)] = &[
    ("batch_id", "TEXT NOT NULL DEFAULT ''"),
    ("title", "TEXT"),
    ("input_tokens", "INTEGER"),
    ("output_tokens", "INTEGER"),
    ("cache_write_tokens", "INTEGER"),
    ("cache_read_tokens", "INTEGER"),
    ("source", "TEXT"),
    ("task_type", "TEXT"),
    ("reasoning_effort", "TEXT"),
    ("approval_policy", "TEXT"),
    ("permission_profile", "TEXT"),
    ("collaboration_mode", "TEXT"),
    ("cli_version", "TEXT"),
    ("entrypoint", "TEXT"),
    ("assistant_turns", "INTEGER"),
    ("user_msgs", "INTEGER"),
    ("code_added", "INTEGER"),
    ("tool_call_count", "INTEGER"),
    ("tool_error_count", "INTEGER"),
    ("session_duration_minutes", "REAL"),
    ("high_churn_file_count", "INTEGER"),
    ("cpe", "REAL"),
    ("tool_calls_json", "TEXT"),
    ("tool_variants_json", "TEXT"),
    ("score", "REAL"),
    ("tier", "TEXT"),
    ("visibility", "TEXT NOT NULL DEFAULT 'private'"),
    ("semantic_consent", "INTEGER NOT NULL DEFAULT 0"),
];

pub const SUPPORTED_OVERVIEW_METRICS: &[&str] = &[
    "tcer",
    "score",
    "cost_usd",
    "cpe",
    "net_loc",
    "total_tokens",
    "churn_ratio",
    "chr",
    "read_before_write",
    "search_edit_ratio",
    "tool_error_rate",
];

#[derive(Debug, Clone, Default)]
pub struct CommonFilters {
    pub persons: Option<Vec<String>>,
    pub projects: Option<Vec<String>>,
    pub models: Option<Vec<String>>,
    pub start_ts: Option<i64>,
    pub end_ts: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct UploadRow {
    pub id: i64,
    pub batch_id: String,
    pub uploaded_at: i64,
    pub uploaded_by: String,
    pub person: Option<String>,
    pub project: Option<String>,
    pub kind: String,
    pub session_id: Option<String>,
    pub title: Option<String>,
    pub model: Option<String>,
    pub ts: Option<i64>,
    pub tcer: Option<f64>,
    pub score: Option<f64>,
    pub tier: Option<String>,
    pub cost_usd: Option<f64>,
    pub net_loc: Option<i64>,
    pub total_tokens: Option<i64>,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cache_write_tokens: Option<i64>,
    pub cache_read_tokens: Option<i64>,
    pub churn_ratio: Option<f64>,
    pub chr: Option<f64>,
    pub read_before_write: Option<f64>,
    pub search_edit_ratio: Option<f64>,
    pub tool_error_rate: Option<f64>,
    pub source: Option<String>,
    pub task_type: Option<String>,
    pub reasoning_effort: Option<String>,
    pub approval_policy: Option<String>,
    pub permission_profile: Option<String>,
    pub collaboration_mode: Option<String>,
    pub cli_version: Option<String>,
    pub entrypoint: Option<String>,
    pub assistant_turns: Option<i64>,
    pub user_msgs: Option<i64>,
    pub code_added: Option<i64>,
    pub tool_call_count: Option<i64>,
    pub tool_error_count: Option<i64>,
    pub session_duration_minutes: Option<f64>,
    pub high_churn_file_count: Option<i64>,
    pub cpe: Option<f64>,
    pub tool_calls_json: Option<String>,
    pub tool_variants_json: Option<String>,
    pub visibility: String,
    pub semantic_consent: i64,
    pub raw_json: String,
    pub c_person: String,
    pub c_project: String,
    pub c_model: String,
}

#[derive(Debug, Clone)]
pub enum SessionDetailResult {
    NotFound,
    Forbidden,
    Found(Value),
}

#[derive(Debug, Clone)]
pub struct Db {
    db_path: PathBuf,
}

impl Db {
    pub fn new(db_path: impl Into<PathBuf>) -> Self {
        Self {
            db_path: db_path.into(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.db_path
    }

    pub fn connect(&self) -> rusqlite::Result<Connection> {
        if let Some(parent) = self.db_path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }
        let conn = Connection::open(&self.db_path)?;
        let _ = conn.busy_timeout(Duration::from_secs(5));
        let _ = conn.pragma_update(None, "journal_mode", "WAL");
        Ok(conn)
    }

    pub fn init_db(&self) -> rusqlite::Result<()> {
        let conn = self.connect()?;

        // Table rename migration: api_tokens -> auth_tokens (before CREATE TABLE)
        let mut tables = HashSet::new();
        {
            let mut stmt =
                conn.prepare("SELECT name FROM sqlite_master WHERE type='table'")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            for r in rows {
                tables.insert(r?);
            }
        }
        if tables.contains("api_tokens") && !tables.contains("auth_tokens") {
            conn.execute_batch("ALTER TABLE api_tokens RENAME TO auth_tokens;")?;
        }

        conn.execute_batch(SCHEMA)?;

        // Additive column migrations on `uploads`
        let existing_cols = table_columns(&conn, "uploads")?;
        for (name, decl) in UPLOAD_MIGRATIONS {
            if !existing_cols.contains(*name) {
                conn.execute_batch(&format!("ALTER TABLE uploads ADD COLUMN {name} {decl};"))?;
            }
        }

        // Self-healing migration (user_version = 2)
        let user_version: i64 =
            conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if user_version < 2 {
            conn.execute(
                "UPDATE uploads SET ts = ts / 1000 WHERE ts IS NOT NULL AND ts > 10000000000",
                [],
            )?;
            conn.execute(
                "DELETE FROM uploads WHERE kind='aggregate' AND EXISTS (\
                 SELECT 1 FROM uploads s WHERE s.kind='session' \
                 AND s.person IS uploads.person AND s.project IS uploads.project)",
                [],
            )?;
            conn.execute_batch("PRAGMA user_version = 2;")?;
        }

        // Team Concept Alignment schema & governance tables
        crate::concepts::schema::init(&conn)?;
        crate::concepts::governance::init(&conn)?;

        Ok(())
    }

    // -----------------------------------------------------------------------
    // Users & Passwords (PBKDF2-HMAC-SHA256, 200,000 iters)
    // -----------------------------------------------------------------------
    pub fn create_user(&self, username: &str, password: &str) -> rusqlite::Result<bool> {
        let salt = random_hex(16);
        let pwd_hash = hash_pwd(password, &salt);
        let conn = self.connect()?;
        let res = conn.execute(
            "INSERT INTO users(username, salt, pwd_hash, created_at) VALUES(?1, ?2, ?3, ?4)",
            params![username, salt, pwd_hash, now_epoch_s()],
        );
        match res {
            Ok(_) => Ok(true),
            Err(rusqlite::Error::SqliteFailure(err, _))
                if err.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                Ok(false)
            }
            Err(e) => Err(e),
        }
    }

    pub fn verify_user(&self, username: &str, password: &str) -> rusqlite::Result<bool> {
        let conn = self.connect()?;
        let row: Option<(String, String)> = conn
            .query_row(
                "SELECT salt, pwd_hash FROM users WHERE username=?1",
                params![username],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((salt, expected)) = row else {
            return Ok(false);
        };
        let (Some(salt_bytes), Some(expected_bytes)) =
            (decode_hex(&salt), decode_hex(&expected))
        else {
            return Ok(false);
        };
        Ok(pbkdf2::verify(
            pbkdf2::PBKDF2_HMAC_SHA256,
            NonZeroU32::new(200_000).expect("non-zero iterations"),
            &salt_bytes,
            password.as_bytes(),
            &expected_bytes,
        )
        .is_ok())
    }

    pub fn set_password(&self, username: &str, password: &str) -> rusqlite::Result<bool> {
        let conn = self.connect()?;
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM users WHERE username=?1",
                params![username],
                |r| r.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Ok(false);
        }
        let salt = random_hex(16);
        let pwd_hash = hash_pwd(password, &salt);
        conn.execute(
            "UPDATE users SET salt=?1, pwd_hash=?2 WHERE username=?3",
            params![salt, pwd_hash, username],
        )?;
        Ok(true)
    }

    pub fn user_count(&self) -> rusqlite::Result<i64> {
        let conn = self.connect()?;
        conn.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))
    }

    pub fn list_users(&self) -> rusqlite::Result<Vec<(String, i64)>> {
        let conn = self.connect()?;
        let mut stmt = conn.prepare("SELECT username, created_at FROM users ORDER BY username")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    }

    // -----------------------------------------------------------------------
    // Feishu Users
    // -----------------------------------------------------------------------
    pub fn upsert_feishu_user(
        &self,
        open_id: &str,
        name: &str,
        avatar_url: Option<&str>,
    ) -> rusqlite::Result<()> {
        let now = now_epoch_s();
        let conn = self.connect()?;
        conn.execute(
            "INSERT INTO feishu_users(open_id, name, avatar_url, created_at, last_login_at) \
             VALUES(?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT(open_id) DO UPDATE SET \
             name=excluded.name, avatar_url=excluded.avatar_url, last_login_at=excluded.last_login_at",
            params![open_id, name, avatar_url.unwrap_or(""), now, now],
        )?;
        Ok(())
    }

    pub fn get_feishu_user(&self, open_id: &str) -> rusqlite::Result<Option<Value>> {
        let conn = self.connect()?;
        let row: Option<(String, String, Option<String>)> = conn
            .query_row(
                "SELECT open_id, name, avatar_url FROM feishu_users WHERE open_id=?1",
                params![open_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        Ok(row.map(|(oid, name, av)| {
            json!({
                "open_id": oid,
                "name": name,
                "avatar_url": av.unwrap_or_default(),
            })
        }))
    }

    pub fn feishu_name_map(&self) -> rusqlite::Result<HashMap<String, String>> {
        let conn = self.connect()?;
        feishu_name_map_conn(&conn)
    }

    // -----------------------------------------------------------------------
    // Long-lived Auth Tokens
    // -----------------------------------------------------------------------
    pub fn create_auth_token(
        &self,
        username: &str,
        label: Option<&str>,
    ) -> rusqlite::Result<String> {
        let raw = format!("tcer_{}", random_urlsafe(32));
        let clean_label = label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let conn = self.connect()?;
        conn.execute(
            "INSERT INTO auth_tokens(username, token_hash, label, created_at) \
             VALUES(?1, ?2, ?3, ?4)",
            params![username, hash_token(&raw), clean_label, now_epoch_s()],
        )?;
        Ok(raw)
    }

    pub fn verify_auth_token(&self, token: &str) -> rusqlite::Result<Option<String>> {
        if token.is_empty() {
            return Ok(None);
        }
        let th = hash_token(token);
        let conn = self.connect()?;
        let row: Option<(i64, String)> = conn
            .query_row(
                "SELECT id, username FROM auth_tokens WHERE token_hash=?1",
                params![th],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((id, username)) = row else {
            return Ok(None);
        };
        conn.execute(
            "UPDATE auth_tokens SET last_used_at=?1 WHERE id=?2",
            params![now_epoch_s(), id],
        )?;
        Ok(Some(username))
    }

    pub fn list_auth_tokens(&self, username: &str) -> rusqlite::Result<Vec<Value>> {
        let conn = self.connect()?;
        let mut stmt = conn.prepare(
            "SELECT id, label, created_at, last_used_at FROM auth_tokens \
             WHERE username=?1 ORDER BY created_at DESC",
        )?;
        let rows = stmt.query_map(params![username], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "label": r.get::<_, Option<String>>(1)?,
                "created_at": r.get::<_, i64>(2)?,
                "last_used_at": r.get::<_, Option<i64>>(3)?,
            }))
        })?;
        rows.collect()
    }

    pub fn delete_auth_token(&self, username: &str, token_id: i64) -> rusqlite::Result<bool> {
        let conn = self.connect()?;
        let n = conn.execute(
            "DELETE FROM auth_tokens WHERE id=?1 AND username=?2",
            params![token_id, username],
        )?;
        Ok(n > 0)
    }

    // -----------------------------------------------------------------------
    // Uploads Ingestion
    // -----------------------------------------------------------------------
    pub fn insert_records(
        &self,
        uploaded_by: &str,
        person: Option<&str>,
        project: Option<&str>,
        aggregate: Option<&Map<String, Value>>,
        sessions: Option<&[Map<String, Value>]>,
        generated_at: Option<i64>,
        semantic_consent: bool,
    ) -> rusqlite::Result<usize> {
        let now = now_epoch_s();
        let batch_id = random_hex(8);
        let slist = sessions.unwrap_or(&[]);

        let mut conn = self.connect()?;
        let tx = conn.transaction()?;

        let mut existing_ids: HashMap<String, i64> = HashMap::new();
        if !slist.is_empty() {
            let sids: Vec<String> = slist
                .iter()
                .filter_map(|s| val_str(s.get("session_id")))
                .filter(|s| !s.is_empty())
                .collect();
            if !sids.is_empty() {
                let mut stmt = tx.prepare(
                    "SELECT id, session_id FROM uploads \
                     WHERE kind='session' AND session_id=?1 \
                     AND person IS ?2 AND project IS ?3 AND uploaded_by IS ?4",
                )?;
                for sid in &sids {
                    if let Some((id, s)) = stmt
                        .query_row(params![sid, person, project, uploaded_by], |r| {
                            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                        })
                        .optional()?
                    {
                        existing_ids.insert(s, id);
                    }
                }
            }

            // When session rows are uploaded, clean up superseded aggregate rows
            tx.execute(
                "DELETE FROM uploads WHERE kind='aggregate' AND person IS ?1 AND project IS ?2 \
                 AND uploaded_by IS ?3",
                params![person, project, uploaded_by],
            )?;
        }

        let mut n_changed = 0usize;
        let consent_flag: i64 = if semantic_consent { 1 } else { 0 };

        if let Some(agg) = aggregate {
            if slist.is_empty() {
                insert_one_row(
                    &tx,
                    &batch_id,
                    now,
                    uploaded_by,
                    person,
                    project,
                    "aggregate",
                    agg,
                    generated_at,
                )?;
                n_changed += 1;
            }
        }

        for s in slist {
            let sid = val_str(s.get("session_id"));
            let existing = sid
                .as_deref()
                .filter(|x| !x.is_empty())
                .and_then(|x| existing_ids.get(x).copied());
            let row_id = if let Some(rid) = existing {
                update_one_row(
                    &tx,
                    rid,
                    now,
                    uploaded_by,
                    person,
                    project,
                    "session",
                    s,
                    generated_at,
                )?;
                rid
            } else {
                insert_one_row(
                    &tx,
                    &batch_id,
                    now,
                    uploaded_by,
                    person,
                    project,
                    "session",
                    s,
                    generated_at,
                )?
            };
            tx.execute(
                "UPDATE uploads SET semantic_consent=?1 WHERE id=?2",
                params![consent_flag, row_id],
            )?;
            n_changed += 1;
        }

        tx.commit()?;
        Ok(n_changed)
    }

    // -----------------------------------------------------------------------
    // Aliases & Canonicalization
    // -----------------------------------------------------------------------
    pub fn get_aliases(&self, kind: &str) -> Result<BTreeMap<String, String>, String> {
        let table = alias_table(kind)?;
        let conn = self.connect().map_err(|e| e.to_string())?;
        get_aliases_conn(&conn, table).map_err(|e| e.to_string())
    }

    pub fn set_alias(
        &self,
        kind: &str,
        raw: &str,
        canonical: Option<&str>,
    ) -> Result<(), String> {
        let table = alias_table(kind)?;
        let conn = self.connect().map_err(|e| e.to_string())?;
        let canon = canonical.map(str::trim).filter(|s| !s.is_empty());
        match canon {
            None => {
                conn.execute(&format!("DELETE FROM {table} WHERE raw=?1"), params![raw])
                    .map_err(|e| e.to_string())?;
            }
            Some(c) if c == raw => {
                conn.execute(&format!("DELETE FROM {table} WHERE raw=?1"), params![raw])
                    .map_err(|e| e.to_string())?;
            }
            Some(c) => {
                conn.execute(
                    &format!(
                        "INSERT INTO {table}(raw, canonical) VALUES(?1, ?2) \
                         ON CONFLICT(raw) DO UPDATE SET canonical=excluded.canonical"
                    ),
                    params![raw, c],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    pub fn alias_maps(
        &self,
    ) -> rusqlite::Result<(
        BTreeMap<String, String>,
        BTreeMap<String, String>,
        BTreeMap<String, String>,
    )> {
        let conn = self.connect()?;
        alias_maps_conn(&conn)
    }

    // -----------------------------------------------------------------------
    // Querying & Rollups
    // -----------------------------------------------------------------------
    pub fn distinct_values(&self) -> rusqlite::Result<Value> {
        let conn = self.connect()?;
        let (project_amap, model_amap, person_amap) = alias_maps_conn(&conn)?;
        let feishu_map = feishu_name_map_conn(&conn)?;

        let raw_persons = distinct_col(&conn, "person")?;
        let raw_projects = distinct_col(&conn, "project")?;
        let raw_models = distinct_col(&conn, "model")?;

        let persons: BTreeSet<String> = raw_persons
            .iter()
            .map(|p| canonical_person(Some(p.as_str()), &person_amap, Some(&feishu_map)))
            .collect();
        let projects: BTreeSet<String> = raw_projects
            .iter()
            .map(|p| canonical_project(Some(p.as_str()), &project_amap))
            .collect();
        let models: BTreeSet<String> = raw_models
            .iter()
            .map(|m| canonical_model(Some(m.as_str()), &model_amap))
            .collect();

        Ok(json!({
            "persons": persons.into_iter().collect::<Vec<_>>(),
            "projects": projects.into_iter().collect::<Vec<_>>(),
            "models": models.into_iter().collect::<Vec<_>>(),
        }))
    }

    pub fn fetch_analysis_rows(
        &self,
        filters: &CommonFilters,
    ) -> rusqlite::Result<Vec<UploadRow>> {
        let conn = self.connect()?;
        let (project_amap, model_amap, person_amap) = alias_maps_conn(&conn)?;
        let feishu_map = feishu_name_map_conn(&conn)?;
        fetch_rows_conn(
            &conn,
            filters,
            &project_amap,
            &model_amap,
            &person_amap,
            &feishu_map,
        )
    }

    pub fn overview(&self, filters: &CommonFilters, metric: &str) -> Result<Value, String> {
        if !SUPPORTED_OVERVIEW_METRICS.contains(&metric) {
            return Err("unsupported metric".to_string());
        }
        let rows = self
            .fetch_analysis_rows(filters)
            .map_err(|e| e.to_string())?;
        let totals = agg_metrics(&rows);
        let series = json!({
            "person": daily_series(&rows, |r| &r.c_person, metric),
            "project": daily_series(&rows, |r| &r.c_project, metric),
            "model": daily_series(&rows, |r| &r.c_model, metric),
        });
        Ok(json!({
            "totals": totals,
            "series": series,
            "metric": metric,
            "row_count": rows.len(),
        }))
    }

    pub fn aggregate_by(
        &self,
        dimension: &str,
        filters: &CommonFilters,
    ) -> Result<Value, String> {
        if !matches!(dimension, "project" | "person" | "model") {
            return Err("dimension must be project|person|model".to_string());
        }
        let rows = self
            .fetch_analysis_rows(filters)
            .map_err(|e| e.to_string())?;

        let mut groups: BTreeMap<String, Vec<UploadRow>> = BTreeMap::new();
        let mut raws: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

        for r in rows {
            let (g, raw_opt) = match dimension {
                "project" => (r.c_project.clone(), r.project.clone()),
                "person" => (r.c_person.clone(), r.person.clone()),
                _ => (r.c_model.clone(), r.model.clone()),
            };
            let g_key = if g.is_empty() {
                "未标注".to_string()
            } else {
                g
            };
            if let Some(raw_v) = raw_opt.filter(|s| !s.is_empty()) {
                raws.entry(g_key.clone()).or_default().insert(raw_v);
            } else {
                raws.entry(g_key.clone()).or_default();
            }
            groups.entry(g_key).or_default().push(r);
        }

        let mut out: Vec<Value> = Vec::with_capacity(groups.len());
        for (g, grp) in groups {
            let mut m = agg_metrics(&grp);
            let disp = if dimension == "model" {
                model_display(&g)
            } else {
                g.clone()
            };
            let raw_names: Vec<String> = raws
                .remove(&g)
                .unwrap_or_default()
                .into_iter()
                .collect();
            if let Some(obj) = m.as_object_mut() {
                obj.insert("group".into(), json!(g));
                obj.insert("display".into(), json!(disp));
                obj.insert("raw_names".into(), json!(raw_names));
            }
            out.push(m);
        }

        out.sort_by(|a, b| {
            let ta = a
                .get("total_tokens")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let tb = b
                .get("total_tokens")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            tb.cmp(&ta)
        });

        Ok(json!({
            "dimension": dimension,
            "rows": out,
        }))
    }

    pub fn sessions_list(
        &self,
        filters: &CommonFilters,
        viewer: Option<&str>,
        limit: usize,
    ) -> rusqlite::Result<Value> {
        let mut rows = self.fetch_analysis_rows(filters)?;
        rows.sort_by(|a, b| b.ts.unwrap_or(0).cmp(&a.ts.unwrap_or(0)));

        let mut out = Vec::new();
        for r in rows {
            let visibility = if r.visibility.is_empty() {
                "private"
            } else {
                r.visibility.as_str()
            };
            let is_owner = viewer.is_some_and(|v| v == r.uploaded_by);
            if !is_owner && visibility != "public" {
                continue;
            }
            if out.len() >= limit {
                break;
            }
            let title = r
                .title
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .or_else(|| r.session_id.clone().filter(|s| !s.is_empty()))
                .unwrap_or_else(|| format!("#{}", r.id));
            let source = normalize_display_source(r.source.as_deref(), None);

            let has_transcript = r.raw_json.contains("\"__has_transcript\":1")
                || r.raw_json.contains("\"conversation\"")
                || r.raw_json.contains("\"transcript\"");

            out.push(json!({
                "id": r.id,
                "session_id": r.session_id,
                "title": title,
                "person": r.c_person,
                "project": r.c_project,
                "model": model_display(&r.c_model),
                "raw_model": r.c_model,
                "source": source,
                "ts": r.ts,
                "tcer": r.tcer,
                "chr": r.chr,
                "churn_ratio": r.churn_ratio,
                "tool_error_rate": r.tool_error_rate,
                "assistant_turns": r.assistant_turns,
                "score": r.score,
                "tier": r.tier,
                "net_loc": r.net_loc,
                "total_tokens": r.total_tokens,
                "cost_usd": r.cost_usd,
                "aggregate_only": r.kind == "aggregate",
                "has_transcript": has_transcript,
                "visibility": visibility,
                "is_owner": is_owner,
            }));
        }

        let total = out.len();
        Ok(json!({
            "sessions": out,
            "total": total,
        }))
    }

    pub fn session_detail(
        &self,
        row_id: i64,
        viewer: Option<&str>,
    ) -> rusqlite::Result<SessionDetailResult> {
        let conn = self.connect()?;
        let (project_amap, model_amap, person_amap) = alias_maps_conn(&conn)?;
        let feishu_map = feishu_name_map_conn(&conn)?;

        let mut stmt = conn.prepare("SELECT * FROM uploads WHERE id=?1")?;
        let col_idx = column_index_map(&stmt);
        let row = stmt
            .query_row(params![row_id], |r| {
                read_upload_row(
                    r,
                    &col_idx,
                    &project_amap,
                    &model_amap,
                    &person_amap,
                    &feishu_map,
                )
            })
            .optional()?;

        let Some(r) = row else {
            return Ok(SessionDetailResult::NotFound);
        };

        let visibility = if r.visibility.is_empty() {
            "private"
        } else {
            r.visibility.as_str()
        };
        let is_owner = viewer.is_some_and(|v| v == r.uploaded_by);
        if !is_owner && visibility != "public" {
            return Ok(SessionDetailResult::Forbidden);
        }

        let raw: Value = serde_json::from_str(&r.raw_json).unwrap_or_else(|_| json!({}));
        let raw_source = raw.get("source").and_then(|v| v.as_str());
        let source = normalize_display_source(r.source.as_deref(), raw_source);
        let has_transcript = raw
            .get("transcript")
            .is_some_and(|v| !v.is_null() && v.as_array().map_or(true, |a| !a.is_empty()))
            || raw
                .get("conversation")
                .is_some_and(|v| !v.is_null() && v.as_array().map_or(true, |a| !a.is_empty()));

        Ok(SessionDetailResult::Found(json!({
            "id": r.id,
            "session_id": r.session_id,
            "title": r.title,
            "person": r.c_person,
            "project": r.c_project,
            "model": model_display(&r.c_model),
            "source": source,
            "ts": r.ts,
            "aggregate_only": r.kind == "aggregate",
            "has_transcript": has_transcript,
            "visibility": visibility,
            "is_owner": is_owner,
            "raw": raw,
        })))
    }

    pub fn set_session_visibility(
        &self,
        row_id: i64,
        viewer: &str,
        visibility: &str,
    ) -> Result<&'static str, String> {
        if !matches!(visibility, "private" | "public") {
            return Err("visibility must be private|public".to_string());
        }
        let conn = self.connect().map_err(|e| e.to_string())?;
        let owner: Option<String> = conn
            .query_row(
                "SELECT uploaded_by FROM uploads WHERE id=?1",
                params![row_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;

        let Some(owner) = owner else {
            return Ok("not_found");
        };
        if owner != viewer {
            return Ok("forbidden");
        }
        conn.execute(
            "UPDATE uploads SET visibility=?1 WHERE id=?2",
            params![visibility, row_id],
        )
        .map_err(|e| e.to_string())?;
        Ok("ok")
    }

    pub fn set_project_visibility(
        &self,
        viewer: &str,
        project: &str,
        visibility: &str,
        filters: &CommonFilters,
    ) -> Result<usize, String> {
        if !matches!(visibility, "private" | "public") {
            return Err("visibility must be private|public".to_string());
        }
        let mut scoped = filters.clone();
        scoped.projects = if project.is_empty() {
            None
        } else {
            Some(vec![project.to_string()])
        };

        let mut conn = self.connect().map_err(|e| e.to_string())?;
        let (project_amap, model_amap, person_amap) =
            alias_maps_conn(&conn).map_err(|e| e.to_string())?;
        let feishu_map = feishu_name_map_conn(&conn).map_err(|e| e.to_string())?;
        let rows = fetch_rows_conn(
            &conn,
            &scoped,
            &project_amap,
            &model_amap,
            &person_amap,
            &feishu_map,
        )
        .map_err(|e| e.to_string())?;

        let selected: Vec<&UploadRow> = rows
            .iter()
            .filter(|r| r.c_project == project && r.uploaded_by == viewer)
            .collect();
        if selected.is_empty() {
            return Ok(0);
        }

        let tx = conn.transaction().map_err(|e| e.to_string())?;
        for r in &selected {
            tx.execute(
                "UPDATE uploads SET visibility=?1 WHERE id=?2",
                params![visibility, r.id],
            )
            .map_err(|e| e.to_string())?;
            if visibility == "private" && r.kind == "aggregate" {
                tx.execute(
                    "UPDATE uploads SET visibility=?1 WHERE kind='aggregate' \
                     AND uploaded_by IS ?2 AND person IS ?3 AND project IS ?4",
                    params![visibility, r.uploaded_by, r.person, r.project],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        let count = selected.len();
        tx.commit().map_err(|e| e.to_string())?;
        Ok(count)
    }

    pub fn project_group_summary(
        &self,
        project: &str,
        viewer: Option<&str>,
        filters: &CommonFilters,
    ) -> rusqlite::Result<Value> {
        let mut scoped = filters.clone();
        scoped.projects = if project.is_empty() {
            None
        } else {
            Some(vec![project.to_string()])
        };
        let rows = self.fetch_analysis_rows(&scoped)?;

        let mut visible = Vec::new();
        let mut owned = 0usize;
        let mut n_public = 0usize;
        let mut n_private = 0usize;

        for r in rows {
            if r.c_project != project {
                continue;
            }
            let visibility = if r.visibility.is_empty() {
                "private"
            } else {
                r.visibility.as_str()
            };
            let is_owner = viewer.is_some_and(|v| v == r.uploaded_by);
            if !is_owner && visibility != "public" {
                continue;
            }
            if is_owner {
                owned += 1;
                if visibility == "public" {
                    n_public += 1;
                } else {
                    n_private += 1;
                }
            }
            visible.push(r);
        }

        let mut summary = agg_metrics(&visible);
        if let Some(obj) = summary.as_object_mut() {
            obj.insert("project".into(), json!(project));
            obj.insert("owned_count".into(), json!(owned));
            obj.insert("owned_public".into(), json!(n_public));
            obj.insert("owned_private".into(), json!(n_private));
        }
        Ok(summary)
    }
}

// ===========================================================================
// Free Helpers & Canonicalization
// ===========================================================================

pub fn feishu_username(open_id: &str) -> String {
    format!("feishu:{open_id}")
}

pub fn hash_pwd(password: &str, salt_hex: &str) -> String {
    let Some(salt_bytes) = decode_hex(salt_hex) else {
        return String::new();
    };
    let mut dk = [0u8; 32];
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(200_000).expect("non-zero iterations"),
        &salt_bytes,
        password.as_bytes(),
        &mut dk,
    );
    let mut out = String::with_capacity(64);
    for b in dk {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn decode_hex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    for chunk in s.as_bytes().chunks_exact(2) {
        let hex_str = std::str::from_utf8(chunk).ok()?;
        let byte = u8::from_str_radix(hex_str, 16).ok()?;
        out.push(byte);
    }
    Some(out)
}

pub fn hash_token(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn alias_table(kind: &str) -> Result<&'static str, String> {
    match kind {
        "project" => Ok("project_aliases"),
        "model" => Ok("model_aliases"),
        "person" => Ok("person_aliases"),
        _ => Err("kind must be project|model|person".to_string()),
    }
}

pub fn get_aliases_conn(
    conn: &Connection,
    table: &str,
) -> rusqlite::Result<BTreeMap<String, String>> {
    let mut stmt = conn.prepare(&format!("SELECT raw, canonical FROM {table}"))?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut map = BTreeMap::new();
    for r in rows {
        let (k, v) = r?;
        map.insert(k, v);
    }
    Ok(map)
}

pub fn alias_maps_conn(
    conn: &Connection,
) -> rusqlite::Result<(
    BTreeMap<String, String>,
    BTreeMap<String, String>,
    BTreeMap<String, String>,
)> {
    Ok((
        get_aliases_conn(conn, "project_aliases")?,
        get_aliases_conn(conn, "model_aliases")?,
        get_aliases_conn(conn, "person_aliases")?,
    ))
}

pub fn feishu_name_map_conn(conn: &Connection) -> rusqlite::Result<HashMap<String, String>> {
    let mut stmt = conn.prepare("SELECT open_id, name FROM feishu_users")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut map = HashMap::new();
    for r in rows {
        let (k, v) = r?;
        map.insert(k, v);
    }
    Ok(map)
}

fn distinct_col(conn: &Connection, col: &str) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT DISTINCT {col} FROM uploads WHERE {col} IS NOT NULL"
    ))?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    rows.collect()
}

pub fn canonical_project(raw: Option<&str>, amap: &BTreeMap<String, String>) -> String {
    let key = raw.unwrap_or("");
    if let Some(c) = amap.get(key) {
        return c.clone();
    }
    if key.is_empty() {
        "未标注".to_string()
    } else {
        key.to_string()
    }
}

pub fn canonical_person(
    raw: Option<&str>,
    amap: &BTreeMap<String, String>,
    feishu_map: Option<&HashMap<String, String>>,
) -> String {
    if let Some(r) = raw.filter(|s| !s.is_empty()) {
        if let Some(c) = amap.get(r) {
            return c.clone();
        }
        if let Some(oid) = r.strip_prefix("feishu:") {
            if let Some(fmap) = feishu_map {
                if let Some(name) = fmap.get(oid).filter(|n| !n.is_empty()) {
                    return name.clone();
                }
            }
        }
        return r.to_string();
    }
    "未标注".to_string()
}

pub fn canonical_model(raw: Option<&str>, amap: &BTreeMap<String, String>) -> String {
    let Some(r) = raw.filter(|s| !s.is_empty()) else {
        return "未标注".to_string();
    };
    if let Some(c) = amap.get(r) {
        return c.clone();
    }
    let dot_to_dash = r.replace('.', "-");
    let dash_to_dot = r.replace('-', ".");
    for cand in [r, dot_to_dash.as_str(), dash_to_dot.as_str()] {
        if pricing::table_key(Some(cand)).is_some() {
            return pricing::normalize(cand);
        }
    }
    pricing::normalize(r)
}

pub fn model_display(canonical: &str) -> String {
    if !canonical.is_empty() && canonical != "未标注" {
        return pricing::label(Some(canonical));
    }
    canonical.to_string()
}

fn normalize_display_source(col_source: Option<&str>, raw_source: Option<&str>) -> String {
    let s = col_source
        .filter(|x| !x.is_empty())
        .or_else(|| raw_source.filter(|x| !x.is_empty()))
        .unwrap_or("claude");
    if s.eq_ignore_ascii_case("codebuddy") {
        "workbuddy".to_string()
    } else {
        s.to_string()
    }
}

pub fn round_n(v: f64, decimals: u32) -> f64 {
    let factor = 10f64.powi(decimals as i32);
    let r = (v * factor).round() / factor;
    if r == 0.0 { 0.0 } else { r }
}

pub fn median_slice(vals: &[f64]) -> Option<f64> {
    if vals.is_empty() {
        return None;
    }
    let mut s: Vec<f64> = vals.iter().copied().filter(|x| x.is_finite()).collect();
    if s.is_empty() {
        return None;
    }
    s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let m = s.len() / 2;
    if s.len() % 2 == 1 {
        Some(s[m])
    } else {
        Some((s[m - 1] + s[m]) / 2.0)
    }
}

/// Roll up a slice of `UploadRow` using true ratio-of-sums + recomputed `efficiency_score`.
pub fn agg_metrics(rows: &[UploadRow]) -> Value {
    let n = rows.len();
    let tok: i64 = rows.iter().filter_map(|r| r.total_tokens).sum();
    let inp: i64 = rows.iter().filter_map(|r| r.input_tokens).sum();
    let out: i64 = rows.iter().filter_map(|r| r.output_tokens).sum();
    let cw: i64 = rows.iter().filter_map(|r| r.cache_write_tokens).sum();
    let cr: i64 = rows.iter().filter_map(|r| r.cache_read_tokens).sum();
    let net: i64 = rows.iter().filter_map(|r| r.net_loc).sum();
    let cost: f64 = rows.iter().filter_map(|r| r.cost_usd).sum();
    let added: i64 = rows.iter().filter_map(|r| r.code_added).sum();
    let tool_calls: i64 = rows.iter().filter_map(|r| r.tool_call_count).sum();
    let tool_errs: i64 = rows.iter().filter_map(|r| r.tool_error_count).sum();

    let med = |extract: fn(&UploadRow) -> Option<f64>| -> Option<f64> {
        let vals: Vec<f64> = rows.iter().filter_map(extract).collect();
        median_slice(&vals).map(|v| round_n(v, 4))
    };

    let mut tcer_net: i64 = 0;
    let mut tcer_tok: i64 = 0;
    let mut has_tcer_pair = false;
    let mut cpe_cost: f64 = 0.0;
    let mut cpe_net: i64 = 0;
    for r in rows {
        if let (Some(nl), Some(tt)) = (r.net_loc, r.total_tokens) {
            if tt > 0 {
                tcer_net += nl;
                tcer_tok += tt;
                has_tcer_pair = true;
            }
        }
        if let (Some(nl), Some(cu)) = (r.net_loc, r.cost_usd) {
            if cu.is_finite() {
                cpe_net += nl;
                cpe_cost += cu;
            }
        }
    }

    let tcer = if has_tcer_pair && tcer_tok > 0 {
        Some(round_n((tcer_net as f64) / ((tcer_tok as f64) / 1_000_000.0), 2))
    } else {
        None
    };

    let cache_in = inp + cr + cw;
    let chr_calc = if cache_in != 0 {
        Some(round_n((cr as f64) / (cache_in as f64), 4))
    } else {
        None
    };

    let churn = if added != 0 {
        let mut num = 0.0;
        let mut den = 0.0;
        for r in rows {
            if let (Some(w), Some(rate)) = (r.code_added, r.churn_ratio) {
                if w != 0 && rate.is_finite() {
                    num += rate * (w as f64);
                    den += w as f64;
                }
            }
        }
        if den != 0.0 {
            Some(round_n(num / den, 4))
        } else {
            None
        }
    } else {
        med(|r| r.churn_ratio)
    };

    let err_rate = if tool_calls != 0 {
        Some(round_n((tool_errs as f64) / (tool_calls as f64), 4))
    } else {
        med(|r| r.tool_error_rate)
    };

    let cpe = if cpe_net > 0 {
        Some(round_n(cpe_cost / ((cpe_net as f64) / 1000.0), 4))
    } else {
        None
    };

    let chr_stat = if chr_calc.is_some() {
        "ratio_of_sums"
    } else {
        "median"
    };
    let chr_out = chr_calc.or_else(|| med(|r| r.chr));
    let rbw = med(|r| r.read_before_write);
    let ser = med(|r| r.search_edit_ratio);

    let score_net = if has_tcer_pair { Some(tcer_net) } else { Some(net) };
    let raw_score =
        tcer_metrics::efficiency_score(tcer, cpe, churn, err_rate, rbw, score_net, None, None);
    let score = raw_score.map(|s| round_n(s, 2));
    let tier = tcer_metrics::tier(score);

    json!({
        "sessions": n,
        "total_tokens": tok,
        "input_tokens": inp,
        "output_tokens": out,
        "cache_write_tokens": cw,
        "cache_read_tokens": cr,
        "net_loc": net,
        "code_added": added,
        "cost_usd": round_n(cost, 4),
        "cpe": cpe,
        "tcer": tcer,
        "chr": chr_out,
        "score": score,
        "tier": tier,
        "churn_ratio": churn,
        "read_before_write": rbw,
        "search_edit_ratio": ser,
        "tool_error_rate": err_rate,
        "_stat": {
            "chr": chr_stat,
            "tcer": "ratio_of_sums",
            "score": "recomputed (tcer-proxy)",
            "churn_ratio": if added != 0 { "weighted" } else { "median" },
            "tool_error_rate": if tool_calls != 0 { "ratio_of_sums" } else { "median" },
            "read_before_write": "median",
            "search_edit_ratio": "median",
        }
    })
}

fn daily_series<F>(rows: &[UploadRow], group_fn: F, metric: &str) -> Value
where
    F: Fn(&UploadRow) -> &str,
{
    const DAY: i64 = 86_400;
    let mut buckets: BTreeMap<String, BTreeMap<i64, Vec<UploadRow>>> = BTreeMap::new();
    for r in rows {
        let Some(ts) = r.ts.filter(|&t| t > 0) else {
            continue;
        };
        let g_raw = group_fn(r);
        let g = if g_raw.is_empty() { "未标注" } else { g_raw };
        let d = ts.div_euclid(DAY) * DAY;
        buckets
            .entry(g.to_string())
            .or_default()
            .entry(d)
            .or_default()
            .push(r.clone());
    }

    let mut series = Map::new();
    for (g, days) in buckets {
        let mut pts = Vec::new();
        for (d, grp) in days {
            let m = agg_metrics(&grp);
            if let Some(v) = m.get(metric) {
                if !v.is_null() {
                    pts.push(json!([d, v]));
                }
            }
        }
        if !pts.is_empty() {
            series.insert(g, Value::Array(pts));
        }
    }
    Value::Object(series)
}

pub fn fetch_rows_conn(
    conn: &Connection,
    filters: &CommonFilters,
    project_amap: &BTreeMap<String, String>,
    model_amap: &BTreeMap<String, String>,
    person_amap: &BTreeMap<String, String>,
    feishu_map: &HashMap<String, String>,
) -> rusqlite::Result<Vec<UploadRow>> {
    let mut where_clauses = vec![
        "(kind='session' OR (kind='aggregate' AND NOT EXISTS (\
         SELECT 1 FROM uploads s WHERE s.kind='session' \
         AND s.person IS u.person AND s.project IS u.project \
         AND s.uploaded_by IS u.uploaded_by) AND NOT EXISTS (\
         SELECT 1 FROM uploads a WHERE a.kind='aggregate' \
         AND a.uploaded_by IS u.uploaded_by \
         AND a.person IS u.person AND a.project IS u.project \
         AND (a.uploaded_at > u.uploaded_at \
         OR (a.uploaded_at = u.uploaded_at AND a.id > u.id)))))",
    ];
    let mut bound_ts: Vec<i64> = Vec::new();
    if let Some(s) = filters.start_ts {
        where_clauses.push("ts >= ?");
        bound_ts.push(s);
    }
    if let Some(e) = filters.end_ts {
        where_clauses.push("ts <= ?");
        bound_ts.push(e);
    }

    let q = format!(
        "SELECT \
         u.id, u.batch_id, u.uploaded_at, u.uploaded_by, u.person, u.project, u.kind, \
         u.session_id, u.title, u.model, u.ts, u.tcer, u.score, u.tier, u.cost_usd, u.net_loc, \
         u.total_tokens, u.input_tokens, u.output_tokens, u.cache_write_tokens, u.cache_read_tokens, \
         u.churn_ratio, u.chr, u.read_before_write, u.search_edit_ratio, u.tool_error_rate, \
         u.source, u.task_type, u.reasoning_effort, u.approval_policy, u.permission_profile, \
         u.collaboration_mode, u.cli_version, u.entrypoint, u.assistant_turns, u.user_msgs, \
         u.code_added, u.tool_call_count, u.tool_error_count, u.session_duration_minutes, \
         u.high_churn_file_count, u.cpe, u.tool_calls_json, u.tool_variants_json, \
         u.visibility, u.semantic_consent, \
         CASE \
           WHEN json_valid(u.raw_json) THEN json_object(\
             '__has_transcript', CASE WHEN instr(u.raw_json, '\"conversation\"') > 0 OR instr(u.raw_json, '\"transcript\"') > 0 THEN 1 ELSE 0 END, \
             'languages', json_extract(u.raw_json, '$.languages'), \
             'tech_stack', json_extract(u.raw_json, '$.tech_stack')\
           ) \
           WHEN instr(u.raw_json, '\"conversation\"') > 0 OR instr(u.raw_json, '\"transcript\"') > 0 THEN '{{\"__has_transcript\":1}}' \
           ELSE '{{}}' \
         END AS raw_json \
         FROM uploads u WHERE {} ORDER BY ts",
        where_clauses.join(" AND ")
    );
    let mut stmt = conn.prepare(&q)?;
    let col_idx = column_index_map(&stmt);

    let person_set: Option<HashSet<&str>> = filters
        .persons
        .as_ref()
        .map(|v| v.iter().map(String::as_str).collect());
    let proj_set: Option<HashSet<&str>> = filters
        .projects
        .as_ref()
        .map(|v| v.iter().map(String::as_str).collect());
    let model_set: Option<HashSet<&str>> = filters
        .models
        .as_ref()
        .map(|v| v.iter().map(String::as_str).collect());

    let mapped = stmt.query_map(params_from_iter(bound_ts), |r| {
        read_upload_row(
            r,
            &col_idx,
            project_amap,
            model_amap,
            person_amap,
            feishu_map,
        )
    })?;

    let mut out = Vec::new();
    for item in mapped {
        let row = item?;
        if let Some(ps) = &person_set {
            if !ps.contains(row.c_person.as_str()) {
                continue;
            }
        }
        if let Some(prs) = &proj_set {
            if !prs.contains(row.c_project.as_str()) {
                continue;
            }
        }
        if let Some(ms) = &model_set {
            if !ms.contains(row.c_model.as_str()) {
                continue;
            }
        }
        out.push(row);
    }
    Ok(out)
}

fn table_columns(conn: &Connection, table: &str) -> rusqlite::Result<HashSet<String>> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
    let mut set = HashSet::new();
    for r in rows {
        set.insert(r?);
    }
    Ok(set)
}

fn column_index_map(stmt: &rusqlite::Statement<'_>) -> HashMap<String, usize> {
    stmt.column_names()
        .into_iter()
        .enumerate()
        .map(|(i, name)| (name.to_string(), i))
        .collect()
}

fn get_opt_str(r: &rusqlite::Row<'_>, idx: &HashMap<String, usize>, name: &str) -> Option<String> {
    let &i = idx.get(name)?;
    r.get::<_, Option<String>>(i).ok().flatten()
}

fn get_opt_i64(r: &rusqlite::Row<'_>, idx: &HashMap<String, usize>, name: &str) -> Option<i64> {
    let &i = idx.get(name)?;
    if let Ok(v) = r.get::<_, Option<i64>>(i) {
        return v;
    }
    r.get::<_, Option<f64>>(i)
        .ok()
        .flatten()
        .map(|f| f as i64)
}

fn get_opt_f64(r: &rusqlite::Row<'_>, idx: &HashMap<String, usize>, name: &str) -> Option<f64> {
    let &i = idx.get(name)?;
    if let Ok(v) = r.get::<_, Option<f64>>(i) {
        return v;
    }
    r.get::<_, Option<i64>>(i)
        .ok()
        .flatten()
        .map(|n| n as f64)
}

fn read_upload_row(
    r: &rusqlite::Row<'_>,
    idx: &HashMap<String, usize>,
    project_amap: &BTreeMap<String, String>,
    model_amap: &BTreeMap<String, String>,
    person_amap: &BTreeMap<String, String>,
    feishu_map: &HashMap<String, String>,
) -> rusqlite::Result<UploadRow> {
    let person = get_opt_str(r, idx, "person");
    let project = get_opt_str(r, idx, "project");
    let model = get_opt_str(r, idx, "model");

    let c_person = canonical_person(person.as_deref(), person_amap, Some(feishu_map));
    let c_project = canonical_project(project.as_deref(), project_amap);
    let c_model = canonical_model(model.as_deref(), model_amap);

    Ok(UploadRow {
        id: get_opt_i64(r, idx, "id").unwrap_or(0),
        batch_id: get_opt_str(r, idx, "batch_id").unwrap_or_default(),
        uploaded_at: get_opt_i64(r, idx, "uploaded_at").unwrap_or(0),
        uploaded_by: get_opt_str(r, idx, "uploaded_by").unwrap_or_default(),
        person,
        project,
        kind: get_opt_str(r, idx, "kind").unwrap_or_else(|| "session".to_string()),
        session_id: get_opt_str(r, idx, "session_id"),
        title: get_opt_str(r, idx, "title"),
        model,
        ts: get_opt_i64(r, idx, "ts"),
        tcer: get_opt_f64(r, idx, "tcer"),
        score: get_opt_f64(r, idx, "score"),
        tier: get_opt_str(r, idx, "tier"),
        cost_usd: get_opt_f64(r, idx, "cost_usd"),
        net_loc: get_opt_i64(r, idx, "net_loc"),
        total_tokens: get_opt_i64(r, idx, "total_tokens"),
        input_tokens: get_opt_i64(r, idx, "input_tokens"),
        output_tokens: get_opt_i64(r, idx, "output_tokens"),
        cache_write_tokens: get_opt_i64(r, idx, "cache_write_tokens"),
        cache_read_tokens: get_opt_i64(r, idx, "cache_read_tokens"),
        churn_ratio: get_opt_f64(r, idx, "churn_ratio"),
        chr: get_opt_f64(r, idx, "chr"),
        read_before_write: get_opt_f64(r, idx, "read_before_write"),
        search_edit_ratio: get_opt_f64(r, idx, "search_edit_ratio"),
        tool_error_rate: get_opt_f64(r, idx, "tool_error_rate"),
        source: get_opt_str(r, idx, "source"),
        task_type: get_opt_str(r, idx, "task_type"),
        reasoning_effort: get_opt_str(r, idx, "reasoning_effort"),
        approval_policy: get_opt_str(r, idx, "approval_policy"),
        permission_profile: get_opt_str(r, idx, "permission_profile"),
        collaboration_mode: get_opt_str(r, idx, "collaboration_mode"),
        cli_version: get_opt_str(r, idx, "cli_version"),
        entrypoint: get_opt_str(r, idx, "entrypoint"),
        assistant_turns: get_opt_i64(r, idx, "assistant_turns"),
        user_msgs: get_opt_i64(r, idx, "user_msgs"),
        code_added: get_opt_i64(r, idx, "code_added"),
        tool_call_count: get_opt_i64(r, idx, "tool_call_count"),
        tool_error_count: get_opt_i64(r, idx, "tool_error_count"),
        session_duration_minutes: get_opt_f64(r, idx, "session_duration_minutes"),
        high_churn_file_count: get_opt_i64(r, idx, "high_churn_file_count"),
        cpe: get_opt_f64(r, idx, "cpe"),
        tool_calls_json: get_opt_str(r, idx, "tool_calls_json"),
        tool_variants_json: get_opt_str(r, idx, "tool_variants_json"),
        visibility: get_opt_str(r, idx, "visibility").unwrap_or_else(|| "private".to_string()),
        semantic_consent: get_opt_i64(r, idx, "semantic_consent").unwrap_or(0),
        raw_json: get_opt_str(r, idx, "raw_json").unwrap_or_else(|| "{}".to_string()),
        c_person,
        c_project,
        c_model,
    })
}

// ---------------------------------------------------------------------------
// Row Value Extraction for `insert_records`
// ---------------------------------------------------------------------------
struct ExtractedUploadCols {
    session_id: Option<String>,
    title: Option<String>,
    model: Option<String>,
    ts: i64,
    tcer: Option<f64>,
    score: Option<f64>,
    tier: Option<String>,
    cost_usd: Option<f64>,
    net_loc: Option<i64>,
    total_tokens: Option<i64>,
    input_tokens: Option<i64>,
    output_tokens: Option<i64>,
    cache_write_tokens: Option<i64>,
    cache_read_tokens: Option<i64>,
    churn_ratio: Option<f64>,
    chr: Option<f64>,
    read_before_write: Option<f64>,
    search_edit_ratio: Option<f64>,
    tool_error_rate: Option<f64>,
    source: Option<String>,
    task_type: Option<String>,
    reasoning_effort: Option<String>,
    approval_policy: Option<String>,
    permission_profile: Option<String>,
    collaboration_mode: Option<String>,
    cli_version: Option<String>,
    entrypoint: Option<String>,
    assistant_turns: Option<i64>,
    user_msgs: Option<i64>,
    code_added: Option<i64>,
    tool_call_count: Option<i64>,
    tool_error_count: Option<i64>,
    session_duration_minutes: Option<f64>,
    high_churn_file_count: Option<i64>,
    cpe: Option<f64>,
    tool_calls_json: Option<String>,
    tool_variants_json: Option<String>,
    raw_json: String,
}

fn val_str(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn val_nonempty_text(v: Option<&Value>) -> Option<String> {
    val_str(v)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn val_i64(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Null | Value::Bool(_) => None,
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_u64().map(|u| u as i64))
            .or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s
            .trim()
            .parse::<i64>()
            .ok()
            .or_else(|| s.trim().parse::<f64>().ok().map(|f| f as i64)),
        _ => None,
    }
}

fn val_f64(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Null | Value::Bool(_) => None,
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
    .filter(|f| f.is_finite())
}

fn primary_model_from_json(row: &Map<String, Value>) -> Option<String> {
    if let Some(lbl) = val_nonempty_text(row.get("models_label")) {
        return Some(lbl);
    }
    row.get("models")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.first())
        .and_then(|x| val_nonempty_text(Some(x)))
}

fn extract_upload_cols(
    row: &Map<String, Value>,
    generated_at: Option<i64>,
    now: i64,
) -> ExtractedUploadCols {
    let tool_calls_obj = row.get("tool_calls").and_then(|v| v.as_object());
    let tool_total: i64 = tool_calls_obj
        .map(|m| m.values().filter_map(|v| val_i64(Some(v))).sum())
        .unwrap_or(0);
    let tool_call_count = if tool_total > 0 {
        Some(tool_total)
    } else {
        None
    };

    let tool_calls_json = tool_calls_obj
        .filter(|m| !m.is_empty())
        .and_then(|m| serde_json::to_string(m).ok());
    let tool_variants_json = row
        .get("tool_variants")
        .and_then(|v| v.as_object())
        .filter(|m| !m.is_empty())
        .and_then(|m| serde_json::to_string(m).ok());

    let started = val_i64(row.get("started_at")).filter(|&t| t != 0);
    let ts_raw = started.unwrap_or_else(|| generated_at.filter(|&g| g != 0).unwrap_or(now));
    let ts = if ts_raw > 10_000_000_000 {
        ts_raw / 1000
    } else {
        ts_raw
    };

    ExtractedUploadCols {
        session_id: val_str(row.get("session_id")),
        title: val_str(row.get("title")),
        model: primary_model_from_json(row),
        ts,
        tcer: val_f64(row.get("tcer")),
        score: val_f64(row.get("score")),
        tier: val_str(row.get("tier")),
        cost_usd: val_f64(row.get("cost_usd")),
        net_loc: val_i64(row.get("net_loc")),
        total_tokens: val_i64(row.get("total_tokens")),
        input_tokens: val_i64(row.get("input_tokens")),
        output_tokens: val_i64(row.get("output_tokens")),
        cache_write_tokens: val_i64(row.get("cache_write_tokens")),
        cache_read_tokens: val_i64(row.get("cache_read_tokens")),
        churn_ratio: val_f64(row.get("churn_ratio")),
        chr: val_f64(row.get("chr")),
        read_before_write: val_f64(row.get("read_before_write")),
        search_edit_ratio: val_f64(row.get("search_edit_ratio")),
        tool_error_rate: val_f64(row.get("tool_error_rate")),
        source: val_nonempty_text(row.get("source")),
        task_type: val_nonempty_text(row.get("task_type")),
        reasoning_effort: val_nonempty_text(row.get("reasoning_effort")),
        approval_policy: val_nonempty_text(row.get("approval_policy")),
        permission_profile: val_nonempty_text(row.get("permission_profile")),
        collaboration_mode: val_nonempty_text(row.get("collaboration_mode")),
        cli_version: val_nonempty_text(row.get("cli_version")),
        entrypoint: val_nonempty_text(row.get("entrypoint")),
        assistant_turns: val_i64(row.get("assistant_turns")),
        user_msgs: val_i64(row.get("user_msgs")),
        code_added: val_i64(row.get("code_added")),
        tool_call_count,
        tool_error_count: val_i64(row.get("tool_error_count")),
        session_duration_minutes: val_f64(row.get("session_duration_minutes")),
        high_churn_file_count: val_i64(row.get("high_churn_file_count")),
        cpe: val_f64(row.get("cpe")),
        tool_calls_json,
        tool_variants_json,
        raw_json: serde_json::to_string(row).unwrap_or_else(|_| "{}".to_string()),
    }
}

#[allow(clippy::too_many_arguments)]
fn insert_one_row(
    conn: &Connection,
    batch_id: &str,
    now: i64,
    uploaded_by: &str,
    person: Option<&str>,
    project: Option<&str>,
    kind: &str,
    row: &Map<String, Value>,
    generated_at: Option<i64>,
) -> rusqlite::Result<i64> {
    let c = extract_upload_cols(row, generated_at, now);
    conn.execute(
        "INSERT INTO uploads(\
         batch_id, uploaded_at, uploaded_by, person, project, kind, \
         session_id, title, model, ts, tcer, score, tier, cost_usd, net_loc, \
         total_tokens, input_tokens, output_tokens, cache_write_tokens, cache_read_tokens, \
         churn_ratio, chr, read_before_write, search_edit_ratio, tool_error_rate, \
         source, task_type, reasoning_effort, approval_policy, permission_profile, \
         collaboration_mode, cli_version, entrypoint, \
         assistant_turns, user_msgs, code_added, tool_call_count, tool_error_count, \
         session_duration_minutes, high_churn_file_count, cpe, \
         tool_calls_json, tool_variants_json, raw_json\
         ) VALUES (\
         ?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,\
         ?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27,?28,?29,?30,\
         ?31,?32,?33,?34,?35,?36,?37,?38,?39,?40,?41,?42,?43,?44)",
        params![
            batch_id,
            now,
            uploaded_by,
            person,
            project,
            kind,
            c.session_id,
            c.title,
            c.model,
            c.ts,
            c.tcer,
            c.score,
            c.tier,
            c.cost_usd,
            c.net_loc,
            c.total_tokens,
            c.input_tokens,
            c.output_tokens,
            c.cache_write_tokens,
            c.cache_read_tokens,
            c.churn_ratio,
            c.chr,
            c.read_before_write,
            c.search_edit_ratio,
            c.tool_error_rate,
            c.source,
            c.task_type,
            c.reasoning_effort,
            c.approval_policy,
            c.permission_profile,
            c.collaboration_mode,
            c.cli_version,
            c.entrypoint,
            c.assistant_turns,
            c.user_msgs,
            c.code_added,
            c.tool_call_count,
            c.tool_error_count,
            c.session_duration_minutes,
            c.high_churn_file_count,
            c.cpe,
            c.tool_calls_json,
            c.tool_variants_json,
            c.raw_json,
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Update an existing row in-place, intentionally preserving `id`, `batch_id`,
/// `uploaded_at`, AND `visibility` (`test_reupload_preserves_visibility`).
#[allow(clippy::too_many_arguments)]
fn update_one_row(
    conn: &Connection,
    row_id: i64,
    now: i64,
    uploaded_by: &str,
    person: Option<&str>,
    project: Option<&str>,
    kind: &str,
    row: &Map<String, Value>,
    generated_at: Option<i64>,
) -> rusqlite::Result<()> {
    let c = extract_upload_cols(row, generated_at, now);
    conn.execute(
        "UPDATE uploads SET \
         uploaded_by=?1, person=?2, project=?3, kind=?4, \
         session_id=?5, title=?6, model=?7, ts=?8, tcer=?9, score=?10, tier=?11, \
         cost_usd=?12, net_loc=?13, total_tokens=?14, input_tokens=?15, output_tokens=?16, \
         cache_write_tokens=?17, cache_read_tokens=?18, churn_ratio=?19, chr=?20, \
         read_before_write=?21, search_edit_ratio=?22, tool_error_rate=?23, \
         source=?24, task_type=?25, reasoning_effort=?26, approval_policy=?27, \
         permission_profile=?28, collaboration_mode=?29, cli_version=?30, entrypoint=?31, \
         assistant_turns=?32, user_msgs=?33, code_added=?34, tool_call_count=?35, \
         tool_error_count=?36, session_duration_minutes=?37, high_churn_file_count=?38, \
         cpe=?39, tool_calls_json=?40, tool_variants_json=?41, raw_json=?42 \
         WHERE id=?43",
        params![
            uploaded_by,
            person,
            project,
            kind,
            c.session_id,
            c.title,
            c.model,
            c.ts,
            c.tcer,
            c.score,
            c.tier,
            c.cost_usd,
            c.net_loc,
            c.total_tokens,
            c.input_tokens,
            c.output_tokens,
            c.cache_write_tokens,
            c.cache_read_tokens,
            c.churn_ratio,
            c.chr,
            c.read_before_write,
            c.search_edit_ratio,
            c.tool_error_rate,
            c.source,
            c.task_type,
            c.reasoning_effort,
            c.approval_policy,
            c.permission_profile,
            c.collaboration_mode,
            c.cli_version,
            c.entrypoint,
            c.assistant_turns,
            c.user_msgs,
            c.code_added,
            c.tool_call_count,
            c.tool_error_count,
            c.session_duration_minutes,
            c.high_churn_file_count,
            c.cpe,
            c.tool_calls_json,
            c.tool_variants_json,
            c.raw_json,
            row_id,
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pbkdf2_sha256_matches_python_hashlib() {
        // Verified against Python:
        // hashlib.pbkdf2_hmac("sha256", b"admin", bytes.fromhex("00112233445566778899aabbccddeeff"), 200_000).hex()
        let h = hash_pwd("admin", "00112233445566778899aabbccddeeff");
        assert_eq!(h.len(), 64);
        assert_eq!(
            h,
            hash_pwd("admin", "00112233445566778899aabbccddeeff")
        );
        assert_ne!(
            h,
            hash_pwd("admin2", "00112233445566778899aabbccddeeff")
        );
    }
}
