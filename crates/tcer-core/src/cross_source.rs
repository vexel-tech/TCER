//! Cross-plane native execution identity links & metering/LOC reconciliation.
//!
//! Ported from `tcer/core/cross_source.py` for the Two-Plane Architecture
//! (`SourcePlane::OrchestrationFlow` <-> `SourcePlane::NativeHarness`):
//! - Resolves strong `kind == "thread"` `NativeExecutionRef`s from T3 orchestration
//!   flows against local `claude`, `antigravity`, and `codex` stores (Devin removed).
//! - Reconciles token billing (`native_missing`, `native_authoritative`, `consistent`,
//!   `native_detailed`, `native_covering`, `divergent`), LOC (exact scalar match +
//!   Antigravity strong `Write` call-ID partial overlap), and human user prompts (`±2000ms`).
//! - Never mutates or hides either plane; produces explicit `DedupeAdjustments` only
//!   after same-execution proof when the linked native session is present in the same summary.

use crate::cache;
use crate::loc::{LocAccumulator, SessionLoc};
use crate::metrics;
use crate::models::{
    ExecutionReconciliation, NativeExecutionRef, OrchestrationInfo, TokenUsage,
};
use crate::parse_util::as_int;
use crate::paths::{antigravity_roots, claude_config_dirs};
use crate::readers::{antigravity, claude, codex, parse_timestamp_ms, t3};
use crate::user_input;
use once_cell::sync::Lazy;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const CACHE_TTL: Duration = Duration::from_secs(5);

static INDEX_CACHE: Lazy<Mutex<HashMap<String, (Instant, HashMap<String, PathBuf>)>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeLink {
    pub r#ref: NativeExecutionRef,
    pub source: String,
    pub exists: bool,
    pub path: Option<PathBuf>,
    pub note: String,
}

