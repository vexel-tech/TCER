//! Concept Alignment HTTP route dispatcher (`concepts/api.py`, prefix `/api/concepts/`).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use once_cell::sync::Lazy;
use regex::Regex;
use rusqlite::{OptionalExtension, params};
use serde_json::{Map, Value, json};

use crate::auth::now_epoch_s;
use crate::concepts::governance::GovError;
use crate::concepts::pipeline::ConceptPipeline;
use crate::concepts::{disclosure, governance, profile, rbac, views};
use crate::db::Db;

pub const MAX_DOC_CHARS: usize = 2_000_000;

pub const DOC_KIND_PAIRS: &[(&str, &str)] = &[
    ("glossary", "术语表"),
    ("wiki", "Wiki"),
    ("prd", "需求文档"),
    ("onboarding", "入职文档"),
    ("im", "协作聊天导出"),
    ("other", "其他"),
];

static STOPWORD_SPLIT_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"[\s,，、]+").unwrap());

pub fn doc_kinds_json() -> Value {
    let mut m = Map::new();
    for (k, v) in DOC_KIND_PAIRS {
        m.insert((*k).to_string(), json!(*v));
    }
    Value::Object(m)
}

#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: u16,
    pub message: String,
}

impl ApiError {
    pub fn bad_request(msg: impl Into<String>) -> Self {
        Self {
            status: 400,
            message: msg.into(),
        }
    }

    pub fn forbidden(msg: impl Into<String>) -> Self {
        Self {
            status: 403,
            message: msg.into(),
        }
    }

    pub fn not_found(msg: impl Into<String>) -> Self {
        Self {
            status: 404,
            message: msg.into(),
        }
    }

    pub fn internal(msg: impl Into<String>) -> Self {
        Self {
            status: 500,
            message: msg.into(),
        }
    }
}

impl From<GovError> for ApiError {
    fn from(e: GovError) -> Self {
        match e {
            GovError::BadRequest(s) => Self::bad_request(s),
            GovError::Forbidden(s) => Self::forbidden(s),
        }
    }
}

fn need_role(db: &Db, user: &str, role: &str) -> Result<(), ApiError> {
    if !rbac::has_role(db, Some(user), role) {
        let lbl = rbac::role_label(role).unwrap_or(role);
        return Err(ApiError::forbidden(format!("需要「{lbl}」权限")));
    }
    Ok(())
}

fn qs_one<'a>(qs: &'a HashMap<String, Vec<String>>, key: &str) -> Option<&'a str> {
    qs.get(key)
        .and_then(|v| v.first())
        .map(String::as_str)
        .filter(|s| !s.is_empty())
}

