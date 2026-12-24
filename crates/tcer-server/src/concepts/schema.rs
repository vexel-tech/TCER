//! Concept Alignment SQLite schema & metadata helpers (`concepts/schema.py`).

use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension, params};

use crate::auth::now_epoch_s;
use crate::concepts::lexicon::SEED_STOPWORDS;

pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS person_profile (
    person          TEXT PRIMARY KEY,
    username        TEXT,
    function        TEXT,
    team            TEXT,
    function_source TEXT NOT NULL DEFAULT 'self',
    personal_opt_out INTEGER NOT NULL DEFAULT 0,
    updated_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS user_role (
    username TEXT NOT NULL,
    role     TEXT NOT NULL,
    PRIMARY KEY (username, role)
);

CREATE TABLE IF NOT EXISTS person_grant (
    owner      TEXT NOT NULL,
    grantee    TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (owner, grantee)
);

CREATE TABLE IF NOT EXISTS view_access_log (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    viewer   TEXT NOT NULL,
    subject  TEXT,
    view     TEXT NOT NULL,
    at       INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_val_subject ON view_access_log(subject, at);

CREATE TABLE IF NOT EXISTS utterance (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    origin      TEXT NOT NULL,
    origin_ref  TEXT NOT NULL,
    block_idx   INTEGER NOT NULL,
    session_key TEXT,
    owner       TEXT,
    person      TEXT,
    project     TEXT,
    speaker     TEXT NOT NULL,
    user_turn   INTEGER,
    ts          INTEGER,
    public      INTEGER NOT NULL DEFAULT 0,
    text        TEXT NOT NULL,
    UNIQUE (origin, origin_ref, block_idx)
);
CREATE INDEX IF NOT EXISTS idx_utt_origin  ON utterance(origin, origin_ref);
CREATE INDEX IF NOT EXISTS idx_utt_person  ON utterance(person);

CREATE TABLE IF NOT EXISTS term_usage (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    utterance_id INTEGER NOT NULL,
    term_slug    TEXT NOT NULL,
    surface      TEXT NOT NULL,
    char_start   INTEGER NOT NULL,
    char_end     INTEGER NOT NULL,
    sense        TEXT,
    sense_prob   REAL,
    sense_by     TEXT,
    UNIQUE (utterance_id, term_slug, char_start)
);
CREATE INDEX IF NOT EXISTS idx_tu_slug ON term_usage(term_slug);
CREATE INDEX IF NOT EXISTS idx_tu_utt  ON term_usage(utterance_id);

CREATE TABLE IF NOT EXISTS session_facet (
    session_key TEXT NOT NULL,
    origin_ref  TEXT NOT NULL,
    name        TEXT NOT NULL,
    value       TEXT,
    PRIMARY KEY (session_key, name)
);

CREATE TABLE IF NOT EXISTS term_candidate (
    surface      TEXT PRIMARY KEY,
    g2           REAL,
    freq         INTEGER NOT NULL,
    n_persons    INTEGER NOT NULL,
    n_projects   INTEGER NOT NULL,
    persons_json TEXT NOT NULL,
    nearest_slug TEXT,
    status       TEXT NOT NULL DEFAULT 'new',
    updated_at   INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS candidate_decision (
    surface    TEXT PRIMARY KEY,
    status     TEXT NOT NULL,
    decided_by TEXT NOT NULL,
    decided_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS candidate_ignore (
    owner   TEXT NOT NULL,
    surface TEXT NOT NULL,
    PRIMARY KEY (owner, surface)
);

CREATE TABLE IF NOT EXISTS misread_event (
    id                 INTEGER PRIMARY KEY AUTOINCREMENT,
    origin_ref         TEXT NOT NULL,
    session_key        TEXT,
    owner              TEXT,
    person             TEXT,
    project            TEXT,
    term_slug          TEXT NOT NULL,
    usage_utt_id       INTEGER NOT NULL,
    correction_utt_id  INTEGER NOT NULL,
    user_turns_between INTEGER NOT NULL,
    ai_blocks_between  INTEGER NOT NULL,
    cost_usd_est       REAL,
    tokens_est         INTEGER,
    cost_precision     TEXT NOT NULL DEFAULT 'block_share_est',
    evidence           TEXT NOT NULL,
    confirmed_by       TEXT NOT NULL DEFAULT 'regex',
    confirm_prob       REAL
);
CREATE INDEX IF NOT EXISTS idx_me_slug   ON misread_event(term_slug);
CREATE INDEX IF NOT EXISTS idx_me_origin ON misread_event(origin_ref);

CREATE TABLE IF NOT EXISTS session_context_obs (
    origin_ref    TEXT NOT NULL,
    session_key   TEXT NOT NULL,
    project       TEXT,
    ts            INTEGER,
    channel       TEXT NOT NULL,
    file_hint     TEXT NOT NULL,
    complete_body INTEGER NOT NULL DEFAULT 1,
    slugs_json    TEXT NOT NULL,
    PRIMARY KEY (origin_ref, channel, file_hint)
);
CREATE INDEX IF NOT EXISTS idx_sco_origin  ON session_context_obs(origin_ref);
CREATE INDEX IF NOT EXISTS idx_sco_project ON session_context_obs(project, ts);

CREATE TABLE IF NOT EXISTS substitution_event (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    origin_ref  TEXT NOT NULL,
    owner       TEXT,
    person      TEXT,
    project     TEXT,
    from_slug   TEXT NOT NULL,
    to_slug     TEXT NOT NULL,
    user_utt_id INTEGER NOT NULL,
    ai_utt_id   INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_se_origin ON substitution_event(origin_ref);

CREATE TABLE IF NOT EXISTS fidelity_event (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    origin_ref    TEXT NOT NULL,
    owner         TEXT,
    person        TEXT,
    project       TEXT,
    utt_id        INTEGER NOT NULL,
    expected_json TEXT NOT NULL,
    kept_json     TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_fe_origin ON fidelity_event(origin_ref);

CREATE TABLE IF NOT EXISTS concept (
    slug        TEXT PRIMARY KEY,
    entry_json  TEXT NOT NULL,
    status      TEXT NOT NULL,
    version     INTEGER NOT NULL,
    owner       TEXT,
    created_by  TEXT,
    approved_by TEXT,
    approved_at INTEGER,
    updated_at  INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS concept_history (
    slug       TEXT NOT NULL,
    version    INTEGER NOT NULL,
    entry_json TEXT NOT NULL,
    status     TEXT NOT NULL,
    changed_by TEXT NOT NULL,
    changed_at INTEGER NOT NULL,
    reason     TEXT,
    PRIMARY KEY (slug, version)
);

CREATE TABLE IF NOT EXISTS concept_dispute (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    slug        TEXT NOT NULL,
    raised_by   TEXT NOT NULL,
    body        TEXT NOT NULL,
    status      TEXT NOT NULL DEFAULT 'open',
    reply       TEXT,
    resolved_by TEXT,
    created_at  INTEGER NOT NULL,
    resolved_at INTEGER
);

CREATE TABLE IF NOT EXISTS source_document (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    kind        TEXT NOT NULL,
    title       TEXT NOT NULL,
    uploaded_by TEXT NOT NULL,
    visibility  TEXT NOT NULL DEFAULT 'public',
    text        TEXT NOT NULL,
    uploaded_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS context_intervention (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    project      TEXT NOT NULL,
    mode         TEXT NOT NULL DEFAULT 'compact',
    slugs_json   TEXT NOT NULL,
    effective_ts INTEGER NOT NULL,
    source       TEXT NOT NULL DEFAULT 'manual',
    actor        TEXT NOT NULL,
    note         TEXT,
    created_at   INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_ci_project ON context_intervention(project, effective_ts);

CREATE TABLE IF NOT EXISTS lexicon_stopword (
    word     TEXT PRIMARY KEY,
    added_by TEXT NOT NULL,
    added_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS concept_meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS concept_processed (
    origin          TEXT NOT NULL,
    origin_ref      TEXT NOT NULL,
    content_hash    TEXT NOT NULL,
    lexicon_version INTEGER NOT NULL,
    processed_at    INTEGER NOT NULL,
    PRIMARY KEY (origin, origin_ref)
);

CREATE TABLE IF NOT EXISTS model_call_log (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    task           TEXT NOT NULL,
    provider       TEXT NOT NULL,
    model          TEXT,
    prompt_version TEXT,
    request_hash   TEXT,
    input_tokens   INTEGER,
    output_tokens  INTEGER,
    cost_usd       REAL,
    cached         INTEGER NOT NULL DEFAULT 0,
    at             INTEGER NOT NULL
);
"#;

pub fn init(conn: &Connection) -> rusqlite::Result<()> {
    // Migrate existing misread_event if created before cost_precision shipped
    let me_cols = table_cols(conn, "misread_event")?;
    if !me_cols.is_empty() && !me_cols.contains("cost_precision") {
        conn.execute_batch(
            "ALTER TABLE misread_event ADD COLUMN cost_precision TEXT NOT NULL DEFAULT 'block_share_est';",
        )?;
    }

    conn.execute_batch(SCHEMA)?;

    let up_cols = table_cols(conn, "uploads")?;
    if !up_cols.is_empty() && !up_cols.contains("semantic_consent") {
        conn.execute_batch(
            "ALTER TABLE uploads ADD COLUMN semantic_consent INTEGER NOT NULL DEFAULT 0;",
        )?;
    }

    let stop_count: i64 =
        conn.query_row("SELECT COUNT(*) FROM lexicon_stopword", [], |r| r.get(0))?;
    if stop_count == 0 {
        let now = now_epoch_s();
        let mut sorted_words: Vec<&str> = SEED_STOPWORDS.to_vec();
        sorted_words.sort_unstable();
        sorted_words.dedup();
        let mut stmt = conn.prepare(
            "INSERT OR IGNORE INTO lexicon_stopword(word, added_by, added_at) VALUES(?1, 'system', ?2)",
        )?;
        for w in sorted_words {
            stmt.execute(params![w, now])?;
        }
    }

    conn.execute(
        "UPDATE OR IGNORE user_role SET role='admin' WHERE role='steward'",
        [],
    )?;
    conn.execute("DELETE FROM user_role WHERE role='steward'", [])?;

    let role_count: i64 = conn.query_row("SELECT COUNT(*) FROM user_role", [], |r| r.get(0))?;
    if role_count == 0 {
        let has_admin: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM users WHERE username='admin'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if has_admin.is_some() {
            conn.execute(
                "INSERT OR IGNORE INTO user_role(username, role) VALUES('admin', 'admin')",
                [],
            )?;
        }
    }

    if get_meta(conn, "p15_schema_v", "")? != "1" {
        set_meta(conn, "p15_schema_v", "1")?;
        bump_lexicon_version(conn)?;
    }

    Ok(())
}

fn table_cols(conn: &Connection, table: &str) -> rusqlite::Result<HashSet<String>> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
    let mut set = HashSet::new();
    for r in rows {
        set.insert(r?);
    }
    Ok(set)
}

pub fn get_meta(conn: &Connection, key: &str, default: &str) -> rusqlite::Result<String> {
    let row: Option<String> = conn
        .query_row(
            "SELECT value FROM concept_meta WHERE key=?1",
            params![key],
            |r| r.get(0),
        )
        .optional()?;
    Ok(row.unwrap_or_else(|| default.to_string()))
}

pub fn set_meta(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO concept_meta(key, value) VALUES(?1, ?2) \
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![key, value],
    )?;
    Ok(())
}

pub fn lexicon_version(conn: &Connection) -> rusqlite::Result<i64> {
    let s = get_meta(conn, "lexicon_version", "1")?;
    Ok(s.parse::<i64>().unwrap_or(1))
}

pub fn bump_lexicon_version(conn: &Connection) -> rusqlite::Result<i64> {
    let v = lexicon_version(conn)? + 1;
    set_meta(conn, "lexicon_version", &v.to_string())?;
    Ok(v)
}