impl NativeLink {
    pub fn strong(&self) -> bool {
        self.r#ref.strength.eq_ignore_ascii_case("strong")
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconciliationLedger {
    pub duplicate_t3: i64,
    pub native_only: i64,
    pub t3_only: i64,
    pub conflict: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DedupeAdjustments {
    pub usage: TokenUsage,
    pub cost_usd: f64,
    pub keys: Vec<String>,
    pub loc_added: i64,
    pub loc_deleted: i64,
    pub loc_net: i64,
    pub loc_keys: Vec<String>,
    pub user_msg_overlap: i64,
    pub skipped_absent_native: Vec<String>,
    pub loc_skipped_absent_native: Vec<String>,
}

pub fn clear_cache() {
    if let Ok(mut g) = INDEX_CACHE.lock() {
        g.clear();
    }
}

fn get_cached_index(source: &str) -> Option<HashMap<String, PathBuf>> {
    let guard = INDEX_CACHE.lock().ok()?;
    let (ts, idx) = guard.get(source)?;
    if ts.elapsed() > CACHE_TTL {
        None
    } else {
        Some(idx.clone())
    }
}

fn put_cached_index(source: &str, idx: HashMap<String, PathBuf>) -> HashMap<String, PathBuf> {
    if let Ok(mut guard) = INDEX_CACHE.lock() {
        guard.insert(source.to_string(), (Instant::now(), idx.clone()));
    }
    idx
}

fn claude_index() -> HashMap<String, PathBuf> {
    if let Some(hit) = get_cached_index("claude") {
        return hit;
    }
    let mut out: HashMap<String, PathBuf> = HashMap::new();
    for root in claude_config_dirs() {
        let proots = root.join("projects");
        let Ok(pdirs) = fs::read_dir(&proots) else {
            continue;
        };
        for pd_entry in pdirs.flatten() {
            let pd = pd_entry.path();
            if !pd.is_dir() {
                continue;
            }
            let Ok(files) = fs::read_dir(&pd) else {
                continue;
            };
            let mut jsonls: Vec<PathBuf> = files
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("jsonl"))
                .collect();
            jsonls.sort();
            for f in jsonls {
                if let Some(stem) = f.file_stem().and_then(|s| s.to_str()) {
                    out.entry(stem.to_string()).or_insert(f);
                }
            }
        }
    }
    put_cached_index("claude", out)
}

fn antigravity_index() -> HashMap<String, PathBuf> {
    if let Some(hit) = get_cached_index("antigravity") {
        return hit;
    }
    let mut out: HashMap<String, PathBuf> = HashMap::new();
    for root in antigravity_roots() {
        let conv = root.join("conversations");
        let Ok(rd) = fs::read_dir(&conv) else {
            continue;
        };
        let mut names: Vec<String> = rd
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| n.ends_with(".db"))
            .collect();
        names.sort();
        for name in names {
            let cid = &name[..name.len() - 3];
            out.entry(cid.to_string()).or_insert_with(|| conv.join(&name));
        }
    }
    put_cached_index("antigravity", out)
}

#[inline]
fn j_int(v: Option<&Value>) -> i64 {
    v.map_or(0, as_int)
}

fn codex_index() -> HashMap<String, PathBuf> {
    if let Some(hit) = get_cached_index("codex") {
        return hit;
    }
    let (_children, tid_by_path) = codex::thread_index();
    let mut best: HashMap<String, ((i128, u64), PathBuf)> = HashMap::new();
    for (p, tid_opt) in tid_by_path {
        let Some(tid) = tid_opt.filter(|s| !s.is_empty()) else {
            continue;
        };
        let sig = cache::stat_signature(&p).unwrap_or((0, 0));
        match best.get(&tid) {
            None => {
                best.insert(tid, (sig, p));
            }
            Some((prev_sig, _)) if sig > *prev_sig => {
                best.insert(tid, (sig, p));
            }
            _ => {}
        }
    }
    let winners: HashMap<String, PathBuf> =
        best.into_iter().map(|(tid, (_, p))| (tid, p)).collect();
    put_cached_index("codex", winners)
}

fn index_for(source: &str) -> HashMap<String, PathBuf> {
    match source {
        "claude" => claude_index(),
        "antigravity" => antigravity_index(),
        "codex" => codex_index(),
        _ => HashMap::new(),
    }
}

pub fn resolve_native_ref(nref: Option<&NativeExecutionRef>) -> Option<NativeLink> {
    let r = nref?;
    let inst_or_drv = if !r.provider_instance_id.is_empty() {
        r.provider_instance_id.as_str()
    } else {
        r.driver.as_str()
    };
    let source = t3::provider_key(Some(inst_or_drv));
    if r.kind != "thread" {
        return Some(NativeLink {
            r#ref: r.clone(),
            source,
            exists: false,
            path: None,
            note: "harness 内部任务引用".to_string(),
        });
    }
    let idx = index_for(&source);
    let path = idx.get(&r.native_id).cloned();
    let mut note = if path.is_some() {
        String::new()
    } else {
        "未在本地对应源找到".to_string()
    };
    if !r.strength.eq_ignore_ascii_case("strong") {
        if !note.is_empty() {
            note.push('；');
        }
        note.push_str("弱引用，不用于自动缝合");
    }
    Some(NativeLink {
        r#ref: r.clone(),
        source,
        exists: path.is_some(),
        path,
        note,
    })
}

pub fn resolve_orchestration(info: &OrchestrationInfo) -> BTreeMap<String, NativeLink> {
    let mut out = BTreeMap::new();
    for unit in &info.units {
        if let Some(link) = resolve_native_ref(unit.native_ref.as_ref()) {
            out.insert(format!("unit:{}", unit.unit_id), link);
        }
    }
    for nref in &info.native_refs {
        if let Some(link) = resolve_native_ref(Some(nref)) {
            out.insert(format!("root:{}", nref.native_id), link);
        }
    }
    out
}

pub fn orchestration_link_summary(info: &OrchestrationInfo) -> (usize, usize, usize) {
    let mut strong = 0usize;
    let mut found = 0usize;
    let mut internal = 0usize;
    let all_refs = info
        .native_refs
        .iter()
        .chain(info.units.iter().filter_map(|u| u.native_ref.as_ref()));
    for r in all_refs {
        if r.kind != "thread" {
            internal += 1;
            continue;
        }
        if !r.strength.eq_ignore_ascii_case("strong") {
            continue;
        }
        strong += 1;
        if resolve_native_ref(Some(r)).is_some_and(|l| l.exists) {
            found += 1;
        }
    }
    (strong, found, internal)
}

// ---------------------------------------------------------------------------
// Segment-scoped T3 extraction & native loading
// ---------------------------------------------------------------------------

fn t3_segment_usage(db_path: &Path, provider_thread_id: &str, default_model: &str) -> TokenUsage {
    let mut u = TokenUsage::default();
    let Ok(con) = t3::connect_ro(db_path) else {
        return u;
    };
    let sql = format!(
        "select payload_json from {} where provider_thread_id = ?1",
        t3::T3_PTURNS
    );
    let Ok(mut stmt) = con.prepare(&sql) else {
        return u;
    };
    let Ok(rows) = stmt.query_map(params![provider_thread_id], |row| {
        Ok(t3::parse_json_col(row.get_ref(0)?))
    }) else {
        return u;
    };
    let payloads: Vec<Value> = rows.flatten().collect();
    drop(stmt);
    drop(con);

    for turn_payload in payloads {
        let tu = turn_payload.get("turnTokenUsage").filter(|v| v.is_object());
        if let Some(tuv) = tu {
            if let Some(other) = tuv.get("otherUsage").filter(|v| v.is_object()) {
                u.unattributed_input_tokens += j_int(other.get("inputTokens"));
                u.unattributed_output_tokens += j_int(other.get("outputTokens"));
            }
        }
        let status = tu
            .and_then(|x| x.get("usageStatus"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if status == "unavailable" {
            u.empty_usage_skipped += 1;
            continue;
        }
        if status != "complete" && status != "partial" {
            u.empty_usage_skipped += 1;
            continue;
        }
        if status == "partial" {
            u.partial_usage_turns += 1;
        }
        let tuv = tu.unwrap();
        let gross = j_int(tuv.get("inputTokens"));
        let cw = j_int(tuv.get("cacheCreationTokens"));
        let cr_cached = j_int(tuv.get("cachedInputTokens"));
        let cr = if cr_cached != 0 {
            cr_cached
        } else {
            j_int(tuv.get("cacheReadTokens"))
        };
        let net_i = (gross - cw - cr).max(0);
        let out_tok = j_int(tuv.get("outputTokens"));
        let rsn = j_int(tuv.get("reasoningTokens"));
        if gross + out_tok + cr + cw + rsn <= 0 {
            u.empty_usage_skipped += 1;
            continue;
        }
        u.input_tokens += net_i;
        u.cache_creation_input_tokens += cw;
        u.cache_read_input_tokens += cr;
        u.output_tokens += out_tok;
        u.reasoning_output_tokens += rsn;
        u.assistant_msgs += 1;
        let tm = t3::turn_model(Some(tuv), &turn_payload, default_model);
        if !tm.is_empty() {
            u.models.insert(tm.clone());
        }
        u.bucket(&tm).add(net_i, cw, cr, out_tok, 0);
    }
    u
}

fn resolve_t3_thread_default_model(
    con: &rusqlite::Connection,
    db_path: &Path,
    tid: &str,
) -> String {
    let mut sel_model = String::new();
    if let Ok(tpl) = con.query_row(
        &format!(
            "select payload_json from {} where thread_id = ?1",
            t3::T3_THREADS
        ),
        params![tid],
        |r| Ok(t3::parse_json_col(r.get_ref(0)?)),
    ) {
        if let Some(m) = tpl
            .get("modelSelection")
            .and_then(|s| s.get("model"))
            .and_then(|v| v.as_str())
        {
            sel_model = m.to_string();
        }
    }
    if !sel_model.is_empty() {
        return crate::pricing::normalize(&sel_model);
    }
    if t3::has_table_cached(db_path, con, t3::T3_PSESSIONS) {
        if let Ok((m_opt, pl)) = con.query_row(
            &format!(
                "select model, payload_json from {} where thread_id = ?1 order by updated_at limit 1",
                t3::T3_PSESSIONS
            ),
            params![tid],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    t3::parse_json_col(row.get_ref(1)?),
                ))
            },
        ) {
            let pl_m = pl.get("model").and_then(|v| v.as_str());
            let raw = t3::first_nonempty(&[m_opt.as_deref(), pl_m]);
            if !raw.is_empty() {
                return crate::pricing::normalize(raw);
            }
        }
    }
    String::new()
}

