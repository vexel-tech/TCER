//! T3 Code (`statev2.sqlite`) Orchestration Flow reader.
//!
//! Ported from `tcer/core/t3_reader.py` for the dedicated Orchestration Flow
//! plane (`SourcePlane::OrchestrationFlow`):
//! - Enumerates root orchestration threads only (`import:*`, `lineage.relationshipToParent == "subagent"`,
//!   and `orchestration_v2_projection_subagents.child_thread_id` excluded).
//! - Recursively folds delegated execution units (`descendant_subagent_ids`), each counted once.
//! - Honors `turnTokenUsage.usageStatus` (`complete` -> metered, `partial` -> metered + `partial_usage_turns`,
//!   `unavailable` -> `empty_usage_skipped`, never fabricating zero-token turns).
//! - Keeps `otherUsage` isolated in `unattributed_{input,output}_tokens` (never priced into `per_model`).
//! - Replays completed `file_change.diffStr` via an explicit unified-diff hunk state machine.
//! - Exposes the full `OrchestrationInfo` handoff chain + delegated unit DAG + `NativeExecutionRef`s.

use crate::cache;
use crate::loc::{LocAccumulator, SessionLoc, merge_session_locs};
use crate::metrics;
use crate::models::{
    NativeExecutionRef, OrchestrationInfo, OrchestrationUnit, ProjectRef, SessionMeta, TokenUsage,
    ToolOp, TurnStat,
};
use crate::parse_util::{as_int, basename_of, is_windows_path, norm_path};
use crate::paths::t3_state_db;
use crate::pricing;
use crate::readers::{parse_timestamp_ms, parse_ts_str, truncate_summary};
use once_cell::sync::Lazy;
use regex::Regex;
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

pub const T3_THREADS: &str = "orchestration_v2_projection_threads";
pub const T3_PTURNS: &str = "orchestration_v2_projection_provider_turns";
pub const T3_ITEMS: &str = "orchestration_v2_projection_turn_items";
pub const T3_PSESSIONS: &str = "orchestration_v2_projection_provider_sessions";
pub const T3_PTHREADS: &str = "orchestration_v2_projection_provider_threads";
pub const T3_SUBAGENTS: &str = "orchestration_v2_projection_subagents";
pub const T3_PROJECTS: &str = "projection_projects";

static CALLED_FROM_T3_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^called\s+(.+?)\s+from\s+t3-code$").expect("valid regex"));
static HUNK_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^@@\s+-(\d+)(?:,(\d+))?\s+\+(\d+)(?:,(\d+))?\s+@@").expect("valid regex"));

#[inline]
fn is_skip_item_type(t: &str) -> bool {
    matches!(
        t,
        "checkpoint" | "notification" | "run_interrupt_result" | "system_notice"
    )
}

pub fn connect_ro(path: &Path) -> rusqlite::Result<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let con = Connection::open_with_flags(path, flags)?;
    let _ = con.busy_timeout(Duration::from_millis(5000));
    Ok(con)
}

pub fn has_table(con: &Connection, name: &str) -> bool {
    con.query_row(
        "select 1 from sqlite_master where type='table' and name=?1",
        params![name],
        |_| Ok(()),
    )
    .is_ok()
}

fn db_wal_extra(db_path: &Path, tag: &str) -> String {
    let wal = cache::sqlite_wal_signature(db_path);
    format!("{tag}|wal:{:?}", wal)
}

pub fn has_table_cached(db_path: &Path, con: &Connection, name: &str) -> bool {
    let extra = db_wal_extra(db_path, &format!("t3_has_table:{name}"));
    cache::get_or_compute(db_path, &extra, || has_table(con, name))
}

pub fn parse_json_col(val: rusqlite::types::ValueRef<'_>) -> Value {
    match val {
        rusqlite::types::ValueRef::Text(bytes) | rusqlite::types::ValueRef::Blob(bytes) => {
            if bytes.is_empty() {
                json!({})
            } else {
                crate::readers::parse_json_line_lossy(bytes).unwrap_or_else(|| json!({}))
            }
        }
        _ => json!({}),
    }
}

fn norm_cwd(cwd: Option<&str>) -> String {
    let Some(raw) = cwd.map(str::trim).filter(|s| !s.is_empty()) else {
        return String::new();
    };
    let s = norm_path(raw);
    if is_windows_path(&s) {
        let mut chars = s.chars();
        if let Some(first) = chars.next() {
            return format!("{}{}", first.to_ascii_uppercase(), chars.as_str());
        }
    }
    s
}

fn ts_opt(val: Option<&Value>) -> Option<i64> {
    parse_timestamp_ms(val)
}

fn ts_str_opt(s: Option<&str>) -> Option<i64> {
    s.and_then(parse_ts_str)
}

#[inline]
fn j_int(v: Option<&Value>) -> i64 {
    v.map_or(0, as_int)
}

pub(crate) fn first_nonempty<'a>(candidates: &[Option<&'a str>]) -> &'a str {
    for c in candidates.iter().flatten() {
        if !c.is_empty() {
            return c;
        }
    }
    ""
}

fn root_threads_where(con: &Connection) -> String {
    let mut clauses = vec![
        "thread_id not like 'import:%'".to_string(),
        "coalesce(json_extract(payload_json, '$.lineage.relationshipToParent'), '') <> 'subagent'"
            .to_string(),
    ];
    if has_table(con, T3_SUBAGENTS) {
        clauses.push(format!(
            "thread_id not in (select child_thread_id from {T3_SUBAGENTS} where child_thread_id is not null)"
        ));
    }
    clauses.join(" and ")
}

// ---------------------------------------------------------------------------
// Projects & root orchestration threads
// ---------------------------------------------------------------------------

fn root_statuses(con: &Connection) -> Option<HashMap<String, crate::paths::ProjectStatus>> {
    let sql = format!(
        "select project_id, count(*), max(updated_at) from {T3_THREADS} \
         where deleted_at is null and {} group by project_id",
        root_threads_where(con),
    );
    let mut stmt = con.prepare(&sql).ok()?;
    let rows = stmt.query_map([], |row| {
        let latest: Option<String> = row.get(2).ok().flatten();
        Ok((
            row.get::<_, String>(0)?,
            crate::paths::ProjectStatus::from_count(row.get(1)?, ts_str_opt(latest.as_deref())),
        ))
    }).ok()?;
    rows.collect::<rusqlite::Result<_>>().ok()
}

pub(crate) fn project_statuses(db: &Path) -> Option<HashMap<String, crate::paths::ProjectStatus>> {
    root_statuses(&connect_ro(db).ok()?)
}

