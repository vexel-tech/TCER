//! Three-perspective payload builders: Personal, Organization Overview, and Manager Diagnosis (`concepts/views.py`).
//!
//! Every aggregated output passes through `disclosure` (Redline R3).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use rusqlite::params;
use serde_json::{Value, json};

use crate::auth::now_epoch_s;
use crate::concepts::disclosure::{self, EVIDENCE_CHARS, EvidenceCandidate};
use crate::concepts::{governance, profile, rbac, signals};
use crate::db::{Db, median_slice, round_n};

const DAY: i64 = 86_400;

struct ConceptLabelInfo {
    label: String,
    status: String,
    definition: String,
}

fn load_labels(db: &Db) -> HashMap<String, ConceptLabelInfo> {
    let mut out = HashMap::new();
    for c in governance::list_concepts(db, true) {
        let slug = c
            .get("slug")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let label = c
            .pointer("/entry/pref_label")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&slug)
            .to_string();
        let status = c
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("active")
            .to_string();
        let definition = c
            .pointer("/entry/definition")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        out.insert(
            slug,
            ConceptLabelInfo {
                label,
                status,
                definition,
            },
        );
    }
    out
}

fn anchor_ts(db: &Db) -> i64 {
    db.connect()
        .ok()
        .and_then(|conn| {
            conn.query_row(
                "SELECT MAX(ts) FROM utterance WHERE origin='upload'",
                [],
                |r| r.get::<_, Option<i64>>(0),
            )
            .ok()
            .flatten()
        })
        .filter(|&t| t > 0)
        .unwrap_or_else(now_epoch_s)
}

fn semantic_placeholder() -> Value {
    json!({
        "enabled": false,
        "note": "义项判定（语义层）尚未启用：需配置判定模型并通过 POC 门禁后，才会输出「用法与基线的差异」「各职能理解分布」与 2×2 诊断象限。",
    })
}

// ===========================================================================
// 1. Personal View (`/api/concepts/me`)
// ===========================================================================
struct MisreadRow {
    slug: String,
    evidence: String,
    cost_usd_est: Option<f64>,
    tokens_est: Option<i64>,
    cost_precision: String,
    usage_text: String,
    correction_text: String,
    ts: Option<i64>,
}