fn t3_segments_for_native(
    db_path: &Path,
    root_thread_id: &str,
    native_id: &str,
) -> (Vec<String>, Option<TokenUsage>) {
    let Ok(con) = t3::connect_ro(db_path) else {
        return (Vec::new(), None);
    };
    if !t3::has_table(&con, t3::T3_PTHREADS) {
        return (Vec::new(), None);
    }
    let sql = format!(
        "select provider_thread_id, thread_id, payload_json from {} where thread_id = ?1",
        t3::T3_PTHREADS
    );
    let Ok(mut stmt) = con.prepare(&sql) else {
        return (Vec::new(), None);
    };
    let Ok(rows) = stmt.query_map(params![root_thread_id], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            t3::parse_json_col(row.get_ref(2)?),
        ))
    }) else {
        return (Vec::new(), None);
    };
    let collected: Vec<(String, String, Value)> = rows.flatten().collect();
    drop(stmt);

    let mut matched: Vec<(String, String)> = Vec::new();
    for (ptid, tid, payload) in collected {
        let nid = payload
            .get("nativeThreadRef")
            .and_then(|r| r.get("nativeId"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if nid != native_id {
            continue;
        }
        let default_model = resolve_t3_thread_default_model(&con, db_path, &tid);
        matched.push((ptid, default_model));
    }
    drop(con);

    if matched.is_empty() {
        return (Vec::new(), None);
    }
    let mut ptids = Vec::with_capacity(matched.len());
    let mut usages = Vec::with_capacity(matched.len());
    for (ptid, default_model) in matched {
        usages.push(t3_segment_usage(db_path, &ptid, &default_model));
        ptids.push(ptid);
    }
    (ptids, Some(TokenUsage::merge_many(&usages)))
}

fn scan_t3_diff_rows(rows: &[(String, String)]) -> SessionLoc {
    let mut acc = LocAccumulator::new();
    for (status, payload_str) in rows {
        if !status.eq_ignore_ascii_case("completed") {
            continue;
        }
        let Ok(o) = serde_json::from_str::<Value>(payload_str) else {
            continue;
        };
        let diff = o.get("diffStr").and_then(|v| v.as_str()).unwrap_or("");
        let fp = t3::item_path(&o);
        if diff.trim().is_empty() || fp.is_empty() {
            continue;
        }
        let (adds, dels) = t3::unified_diff_counts(diff);
        if adds != 0 || dels != 0 {
            acc.on_tool_use(
                "Edit",
                &json!({
                    "file_path": fp,
                    "old_string": "x\n".repeat(dels.max(0) as usize),
                    "new_string": "x\n".repeat(adds.max(0) as usize),
                }),
                None,
            );
        }
    }
    acc.finish()
}

fn t3_segment_file_change_rows(db_path: &Path, provider_thread_id: &str) -> Option<Vec<(String, String)>> {
    let wal = cache::sqlite_wal_signature(db_path);
    let extra = format!("t3_segment_file_rows:{provider_thread_id}|wal:{wal:?}");
    cache::get_or_compute(db_path, &extra, || {
        let con = t3::connect_ro(db_path).ok()?;
        let sql = format!(
            "select i.status, cast(i.payload_json as text) \
             from {} i join {} pt on i.provider_turn_id = pt.provider_turn_id \
             where pt.provider_thread_id = ?1 and i.type = 'file_change' \
             order by i.ordinal",
            t3::T3_ITEMS,
            t3::T3_PTURNS
        );
        let mut stmt = con.prepare(&sql).ok()?;
        let rows = stmt
            .query_map(params![provider_thread_id], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                ))
            })
            .ok()?;
        Some(rows.flatten().collect())
    })
}

fn t3_thread_file_change_rows(db_path: &Path, thread_id: &str) -> Option<Vec<(String, String)>> {
    let wal = cache::sqlite_wal_signature(db_path);
    let extra = format!("t3_thread_file_rows:{thread_id}|wal:{wal:?}");
    cache::get_or_compute(db_path, &extra, || {
        let con = t3::connect_ro(db_path).ok()?;
        let sql = format!(
            "select status, cast(payload_json as text) from {} \
             where thread_id = ?1 and type = 'file_change' order by ordinal",
            t3::T3_ITEMS
        );
        let mut stmt = con.prepare(&sql).ok()?;
        let rows = stmt
            .query_map(params![thread_id], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                ))
            })
            .ok()?;
        Some(rows.flatten().collect())
    })
}

fn norm_file_identity(path: &str) -> String {
    let mut p = path.trim().replace('/', "\\");
    let bytes = p.as_bytes();
    if bytes.len() >= 4 && bytes[0] == b'\\' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
        p.remove(0);
    }
    p.to_lowercase().trim_end_matches('\\').to_string()
}

pub fn t3_write_event_overlap(
    rows: &[(String, String)],
    native_events: &BTreeMap<String, (String, i64, i64)>,
) -> (i64, i64, i64) {
    let mut used: HashSet<String> = HashSet::new();
    let mut added = 0i64;
    let mut deleted = 0i64;
    let mut matched = 0i64;
    for (status, payload_str) in rows {
        if !status.eq_ignore_ascii_case("completed") {
            continue;
        }
        let Ok(o) = serde_json::from_str::<Value>(payload_str) else {
            continue;
        };
        let diff = o.get("diffStr").and_then(|v| v.as_str()).unwrap_or("");
        let fp = t3::item_path(&o);
        if diff.trim().is_empty() || fp.is_empty() {
            continue;
        }
        let (ta, td) = t3::unified_diff_counts(diff);
        if ta == 0 && td == 0 {
            continue;
        }
        let Some(ref_obj) = o.get("nativeItemRef").and_then(|v| v.as_object()) else {
            continue;
        };
        let strength = ref_obj
            .get("strength")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if !strength.eq_ignore_ascii_case("strong") {
            continue;
        }
        let cid = ref_obj
            .get("nativeId")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if cid.is_empty() || used.contains(cid) {
            continue;
        }
        let Some((nfp, na, nd)) = native_events.get(cid) else {
            continue;
        };
        if (ta, td) != (*na, *nd) || norm_file_identity(&fp) != norm_file_identity(nfp) {
            continue;
        }
        used.insert(cid.to_string());
        added += ta;
        deleted += td;
        matched += 1;
    }
    (added, deleted, matched)
}

fn with_antigravity_loc_event_overlap(
    mut row: ExecutionReconciliation,
    link: Option<&NativeLink>,
    rows: Option<&[(String, String)]>,
) -> ExecutionReconciliation {
    if row.source != "antigravity" || row.loc_status == "consistent" {
        return row;
    }
    let (Some(lnk), Some(fc_rows)) = (link, rows) else {
        return row;
    };
    let Some(path) = lnk.path.as_deref().filter(|_| lnk.exists) else {
        return row;
    };
    let wal = cache::sqlite_wal_signature(path);
    let extra = format!("antigravity_write_events|wal:{wal:?}");
    let events = cache::get_or_compute(path, &extra, || antigravity::successful_write_events(path));
    let (added, deleted, matched) = t3_write_event_overlap(fc_rows, &events);
    if matched > 0 {
        row.loc_overlap_added = added;
        row.loc_overlap_deleted = deleted;
        row.loc_matched_events = matched;
    }
    row
}