pub fn list_project_refs() -> Vec<ProjectRef> {
    let Some(db) = t3_state_db() else {
        return Vec::new();
    };
    let Ok(con) = connect_ro(&db) else {
        return Vec::new();
    };
    if !has_table(&con, T3_PROJECTS) || !has_table(&con, T3_THREADS) {
        return Vec::new();
    }
    let root_where = root_threads_where(&con);
    let Ok(mut stmt) = con.prepare(
        "select project_id, title, workspace_root from projection_projects \
         where deleted_at is null and archived_at is null \
         order by title, project_id",
    ) else {
        return Vec::new();
    };
    let statuses = root_statuses(&con);
    let count_sql = format!(
        "select count(*) from {T3_THREADS} where project_id = ?1 and deleted_at is null and {root_where}"
    );
    let Ok(rows) = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, Option<String>>(2)?,
        ))
    }) else {
        return Vec::new();
    };

    let mut refs = Vec::new();
    for r in rows.flatten() {
        let (project_id, title_opt, ws_opt) = r;
        let has_roots = match &statuses {
            Some(all) => all.contains_key(&project_id),
            None => con.query_row(&count_sql, params![&project_id], |cr| cr.get::<_, i64>(0))
                .unwrap_or(0) > 0,
        };
        if !has_roots {
            continue;
        }
        let cwd_norm = norm_cwd(ws_opt.as_deref());
        let cwd = if cwd_norm.is_empty() {
            None
        } else {
            Some(cwd_norm)
        };
        let title = title_opt.filter(|t| !t.is_empty());
        let display_name = title.unwrap_or_else(|| match cwd.as_deref() {
            Some(c) => {
                let b = basename_of(c);
                if b.is_empty() {
                    "T3 未知项目".to_string()
                } else {
                    b.to_string()
                }
            }
            None => "T3 未知项目".to_string(),
        });
        refs.push(ProjectRef {
            source: "t3".to_string(),
            key: format!("t3::{project_id}"),
            display_name,
            cwd,
            path: Some(db.clone()),
            session_paths: Vec::new(),
            config_root: None,
        });
    }
    refs
}

pub fn resolve_project(project: &str) -> Option<ProjectRef> {
    let refs = list_project_refs();
    for r in &refs {
        if r.key == project {
            return Some(r.clone());
        }
    }
    let needle = project.to_lowercase();
    let matches: Vec<ProjectRef> = refs
        .into_iter()
        .filter(|r| {
            r.key.to_lowercase().contains(&needle)
                || r.display_name.to_lowercase().contains(&needle)
                || r.cwd
                    .as_deref()
                    .is_some_and(|c| c.to_lowercase().contains(&needle))
        })
        .collect();
    if matches.len() == 1 {
        matches.into_iter().next()
    } else {
        None
    }
}

fn project_id_of(r: &ProjectRef) -> &str {
    r.key.strip_prefix("t3::").unwrap_or(&r.key)
}

pub fn sessions_for_ref(r: &ProjectRef) -> Vec<String> {
    let db = r.path.clone().or_else(t3_state_db);
    let Some(db_path) = db else {
        return Vec::new();
    };
    let Ok(con) = connect_ro(&db_path) else {
        return Vec::new();
    };
    if !has_table(&con, T3_THREADS) {
        return Vec::new();
    }
    let root_where = root_threads_where(&con);
    let sql = format!(
        "select thread_id from {T3_THREADS} where project_id = ?1 \
         and deleted_at is null and {root_where} \
         order by created_at, thread_id"
    );
    let Ok(mut stmt) = con.prepare(&sql) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map(params![project_id_of(r)], |row| row.get::<_, String>(0)) else {
        return Vec::new();
    };
    rows.flatten().collect()
}

pub fn sessions_for_project(project: &str) -> Vec<String> {
    let Some(r) = resolve_project(project) else {
        return Vec::new();
    };
    sessions_for_ref(&r)
}

pub fn latest_activity_ms_for_ref(r: &ProjectRef) -> Option<i64> {
    let db = r.path.clone().or_else(t3_state_db)?;
    let con = connect_ro(&db).ok()?;
    if !has_table(&con, T3_THREADS) {
        return None;
    }
    let root_where = root_threads_where(&con);
    let sql = format!(
        "select max(updated_at) from {T3_THREADS} where project_id = ?1 \
         and deleted_at is null and {root_where}"
    );
    let max_str: Option<String> = con
        .query_row(&sql, params![project_id_of(r)], |row| row.get(0))
        .ok()
        .flatten();
    ts_str_opt(max_str.as_deref())
}

pub fn latest_activity_ms(project: &str) -> Option<i64> {
    let r = resolve_project(project)?;
    latest_activity_ms_for_ref(&r)
}

pub fn thread_is_child(db_path: &Path, thread_id: &str) -> bool {
    let extra = db_wal_extra(db_path, &format!("t3_thread_is_child:{thread_id}"));
    cache::get_or_compute(db_path, &extra, || thread_is_child_uncached(db_path, thread_id))
}

fn thread_is_child_uncached(db_path: &Path, thread_id: &str) -> bool {
    let Ok(con) = connect_ro(db_path) else {
        return false;
    };
    if has_table_cached(db_path, &con, T3_SUBAGENTS) {
        let sql = format!("select 1 from {T3_SUBAGENTS} where child_thread_id = ?1 limit 1");
        if con.query_row(&sql, params![thread_id], |_| Ok(())).is_ok() {
            return true;
        }
    }
    if !has_table_cached(db_path, &con, T3_THREADS) {
        return false;
    }
    let sql = format!("select payload_json from {T3_THREADS} where thread_id = ?1");
    let Ok(payload) = con.query_row(&sql, params![thread_id], |row| {
        Ok(parse_json_col(row.get_ref(0)?))
    }) else {
        return false;
    };
    payload
        .get("lineage")
        .and_then(|l| l.get("relationshipToParent"))
        .and_then(|v| v.as_str())
        == Some("subagent")
}

pub(crate) fn is_real_user_message(payload: &Value, legacy_allow: bool) -> bool {
    if let Some(created) = payload.get("createdBy") {
        if !created.is_null() {
            if let Some(s) = created.as_str() {
                return s.eq_ignore_ascii_case("user");
            }
            return created.to_string().eq_ignore_ascii_case("user");
        }
    }
    legacy_allow
}

// ---------------------------------------------------------------------------
// Session meta, provider keys & delegated execution DAG
// ---------------------------------------------------------------------------

pub fn provider_key(provider_instance_id: Option<&str>) -> String {
    let s = provider_instance_id.unwrap_or("").trim();
    let mut low = s.to_lowercase();
    if let Some(rest) = low.strip_prefix("acpregistry_") {
        low = rest.to_string();
    }
    let map_alias = |k: &str| -> Option<&'static str> {
        match k {
            "acpregistry_devin" | "devin" => Some("devin"),
            "claudeagent" | "claude" => Some("claude"),
            "antigravity" | "gemini" => Some("antigravity"),
            "codex" => Some("codex"),
            "opencode" => Some("opencode"),
            "omp" => Some("omp"),
            "pi" => Some("pi"),
            _ => None,
        }
    };
    if let Some(a) = map_alias(&low) {
        return a.to_string();
    }
    for base in [
        "antigravity",
        "claudeagent",
        "codex",
        "opencode",
        "omp",
        "pi",
        "devin",
    ] {
        let prefix = format!("{base}_");
        if low.starts_with(&prefix) {
            return map_alias(base).unwrap_or(base).to_string();
        }
    }
    low
}