pub fn personal(db: &Db, username: &str) -> Value {
    let labels = load_labels(db);
    let persons = profile::persons_of_user(db, username);
    let profs = profile::all_profiles(db);
    let my_prof = profs
        .get(username)
        .or_else(|| persons.iter().find_map(|p| profs.get(p)))
        .or_else(|| {
            profs
                .values()
                .find(|p| p.username.as_deref() == Some(username))
        });

    if my_prof.is_some_and(|p| p.personal_opt_out) {
        let fn_key = my_prof.and_then(|p| p.function.as_deref());
        return json!({
            "username": username,
            "persons": persons,
            "opted_out": true,
            "profile": {
                "function": fn_key,
                "function_label": profile::function_label(fn_key),
                "function_source": my_prof.map(|p| p.function_source.as_str()),
                "team": my_prof.and_then(|p| p.team.as_deref()),
                "personal_opt_out": true,
            },
            "consent": profile::consent_summary(db, username),
            "terms": [],
            "richness": {
                "concepts_used": 0,
                "note": "你已开启个人概念画像退出（personal_opt_out），个人概念明细已隐藏。",
            },
            "ai_misreads": [],
            "substitutions": [],
            "fidelity": {
                "dispatches": 0,
                "expected": 0,
                "kept": 0,
                "ratio": null,
            },
            "private_jargon": [],
            "disputes": governance::list_disputes(db, None, None, Some(username)),
            "grants": rbac::grants_of(db, username),
            "access_log": disclosure::access_log_for(db, username, 30),
            "semantic": semantic_placeholder(),
        });
    }

    let mut my_usage: HashMap<String, (usize, usize)> = HashMap::new();
    let mut team_use: HashMap<String, (usize, usize)> = HashMap::new();
    let mut team_mis: HashMap<String, usize> = HashMap::new();
    let mut mis_rows: Vec<MisreadRow> = Vec::new();
    let mut subs: Vec<Value> = Vec::new();
    let mut fid_dispatches = 0usize;
    let mut exp_n = 0usize;
    let mut kept_n = 0usize;
    let mut ignored: HashSet<String> = HashSet::new();
    let mut raw_cands: Vec<(String, usize, usize, usize, String, Option<String>, String)> =
        Vec::new();

    if let Ok(conn) = db.connect() {
        if let Ok(mut stmt) = conn.prepare(
            "SELECT tu.term_slug, COUNT(*), COUNT(DISTINCT u.session_key) \
             FROM term_usage tu JOIN utterance u ON u.id=tu.utterance_id \
             WHERE u.owner=?1 AND u.speaker='user' GROUP BY tu.term_slug",
        ) {
            if let Ok(rows) = stmt.query_map(params![username], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)? as usize,
                    r.get::<_, i64>(2)? as usize,
                ))
            }) {
                for (slug, n, sess) in rows.flatten() {
                    my_usage.insert(slug, (n, sess));
                }
            }
        }

        if let Ok(mut stmt) = conn.prepare(
            "SELECT tu.term_slug, COUNT(*), \
             COUNT(DISTINCT CASE WHEN u.owner IS NOT NULL AND u.owner<>'' AND u.owner<>'anonymous' THEN u.owner ELSE NULLIF(u.person, '') END) \
             FROM term_usage tu \
             JOIN utterance u ON u.id=tu.utterance_id \
             WHERE u.speaker='user' GROUP BY tu.term_slug",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)? as usize,
                    r.get::<_, i64>(2)? as usize,
                ))
            }) {
                for (slug, n, owners) in rows.flatten() {
                    team_use.insert(slug, (n, owners));
                }
            }
        }

        if let Ok(mut stmt) =
            conn.prepare("SELECT term_slug, COUNT(*) FROM misread_event GROUP BY term_slug")
        {
            if let Ok(rows) =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as usize)))
            {
                for (slug, n) in rows.flatten() {
                    team_mis.insert(slug, n);
                }
            }
        }

        if let Ok(mut stmt) = conn.prepare(
            "SELECT m.term_slug, m.evidence, m.cost_usd_est, m.tokens_est, m.cost_precision, \
             uu.text, cu.text, uu.ts \
             FROM misread_event m \
             JOIN utterance uu ON uu.id=m.usage_utt_id \
             JOIN utterance cu ON cu.id=m.correction_utt_id \
             WHERE m.owner=?1 ORDER BY uu.ts DESC",
        ) {
            if let Ok(rows) = stmt.query_map(params![username], |r| {
                Ok(MisreadRow {
                    slug: r.get(0)?,
                    evidence: r.get(1)?,
                    cost_usd_est: r.get(2)?,
                    tokens_est: r.get(3)?,
                    cost_precision: r
                        .get::<_, Option<String>>(4)?
                        .unwrap_or_else(|| "block_share_est".into()),
                    usage_text: r.get(5)?,
                    correction_text: r.get(6)?,
                    ts: r.get(7)?,
                })
            }) {
                mis_rows.extend(rows.flatten());
            }
        }

        if let Ok(mut stmt) = conn.prepare(
            "SELECT from_slug, to_slug, COUNT(*) AS n FROM substitution_event \
             WHERE owner=?1 GROUP BY from_slug, to_slug ORDER BY n DESC LIMIT 20",
        ) {
            if let Ok(rows) = stmt.query_map(params![username], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            }) {
                for (frm, to, n) in rows.flatten() {
                    let from_lbl = labels
                        .get(&frm)
                        .map(|i| i.label.clone())
                        .unwrap_or_else(|| frm.clone());
                    let to_lbl = labels
                        .get(&to)
                        .map(|i| i.label.clone())
                        .unwrap_or_else(|| to.clone());
                    subs.push(json!({
                        "from_slug": frm,
                        "to_slug": to,
                        "n": n,
                        "from_label": from_lbl,
                        "to_label": to_lbl,
                    }));
                }
            }
        }

        if let Ok(mut stmt) =
            conn.prepare("SELECT expected_json, kept_json FROM fidelity_event WHERE owner=?1")
        {
            if let Ok(rows) = stmt.query_map(params![username], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            }) {
                for (ej, kj) in rows.flatten() {
                    fid_dispatches += 1;
                    exp_n += serde_json::from_str::<Vec<String>>(&ej)
                        .map(|v| v.len())
                        .unwrap_or(0);
                    kept_n += serde_json::from_str::<Vec<String>>(&kj)
                        .map(|v| v.len())
                        .unwrap_or(0);
                }
            }
        }

        if let Ok(mut stmt) =
            conn.prepare("SELECT surface FROM candidate_ignore WHERE owner=?1")
        {
            if let Ok(rows) = stmt.query_map(params![username], |r| r.get::<_, String>(0)) {
                ignored.extend(rows.flatten());
            }
        }

        if let Ok(mut stmt) = conn.prepare(
            "SELECT surface, freq, n_persons, n_projects, persons_json, nearest_slug, status \
             FROM term_candidate WHERE status<>'rejected' ORDER BY g2 DESC",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)? as usize,
                    r.get::<_, i64>(2)? as usize,
                    r.get::<_, i64>(3)? as usize,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, String>(6)?,
                ))
            }) {
                raw_cands.extend(rows.flatten());
            }
        }
    }

    let mut by_slug: BTreeMap<String, Vec<MisreadRow>> = BTreeMap::new();
    for r in mis_rows {
        by_slug.entry(r.slug.clone()).or_default().push(r);
    }

    let mut ai_misreads: Vec<Value> = Vec::new();
    for (slug, evs) in &by_slug {
        let uses = my_usage
            .get(slug)
            .map(|(n, _)| *n)
            .filter(|&n| n > 0)
            .unwrap_or(evs.len());
        let has_cost = evs.iter().any(|e| e.cost_usd_est.is_some());
        let cost = if has_cost {
            Some(round_n(
                evs.iter().filter_map(|e| e.cost_usd_est).sum::<f64>(),
                4,
            ))
        } else {
            None
        };
        let tok_est = if has_cost {
            Some(evs.iter().filter_map(|e| e.tokens_est).sum::<i64>())
        } else {
            None
        };
        let exact_cnt = evs
            .iter()
            .filter(|e| matches!(e.cost_precision.as_str(), "exact_turn" | "exact_ts"))
            .count();
        let strong_cnt = evs.iter().filter(|e| e.evidence == "rementioned").count();
        let team_rate = team_use
            .get(slug)
            .copied()
            .filter(|&(tu, owners)| tu > 0 && disclosure::aggregate_ok(owners))
            .map(|(tu, _)| round_n((team_mis.get(slug).copied().unwrap_or(0) as f64) / (tu as f64), 3));

        let mut examples = Vec::new();
        let mut seen_ex = HashSet::new();
        for e in evs {
            let key = (e.usage_text.clone(), e.correction_text.clone());
            if seen_ex.insert(key) {
                examples.push(json!({
                    "usage": disclosure::snippet(&e.usage_text, None, None, EVIDENCE_CHARS),
                    "correction": disclosure::snippet(&e.correction_text, None, None, EVIDENCE_CHARS),
                    "evidence": e.evidence,
                    "ts": e.ts,
                }));
                if examples.len() >= 3 {
                    break;
                }
            }
        }

        ai_misreads.push(json!({
            "slug": slug,
            "label": labels.get(slug).map(|i| i.label.as_str()).unwrap_or(slug.as_str()),
            "in_termbase": labels.get(slug).is_some_and(|i| i.status == "active"),
            "events": evs.len(),
            "uses": uses,
            "rate": if uses > 0 { Some(round_n((evs.len() as f64) / (uses as f64), 3)) } else { None },
            "strong_events": strong_cnt,
            "exact_events": exact_cnt,
            "team_rate": team_rate,
            "cost_usd_est": cost,
            "tokens_est": tok_est,
            "examples": examples,
        }));
    }

    ai_misreads.sort_by(|a, b| {
        let ea = a.get("events").and_then(|v| v.as_i64()).unwrap_or(0);
        let eb = b.get("events").and_then(|v| v.as_i64()).unwrap_or(0);
        let ca = a
            .get("cost_usd_est")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let cb = b
            .get("cost_usd_est")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        eb.cmp(&ea)
            .then_with(|| cb.partial_cmp(&ca).unwrap_or(std::cmp::Ordering::Equal))
    });

    let my_person_set: HashSet<&str> = persons.iter().map(String::as_str).collect();
    let mut private_jargon = Vec::new();
    for (surface, freq, n_persons, n_projects, pjson, nearest_slug, status) in raw_cands {
        if ignored.contains(&surface) {
            continue;
        }
        let c_persons: Vec<String> = serde_json::from_str(&pjson).unwrap_or_default();
        if !c_persons.iter().any(|p| my_person_set.contains(p.as_str())) {
            continue;
        }
        let is_pub = disclosure::candidate_public(n_persons, n_projects);
        if !is_pub {
            let nearest_lbl = nearest_slug
                .as_deref()
                .and_then(|ns| labels.get(ns))
                .map(|i| i.label.clone());
            private_jargon.push(json!({
                "surface": surface,
                "freq": freq,
                "n_persons": n_persons,
                "public": false,
                "nearest_slug": nearest_slug,
                "nearest_label": nearest_lbl,
                "status": status,
            }));
            if private_jargon.len() >= 30 {
                break;
            }
        }
    }

    let mut sorted_usage: Vec<(&String, &(usize, usize))> = my_usage.iter().collect();
    sorted_usage.sort_by(|a, b| b.1.0.cmp(&a.1.0).then_with(|| a.0.cmp(b.0)));

    let mut terms = Vec::with_capacity(sorted_usage.len());
    for (slug, &(uses, sessions)) in sorted_usage {
        let info = labels.get(slug);
        terms.push(json!({
            "slug": slug,
            "label": info.map(|i| i.label.as_str()).unwrap_or(slug.as_str()),
            "status": info.map(|i| i.status.as_str()),
            "definition": info.map(|i| i.definition.as_str()).unwrap_or(""),
            "uses": uses,
            "sessions": sessions,
            "misreads": by_slug.get(slug).map_or(0, |v| v.len()),
        }));
    }

    let fn_key = my_prof.and_then(|p| p.function.as_deref());
    let fid_ratio = if exp_n > 0 {
        Some(round_n((kept_n as f64) / (exp_n as f64), 3))
    } else {
        None
    };

    json!({
        "username": username,
        "persons": persons,
        "profile": {
            "function": fn_key,
            "function_label": profile::function_label(fn_key),
            "function_source": my_prof.map(|p| p.function_source.as_str()),
            "team": my_prof.and_then(|p| p.team.as_deref()),
            "personal_opt_out": my_prof.is_some_and(|p| p.personal_opt_out),
        },
        "consent": profile::consent_summary(db, username),
        "terms": terms,
        "richness": {
            "concepts_used": my_usage.len(),
            "note": "你用到的团队概念越多样越好——丰富度高是优点，不是偏差。",
        },
        "ai_misreads": ai_misreads,
        "substitutions": subs,
        "fidelity": {
            "dispatches": fid_dispatches,
            "expected": exp_n,
            "kept": kept_n,
            "ratio": fid_ratio,
        },
        "private_jargon": private_jargon,
        "disputes": governance::list_disputes(db, None, None, Some(username)),
        "grants": rbac::grants_of(db, username),
        "access_log": disclosure::access_log_for(db, username, 30),
        "semantic": semantic_placeholder(),
    })
}

// ===========================================================================
// 2. Organization Overview (`/api/concepts/org` & `/api/concepts/concept`)
// ===========================================================================
#[derive(Default)]
struct ConceptUsageStat {
    n: usize,
    persons: usize,
    projects: usize,
    sessions: usize,
    last_ts: Option<i64>,
    misreads: usize,
    doc_mentions: usize,
}