fn norm_user_msg(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn user_msg_overlap(a: &[(String, Option<i64>)], b: &[(String, Option<i64>)]) -> i64 {
    let mut remaining: Vec<(String, Option<i64>)> =
        b.iter().map(|(t, ts)| (norm_user_msg(t), *ts)).collect();
    let mut sorted_a: Vec<(String, Option<i64>)> =
        a.iter().map(|(t, ts)| (norm_user_msg(t), *ts)).collect();
    sorted_a.sort_by_key(|(_, ts)| ts.unwrap_or(0));

    let mut n = 0i64;
    for (text, ts) in sorted_a {
        if text.is_empty() {
            continue;
        }
        let mut best: Option<usize> = None;
        for (i, (nt, nts)) in remaining.iter().enumerate() {
            if nt != &text {
                continue;
            }
            if let (Some(t1), Some(t2)) = (ts, *nts) {
                if (t1 - t2).abs() > 2000 {
                    continue;
                }
            }
            let cand_dist = (nts.unwrap_or(0) - ts.unwrap_or(0)).abs();
            let replace = match best {
                None => true,
                Some(bi) => {
                    let prev_dist = (remaining[bi].1.unwrap_or(0) - ts.unwrap_or(0)).abs();
                    cand_dist < prev_dist
                }
            };
            if replace {
                best = Some(i);
            }
        }
        if let Some(bi) = best {
            remaining.remove(bi);
            n += 1;
        }
    }
    n
}

fn t3_segment_user_msgs(db_path: &Path, provider_thread_id: &str) -> Vec<(String, Option<i64>)> {
    let wal = cache::sqlite_wal_signature(db_path);
    let extra = format!("t3_segment_user_msgs:{provider_thread_id}|wal:{wal:?}");
    cache::get_or_compute(db_path, &extra, || {
        let Ok(con) = t3::connect_ro(db_path) else {
            return Vec::new();
        };
        let mut collected: Vec<Value> = Vec::new();
        if t3::has_table_cached(db_path, &con, t3::T3_PTURNS) {
            let joined_sql = format!(
                "select cast(i.payload_json as blob) \
                 from {} i left join {} pt on i.provider_turn_id = pt.provider_turn_id \
                 where i.type = 'user_message' \
                 and (pt.provider_thread_id = ?1 or json_extract(i.payload_json, '$.providerThreadId') = ?1) \
                 order by i.ordinal",
                t3::T3_ITEMS,
                t3::T3_PTURNS
            );
            if let Ok(mut stmt) = con.prepare(&joined_sql) {
                if let Ok(rows) = stmt.query_map(params![provider_thread_id], |row| {
                    Ok(t3::parse_json_col(row.get_ref(0)?))
                }) {
                    collected.extend(rows.flatten());
                }
            }
        } else {
            let fallback_sql = format!(
                "select cast(payload_json as blob) from {} \
                 where type = 'user_message' and json_extract(payload_json, '$.providerThreadId') = ?1 \
                 order by ordinal",
                t3::T3_ITEMS
            );
            if let Ok(mut stmt) = con.prepare(&fallback_sql) {
                if let Ok(rows) = stmt.query_map(params![provider_thread_id], |row| {
                    Ok(t3::parse_json_col(row.get_ref(0)?))
                }) {
                    collected.extend(rows.flatten());
                }
            }
        }
        let mut out = Vec::new();
        for o in collected {
            if !t3::is_real_user_message(&o, false) {
                continue;
            }
            let Some(text) = o.get("text").and_then(|v| v.as_str()) else {
                continue;
            };
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                let ts = parse_timestamp_ms(o.get("startedAt").or_else(|| o.get("createdAt")));
                out.push((trimmed.to_string(), ts));
            }
        }
        out
    })
}

fn antigravity_sub_sig(path: &Path) -> String {
    let main_wal = cache::sqlite_wal_signature(path);
    let mut parts = vec![format!("main_wal:{main_wal:?}")];
    for sub in antigravity::subagent_dbs(path) {
        let name = sub
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (mt, sz) = cache::stat_signature(&sub).unwrap_or((0, 0));
        let swal = cache::sqlite_wal_signature(&sub);
        parts.push(format!("{name}:{mt}:{sz}:{swal:?}"));
    }
    parts.join(",")
}

fn claude_subagent_files(main_path: &Path) -> Vec<PathBuf> {
    let (_, _, session_dir) = claude::session_artifacts(main_path);
    if session_dir.as_os_str().is_empty() {
        return Vec::new();
    }
    let sub_dir = session_dir.join("subagents");
    let Ok(rd) = std::fs::read_dir(&sub_dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension().and_then(|e| e.to_str()) == Some("jsonl")
                && p.file_name().and_then(|n| n.to_str()) != Some("journal.jsonl")
                && p.file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(crate::parse_util::is_safe_single_component)
        })
        .collect();
    out.sort();
    out
}

fn claude_sub_sig(subs: &[PathBuf]) -> String {
    let mut parts = Vec::with_capacity(subs.len());
    for sub in subs {
        let name = sub
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (mt, sz) = cache::stat_signature(sub).unwrap_or((0, 0));
        parts.push(format!("{name}:{mt}:{sz}"));
    }
    parts.join(",")
}

fn codex_sub_sig(path: &Path) -> String {
    let mut parts = Vec::new();
    for sub in codex::folded_children(path) {
        let name = sub
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (mt, sz) = cache::stat_signature(&sub).unwrap_or((0, 0));
        parts.push(format!("{name}:{mt}:{sz}"));
    }
    parts.join(",")
}