pub fn read_session_meta(db_path: &Path, thread_id: &str) -> Option<SessionMeta> {
    let con = connect_ro(db_path).ok()?;
    let has_projects = has_table(&con, T3_PROJECTS);
    let sql = if has_projects {
        format!(
            "select t.thread_id, t.title, t.default_provider, t.payload_json, \
             t.provider_instance_id, p.workspace_root \
             from {T3_THREADS} t left join {T3_PROJECTS} p \
             on p.project_id = t.project_id where t.thread_id = ?1"
        )
    } else {
        format!(
            "select t.thread_id, t.title, t.default_provider, t.payload_json, \
             t.provider_instance_id, null as workspace_root \
             from {T3_THREADS} t where t.thread_id = ?1"
        )
    };
    let (title_opt, def_prov, payload, prov_inst, ws_opt) = con
        .query_row(&sql, params![thread_id], |row| {
            Ok((
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                parse_json_col(row.get_ref(3)?),
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
            ))
        })
        .ok()?;

    let model = payload
        .get("modelSelection")
        .and_then(|s| s.get("model"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let provider = first_nonempty(&[prov_inst.as_deref(), def_prov.as_deref()]);
    let cwd_norm = norm_cwd(ws_opt.as_deref());
    Some(SessionMeta {
        session_id: Some(thread_id.to_string()),
        cwd: if cwd_norm.is_empty() {
            None
        } else {
            Some(cwd_norm)
        },
        title: title_opt.filter(|t| !t.is_empty()),
        path: db_path.to_path_buf(),
        is_subagent: false,
        entrypoint: Some("t3".to_string()),
        source: "t3".to_string(),
        model_provider: if model.is_empty() {
            None
        } else {
            Some(pricing::normalize(model))
        },
        thread_source: Some(provider_key(Some(provider))),
        ..SessionMeta::default()
    })
}

pub(crate) fn parse_native_ref(
    obj: &Value,
    kind: &str,
    provider_instance_id: Option<&str>,
    key: &str,
) -> Option<NativeExecutionRef> {
    let r = obj.get(key)?.as_object()?;
    let native_id = r.get("nativeId").and_then(|v| v.as_str())?.trim();
    if native_id.is_empty() {
        return None;
    }
    let driver = r
        .get("driver")
        .and_then(|v| v.as_str())
        .or_else(|| obj.get("driver").and_then(|v| v.as_str()))
        .unwrap_or("")
        .to_string();
    let strength = r
        .get("strength")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let inst = provider_instance_id
        .filter(|s| !s.is_empty())
        .or_else(|| obj.get("providerInstanceId").and_then(|v| v.as_str()))
        .unwrap_or("")
        .to_string();
    Some(NativeExecutionRef {
        native_id: native_id.to_string(),
        driver,
        strength,
        kind: kind.to_string(),
        provider_instance_id: inst,
    })
}

pub fn subagent_ids(db_path: &Path, thread_id: &str) -> Vec<String> {
    let extra = db_wal_extra(db_path, &format!("t3_subagent_ids:{thread_id}"));
    cache::get_or_compute(db_path, &extra, || subagent_ids_uncached(db_path, thread_id))
}

fn subagent_ids_uncached(db_path: &Path, thread_id: &str) -> Vec<String> {
    let Ok(con) = connect_ro(db_path) else {
        return Vec::new();
    };
    if !has_table_cached(db_path, &con, T3_SUBAGENTS) {
        return Vec::new();
    }
    let sql = format!(
        "select child_thread_id from {T3_SUBAGENTS} \
         where thread_id = ?1 and child_thread_id is not null \
         order by started_at"
    );
    let Ok(mut stmt) = con.prepare(&sql) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map(params![thread_id], |row| row.get::<_, String>(0)) else {
        return Vec::new();
    };
    rows.flatten().collect()
}

pub fn descendant_subagent_ids(db_path: &Path, thread_id: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    seen.insert(thread_id.to_string());

    fn walk(db_path: &Path, tid: &str, seen: &mut HashSet<String>, out: &mut Vec<String>) {
        for child in subagent_ids(db_path, tid) {
            if seen.insert(child.clone()) {
                out.push(child.clone());
                walk(db_path, &child, seen, out);
            }
        }
    }

    walk(db_path, thread_id, &mut seen, &mut out);
    out
}

pub fn subagents_of(db_path: &Path, thread_id: &str) -> usize {
    descendant_subagent_ids(db_path, thread_id).len()
}

pub fn provider_chain(db_path: &Path, thread_id: &str) -> Vec<String> {
    let mut chain: Vec<String> = Vec::new();
    if let Ok(con) = connect_ro(db_path) {
        if has_table_cached(db_path, &con, T3_PTHREADS) {
            let sql = format!(
                "select provider_instance_id, provider, payload_json \
                 from {T3_PTHREADS} where thread_id = ?1 and first_run_ordinal is not null \
                 order by first_run_ordinal, provider_thread_id"
            );
            if let Ok(mut stmt) = con.prepare(&sql) {
                if let Ok(rows) = stmt.query_map(params![thread_id], |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        parse_json_col(row.get_ref(2)?),
                    ))
                }) {
                    for (p_inst, prov, payload) in rows.flatten() {
                        let pl_inst = payload.get("providerInstanceId").and_then(|v| v.as_str());
                        let inst =
                            first_nonempty(&[p_inst.as_deref(), pl_inst, prov.as_deref()]);
                        if !inst.is_empty() && chain.last().map(String::as_str) != Some(inst) {
                            chain.push(inst.to_string());
                        }
                    }
                }
            }
        }
    }
    if !chain.is_empty() {
        return chain;
    }
    if read_session_meta(db_path, thread_id).is_none() {
        return Vec::new();
    }
    let Ok(con) = connect_ro(db_path) else {
        return Vec::new();
    };
    let sql = format!(
        "select provider_instance_id, default_provider from {T3_THREADS} where thread_id = ?1"
    );
    let Ok((p_inst, def_prov)) = con.query_row(&sql, params![thread_id], |row| {
        Ok((
            row.get::<_, Option<String>>(0)?,
            row.get::<_, Option<String>>(1)?,
        ))
    }) else {
        return Vec::new();
    };
    let inst = first_nonempty(&[p_inst.as_deref(), def_prov.as_deref()]);
    if inst.is_empty() {
        Vec::new()
    } else {
        vec![inst.to_string()]
    }
}

#[derive(Clone)]
struct SubagentEdgeRow {
    subagent_id: String,
    thread_id: String,
    provider: String,
    driver: String,
    provider_instance_id: String,
    child_thread_id: String,
    origin: String,
    status: String,
    started_at: String,
    completed_at: String,
    payload: Value,
}

pub fn orchestration_info(db_path: &Path, thread_id: &str) -> OrchestrationInfo {
    let extra = db_wal_extra(db_path, &format!("t3_orchestration_info:{thread_id}"));
    cache::get_or_compute(db_path, &extra, || orchestration_info_uncached(db_path, thread_id))
}

