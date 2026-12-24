//! Concept Governance — proposals, review workflow, disputes, termbase import/export, and context packs (`concepts/governance.py`).

use std::collections::{BTreeMap, BTreeSet, HashSet};

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value, json};
use tcer_core::termbase::{TermEntry, Termbase, role_label, status_label, validate_entry_json};

use crate::auth::now_epoch_s;
use crate::concepts::{rbac, schema};
use crate::db::{Db, canonical_project, round_n};

pub const PROPOSAL_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS concept_proposal (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    slug          TEXT NOT NULL,
    action        TEXT NOT NULL,
    entry_json    TEXT NOT NULL,
    base_version  INTEGER,
    proposed_by   TEXT NOT NULL,
    reason        TEXT,
    status        TEXT NOT NULL DEFAULT 'open',
    decided_by    TEXT,
    decision_note TEXT,
    created_at    INTEGER NOT NULL,
    decided_at    INTEGER
);
CREATE INDEX IF NOT EXISTS idx_cp_status ON concept_proposal(status);
"#;

pub const DISPUTE_ALERT: usize = 3;

#[derive(Debug, Clone)]
pub enum GovError {
    BadRequest(String),
    Forbidden(String),
}

impl GovError {
    pub fn message(&self) -> &str {
        match self {
            Self::BadRequest(s) | Self::Forbidden(s) => s,
        }
    }
}

pub fn init(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(PROPOSAL_SCHEMA)
}

fn row_to_concept(r: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let entry_raw: String = r.get("entry_json")?;
    let entry: Value = serde_json::from_str(&entry_raw).unwrap_or_else(|_| json!({}));
    Ok(json!({
        "slug": r.get::<_, String>("slug")?,
        "entry": entry,
        "status": r.get::<_, String>("status")?,
        "version": r.get::<_, i64>("version")?,
        "owner": r.get::<_, Option<String>>("owner")?,
        "approved_by": r.get::<_, Option<String>>("approved_by")?,
        "approved_at": r.get::<_, Option<i64>>("approved_at")?,
        "updated_at": r.get::<_, i64>("updated_at")?,
    }))
}

pub fn list_concepts(db: &Db, include_deprecated: bool) -> Vec<Value> {
    let Ok(conn) = db.connect() else {
        return Vec::new();
    };
    let Ok(mut stmt) = conn.prepare("SELECT * FROM concept ORDER BY slug") else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], row_to_concept) else {
        return Vec::new();
    };
    rows.flatten()
        .filter(|c| {
            include_deprecated
                || c.get("status").and_then(|v| v.as_str()) != Some("deprecated")
        })
        .collect()
}

pub fn get_concept(db: &Db, slug: &str) -> Option<Value> {
    let conn = db.connect().ok()?;
    let mut stmt = conn.prepare("SELECT * FROM concept WHERE slug=?1").ok()?;
    stmt.query_row(params![slug], row_to_concept)
        .optional()
        .ok()
        .flatten()
}

pub fn history(db: &Db, slug: &str) -> Vec<Value> {
    let Ok(conn) = db.connect() else {
        return Vec::new();
    };
    let Ok(mut stmt) =
        conn.prepare("SELECT * FROM concept_history WHERE slug=?1 ORDER BY version DESC")
    else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map(params![slug], |r| {
        let entry_raw: String = r.get("entry_json")?;
        let entry: Value = serde_json::from_str(&entry_raw).unwrap_or_else(|_| json!({}));
        Ok(json!({
            "version": r.get::<_, i64>("version")?,
            "status": r.get::<_, String>("status")?,
            "changed_by": r.get::<_, String>("changed_by")?,
            "changed_at": r.get::<_, i64>("changed_at")?,
            "reason": r.get::<_, Option<String>>("reason")?,
            "entry": entry,
        }))
    }) else {
        return Vec::new();
    };
    rows.flatten().collect()
}

pub fn termbase(db: &Db, include_draft: bool) -> Termbase {
    let mut terms = Vec::new();
    for c in list_concepts(db, false) {
        let status = c.get("status").and_then(|v| v.as_str()).unwrap_or("active");
        if status == "draft" && !include_draft {
            continue;
        }
        if let Some(entry_obj) = c.get("entry").and_then(|v| v.as_object()) {
            let mut e = TermEntry::from_json_map(entry_obj);
            e.status = if status == "active" {
                "active".to_string()
            } else {
                "draft".to_string()
            };
            terms.push(e);
        }
    }
    Termbase {
        version: 1,
        terms,
        errors: Vec::new(),
    }
}