pub fn handle_get(
    db: &Db,
    pipeline: &Arc<ConceptPipeline>,
    sub: &str,
    qs: &HashMap<String, Vec<String>>,
    user: &str,
) -> Result<Value, ApiError> {
    let sub = if sub.is_empty() { "/" } else { sub };
    match sub {
        "/me" => {
            let subject = qs_one(qs, "as").unwrap_or(user);
            if !rbac::can_view_personal(db, Some(user), subject) {
                return Err(ApiError::forbidden("个人视图仅本人或本人授权的账号可见"));
            }
            if subject != user {
                disclosure::log_access(db, user, "personal", Some(subject))
                    .map_err(ApiError::internal)?;
            }
            let mut data = views::personal(db, subject);
            if let Some(obj) = data.as_object_mut() {
                obj.insert("viewing_as_grantee".into(), json!(subject != user));
            }
            Ok(data)
        }
        "/whoami" => {
            let roles: Vec<String> = rbac::roles_of(db, Some(user)).into_iter().collect();
            Ok(json!({
                "username": user,
                "roles": roles,
                "role_labels": rbac::role_labels_json(),
                "granted_by": rbac::granted_to(db, user),
                "functions": profile::role_labels_json(),
                "doc_kinds": doc_kinds_json(),
            }))
        }
        "/org" => Ok(views::org_overview(db)),
        "/concept" => {
            let slug = qs_one(qs, "slug").unwrap_or("");
            views::concept_detail(db, slug)
                .ok_or_else(|| ApiError::not_found("概念不存在"))
        }
        "/diagnosis" => {
            need_role(db, user, "manager")?;
            disclosure::log_access(db, user, "diagnosis", None)
                .map_err(ApiError::internal)?;
            Ok(views::diagnosis(db))
        }
        "/proposals" => {
            let status = qs_one(qs, "status").unwrap_or("open");
            let status_opt = if status == "all" { None } else { Some(status) };
            Ok(json!({
                "proposals": governance::list_proposals(db, status_opt),
                "can_review": rbac::has_role(db, Some(user), "reviewer"),
            }))
        }
        "/disputes" => Ok(json!({
            "disputes": governance::list_disputes(
                db,
                qs_one(qs, "slug"),
                qs_one(qs, "status"),
                None,
            ),
        })),
        "/termbase/export" => {
            let include_draft = qs_one(qs, "draft") == Some("1");
            Ok(governance::export_termbase(db, include_draft))
        }
        "/context" => {
            let slugs: Vec<String> = qs_one(qs, "slugs")
                .unwrap_or("")
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .collect();
            let slugs_opt = if slugs.is_empty() {
                None
            } else {
                Some(slugs.as_slice())
            };
            let project = qs_one(qs, "project");
            let mode = qs_one(qs, "mode").unwrap_or("compact");
            Ok(governance::context_pack(
                db,
                slugs_opt,
                project,
                Some(mode),
                "团队术语",
            ))
        }
        "/context/interventions" => {
            let proj = qs_one(qs, "project");
            let items = governance::list_interventions(db, proj);
            let effects = if rbac::has_role(db, Some(user), "manager") {
                disclosure::log_access(db, user, "context_interventions", proj)
                    .map_err(ApiError::internal)?;
                views::context_intervention_effects(db, proj, true)
            } else {
                Vec::new()
            };
            Ok(json!({
                "interventions": items,
                "effects": effects,
            }))
        }
        "/profiles" => {
            need_role(db, user, "admin")?;
            disclosure::log_access(db, user, "profiles", None)
                .map_err(ApiError::internal)?;
            let profiles: Vec<Value> = profile::all_profiles(db)
                .values()
                .map(|p| p.to_json())
                .collect();
            let known_persons = db
                .distinct_values()
                .ok()
                .and_then(|v| v.get("persons").cloned())
                .unwrap_or_else(|| json!([]));
            Ok(json!({
                "profiles": profiles,
                "known_persons": known_persons,
                "functions": profile::role_labels_json(),
            }))
        }
        "/roles" => {
            need_role(db, user, "admin")?;
            disclosure::log_access(db, user, "roles", None)
                .map_err(ApiError::internal)?;
            let users = rbac::list_role_assignments(db).unwrap_or_default();
            Ok(json!({
                "users": users,
                "roles": rbac::role_labels_json(),
            }))
        }
        "/documents" => Ok(json!({
            "documents": list_documents(db, user),
            "kinds": doc_kinds_json(),
        })),
        "/members" => {
            need_role(db, user, "admin")?;
            disclosure::log_access(db, user, "members", None)
                .map_err(ApiError::internal)?;
            Ok(members_payload(db))
        }
        "/stopwords" => {
            need_role(db, user, "admin")?;
            disclosure::log_access(db, user, "stopwords", None)
                .map_err(ApiError::internal)?;
            let mut words = Vec::new();
            if let Ok(conn) = db.connect() {
                if let Ok(mut stmt) =
                    conn.prepare("SELECT word, added_by FROM lexicon_stopword ORDER BY word")
                {
                    if let Ok(rows) = stmt.query_map([], |r| {
                        Ok(json!({
                            "word": r.get::<_, String>(0)?,
                            "added_by": r.get::<_, String>(1)?,
                        }))
                    }) {
                        words.extend(rows.flatten());
                    }
                }
            }
            Ok(json!({ "words": words }))
        }
        "/status" => {
            let mut st = pipeline.status(db);
            if let Some(obj) = st.as_object_mut() {
                obj.insert("rules".into(), disclosure::rules());
            }
            Ok(st)
        }
        _ => Err(ApiError::not_found("not found")),
    }
}