fn concept_usage_stats(db: &Db) -> HashMap<String, ConceptUsageStat> {
    let mut out: HashMap<String, ConceptUsageStat> = HashMap::new();
    let Ok(conn) = db.connect() else {
        return out;
    };

    if let Ok(mut stmt) = conn.prepare(
        "SELECT tu.term_slug, COUNT(*), \
         COUNT(DISTINCT CASE WHEN u.owner IS NOT NULL AND u.owner<>'' AND u.owner<>'anonymous' THEN u.owner ELSE NULLIF(u.person, '') END), \
         COUNT(DISTINCT u.project), \
         COUNT(DISTINCT u.session_key), MAX(u.ts) \
         FROM term_usage tu JOIN utterance u ON u.id=tu.utterance_id \
         WHERE u.speaker='user' GROUP BY tu.term_slug",
    ) {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)? as usize,
                r.get::<_, i64>(2)? as usize,
                r.get::<_, i64>(3)? as usize,
                r.get::<_, i64>(4)? as usize,
                r.get::<_, Option<i64>>(5)?,
            ))
        }) {
            for (slug, n, persons, projects, sessions, last_ts) in rows.flatten() {
                let e = out.entry(slug).or_default();
                e.n = n;
                e.persons = persons;
                e.projects = projects;
                e.sessions = sessions;
                e.last_ts = last_ts;
            }
        }
    }

    if let Ok(mut stmt) =
        conn.prepare("SELECT term_slug, COUNT(*) FROM misread_event GROUP BY term_slug")
    {
        if let Ok(rows) =
            stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as usize)))
        {
            for (slug, mis) in rows.flatten() {
                out.entry(slug).or_default().misreads = mis;
            }
        }
    }

    if let Ok(mut stmt) = conn.prepare(
        "SELECT tu.term_slug, COUNT(*) FROM term_usage tu \
         JOIN utterance u ON u.id=tu.utterance_id \
         WHERE u.speaker='doc' GROUP BY tu.term_slug",
    ) {
        if let Ok(rows) =
            stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as usize)))
        {
            for (slug, dm) in rows.flatten() {
                out.entry(slug).or_default().doc_mentions = dm;
            }
        }
    }

    out
}

pub fn org_overview(db: &Db) -> Value {
    let stats = concept_usage_stats(db);
    let mut concepts = Vec::new();
    for c in governance::list_concepts(db, true) {
        let slug = c
            .get("slug")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let e = c.get("entry").unwrap_or(&Value::Null);
        let s = stats.get(&slug);
        let n = s.map_or(0, |x| x.n);
        let persons = s.map_or(0, |x| x.persons);
        let projects = s.map_or(0, |x| x.projects);
        let mis = s.map_or(0, |x| x.misreads);
        let doc_mentions = s.map_or(0, |x| x.doc_mentions);
        let last_ts = s.and_then(|x| x.last_ts);

        let misread_rate = if n > 0 && persons >= disclosure::CANDIDATE_MIN_PERSONS {
            Some(round_n((mis as f64) / (n as f64), 3))
        } else {
            None
        };

        concepts.push(json!({
            "slug": slug,
            "label": e.get("pref_label").and_then(|v| v.as_str()).filter(|x| !x.is_empty()).unwrap_or(&slug),
            "term_en": e.get("term_en").and_then(|v| v.as_str()).unwrap_or(""),
            "status": c.get("status").and_then(|v| v.as_str()).unwrap_or("active"),
            "version": c.get("version").and_then(|v| v.as_i64()).unwrap_or(1),
            "mda_layer": e.get("mda_layer").and_then(|v| v.as_str()).unwrap_or(""),
            "owner": c.get("owner"),
            "definition": e.get("definition").and_then(|v| v.as_str()).unwrap_or(""),
            "alt_labels": e.get("alt_labels").cloned().unwrap_or_else(|| json!([])),
            "n_renderings": e.get("renderings").and_then(|v| v.as_object()).map_or(0, |m| m.len()),
            "n_misconceptions": e.get("misconceptions").and_then(|v| v.as_array()).map_or(0, |a| a.len()),
            "uses": n,
            "persons": persons,
            "projects": projects,
            "doc_mentions": doc_mentions,
            "misread_rate": misread_rate,
            "last_ts": last_ts,
        }));
    }

    concepts.sort_by(|a, b| {
        let da = a.get("status").and_then(|v| v.as_str()) == Some("deprecated");
        let db_ = b.get("status").and_then(|v| v.as_str()) == Some("deprecated");
        let ua = a.get("uses").and_then(|v| v.as_i64()).unwrap_or(0);
        let ub = b.get("uses").and_then(|v| v.as_i64()).unwrap_or(0);
        let sa = a.get("slug").and_then(|v| v.as_str()).unwrap_or("");
        let sb = b.get("slug").and_then(|v| v.as_str()).unwrap_or("");
        da.cmp(&db_).then_with(|| ub.cmp(&ua)).then_with(|| sa.cmp(sb))
    });

    let mut projects = Vec::new();
    if let Ok(conn) = db.connect() {
        if let Ok(mut stmt) = conn.prepare(
            "SELECT DISTINCT project FROM utterance \
             WHERE origin='upload' AND project IS NOT NULL AND project<>'' ORDER BY project",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
                projects.extend(rows.flatten());
            }
        }
    }

    json!({
        "concepts": concepts,
        "projects": projects,
        "cooccurrence": cooccurrence(db, 3),
        "trend": trend(db, 6, 8),
        "health": governance::health(db),
        "candidates": candidates_public(db),
        "semantic": semantic_placeholder(),
        "rules": disclosure::rules(),
    })
}