fn validate_and_normalize(entry_val: &Value) -> Result<Map<String, Value>, GovError> {
    let Some(map) = entry_val.as_object() else {
        return Err(GovError::BadRequest("条目必须为 JSON 对象".to_string()));
    };
    let errs = validate_entry_json(map, None);
    if !errs.is_empty() {
        return Err(GovError::BadRequest(errs.join("；")));
    }
    match TermEntry::from_json_map(map).to_json_value() {
        Value::Object(norm) => Ok(norm),
        _ => Err(GovError::BadRequest("条目序列化失败".to_string())),
    }
}

pub fn propose(
    db: &Db,
    user: &str,
    entry_val: &Value,
    reason: &str,
    action_opt: Option<&str>,
) -> Result<i64, GovError> {
    let mut entry = validate_and_normalize(entry_val)?;
    let slug = entry
        .get("slug")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let cur = get_concept(db, &slug);
    let action = match action_opt.filter(|s| !s.is_empty()) {
        Some(a) => a,
        None => {
            if cur.is_none() {
                "create"
            } else {
                "update"
            }
        }
    };

    if action == "create" && cur.is_some() {
        return Err(GovError::BadRequest(format!(
            "概念 {slug} 已存在，请改为修改提案"
        )));
    }
    if matches!(action, "update" | "deprecate") && cur.is_none() {
        return Err(GovError::BadRequest(format!("概念 {slug} 不存在")));
    }
    if !matches!(action, "create" | "update" | "deprecate") {
        return Err(GovError::BadRequest(format!("未知提案动作：{action}")));
    }
    if action == "deprecate" {
        if let Some(cur_entry) = cur
            .as_ref()
            .and_then(|c| c.get("entry"))
            .and_then(|v| v.as_object())
        {
            entry = cur_entry.clone();
            entry.insert("status".into(), json!("deprecated"));
        }
    }

    let blob = serde_json::to_string(&entry).unwrap_or_else(|_| "{}".to_string());
    let base_version = cur
        .as_ref()
        .and_then(|c| c.get("version"))
        .and_then(|v| v.as_i64());

    let conn = db
        .connect()
        .map_err(|e| GovError::BadRequest(e.to_string()))?;
    let dup: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM concept_proposal WHERE slug=?1 AND status='open' \
             AND action=?2 AND entry_json=?3",
            params![slug, action, blob],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| GovError::BadRequest(e.to_string()))?;
    if dup.is_some() {
        return Err(GovError::BadRequest(
            "已有内容相同的提案在等待评审".to_string(),
        ));
    }

    conn.execute(
        "INSERT INTO concept_proposal(\
         slug, action, entry_json, base_version, proposed_by, reason, created_at\
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            slug,
            action,
            blob,
            base_version,
            user,
            reason,
            now_epoch_s()
        ],
    )
    .map_err(|e| GovError::BadRequest(e.to_string()))?;

    Ok(conn.last_insert_rowid())
}

pub fn list_proposals(db: &Db, status: Option<&str>) -> Vec<Value> {
    let Ok(conn) = db.connect() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let sql = if status.is_some_and(|s| !s.is_empty()) {
        "SELECT id, slug, action, entry_json, base_version, proposed_by, reason, status, \
         decided_by, decision_note, created_at, decided_at \
         FROM concept_proposal WHERE status=?1 ORDER BY created_at DESC"
    } else {
        "SELECT id, slug, action, entry_json, base_version, proposed_by, reason, status, \
         decided_by, decision_note, created_at, decided_at \
         FROM concept_proposal ORDER BY created_at DESC"
    };
    let Ok(mut stmt) = conn.prepare(sql) else {
        return Vec::new();
    };

    let mut read_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<Value> {
        let slug: String = r.get(1)?;
        let entry_raw: String = r.get(3)?;
        let base_version: Option<i64> = r.get(4)?;
        let entry: Value = serde_json::from_str(&entry_raw).unwrap_or_else(|_| json!({}));
        Ok(json!({
            "id": r.get::<_, i64>(0)?,
            "slug": slug,
            "action": r.get::<_, String>(2)?,
            "entry": entry,
            "base_version": base_version,
            "proposed_by": r.get::<_, String>(5)?,
            "reason": r.get::<_, Option<String>>(6)?,
            "status": r.get::<_, String>(7)?,
            "decided_by": r.get::<_, Option<String>>(8)?,
            "decision_note": r.get::<_, Option<String>>(9)?,
            "created_at": r.get::<_, i64>(10)?,
            "decided_at": r.get::<_, Option<i64>>(11)?,
        }))
    };

    let raw_items: Vec<Value> = if let Some(st) = status.filter(|s| !s.is_empty()) {
        stmt.query_map(params![st], &mut read_row)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .collect()
    } else {
        stmt.query_map([], &mut read_row)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .collect()
    };

    for mut d in raw_items {
        let slug = d
            .get("slug")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let base_v = d.get("base_version").and_then(|v| v.as_i64());
        let cur = get_concept(db, &slug);
        let current_entry = cur
            .as_ref()
            .and_then(|c| c.get("entry"))
            .cloned()
            .unwrap_or(Value::Null);
        let stale = match (&cur, base_v) {
            (Some(c), Some(bv)) => c.get("version").and_then(|v| v.as_i64()) != Some(bv),
            _ => false,
        };
        if let Some(obj) = d.as_object_mut() {
            obj.insert("current".into(), current_entry);
            obj.insert("stale".into(), json!(stale));
        }
        out.push(d);
    }
    out
}