fn orchestration_info_uncached(db_path: &Path, thread_id: &str) -> OrchestrationInfo {
    let Ok(con) = connect_ro(db_path) else {
        return OrchestrationInfo {
            provider_chain: provider_chain(db_path, thread_id),
            ..OrchestrationInfo::default()
        };
    };
    if !has_table_cached(db_path, &con, T3_SUBAGENTS) {
        return OrchestrationInfo {
            provider_chain: provider_chain(db_path, thread_id),
            ..OrchestrationInfo::default()
        };
    }

    let mut edge_rows: Vec<SubagentEdgeRow> = Vec::new();
    if let Ok(mut stmt) = con.prepare(&format!(
        "select subagent_id, thread_id, provider, driver, provider_instance_id, \
         child_thread_id, origin, status, started_at, completed_at, payload_json \
         from {T3_SUBAGENTS} where child_thread_id is not null"
    )) {
        if let Ok(rows) = stmt.query_map([], |row| {
            Ok(SubagentEdgeRow {
                subagent_id: row.get::<_, Option<String>>(0)?.unwrap_or_default(),
                thread_id: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                provider: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                driver: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                provider_instance_id: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
                child_thread_id: row.get::<_, Option<String>>(5)?.unwrap_or_default(),
                origin: row.get::<_, Option<String>>(6)?.unwrap_or_default(),
                status: row.get::<_, Option<String>>(7)?.unwrap_or_default(),
                started_at: row.get::<_, Option<String>>(8)?.unwrap_or_default(),
                completed_at: row.get::<_, Option<String>>(9)?.unwrap_or_default(),
                payload: parse_json_col(row.get_ref(10)?),
            })
        }) {
            edge_rows.extend(rows.flatten());
        }
    }

    let mut thread_meta: HashMap<String, (Option<String>, Value)> = HashMap::new();
    if has_table_cached(db_path, &con, T3_THREADS) {
        if let Ok(mut stmt) =
            con.prepare(&format!("select thread_id, title, payload_json from {T3_THREADS}"))
        {
            if let Ok(rows) = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    parse_json_col(row.get_ref(2)?),
                ))
            }) {
                for (tid, title, pl) in rows.flatten() {
                    thread_meta.insert(tid, (title, pl));
                }
            }
        }
    }

    let mut provider_refs: HashMap<String, Vec<(i64, String, NativeExecutionRef)>> = HashMap::new();
    if has_table_cached(db_path, &con, T3_PTHREADS) {
        if let Ok(mut stmt) = con.prepare(&format!(
            "select thread_id, provider_instance_id, first_run_ordinal, payload_json from {T3_PTHREADS}"
        )) {
            if let Ok(rows) = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                    parse_json_col(row.get_ref(3)?),
                ))
            }) {
                for (tid, p_inst, ord_opt, pp) in rows.flatten() {
                    let pl_inst = pp.get("providerInstanceId").and_then(|v| v.as_str());
                    let inst = first_nonempty(&[p_inst.as_deref(), pl_inst]);
                    let inst_opt = if inst.is_empty() { None } else { Some(inst) };
                    if let Some(nref) = parse_native_ref(&pp, "thread", inst_opt, "nativeThreadRef")
                    {
                        provider_refs.entry(tid).or_default().push((
                            ord_opt.unwrap_or(0),
                            inst.to_string(),
                            nref,
                        ));
                    }
                }
            }
        }
    }
    drop(con);

    let root_native_refs: Vec<NativeExecutionRef> =
        if let Some(mut v) = provider_refs.get(thread_id).cloned() {
            v.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            v.into_iter().map(|(_, _, r)| r).collect()
        } else {
            Vec::new()
        };

    let thread_native_ref = |tid: &str, inst: &str| -> Option<NativeExecutionRef> {
        let rows = provider_refs.get(tid)?;
        if !inst.is_empty() {
            if let Some(last_match) = rows.iter().rev().find(|r| r.1 == inst) {
                return Some(last_match.2.clone());
            }
        }
        rows.last().map(|r| r.2.clone())
    };

    let mut children: HashMap<String, Vec<SubagentEdgeRow>> = HashMap::new();
    for er in edge_rows {
        children.entry(er.thread_id.clone()).or_default().push(er);
    }
    for rows in children.values_mut() {
        rows.sort_by(|a, b| {
            a.started_at
                .cmp(&b.started_at)
                .then_with(|| a.subagent_id.cmp(&b.subagent_id))
        });
    }

    let mut units: Vec<OrchestrationUnit> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    seen.insert(thread_id.to_string());

    #[allow(clippy::too_many_arguments)]
    fn walk(
        db_path: &Path,
        parent: &str,
        depth: i64,
        children: &HashMap<String, Vec<SubagentEdgeRow>>,
        thread_meta: &HashMap<String, (Option<String>, Value)>,
        thread_native_ref: &dyn Fn(&str, &str) -> Option<NativeExecutionRef>,
        seen: &mut HashSet<String>,
        units: &mut Vec<OrchestrationUnit>,
    ) {
        let Some(edges) = children.get(parent) else {
            return;
        };
        for er in edges {
            let child = er.child_thread_id.as_str();
            if child.is_empty() || !seen.insert(child.to_string()) {
                continue;
            }
            let (child_title, child_tp) = thread_meta
                .get(child)
                .cloned()
                .unwrap_or_else(|| (None, json!({})));
            let csel_model = child_tp
                .get("modelSelection")
                .and_then(|s| s.get("model"))
                .and_then(|v| v.as_str());
            let esel_model = er
                .payload
                .get("modelSelection")
                .and_then(|s| s.get("model"))
                .and_then(|v| v.as_str());
            let ep_model = er.payload.get("model").and_then(|v| v.as_str());
            let raw_model = first_nonempty(&[ep_model, esel_model, csel_model]);

            let ep_inst = er.payload.get("providerInstanceId").and_then(|v| v.as_str());
            let inst = first_nonempty(&[
                Some(er.provider_instance_id.as_str()),
                ep_inst,
                Some(er.provider.as_str()),
                Some(er.driver.as_str()),
            ]);

            let u = direct_usage_cached(db_path, child, false).unwrap_or_default();
            let cost = if u.assistant_msgs > 0 {
                Some(metrics::cost_usd(&u, None))
            } else {
                None
            };
            let inst_opt = if inst.is_empty() { None } else { Some(inst) };
            let native_ref =
                parse_native_ref(&er.payload, "task", inst_opt, "nativeTaskRef")
                    .or_else(|| thread_native_ref(child, inst));

            let ep_title = er.payload.get("title").and_then(|v| v.as_str());
            let title_str = first_nonempty(&[ep_title, child_title.as_deref()]);
            let status_raw = first_nonempty(&[
                Some(er.status.as_str()),
                er.payload.get("status").and_then(|v| v.as_str()),
            ]);
            let origin_raw = first_nonempty(&[
                Some(er.origin.as_str()),
                er.payload.get("origin").and_then(|v| v.as_str()),
            ]);
            let driver_raw = first_nonempty(&[
                Some(er.driver.as_str()),
                er.payload.get("driver").and_then(|v| v.as_str()),
            ]);
            let started_at = if !er.started_at.is_empty() {
                parse_ts_str(&er.started_at)
            } else {
                ts_opt(er.payload.get("startedAt"))
            };
            let completed_at = if !er.completed_at.is_empty() {
                parse_ts_str(&er.completed_at)
            } else {
                ts_opt(er.payload.get("completedAt"))
            };

            units.push(OrchestrationUnit {
                unit_id: child.to_string(),
                title: if title_str.is_empty() {
                    None
                } else {
                    Some(title_str.to_string())
                },
                status: status_raw.to_lowercase(),
                origin: origin_raw.to_string(),
                provider_instance_id: inst.to_string(),
                provider_key: provider_key(Some(inst)),
                driver: driver_raw.to_string(),
                model: if raw_model.is_empty() {
                    String::new()
                } else {
                    pricing::normalize(raw_model)
                },
                depth,
                started_at,
                completed_at,
                cost_usd: cost,
                input_tokens: u.input_tokens,
                cache_creation_input_tokens: u.cache_creation_input_tokens,
                cache_read_input_tokens: u.cache_read_input_tokens,
                output_tokens: u.output_tokens,
                assistant_turns: u.assistant_msgs,
                partial_usage_turns: u.partial_usage_turns,
                empty_usage_skipped: u.empty_usage_skipped,
                unattributed_input_tokens: u.unattributed_input_tokens,
                unattributed_output_tokens: u.unattributed_output_tokens,
                native_ref,
            });
            walk(
                db_path,
                child,
                depth + 1,
                children,
                thread_meta,
                thread_native_ref,
                seen,
                units,
            );
        }
    }

    walk(
        db_path,
        thread_id,
        1,
        &children,
        &thread_meta,
        &thread_native_ref,
        &mut seen,
        &mut units,
    );

    OrchestrationInfo {
        provider_chain: provider_chain(db_path, thread_id),
        units,
        native_refs: root_native_refs,
    }
}