pub fn concept_detail(db: &Db, slug: &str) -> Option<Value> {
    let c = governance::get_concept(db, slug)?;
    let fmap = profile::function_map(db, true);

    let mut ev_rows = Vec::new();
    let mut by_fn: BTreeMap<String, (usize, usize)> = BTreeMap::new();

    if let Ok(conn) = db.connect() {
        if let Ok(mut stmt) = conn.prepare(
            "SELECT u.text, u.project, u.ts, u.public, tu.char_start, tu.char_end \
             FROM term_usage tu JOIN utterance u ON u.id=tu.utterance_id \
             WHERE tu.term_slug=?1 AND u.speaker IN ('user', 'doc') \
             ORDER BY u.ts DESC LIMIT 400",
        ) {
            if let Ok(rows) = stmt.query_map(params![slug], |r| {
                Ok(EvidenceCandidate {
                    text: r.get(0)?,
                    project: r.get(1)?,
                    ts: r.get(2)?,
                    public: r.get::<_, i64>(3).unwrap_or(0) != 0,
                    char_start: r.get::<_, Option<i64>>(4)?.map(|v| v.max(0) as usize),
                    char_end: r.get::<_, Option<i64>>(5)?.map(|v| v.max(0) as usize),
                })
            }) {
                ev_rows.extend(rows.flatten());
            }
        }

        if let Ok(mut stmt) = conn.prepare(
            "SELECT u.person, COUNT(*) FROM term_usage tu \
             JOIN utterance u ON u.id=tu.utterance_id \
             WHERE tu.term_slug=?1 AND u.speaker='user' GROUP BY u.person",
        ) {
            if let Ok(rows) = stmt.query_map(params![slug], |r| {
                Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)? as usize))
            }) {
                for (p_opt, n) in rows.flatten() {
                    let fn_k = p_opt
                        .as_deref()
                        .and_then(|p| fmap.get(p))
                        .cloned()
                        .unwrap_or_else(|| "unknown".to_string());
                    let entry = by_fn.entry(fn_k).or_insert((0, 0));
                    entry.0 += n;
                    entry.1 += 1;
                }
            }
        }
    }

    let mut functions = Vec::new();
    let mut other_uses = 0usize;
    let mut other_persons = 0usize;

    for (fn_k, (uses, persons)) in by_fn {
        if fn_k != "unknown" && disclosure::function_stats_ok(uses, persons) {
            functions.push(json!({
                "function": fn_k,
                "label": profile::function_label(Some(&fn_k)),
                "uses": uses,
                "persons": persons,
            }));
        } else {
            other_uses += uses;
            other_persons += persons;
        }
    }
    functions.sort_by(|a, b| {
        let ua = a.get("uses").and_then(|v| v.as_i64()).unwrap_or(0);
        let ub = b.get("uses").and_then(|v| v.as_i64()).unwrap_or(0);
        ub.cmp(&ua)
    });
    if other_uses > 0 {
        if other_persons >= disclosure::CANDIDATE_MIN_PERSONS {
            functions.push(json!({
                "function": "other",
                "label": "其他 / 未设置职能",
                "uses": other_uses,
                "persons": other_persons,
                "merged": true,
            }));
        } else {
            functions.push(json!({
                "function": "other",
                "label": "其他 / 未设置职能",
                "uses": null,
                "persons": null,
                "merged": true,
                "suppressed": true,
                "reason": disclosure::SUPPRESSED,
            }));
        }
    }

    let all_stats = concept_usage_stats(db);
    let st = all_stats.get(slug);
    let co_all = cooccurrence(db, 3);
    let cooccurs: Vec<Value> = co_all
        .get("edges")
        .and_then(|v| v.as_array())
        .map(|edges| {
            edges
                .iter()
                .filter(|e| {
                    e.get("a").and_then(|v| v.as_str()) == Some(slug)
                        || e.get("b").and_then(|v| v.as_str()) == Some(slug)
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default();

    let disputes: Vec<Value> = governance::list_disputes(db, Some(slug), None, None)
        .into_iter()
        .map(|d| {
            json!({
                "id": d["id"],
                "body": d["body"],
                "status": d["status"],
                "reply": d["reply"],
                "created_at": d["created_at"],
                "resolved_at": d["resolved_at"],
            })
        })
        .collect();

    let open_proposals: Vec<Value> = governance::list_proposals(db, Some("open"))
        .into_iter()
        .filter(|p| p.get("slug").and_then(|v| v.as_str()) == Some(slug))
        .collect();

    let evidence_hidden = ev_rows.iter().filter(|r| !r.public).count();
    let st_persons = st.map_or(0, |x| x.persons);
    let st_misreads = if st_persons >= disclosure::CANDIDATE_MIN_PERSONS {
        json!(st.map_or(0, |x| x.misreads))
    } else {
        Value::Null
    };

    Some(json!({
        "concept": c,
        "history": governance::history(db, slug),
        "disputes": disputes,
        "stats": {
            "uses": st.map_or(0, |x| x.n),
            "persons": st_persons,
            "projects": st.map_or(0, |x| x.projects),
            "sessions": st.map_or(0, |x| x.sessions),
            "misreads": st_misreads,
            "doc_mentions": st.map_or(0, |x| x.doc_mentions),
        },
        "functions": functions,
        "evidence": disclosure::public_evidence(&ev_rows),
        "evidence_hidden": evidence_hidden,
        "cooccurs": cooccurs,
        "open_proposals": open_proposals,
        "semantic": semantic_placeholder(),
    }))
}

pub fn candidates_public(db: &Db) -> Vec<Value> {
    let labels = load_labels(db);
    let mut out = Vec::new();
    let Ok(conn) = db.connect() else {
        return out;
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT surface, g2, freq, n_persons, n_projects, nearest_slug, status \
         FROM term_candidate WHERE status<>'rejected' ORDER BY g2 DESC",
    ) else {
        return out;
    };
    let Ok(rows) = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<f64>>(1)?,
            r.get::<_, i64>(2)? as usize,
            r.get::<_, i64>(3)? as usize,
            r.get::<_, i64>(4)? as usize,
            r.get::<_, Option<String>>(5)?,
            r.get::<_, String>(6)?,
        ))
    }) else {
        return out;
    };

    for (surface, g2, freq, n_persons, n_projects, nearest_slug, status) in rows.flatten() {
        if !disclosure::candidate_public(n_persons, n_projects) {
            continue;
        }
        let nearest_lbl = nearest_slug
            .as_deref()
            .and_then(|ns| labels.get(ns))
            .map(|i| i.label.clone());
        out.push(json!({
            "surface": surface,
            "g2": g2,
            "freq": freq,
            "n_persons": n_persons,
            "n_projects": n_projects,
            "nearest_slug": nearest_slug,
            "nearest_label": nearest_lbl,
            "status": status,
        }));
        if out.len() >= 100 {
            break;
        }
    }
    out
}

pub fn cooccurrence(db: &Db, min_count: usize) -> Value {
    let mut per: HashMap<i64, BTreeSet<String>> = HashMap::new();
    if let Ok(conn) = db.connect() {
        if let Ok(mut stmt) = conn.prepare(
            "SELECT tu.utterance_id, tu.term_slug FROM term_usage tu \
             JOIN utterance u ON u.id=tu.utterance_id WHERE u.speaker IN ('user', 'doc')",
        ) {
            if let Ok(rows) =
                stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            {
                for (uid, slug) in rows.flatten() {
                    per.entry(uid).or_default().insert(slug);
                }
            }
        }
    }

    let n = per.len();
    let mut single: HashMap<String, usize> = HashMap::new();
    let mut pair: HashMap<(String, String), usize> = HashMap::new();

    for s in per.values() {
        let vec: Vec<&String> = s.iter().collect();
        for &a in &vec {
            *single.entry(a.clone()).or_insert(0) += 1;
        }
        for i in 0..vec.len() {
            for j in (i + 1)..vec.len() {
                *pair.entry((vec[i].clone(), vec[j].clone())).or_insert(0) += 1;
            }
        }
    }

    let mut edges = Vec::new();
    if n > 0 {
        let nf = n as f64;
        for ((a, b), c) in pair {
            if c < min_count {
                continue;
            }
            let p_ab = (c as f64) / nf;
            let p_a = (single[&a] as f64) / nf;
            let p_b = (single[&b] as f64) / nf;
            let npmi = if p_ab >= 1.0 {
                1.0
            } else {
                (p_ab / (p_a * p_b)).ln() / -p_ab.ln()
            };
            edges.push(json!({
                "a": a,
                "b": b,
                "count": c,
                "npmi": round_n(npmi, 3),
            }));
        }
    }

    edges.sort_by(|x, y| {
        let nx = x.get("npmi").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let ny = y.get("npmi").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let cx = x.get("count").and_then(|v| v.as_i64()).unwrap_or(0);
        let cy = y.get("count").and_then(|v| v.as_i64()).unwrap_or(0);
        ny.partial_cmp(&nx)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| cy.cmp(&cx))
    });
    edges.truncate(200);

    let mut nodes_vec: Vec<(String, usize)> = single.into_iter().collect();
    nodes_vec.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    nodes_vec.truncate(80);
    let nodes: Vec<Value> = nodes_vec
        .into_iter()
        .map(|(slug, count)| json!({ "slug": slug, "count": count }))
        .collect();

    json!({
        "nodes": nodes,
        "edges": edges,
    })
}

pub fn trend(db: &Db, months: i64, top: usize) -> Value {
    let since = anchor_ts(db) - months * 31 * DAY;
    let mut rows: Vec<(String, String, i64)> = Vec::new();
    if let Ok(conn) = db.connect() {
        if let Ok(mut stmt) = conn.prepare(
            "SELECT tu.term_slug, strftime('%Y-%m', u.ts, 'unixepoch') AS m, COUNT(*) \
             FROM term_usage tu JOIN utterance u ON u.id=tu.utterance_id \
             WHERE u.speaker='user' AND u.ts>=?1 GROUP BY tu.term_slug, m",
        ) {
            if let Ok(qrows) = stmt.query_map(params![since], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    r.get::<_, i64>(2)?,
                ))
            }) {
                for (slug, m, n) in qrows.flatten() {
                    if !m.is_empty() {
                        rows.push((slug, m, n));
                    }
                }
            }
        }
    }

    let mut totals: HashMap<String, i64> = HashMap::new();
    let mut months_set: BTreeSet<String> = BTreeSet::new();
    for (slug, m, n) in &rows {
        *totals.entry(slug.clone()).or_insert(0) += *n;
        months_set.insert(m.clone());
    }

    let mut keep_vec: Vec<(String, i64)> = totals.into_iter().collect();
    keep_vec.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    keep_vec.truncate(top);
    let keep: Vec<String> = keep_vec.into_iter().map(|(s, _)| s).collect();
    let months_axis: Vec<String> = months_set.into_iter().collect();

    let mut series_map: HashMap<String, HashMap<String, i64>> = HashMap::new();
    for s in &keep {
        series_map.insert(s.clone(), HashMap::new());
    }
    for (slug, m, n) in rows {
        if let Some(m_map) = series_map.get_mut(&slug) {
            m_map.insert(m, n);
        }
    }

    let labels = load_labels(db);
    let series: Vec<Value> = keep
        .into_iter()
        .map(|s| {
            let m_map = &series_map[&s];
            let vals: Vec<i64> = months_axis
                .iter()
                .map(|m| m_map.get(m).copied().unwrap_or(0))
                .collect();
            let lbl = labels
                .get(&s)
                .map(|i| i.label.clone())
                .unwrap_or_else(|| s.clone());
            json!({
                "slug": s,
                "label": lbl,
                "values": vals,
            })
        })
        .collect();

    json!({
        "months": months_axis,
        "series": series,
    })
}

