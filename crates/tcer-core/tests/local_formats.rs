use rusqlite::Connection;
use std::fs;
use tcer_core::cross_source;
use tcer_core::models::{NativeExecutionRef, OrchestrationInfo};
use tcer_core::readers::{codex, omp, parse_json_line_lossy, t3};
use tcer_core::{
    coverage, metric_defs, metrics, models::SessionMeta, transcript::Block, transcript_sources,
};

#[test]
fn exec_patches_need_literal_input_and_a_matching_success_result() {
    use serde_json::json;
    let path = std::env::temp_dir().join(format!("exec_patch_{}.jsonl", std::process::id()));
    let direct = "text(await tools.apply_patch(\x60*** Begin Patch\n*** Add File: a.rs\n+abc\n*** End Patch\x60))";
    let indirect = "await eval(load('p'))(String.raw\x60*** Begin Patch\n*** Add File: b.rs\n+b\n+c\n*** End Patch\x60)";
    let setup = "store('p',\x60async s=>text(await tools.apply_patch(s))\x60)";
    let dynamic = direct.replace("+abc", "+\x24{value}");
    let ok = json!([{"type":"input_text","text":"Script completed\nWall time: 0.1s"},{"type":"input_text","text":"{}"}]);
    let mut rows = Vec::new();
    for (id, input, result) in [
        ("unbound", indirect, Some(ok.clone())),
        ("setup", setup, Some(json!("Script completed"))),
        ("direct", direct, Some(ok.clone())),
        ("indirect", indirect, Some(ok.clone())),
        ("dynamic", dynamic.as_str(), Some(ok)),
        (
            "failed",
            direct,
            Some(json!(
                "Script failed\nScript error: apply_patch verification failed"
            )),
        ),
        ("no_receipt", direct, Some(json!("Script completed"))),
        ("pending", direct, None),
    ] {
        rows.push(json!({"type":"response_item","payload":{"type":"custom_tool_call","name":"exec","call_id":id,"input":input}}).to_string());
        if let Some(output) = result {
            rows.push(json!({"type":"response_item","payload":{"type":"custom_tool_call_output","call_id":id,"output":output}}).to_string());
        }
    }
    fs::write(&path, rows.join("\n")).unwrap();
    let usage = codex::aggregate_single(&path);
    let loc = codex::loc_scan_single(&path).0;
    fs::remove_file(path).unwrap();
    assert_eq!(usage.tool_errors, 1);
    assert_eq!(usage.tool_calls["Edit"], 5);
    assert_eq!(loc.added, 3);
    assert_eq!(loc.file_edit_counts.len(), 2);
}

#[test]
fn codex_child_excludes_copied_parent_header_calls_and_edits() {
    let path = std::env::temp_dir().join(format!("codex_prefix_{}.jsonl", std::process::id()));
    let rows = [
        r#"{"type":"session_meta","payload":{"id":"child","parent_thread_id":"parent","subagent_history_start_ordinal":4}}"#,
        r#"{"type":"session_meta","payload":{"id":"parent"}}"#,
        r#"{"type":"response_item","payload":{"type":"custom_tool_call","name":"apply_patch","call_id":"inherited","input":"*** Begin Patch\n*** Add File: copy.rs\n+abc\n*** End Patch"}}"#,
        r#"{"type":"response_item","payload":{"type":"custom_tool_call_output","call_id":"inherited","output":"Success"}}"#,
        r#"{"type":"response_item","payload":{"type":"function_call","name":"view_image","call_id":"own"}}"#,
        r#"{"type":"response_item","payload":{"type":"function_call_output","call_id":"own","output":"ok"}}"#,
    ];
    fs::write(&path, rows.join("\n")).unwrap();
    let usage = codex::aggregate_single(&path);
    let meta = codex::read_session_meta(&path);
    let loc = codex::loc_scan_single(&path).0;
    let census = coverage::codex_coverage(Some(std::slice::from_ref(&path)), true);
    fs::remove_file(path).unwrap();
    assert_eq!(meta.session_id.as_deref(), Some("child"));
    assert_eq!(usage.tool_calls.len(), 1);
    assert_eq!(usage.tool_calls["Read"], 1);
    assert_eq!(loc.added, 0);
    assert_eq!(census.lines, rows.len());
    assert!(
        census
            .checks
            .iter()
            .any(|c| c.name == "reader_tool_calls_match" && c.ok)
    );
}

