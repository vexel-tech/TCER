//! Concept Alignment incremental rebuild pipeline & consent-withdrawal cascade purge (`concepts/pipeline.py`).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rusqlite::{Connection, params};
use serde_json::{Value, json};
use tcer_core::termbase::Termbase;

use crate::auth::now_epoch_s;
use crate::concepts::{governance, ingest, lexicon, schema, signals};
use crate::db::{Db, canonical_person, canonical_project, round_n};
use crate::sha1::sha1_hex;

const DERIVED_BY_ORIGIN: &[&str] = &[
    "misread_event",
    "substitution_event",
    "fidelity_event",
    "session_context_obs",
];

#[derive(Default)]
struct PipelineState {
    running: bool,
    last_run_at: Option<i64>,
    last_stats: Option<Value>,
    last_error: Option<String>,
}

pub struct ConceptPipeline {
    rebuild_lock: Mutex<()>,
    state: Mutex<PipelineState>,
    pending: Mutex<bool>,
    condvar: Condvar,
    worker_started: AtomicBool,
}

impl Default for ConceptPipeline {
    fn default() -> Self {
        Self::new()
    }
}

impl ConceptPipeline {
    pub fn new() -> Self {
        Self {
            rebuild_lock: Mutex::new(()),
            state: Mutex::new(PipelineState::default()),
            pending: Mutex::new(false),
            condvar: Condvar::new(),
            worker_started: AtomicBool::new(false),
        }
    }

    pub fn rebuild(&self, db: &Db, full: bool) -> Result<Value, String> {
        let _guard = self.rebuild_lock.lock().unwrap_or_else(|e| e.into_inner());
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.running = true;
        }
        let t0 = Instant::now();
        let res = rebuild_db(db, full);
        let secs = round_n(t0.elapsed().as_secs_f64(), 2);
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.running = false;
        st.last_run_at = Some(now_epoch_s());
        match res {
            Ok(mut stats) => {
                if let Some(obj) = stats.as_object_mut() {
                    obj.insert("seconds".into(), json!(secs));
                }
                st.last_stats = Some(stats.clone());
                st.last_error = None;
                Ok(stats)
            }
            Err(err) => {
                st.last_error = Some(err.clone());
                Err(err)
            }
        }
    }

    pub fn schedule(self: &Arc<Self>, db: Db) {
        {
            let mut p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            *p = true;
            self.condvar.notify_one();
        }
        if !self.worker_started.swap(true, Ordering::SeqCst) {
            let this = Arc::clone(self);
            let spawned = thread::Builder::new()
                .name("concepts-rebuild".to_string())
                .spawn(move || {
                    loop {
                        {
                            let mut p = this.pending.lock().unwrap_or_else(|e| e.into_inner());
                            while !*p {
                                p = this.condvar.wait(p).unwrap_or_else(|e| e.into_inner());
                            }
                        }
                        thread::sleep(Duration::from_millis(250));
                        {
                            let mut p = this.pending.lock().unwrap_or_else(|e| e.into_inner());
                            *p = false;
                        }
                        let _ = this.rebuild(&db, false);
                    }
                });
            if spawned.is_err() {
                self.worker_started.store(false, Ordering::SeqCst);
            }
        }
    }

    pub fn status(&self, db: &Db) -> Value {
        let last_meta = db
            .connect()
            .ok()
            .and_then(|conn| schema::get_meta(&conn, "last_rebuild_at", "").ok())
            .and_then(|s| s.parse::<i64>().ok());
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        json!({
            "running": st.running,
            "last_rebuild_at": last_meta.or(st.last_run_at),
            "last_stats": st.last_stats,
            "last_error": st.last_error,
        })
    }
}

pub fn content_hash(raw_json: &str, extra: &str) -> String {
    let mut bytes = Vec::with_capacity(raw_json.len() + 1 + extra.len());
    bytes.extend_from_slice(raw_json.as_bytes());
    bytes.push(b'|');
    bytes.extend_from_slice(extra.as_bytes());
    sha1_hex(&bytes)
}