// ===========================================================================
// 3. Context Coverage & Before/After Intervention Effects
// ===========================================================================
#[derive(Debug, Clone)]
pub struct ContextCoverageInfo {
    pub status: &'static str,
    pub t0: Option<i64>,
    pub t0_source: Option<&'static str>,
}

pub fn project_context_coverage(
    db: &Db,
    project: Option<&str>,
) -> BTreeMap<(String, String), ContextCoverageInfo> {
    let proj_amap = db.get_aliases("project").unwrap_or_default();
    let proj_canon = project
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|p| crate::db::canonical_project(Some(p), &proj_amap));
    let proj_filter = proj_canon.as_deref();
    let mut by_proj_obs: HashMap<String, Vec<(i64, bool, HashSet<String>)>> = HashMap::new();
    let mut utterance_projs: BTreeSet<String> = BTreeSet::new();

    if let Ok(conn) = db.connect() {
        let obs_sql = if proj_filter.is_some() {
            "SELECT project, ts, complete_body, slugs_json FROM session_context_obs \
             WHERE project=?1 ORDER BY ts ASC"
        } else {
            "SELECT project, ts, complete_body, slugs_json FROM session_context_obs ORDER BY ts ASC"
        };
        if let Ok(mut stmt) = conn.prepare(obs_sql) {
            let mut push_obs = |p_opt: Option<String>,
                                ts_opt: Option<i64>,
                                comp: i64,
                                sj: String| {
                let p = p_opt
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "未标注".to_string());
                let slugs: HashSet<String> = serde_json::from_str(&sj).unwrap_or_default();
                by_proj_obs
                    .entry(p)
                    .or_default()
                    .push((ts_opt.unwrap_or(0), comp != 0, slugs));
            };
            if let Some(pf) = proj_filter {
                if let Ok(rows) = stmt.query_map(params![pf], |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, Option<i64>>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                }) {
                    for (p, ts, comp, sj) in rows.flatten() {
                        push_obs(p, ts, comp, sj);
                    }
                }
            } else if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                ))
            }) {
                for (p, ts, comp, sj) in rows.flatten() {
                    push_obs(p, ts, comp, sj);
                }
            }
        }

        if let Ok(mut stmt) = conn.prepare(
            "SELECT DISTINCT project FROM utterance WHERE origin='upload' AND project IS NOT NULL",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
                utterance_projs.extend(rows.flatten().filter(|s| !s.is_empty()));
            }
        }
    }

    let int_rows = governance::list_interventions(db, proj_filter);
    let mut manual_t0: HashMap<(String, String), i64> = HashMap::new();
    for ir in int_rows {
        let p = ir
            .get("project")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|raw_p| crate::db::canonical_project(Some(raw_p), &proj_amap))
            .unwrap_or_else(|| "未标注".to_string());
        let eff = ir.get("effective_ts").and_then(|v| v.as_i64()).unwrap_or(0);
        if let Some(arr) = ir.get("slugs").and_then(|v| v.as_array()) {
            for s_val in arr {
                if let Some(s) = s_val.as_str() {
                    let key = (p.clone(), s.to_string());
                    manual_t0
                        .entry(key)
                        .and_modify(|cur| {
                            if eff < *cur {
                                *cur = eff;
                            }
                        })
                        .or_insert(eff);
                }
            }
        }
    }

    let active_slugs: Vec<String> = governance::list_concepts(db, false)
        .into_iter()
        .filter(|c| c.get("status").and_then(|v| v.as_str()) == Some("active"))
        .filter_map(|c| c.get("slug").and_then(|v| v.as_str()).map(ToString::to_string))
        .collect();

    let projects: Vec<String> = if let Some(pf) = proj_filter {
        vec![pf.to_string()]
    } else {
        let mut set = utterance_projs;
        set.extend(by_proj_obs.keys().cloned());
        set.extend(manual_t0.keys().map(|(p, _)| p.clone()));
        set.into_iter().collect()
    };

    let mut result = BTreeMap::new();
    for p in projects {
        if p.is_empty() {
            continue;
        }
        let seq = by_proj_obs.get(&p);
        for s in &active_slugs {
            let mt0 = manual_t0.get(&(p.clone(), s.clone())).copied();
            let mut saw_uncovered = false;
            let mut auto_t0: Option<i64> = None;
            let mut status = "unknown";

            if let Some(obs_list) = seq {
                for (ts, complete, slugs_set) in obs_list {
                    if slugs_set.contains(s) {
                        status = "covered";
                        if saw_uncovered && auto_t0.is_none() {
                            auto_t0 = Some(*ts);
                        }
                    } else if *complete {
                        saw_uncovered = true;
                        if mt0.is_none_or(|m| *ts >= m) {
                            status = "uncovered";
                        }
                    }
                }
            }
            if status == "unknown" && mt0.is_some() {
                status = "covered";
            }
            let (t0, t0_src) = match (mt0, auto_t0) {
                (Some(m), _) => (Some(m), Some("manual")),
                (None, Some(a)) => (Some(a), Some("auto_observed")),
                (None, None) => (None, None),
            };
            result.insert(
                (p.clone(), s.clone()),
                ContextCoverageInfo {
                    status,
                    t0,
                    t0_source: t0_src,
                },
            );
        }
    }
    result
}