// ---------------------------------------------------------------------------
// Usage aggregation & canonical tool mapping
// ---------------------------------------------------------------------------

fn map_t3_tool(lower: &str) -> Option<&'static str> {
    match lower {
        "read" | "read_terminal" | "view" | "view_image" => Some("Read"),
        "edit" | "multiedit" | "multi_edit" => Some("Edit"),
        "write" => Some("Write"),
        "notebookedit" | "notebook_edit" => Some("NotebookEdit"),
        "exec" | "bash" | "shell" | "run_terminal_command" | "runcommand" | "run_command"
        | "command" => Some("Bash"),
        "grep" | "search" | "file_search" => Some("Grep"),
        "find_file_by_name" | "glob" | "ls" | "list" => Some("Glob"),
        "webfetch" | "web_fetch" | "fetch" => Some("WebFetch"),
        "websearch" | "web_search" => Some("WebSearch"),
        "task" | "run_subagent" | "invoke_subagent" | "subagent" | "delegate_task"
        | "task_status" | "task_cancel" | "t3_thread_read" | "orchestrator_capabilities" => {
            Some("Task")
        }
        "todowrite" | "todo_write" | "todo_list" => Some("TodoWrite"),
        "skill" => Some("Skill"),
        "askuserquestion" | "ask_user_question" => Some("AskUserQuestion"),
        "mcp_call_tool" => Some("mcp"),
        _ => None,
    }
}

fn mcp_server_from_source(payload: &Value) -> String {
    let Some(key) = payload
        .get("toolSource")
        .and_then(|ts| ts.get("key"))
        .and_then(|v| v.as_str())
    else {
        return String::new();
    };
    if let Some(rest) = key
        .get(..4)
        .filter(|p| p.eq_ignore_ascii_case("mcp:"))
        .and_then(|_| key.get(4..))
    {
        rest.trim().to_string()
    } else {
        String::new()
    }
}

pub fn canonical_tool(item_type: &str, payload: &Value) -> String {
    if item_type == "dynamic_tool" {
        let mut name = first_nonempty(&[
            payload.get("toolName").and_then(|v| v.as_str()),
            payload.get("name").and_then(|v| v.as_str()),
        ])
        .to_string();
        if name.is_empty() {
            if let Some(nid) = payload
                .get("nativeItemRef")
                .and_then(|r| r.get("nativeId"))
                .and_then(|v| v.as_str())
            {
                if let Some((head, _)) = nid.split_once(':') {
                    name = head.to_string();
                }
            }
        }
        if name.is_empty() {
            return "Tool".to_string();
        }
        let mut lower = name.trim().to_lowercase();
        let srv = mcp_server_from_source(payload);
        if !srv.is_empty() && !srv.eq_ignore_ascii_case("t3-code") && !lower.starts_with("mcp__") {
            let raw_s = name.trim();
            let pref = format!("{srv}.");
            let leaf = raw_s
                .get(..pref.len())
                .filter(|p| p.eq_ignore_ascii_case(&pref))
                .and_then(|_| raw_s.get(pref.len()..))
                .unwrap_or(raw_s);
            if !leaf.is_empty() {
                return format!("mcp__{srv}__{leaf}");
            }
        }
        if let Some(caps) = CALLED_FROM_T3_RE.captures(&lower) {
            if let Some(m) = caps.get(1) {
                lower = m.as_str().replace('-', "_");
            }
        }
        for prefix in ["mcp__t3-code__", "t3-code."] {
            if let Some(rest) = lower.strip_prefix(prefix) {
                lower = rest.to_string();
            }
        }
        lower = lower.replace('-', "_");
        if let Some(mapped) = map_t3_tool(&lower) {
            return mapped.to_string();
        }
        if lower.starts_with("mcp__") || lower.starts_with("mcp_") {
            return name;
        }
        for canon in [
            "Read",
            "Edit",
            "Write",
            "Grep",
            "Glob",
            "Bash",
            "Task",
            "WebSearch",
            "WebFetch",
            "TodoWrite",
        ] {
            if lower == canon.to_lowercase() {
                return canon.to_string();
            }
        }
        return name;
    }
    if item_type == "file_search" {
        if let Some(nid) = payload
            .get("nativeItemRef")
            .and_then(|r| r.get("nativeId"))
            .and_then(|v| v.as_str())
        {
            if let Some((head, _)) = nid.split_once(':') {
                if let Some(mapped) = map_t3_tool(&head.to_lowercase()) {
                    return mapped.to_string();
                }
            }
        }
        return "Glob".to_string();
    }
    match item_type {
        "command_execution" => "Bash".to_string(),
        "file_change" => "Edit".to_string(),
        "web_search" => "WebSearch".to_string(),
        "todo_list" => "TodoWrite".to_string(),
        _ => String::new(),
    }
}

pub fn item_path(payload: &Value) -> String {
    let direct = first_nonempty(&[
        payload.get("fileName").and_then(|v| v.as_str()),
        payload.get("file_path").and_then(|v| v.as_str()),
        payload.get("filePath").and_then(|v| v.as_str()),
        payload.get("path").and_then(|v| v.as_str()),
    ]);
    if !direct.is_empty() {
        return direct.to_string();
    }
    if let Some(inp) = payload.get("input").and_then(|v| v.as_object()) {
        for k in ["file_path", "filePath", "path", "Path", "notebook_path"] {
            if let Some(s) = inp.get(k).and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                return s.to_string();
            }
        }
    }
    String::new()
}

pub fn turn_model(usage: Option<&Value>, turn_payload: &Value, default_model: &str) -> String {
    let models = usage.and_then(|u| u.get("models")).and_then(|v| v.as_array());
    let raw = match models {
        Some(arr) if arr.len() == 1 => arr[0].as_str().unwrap_or(""),
        Some(arr) if arr.is_empty() => first_nonempty(&[
            turn_payload.get("model").and_then(|v| v.as_str()),
            Some(default_model),
        ]),
        None => first_nonempty(&[
            turn_payload.get("model").and_then(|v| v.as_str()),
            Some(default_model),
        ]),
        Some(_) => "",
    };
    if raw.is_empty() {
        String::new()
    } else {
        pricing::normalize(raw)
    }
}

pub fn direct_usage_cached(
    db_path: &Path,
    thread_id: &str,
    legacy_user_messages: bool,
) -> Option<TokenUsage> {
    let extra = db_wal_extra(
        db_path,
        &format!("t3_direct_usage:{thread_id}:{legacy_user_messages}"),
    );
    cache::get_or_try_compute(db_path, &extra, || {
        aggregate_single(db_path, thread_id, legacy_user_messages).ok_or(())
    })
    .ok()
}