pub fn purge_origin(conn: &Connection, origin: &str, origin_ref: &str) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM term_usage WHERE utterance_id IN (\
         SELECT id FROM utterance WHERE origin=?1 AND origin_ref=?2)",
        params![origin, origin_ref],
    )?;
    conn.execute(
        "DELETE FROM utterance WHERE origin=?1 AND origin_ref=?2",
        params![origin, origin_ref],
    )?;
    if origin == "upload" {
        for table in DERIVED_BY_ORIGIN {
            conn.execute(
                &format!("DELETE FROM {table} WHERE origin_ref=?1"),
                params![origin_ref],
            )?;
        }
        conn.execute(
            "DELETE FROM session_facet WHERE origin_ref=?1",
            params![origin_ref],
        )?;
    }
    conn.execute(
        "DELETE FROM concept_processed WHERE origin=?1 AND origin_ref=?2",
        params![origin, origin_ref],
    )?;
    Ok(())
}

struct UploadSourceRow {
    id: i64,
    uploaded_by: String,
    person: Option<String>,
    project: Option<String>,
    ts: Option<i64>,
    visibility: String,
    raw_json: String,
}

struct DocSourceRow {
    id: i64,
    uploaded_by: String,
    visibility: String,
    text: String,
    uploaded_at: i64,
}

struct UploadProcessStats {
    usages: usize,
    misreads: usize,
}