pub fn context_intervention_effects(
    db: &Db,
    project: Option<&str>,
    apply_disclosure: bool,
) -> Vec<Value> {
    let proj_amap = db.get_aliases("project").unwrap_or_default();
    let proj_canon = project
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|p| crate::db::canonical_project(Some(p), &proj_amap));
    let proj_filter = proj_canon.as_deref();
    let cov_map = project_context_coverage(db, proj_filter);
    let candidates: BTreeMap<(String, String), ContextCoverageInfo> = cov_map
        .into_iter()
        .filter(|(_, info)| info.t0.is_some())
        .collect();
    if candidates.is_empty() {
        return Vec::new();
    }

    let labels = load_labels(db);

    struct UseSessRow {
        session_key: String,
        owner_id: Option<String>,
        ts: i64,
        n: usize,
    }

    let mut grouped: HashMap<(String, String), Vec<UseSessRow>> = HashMap::new();
    let mut mis_by_sess: HashMap<(String, String, String), usize> = HashMap::new();

    if let Ok(conn) = db.connect() {
        let use_sql = if proj_filter.is_some() {
            "SELECT u.project, tu.term_slug, u.session_key, \
             CASE WHEN u.owner IS NOT NULL AND u.owner<>'' AND u.owner<>'anonymous' THEN u.owner ELSE NULLIF(u.person, '') END AS owner_id, \
             MIN(u.ts), COUNT(*) \
             FROM term_usage tu JOIN utterance u ON u.id=tu.utterance_id \
             WHERE u.speaker='user' AND u.project=?1 \
             GROUP BY u.project, tu.term_slug, u.session_key, owner_id"
        } else {
            "SELECT u.project, tu.term_slug, u.session_key, \
             CASE WHEN u.owner IS NOT NULL AND u.owner<>'' AND u.owner<>'anonymous' THEN u.owner ELSE NULLIF(u.person, '') END AS owner_id, \
             MIN(u.ts), COUNT(*) \
             FROM term_usage tu JOIN utterance u ON u.id=tu.utterance_id \
             WHERE u.speaker='user' \
             GROUP BY u.project, tu.term_slug, u.session_key, owner_id"
        };
        if let Ok(mut stmt) = conn.prepare(use_sql) {
            let mut add_use = |p_opt: Option<String>,
                               slug: String,
                               skey: Option<String>,
                               owner_id: Option<String>,
                               ts: Option<i64>,
                               n: i64| {
                let p = p_opt
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "未标注".to_string());
                let key = (p, slug);
                if candidates.contains_key(&key) {
                    grouped.entry(key).or_default().push(UseSessRow {
                        session_key: skey.unwrap_or_default(),
                        owner_id,
                        ts: ts.unwrap_or(0),
                        n: n as usize,
                    });
                }
            };
            if let Some(pf) = proj_filter {
                if let Ok(rows) = stmt.query_map(params![pf], |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, Option<i64>>(4)?,
                        r.get::<_, i64>(5)?,
                    ))
                }) {
                    for (p, slug, skey, owner_id, ts, n) in rows.flatten() {
                        add_use(p, slug, skey, owner_id, ts, n);
                    }
                }
            } else if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            }) {
                for (p, slug, skey, owner_id, ts, n) in rows.flatten() {
                    add_use(p, slug, skey, owner_id, ts, n);
                }
            }
        }

        let mis_sql = if proj_filter.is_some() {
            "SELECT project, term_slug, session_key, COUNT(*) FROM misread_event \
             WHERE project=?1 GROUP BY project, term_slug, session_key"
        } else {
            "SELECT project, term_slug, session_key, COUNT(*) FROM misread_event \
             GROUP BY project, term_slug, session_key"
        };
        if let Ok(mut stmt) = conn.prepare(mis_sql) {
            let mut add_mis =
                |p_opt: Option<String>, slug: String, skey: Option<String>, n: i64| {
                    let p = p_opt
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "未标注".to_string());
                    mis_by_sess.insert((p, slug, skey.unwrap_or_default()), n as usize);
                };
            if let Some(pf) = proj_filter {
                if let Ok(rows) = stmt.query_map(params![pf], |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                }) {
                    for (p, slug, skey, n) in rows.flatten() {
                        add_mis(p, slug, skey, n);
                    }
                }
            } else if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            }) {
                for (p, slug, skey, n) in rows.flatten() {
                    add_mis(p, slug, skey, n);
                }
            }
        }
    }

    let min_p = if apply_disclosure {
        disclosure::MIN_AGGREGATE_PERSONS
    } else {
        1
    };

    let mut rows = Vec::new();
    for ((p, s), info) in candidates {
        let t0 = info.t0.unwrap_or(0);
        let sess_list = grouped.remove(&(p.clone(), s.clone())).unwrap_or_default();
        let persons_set: HashSet<&str> = sess_list
            .iter()
            .filter_map(|r| r.owner_id.as_deref().filter(|x| !x.is_empty()))
            .collect();
        let mut pre = Vec::new();
        let mut post = Vec::new();
        for r in &sess_list {
            let m_cnt = mis_by_sess
                .get(&(p.clone(), s.clone(), r.session_key.clone()))
                .copied()
                .unwrap_or(0);
            if r.ts < t0 {
                pre.push((r.n, m_cnt));
            } else {
                post.push((r.n, m_cnt));
            }
        }
        let mut cmp = signals::compare_before_after(
            &pre,
            &post,
            persons_set.len(),
            signals::MIN_PRE_POST_USAGES,
            min_p,
            signals::BOOTSTRAP_ITERS,
            signals::BOOTSTRAP_SEED,
        );
        let c_label = labels
            .get(&s)
            .map(|i| i.label.as_str())
            .unwrap_or(s.as_str());
        if let Some(obj) = cmp.as_object_mut() {
            obj.insert("key".into(), json!(format!("{s}@{p}")));
            obj.insert("label".into(), json!(format!("{c_label}（{p}）")));
            obj.insert("project".into(), json!(p));
            obj.insert("slug".into(), json!(s));
            obj.insert("concept_label".into(), json!(c_label));
            obj.insert("context_status".into(), json!(info.status));
            obj.insert("effective_ts".into(), json!(t0));
            obj.insert("t0_source".into(), json!(info.t0_source));
        }
        rows.push(cmp);
    }

    let verdict_order = |v: &str| -> u8 {
        match v {
            "improved" => 0,
            "regressed" => 1,
            "inconclusive" => 2,
            "insufficient" => 3,
            _ => 9,
        }
    };
    rows.sort_by(|a, b| {
        let va = verdict_order(
            a.get("verdict")
                .and_then(|v| v.as_str())
                .unwrap_or("insufficient"),
        );
        let vb = verdict_order(
            b.get("verdict")
                .and_then(|v| v.as_str())
                .unwrap_or("insufficient"),
        );
        let da = a.get("delta").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let db_ = b.get("delta").and_then(|v| v.as_f64()).unwrap_or(0.0);
        va.cmp(&vb)
            .then_with(|| da.partial_cmp(&db_).unwrap_or(std::cmp::Ordering::Equal))
    });

    if apply_disclosure {
        disclosure::suppress_small_groups(rows, "n_persons")
    } else {
        rows
    }
}

// ===========================================================================
// 4. Manager Diagnosis (`/api/concepts/diagnosis`)
// ===========================================================================
pub fn coverage(db: &Db) -> Value {
    let mut sessions = 0i64;
    let mut consented = 0i64;
    let mut with_text = 0i64;
    let mut with_turn_stats = 0i64;
    let mut uploaders = 0i64;
    let mut consenting_uploaders = 0i64;
    let mut analysed_persons = 0usize;
    let mut owner_to_person: BTreeMap<String, Option<String>> = BTreeMap::new();

    if let Ok(conn) = db.connect() {
        if let Ok(row) = conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(semantic_consent), 0), \
             COALESCE(SUM(CASE WHEN raw_json LIKE '%\"conversation\"%' THEN 1 ELSE 0 END), 0), \
             COALESCE(SUM(CASE WHEN semantic_consent=1 AND raw_json LIKE '%\"turn_stats\"%' THEN 1 ELSE 0 END), 0), \
             COUNT(DISTINCT uploaded_by) \
             FROM uploads WHERE kind='session'",
            [],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            },
        ) {
            (sessions, consented, with_text, with_turn_stats, uploaders) = row;
        }
        consenting_uploaders = conn
            .query_row(
                "SELECT COUNT(DISTINCT uploaded_by) FROM uploads WHERE kind='session' AND semantic_consent=1 AND uploaded_by<>'anonymous'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0);
        if let Ok(mut stmt) = conn.prepare(
            "SELECT CASE WHEN owner IS NOT NULL AND owner<>'' AND owner<>'anonymous' THEN owner ELSE NULLIF(person, '') END AS owner_id, \
             person FROM utterance WHERE origin='upload'",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?))
            }) {
                for (oid_opt, p_opt) in rows.flatten() {
                    if let Some(oid) = oid_opt.filter(|s| !s.is_empty() && s != "anonymous") {
                        owner_to_person
                            .entry(oid)
                            .and_modify(|cur| {
                                if cur.is_none() && p_opt.is_some() {
                                    *cur = p_opt.clone();
                                }
                            })
                            .or_insert(p_opt);
                    }
                }
            }
        }
        analysed_persons = owner_to_person.len();
    }

    let fmap = profile::function_map(db, true);
    let mut fn_count: HashMap<String, usize> = HashMap::new();
    for (owner_id, p_opt) in owner_to_person {
        let fn_k = p_opt
            .as_deref()
            .and_then(|p| fmap.get(p))
            .or_else(|| fmap.get(&owner_id))
            .cloned()
            .unwrap_or_else(|| "unknown".to_string());
        *fn_count.entry(fn_k).or_insert(0) += 1;
    }

    let mut fn_vec: Vec<(String, usize)> = fn_count.into_iter().collect();
    fn_vec.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let functions: Vec<Value> = fn_vec
        .into_iter()
        .map(|(fn_k, n)| {
            let lbl = if fn_k == "unknown" {
                "未设置职能"
            } else {
                profile::function_label(Some(&fn_k))
            };
            json!({
                "key": fn_k,
                "label": lbl,
                "n_persons": n,
                "enough": disclosure::aggregate_ok(n),
            })
        })
        .collect();

    json!({
        "sessions": sessions,
        "with_text": with_text,
        "with_turn_stats": with_turn_stats,
        "consented": consented,
        "uploaders": uploaders,
        "consenting_uploaders": consenting_uploaders,
        "analysed_persons": analysed_persons,
        "functions": functions,
        "enough": disclosure::aggregate_ok(analysed_persons),
    })
}