pub fn can_review(db: &Db, user: &str, proposed_by: &str) -> bool {
    rbac::has_role(db, Some(user), "reviewer") && proposed_by != user
}

pub fn decide(
    db: &Db,
    user: &str,
    proposal_id: i64,
    approve: bool,
    note: &str,
) -> Result<Value, GovError> {
    let conn = db
        .connect()
        .map_err(|e| GovError::BadRequest(e.to_string()))?;
    let row = conn
        .query_row(
            "SELECT slug, action, entry_json, base_version, proposed_by, reason, status \
             FROM concept_proposal WHERE id=?1",
            params![proposal_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, String>(6)?,
                ))
            },
        )
        .optional()
        .map_err(|e| GovError::BadRequest(e.to_string()))?;

    let Some((slug, action, entry_json, base_version, proposed_by, reason, status)) = row else {
        return Err(GovError::BadRequest("提案不存在".to_string()));
    };
    if status != "open" {
        return Err(GovError::BadRequest("提案已处理".to_string()));
    }
    if !can_review(db, user, &proposed_by) {
        return Err(GovError::Forbidden(
            "需要评审权限，且不能评审自己的提案".to_string(),
        ));
    }
    if !approve && note.trim().is_empty() {
        return Err(GovError::BadRequest("驳回必须填写理由".to_string()));
    }

    let now = now_epoch_s();
    if approve {
        let cur_v: Option<i64> = conn
            .query_row(
                "SELECT version FROM concept WHERE slug=?1",
                params![slug],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| GovError::BadRequest(e.to_string()))?;
        if let (Some(cv), Some(bv)) = (cur_v, base_version) {
            if cv != bv {
                return Err(GovError::BadRequest(
                    "该概念在提案之后已被修改，请重新提案".to_string(),
                ));
            }
        }
        let entry: Map<String, Value> = serde_json::from_str(&entry_json)
            .map_err(|e| GovError::BadRequest(format!("entry_json 解析失败：{e}")))?;
        let eff_reason = reason.filter(|s| !s.is_empty()).unwrap_or(action);
        apply_concept(&conn, &entry, &proposed_by, user, &eff_reason, now)
            .map_err(|e| GovError::BadRequest(e.to_string()))?;
        conn.execute(
            "UPDATE concept_proposal SET status='superseded', decided_at=?1 \
             WHERE slug=?2 AND status='open' AND id<>?3",
            params![now, slug, proposal_id],
        )
        .map_err(|e| GovError::BadRequest(e.to_string()))?;
    }

    conn.execute(
        "UPDATE concept_proposal SET status=?1, decided_by=?2, decision_note=?3, decided_at=?4 \
         WHERE id=?5",
        params![
            if approve { "approved" } else { "rejected" },
            user,
            note,
            now,
            proposal_id
        ],
    )
    .map_err(|e| GovError::BadRequest(e.to_string()))?;

    Ok(json!({ "ok": true }))
}