fn process_upload(
    conn: &Connection,
    row: &UploadSourceRow,
    tb: &Termbase,
    person: &str,
    project: &str,
    lex_v: i64,
) -> rusqlite::Result<UploadProcessStats> {
    let ref_id = row.id.to_string();
    purge_origin(conn, "upload", &ref_id)?;

    let data: Value = serde_json::from_str(&row.raw_json).unwrap_or_else(|_| json!({}));
    let empty_blocks = Vec::new();
    let blocks = data
        .get("conversation")
        .and_then(|v| v.as_array())
        .unwrap_or(&empty_blocks);
    let items = ingest::split_conversation(blocks);

    let sid = data
        .get("session_id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&ref_id);
    let src_name = data
        .get("source")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown");
    let session_key = format!("{src_name}:{sid}");
    let owner = row.uploaded_by.as_str();
    let public = if row.visibility == "public" { 1i64 } else { 0i64 };

    for obs in ingest::extract_context_observations(blocks, row.ts) {
        let mut obs_slugs_set = BTreeSet::new();
        for h in lexicon::find_hits(&obs.text, tb) {
            if h.term.status == "active" {
                obs_slugs_set.insert(h.term.slug);
            }
        }
        let obs_slugs: Vec<String> = obs_slugs_set.into_iter().collect();
        let slugs_json = serde_json::to_string(&obs_slugs).unwrap_or_else(|_| "[]".to_string());
        conn.execute(
            "INSERT OR REPLACE INTO session_context_obs(\
             origin_ref, session_key, project, ts, channel, file_hint, complete_body, slugs_json\
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                ref_id,
                session_key,
                project,
                obs.ts.or(row.ts),
                obs.channel,
                obs.file_hint,
                obs.complete_body,
                slugs_json,
            ],
        )?;
    }

    let mut idx_to_uid: HashMap<usize, i64> = HashMap::new();
    let mut hits: HashMap<usize, BTreeSet<String>> = HashMap::new();
    let mut n_usage = 0usize;

    for (i, it) in items.iter().enumerate() {
        if matches!(it.kind.as_str(), "read" | "edit") {
            continue;
        }
        conn.execute(
            "INSERT INTO utterance(\
             origin, origin_ref, block_idx, session_key, owner, person, project, \
             speaker, user_turn, ts, public, text\
             ) VALUES ('upload', ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                ref_id,
                it.block_idx as i64,
                session_key,
                owner,
                person,
                project,
                it.kind,
                it.user_turn,
                it.ts.or(row.ts),
                public,
                it.text,
            ],
        )?;
        let uid = conn.last_insert_rowid();
        idx_to_uid.insert(i, uid);

        let found = lexicon::find_hits(&it.text, tb);
        if !found.is_empty() {
            let mut slug_set = BTreeSet::new();
            for h in found {
                slug_set.insert(h.term.slug.clone());
                conn.execute(
                    "INSERT OR IGNORE INTO term_usage(\
                     utterance_id, term_slug, surface, char_start, char_end\
                     ) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        uid,
                        h.term.slug,
                        h.matched_label,
                        h.start as i64,
                        h.end as i64
                    ],
                )?;
                n_usage += 1;
            }
            hits.insert(i, slug_set);
        }
    }

    let sess_cost = data.get("cost_usd").and_then(|v| v.as_f64());
    let sess_tok = data
        .get("total_tokens")
        .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)));
    let turn_stats = data
        .get("turn_stats")
        .and_then(|v| v.as_array())
        .map(Vec::as_slice);

    let mis = signals::misread_events(&items, &hits, sess_cost, sess_tok, turn_stats);
    let n_misreads = mis.len();
    for e in mis {
        let Some(&u_uid) = idx_to_uid.get(&e.usage_idx) else {
            continue;
        };
        let Some(&c_uid) = idx_to_uid.get(&e.correction_idx) else {
            continue;
        };
        conn.execute(
            "INSERT INTO misread_event(\
             origin_ref, session_key, owner, person, project, term_slug, \
             usage_utt_id, correction_utt_id, user_turns_between, ai_blocks_between, \
             cost_usd_est, tokens_est, cost_precision, evidence\
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                ref_id,
                session_key,
                owner,
                person,
                project,
                e.slug,
                u_uid,
                c_uid,
                e.user_turns_between,
                e.ai_blocks_between,
                e.cost_usd_est,
                e.tokens_est,
                e.cost_precision,
                e.evidence,
            ],
        )?;
    }

    for e in signals::substitution_events(&items, &hits) {
        let (Some(&u_uid), Some(&ai_uid)) =
            (idx_to_uid.get(&e.user_idx), idx_to_uid.get(&e.ai_idx))
        else {
            continue;
        };
        conn.execute(
            "INSERT INTO substitution_event(\
             origin_ref, owner, person, project, from_slug, to_slug, user_utt_id, ai_utt_id\
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                ref_id,
                owner,
                person,
                project,
                e.from_slug,
                e.to_slug,
                u_uid,
                ai_uid
            ],
        )?;
    }

    for e in signals::fidelity_events(&items, &hits) {
        let Some(&uid) = idx_to_uid.get(&e.idx) else {
            continue;
        };
        let exp_json = serde_json::to_string(&e.expected).unwrap_or_else(|_| "[]".to_string());
        let kept_json = serde_json::to_string(&e.kept).unwrap_or_else(|_| "[]".to_string());
        conn.execute(
            "INSERT INTO fidelity_event(\
             origin_ref, owner, person, project, utt_id, expected_json, kept_json\
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![ref_id, owner, person, project, uid, exp_json, kept_json],
        )?;
    }

    let max_turn = items.iter().map(|it| it.user_turn).max().unwrap_or(-1) + 1;
    let raw_source = data
        .get("source")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    for (fname, fval) in [
        ("user_turns", max_turn.to_string()),
        ("source", raw_source.to_string()),
    ] {
        conn.execute(
            "INSERT OR REPLACE INTO session_facet(session_key, origin_ref, name, value) \
             VALUES(?1, ?2, ?3, ?4)",
            params![session_key, ref_id, fname, fval],
        )?;
    }

    conn.execute(
        "INSERT OR REPLACE INTO concept_processed(\
         origin, origin_ref, content_hash, lexicon_version, processed_at\
         ) VALUES ('upload', ?1, ?2, ?3, ?4)",
        params![
            ref_id,
            content_hash(&row.raw_json, &row.visibility),
            lex_v,
            now_epoch_s()
        ],
    )?;

    Ok(UploadProcessStats {
        usages: n_usage,
        misreads: n_misreads,
    })
}

fn process_document(
    conn: &Connection,
    doc: &DocSourceRow,
    tb: &Termbase,
    lex_v: i64,
) -> rusqlite::Result<usize> {
    let ref_id = doc.id.to_string();
    purge_origin(conn, "doc", &ref_id)?;

    let public = if doc.visibility == "public" { 1i64 } else { 0i64 };
    let mut n = 0usize;
    let paras: Vec<&str> = doc
        .text
        .split("\n\n")
        .filter(|p| !p.trim().is_empty())
        .collect();

    for (i, p) in paras.into_iter().enumerate() {
        let t = ingest::clean_text(p);
        if t.is_empty() {
            continue;
        }
        conn.execute(
            "INSERT INTO utterance(\
             origin, origin_ref, block_idx, owner, speaker, ts, public, text\
             ) VALUES ('doc', ?1, ?2, ?3, 'doc', ?4, ?5, ?6)",
            params![ref_id, i as i64, doc.uploaded_by, doc.uploaded_at, public, t],
        )?;
        let uid = conn.last_insert_rowid();
        for h in lexicon::find_hits(&t, tb) {
            conn.execute(
                "INSERT OR IGNORE INTO term_usage(\
                 utterance_id, term_slug, surface, char_start, char_end\
                 ) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    uid,
                    h.term.slug,
                    h.matched_label,
                    h.start as i64,
                    h.end as i64
                ],
            )?;
        }
        n += 1;
    }

    conn.execute(
        "INSERT OR REPLACE INTO concept_processed(\
         origin, origin_ref, content_hash, lexicon_version, processed_at\
         ) VALUES ('doc', ?1, ?2, ?3, ?4)",
        params![
            ref_id,
            content_hash(&doc.text, &doc.visibility),
            lex_v,
            now_epoch_s()
        ],
    )?;
    Ok(n)
}