#[test]
fn t3_multi_file_diff_keeps_paths_and_deleted_files_separate() {
    let path = std::env::temp_dir().join(format!("t3_diff_{}.sqlite", std::process::id()));
    let db = Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE orchestration_v2_projection_turn_items(thread_id, ordinal, type, status, payload_json);").unwrap();
    let payload = serde_json::json!({
        "fileName": "src/a.rs",
        "diffStr": concat!(
            "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -0,0 +1 @@\n+abc\n",
            "diff --git a/old.md b/old.md\n--- \"a/C:\\\\docs\\\\old.md\"\n+++ /dev/null\n@@ -1 +0,0 @@\n-xyz\n"
        )
    });
    db.execute("INSERT INTO orchestration_v2_projection_turn_items VALUES ('s', 1, 'file_change', 'completed', ?1)", [payload.to_string()]).unwrap();
    drop(db);
    let (loc, saw) = t3::loc_scan_single(&path, "s");
    fs::remove_file(path).unwrap();
    assert!(saw);
    assert_eq!((loc.added, loc.deleted, loc.doc_deleted), (1, 1, 1));
    assert_eq!(loc.file_edit_counts.len(), 2);
    assert_eq!(loc.rework_deleted, 0);
}

#[test]
fn resumed_provider_segments_are_reconciled_once_and_only_with_strong_links() {
    let path = std::env::temp_dir().join(format!("t3_resume_{}.sqlite", std::process::id()));
    let db = Connection::open(&path).unwrap();
    db.execute_batch(r#"
        CREATE TABLE orchestration_v2_projection_provider_threads(provider_thread_id, thread_id, provider_instance_id, payload_json);
        CREATE TABLE orchestration_v2_projection_provider_turns(provider_thread_id, payload_json);
        INSERT INTO orchestration_v2_projection_provider_threads VALUES
          ('p1', 'r', 'test', '{"nativeThreadRef":{"nativeId":"same","strength":"strong"}}'),
          ('p2', 'r', 'test', '{"nativeThreadRef":{"nativeId":"same","strength":"strong"}}'),
          ('p3', 'r', 'test', '{"nativeThreadRef":{"nativeId":"same","strength":"weak"}}'),
          ('p4', 'r', 'other', '{"nativeThreadRef":{"nativeId":"same","strength":"strong"}}');
        INSERT INTO orchestration_v2_projection_provider_turns VALUES
          ('p1', '{"turnTokenUsage":{"usageStatus":"complete","inputTokens":10}}'),
          ('p2', '{"turnTokenUsage":{"usageStatus":"partial","outputTokens":5}}'),
          ('p3', '{"turnTokenUsage":{"usageStatus":"complete","inputTokens":100}}'),
          ('p4', '{"turnTokenUsage":{"usageStatus":"complete","inputTokens":200}}');
    "#).unwrap();
    drop(db);
    let native = NativeExecutionRef {
        driver: "test".into(),
        native_id: "same".into(),
        strength: "strong".into(),
        ..Default::default()
    };
    let info = OrchestrationInfo {
        native_refs: vec![native.clone(), native],
        ..Default::default()
    };
    let rows = cross_source::reconcile_orchestration(&path, "r", &info);
    fs::remove_file(path).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].t3_tokens, 15);
    assert_eq!(rows[0].t3_usage.as_ref().unwrap().partial_usage_turns, 1);
}