pub fn handle_post(
    db: &Db,
    pipeline: &Arc<ConceptPipeline>,
    sub: &str,
    body: &Map<String, Value>,
    user: &str,
) -> Result<Value, ApiError> {
    match sub {
        "/propose" => {
            let empty_entry = json!({});
            let entry = body.get("entry").unwrap_or(&empty_entry);
            let reason = body.get("reason").and_then(|v| v.as_str()).unwrap_or("");
            let action = body.get("action").and_then(|v| v.as_str());
            let pid = governance::propose(db, user, entry, reason, action)?;
            Ok(json!({ "ok": true, "id": pid }))
        }
        "/decide" => {
            let id = req_i64(body, "id")?;
            let approve = body
                .get("approve")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let note = body.get("note").and_then(|v| v.as_str()).unwrap_or("");
            governance::decide(db, user, id, approve, note)?;
            pipeline.schedule(db.clone());
            Ok(json!({ "ok": true }))
        }
        "/dispute" => {
            let slug = body.get("slug").and_then(|v| v.as_str()).unwrap_or("");
            let text = body.get("body").and_then(|v| v.as_str()).unwrap_or("");
            let did = governance::raise_dispute(db, user, slug, text)?;
            Ok(json!({ "ok": true, "id": did }))
        }
        "/dispute/resolve" => {
            let id = req_i64(body, "id")?;
            let accept = body
                .get("accept")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let reply = body.get("reply").and_then(|v| v.as_str()).unwrap_or("");
            let append_misc = body.get("append_misconception");
            let prop_id =
                governance::resolve_dispute(db, user, id, accept, reply, append_misc)?;
            Ok(json!({ "ok": true, "proposal_id": prop_id }))
        }
        "/context/intervene" => {
            let project = body.get("project").and_then(|v| v.as_str()).unwrap_or("");
            let slugs: Vec<String> = body
                .get("slugs")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let mode = body.get("mode").and_then(|v| v.as_str());
            let eff_ts = opt_i64(body, "effective_ts");
            let note = body.get("note").and_then(|v| v.as_str()).unwrap_or("");
            let iid =
                governance::record_intervention(db, user, project, &slugs, mode, eff_ts, note)?;
            Ok(json!({ "ok": true, "id": iid }))
        }
        "/termbase/import" => {
            let empty_tb = json!({});
            let tb_val = body.get("termbase").unwrap_or(&empty_tb);
            let apply = body.get("apply").and_then(|v| v.as_bool()).unwrap_or(false);
            let dry_run = body
                .get("dry_run")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let reason = body
                .get("reason")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("导入术语库");
            let res = governance::import_termbase(db, user, tb_val, apply, dry_run, reason)?;
            if res.get("applied").and_then(|v| v.as_u64()).unwrap_or(0) > 0 && !dry_run {
                pipeline.schedule(db.clone());
            }
            Ok(res)
        }
        "/candidate" => candidate_action(db, user, body),
        "/consent" => {
            let on = body.get("on").and_then(|v| v.as_bool()).unwrap_or(false);
            let n = profile::set_consent(db, user, on)
                .map_err(|e| ApiError::bad_request(e.to_string()))?;
            if !on {
                let stats = pipeline.rebuild(db, false).map_err(ApiError::internal)?;
                let purged = stats.get("purged").and_then(|v| v.as_u64()).unwrap_or(0);
                Ok(json!({ "ok": true, "updated": n, "purged": purged }))
            } else {
                pipeline.schedule(db.clone());
                Ok(json!({ "ok": true, "updated": n }))
            }
        }
        "/my-profile" => {
            let persons = profile::persons_of_user(db, user);
            let target = body
                .get("person")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| persons.first().map(String::as_str).unwrap_or(user));
            if !persons.iter().any(|p| p == target) && target != user {
                return Err(ApiError::forbidden("只能设置自己的档案"));
            }
            let function = body.get("function").and_then(|v| v.as_str());
            let team = body.get("team").and_then(|v| v.as_str());
            let opt_out = body.get("personal_opt_out").and_then(|v| v.as_bool());
            profile::upsert(db, target, Some(user), function, team, "self", opt_out)
                .map_err(ApiError::bad_request)?;
            Ok(json!({ "ok": true }))
        }
        "/grant" => {
            let grantee = body.get("grantee").and_then(|v| v.as_str()).unwrap_or("");
            let is_revoke = body
                .get("revoke")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if is_revoke {
                rbac::revoke(db, user, grantee).map_err(ApiError::bad_request)?;
            } else {
                rbac::grant(db, user, grantee).map_err(ApiError::bad_request)?;
            }
            Ok(json!({ "ok": true, "grants": rbac::grants_of(db, user) }))
        }
        "/profiles/import" => {
            need_role(db, user, "admin")?;
            let csv_text = body.get("csv").and_then(|v| v.as_str()).unwrap_or("");
            Ok(profile::import_csv(db, csv_text))
        }
        "/profiles/set" => {
            need_role(db, user, "admin")?;
            let person = body
                .get("person")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| ApiError::bad_request("参数缺失或格式错误：person"))?;
            let function = body.get("function").and_then(|v| v.as_str());
            let team = body.get("team").and_then(|v| v.as_str());
            let uname = body.get("username").and_then(|v| v.as_str());
            profile::upsert(db, person, uname, function, team, "imported", None)
                .map_err(ApiError::bad_request)?;
            Ok(json!({ "ok": true }))
        }
        "/roles" => {
            need_role(db, user, "admin")?;
            let uname = body
                .get("username")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| ApiError::bad_request("参数缺失或格式错误：username"))?;
            let roles: Vec<String> = body
                .get("roles")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default();
            rbac::set_roles(db, uname, &roles).map_err(ApiError::bad_request)?;
            Ok(json!({ "ok": true }))
        }
        "/documents" => add_document(db, pipeline, user, body),
        "/documents/delete" => {
            let did = req_i64(body, "id")?;
            delete_document(db, pipeline, user, did)
        }
        "/stopwords" => {
            need_role(db, user, "admin")?;
            let add_raw = body.get("add").and_then(|v| v.as_str()).unwrap_or("");
            let add_set: HashSet<String> = STOPWORD_SPLIT_RE
                .split(add_raw)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_lowercase)
                .collect();
            let rem_vec: Vec<String> = body
                .get("remove")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str())
                        .map(|s| s.trim().to_lowercase())
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default();

            let conn = db
                .connect()
                .map_err(|e| ApiError::bad_request(e.to_string()))?;
            let now = now_epoch_s();
            for w in &add_set {
                conn.execute(
                    "INSERT OR IGNORE INTO lexicon_stopword(word, added_by, added_at) VALUES(?1, ?2, ?3)",
                    params![w, user, now],
                )
                .map_err(|e| ApiError::bad_request(e.to_string()))?;
            }
            for w in &rem_vec {
                conn.execute("DELETE FROM lexicon_stopword WHERE word=?1", params![w])
                    .map_err(|e| ApiError::bad_request(e.to_string()))?;
            }
            pipeline.schedule(db.clone());
            Ok(json!({
                "ok": true,
                "added": add_set.len(),
                "removed": rem_vec.len(),
            }))
        }
        "/rebuild" => {
            need_role(db, user, "admin")?;
            let full = body.get("full").and_then(|v| v.as_bool()).unwrap_or(false);
            let stats = pipeline.rebuild(db, full).map_err(ApiError::bad_request)?;
            Ok(json!({ "ok": true, "stats": stats }))
        }
        _ => Err(ApiError::not_found("not found")),
    }
}