pub fn diagnosis(db: &Db) -> Value {
    let cov = coverage(db);
    let enough = cov.get("enough").and_then(|v| v.as_bool()).unwrap_or(false);
    if !enough {
        return json!({
            "coverage": cov,
            "insufficient": true,
            "reason": format!(
                "已授权分析的成员不足 {} 人，按披露规则不输出任何管理诊断。",
                disclosure::MIN_AGGREGATE_PERSONS
            ),
            "health": governance::health(db),
            "semantic": semantic_placeholder(),
            "rules": disclosure::rules(),
        });
    }

    let labels = load_labels(db);
    let cov_map = project_context_coverage(db, None);
    let mut cov_by_slug: HashMap<String, HashMap<&'static str, usize>> = HashMap::new();
    for ((_proj, s), info) in &cov_map {
        *cov_by_slug
            .entry(s.clone())
            .or_default()
            .entry(info.status)
            .or_insert(0) += 1;
    }

    struct DiagMisRow {
        slug: String,
        owner_id: Option<String>,
        project: Option<String>,
        cost_usd_est: Option<f64>,
        tokens_est: Option<i64>,
        cost_precision: String,
        user_turns_between: i64,
        evidence: String,
    }

    let mut use_rows: HashMap<String, usize> = HashMap::new();
    let mut mis_all: Vec<DiagMisRow> = Vec::new();
    let mut subs_raw: Vec<(String, String, Option<String>)> = Vec::new();
    let mut fid_raw: Vec<(Option<String>, Option<String>, String, String)> = Vec::new();

    if let Ok(conn) = db.connect() {
        if let Ok(mut stmt) = conn.prepare(
            "SELECT tu.term_slug, COUNT(*) FROM term_usage tu \
             JOIN utterance u ON u.id=tu.utterance_id \
             WHERE u.speaker='user' GROUP BY tu.term_slug",
        ) {
            if let Ok(rows) =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as usize)))
            {
                for (slug, n) in rows.flatten() {
                    use_rows.insert(slug, n);
                }
            }
        }

        if let Ok(mut stmt) = conn.prepare(
            "SELECT term_slug, \
             CASE WHEN owner IS NOT NULL AND owner<>'' AND owner<>'anonymous' THEN owner ELSE NULLIF(person, '') END, \
             project, cost_usd_est, tokens_est, cost_precision, \
             user_turns_between, evidence FROM misread_event",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok(DiagMisRow {
                    slug: r.get(0)?,
                    owner_id: r.get(1)?,
                    project: r.get(2)?,
                    cost_usd_est: r.get(3)?,
                    tokens_est: r.get(4)?,
                    cost_precision: r
                        .get::<_, Option<String>>(5)?
                        .unwrap_or_else(|| "block_share_est".into()),
                    user_turns_between: r.get(6)?,
                    evidence: r.get(7)?,
                })
            }) {
                mis_all.extend(rows.flatten());
            }
        }

        if let Ok(mut stmt) = conn.prepare(
            "SELECT from_slug, to_slug, \
             CASE WHEN owner IS NOT NULL AND owner<>'' AND owner<>'anonymous' THEN owner ELSE NULLIF(person, '') END \
             FROM substitution_event",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            }) {
                subs_raw.extend(rows.flatten());
            }
        }

        if let Ok(mut stmt) = conn.prepare(
            "SELECT project, \
             CASE WHEN owner IS NOT NULL AND owner<>'' AND owner<>'anonymous' THEN owner ELSE NULLIF(person, '') END, \
             expected_json, kept_json FROM fidelity_event",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            }) {
                fid_raw.extend(rows.flatten());
            }
        }
    }

    let mut by_c: HashMap<String, Vec<&DiagMisRow>> = HashMap::new();
    let mut by_p: HashMap<String, Vec<&DiagMisRow>> = HashMap::new();
    for m in &mis_all {
        by_c.entry(m.slug.clone()).or_default().push(m);
        let p = m
            .project
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("未标注")
            .to_string();
        by_p.entry(p).or_default().push(m);
    }

    let mut misread_concepts = Vec::new();
    for (slug, evs) in by_c {
        let persons_cnt = evs
            .iter()
            .filter_map(|e| e.owner_id.as_deref().filter(|s| !s.is_empty()))
            .collect::<HashSet<_>>()
            .len();
        let uses = use_rows.get(&slug).copied().unwrap_or(0);
        let has_cost = evs.iter().any(|e| e.cost_usd_est.is_some());
        let exact_cnt = evs
            .iter()
            .filter(|e| matches!(e.cost_precision.as_str(), "exact_turn" | "exact_ts"))
            .count();
        let strong_cnt = evs.iter().filter(|e| e.evidence == "rementioned").count();

        let sc = cov_by_slug.get(&slug);
        let cov_cnt = sc.and_then(|m| m.get("covered")).copied().unwrap_or(0);
        let uncov_cnt = sc.and_then(|m| m.get("uncovered")).copied().unwrap_or(0);
        let ctx_summary = if cov_cnt > 0 && uncov_cnt == 0 {
            "covered"
        } else if uncov_cnt > 0 {
            "uncovered"
        } else {
            "unknown"
        };

        let turns_f: Vec<f64> = evs.iter().map(|e| e.user_turns_between as f64).collect();
        let med_turns = median_slice(&turns_f).unwrap_or(0.0);

        misread_concepts.push(json!({
            "key": slug,
            "label": labels.get(&slug).map(|i| i.label.as_str()).unwrap_or(slug.as_str()),
            "in_termbase": labels.get(&slug).is_some_and(|i| i.status == "active"),
            "n_persons": persons_cnt,
            "events": evs.len(),
            "uses": uses,
            "rate": if uses > 0 { Some(round_n((evs.len() as f64) / (uses as f64), 3)) } else { None },
            "strong_ratio": round_n((strong_cnt as f64) / (evs.len() as f64), 3),
            "exact_ratio": round_n((exact_cnt as f64) / (evs.len() as f64), 3),
            "context_status": ctx_summary,
            "cost_usd_est": if has_cost { Some(round_n(evs.iter().filter_map(|e| e.cost_usd_est).sum::<f64>(), 4)) } else { None },
            "tokens_est": if has_cost { Some(evs.iter().filter_map(|e| e.tokens_est).sum::<i64>()) } else { None },
            "median_turns": med_turns,
        }));
    }
    misread_concepts.sort_by(|a, b| {
        let ca = a
            .get("cost_usd_est")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let cb = b
            .get("cost_usd_est")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let ea = a.get("events").and_then(|v| v.as_i64()).unwrap_or(0);
        let eb = b.get("events").and_then(|v| v.as_i64()).unwrap_or(0);
        cb.partial_cmp(&ca)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| eb.cmp(&ea))
    });

    let mut misread_projects = Vec::new();
    for (p, evs) in by_p {
        let has_cost = evs.iter().any(|e| e.cost_usd_est.is_some());
        let persons_cnt = evs
            .iter()
            .filter_map(|e| e.owner_id.as_deref().filter(|s| !s.is_empty()))
            .collect::<HashSet<_>>()
            .len();
        let mut slug_counts: HashMap<&str, usize> = HashMap::new();
        for e in &evs {
            *slug_counts.entry(e.slug.as_str()).or_insert(0) += 1;
        }
        let mut sc_vec: Vec<(&str, usize)> = slug_counts.into_iter().collect();
        sc_vec.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        let top_concepts: Vec<String> = sc_vec
            .into_iter()
            .take(5)
            .map(|(s, _)| {
                labels
                    .get(s)
                    .map(|i| i.label.clone())
                    .unwrap_or_else(|| s.to_string())
            })
            .collect();

        misread_projects.push(json!({
            "key": p,
            "label": p,
            "n_persons": persons_cnt,
            "events": evs.len(),
            "cost_usd_est": if has_cost { Some(round_n(evs.iter().filter_map(|e| e.cost_usd_est).sum::<f64>(), 4)) } else { None },
            "top_concepts": top_concepts,
        }));
    }
    misread_projects.sort_by(|a, b| {
        let ca = a
            .get("cost_usd_est")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let cb = b
            .get("cost_usd_est")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        cb.partial_cmp(&ca).unwrap_or(std::cmp::Ordering::Equal)
    });

    let mut sub_pairs: HashMap<(String, String), Vec<Option<String>>> = HashMap::new();
    for (frm, to, p) in subs_raw {
        sub_pairs.entry((frm, to)).or_default().push(p);
    }
    let mut substitutions: Vec<Value> = sub_pairs
        .into_iter()
        .map(|((a, b), ps)| {
            let n_p = ps
                .iter()
                .filter_map(|x| x.as_deref().filter(|s| !s.is_empty()))
                .collect::<HashSet<_>>()
                .len();
            let la = labels
                .get(&a)
                .map(|i| i.label.as_str())
                .unwrap_or(a.as_str());
            let lb = labels
                .get(&b)
                .map(|i| i.label.as_str())
                .unwrap_or(b.as_str());
            json!({
                "key": format!("{a}->{b}"),
                "label": format!("{la} → {lb}"),
                "from_slug": a,
                "to_slug": b,
                "events": ps.len(),
                "n_persons": n_p,
            })
        })
        .collect();
    substitutions.sort_by(|a, b| {
        let ea = a.get("events").and_then(|v| v.as_i64()).unwrap_or(0);
        let eb = b.get("events").and_then(|v| v.as_i64()).unwrap_or(0);
        eb.cmp(&ea)
    });

    #[derive(Default)]
    struct FidAcc {
        exp: usize,
        kept: usize,
        persons: HashSet<String>,
        n: usize,
    }
    let mut fp: HashMap<String, FidAcc> = HashMap::new();
    for (p_opt, person_opt, ej, kj) in fid_raw {
        let p = p_opt
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "未标注".to_string());
        let acc = fp.entry(p).or_default();
        acc.exp += serde_json::from_str::<Vec<String>>(&ej)
            .map(|v| v.len())
            .unwrap_or(0);
        acc.kept += serde_json::from_str::<Vec<String>>(&kj)
            .map(|v| v.len())
            .unwrap_or(0);
        if let Some(pid) = person_opt.filter(|s| !s.is_empty()) {
            acc.persons.insert(pid);
        }
        acc.n += 1;
    }
    let mut fidelity: Vec<Value> = fp
        .into_iter()
        .map(|(p, d)| {
            let ratio = if d.exp > 0 {
                Some(round_n((d.kept as f64) / (d.exp as f64), 3))
            } else {
                None
            };
            json!({
                "key": p,
                "label": p,
                "n_persons": d.persons.len(),
                "dispatches": d.n,
                "ratio": ratio,
            })
        })
        .collect();
    fidelity.sort_by(|a, b| {
        let ra = a.get("ratio").and_then(|v| v.as_f64()).unwrap_or(1.0);
        let rb = b.get("ratio").and_then(|v| v.as_f64()).unwrap_or(1.0);
        ra.partial_cmp(&rb).unwrap_or(std::cmp::Ordering::Equal)
    });

    let mc = disclosure::disclose_and_suppress_ranked(misread_concepts, "n_persons", 30);
    let mp = disclosure::disclose_and_suppress_ranked(misread_projects, "n_persons", 30);
    let mut ce = context_intervention_effects(db, None, true);
    ce.truncate(30);
    let sub_out = disclosure::disclose_and_suppress_ranked(substitutions, "n_persons", 30);
    let fid_out = disclosure::disclose_and_suppress_ranked(fidelity, "n_persons", 30);

    json!({
        "coverage": cov,
        "insufficient": false,
        "misread_concepts": mc,
        "misread_projects": mp,
        "context_effects": ce,
        "substitutions": sub_out,
        "fidelity": fid_out,
        "cross_function": cross_function_shared(db, 30),
        "health": governance::health(db),
        "semantic": semantic_placeholder(),
        "rules": disclosure::rules(),
    })
}