#[test]
fn malformed_surrogate_preserves_usage_calls_and_valid_escapes() {
    let row = br#"{"type":"message","message":{"role":"assistant","model":"example","usage":{"input":12,"output":3,"totalTokens":15},"content":[{"type":"text","text":"\ud83d\ude00\ud83d\\ud800\udc00"},{"type":"toolCall","name":"bash","id":"c"}]}}"#;
    let event = parse_json_line_lossy(row).unwrap();
    assert_eq!(event["message"]["content"][0]["text"], "😀�\\ud800�");
    assert!(parse_json_line_lossy(br#"{"x":"\ud800","y":}"#).is_none());
    let path = std::env::temp_dir().join(format!("omp_unicode_{}.jsonl", std::process::id()));
    let lines = [
        br#"{"type":"session","id":"s","cwd":"/tmp"}"#.as_slice(),
        row,
        br#"{"type":"message","message":{"role":"toolResult","toolCallId":"c","isError":false}}"#,
    ];
    fs::write(&path, lines.join(&b'\n')).unwrap();
    let usage = omp::aggregate_single(&path, false);
    let census = coverage::omp_coverage(Some(std::slice::from_ref(&path)), true);
    fs::remove_file(path).unwrap();
    assert_eq!(usage.total(), 15);
    assert_eq!(usage.tool_calls["Bash"], 1);
    assert_eq!((census.recovered_json, census.bad_json), (1, 0));
    assert!(census.ok(), "{:?}", census.failed_checks());
}

#[test]
fn codex_goal_injection_is_not_a_result_but_unpaired_calls_still_fail() {
    let path = std::env::temp_dir().join(format!("codex_goals_{}.jsonl", std::process::id()));
    let rows = concat!(
        r#"{"type":"session_meta","payload":{"id":"s","cli_version":"0.180.0"}}"#,
        "\n",
        r#"{"type":"response_item","payload":{"type":"function_call_output","namespace":"agent","name":"goal_objective","id":"fco_x","output":"Exit code: 1"}}"#,
        "\n",
        r#"{"type":"response_item","payload":{"type":"function_call","call_id":"c","name":"request_user_input_async"}}"#,
        "\n",
        r#"{"type":"response_item","payload":{"type":"function_call_output","call_id":"c","output":"ok"}}"#,
    );
    fs::write(&path, rows).unwrap();
    let files = Some(std::slice::from_ref(&path));
    let usage = codex::aggregate_single(&path);
    let census = coverage::codex_coverage(files, true);
    assert_eq!(usage.tool_errors, 0);
    assert_eq!(usage.tool_calls["AskUserQuestion"], 1);
    assert!(census.ok(), "{:?}", census.failed_checks());
    fs::write(
        &path,
        rows.replace("\"id\":\"fco_x\"", "\"call_id\":\"orphan\""),
    )
    .unwrap();
    let broken = coverage::codex_coverage(files, true);
    fs::remove_file(path).unwrap();
    assert!(
        broken
            .failed_checks()
            .iter()
            .any(|c| c.name == "tool_results_have_calls")
    );
}

#[test]
fn t3_search_and_completed_compaction_reach_metrics_and_transcript() {
    let path = std::env::temp_dir().join(format!("t3_items_{}.sqlite", std::process::id()));
    let db = Connection::open(&path).unwrap();
    db.execute_batch(r#"
        CREATE TABLE orchestration_v2_projection_threads(thread_id, created_at, updated_at, payload_json);
        INSERT INTO orchestration_v2_projection_threads VALUES ('s', NULL, NULL, '{}');
        CREATE TABLE orchestration_v2_projection_provider_turns(thread_id, ordinal, provider_turn_id, started_at, completed_at, payload_json);
        INSERT INTO orchestration_v2_projection_provider_turns VALUES ('s', 0, 't', NULL, NULL, '{"turnTokenUsage":{"usageStatus":"complete","inputTokens":150,"outputTokens":5}}');
        CREATE TABLE orchestration_v2_projection_turn_items(thread_id, ordinal, provider_turn_id, type, status, payload_json);
        INSERT INTO orchestration_v2_projection_turn_items VALUES
          ('s', 0, 't', 'web_search', 'completed', '{"id":"w","patterns":["abc"]}'),
          ('s', 1, 't', 'compaction', 'completed', '{"beforeTokenCount":120,"afterTokenCount":40}'),
          ('s', 2, 't', 'compaction', 'cancelled', '{"beforeTokenCount":140,"afterTokenCount":2}'),
          ('s', 3, 't', 'dynamic_tool', 'completed', '{"toolName":"view_image"}');
    "#).unwrap();
    drop(db);
    let u = t3::aggregate_single(&path, "s", true).unwrap();
    let transcript = transcript_sources::build_transcript("t3", &path, Some("s"), None).unwrap();
    let census = coverage::t3_coverage(Some(std::slice::from_ref(&path)), true);
    fs::remove_file(path).unwrap();
    assert!(census.ok(), "{:?}", census.failed_checks());
    assert_eq!(u.total(), 155);
    assert_eq!((u.web_search_count, u.web_search_end_count), (1, 1));
    assert_eq!((u.tool_calls["Read"], u.tool_calls["WebSearch"]), (1, 1));
    assert_eq!(u.compaction_turns, [0]);
    assert_eq!(u.compaction_discarded_tokens, 80);
    let r = metrics::compute(
        SessionMeta {
            source: "t3".into(),
            ..Default::default()
        },
        u,
        None,
        &Default::default(),
    );
    assert_eq!(metric_defs::display(&r, "compactions"), "1");
    assert_eq!(metric_defs::display(&r, "compaction_cost"), "80（峰 120）");
    let n = transcript
        .messages
        .iter()
        .flat_map(|m| &m.blocks)
        .filter(|b| matches!(b, Block::Event(e) if e.kind == "compaction"))
        .count();
    assert_eq!(n, 1);
}