fn apply_concept(
    conn: &Connection,
    entry: &Map<String, Value>,
    changed_by: &str,
    approved_by: &str,
    reason: &str,
    now: i64,
) -> rusqlite::Result<()> {
    let slug = entry.get("slug").and_then(|v| v.as_str()).unwrap_or("");
    let status = entry
        .get("status")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("active");
    let owner = entry
        .get("owner")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty());
    let cur_v: Option<i64> = conn
        .query_row(
            "SELECT version FROM concept WHERE slug=?1",
            params![slug],
            |r| r.get(0),
        )
        .optional()?;
    let version = cur_v.map_or(1, |v| v + 1);
    let blob = serde_json::to_string(entry).unwrap_or_else(|_| "{}".to_string());

    conn.execute(
        "INSERT INTO concept(\
         slug, entry_json, status, version, owner, created_by, approved_by, approved_at, updated_at\
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
         ON CONFLICT(slug) DO UPDATE SET \
         entry_json=excluded.entry_json, status=excluded.status, version=excluded.version, \
         owner=excluded.owner, approved_by=excluded.approved_by, \
         approved_at=excluded.approved_at, updated_at=excluded.updated_at",
        params![
            slug,
            blob,
            status,
            version,
            owner,
            changed_by,
            approved_by,
            now,
            now
        ],
    )?;
    conn.execute(
        "INSERT INTO concept_history(\
         slug, version, entry_json, status, changed_by, changed_at, reason\
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![slug, version, blob, status, changed_by, now, reason],
    )?;
    schema::bump_lexicon_version(conn)?;
    Ok(())
}

