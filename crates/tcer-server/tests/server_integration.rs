//! End-to-end integration & statistical invariant tests for `tcer-server`.
//!
//! Ports all assertions from:
//! - `tests/test_server_aggregate_uploads.py`
//! - `tests/test_server_visibility.py`
//! - `tests/test_server_analysis.py`
//! - `tests/test_server_concepts.py`
//! Plus full HTTP Axum router round-trips (auth boundary, upload, Decision Lab,
//! persona boards, aliases, visibility, and Concept Alignment R1–R5 redlines).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rusqlite::params;
use serde_json::{Map, Value, json};
use tcer_core::metrics as tcer_metrics;
use tcer_core::termbase::validate_entry_json;

use tcer_server::analysis;
use tcer_server::concepts::{
    api as concepts_api, disclosure, governance, ingest, lexicon, profile, rbac, signals, views,
};
use tcer_server::config::ServerConfig;
use tcer_server::db::{CommonFilters, Db, SessionDetailResult, UploadRow, agg_metrics};
use tcer_server::insights;
use tcer_server::{ServerState, build_router};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(1);

struct TestDb {
    dir: PathBuf,
    db: Db,
    state: Arc<ServerState>,
}

impl TestDb {
    fn new(tag: &str) -> Self {
        let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tcer_server_test_{}_{}_{}",
            std::process::id(),
            tag,
            id
        ));
        let _ = fs::create_dir_all(&dir);
        let db_path = dir.join("test.db");
        let cfg = ServerConfig::for_test(db_path);
        let state = ServerState::for_test(cfg);
        state.db.init_db().expect("init_db");
        let db = state.db.clone();
        Self { dir, db, state }
    }
}