fn mine_candidates_db(conn: &Connection, tb: &Termbase) -> rusqlite::Result<usize> {
    let mut user_utts = Vec::new();
    {
        let mut stmt =
            conn.prepare("SELECT text, person, project FROM utterance WHERE speaker='user'")?;
        let rows = stmt.query_map([], |r| {
            Ok(lexicon::UserUtteranceSample {
                text: r.get(0)?,
                person: r.get(1)?,
                project: r.get(2)?,
            })
        })?;
        for r in rows {
            user_utts.push(r?);
        }
    }

    let mut bg = Vec::new();
    {
        let mut stmt = conn
            .prepare("SELECT text FROM utterance WHERE speaker='assistant' LIMIT 20000")?;
        for r in stmt.query_map([], |r| r.get::<_, String>(0))? {
            bg.push(r?);
        }
    }

    let mut ident_src = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT text FROM utterance WHERE speaker IN ('assistant', 'subagent_prompt') LIMIT 20000",
        )?;
        for r in stmt.query_map([], |r| r.get::<_, String>(0))? {
            ident_src.push(r?);
        }
    }

    let mut stop = HashSet::new();
    {
        let mut stmt = conn.prepare("SELECT word FROM lexicon_stopword")?;
        for r in stmt.query_map([], |r| r.get::<_, String>(0))? {
            stop.insert(r?);
        }
    }

    let idents = lexicon::extract_identifiers(&ident_src);
    let known = lexicon::known_label_set(tb);
    let cands = lexicon::mine_candidates(&user_utts, &bg, &known, &idents, &stop);

    let mut decisions: HashMap<String, String> = HashMap::new();
    {
        let mut stmt = conn.prepare("SELECT surface, status FROM candidate_decision")?;
        for r in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (surf, st) = r?;
            decisions.insert(surf, st);
        }
    }

    let now = now_epoch_s();
    conn.execute("DELETE FROM term_candidate", [])?;
    for c in &cands {
        let persons_json =
            serde_json::to_string(&c.persons).unwrap_or_else(|_| "[]".to_string());
        let nearest = lexicon::nearest_slug(&c.surface, tb);
        let status = decisions
            .get(&c.surface)
            .map(String::as_str)
            .unwrap_or("new");
        conn.execute(
            "INSERT INTO term_candidate(\
             surface, g2, freq, n_persons, n_projects, persons_json, nearest_slug, status, updated_at\
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                c.surface,
                c.g2,
                c.freq as i64,
                c.persons.len() as i64,
                c.projects.len() as i64,
                persons_json,
                nearest,
                status,
                now,
            ],
        )?;
    }

    Ok(cands.len())
}