pub fn import_termbase(
    db: &Db,
    user: &str,
    data: &Value,
    apply: bool,
    dry_run: bool,
    reason: &str,
) -> Result<Value, GovError> {
    let terms_opt = if let Some(obj) = data.as_object() {
        obj.get("terms").and_then(|v| v.as_array())
    } else {
        data.as_array()
    };
    let Some(terms) = terms_opt else {
        return Err(GovError::BadRequest("缺少 terms 列表".to_string()));
    };
    if apply && !rbac::has_role(db, Some(user), "admin") {
        return Err(GovError::Forbidden("直接入库需要管理员权限".to_string()));
    }

    let mut proposed = 0usize;
    let mut applied = 0usize;
    let mut unchanged = 0usize;
    let mut diffs = Vec::new();
    let mut errors = Vec::new();

    for (idx, raw) in terms.iter().enumerate() {
        let i = idx + 1;
        let entry = match validate_and_normalize(raw) {
            Ok(e) => e,
            Err(err) => {
                let raw_slug = raw
                    .as_object()
                    .and_then(|m| m.get("slug"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                errors.push(format!("#{i} {raw_slug}：{}", err.message()));
                continue;
            }
        };
        let slug = entry
            .get("slug")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let cur = get_concept(db, &slug);
        if let Some(cur_entry) = cur
            .as_ref()
            .and_then(|c| c.get("entry"))
            .and_then(|v| v.as_object())
        {
            if cur_entry == &entry {
                unchanged += 1;
                continue;
            }
        }

        let action = if cur.is_none() { "create" } else { "update" };
        let changed_fields: Vec<String> = if let Some(cur_entry) = cur
            .as_ref()
            .and_then(|c| c.get("entry"))
            .and_then(|v| v.as_object())
        {
            let mut all_keys: BTreeSet<&String> = entry.keys().chain(cur_entry.keys()).collect();
            let mut ch = Vec::new();
            for k in std::mem::take(&mut all_keys) {
                if entry.get(k) != cur_entry.get(k) {
                    ch.push(k.clone());
                }
            }
            ch
        } else {
            let mut ks: Vec<String> = entry.keys().cloned().collect();
            ks.sort();
            ks
        };

        let label = entry
            .get("pref_label")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&slug)
            .to_string();

        diffs.push(json!({
            "slug": slug,
            "label": label,
            "action": action,
            "changed_fields": changed_fields,
        }));

        if dry_run {
            if apply {
                applied += 1;
            } else {
                proposed += 1;
            }
            continue;
        }

        if apply {
            let conn = db
                .connect()
                .map_err(|e| GovError::BadRequest(e.to_string()))?;
            apply_concept(&conn, &entry, user, user, reason, now_epoch_s())
                .map_err(|e| GovError::BadRequest(e.to_string()))?;
            applied += 1;
        } else {
            match propose(db, user, &Value::Object(entry), reason, None) {
                Ok(_) => proposed += 1,
                Err(e) => {
                    if e.message().contains("已有内容相同的提案") {
                        unchanged += 1;
                    } else {
                        errors.push(format!("#{i} {slug}：{}", e.message()));
                    }
                }
            }
        }
    }

    Ok(json!({
        "proposed": proposed,
        "applied": applied,
        "unchanged": unchanged,
        "diffs": diffs,
        "errors": errors,
    }))
}

pub fn export_termbase(db: &Db, include_draft: bool) -> Value {
    let lex_v = db
        .connect()
        .ok()
        .and_then(|conn| schema::lexicon_version(&conn).ok())
        .unwrap_or(1);
    let mut terms = Vec::new();
    let mut versions = Map::new();

    for c in list_concepts(db, true) {
        let status = c.get("status").and_then(|v| v.as_str()).unwrap_or("draft");
        if status == "draft" && !include_draft {
            continue;
        }
        let slug = c
            .get("slug")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let ver = c.get("version").and_then(|v| v.as_i64()).unwrap_or(1);
        if let Some(mut entry) = c.get("entry").and_then(|v| v.as_object()).cloned() {
            let norm_status = if status_label(status).is_some() {
                status
            } else {
                "draft"
            };
            entry.insert("status".into(), json!(norm_status));
            terms.push(Value::Object(entry));
            versions.insert(slug, json!(ver));
        }
    }

    json!({
        "version": 1,
        "lexicon_version": lex_v,
        "exported_at": now_epoch_s(),
        "concept_versions": versions,
        "terms": terms,
    })
}

pub fn raise_dispute(db: &Db, user: &str, slug: &str, body: &str) -> Result<i64, GovError> {
    if get_concept(db, slug).is_none() {
        return Err(GovError::BadRequest("概念不存在".to_string()));
    }
    let clean_body = body.trim();
    if clean_body.is_empty() {
        return Err(GovError::BadRequest(
            "请说明你认为基线哪里有问题".to_string(),
        ));
    }
    let conn = db
        .connect()
        .map_err(|e| GovError::BadRequest(e.to_string()))?;
    conn.execute(
        "INSERT INTO concept_dispute(slug, raised_by, body, created_at) VALUES(?1, ?2, ?3, ?4)",
        params![slug, user, clean_body, now_epoch_s()],
    )
    .map_err(|e| GovError::BadRequest(e.to_string()))?;
    Ok(conn.last_insert_rowid())
}

pub fn list_disputes(
    db: &Db,
    slug: Option<&str>,
    status: Option<&str>,
    raised_by: Option<&str>,
) -> Vec<Value> {
    let Ok(conn) = db.connect() else {
        return Vec::new();
    };
    let mut stmt = match conn.prepare(
        "SELECT id, slug, raised_by, body, status, reply, resolved_by, created_at, resolved_at \
         FROM concept_dispute ORDER BY created_at DESC",
    ) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    let Ok(rows) = stmt.query_map([], |r| {
        Ok(json!({
            "id": r.get::<_, i64>(0)?,
            "slug": r.get::<_, String>(1)?,
            "raised_by": r.get::<_, String>(2)?,
            "body": r.get::<_, String>(3)?,
            "status": r.get::<_, String>(4)?,
            "reply": r.get::<_, Option<String>>(5)?,
            "resolved_by": r.get::<_, Option<String>>(6)?,
            "created_at": r.get::<_, i64>(7)?,
            "resolved_at": r.get::<_, Option<i64>>(8)?,
        }))
    }) else {
        return Vec::new();
    };

    let slug_f = slug.filter(|s| !s.is_empty());
    let status_f = status.filter(|s| !s.is_empty());
    let raised_f = raised_by.filter(|s| !s.is_empty());

    rows.flatten()
        .filter(|d| {
            if let Some(sf) = slug_f {
                if d.get("slug").and_then(|v| v.as_str()) != Some(sf) {
                    return false;
                }
            }
            if let Some(stf) = status_f {
                if d.get("status").and_then(|v| v.as_str()) != Some(stf) {
                    return false;
                }
            }
            if let Some(rf) = raised_f {
                if d.get("raised_by").and_then(|v| v.as_str()) != Some(rf) {
                    return false;
                }
            }
            true
        })
        .collect()
}

pub fn resolve_dispute(
    db: &Db,
    user: &str,
    dispute_id: i64,
    accept: bool,
    reply: &str,
    append_misconception: Option<&Value>,
) -> Result<Option<i64>, GovError> {
    let conn = db
        .connect()
        .map_err(|e| GovError::BadRequest(e.to_string()))?;
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT slug, status FROM concept_dispute WHERE id=?1",
            params![dispute_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| GovError::BadRequest(e.to_string()))?;

    let Some((slug, status)) = row else {
        return Err(GovError::BadRequest("质疑不存在".to_string()));
    };
    if status != "open" {
        return Err(GovError::BadRequest("质疑已处理".to_string()));
    }

    let owner: Option<String> = conn
        .query_row(
            "SELECT owner FROM concept WHERE slug=?1",
            params![slug],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()
        .map_err(|e| GovError::BadRequest(e.to_string()))?
        .flatten();

    let roles = rbac::roles_of(db, Some(user));
    let is_owner = owner.as_deref() == Some(user);
    if !(is_owner || roles.contains("reviewer") || roles.contains("concept_owner")) {
        return Err(GovError::Forbidden(
            "需要概念负责人或评审权限".to_string(),
        ));
    }
    let clean_reply = reply.trim();
    if clean_reply.is_empty() {
        return Err(GovError::BadRequest(
            "处理质疑必须回复（驳回须说明理由）".to_string(),
        ));
    }

    conn.execute(
        "UPDATE concept_dispute SET status=?1, reply=?2, resolved_by=?3, resolved_at=?4 WHERE id=?5",
        params![
            if accept { "accepted" } else { "rejected" },
            clean_reply,
            user,
            now_epoch_s(),
            dispute_id
        ],
    )
    .map_err(|e| GovError::BadRequest(e.to_string()))?;
    drop(conn);

    let mut prop_id = None;
    if let (Some(cur), Some(misc_obj)) = (
        get_concept(db, &slug),
        append_misconception.and_then(|v| v.as_object()),
    ) {
        let wrong = misc_obj
            .get("wrong")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if !wrong.is_empty() {
            if let Some(mut new_entry) = cur.get("entry").and_then(|v| v.as_object()).cloned() {
                let mut miscs = new_entry
                    .get("misconceptions")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                let actual = misc_obj
                    .get("actual")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(clean_reply);
                let role_str = misc_obj
                    .get("role")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                miscs.push(json!({
                    "role": role_str,
                    "wrong": wrong,
                    "actual": actual,
                }));
                new_entry.insert("misconceptions".into(), Value::Array(miscs));
                if let Ok(pid) = propose(
                    db,
                    user,
                    &Value::Object(new_entry),
                    &format!("补充质疑 #{dispute_id} 澄清边界"),
                    None,
                ) {
                    prop_id = Some(pid);
                }
            }
        }
    }

    Ok(prop_id)
}

pub fn health(db: &Db) -> Value {
    let concepts = list_concepts(db, true);
    let open_props = list_proposals(db, Some("open"));
    let disputes = list_disputes(db, None, Some("open"), None);

    let mut by_slug: BTreeMap<String, usize> = BTreeMap::new();
    let mut oldest: Option<i64> = None;
    for d in &disputes {
        if let Some(s) = d.get("slug").and_then(|v| v.as_str()) {
            *by_slug.entry(s.to_string()).or_insert(0) += 1;
        }
        if let Some(ts) = d.get("created_at").and_then(|v| v.as_i64()) {
            oldest = Some(oldest.map_or(ts, |cur| cur.min(ts)));
        }
    }

    let n_active = concepts
        .iter()
        .filter(|c| c.get("status").and_then(|v| v.as_str()) == Some("active"))
        .count();
    let n_draft = concepts
        .iter()
        .filter(|c| c.get("status").and_then(|v| v.as_str()) == Some("draft"))
        .count();
    let n_deprecated = concepts
        .iter()
        .filter(|c| c.get("status").and_then(|v| v.as_str()) == Some("deprecated"))
        .count();

    let mut no_owner: Vec<String> = concepts
        .iter()
        .filter(|c| {
            c.get("status").and_then(|v| v.as_str()) != Some("deprecated")
                && c.get("owner")
                    .and_then(|v| v.as_str())
                    .map_or(true, |s| s.is_empty())
        })
        .filter_map(|c| c.get("slug").and_then(|v| v.as_str()).map(ToString::to_string))
        .collect();
    no_owner.sort();

    let mut no_definition: Vec<String> = concepts
        .iter()
        .filter(|c| {
            c.get("status").and_then(|v| v.as_str()) != Some("deprecated")
                && c.pointer("/entry/definition")
                    .and_then(|v| v.as_str())
                    .map_or(true, |s| s.is_empty())
        })
        .filter_map(|c| c.get("slug").and_then(|v| v.as_str()).map(ToString::to_string))
        .collect();
    no_definition.sort();

    let oldest_days = oldest.map(|ts| round_n(((now_epoch_s() - ts) as f64) / 86_400.0, 1));
    let hot_disputes: Vec<String> = by_slug
        .into_iter()
        .filter_map(|(s, n)| if n >= DISPUTE_ALERT { Some(s) } else { None })
        .collect();

    json!({
        "n_concepts": concepts.len(),
        "n_active": n_active,
        "n_draft": n_draft,
        "n_deprecated": n_deprecated,
        "no_owner": no_owner,
        "no_definition": no_definition,
        "open_proposals": open_props.len(),
        "open_disputes": disputes.len(),
        "oldest_dispute_days": oldest_days,
        "hot_disputes": hot_disputes,
    })
}

fn project_relevant_slugs(db: &Db, project: &str) -> HashSet<String> {
    let mut set = HashSet::new();
    let Ok(conn) = db.connect() else {
        return set;
    };
    if let Ok(mut stmt) = conn.prepare(
        "SELECT DISTINCT tu.term_slug FROM term_usage tu \
         JOIN utterance uu ON uu.id=tu.utterance_id WHERE uu.project=?1",
    ) {
        if let Ok(rows) = stmt.query_map(params![project], |r| r.get::<_, String>(0)) {
            set.extend(rows.flatten());
        }
    }
    if let Ok(mut stmt) =
        conn.prepare("SELECT DISTINCT term_slug FROM misread_event WHERE project=?1")
    {
        if let Ok(rows) = stmt.query_map(params![project], |r| r.get::<_, String>(0)) {
            set.extend(rows.flatten());
        }
    }
    set
}

fn norm_ctx_mode(mode: Option<&str>) -> &'static str {
    if mode.is_some_and(|m| m.eq_ignore_ascii_case("full")) {
        "full"
    } else {
        "compact"
    }
}

pub fn context_pack(
    db: &Db,
    slugs: Option<&[String]>,
    project: Option<&str>,
    mode: Option<&str>,
    title: &str,
) -> Value {
    let m = norm_ctx_mode(mode);
    let active_all: Vec<Value> = list_concepts(db, false)
        .into_iter()
        .filter(|c| c.get("status").and_then(|v| v.as_str()) == Some("active"))
        .collect();

    let proj_clean = project.map(str::trim).filter(|s| !s.is_empty());
    let included: Vec<Value> = if let Some(sl) = slugs.filter(|s| !s.is_empty()) {
        let mut seen = HashSet::new();
        let by_slug: BTreeMap<String, Value> = active_all
            .into_iter()
            .filter_map(|c| {
                let s = c
                    .get("slug")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string)?;
                Some((s, c))
            })
            .collect();
        let mut list = Vec::new();
        for s in sl {
            if seen.insert(s) {
                if let Some(c) = by_slug.get(s) {
                    list.push(c.clone());
                }
            }
        }
        list
    } else if let Some(proj) = proj_clean {
        let amap = db.get_aliases("project").unwrap_or_default();
        let canon_proj = canonical_project(Some(proj), &amap);
        let rel = project_relevant_slugs(db, &canon_proj);
        if rel.is_empty() {
            active_all
        } else {
            active_all
                .into_iter()
                .filter(|c| {
                    c.get("slug")
                        .and_then(|v| v.as_str())
                        .is_some_and(|s| rel.contains(s))
                })
                .collect()
        }
    } else {
        active_all
    };

    let hdr = match proj_clean {
        Some(p) => format!("## {title}（{p}）"),
        None => format!("## {title}"),
    };
    let mut lines = vec![
        hdr,
        String::new(),
        "以下术语在本团队有特定含义。请统一使用加粗的标准名，避免同义词混用；遇到边界情况按这里的反例理解，拿不准时先确认，不要按通用含义猜。".to_string(),
        String::new(),
    ];

    let mut included_slugs = Vec::new();
    for c in &included {
        if let Some(s) = c.get("slug").and_then(|v| v.as_str()) {
            included_slugs.push(s.to_string());
        }
        let Some(e) = c.get("entry").and_then(|v| v.as_object()) else {
            continue;
        };
        let pref = e
            .get("pref_label")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let mut head = format!("- **{pref}**");
        if let Some(en) = e
            .get("term_en")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            head.push_str(&format!("（{en}）"));
        }
        if let Some(def) = e
            .get("definition")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            head.push_str(&format!("：{def}"));
        }
        lines.push(head);

        if let Some(alts) = e.get("alt_labels").and_then(|v| v.as_array()) {
            let alt_strs: Vec<&str> = alts
                .iter()
                .filter_map(|x| x.as_str())
                .filter(|s| !s.is_empty())
                .collect();
            if !alt_strs.is_empty() {
                lines.push(format!(
                    "  - 同义叫法（统一用「{pref}」）：{}",
                    alt_strs.join("、")
                ));
            }
        }
        if m == "full" {
            if let Some(rends) = e.get("renderings").and_then(|v| v.as_object()) {
                let mut sorted_rends: Vec<(&String, &str)> = rends
                    .iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k, s)))
                    .collect();
                sorted_rends.sort_by_key(|(k, _)| *k);
                for (rk, text) in sorted_rends {
                    let rl = role_label(rk).unwrap_or(rk.as_str());
                    lines.push(format!("  - {rl}口中：{text}"));
                }
            }
        }
        if let Some(miscs) = e.get("misconceptions").and_then(|v| v.as_array()) {
            for misc in miscs {
                if let Some(mobj) = misc.as_object() {
                    let wrong = mobj
                        .get("wrong")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let actual = mobj
                        .get("actual")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let mut line = format!("  - 不是：{wrong}");
                    if !actual.is_empty() {
                        line.push_str(&format!("（实际是：{actual}）"));
                    }
                    lines.push(line);
                }
            }
        }
    }

    if included.is_empty() {
        lines.push("（暂无符合条件的已批准术语）".to_string());
    }

    let markdown = format!("{}\n", lines.join("\n").trim_end());
    json!({
        "markdown": markdown,
        "included_slugs": included_slugs,
        "mode": m,
    })
}