pub fn cross_function_shared(db: &Db, window_days: i64) -> Vec<Value> {
    let fmap = profile::function_map(db, true);
    let since = anchor_ts(db) - window_days * DAY;
    let labels = load_labels(db);

    let mut grid: HashMap<(String, String), HashMap<String, HashSet<String>>> = HashMap::new();
    let mut mis: HashMap<String, usize> = HashMap::new();
    let mut use_map: HashMap<String, usize> = HashMap::new();

    if let Ok(conn) = db.connect() {
        if let Ok(mut stmt) = conn.prepare(
            "SELECT tu.term_slug, u.project, u.person FROM term_usage tu \
             JOIN utterance u ON u.id=tu.utterance_id \
             WHERE u.speaker='user' AND u.ts>=?1",
        ) {
            if let Ok(rows) = stmt.query_map(params![since], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            }) {
                for (slug, proj_opt, person_opt) in rows.flatten() {
                    let Some(person) = person_opt.filter(|s| !s.is_empty()) else {
                        continue;
                    };
                    let Some(fn_k) = fmap.get(&person) else {
                        continue;
                    };
                    let proj = proj_opt
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "未标注".to_string());
                    grid.entry((slug, proj))
                        .or_default()
                        .entry(fn_k.clone())
                        .or_default()
                        .insert(person);
                }
            }
        }

        if let Ok(mut stmt) =
            conn.prepare("SELECT term_slug, COUNT(*) FROM misread_event GROUP BY term_slug")
        {
            if let Ok(rows) =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as usize)))
            {
                for (s, n) in rows.flatten() {
                    mis.insert(s, n);
                }
            }
        }

        if let Ok(mut stmt) = conn.prepare(
            "SELECT tu.term_slug, COUNT(*) FROM term_usage tu \
             JOIN utterance u ON u.id=tu.utterance_id \
             WHERE u.speaker='user' GROUP BY tu.term_slug",
        ) {
            if let Ok(rows) =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as usize)))
            {
                for (s, n) in rows.flatten() {
                    use_map.insert(s, n);
                }
            }
        }
    }

    let mut out = Vec::new();
    for ((slug, proj), fns) in grid {
        if fns.len() < 2 {
            continue;
        }
        let mut all_p = HashSet::new();
        let mut fn_labels = BTreeSet::new();
        for (fk, pset) in fns {
            all_p.extend(pset);
            fn_labels.insert(profile::function_label(Some(&fk)).to_string());
        }
        let misread_rate = use_map
            .get(&slug)
            .copied()
            .filter(|&u| u > 0)
            .map(|u| round_n((mis.get(&slug).copied().unwrap_or(0) as f64) / (u as f64), 3));
        let lbl = labels
            .get(&slug)
            .map(|i| i.label.clone())
            .unwrap_or_else(|| slug.clone());
        out.push(json!({
            "key": format!("{slug}@{proj}"),
            "label": lbl,
            "slug": slug,
            "project": proj,
            "functions": fn_labels.into_iter().collect::<Vec<_>>(),
            "n_persons": all_p.len(),
            "misread_rate": misread_rate,
        }));
    }

    out.sort_by(|a, b| {
        let ra = a
            .get("misread_rate")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let rb = b
            .get("misread_rate")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let fa = a
            .get("functions")
            .and_then(|v| v.as_array())
            .map_or(0, |x| x.len());
        let fb = b
            .get("functions")
            .and_then(|v| v.as_array())
            .map_or(0, |x| x.len());
        rb.partial_cmp(&ra)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| fb.cmp(&fa))
    });

    let mut suppressed = disclosure::suppress_small_groups(out, "n_persons");
    suppressed.truncate(30);
    suppressed
}
