//! Disclosure layer — sole gateway for aggregated Concept Alignment outputs (`concepts/disclosure.py`).
//!
//! Enforces Redlines R3 (minimum cohort disclosure thresholds) & R4 (view audit log).

use rusqlite::params;
use serde_json::{Map, Value, json};

use crate::auth::now_epoch_s;
use crate::db::Db;

pub const MIN_AGGREGATE_PERSONS: usize = 5;
pub const CANDIDATE_MIN_PERSONS: usize = 3;
pub const CANDIDATE_MIN_PROJECTS: usize = 2;
pub const MAX_PUBLIC_EVIDENCE: usize = 20;
pub const EVIDENCE_CHARS: usize = 160;
pub const MIN_FUNCTION_USAGES: usize = 8;
pub const MIN_FUNCTION_USAGE_PERSONS: usize = 3;

pub const SUPPRESSED: &str = "人数不足，按披露规则不展示";

pub fn aggregate_ok(n_persons: usize) -> bool {
    n_persons >= MIN_AGGREGATE_PERSONS
}

pub fn candidate_public(n_persons: usize, n_projects: usize) -> bool {
    n_persons >= CANDIDATE_MIN_PERSONS && n_projects >= CANDIDATE_MIN_PROJECTS
}

pub fn function_stats_ok(n_usages: usize, n_persons: usize) -> bool {
    n_usages >= MIN_FUNCTION_USAGES && n_persons >= MIN_FUNCTION_USAGE_PERSONS
}

/// Unicode character-indexed snippet extractor matching Python `disclosure.snippet`.
pub fn snippet(
    text: &str,
    start: Option<usize>,
    end: Option<usize>,
    width: usize,
) -> String {
    let cleaned = text.replace('\n', " ");
    let chars: Vec<char> = cleaned.chars().collect();
    let len = chars.len();
    match start {
        None => {
            let take = width.min(len);
            let mut s: String = chars[..take].iter().collect();
            if len > width {
                s.push('…');
            }
            s
        }
        Some(st) => {
            let en = end.unwrap_or(st).max(st);
            let span = en.saturating_sub(st);
            let half = if width > span {
                ((width - span) / 2).max(20)
            } else {
                20
            };
            let a = st.saturating_sub(half).min(len);
            let b = (en + half).min(len);
            let mut out = String::new();
            if a > 0 {
                out.push('…');
            }
            out.extend(&chars[a..b]);
            if b < len {
                out.push('…');
            }
            out
        }
    }
}

pub struct EvidenceCandidate {
    pub public: bool,
    pub text: String,
    pub char_start: Option<usize>,
    pub char_end: Option<usize>,
    pub project: Option<String>,
    pub ts: Option<i64>,
}

pub fn public_evidence(rows: &[EvidenceCandidate]) -> Vec<Value> {
    let mut out = Vec::new();
    for r in rows {
        if !r.public {
            continue;
        }
        out.push(json!({
            "text": snippet(&r.text, r.char_start, r.char_end, EVIDENCE_CHARS),
            "project": r.project,
            "ts": r.ts,
        }));
        if out.len() >= MAX_PUBLIC_EVIDENCE {
            break;
        }
    }
    out
}

fn make_suppressed_stub(r: &Value) -> Value {
    let mut stub = Map::new();
    if let Some(k) = r.get("key") {
        stub.insert("key".into(), k.clone());
    }
    if let Some(l) = r.get("label") {
        stub.insert("label".into(), l.clone());
    }
    stub.insert("suppressed".into(), json!(true));
    stub.insert("reason".into(), json!(SUPPRESSED));
    Value::Object(stub)
}

pub fn suppress_small_groups(rows: Vec<Value>, persons_key: &str) -> Vec<Value> {
    let cap = rows.len();
    disclose_and_suppress_ranked(rows, persons_key, cap)
}

/// Partition `>= MIN_AGGREGATE_PERSONS` rows first (preserving caller metric rank and
/// guaranteeing up to `limit` disclosed rows are never evicted by `<5` cohorts), then
/// append `<5` suppressed stubs sorted alphabetically by `key` so stub order never leaks
/// sensitive metric rank or bounds.
pub fn disclose_and_suppress_ranked(
    rows: Vec<Value>,
    persons_key: &str,
    limit: usize,
) -> Vec<Value> {
    if limit == 0 {
        return Vec::new();
    }
    let mut disclosed = Vec::new();
    let mut stubs = Vec::new();
    for r in rows {
        let n = r
            .get(persons_key)
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize;
        if aggregate_ok(n) {
            disclosed.push(r);
        } else {
            stubs.push(make_suppressed_stub(&r));
        }
    }
    disclosed.truncate(limit);
    stubs.sort_by(|a, b| {
        let ka = a.get("key").and_then(|v| v.as_str()).unwrap_or("");
        let kb = b.get("key").and_then(|v| v.as_str()).unwrap_or("");
        ka.cmp(kb)
    });
    if disclosed.len() < limit {
        let rem = limit - disclosed.len();
        disclosed.extend(stubs.into_iter().take(rem));
    }
    disclosed
}

pub fn log_access(
    db: &Db,
    viewer: &str,
    view: &str,
    subject: Option<&str>,
) -> Result<(), String> {
    let conn = db.connect().map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO view_access_log(viewer, subject, view, at) VALUES(?1, ?2, ?3, ?4)",
        params![viewer, subject, view, now_epoch_s()],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn access_log_for(db: &Db, subject: &str, limit: usize) -> Vec<Value> {
    let Ok(conn) = db.connect() else {
        return Vec::new();
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT viewer, view, at FROM view_access_log WHERE subject=?1 ORDER BY at DESC LIMIT ?2",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map(params![subject, limit as i64], |r| {
        Ok(json!({
            "viewer": r.get::<_, String>(0)?,
            "view": r.get::<_, String>(1)?,
            "at": r.get::<_, i64>(2)?,
        }))
    }) else {
        return Vec::new();
    };
    rows.flatten().collect()
}

pub fn rules() -> Value {
    json!({
        "min_aggregate_persons": MIN_AGGREGATE_PERSONS,
        "candidate_min_persons": CANDIDATE_MIN_PERSONS,
        "candidate_min_projects": CANDIDATE_MIN_PROJECTS,
        "max_public_evidence": MAX_PUBLIC_EVIDENCE,
        "min_function_usages": MIN_FUNCTION_USAGES,
        "min_function_usage_persons": MIN_FUNCTION_USAGE_PERSONS,
    })
}