pub fn record_intervention(
    db: &Db,
    user: &str,
    project: &str,
    slugs: &[String],
    mode: Option<&str>,
    effective_ts: Option<i64>,
    note: &str,
) -> Result<i64, GovError> {
    let trimmed_proj = project.trim();
    if trimmed_proj.is_empty() {
        return Err(GovError::BadRequest("请指定目标项目名称".to_string()));
    }
    let amap = db.get_aliases("project").unwrap_or_default();
    let proj = canonical_project(Some(trimmed_proj), &amap);

    let mut seen = HashSet::new();
    let mut clean_slugs = Vec::new();
    for s in slugs {
        let st = s.trim();
        if !st.is_empty() && seen.insert(st.to_string()) {
            clean_slugs.push(st.to_string());
        }
    }
    if clean_slugs.is_empty() {
        return Err(GovError::BadRequest(
            "至少包含一个已批准概念".to_string(),
        ));
    }

    let now = now_epoch_s();
    let eff = effective_ts.filter(|&t| t != 0).unwrap_or(now);
    let m = norm_ctx_mode(mode);
    let slugs_json = serde_json::to_string(&clean_slugs).unwrap_or_else(|_| "[]".to_string());

    let conn = db
        .connect()
        .map_err(|e| GovError::BadRequest(e.to_string()))?;
    conn.execute(
        "INSERT INTO context_intervention(\
         project, mode, slugs_json, effective_ts, source, actor, note, created_at\
         ) VALUES (?1, ?2, ?3, ?4, 'manual', ?5, ?6, ?7)",
        params![proj, m, slugs_json, eff, user, note.trim(), now],
    )
    .map_err(|e| GovError::BadRequest(e.to_string()))?;
    Ok(conn.last_insert_rowid())
}