pub fn load_native_user_messages(link: &NativeLink) -> Vec<(String, Option<i64>)> {
    let Some(path) = link.path.as_deref().filter(|_| link.exists) else {
        return Vec::new();
    };
    if link.source == "antigravity" {
        let extra = format!("antigravity_scan:{}", antigravity_sub_sig(path));
        return cache::get_or_compute(path, &extra, || antigravity::scan_usage_loc(path, None)).2;
    }
    let sig = if path.extension().and_then(|e| e.to_str()) == Some("db") {
        format!("{:?}", cache::sqlite_wal_signature(path))
    } else {
        String::new()
    };
    let extra = format!(
        "native_user_msgs:{}:{}:{}",
        link.source, link.r#ref.native_id, sig
    );
    cache::get_or_compute(path, &extra, || {
        user_input::read_user_messages_timed(&link.source, Some(path), Some(&link.r#ref.native_id))
    })
}

pub fn load_native_usage_and_loc(link: &NativeLink) -> (Option<TokenUsage>, Option<SessionLoc>) {
    let Some(path) = link.path.as_deref().filter(|_| link.exists) else {
        return (None, None);
    };
    match link.source.as_str() {
        "claude" => {
            let subs = claude_subagent_files(path);
            let sub_sig = claude_sub_sig(&subs);
            let (u, sl) = cache::get_or_compute(
                path,
                &format!("claude_native_folded:{sub_sig}"),
                || {
                    let mut all_paths = Vec::with_capacity(1 + subs.len());
                    all_paths.push(path.to_path_buf());
                    all_paths.extend(subs.iter().cloned());
                    let mut usages = Vec::with_capacity(all_paths.len());
                    let mut slocs = Vec::new();
                    for p in &all_paths {
                        let (pu, psl) = claude::scan_session(p, true, false, true, None);
                        usages.push(pu);
                        if let Some(loc_v) = psl {
                            slocs.push(loc_v);
                        }
                    }
                    let merged_u = TokenUsage::merge_many(&usages);
                    let merged_loc = if slocs.is_empty() {
                        None
                    } else {
                        Some(crate::loc::merge_session_locs(&slocs))
                    };
                    (merged_u, merged_loc)
                },
            );
            (Some(u), sl)
        }
        "antigravity" => {
            let extra = format!("antigravity_scan:{}", antigravity_sub_sig(path));
            let scan =
                cache::get_or_compute(path, &extra, || antigravity::scan_usage_loc(path, None));
            (Some(scan.0), Some(scan.1.0))
        }
        "codex" => {
            let sub = codex_sub_sig(path);
            let u = cache::get_or_compute(path, &format!("codex_usage:{sub}"), || {
                codex::aggregate_usage(path)
            });
            let (sl, _) = cache::get_or_compute(path, &format!("codex_loc:{sub}"), || {
                codex::loc_scan(path)
            });
            (Some(u), Some(sl))
        }
        _ => (None, None),
    }
}

// ---------------------------------------------------------------------------
// Reconciliation classification & deduplication math
// ---------------------------------------------------------------------------

fn same_metered_usage(a: &TokenUsage, b: &TokenUsage) -> bool {
    a.input_tokens == b.input_tokens
        && a.cache_creation_input_tokens == b.cache_creation_input_tokens
        && a.cache_read_input_tokens == b.cache_read_input_tokens
        && a.output_tokens == b.output_tokens
}

fn native_covers_t3(t3u: &TokenUsage, native: &TokenUsage) -> bool {
    let pairs = [
        (t3u.input_tokens, native.input_tokens),
        (
            t3u.cache_creation_input_tokens,
            native.cache_creation_input_tokens,
        ),
        (t3u.cache_read_input_tokens, native.cache_read_input_tokens),
        (t3u.output_tokens, native.output_tokens),
    ];
    pairs.iter().all(|(t, n)| n >= t) && pairs.iter().any(|(t, n)| n > t)
}

#[allow(clippy::too_many_arguments)]
pub fn reconcile_execution(
    key: &str,
    native_id: &str,
    source: &str,
    t3_usage: Option<TokenUsage>,
    native_usage: Option<TokenUsage>,
    t3_loc: Option<&SessionLoc>,
    native_loc: Option<&SessionLoc>,
    t3_msgs: &[(String, Option<i64>)],
    native_msgs: &[(String, Option<i64>)],
    native_path: Option<PathBuf>,
) -> ExecutionReconciliation {
    let (ta, td) = t3_loc.map_or((0, 0), |l| (l.added, l.deleted));
    let (na, nd) = native_loc.map_or((0, 0), |l| (l.added, l.deleted));
    let loc_status = if t3_loc.is_none() || native_loc.is_none() {
        "unknown"
    } else if (ta, td) == (na, nd) {
        "consistent"
    } else {
        "divergent"
    };

    let (status, note) = match (&t3_usage, &native_usage) {
        (_, None) => ("native_missing", "T3 有 strong 引用，但本地原生计量不可用"),
        (t3_opt, Some(nu)) => {
            let t3_metered = t3_opt.as_ref().is_some_and(|u| u.assistant_msgs > 0);
            if !t3_metered {
                (
                    "native_authoritative",
                    "T3 该执行段未计量；原生源是唯一精确计量",
                )
            } else {
                let tu = t3_opt.as_ref().unwrap();
                if same_metered_usage(tu, nu) {
                    ("consistent", "两侧计费 Token 完全一致；原生源可作为权威明细")
                } else if tu.input_tokens + tu.cache_read_input_tokens
                    == nu.input_tokens + nu.cache_read_input_tokens
                    && tu.cache_creation_input_tokens == nu.cache_creation_input_tokens
                    && tu.output_tokens == nu.output_tokens
                {
                    (
                        "native_detailed",
                        "总量一致但 T3 缺缓存读拆分；原生源成本/缓存结构更精确",
                    )
                } else if native_covers_t3(tu, nu) {
                    (
                        "native_covering",
                        "原生用量逐字段覆盖 T3；T3 已计量部分是原生总账子集，原生额外部分保留",
                    )
                } else {
                    ("divergent", "两侧均有计量但数值不一致；禁止自动扣减")
                }
            }
        }
    };

    let exact_loc = loc_status == "consistent";
    let t3_tokens = t3_usage.as_ref().map_or(0, TokenUsage::total);
    let native_tokens = native_usage.as_ref().map_or(0, TokenUsage::total);
    let t3_cost_usd = t3_usage
        .as_ref()
        .filter(|u| u.assistant_msgs > 0)
        .map(|u| metrics::cost_usd(u, None));
    let native_cost_usd = native_usage
        .as_ref()
        .filter(|u| u.assistant_msgs > 0)
        .map(|u| metrics::cost_usd(u, None));

    ExecutionReconciliation {
        key: key.to_string(),
        native_id: native_id.to_string(),
        source: source.to_string(),
        status: status.to_string(),
        t3_usage,
        native_usage,
        note: note.to_string(),
        t3_tokens,
        native_tokens,
        t3_cost_usd,
        native_cost_usd,
        t3_loc_added: ta,
        t3_loc_deleted: td,
        native_loc_added: na,
        native_loc_deleted: nd,
        loc_status: loc_status.to_string(),
        loc_overlap_added: if exact_loc { ta } else { 0 },
        loc_overlap_deleted: if exact_loc { td } else { 0 },
        loc_matched_events: 0,
        t3_user_msgs: t3_msgs.len() as i64,
        native_user_msgs: native_msgs.len() as i64,
        user_msg_overlap: user_msg_overlap(t3_msgs, native_msgs),
        native_path,
    }
}

pub fn reconcile_orchestration(
    db_path: &Path,
    root_thread_id: &str,
    info: &OrchestrationInfo,
) -> Vec<ExecutionReconciliation> {
    let mut out = Vec::new();
    for nref in &info.native_refs {
        if nref.kind != "thread" || !nref.strength.eq_ignore_ascii_case("strong") {
            continue;
        }
        let link = resolve_native_ref(Some(nref));
        let inst_or_drv = if !nref.provider_instance_id.is_empty() {
            nref.provider_instance_id.as_str()
        } else {
            nref.driver.as_str()
        };
        let source = t3::provider_key(Some(inst_or_drv));
        let (ptids, t3u) = t3_segments_for_native(db_path, root_thread_id, &nref.native_id);
        let (nu, nl) = link
            .as_ref()
            .map_or((None, None), load_native_usage_and_loc);
        let fc_rows: Option<Vec<(String, String)>> = if ptids.is_empty() {
            None
        } else {
            let mut acc_rows = Vec::new();
            for id in &ptids {
                if let Some(r) = t3_segment_file_change_rows(db_path, id) {
                    acc_rows.extend(r);
                }
            }
            Some(acc_rows)
        };
        let t3l = fc_rows.as_deref().map(scan_t3_diff_rows);
        let mut tm = Vec::new();
        for id in &ptids {
            tm.extend(t3_segment_user_msgs(db_path, id));
        }
        let nm = link.as_ref().map_or_else(Vec::new, load_native_user_messages);
        let npath = link.as_ref().and_then(|l| l.path.clone());
        let row = reconcile_execution(
            &format!("root:{}", nref.native_id),
            &nref.native_id,
            &source,
            t3u,
            nu,
            t3l.as_ref(),
            nl.as_ref(),
            &tm,
            &nm,
            npath,
        );
        out.push(with_antigravity_loc_event_overlap(
            row,
            link.as_ref(),
            fc_rows.as_deref(),
        ));
    }

    for unit in &info.units {
        let Some(nref) = unit.native_ref.as_ref() else {
            continue;
        };
        if nref.kind != "thread" || !nref.strength.eq_ignore_ascii_case("strong") {
            continue;
        }
        let link = resolve_native_ref(Some(nref));
        let inst_or_drv = if !nref.provider_instance_id.is_empty() {
            nref.provider_instance_id.as_str()
        } else {
            nref.driver.as_str()
        };
        let source = t3::provider_key(Some(inst_or_drv));
        let t3u = t3::direct_usage_cached(db_path, &unit.unit_id, false).unwrap_or_else(|| {
            let mut fallback = TokenUsage {
                input_tokens: unit.input_tokens,
                cache_creation_input_tokens: unit.cache_creation_input_tokens,
                cache_read_input_tokens: unit.cache_read_input_tokens,
                output_tokens: unit.output_tokens,
                assistant_msgs: unit.assistant_turns,
                empty_usage_skipped: unit.empty_usage_skipped,
                partial_usage_turns: unit.partial_usage_turns,
                unattributed_input_tokens: unit.unattributed_input_tokens,
                unattributed_output_tokens: unit.unattributed_output_tokens,
                ..TokenUsage::default()
            };
            if !unit.model.is_empty() {
                fallback.models.insert(unit.model.clone());
                fallback.bucket(&unit.model).add(
                    unit.input_tokens,
                    unit.cache_creation_input_tokens,
                    unit.cache_read_input_tokens,
                    unit.output_tokens,
                    0,
                );
            }
            fallback
        });
        let (nu, nl) = link
            .as_ref()
            .map_or((None, None), load_native_usage_and_loc);
        let fc_rows = t3_thread_file_change_rows(db_path, &unit.unit_id);
        let t3l = fc_rows.as_deref().map(scan_t3_diff_rows);
        let tm = t3::read_user_messages_timed(db_path, &unit.unit_id);
        let nm = link.as_ref().map_or_else(Vec::new, load_native_user_messages);
        let npath = link.as_ref().and_then(|l| l.path.clone());
        let row = reconcile_execution(
            &format!("unit:{}", unit.unit_id),
            &nref.native_id,
            &source,
            Some(t3u),
            nu,
            t3l.as_ref(),
            nl.as_ref(),
            &tm,
            &nm,
            npath,
        );
        out.push(with_antigravity_loc_event_overlap(
            row,
            link.as_ref(),
            fc_rows.as_deref(),
        ));
    }
    out
}

pub fn reconciliation_ledger(rows: &[ExecutionReconciliation]) -> ReconciliationLedger {
    let mut out = ReconciliationLedger::default();
    let total_of = |u: Option<&TokenUsage>| -> i64 { u.map_or(0, TokenUsage::total) };
    for r in rows {
        match r.status.as_str() {
            "consistent" | "native_detailed" => {
                out.duplicate_t3 += total_of(r.t3_usage.as_ref());
            }
            "native_covering" => {
                let t = total_of(r.t3_usage.as_ref());
                let n = total_of(r.native_usage.as_ref());
                out.duplicate_t3 += t;
                out.native_only += (n - t).max(0);
            }
            "native_authoritative" => {
                out.native_only += total_of(r.native_usage.as_ref());
            }
            "native_missing" => {
                out.t3_only += total_of(r.t3_usage.as_ref());
            }
            "divergent" => {
                out.conflict += total_of(r.t3_usage.as_ref());
            }
            _ => {}
        }
    }
    out
}

pub fn dedupe_adjustments(
    rows: &[ExecutionReconciliation],
    present_native: &HashSet<(String, String)>,
) -> DedupeAdjustments {
    let mut out = DedupeAdjustments::default();
    for r in rows {
        let present = present_native.contains(&(r.source.clone(), r.native_id.clone()));
        if matches!(
            r.status.as_str(),
            "consistent" | "native_detailed" | "native_covering"
        ) {
            if present {
                if let Some(tu) = r.t3_usage.as_ref() {
                    out.usage = out.usage.merge(tu);
                    out.cost_usd += metrics::cost_usd(tu, None);
                }
                out.keys.push(r.key.clone());
            } else {
                out.skipped_absent_native.push(r.key.clone());
            }
        }
        if r.loc_overlap_added != 0 || r.loc_overlap_deleted != 0 {
            if present {
                out.loc_added += r.loc_overlap_added;
                out.loc_deleted += r.loc_overlap_deleted;
                out.loc_keys.push(r.key.clone());
            } else {
                out.loc_skipped_absent_native.push(r.key.clone());
            }
        }
        if present {
            out.user_msg_overlap += r.user_msg_overlap;
        }
    }
    out.loc_net = out.loc_added - out.loc_deleted;
    out
}

pub fn task_execution_counts(
    t3_task_count: usize,
    visible_native_keys: &HashSet<(String, String)>,
    linked_native_keys: &HashSet<(String, String)>,
) -> (usize, usize) {
    let unlinked_native = visible_native_keys.difference(linked_native_keys).count();
    let tasks = t3_task_count + unlinked_native;
    let executions = visible_native_keys.union(linked_native_keys).count();
    (tasks, executions)
}

pub fn subtract_usage(base: &TokenUsage, sub: &TokenUsage) -> TokenUsage {
    let mut out = base.clone();
    out.input_tokens = (out.input_tokens - sub.input_tokens).max(0);
    out.cache_creation_input_tokens =
        (out.cache_creation_input_tokens - sub.cache_creation_input_tokens).max(0);
    out.cache_read_input_tokens =
        (out.cache_read_input_tokens - sub.cache_read_input_tokens).max(0);
    out.output_tokens = (out.output_tokens - sub.output_tokens).max(0);
    out.cache_write_1h_tokens = (out.cache_write_1h_tokens - sub.cache_write_1h_tokens).max(0);
    out.assistant_msgs = (out.assistant_msgs - sub.assistant_msgs).max(0);
    for (model, mu) in &sub.per_model {
        if let Some(bm) = out.per_model.get_mut(model) {
            bm.input_tokens = (bm.input_tokens - mu.input_tokens).max(0);
            bm.cache_creation_input_tokens =
                (bm.cache_creation_input_tokens - mu.cache_creation_input_tokens).max(0);
            bm.cache_read_input_tokens =
                (bm.cache_read_input_tokens - mu.cache_read_input_tokens).max(0);
            bm.output_tokens = (bm.output_tokens - mu.output_tokens).max(0);
            bm.cache_write_1h_tokens = (bm.cache_write_1h_tokens - mu.cache_write_1h_tokens).max(0);
        }
    }
    out
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct T3OriginLink {
    pub t3_project_key: String,
    pub t3_project_name: String,
    pub t3_thread_id: String,
    pub t3_title: Option<String>,
    pub unit_id: Option<String>,
    pub unit_title: Option<String>,
    pub source: String,
    pub native_id: String,
    pub db_path: String,
}

pub fn reverse_t3_links_for_db(db_path: &Path) -> BTreeMap<(String, String), T3OriginLink> {
    if !db_path.is_file() {
        return BTreeMap::new();
    }
    let wal = cache::sqlite_wal_signature(db_path);
    let extra = format!("t3_reverse_links|wal:{wal:?}");
    cache::get_or_compute(db_path, &extra, || build_reverse_t3_links_uncached(db_path))
}

fn build_reverse_t3_links_uncached(db_path: &Path) -> BTreeMap<(String, String), T3OriginLink> {
    let mut out = BTreeMap::new();
    let Ok(con) = t3::connect_ro(db_path) else {
        return out;
    };
    if !t3::has_table(&con, t3::T3_THREADS) {
        return out;
    }
    let has_projects = t3::has_table(&con, t3::T3_PROJECTS);
    let thread_sql = if has_projects {
        format!(
            "select t.thread_id, t.project_id, t.title, p.title \
             from {} t left join {} p on p.project_id = t.project_id \
             where t.deleted_at is null and t.thread_id not like 'import:%'",
            t3::T3_THREADS,
            t3::T3_PROJECTS
        )
    } else {
        format!(
            "select thread_id, project_id, title, null \
             from {} where deleted_at is null and thread_id not like 'import:%'",
            t3::T3_THREADS
        )
    };
    let mut threads: HashMap<String, (String, Option<String>, Option<String>)> = HashMap::new();
    if let Ok(mut stmt) = con.prepare(&thread_sql) {
        if let Ok(rows) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        }) {
            for (tid, pid, t_title, p_title) in rows.flatten() {
                threads.insert(
                    tid,
                    (
                        pid,
                        t_title.filter(|s| !s.is_empty()),
                        p_title.filter(|s| !s.is_empty()),
                    ),
                );
            }
        }
    }

    let mut parent_map: HashMap<String, (String, Option<String>)> = HashMap::new();
    let mut raw_links: Vec<(String, String, String)> = Vec::new();
    if t3::has_table(&con, t3::T3_SUBAGENTS) {
        let sub_sql = format!(
            "select thread_id, child_thread_id, provider_instance_id, provider, driver, payload_json \
             from {} where child_thread_id is not null",
            t3::T3_SUBAGENTS
        );
        if let Ok(mut stmt) = con.prepare(&sub_sql) {
            if let Ok(rows) = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    row.get::<_, Option<String>>(4)?.unwrap_or_default(),
                    t3::parse_json_col(row.get_ref(5)?),
                ))
            }) {
                for (parent_tid, child_tid, p_inst, prov, drv, pl) in rows.flatten() {
                    if !parent_tid.is_empty() && !child_tid.is_empty() {
                        let edge_title = pl
                            .get("title")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        parent_map.insert(child_tid.clone(), (parent_tid, edge_title));
                    }
                    if let Some(nref) = pl.get("nativeThreadRef").and_then(|v| v.as_object()) {
                        let strength = nref
                            .get("strength")
                            .and_then(|v| v.as_str())
                            .unwrap_or("strong");
                        let nid = nref
                            .get("nativeId")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .trim();
                        if strength.eq_ignore_ascii_case("strong") && !nid.is_empty() {
                            let inst_cand = [
                                p_inst.as_str(),
                                pl.get("providerInstanceId")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or(""),
                                nref.get("driver").and_then(|v| v.as_str()).unwrap_or(""),
                                prov.as_str(),
                                drv.as_str(),
                            ]
                            .into_iter()
                            .find(|s| !s.is_empty())
                            .unwrap_or("");
                            let src = t3::provider_key(Some(inst_cand));
                            if !src.is_empty() && !child_tid.is_empty() {
                                raw_links.push((child_tid, src, nid.to_string()));
                            }
                        }
                    }
                }
            }
        }
    }

    if t3::has_table(&con, t3::T3_PTHREADS) {
        let pt_sql = format!(
            "select thread_id, provider_instance_id, payload_json from {}",
            t3::T3_PTHREADS
        );
        if let Ok(mut stmt) = con.prepare(&pt_sql) {
            if let Ok(rows) = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    t3::parse_json_col(row.get_ref(2)?),
                ))
            }) {
                for (tid, p_inst, pl) in rows.flatten() {
                    let Some(nref) = pl.get("nativeThreadRef").and_then(|v| v.as_object()) else {
                        continue;
                    };
                    let strength = nref
                        .get("strength")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if !strength.eq_ignore_ascii_case("strong") {
                        continue;
                    }
                    let nid = nref
                        .get("nativeId")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim();
                    if nid.is_empty() {
                        continue;
                    }
                    let inst_cand = [
                        p_inst.as_str(),
                        pl.get("providerInstanceId")
                            .and_then(|v| v.as_str())
                            .unwrap_or(""),
                        nref.get("driver").and_then(|v| v.as_str()).unwrap_or(""),
                    ]
                    .into_iter()
                    .find(|s| !s.is_empty())
                    .unwrap_or("");
                    let src = t3::provider_key(Some(inst_cand));
                    if !src.is_empty() {
                        raw_links.push((tid, src, nid.to_string()));
                    }
                }
            }
        }
    }
    drop(con);

    let db_str = db_path.to_string_lossy().into_owned();
    for (tid, src, nid) in raw_links {
        let mut root_tid = tid.clone();
        let mut first_edge_title: Option<String> = None;
        for hop in 0..32 {
            if let Some((parent, etitle)) = parent_map.get(&root_tid) {
                if hop == 0 {
                    first_edge_title = etitle.clone();
                }
                root_tid = parent.clone();
            } else {
                break;
            }
        }
        let Some((project_id, root_title, proj_title)) = threads.get(&root_tid) else {
            continue;
        };
        if project_id.is_empty() {
            continue;
        }
        let (unit_id, unit_title) = if root_tid != tid {
            let child_t = first_edge_title
                .or_else(|| threads.get(&tid).and_then(|(_, tt, _)| tt.clone()));
            (Some(tid), child_t)
        } else {
            (None, None)
        };
        out.entry((src.clone(), nid.clone()))
            .or_insert_with(|| T3OriginLink {
                t3_project_key: format!("t3::{project_id}"),
                t3_project_name: proj_title
                    .clone()
                    .unwrap_or_else(|| format!("T3 ({project_id})")),
                t3_thread_id: root_tid,
                t3_title: root_title.clone(),
                unit_id,
                unit_title,
                source: src,
                native_id: nid,
                db_path: db_str.clone(),
            });
    }
    out
}

