//! Member function profiles & semantic analysis consent (`concepts/profile.py`).

use std::collections::{BTreeMap, HashSet};

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use tcer_core::termbase::{canonical_role, role_label};

use crate::auth::now_epoch_s;
use crate::db::{Db, canonical_person};

pub const FUNCTION_SOURCES: &[&str] = &["imported", "self", "feishu", "inferred"];

pub const ROLE_LABEL_PAIRS: &[(&str, &str)] = &[
    ("art", "美术"),
    ("designer", "策划"),
    ("ux", "交互"),
    ("eng", "程序"),
    ("audio", "音频"),
    ("qa", "QA"),
];

pub fn role_labels_json() -> Value {
    let mut m = serde_json::Map::new();
    for (k, v) in ROLE_LABEL_PAIRS {
        m.insert((*k).to_string(), json!(*v));
    }
    Value::Object(m)
}

pub fn normalize_function(raw: Option<&str>) -> Option<String> {
    let s = raw?.trim();
    if s.is_empty() {
        return None;
    }
    if role_label(s).is_some() {
        return Some(s.to_string());
    }
    let low = s.to_lowercase();
    let canon = canonical_role(&low);
    if role_label(canon).is_some() {
        return Some(canon.to_string());
    }
    for (k, cn) in ROLE_LABEL_PAIRS {
        if s == *cn {
            return Some((*k).to_string());
        }
    }
    None
}

pub fn function_label(key: Option<&str>) -> &'static str {
    key.and_then(role_label).unwrap_or("未设置")
}

#[derive(Debug, Clone)]
pub struct PersonProfile {
    pub person: String,
    pub username: Option<String>,
    pub function: Option<String>,
    pub team: Option<String>,
    pub function_source: String,
    pub personal_opt_out: bool,
    pub updated_at: i64,
}

impl PersonProfile {
    pub fn to_json(&self) -> Value {
        json!({
            "person": self.person,
            "username": self.username,
            "function": self.function,
            "team": self.team,
            "function_source": self.function_source,
            "personal_opt_out": if self.personal_opt_out { 1 } else { 0 },
            "updated_at": self.updated_at,
        })
    }
}

pub fn upsert(
    db: &Db,
    person: &str,
    username: Option<&str>,
    function: Option<&str>,
    team: Option<&str>,
    source: &str,
    personal_opt_out: Option<bool>,
) -> Result<(), String> {
    if !FUNCTION_SOURCES.contains(&source) {
        return Err("function_source 非法".to_string());
    }
    let fn_clean = function.map(str::trim).filter(|s| !s.is_empty());
    let fn_key = match fn_clean {
        Some(raw_fn) => Some(
            normalize_function(Some(raw_fn))
                .ok_or_else(|| format!("未知职能：{raw_fn}"))?,
        ),
        None => None,
    };
    let uname_clean = username
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let team_clean = team
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    let now = now_epoch_s();
    let conn = db.connect().map_err(|e| e.to_string())?;
    let exists: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM person_profile WHERE person=?1",
            params![person],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;

    if exists.is_none() {
        conn.execute(
            "INSERT INTO person_profile(\
             person, username, function, team, function_source, personal_opt_out, updated_at\
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                person,
                uname_clean,
                fn_key,
                team_clean,
                source,
                if personal_opt_out.unwrap_or(false) { 1i64 } else { 0i64 },
                now,
            ],
        )
        .map_err(|e| e.to_string())?;
    } else {
        let opt_out_int: Option<i64> =
            personal_opt_out.map(|b| if b { 1 } else { 0 });
        conn.execute(
            "UPDATE person_profile SET \
             username=COALESCE(?1, username), \
             function=COALESCE(?2, function), \
             team=COALESCE(?3, team), \
             function_source=CASE WHEN ?2 IS NULL THEN function_source ELSE ?4 END, \
             personal_opt_out=COALESCE(?5, personal_opt_out), \
             updated_at=?6 WHERE person=?7",
            params![
                uname_clean,
                fn_key,
                team_clean,
                source,
                opt_out_int,
                now,
                person,
            ],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn all_profiles(db: &Db) -> BTreeMap<String, PersonProfile> {
    let mut map = BTreeMap::new();
    let Ok(conn) = db.connect() else {
        return map;
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT person, username, function, team, function_source, personal_opt_out, updated_at \
         FROM person_profile",
    ) else {
        return map;
    };
    let Ok(rows) = stmt.query_map([], |r| {
        Ok(PersonProfile {
            person: r.get(0)?,
            username: r.get(1)?,
            function: r.get(2)?,
            team: r.get(3)?,
            function_source: r.get::<_, Option<String>>(4)?.unwrap_or_else(|| "self".into()),
            personal_opt_out: r.get::<_, i64>(5).unwrap_or(0) != 0,
            updated_at: r.get::<_, i64>(6).unwrap_or(0),
        })
    }) else {
        return map;
    };
    for p in rows.flatten() {
        map.insert(p.person.clone(), p);
    }
    map
}

pub fn function_map(db: &Db, allow_inferred: bool) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (p, prof) in all_profiles(db) {
        let Some(fn_key) = prof.function.filter(|s| !s.is_empty()) else {
            continue;
        };
        if !allow_inferred && prof.function_source == "inferred" {
            continue;
        }
        out.insert(p, fn_key);
    }
    out
}

pub fn persons_of_user(db: &Db, username: &str) -> Vec<String> {
    let Ok(conn) = db.connect() else {
        return Vec::new();
    };
    let mut raws = Vec::new();
    if let Ok(mut stmt) =
        conn.prepare("SELECT DISTINCT person FROM uploads WHERE uploaded_by=?1")
    {
        if let Ok(rows) = stmt.query_map(params![username], |r| r.get::<_, Option<String>>(0)) {
            for r in rows.flatten().flatten() {
                if !r.is_empty() {
                    raws.push(r);
                }
            }
        }
    }
    let mut bound = Vec::new();
    if let Ok(mut stmt) = conn.prepare("SELECT person FROM person_profile WHERE username=?1") {
        if let Ok(rows) = stmt.query_map(params![username], |r| r.get::<_, String>(0)) {
            for r in rows.flatten() {
                bound.push(r);
            }
        }
    }
    let amap = db.get_aliases("person").unwrap_or_default();
    let fmap = db.feishu_name_map().unwrap_or_default();

    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for p in raws {
        let cp = canonical_person(Some(&p), &amap, Some(&fmap));
        if seen.insert(cp.clone()) {
            out.push(cp);
        }
    }
    for b in bound {
        if seen.insert(b.clone()) {
            out.push(b);
        }
    }
    out
}

pub fn import_csv(db: &Db, text: &str) -> Value {
    let mut ok = 0usize;
    let mut errors = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        let line_no = idx + 1;
        if line.trim().is_empty() {
            continue;
        }
        let cells = parse_csv_line(line);
        if cells.iter().all(|c| c.trim().is_empty()) {
            continue;
        }
        let person = cells.first().map(|s| s.trim()).unwrap_or("");
        let fn_raw = cells.get(1).map(|s| s.trim()).unwrap_or("");
        let team = cells.get(2).map(|s| s.trim()).unwrap_or("");
        let uname = cells.get(3).map(|s| s.trim()).unwrap_or("");
        if line_no == 1
            && matches!(
                person.to_lowercase().as_str(),
                "person" | "成员" | "姓名"
            )
        {
            continue;
        }
        if person.is_empty() {
            errors.push(format!("第 {line_no} 行：缺少成员"));
            continue;
        }
        match upsert(
            db,
            person,
            if uname.is_empty() { None } else { Some(uname) },
            if fn_raw.is_empty() { None } else { Some(fn_raw) },
            if team.is_empty() { None } else { Some(team) },
            "imported",
            None,
        ) {
            Ok(()) => ok += 1,
            Err(e) => errors.push(format!("第 {line_no} 行：{e}")),
        }
    }
    json!({
        "imported": ok,
        "errors": errors,
    })
}