fn req_i64(body: &Map<String, Value>, key: &str) -> Result<i64, ApiError> {
    opt_i64(body, key).ok_or_else(|| ApiError::bad_request(format!("参数缺失或格式错误：{key}")))
}

fn opt_i64(body: &Map<String, Value>, key: &str) -> Option<i64> {
    match body.get(key)? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn candidate_action(db: &Db, user: &str, b: &Map<String, Value>) -> Result<Value, ApiError> {
    let surface = b
        .get("surface")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if surface.is_empty() {
        return Err(ApiError::bad_request("缺少候选词"));
    }
    let action = b.get("action").and_then(|v| v.as_str()).unwrap_or("");
    let conn = db
        .connect()
        .map_err(|e| ApiError::bad_request(e.to_string()))?;

    match action {
        "ignore" => {
            conn.execute(
                "INSERT OR IGNORE INTO candidate_ignore(owner, surface) VALUES(?1, ?2)",
                params![user, surface],
            )
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        }
        "nominate" | "reject" => {
            if action == "reject" {
                need_role(db, user, "reviewer")?;
            }
            let status = if action == "nominate" {
                "nominated"
            } else {
                "rejected"
            };
            conn.execute(
                "INSERT INTO candidate_decision(surface, status, decided_by, decided_at) \
                 VALUES(?1, ?2, ?3, ?4) \
                 ON CONFLICT(surface) DO UPDATE SET \
                 status=excluded.status, decided_by=excluded.decided_by, decided_at=excluded.decided_at",
                params![surface, status, user, now_epoch_s()],
            )
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
            conn.execute(
                "UPDATE term_candidate SET status=?1 WHERE surface=?2",
                params![status, surface],
            )
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        }
        _ => {
            return Err(ApiError::bad_request(
                "action 必须为 nominate | reject | ignore",
            ));
        }
    }
    Ok(json!({ "ok": true }))
}

fn add_document(
    db: &Db,
    pipeline: &Arc<ConceptPipeline>,
    user: &str,
    b: &Map<String, Value>,
) -> Result<Value, ApiError> {
    let kind = b
        .get("kind")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("other");
    if !DOC_KIND_PAIRS.iter().any(|(k, _)| *k == kind) {
        return Err(ApiError::bad_request("未知文档类型"));
    }
    let title = b
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let text = b.get("text").and_then(|v| v.as_str()).unwrap_or("");
    if title.is_empty() || text.trim().is_empty() {
        return Err(ApiError::bad_request("标题与正文必填"));
    }
    if text.chars().count() > MAX_DOC_CHARS {
        return Err(ApiError::bad_request("文档过大（上限 200 万字符）"));
    }
    let vis = if b.get("visibility").and_then(|v| v.as_str()) == Some("private") {
        "private"
    } else {
        "public"
    };
    let conn = db
        .connect()
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    conn.execute(
        "INSERT INTO source_document(kind, title, uploaded_by, visibility, text, uploaded_at) \
         VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
        params![kind, title, user, vis, text, now_epoch_s()],
    )
    .map_err(|e| ApiError::bad_request(e.to_string()))?;
    let did = conn.last_insert_rowid();
    pipeline.schedule(db.clone());
    Ok(json!({ "ok": true, "id": did }))
}

fn delete_document(
    db: &Db,
    pipeline: &Arc<ConceptPipeline>,
    user: &str,
    did: i64,
) -> Result<Value, ApiError> {
    let conn = db
        .connect()
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    let owner: Option<String> = conn
        .query_row(
            "SELECT uploaded_by FROM source_document WHERE id=?1",
            params![did],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| ApiError::bad_request(e.to_string()))?;

    let Some(owner) = owner else {
        return Err(ApiError::not_found("文档不存在"));
    };
    if owner != user && !rbac::has_role(db, Some(user), "admin") {
        return Err(ApiError::forbidden("只能删除自己上传的文档"));
    }
    conn.execute("DELETE FROM source_document WHERE id=?1", params![did])
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    pipeline.schedule(db.clone());
    Ok(json!({ "ok": true }))
}

fn list_documents(db: &Db, user: &str) -> Vec<Value> {
    let Ok(conn) = db.connect() else {
        return Vec::new();
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT id, kind, title, uploaded_by, visibility, uploaded_at, LENGTH(text) \
         FROM source_document ORDER BY uploaded_at DESC",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, i64>(5)?,
            r.get::<_, i64>(6)?,
        ))
    }) else {
        return Vec::new();
    };

    rows.flatten()
        .filter(|(_, _, _, up, vis, _, _)| vis == "public" || up == user)
        .map(|(id, kind, title, uploaded_by, visibility, uploaded_at, chars)| {
            json!({
                "id": id,
                "kind": kind,
                "title": title,
                "uploaded_by": uploaded_by,
                "visibility": visibility,
                "uploaded_at": uploaded_at,
                "chars": chars,
            })
        })
        .collect()
}