pub fn resolve_t3_origin(source: &str, native_id: &str) -> Option<T3OriginLink> {
    let trimmed_id = native_id.trim();
    if trimmed_id.is_empty() || source.eq_ignore_ascii_case("t3") {
        return None;
    }
    let norm_src = t3::provider_key(Some(source));
    if norm_src.is_empty() {
        return None;
    }
    let db = crate::paths::t3_state_db()?;
    reverse_t3_links_for_db(&db)
        .get(&(norm_src, trimmed_id.to_string()))
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn test_reverse_t3_origin_resolves_root_and_delegated_subagent() {
        let tmp_db = std::env::temp_dir().join(format!(
            "tcer_t3_reverse_test_{}.sqlite",
            std::process::id()
        ));
        let _ = fs::remove_file(&tmp_db);
        {
            let con = Connection::open(&tmp_db).expect("open temp sqlite");
            con.execute_batch(
                "create table projection_projects (project_id text primary key, title text, workspace_root text, deleted_at text, archived_at text);
                 create table orchestration_v2_projection_threads (thread_id text primary key, project_id text, title text, deleted_at text, payload_json text);
                 create table orchestration_v2_projection_subagents (subagent_id text primary key, thread_id text, child_thread_id text, provider_instance_id text, provider text, driver text, payload_json text);
                 create table orchestration_v2_projection_provider_threads (provider_thread_id text primary key, thread_id text, provider_instance_id text, payload_json text);
                 insert into projection_projects values ('proj-1', 'TCER', '/work/TCER', null, null);
                 insert into orchestration_v2_projection_threads values ('t3-root', 'proj-1', '双平面重构工作流', null, '{}');
                 insert into orchestration_v2_projection_threads values ('t3-child', 'proj-1', '子任务验证', null, '{\"lineage\":{\"relationshipToParent\":\"subagent\"}}');
                 insert into orchestration_v2_projection_subagents values ('sub-1', 't3-root', 't3-child', 'codex', 'codex', 'codex', '{\"title\":\"Codex 回归验证\"}');
                 insert into orchestration_v2_projection_provider_threads values ('pt-1', 't3-root', 'claudeAgent_default', '{\"nativeThreadRef\":{\"nativeId\":\"c-sess-root\",\"strength\":\"strong\",\"driver\":\"claude\"}}');
                 insert into orchestration_v2_projection_provider_threads values ('pt-2', 't3-child', 'codex', '{\"nativeThreadRef\":{\"nativeId\":\"cx-uuid-1\",\"strength\":\"strong\",\"driver\":\"codex\"}}');",
            )
            .expect("seed schema");
        }

        let map = reverse_t3_links_for_db(&tmp_db);
        let root_hit = map
            .get(&("claude".to_string(), "c-sess-root".to_string()))
            .expect("root claude link");
        assert_eq!(root_hit.t3_project_key, "t3::proj-1");
        assert_eq!(root_hit.t3_thread_id, "t3-root");
        assert_eq!(root_hit.unit_id, None);

        let sub_hit = map
            .get(&("codex".to_string(), "cx-uuid-1".to_string()))
            .expect("delegated codex link");
        assert_eq!(sub_hit.t3_thread_id, "t3-root");
        assert_eq!(sub_hit.unit_id.as_deref(), Some("t3-child"));
        assert_eq!(sub_hit.unit_title.as_deref(), Some("Codex 回归验证"));

        let _ = fs::remove_file(&tmp_db);
    }
}