fn parse_csv_line(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    cur.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' {
            in_quotes = true;
        } else if c == ',' {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out
}

pub fn consent_summary(db: &Db, username: &str) -> Value {
    let Ok(conn) = db.connect() else {
        return json!({"sessions": 0, "consented": 0, "with_text": 0});
    };
    let row = conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(semantic_consent), 0), \
         COALESCE(SUM(CASE WHEN raw_json LIKE '%\"conversation\"%' THEN 1 ELSE 0 END), 0) \
         FROM uploads WHERE kind='session' AND uploaded_by=?1",
        params![username],
        |r| {
            Ok((
                r.get::<_, i64>(0).unwrap_or(0),
                r.get::<_, i64>(1).unwrap_or(0),
                r.get::<_, i64>(2).unwrap_or(0),
            ))
        },
    );
    let (sessions, consented, with_text) = row.unwrap_or((0, 0, 0));
    json!({
        "sessions": sessions,
        "consented": consented,
        "with_text": with_text,
    })
}

pub fn set_consent(db: &Db, username: &str, on: bool) -> rusqlite::Result<usize> {
    let mut conn = db.connect()?;
    let tx = conn.transaction()?;
    let updated = tx.execute(
        "UPDATE uploads SET semantic_consent=?1 WHERE kind='session' AND uploaded_by=?2",
        params![if on { 1i64 } else { 0i64 }, username],
    )?;
    if !on {
        let mut to_scrub: Vec<(i64, String)> = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT id, raw_json FROM uploads \
                 WHERE uploaded_by=?1 AND (instr(raw_json, '\"conversation\"') > 0 OR instr(raw_json, '\"transcript\"') > 0)",
            )?;
            let rows = stmt.query_map(params![username], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?;
            for item in rows {
                let (id, raw_str) = item?;
                if let Ok(Value::Object(mut obj)) = serde_json::from_str::<Value>(&raw_str) {
                    let removed_c = obj.remove("conversation").is_some();
                    let removed_t = obj.remove("transcript").is_some();
                    if removed_c || removed_t {
                        if let Ok(cleaned) = serde_json::to_string(&Value::Object(obj)) {
                            to_scrub.push((id, cleaned));
                        }
                    }
                }
            }
        }
        for (id, cleaned) in to_scrub {
            tx.execute(
                "UPDATE uploads SET raw_json=?1 WHERE id=?2",
                params![cleaned, id],
            )?;
        }
    }
    tx.commit()?;
    Ok(updated)
}