pub fn rebuild_db(db: &Db, full: bool) -> Result<Value, String> {
    let tb = governance::termbase(db, true);
    let mut conn = db.connect().map_err(|e| e.to_string())?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;

    let lex_v = schema::lexicon_version(&tx).map_err(|e| e.to_string())?;

    let mut processed_map: HashMap<(String, String), (String, i64)> = HashMap::new();
    {
        let mut stmt = tx
            .prepare(
                "SELECT origin, origin_ref, content_hash, lexicon_version FROM concept_processed",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for item in rows {
            let (orig, oref, chash, lv) = item.map_err(|e| e.to_string())?;
            processed_map.insert((orig, oref), (chash, lv));
        }
    }

    let (amap_p, _, amap_u) = crate::db::alias_maps_conn(&tx).map_err(|e| e.to_string())?;
    let fmap = crate::db::feishu_name_map_conn(&tx).map_err(|e| e.to_string())?;

    let mut upload_rows = Vec::new();
    {
        let mut stmt = tx
            .prepare(
                "SELECT id, uploaded_by, person, project, ts, visibility, raw_json \
                 FROM uploads WHERE kind='session' AND semantic_consent=1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(UploadSourceRow {
                    id: r.get(0)?,
                    uploaded_by: r.get(1)?,
                    person: r.get(2)?,
                    project: r.get(3)?,
                    ts: r.get(4)?,
                    visibility: r
                        .get::<_, Option<String>>(5)?
                        .unwrap_or_else(|| "private".to_string()),
                    raw_json: r.get(6)?,
                })
            })
            .map_err(|e| e.to_string())?;
        for item in rows {
            upload_rows.push(item.map_err(|e| e.to_string())?);
        }
    }

    let mut live_uploads: HashSet<String> = HashSet::new();
    let mut n_processed = 0usize;
    let mut n_skipped = 0usize;
    let mut n_purged = 0usize;
    let mut n_usages = 0usize;
    let mut n_misreads = 0usize;
    let mut n_documents = 0usize;

    for r in &upload_rows {
        if !r.raw_json.contains("\"conversation\"") {
            continue;
        }
        let ref_id = r.id.to_string();
        live_uploads.insert(ref_id.clone());
        let h = content_hash(&r.raw_json, &r.visibility);
        if !full
            && processed_map
                .get(&("upload".to_string(), ref_id.clone()))
                .is_some_and(|(ch, lv)| ch == &h && *lv == lex_v)
        {
            n_skipped += 1;
            continue;
        }
        let person = canonical_person(r.person.as_deref(), &amap_u, Some(&fmap));
        let project = canonical_project(r.project.as_deref(), &amap_p);
        let res = process_upload(&tx, r, &tb, &person, &project, lex_v)
            .map_err(|e| e.to_string())?;
        n_processed += 1;
        n_usages += res.usages;
        n_misreads += res.misreads;
    }

    for (orig, oref) in processed_map.keys() {
        if orig == "upload" && !live_uploads.contains(oref) {
            purge_origin(&tx, "upload", oref).map_err(|e| e.to_string())?;
            n_purged += 1;
        }
    }

    let mut docs = Vec::new();
    {
        let mut stmt = tx
            .prepare(
                "SELECT id, uploaded_by, visibility, text, uploaded_at FROM source_document",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(DocSourceRow {
                    id: r.get(0)?,
                    uploaded_by: r.get(1)?,
                    visibility: r
                        .get::<_, Option<String>>(2)?
                        .unwrap_or_else(|| "public".to_string()),
                    text: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    uploaded_at: r.get(4)?,
                })
            })
            .map_err(|e| e.to_string())?;
        for item in rows {
            docs.push(item.map_err(|e| e.to_string())?);
        }
    }

    let mut live_docs: HashSet<String> = HashSet::new();
    for d in &docs {
        let ref_id = d.id.to_string();
        live_docs.insert(ref_id.clone());
        let h = content_hash(&d.text, &d.visibility);
        if !full
            && processed_map
                .get(&("doc".to_string(), ref_id.clone()))
                .is_some_and(|(ch, lv)| ch == &h && *lv == lex_v)
        {
            continue;
        }
        process_document(&tx, d, &tb, lex_v).map_err(|e| e.to_string())?;
        n_documents += 1;
    }

    for (orig, oref) in processed_map.keys() {
        if orig == "doc" && !live_docs.contains(oref) {
            purge_origin(&tx, "doc", oref).map_err(|e| e.to_string())?;
        }
    }

    let n_candidates = mine_candidates_db(&tx, &tb).map_err(|e| e.to_string())?;
    schema::set_meta(&tx, "last_rebuild_at", &now_epoch_s().to_string())
        .map_err(|e| e.to_string())?;

    tx.commit().map_err(|e| e.to_string())?;

    Ok(json!({
        "processed": n_processed,
        "skipped": n_skipped,
        "purged": n_purged,
        "usages": n_usages,
        "misreads": n_misreads,
        "documents": n_documents,
        "candidates": n_candidates,
        "lexicon_version": lex_v,
    }))
}