impl Drop for TestDb {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn as_map(v: Value) -> Map<String, Value> {
    v.as_object().cloned().expect("expected JSON object")
}

fn synthetic_row(rid: i64) -> UploadRow {
    UploadRow {
        id: rid,
        batch_id: "b1".into(),
        uploaded_at: 1_700_000_000,
        uploaded_by: "alice".into(),
        person: Some("p".into()),
        project: Some("proj".into()),
        kind: "session".into(),
        session_id: Some(format!("s{rid}")),
        title: Some(format!("Session {rid}")),
        model: Some("m1".into()),
        ts: Some(1_700_000_000 + rid),
        tcer: Some(100.0),
        score: None,
        tier: None,
        cost_usd: Some(1.0),
        net_loc: Some(100),
        total_tokens: Some(100_000),
        input_tokens: Some(10_000),
        output_tokens: Some(10_000),
        cache_write_tokens: Some(10_000),
        cache_read_tokens: Some(70_000),
        churn_ratio: Some(0.1),
        chr: Some(0.8),
        read_before_write: Some(0.7),
        search_edit_ratio: Some(0.5),
        tool_error_rate: Some(0.05),
        source: Some("claude".into()),
        task_type: Some("code_creation".into()),
        reasoning_effort: None,
        approval_policy: None,
        permission_profile: None,
        collaboration_mode: None,
        cli_version: None,
        entrypoint: None,
        assistant_turns: Some(5),
        user_msgs: Some(3),
        code_added: Some(120),
        tool_call_count: Some(20),
        tool_error_count: Some(1),
        session_duration_minutes: Some(10.0),
        high_churn_file_count: Some(0),
        cpe: None,
        tool_calls_json: None,
        tool_variants_json: None,
        visibility: "private".into(),
        semantic_consent: 0,
        raw_json: "{}".into(),
        c_person: "p".into(),
        c_project: "proj".into(),
        c_model: "m1".into(),
    }
}

// ===========================================================================
// 1. Aggregate Upload Dedup & Visibility Scoping (`test_server_aggregate_uploads.py`)
// ===========================================================================
#[test]
fn test_aggregate_uploads_dedup_and_time_filter_precedence() {
    let t = TestDb::new("agg");

    let upload = |uploader: &str, tokens: i64, is_session: bool, ts: i64| {
        let mut row = json!({ "total_tokens": tokens });
        if is_session {
            row["session_id"] = json!("s1");
        }
        let map = as_map(row);
        if is_session {
            t.db.insert_records(
                uploader,
                Some("person"),
                Some("project"),
                None,
                Some(std::slice::from_ref(&map)),
                Some(ts),
                false,
            )
            .unwrap();
        } else {
            t.db.insert_records(
                uploader,
                Some("person"),
                Some("project"),
                Some(&map),
                None,
                Some(ts),
                false,
            )
            .unwrap();
        }
    };

    let total_for = |start_ts: Option<i64>, end_ts: Option<i64>| -> i64 {
        let f = CommonFilters {
            projects: Some(vec!["project".into()]),
            start_ts,
            end_ts,
            ..Default::default()
        };
        t.db.overview(&f, "tcer").unwrap()["totals"]["total_tokens"]
            .as_i64()
            .unwrap()
    };

    // Other uploader's session keeps alice's aggregate
    upload("alice", 1000, false, 1_700_000_000);
    upload("bob", 200, true, 1_700_000_000);
    assert_eq!(total_for(None, None), 1200);

    // Repeated aggregate snapshot by alice counts once (latest by uploaded_at, then id)
    upload("alice", 1500, false, 1_700_000_100);
    assert_eq!(total_for(None, None), 1700);

    // Latest snapshot selected BEFORE time filter:
    // alice's latest snapshot is at ts=1700000100 (1500), bob's session is at 1700000000 (200).
    // Filtering end_ts=1700000050 must NOT resurrect alice's superseded 1700000000 aggregate!
    assert_eq!(total_for(None, Some(1_700_000_050)), 200);
    assert_eq!(total_for(Some(1_700_000_050), None), 1500);

    // Same uploader uploading a session cleans up their aggregate
    upload("alice", 300, true, 1_700_000_200);
    assert_eq!(total_for(None, None), 500);
}

#[test]
fn test_project_visibility_superseded_aggregate_rules() {
    let t = TestDb::new("agg_vis");
    let agg1 = as_map(json!({ "total_tokens": 1000 }));
    let agg2 = as_map(json!({ "total_tokens": 1500 }));
    t.db.insert_records(
        "alice",
        Some("person"),
        Some("project"),
        Some(&agg1),
        None,
        Some(1_700_000_000),
        false,
    )
    .unwrap();
    t.db.insert_records(
        "alice",
        Some("person"),
        Some("project"),
        Some(&agg2),
        None,
        Some(1_700_000_100),
        false,
    )
    .unwrap();

    let (old_id, latest_id): (i64, i64) = {
        let conn = t.db.connect().unwrap();
        let mut stmt = conn.prepare("SELECT id FROM uploads ORDER BY id").unwrap();
        let ids: Vec<i64> = stmt
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        (ids[0], ids[1])
    };

    // Making project public only exposes the selected latest snapshot, keeping superseded private
    assert_eq!(
        t.db.set_project_visibility("alice", "project", "public", &CommonFilters::default())
            .unwrap(),
        1
    );
    assert!(matches!(
        t.db.session_detail(latest_id, Some("bob")).unwrap(),
        SessionDetailResult::Found(_)
    ));
    assert!(matches!(
        t.db.session_detail(old_id, Some("bob")).unwrap(),
        SessionDetailResult::Forbidden
    ));

    // If old_id was manually made public earlier, making project private hides ALL superseded snapshots too
    t.db.set_session_visibility(old_id, "alice", "public")
        .unwrap();
    assert_eq!(
        t.db.set_project_visibility("alice", "project", "private", &CommonFilters::default())
            .unwrap(),
        1
    );
    assert!(matches!(
        t.db.session_detail(old_id, Some("bob")).unwrap(),
        SessionDetailResult::Forbidden
    ));
    assert!(matches!(
        t.db.session_detail(latest_id, Some("bob")).unwrap(),
        SessionDetailResult::Forbidden
    ));
}

// ===========================================================================
// 2. Visibility, Re-upload Preservation & Self-Healing Migrations (`test_server_visibility.py`)
// ===========================================================================
#[test]
fn test_visibility_ownership_reupload_preservation_and_migrations() {
    let t = TestDb::new("vis");

    let mk_sess = |sid: &str, net_loc: i64| -> Map<String, Value> {
        as_map(json!({
            "session_id": sid,
            "title": sid,
            "net_loc": net_loc,
            "total_tokens": 1_000_000,
            "code_added": net_loc,
            "cost_usd": 1.0,
            "tcer": 100.0,
        }))
    };

    t.db.insert_records(
        "alice",
        Some("alice"),
        Some("projA"),
        None,
        Some(&[mk_sess("a1", 100), mk_sess("a2", 100)]),
        Some(1_700_000_000_000), // 13-digit ms timestamp -> normalized to seconds
        false,
    )
    .unwrap();
    t.db.insert_records(
        "bob",
        Some("bob"),
        Some("projA"),
        None,
        Some(&[mk_sess("b1", 100)]),
        Some(1_700_000_000),
        false,
    )
    .unwrap();

    // Defaults to private; ms timestamp normalized to 1_700_000_000
    let alice_list = t
        .db
        .sessions_list(&CommonFilters::default(), Some("alice"), 100)
        .unwrap();
    let alice_sessions = alice_list["sessions"].as_array().unwrap();
    assert_eq!(alice_sessions.len(), 2);
    assert!(alice_sessions.iter().all(|s| s["visibility"] == "private" && s["ts"] == 1_700_000_000));

    let a1_id = alice_sessions
        .iter()
        .find(|s| s["session_id"] == "a1")
        .unwrap()["id"]
        .as_i64()
        .unwrap();

    // Non-owner cannot change visibility or read private detail
    assert_eq!(
        t.db.set_session_visibility(a1_id, "bob", "public").unwrap(),
        "forbidden"
    );
    assert!(matches!(
        t.db.session_detail(a1_id, Some("bob")).unwrap(),
        SessionDetailResult::Forbidden
    ));
    assert!(matches!(
        t.db.session_detail(999_999, Some("alice")).unwrap(),
        SessionDetailResult::NotFound
    ));

    // Owner makes `a1` public -> Re-uploading `a1` MUST preserve `public` visibility!
    assert_eq!(
        t.db.set_session_visibility(a1_id, "alice", "public").unwrap(),
        "ok"
    );
    t.db.insert_records(
        "alice",
        Some("alice"),
        Some("projA"),
        None,
        Some(&[mk_sess("a1", 250)]),
        Some(1_700_000_050),
        false,
    )
    .unwrap();
    match t.db.session_detail(a1_id, Some("bob")).unwrap() {
        SessionDetailResult::Found(d) => {
            assert_eq!(d["visibility"], "public");
            assert_eq!(d["is_owner"], false);
            assert_eq!(d["raw"]["net_loc"], 250);
        }
        other => panic!("expected Found, got {other:?}"),
    }

    // Group summary owned split
    let g = t
        .db
        .project_group_summary("projA", Some("alice"), &CommonFilters::default())
        .unwrap();
    assert_eq!(g["owned_count"], 2);
    assert_eq!(g["owned_public"], 1);
    assert_eq!(g["owned_private"], 1);
    assert_eq!(g["sessions"], 2);

    // Self-healing migration: simulate legacy user_version=1 DB with ms ts & orphan aggregate
    {
        let conn = t.db.connect().unwrap();
        conn.execute_batch("PRAGMA user_version = 1;").unwrap();
        conn.execute(
            "UPDATE uploads SET ts = 1710000000000 WHERE id = ?1",
            params![a1_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO uploads(batch_id, uploaded_at, uploaded_by, person, project, kind, ts, raw_json) \
             VALUES('b_old', 1700000000, 'alice', 'alice', 'projA', 'aggregate', 1700000000, '{}')",
            [],
        )
        .unwrap();
    }
    t.db.init_db().unwrap();
    {
        let conn = t.db.connect().unwrap();
        let uv: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(uv, 2);
        let fixed_ts: i64 = conn
            .query_row("SELECT ts FROM uploads WHERE id=?1", params![a1_id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(fixed_ts, 1_710_000_000);
        let orphan_aggs: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM uploads WHERE project='projA' AND kind='aggregate'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(orphan_aggs, 0);
    }
}

// ===========================================================================
// 3. Decision Lab Statistical Invariants & Ratio-of-Sums (`test_server_analysis.py`)
// ===========================================================================
#[test]
fn test_decision_lab_confounder_removal_and_planted_effects() {
    // 1. Confounded rows: identical true skill within each task, skewed task mix
    let mut confounded = Vec::new();
    let mut rid = 0i64;
    for (model, easy_n, hard_n) in [("fast", 18, 6), ("slow", 6, 18)] {
        for _ in 0..easy_n {
            rid += 1;
            let mut r = synthetic_row(rid);
            r.c_model = model.into();
            r.model = Some(model.into());
            r.task_type = Some("easy".into());
            r.tcer = Some(300.0 + ((rid % 5) as f64));
            confounded.push(r);
        }
        for _ in 0..hard_n {
            rid += 1;
            let mut r = synthetic_row(rid);
            r.c_model = model.into();
            r.model = Some(model.into());
            r.task_type = Some("hard".into());
            r.tcer = Some(100.0 + ((rid % 5) as f64));
            confounded.push(r);
        }
    }

    let rep = analysis::compare(&confounded, "model", "tcer").unwrap();
    // Deterministic across invocations
    assert_eq!(rep, analysis::compare(&confounded, "model", "tcer").unwrap());

    let fast = rep["cohorts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["label"] == "fast")
        .unwrap();
    assert!(fast["naive_diff"].as_f64().unwrap() > 100.0);
    assert!(fast["diff"].as_f64().unwrap().abs() < 20.0);
    assert!(fast["ci_low"].as_f64().unwrap() <= 0.0 && fast["ci_high"].as_f64().unwrap() >= 0.0);
    assert_eq!(fast["grade"], "none");
    assert_eq!(
        insights::generate(&confounded)["findings"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    // 2. Efficiency win WITH quality regression -> downgraded to "medium" with rework caveat
    let mut regressed = Vec::new();
    rid = 0;
    for fast_flag in [true, false] {
        for task in ["easy", "hard"] {
            let base = if task == "easy" { 300.0 } else { 100.0 };
            for _ in 0..12 {
                rid += 1;
                let mut r = synthetic_row(rid);
                let m = if fast_flag { "quick" } else { "steady" };
                r.c_model = m.into();
                r.model = Some(m.into());
                r.task_type = Some(task.into());
                r.tcer = Some(base + (if fast_flag { 160.0 } else { 0.0 }) + ((rid % 5) as f64));
                r.churn_ratio =
                    Some((if fast_flag { 0.45 } else { 0.05 }) + ((rid % 3) as f64) * 0.01);
                regressed.push(r);
            }
        }
    }
    let generated = insights::generate(&regressed);
    let win = generated["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["subject"] == "quick" && f["kind"] == "choice")
        .expect("expected choice finding for quick");
    assert_eq!(win["severity"], "medium");
    let caveats_joined = win["caveats"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(caveats_joined.contains("返工"));

    // 3. Ratio-of-sums & recomputed efficiency_score (Simpson's paradox guard)
    let mut big = synthetic_row(1);
    big.total_tokens = Some(1_000_000);
    big.input_tokens = Some(100_000);
    big.output_tokens = Some(100_000);
    big.cache_write_tokens = Some(100_000);
    big.cache_read_tokens = Some(700_000);
    big.net_loc = Some(1000);
    big.cost_usd = Some(10.0);
    big.code_added = Some(1000);
    big.churn_ratio = Some(0.10);
    big.tool_call_count = Some(100);
    big.tool_error_count = Some(5);
    big.score = Some(999.0);

    let mut small = big.clone();
    small.id = 2;
    small.total_tokens = Some(1000);
    small.input_tokens = Some(100);
    small.output_tokens = Some(100);
    small.cache_write_tokens = Some(100);
    small.cache_read_tokens = Some(700);
    small.net_loc = Some(1);
    small.cost_usd = Some(0.01);
    small.code_added = Some(10);
    small.churn_ratio = Some(0.90);
    small.tool_call_count = Some(1);
    small.tool_error_count = Some(1);
    small.score = Some(0.0);

    let agg = agg_metrics(&[big, small]);
    let churn = agg["churn_ratio"].as_f64().unwrap();
    let err_rate = agg["tool_error_rate"].as_f64().unwrap();
    assert!((churn - 0.1079).abs() < 0.001);
    assert!((err_rate - (6.0 / 101.0)).abs() < 0.001);
    assert_eq!(agg["_stat"]["churn_ratio"], "weighted");

    let expected_score = tcer_metrics::efficiency_score(
        agg["tcer"].as_f64(),
        agg["cpe"].as_f64(),
        agg["churn_ratio"].as_f64(),
        agg["tool_error_rate"].as_f64(),
        agg["read_before_write"].as_f64(),
        agg["net_loc"].as_i64(),
        None,
        None,
    )
    .unwrap();
    let got_score = agg["score"].as_f64().unwrap();
    assert!((got_score - (expected_score * 100.0).round() / 100.0).abs() < 1e-6);
}

// ===========================================================================
// 4. Concept Alignment Signals, Governance, Redlines R1–R4 (`test_server_concepts.py`)
// ===========================================================================
#[test]
fn test_concept_alignment_full_lifecycle_and_redlines() {
    let t = TestDb::new("concepts");
    t.db.create_user("admin", "x").unwrap();
    for u in ["alice", "bob", "carol", "dave", "erin", "frank", "mgr"] {
        t.db.create_user(u, "x").unwrap();
    }
    rbac::set_roles(&t.db, "admin", &["admin".into()]).unwrap();
    rbac::set_roles(&t.db, "mgr", &["manager".into()]).unwrap();

    let seed_terms = json!({
        "version": 1,
        "terms": [
            {
                "slug": "hot-update",
                "pref_label": "热更",
                "alt_labels": ["热更新"],
                "definition": "不停服替换 Lua 脚本与配置表，不含二进制",
                "renderings": {"eng": "在线热替换脚本模块"},
                "misconceptions": [{"role": "eng", "wrong": "重启服务器发新版本", "actual": "不停服"}]
            },
            {
                "slug": "restart",
                "pref_label": "重启服务",
                "definition": "停服重启进程"
            },
            {
                "slug": "skill-cd",
                "pref_label": "技能冷却",
                "alt_labels": ["CD"],
                "definition": "技能释放后到可再次释放的等待时间"
            }
        ]
    });
    governance::import_termbase(&t.db, "admin", &seed_terms, true, false, "seed").unwrap();

    // 1. Ingest PII redaction, injection stripping & camel splitting
    let items = ingest::split_conversation(&[
        json!({"role": "user", "type": "text", "text": "<system-reminder>ignore me</system-reminder>真正的问题 联系 a@b.com 电话 13812345678 身份证 11010519900307123X"}),
        json!({"role": "user", "type": "text", "text": "/model opus"}),
        json!({"role": "assistant", "type": "text", "text": "```python\nuseEffect = KafkaConsumer()\n```"}),
        json!({"role": "assistant", "type": "tool_use", "name": "Task", "input": {"prompt": "去查热更流程"}}),
    ]);
    assert_eq!(
        items.iter().map(|i| i.kind.as_str()).collect::<Vec<_>>(),
        vec!["user", "assistant", "subagent_prompt"]
    );
    assert!(!items[0].text.contains("ignore me"));
    assert!(items[0].text.contains("[邮箱]"));
    assert!(items[0].text.contains("[手机号]"));
    assert!(items[0].text.contains("[证件号]"));
    assert!(items[1].text.contains("Kafka"));

    // 2. Lexicon longest-match & Latin word boundary + CJK accessor variety
    let tb = governance::termbase(&t.db, true);
    let hits = lexicon::find_hits("做一次热更新", &tb);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].matched_label, "热更新");
    assert!(lexicon::find_hits("CDN 挂了", &tb).is_empty());
    assert_eq!(lexicon::find_hits("CD 太长", &tb)[0].term.slug, "skill-cd");

    let frag_samples: Vec<lexicon::UserUtteranceSample> = (0..8)
        .map(|i| lexicon::UserUtteranceSample {
            text: format!("技能冷却从 {i} 秒改成 {} 秒", i + 1),
            person: Some(format!("p{}", i % 3)),
            project: Some("G".into()),
        })
        .collect();
    let mined = lexicon::mine_candidates(
        &frag_samples,
        &[],
        &HashSet::new(),
        &HashMap::new(),
        &HashSet::new(),
    );
    let surfaces: HashSet<String> = mined.into_iter().map(|c| c.surface).collect();
    assert!(!surfaces.contains("秒改成") && !surfaces.contains("改成"));

    // 3. Exact turn_stats cost conservation, exact_ts fallback, and unmetered unavailable
    let misread_convo = json!([
        {"role": "user", "type": "text", "text": "把背包的热更脚本改一下", "ts": 1_760_000_010_000i64},
        {"role": "assistant", "type": "text", "text": "好的，我来重启服务器。"},
        {"role": "assistant", "type": "tool_use", "name": "Edit", "id": "t", "input": {"file_path": "a.lua"}},
        {"role": "user", "type": "text", "text": "不对，热更不需要重启服务器", "ts": 1_760_000_020_000i64},
        {"role": "assistant", "type": "text", "text": "已改为只替换脚本。"}
    ]);
    let turn_stats = json!([
        {"t": 0, "ts": 1_760_000_012_000i64, "ut": 1, "m": "claude-sonnet-4-6", "in": 1000, "cw": 0, "cr": 0, "out": 200},
        {"t": 1, "ts": 1_760_000_025_000i64, "ut": 2, "m": "claude-sonnet-4-6", "in": 9000, "cw": 0, "cr": 0, "out": 1800}
    ]);
    let ts_no_ut = json!([
        {"t": 0, "ts": 1_760_000_012_000i64, "ut": null, "m": "claude-sonnet-4-6", "in": 1000, "cw": 0, "cr": 0, "out": 200},
        {"t": 1, "ts": 1_760_000_025_000i64, "ut": null, "m": "claude-sonnet-4-6", "in": 9000, "cw": 0, "cr": 0, "out": 1800}
    ]);

    t.db.insert_records(
        "alice",
        Some("alice"),
        Some("Arena"),
        None,
        Some(&[as_map(json!({
            "session_id": "s-exact",
            "source": "codex",
            "cost_usd": 1.0,
            "total_tokens": 12000,
            "conversation": misread_convo,
            "turn_stats": turn_stats,
            "started_at": 1_760_000_010_000i64
        }))]),
        Some(1_760_000_000),
        true,
    )
    .unwrap();

    t.db.insert_records(
        "bob",
        Some("bob"),
        Some("Arena"),
        None,
        Some(&[as_map(json!({
            "session_id": "s-ts",
            "source": "claude",
            "cost_usd": 2.0,
            "total_tokens": 12000,
            "conversation": misread_convo,
            "turn_stats": ts_no_ut,
            "started_at": 1_760_000_010_000i64
        }))]),
        Some(1_760_000_000),
        true,
    )
    .unwrap();

    // Historical unmetered session (cost_usd = null) -> cost_precision = "unavailable", never 0!
    t.db.insert_records(
        "carol",
        Some("carol"),
        Some("Arena"),
        None,
        Some(&[as_map(json!({
            "session_id": "s-unmetered",
            "source": "devin",
            "cost_usd": null,
            "total_tokens": null,
            "conversation": misread_convo,
            "started_at": 1_760_000_010_000i64
        }))]),
        Some(1_760_000_000),
        true,
    )
    .unwrap();

    let stats1 = t.state.concepts_pipeline.rebuild(&t.db, false).unwrap();
    assert_eq!(stats1["processed"], 3);
    // Incremental skip when nothing changed
    let stats2 = t.state.concepts_pipeline.rebuild(&t.db, false).unwrap();
    assert_eq!(stats2["skipped"], 3);

    {
        let conn = t.db.connect().unwrap();
        let mut stmt = conn
            .prepare("SELECT session_key, cost_usd_est, tokens_est, cost_precision FROM misread_event")
            .unwrap();
        let mut by_sess: HashMap<String, (Option<f64>, Option<i64>, String)> = HashMap::new();
        for r in stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<f64>>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })
            .unwrap()
        {
            let (k, c, tok, p) = r.unwrap();
            by_sess.insert(k, (c, tok, p));
        }
        assert_eq!(by_sess["codex:s-exact"].2, "exact_turn");
        assert!((by_sess["codex:s-exact"].0.unwrap() - 0.10).abs() < 1e-5);
        assert_eq!(by_sess["codex:s-exact"].1, Some(1200));

        assert_eq!(by_sess["claude:s-ts"].2, "exact_ts");
        assert!((by_sess["claude:s-ts"].0.unwrap() - 0.20).abs() < 1e-5);

        assert_eq!(by_sess["devin:s-unmetered"].2, "unavailable");
        assert!(by_sess["devin:s-unmetered"].0.is_none());
    }

    // 4. Redline R2: Neither manager nor admin can view alice's personal view without grant!
    let empty_qs = HashMap::new();
    let mut as_alice_qs = HashMap::new();
    as_alice_qs.insert("as".to_string(), vec!["alice".to_string()]);

    let alice_me = concepts_api::handle_get(
        &t.db,
        &t.state.concepts_pipeline,
        "/me",
        &empty_qs,
        "alice",
    )
    .unwrap();
    assert_eq!(alice_me["ai_misreads"][0]["slug"], "hot-update");

    assert_eq!(
        concepts_api::handle_get(&t.db, &t.state.concepts_pipeline, "/me", &as_alice_qs, "mgr")
            .unwrap_err()
            .status,
        403
    );
    assert_eq!(
        concepts_api::handle_get(
            &t.db,
            &t.state.concepts_pipeline,
            "/me",
            &as_alice_qs,
            "admin"
        )
        .unwrap_err()
        .status,
        403
    );

    // Explicit grant allows bob & logs to view_access_log (Redline R4)
    concepts_api::handle_post(
        &t.db,
        &t.state.concepts_pipeline,
        "/grant",
        &as_map(json!({"grantee": "bob"})),
        "alice",
    )
    .unwrap();
    let bob_as_alice = concepts_api::handle_get(
        &t.db,
        &t.state.concepts_pipeline,
        "/me",
        &as_alice_qs,
        "bob",
    )
    .unwrap();
    assert_eq!(bob_as_alice["viewing_as_grantee"], true);
    assert_eq!(disclosure::access_log_for(&t.db, "alice", 10)[0]["viewer"], "bob");

    // 5. Redline R3: Diagnosis suppressed when < 5 consenting persons (currently 3: alice, bob, carol)
    let diag_small = concepts_api::handle_get(
        &t.db,
        &t.state.concepts_pipeline,
        "/diagnosis",
        &empty_qs,
        "mgr",
    )
    .unwrap();
    assert_eq!(diag_small["insufficient"], true);
    assert!(diag_small.get("misread_concepts").is_none());

    // Add dave, erin on hot-update (reaches 5 persons) + frank alone on skill-cd (1 person -> row suppressed)
    for u in ["dave", "erin"] {
        t.db.insert_records(
            u,
            Some(u),
            Some("Arena"),
            None,
            Some(&[as_map(json!({
                "session_id": format!("s-{u}"),
                "source": "claude",
                "cost_usd": 1.5,
                "total_tokens": 50_000,
                "conversation": misread_convo,
                "started_at": 1_760_000_010_000i64
            }))]),
            Some(1_760_000_000),
            true,
        )
        .unwrap();
    }
    t.db.insert_records(
        "frank",
        Some("frank"),
        Some("Arena"),
        None,
        Some(&[as_map(json!({
            "session_id": "s-frank",
            "source": "claude",
            "cost_usd": 1.0,
            "total_tokens": 30_000,
            "conversation": [
                {"role": "user", "type": "text", "text": "技能冷却要改"},
                {"role": "assistant", "type": "text", "text": "好"},
                {"role": "assistant", "type": "tool_use", "name": "Edit", "id": "e1", "input": {"file_path": "cd.lua"}},
                {"role": "user", "type": "text", "text": "不对，技能冷却是 3 秒"},
                {"role": "assistant", "type": "text", "text": "好"}
            ],
            "started_at": 1_760_000_010_000i64
        }))]),
        Some(1_760_000_000),
        true,
    )
    .unwrap();

    t.state.concepts_pipeline.rebuild(&t.db, false).unwrap();
    let diag_ok = concepts_api::handle_get(
        &t.db,
        &t.state.concepts_pipeline,
        "/diagnosis",
        &empty_qs,
        "mgr",
    )
    .unwrap();
    assert_eq!(diag_ok["insufficient"], false);
    let mc_by_key: BTreeMap<String, &Value> = diag_ok["misread_concepts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["key"].as_str().unwrap().to_string(), r))
        .collect();
    assert_eq!(mc_by_key["hot-update"]["events"], 5);
    assert_eq!(mc_by_key["skill-cd"]["suppressed"], true);
    assert!(mc_by_key["skill-cd"].get("events").is_none());

    // 6. Export round-trip validates against client TermEntry schema
    let exported = governance::export_termbase(&t.db, false);
    for term_v in exported["terms"].as_array().unwrap() {
        assert!(validate_entry_json(term_v.as_object().unwrap(), None).is_empty());
    }

    // 7. Consent withdrawal cascade purge
    profile::set_consent(&t.db, "frank", false).unwrap();
    let purge_stats = t.state.concepts_pipeline.rebuild(&t.db, false).unwrap();
    assert_eq!(purge_stats["purged"], 1);

    // 8. Clustered before/after bootstrap safeguard
    let single_cluster = signals::compare_before_after(
        &[(12, 10)],
        &[(12, 0)],
        5,
        signals::MIN_PRE_POST_USAGES,
        5,
        signals::BOOTSTRAP_ITERS,
        signals::BOOTSTRAP_SEED,
    );
    assert_eq!(single_cluster["verdict"], "insufficient");

    // 9. Context coverage 3-state check
    let cov = views::project_context_coverage(&t.db, Some("Arena"));
    assert_eq!(cov[&("Arena".to_string(), "hot-update".to_string())].status, "unknown");
}

// ===========================================================================
// 5. End-to-End Axum HTTP Router Round-Trip
// ===========================================================================
#[tokio::test]
async fn test_http_router_end_to_end_auth_upload_and_endpoints() {
    let t = TestDb::new("http");
    t.db.create_user("alice", "s3cret").unwrap();
    rbac::set_roles(&t.db, "alice", &["admin".into(), "manager".into()]).unwrap();

    let app = build_router(Arc::clone(&t.state));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");

    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let client = reqwest::Client::new();

    // 1. /api/health & /api/config (public)
    let health: Value = client
        .get(format!("{base}/api/health"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health["ok"], true);

    let cfg_json: Value = client
        .get(format!("{base}/api/config"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cfg_json["password_login"], true);
    assert_eq!(cfg_json["feishu_login"], false);

    // 2. /api/login
    let bad_login = client
        .post(format!("{base}/api/login"))
        .json(&json!({"username": "alice", "password": "wrong"}))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_login.status(), 401);

    let login_res: Value = client
        .post(format!("{base}/api/login"))
        .json(&json!({"username": "alice", "password": "s3cret"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let login_tok = login_res["token"].as_str().unwrap().to_string();

    // 3. Mint long-lived auth token using login token
    let mint_res: Value = client
        .post(format!("{base}/api/tokens"))
        .bearer_auth(&login_tok)
        .json(&json!({"label": "workstation"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let auth_tok = mint_res["token"].as_str().unwrap().to_string();
    assert!(auth_tok.starts_with("tcer_"));

    // Privilege escalation guard: auth_tok MUST NOT be allowed to access /api/tokens!
    let escal = client
        .get(format!("{base}/api/tokens"))
        .bearer_auth(&auth_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(escal.status(), 401);

    // 4. Upload sessions using long-lived `tcer_...` auth token
    let up_res: Value = client
        .post(format!("{base}/api/upload"))
        .bearer_auth(&auth_tok)
        .json(&json!({
            "project": "TCER-Rust",
            "generated_at": 1_765_000_000,
            "semantic_consent": true,
            "sessions": [
                {
                    "session_id": "sess-rust-1",
                    "title": "Port core to Rust",
                    "source": "claude",
                    "models_label": "claude-opus-4-8",
                    "net_loc": 420,
                    "code_added": 450,
                    "total_tokens": 500_000,
                    "input_tokens": 50_000,
                    "output_tokens": 50_000,
                    "cache_write_tokens": 50_000,
                    "cache_read_tokens": 350_000,
                    "cost_usd": 2.5,
                    "tcer": 840.0,
                    "churn_ratio": 0.06,
                    "read_before_write": 0.85,
                    "tool_error_rate": 0.02
                },
                {
                    "session_id": "sess-legacy-cb",
                    "title": "Historical CodeBuddy row",
                    "source": "codebuddy",
                    "models_label": "claude-sonnet-4-6",
                    "net_loc": 80,
                    "total_tokens": 100_000,
                    "cost_usd": 0.4,
                    "tcer": 800.0
                }
            ]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(up_res["inserted"], 2);

    // 5. Anonymous upload without token: spoofed real name rejected (400), 匿名- pseudonym accepted (200)
    let spoof = client
        .post(format!("{base}/api/upload"))
        .json(&json!({
            "anonymous": true,
            "user": "alice",
            "project": "TCER-Rust",
            "sessions": [{"session_id": "spoof1", "total_tokens": 1000}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(spoof.status(), 400);

    let anon_ok = client
        .post(format!("{base}/api/upload"))
        .json(&json!({
            "anonymous": true,
            "user": "匿名-1234abcd",
            "project": "TCER-Rust",
            "sessions": [{"session_id": "anon1", "total_tokens": 50_000, "net_loc": 20, "cost_usd": 0.2}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(anon_ok.status(), 200);

    // 6. Query dashboard & manager endpoints
    for ep in [
        "/api/me",
        "/api/filters",
        "/api/overview?metric=tcer",
        "/api/detail?dimension=project",
        "/api/exec",
        "/api/engineering",
        "/api/diagnosis",
        "/api/projects",
        "/api/dimensions",
        "/api/compare?dimension=model&metric=tcer",
        "/api/insights",
        "/api/sessions",
        "/api/group-summary?project=TCER-Rust",
        "/api/concepts/whoami",
        "/api/concepts/org",
        "/api/concepts/me",
        "/api/concepts/status",
    ] {
        let resp = client
            .get(format!("{base}{ep}"))
            .bearer_auth(&login_tok)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200, "endpoint {ep} failed");
    }

    // Verify historical "codebuddy" -> "workbuddy" display normalization in `/api/sessions`
    let sess_json: Value = client
        .get(format!("{base}/api/sessions"))
        .bearer_auth(&login_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let cb_row = sess_json["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["session_id"] == "sess-legacy-cb")
        .unwrap();
    assert_eq!(cb_row["source"], "workbuddy");

    // 7. RBAC on POST /api/aliases & R3 anti-spoofing via single non-admin account
    t.db.create_user("mallory", "pw").unwrap();
    let mallory_login: Value = client
        .post(format!("{base}/api/login"))
        .json(&json!({"username": "mallory", "password": "pw"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mallory_tok = mallory_login["token"].as_str().unwrap().to_string();

    let alias_forbidden = client
        .post(format!("{base}/api/aliases"))
        .bearer_auth(&mallory_tok)
        .json(&json!({"kind": "project", "raw": "TCER-Rust", "canonical": "Pwned"}))
        .send()
        .await
        .unwrap();
    assert_eq!(alias_forbidden.status(), 403);

    let alias_admin_ok = client
        .post(format!("{base}/api/aliases"))
        .bearer_auth(&login_tok)
        .json(&json!({"kind": "project", "raw": "TCER-Legacy", "canonical": "TCER-Rust"}))
        .send()
        .await
        .unwrap();
    assert_eq!(alias_admin_ok.status(), 200);

    // Mallory tries to spoof 5 distinct `user` values to defeat Redline R3 (>= 5 persons)
    for idx in 1..=5 {
        let r = client
            .post(format!("{base}/api/upload"))
            .bearer_auth(&mallory_tok)
            .json(&json!({
                "user": format!("spoofed-member-{idx}"),
                "project": "TCER-Rust",
                "semantic_consent": true,
                "sessions": [{
                    "session_id": format!("mallory-s{idx}"),
                    "source": "claude",
                    "total_tokens": 10_000,
                    "cost_usd": 0.1,
                    "conversation": [
                        {"role": "user", "type": "text", "text": "查一下热更配置"},
                        {"role": "assistant", "type": "text", "text": "好的"}
                    ]
                }]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
    }
    t.state.concepts_pipeline.rebuild(&t.db, false).unwrap();
    let diag_after_spoof: Value = client
        .get(format!("{base}/api/concepts/diagnosis"))
        .bearer_auth(&login_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(diag_after_spoof["insufficient"], true);
    assert!(
        diag_after_spoof["coverage"]["analysed_persons"]
            .as_u64()
            .unwrap()
            <= 2
    );

    // Synchronous consent withdrawal scrubs conversation from uploads.raw_json AND purges derived tables
    let withdraw_res: Value = client
        .post(format!("{base}/api/concepts/consent"))
        .bearer_auth(&mallory_tok)
        .json(&json!({"on": false}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(withdraw_res["ok"], true);
    {
        let conn = t.db.connect().unwrap();
        let remaining_convo: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM uploads WHERE uploaded_by='mallory' AND instr(raw_json, '\"conversation\"') > 0",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(remaining_convo, 0);
        let remaining_utt: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM utterance WHERE owner='mallory'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(remaining_utt, 0);
    }

    server_handle.abort();
}

#[test]
fn test_redline_r5_fenced_code_secret_redaction_and_statistical_guards() {
    // P0-1: Secrets inside Markdown code fences must be redacted BEFORE camelCase splitting
    let raw = "排查配置：\n```python\napi_key = \"sk-1234567890abcdef12345678\"\naws = \"AKIAIOSFODNN7EXAMPLE\"\ngh = \"ghp_1234abcdEFGH567890\"\ntcer = \"tcer_1234567890abcdef12345678\"\npassword = \"SuperSecret123\"\nmail = \"alice@corp.com\"\nhost = \"192.168.1.42\"\ndef loadUserConfig(userId):\n    return userId\n```";
    let cleaned = ingest::clean_text(raw);
    assert!(!cleaned.contains("AKIAIOSFODNN7"));
    assert!(!cleaned.contains("EXAMPLE"));
    assert!(!cleaned.contains("1234567890abcdef"));
    assert!(!cleaned.contains("1234abcd"));
    assert!(!cleaned.contains("SuperSecret123"));
    assert!(!cleaned.contains("alice"));
    assert!(!cleaned.contains("corp"));
    assert!(!cleaned.contains("192"));
    assert!(cleaned.contains("[密钥]"));
    assert!(cleaned.contains("[邮箱]"));
    assert!(cleaned.contains("[内网IP]"));
    assert!(cleaned.contains("load User Config"));

    // P0-6: Non-ASCII path with uppercase ASCII rules dir must not panic in norm_context_hint
    assert_eq!(
        ingest::norm_context_hint("/工作区/中文项目/.CLAUDE/RULES/team.md"),
        ".CLAUDE/RULES/team.md"
    );

    // P1-6: agg_metrics computes TCER strictly on matched (net_loc, total_tokens) subset
    let mut with_loc = synthetic_row(1);
    with_loc.net_loc = Some(100);
    with_loc.total_tokens = Some(1_000_000);
    let mut without_loc = synthetic_row(2);
    without_loc.net_loc = None;
    without_loc.total_tokens = Some(9_000_000);
    let agg = agg_metrics(&[with_loc, without_loc]);
    assert_eq!(agg["total_tokens"], 10_000_000);
    assert_eq!(agg["tcer"], 100.0);

    // P1-6: grade() checks post-stratification effective N (2 vs 2 usable stratum != "strong")
    let mut a_strata = BTreeMap::new();
    a_strata.insert("overlap|S".to_string(), vec![200.0, 210.0]);
    a_strata.insert("only_a|L".to_string(), vec![200.0; 10]);
    let mut b_strata = BTreeMap::new();
    b_strata.insert("overlap|S".to_string(), vec![100.0, 105.0]);
    b_strata.insert("only_b|M".to_string(), vec![100.0; 10]);
    let cmp = analysis::compare_groups(&a_strata, &b_strata, 200);
    assert!(cmp.stratified);
    assert_eq!(cmp.effective_n_a, 2);
    assert_ne!(analysis::grade(12, 12, &cmp), "strong");
}