fn members_payload(db: &Db) -> Value {
    let accounts = rbac::list_role_assignments(db).unwrap_or_default();
    let profs = profile::all_profiles(db);
    let mut by_user: HashMap<String, &profile::PersonProfile> = HashMap::new();
    for p in profs.values() {
        if let Some(u) = p.username.as_deref().filter(|s| !s.is_empty()) {
            by_user.insert(u.to_string(), p);
        }
    }

    let mut rows = Vec::new();
    let mut used: HashSet<String> = HashSet::new();

    for a in accounts {
        let uname = a.get("username").and_then(|v| v.as_str()).unwrap_or("");
        let disp = a.get("display").and_then(|v| v.as_str()).unwrap_or(uname);
        let p_opt = by_user
            .get(uname)
            .copied()
            .or_else(|| profs.get(disp));
        let pname = p_opt
            .map(|p| p.person.as_str())
            .unwrap_or(disp);
        used.insert(pname.to_string());
        used.insert(disp.to_string());

        rows.push(json!({
            "kind": "login",
            "username": uname,
            "person": pname,
            "display": disp,
            "roles": a.get("roles").cloned().unwrap_or_else(|| json!([])),
            "function": p_opt.and_then(|p| p.function.as_deref()).unwrap_or(""),
            "team": p_opt.and_then(|p| p.team.as_deref()).unwrap_or(""),
            "source": p_opt.map(|p| p.function_source.as_str()).unwrap_or(""),
        }));
    }

    let mut all_persons: BTreeSet<String> = profs.keys().cloned().collect();
    if let Ok(dv) = db.distinct_values() {
        if let Some(arr) = dv.get("persons").and_then(|v| v.as_array()) {
            for x in arr {
                if let Some(s) = x.as_str() {
                    all_persons.insert(s.to_string());
                }
            }
        }
    }

    for n in all_persons {
        if used.contains(&n) {
            continue;
        }
        let p_opt = profs.get(&n);
        rows.push(json!({
            "kind": "person",
            "username": p_opt.and_then(|p| p.username.as_deref()).unwrap_or(""),
            "person": n,
            "display": n,
            "roles": [],
            "function": p_opt.and_then(|p| p.function.as_deref()).unwrap_or(""),
            "team": p_opt.and_then(|p| p.team.as_deref()).unwrap_or(""),
            "source": p_opt.map(|p| p.function_source.as_str()).unwrap_or(""),
        }));
    }

    json!({
        "members": rows,
        "roles": rbac::role_labels_json(),
        "functions": profile::role_labels_json(),
    })
}