pub fn list_interventions(db: &Db, project: Option<&str>) -> Vec<Value> {
    let Ok(conn) = db.connect() else {
        return Vec::new();
    };
    let proj_clean = project.map(str::trim).filter(|s| !s.is_empty());
    let read_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<Value> {
        let slugs_raw: String = r.get("slugs_json")?;
        let slugs: Value = serde_json::from_str(&slugs_raw).unwrap_or_else(|_| json!([]));
        Ok(json!({
            "id": r.get::<_, i64>("id")?,
            "project": r.get::<_, String>("project")?,
            "mode": r.get::<_, String>("mode")?,
            "slugs": slugs,
            "effective_ts": r.get::<_, i64>("effective_ts")?,
            "source": r.get::<_, String>("source")?,
            "actor": r.get::<_, String>("actor")?,
            "note": r.get::<_, Option<String>>("note")?,
            "created_at": r.get::<_, i64>("created_at")?,
        }))
    };

    if let Some(p_raw) = proj_clean {
        let amap = db.get_aliases("project").unwrap_or_default();
        let p = canonical_project(Some(p_raw), &amap);
        let Ok(mut stmt) = conn.prepare(
            "SELECT * FROM context_intervention WHERE project=?1 ORDER BY effective_ts DESC",
        ) else {
            return Vec::new();
        };
        stmt.query_map(params![p], read_row)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .collect()
    } else {
        let Ok(mut stmt) = conn.prepare(
            "SELECT * FROM context_intervention ORDER BY effective_ts DESC LIMIT 100",
        ) else {
            return Vec::new();
        };
        stmt.query_map([], read_row)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .collect()
    }
}