pub fn aggregate_usage(db_path: &Path, thread_id: &str) -> Option<TokenUsage> {
    let mut usages: Vec<TokenUsage> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    seen.insert(thread_id.to_string());

    fn collect(
        db_path: &Path,
        tid: &str,
        root: bool,
        seen: &mut HashSet<String>,
        usages: &mut Vec<TokenUsage>,
    ) {
        let Some(u) = direct_usage_cached(db_path, tid, root) else {
            return;
        };
        usages.push(u);
        for child in subagent_ids(db_path, tid) {
            if seen.insert(child.clone()) {
                collect(db_path, &child, false, seen, usages);
            }
        }
    }

    collect(db_path, thread_id, true, &mut seen, &mut usages);
    if usages.is_empty() {
        None
    } else {
        Some(TokenUsage::merge_many(&usages))
    }
}

pub fn aggregate_single(
    db_path: &Path,
    thread_id: &str,
    legacy_user_messages: bool,
) -> Option<TokenUsage> {
    let con = connect_ro(db_path).ok()?;
    let (created_at, updated_at, t_payload) = con
        .query_row(
            &format!(
                "select created_at, updated_at, payload_json from {T3_THREADS} where thread_id = ?1"
            ),
            params![thread_id],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    parse_json_col(row.get_ref(2)?),
                ))
            },
        )
        .ok()?;

    let mut ptrows: Vec<(String, Option<String>, Option<String>, Value)> = Vec::new();
    if has_table_cached(db_path, &con, T3_PTURNS) {
        if let Ok(mut stmt) = con.prepare(&format!(
            "select provider_turn_id, started_at, completed_at, payload_json \
             from {T3_PTURNS} where thread_id = ?1 order by ordinal"
        )) {
            if let Ok(rows) = stmt.query_map(params![thread_id], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    parse_json_col(row.get_ref(3)?),
                ))
            }) {
                ptrows.extend(rows.flatten());
            }
        }
    }

    let srow: Option<(Option<String>, Value)> = if has_table_cached(db_path, &con, T3_PSESSIONS) {
        con.query_row(
            &format!(
                "select model, payload_json from {T3_PSESSIONS} \
                 where thread_id = ?1 order by updated_at limit 1"
            ),
            params![thread_id],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    parse_json_col(row.get_ref(1)?),
                ))
            },
        )
        .ok()
    } else {
        None
    };

    let mut u = TokenUsage::default();
    let sel_model = t_payload
        .get("modelSelection")
        .and_then(|s| s.get("model"))
        .and_then(|v| v.as_str());
    let s_col_model = srow.as_ref().and_then(|(m, _)| m.as_deref());
    let s_pl_model = srow
        .as_ref()
        .and_then(|(_, pl)| pl.get("model").and_then(|v| v.as_str()));
    let raw_model = first_nonempty(&[sel_model, s_col_model, s_pl_model]);
    let model = if raw_model.is_empty() {
        String::new()
    } else {
        pricing::normalize(raw_model)
    };
    if !model.is_empty() {
        u.models.insert(model.clone());
    }
    u.started_at = ts_str_opt(created_at.as_deref());
    u.ended_at = ts_str_opt(updated_at.as_deref());
    if let (Some(s), Some(e)) = (u.started_at, u.ended_at) {
        if s != 0 && e != 0 {
            u.session_duration_ms = Some((e - s).max(0));
        }
    }

    let mut gen_ms_of = HashMap::new();
    if has_table_cached(db_path, &con, T3_ITEMS) {
        let turn_of = ptrows.iter().enumerate()
            .map(|(i, (id, ..))| (id.as_str(), i as i64))
            .collect();
        scan_usage_items(&con, thread_id, legacy_user_messages, &turn_of, &mut gen_ms_of, &mut u)?;
    }
    drop(con);

    let mut turn_no = -1i64;
    for (pid, started_at, completed_at, p) in &ptrows {
        let usage = p.get("turnTokenUsage").filter(|v| v.is_object());
        turn_no += 1;
        let tm = turn_model(usage, p, &model);
        if !tm.is_empty() {
            u.models.insert(tm.clone());
        }
        if let Some(uv) = usage {
            if let Some(other) = uv.get("otherUsage").filter(|v| v.is_object()) {
                u.unattributed_input_tokens += j_int(other.get("inputTokens"));
                u.unattributed_output_tokens += j_int(other.get("outputTokens"));
            }
        }
        let ustatus = usage
            .and_then(|uv| uv.get("usageStatus"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if ustatus != "complete" && ustatus != "partial" {
            u.empty_usage_skipped += 1;
            continue;
        }
        if ustatus == "partial" {
            u.partial_usage_turns += 1;
        }
        let uv = usage.unwrap();
        let i = j_int(uv.get("inputTokens"));
        let cr = j_int(uv.get("cachedInputTokens"));
        let cw = j_int(uv.get("cacheCreationTokens"));
        let o = j_int(uv.get("outputTokens"));
        let rsn = j_int(uv.get("reasoningTokens"));
        let net_i = (i - cr - cw).max(0);
        if i + o + cr + cw + rsn <= 0 {
            u.empty_usage_skipped += 1;
            continue;
        }
        u.input_tokens += net_i;
        u.output_tokens += o;
        u.cache_read_input_tokens += cr;
        u.cache_creation_input_tokens += cw;
        u.reasoning_output_tokens += rsn;
        u.assistant_msgs += 1;
        u.bucket(&tm).add(net_i, cw, cr, o, 0);
        let ctx = net_i + cr + cw;
        u.peak_input_tokens = u.peak_input_tokens.max(ctx);
        let start = ts_str_opt(started_at.as_deref());
        let end = ts_str_opt(completed_at.as_deref());
        let dur = match (start, end) {
            (Some(sv), Some(ev)) if sv != 0 && ev > sv => Some(ev - sv),
            _ => None,
        };
        u.add_est_gen_sample(o, gen_ms_of.get(pid).copied());
        u.turn_stats.push(TurnStat {
            turn: turn_no,
            ts: start,
            input_tokens: net_i,
            cache_write: cw,
            cache_read: cr,
            output_tokens: o,
            duration_ms: dur,
            model: tm,
            ..TurnStat::default()
        });
    }

    Some(u)
}

// Stream projected items in ordinal order. Command output and image payloads
// can dwarf the metering records and must not be kept for the entire thread.
fn scan_usage_items(
    con: &Connection,
    thread_id: &str,
    legacy_user_messages: bool,
    turn_of: &HashMap<&str, i64>,
    gen_ms_of: &mut HashMap<String, i64>,
    u: &mut TokenUsage,
) -> Option<()> {
    let mut stmt = con.prepare(&format!(
        "select type, status, provider_turn_id, cast(payload_json as blob) \
         from {T3_ITEMS} where thread_id = ?1 order by ordinal"
    )).ok()?;
    let rows = stmt.query_map(params![thread_id], |row| {
        Ok((
            row.get::<_, Option<String>>(0)?.unwrap_or_default(),
            row.get::<_, Option<String>>(1)?.unwrap_or_default(),
            row.get::<_, Option<String>>(2)?.unwrap_or_default(),
            parse_json_col(row.get_ref(3)?),
        ))
    }).ok()?;
    for row in rows {
        let (itype, status_col, pturn_col, payload) = row.ok()?;
        let itype = itype.as_str();
        let o = &payload;
        if is_skip_item_type(itype) {
            continue;
        }
        let status = first_nonempty(&[
            Some(status_col.as_str()),
            o.get("status").and_then(|v| v.as_str()),
        ])
        .to_lowercase();
        let pturn = if !pturn_col.is_empty() {
            pturn_col.as_str()
        } else {
            o.get("providerTurnId").and_then(|v| v.as_str()).unwrap_or("")
        };
        let turn = turn_of.get(pturn).copied().unwrap_or(0);
        if !pturn.is_empty() && matches!(itype, "assistant_message" | "reasoning") {
            if let (Some(start), Some(end)) = (ts_opt(o.get("startedAt")), ts_opt(o.get("completedAt"))) {
                if end > start {
                    *gen_ms_of.entry(pturn.to_owned()).or_default() += end - start;
                }
            }
        }

        if itype == "user_message" {
            let text = o.get("text").and_then(|v| v.as_str()).unwrap_or("");
            let trimmed = text.trim();
            if !trimmed.is_empty() && is_real_user_message(o, legacy_user_messages) {
                u.user_msgs += 1;
                u.user_message_texts.push(truncate_summary(trimmed, 500));
                if u.first_prompt_chars == 0 {
                    u.first_prompt_chars = trimmed.chars().count() as i64;
                }
                if trimmed.starts_with('/') {
                    u.slash_command_count += 1;
                }
            }
            continue;
        }
        if itype == "reasoning" {
            u.thinking_count += 1;
            continue;
        }
        if itype == "compaction" {
            u.compaction_event_count += 1;
            if status == "completed" {
                u.compaction_count += 1;
                if let Some(&idx) = turn_of.get(pturn).filter(|_| !pturn.is_empty()) {
                    u.compaction_turns.push(idx);
                }
                if let Some(before) = o.get("beforeTokenCount").and_then(Value::as_i64) {
                    u.compaction_pre_tokens_max = u.compaction_pre_tokens_max.max(before);
                    if let Some(after) = o.get("afterTokenCount").and_then(Value::as_i64) {
                        if after >= 0 && before > after {
                            u.compaction_discarded_tokens += before - after;
                        }
                    }
                }
                if let (Some(s), Some(e)) = (ts_opt(o.get("startedAt")), ts_opt(o.get("completedAt"))) {
                    u.compaction_duration_ms_total += (e - s).max(0);
                }
            }
            continue;
        }
        if itype == "assistant_message" || itype == "plan" {
            continue;
        }
        let tool = canonical_tool(itype, o);
        if tool.is_empty() {
            continue;
        }
        *u.tool_calls.entry(tool.clone()).or_insert(0) += 1;
        u.tool_ops.push(ToolOp {
            turn,
            tool: tool.clone(),
            path: item_path(o),
        });
        let mut failed = status == "failed" || status == "error";
        if itype == "command_execution" {
            if let Some(ec) = o.get("exitCode") {
                if !ec.is_null() && as_int(ec) != 0 {
                    failed = true;
                }
            }
        }
        if failed {
            u.tool_errors += 1;
            *u.tool_errors_by_tool.entry(tool.clone()).or_insert(0) += 1;
        }
        if tool == "WebSearch" {
            u.web_search_count += 1;
            if status == "completed" {
                u.web_search_end_count += 1;
            }
        }
    }
    Some(())
}

// ---------------------------------------------------------------------------
// Unified diff LOC replay (`file_change.diffStr`, completed only)
// ---------------------------------------------------------------------------

pub fn unified_diff_counts(diff: &str) -> (i64, i64) {
    let lines: Vec<&str> = diff.lines().collect();
    let mut adds = 0i64;
    let mut dels = 0i64;
    let mut i = 0usize;
    while i < lines.len() {
        let Some(caps) = HUNK_RE.captures(lines[i]) else {
            i += 1;
            continue;
        };
        let mut old_left = caps
            .get(2)
            .and_then(|m| m.as_str().parse::<i64>().ok())
            .unwrap_or(1);
        let mut new_left = caps
            .get(4)
            .and_then(|m| m.as_str().parse::<i64>().ok())
            .unwrap_or(1);
        i += 1;
        while i < lines.len() && (old_left > 0 || new_left > 0) {
            let line = lines[i];
            if line.starts_with('\\') {
                i += 1;
                continue;
            }
            match line.as_bytes().first().copied() {
                Some(b' ') => {
                    old_left -= 1;
                    new_left -= 1;
                }
                Some(b'-') => {
                    dels += 1;
                    old_left -= 1;
                }
                Some(b'+') => {
                    adds += 1;
                    new_left -= 1;
                }
                _ => break,
            }
            i += 1;
        }
    }
    (adds, dels)
}

/// In a multi-file patch, fileName is only the first affected path. Use the
/// per-file headers before each hunk, including Git-quoted Windows paths.
pub(crate) fn file_change_counts(o: &Value) -> Vec<(String, i64, i64)> {
    let diff = o.get("diffStr").and_then(Value::as_str).unwrap_or("");
    if diff.trim().is_empty() {
        return Vec::new();
    }
    let mut starts = vec![0];
    starts.extend(diff.match_indices("\ndiff --git ").map(|(i, _)| i + 1));
    let multi = starts.len() > 1;
    starts.push(diff.len());
    let mut counts = Vec::new();
    for bounds in starts.windows(2) {
        let section = &diff[bounds[0]..bounds[1]];
        let (adds, dels) = unified_diff_counts(section);
        if adds == 0 && dels == 0 {
            continue;
        }
        let mut path = String::new();
        if multi {
            for line in section.lines().take_while(|l| !l.starts_with("@@ ")) {
                let Some(raw) = line.strip_prefix("+++ ").or_else(|| line.strip_prefix("--- ")) else {
                    continue;
                };
                let raw = raw.split('\t').next().unwrap_or("").trim();
                if raw == "/dev/null" {
                    continue;
                }
                let decoded = if raw.starts_with('"') {
                    serde_json::from_str::<String>(raw).unwrap_or_default()
                } else {
                    raw.to_owned()
                };
                path = decoded.strip_prefix("a/").or_else(|| decoded.strip_prefix("b/"))
                    .unwrap_or(&decoded).to_owned();
            }
        } else {
            path = item_path(o);
        }
        if !path.is_empty() {
            counts.push((path, adds, dels));
        }
    }
    counts
}

pub(crate) fn replay_file_change(acc: &mut LocAccumulator, o: &Value) -> bool {
    let changes = file_change_counts(o);
    for (path, adds, dels) in &changes {
        acc.on_tool_use(
            "Edit",
            &json!({
                "file_path": path,
                "old_string": "x\n".repeat(*dels as usize),
                "new_string": "x\n".repeat(*adds as usize),
            }),
            None,
        );
    }
    !changes.is_empty()
}

pub fn loc_scan(db_path: &Path, thread_id: &str) -> (SessionLoc, bool) {
    let mut seen: HashSet<String> = HashSet::new();
    let mut slocs: Vec<SessionLoc> = Vec::new();
    let mut sig = false;

    fn fold(
        db_path: &Path,
        tid: &str,
        seen: &mut HashSet<String>,
        slocs: &mut Vec<SessionLoc>,
        sig: &mut bool,
    ) {
        if !seen.insert(tid.to_string()) {
            return;
        }
        let (sl, saw) = loc_scan_single(db_path, tid);
        slocs.push(sl);
        *sig = *sig || saw;
        for child in subagent_ids(db_path, tid) {
            fold(db_path, &child, seen, slocs, sig);
        }
    }

    fold(db_path, thread_id, &mut seen, &mut slocs, &mut sig);
    if slocs.is_empty() {
        (LocAccumulator::new().finish(), false)
    } else {
        (merge_session_locs(&slocs), sig)
    }
}

pub fn loc_scan_single(db_path: &Path, thread_id: &str) -> (SessionLoc, bool) {
    let mut acc = LocAccumulator::new();
    let mut saw = false;
    let Ok(con) = connect_ro(db_path) else {
        return (acc.finish(), false);
    };
    if !has_table_cached(db_path, &con, T3_ITEMS) {
        return (acc.finish(), false);
    }
    let sql = format!(
        "select status, cast(payload_json as blob) from {T3_ITEMS} \
         where thread_id = ?1 and type = 'file_change' order by ordinal"
    );
    let Ok(mut stmt) = con.prepare(&sql) else {
        return (acc.finish(), false);
    };
    let Ok(rows) = stmt.query_map(params![thread_id], |row| {
        Ok((
            row.get::<_, Option<String>>(0)?.unwrap_or_default(),
            parse_json_col(row.get_ref(1)?),
        ))
    }) else {
        return (acc.finish(), false);
    };
    for (status, o) in rows.flatten() {
        if !status.eq_ignore_ascii_case("completed") {
            continue;
        }
        saw |= replay_file_change(&mut acc, &o);
    }
    (acc.finish(), saw)
}

pub fn session_loc_full(db_path: &Path, thread_id: &str) -> SessionLoc {
    loc_scan(db_path, thread_id).0
}

pub fn has_loc_signal(db_path: &Path, thread_id: &str) -> bool {
    loc_scan(db_path, thread_id).1
}

// ---------------------------------------------------------------------------
// User messages & conversation view
// ---------------------------------------------------------------------------

pub fn read_user_messages_timed(db_path: &Path, thread_id: &str) -> Vec<(String, Option<i64>)> {
    let extra = db_wal_extra(db_path, &format!("t3_user_msgs:{thread_id}"));
    cache::get_or_compute(db_path, &extra, || {
        read_user_messages_timed_uncached(db_path, thread_id)
    })
}

fn read_user_messages_timed_uncached(
    db_path: &Path,
    thread_id: &str,
) -> Vec<(String, Option<i64>)> {
    let legacy_allow = !thread_is_child(db_path, thread_id);
    let Ok(con) = connect_ro(db_path) else {
        return Vec::new();
    };
    if !has_table_cached(db_path, &con, T3_ITEMS) {
        return Vec::new();
    }
    let sql = format!(
        "select cast(payload_json as blob) from {T3_ITEMS} \
         where thread_id = ?1 and type = 'user_message' order by ordinal"
    );
    let Ok(mut stmt) = con.prepare(&sql) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map(params![thread_id], |row| Ok(parse_json_col(row.get_ref(0)?)))
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for o in rows.flatten() {
        let text = o.get("text").and_then(|v| v.as_str()).unwrap_or("");
        let trimmed = text.trim();
        if trimmed.is_empty() || !is_real_user_message(&o, legacy_allow) {
            continue;
        }
        out.push((truncate_summary(trimmed, 500), ts_opt(o.get("startedAt"))));
    }
    out
}

pub fn read_user_messages(db_path: &Path, thread_id: &str) -> Vec<String> {
    read_user_messages_timed(db_path, thread_id)
        .into_iter()
        .map(|(t, _)| t)
        .collect()
}

pub fn read_conversation(db_path: &Path, thread_id: &str) -> Vec<Value> {
    let Ok(con) = connect_ro(db_path) else {
        return Vec::new();
    };
    if !has_table_cached(db_path, &con, T3_ITEMS) {
        return Vec::new();
    }
    let sql = format!(
        "select type, status, payload_json from {T3_ITEMS} where thread_id = ?1 order by ordinal"
    );
    let Ok(mut stmt) = con.prepare(&sql) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map(params![thread_id], |row| {
        Ok((
            row.get::<_, Option<String>>(0)?.unwrap_or_default(),
            row.get::<_, Option<String>>(1)?.unwrap_or_default(),
            parse_json_col(row.get_ref(2)?),
        ))
    }) else {
        return Vec::new();
    };
    let mut convo: Vec<Value> = Vec::new();
    for (itype, status_col, o) in rows.flatten() {
        if is_skip_item_type(&itype) {
            continue;
        }
        let ts = ts_opt(o.get("startedAt"));
        match itype.as_str() {
            "user_message" => {
                if let Some(text) = o.get("text").and_then(|v| v.as_str()) {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        convo.push(json!({
                            "role": "user",
                            "type": "text",
                            "text": trimmed,
                            "ts": ts,
                        }));
                    }
                }
            }
            "assistant_message" => {
                if let Some(text) = o.get("text").and_then(|v| v.as_str()) {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        convo.push(json!({
                            "role": "assistant",
                            "type": "text",
                            "text": trimmed,
                            "ts": ts,
                        }));
                    }
                }
            }
            "reasoning" => {
                if let Some(text) = o.get("text").and_then(|v| v.as_str()) {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        convo.push(json!({
                            "role": "assistant",
                            "type": "thinking",
                            "text": trimmed,
                            "ts": ts,
                        }));
                    }
                }
            }
            "compaction" => {
                let status = first_nonempty(&[Some(&status_col), o.get("status").and_then(Value::as_str)]);
                if status.eq_ignore_ascii_case("completed") {
                    convo.push(json!({"role": "system", "type": "compaction", "ts": ts}));
                }
            }
            "todo_list" => continue,
            _ => {
                let tool = canonical_tool(&itype, &o);
                if tool.is_empty() {
                    continue;
                }
                let nid = o
                    .get("nativeItemRef")
                    .and_then(|r| r.get("nativeId"))
                    .and_then(|v| v.as_str());
                let cid_raw = first_nonempty(&[o.get("id").and_then(|v| v.as_str()), nid]);
                let cid = if cid_raw.is_empty() {
                    None
                } else {
                    Some(cid_raw)
                };
                let inp_val = match o.get("input") {
                    None if itype == "web_search" => json!({ "patterns": o.get("patterns") }),
                    Some(v) if v.is_object() => v.clone(),
                    Some(v) if !v.is_null() && v.as_str() != Some("") => json!({ "command": v }),
                    _ => json!({}),
                };
                convo.push(json!({
                    "role": "assistant",
                    "type": "tool_use",
                    "name": tool,
                    "id": cid,
                    "input": inp_val,
                    "ts": ts,
                }));

                let mut out_val = o.get("output").cloned();
                if itype == "file_change"
                    && (out_val.is_none()
                        || out_val.as_ref().is_some_and(|v| v.is_null() || v.as_str() == Some("")))
                {
                    out_val = o.get("diffStr").cloned();
                }
                let status = first_nonempty(&[
                    Some(status_col.as_str()),
                    o.get("status").and_then(|v| v.as_str()),
                ])
                .to_lowercase();
                let is_err = status == "failed"
                    || status == "error"
                    || (itype == "command_execution"
                        && o.get("exitCode")
                            .is_some_and(|ec| !ec.is_null() && as_int(ec) != 0));
                let text_out = match out_val {
                    None | Some(Value::Null) => String::new(),
                    Some(Value::String(s)) => s,
                    Some(other) => serde_json::to_string(&other).unwrap_or_default(),
                };
                convo.push(json!({
                    "role": "tool",
                    "type": "tool_result",
                    "tool_use_id": cid,
                    "is_error": is_err,
                    "text": text_out,
                    "ts": ts_opt(o.get("completedAt")),
                }));
            }
        }
    }
    convo
}
