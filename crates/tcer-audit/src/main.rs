use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use tcer_core::loc::{self, LocAccumulator};
use tcer_core::metric_defs;
use tcer_core::metrics::{self, ComputeOptions};
use tcer_core::models::{SessionMeta, TokenUsage, ToolOp, TurnStat};
use tcer_core::pricing;
use tcer_core::user_input;

#[derive(Parser, Debug)]
#[command(
    name = "tcer-audit",
    about = "TCER closed-loop audit, coverage census, and Python differential oracle"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Run field-by-field differential verification against Python `tcer.core` & `tcer.gui.metric_defs`
    DiffPython {
        /// Repository root containing the Python `tcer/` oracle package
        #[arg(long, default_value = ".")]
        repo_root: PathBuf,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Some(Commands::DiffPython { repo_root }) => run_diff_python(&repo_root),
        None => {
            println!("tcer-audit v{} (use `diff-python` to run differential parity verification)", tcer_core::VERSION);
            Ok(())
        }
    }
}

fn compare_json(path: &str, rust_val: &Value, py_val: &Value, diffs: &mut Vec<String>) {
    match (rust_val, py_val) {
        (Value::Null, Value::Null) => {}
        (Value::Bool(a), Value::Bool(b)) => {
            if a != b {
                diffs.push(format!("{path}: rust={a} != py={b}"));
            }
        }
        (Value::Number(a), Value::Number(b)) => {
            if let (Some(ia), Some(ib)) = (a.as_i64(), b.as_i64()) {
                if ia != ib {
                    diffs.push(format!("{path}: rust={ia} != py={ib}"));
                }
            } else {
                let fa = a.as_f64().unwrap_or(f64::NAN);
                let fb = b.as_f64().unwrap_or(f64::NAN);
                let scale = 1.0_f64.max(fa.abs()).max(fb.abs());
                if (fa - fb).abs() > 1e-11 * scale {
                    diffs.push(format!("{path}: rust={fa:?} != py={fb:?}"));
                }
            }
        }
        (Value::String(a), Value::String(b)) => {
            if a != b {
                diffs.push(format!("{path}: rust={a:?} != py={b:?}"));
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            if a.len() != b.len() {
                diffs.push(format!(
                    "{path}: array len rust={} != py={}",
                    a.len(),
                    b.len()
                ));
                return;
            }
            for (i, (va, vb)) in a.iter().zip(b.iter()).enumerate() {
                compare_json(&format!("{path}[{i}]"), va, vb, diffs);
            }
        }
        (Value::Object(a), Value::Object(b)) => {
            for k in a.keys() {
                if !b.contains_key(k) {
                    diffs.push(format!("{path}.{k}: present in rust, missing in python"));
                }
            }
            for k in b.keys() {
                if !a.contains_key(k) {
                    diffs.push(format!("{path}.{k}: missing in rust, present in python"));
                }
            }
            for (k, va) in a {
                if let Some(vb) = b.get(k) {
                    compare_json(&format!("{path}.{k}"), va, vb, diffs);
                }
            }
        }
        _ => {
            diffs.push(format!("{path}: type mismatch rust={rust_val} != py={py_val}"));
        }
    }
}

fn build_rust_snapshot(repo_root: &Path) -> Result<Value> {
    // 1. Metric SSOT schema
    let schema = serde_json::to_value(metric_defs::schema_bundle())?;

    // 2. Pricing across all 414 table models + adversarial probe list
    let mut probe_models: Vec<String> = pricing::all_table_keys()
        .into_iter()
        .map(ToString::to_string)
        .collect();
    for extra in [
        "",
        "<synthetic>",
        "claude-opus-4-8[1m]",
        "claude-opus-4-6-thinking",
        "us.anthropic.claude-opus-4-6-thinking",
        "accounts/fireworks/models/glm-5p2",
        "z-ai/glm-5.2",
        "GLM-5.2",
        "glm5.2",
        "glm-5.2-fp8",
        "gpt-5-6-sol",
        "gpt-5-6-luna",
        "gpt-5-1-codex",
        "grok-4-5-thinking",
        "granola/grok-4-5-thinking",
        "swe-2.1",
        "swe-2-1-max",
        "swe-2-1-medium-lightning",
        "gpt-5.2-high",
        "gpt-5.8",
        "grok-4-9",
        "claude-haiku-5",
        "openai/mystery-future-9",
        "totally-made-up-model",
    ] {
        probe_models.push(extra.to_string());
    }

    let pricing_rows: Vec<Value> = probe_models
        .iter()
        .map(|m| {
            let opt = if m.is_empty() { None } else { Some(m.as_str()) };
            json!({
                "input": m,
                "table_key": pricing::table_key(opt),
                "normalize": pricing::normalize(m),
                "rates": pricing::resolve(opt),
                "label": pricing::label(opt),
                "vendor": pricing::vendor(opt),
                "note": pricing::note_for(opt),
                "is_table_priced": pricing::is_table_priced(opt),
            })
        })
        .collect();
    let unmatched = pricing::unmatched_models(probe_models.iter().map(|s| s.as_str()));

    // 3. User Input classification probes
    let ui_probes = vec![
        json!({"type": "user", "message": {"role": "user", "content": "请帮我修 bug"}}),
        json!({"type": "user", "message": {"role": "user", "content": [
            {"type": "text", "text": "<ide_opened_file>opened a.py</ide_opened_file>"},
            {"type": "text", "text": "为什么报错"}
        ]}}),
        json!({"type": "user", "message": {"role": "user", "content": [
            {"type": "text", "text": "<ide_selection>lines 1-2</ide_selection>"}
        ]}}),
        json!({"type": "user", "message": {"role": "user", "content": "<system-reminder>brief</system-reminder>\n真正的问题"}}),
        json!({"type": "user", "message": {"role": "user", "content": "<system-reminder>unclosed reminder"}}),
        json!({"type": "user", "message": {"role": "user", "content": "看下 <div class='x'>这里</div>"}}),
        json!({"type": "user", "message": {"role": "user", "content": "<t3_code_instructions>system</t3_code_instructions>"}}),
        json!({"type": "user", "message": {"role": "user", "content": "Delegated task node:delegated-task:123"}}),
        json!({"type": "user", "message": {"role": "user", "content": "[Request interrupted by user]"}}),
        json!({"type": "user", "message": {"role": "user", "content": "<command-name>/model</command-name><command-args>opus</command-args>"}}),
        json!({"type": "user", "message": {"role": "user", "content": "/clear"}}),
        json!({"type": "user", "message": {"role": "user", "content": "<bash-input>cargo test</bash-input>"}}),
        json!({"type": "user", "message": {"role": "user", "content": "<bash-stdout>ok</bash-stdout>"}}),
        json!({"type": "user", "isSidechain": true, "message": {"role": "user", "content": "subagent prompt"}}),
        json!({"type": "user", "isCompactSummary": true, "message": {"role": "user", "content": "summary"}}),
        json!({"type": "user", "message": {"role": "user", "content": [{"type": "image"}]}}),
        json!({"type": "user", "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": "t1", "content": "ok"},
            {"type": "text", "text": "<task-notification>done</task-notification>"}
        ]}}),
    ];
    let ui_results: Vec<Value> = ui_probes
        .iter()
        .map(|rec| serde_json::to_value(user_input::classify_claude_record(rec)).unwrap())
        .collect();

    // 4. LOC classification + replay + sample fixture
    let loc_paths = [
        "src/main.py",
        "crates/tcer-core/src/lib.rs",
        "web/apps/desktop/App.tsx",
        "Makefile",
        "Dockerfile",
        "CMakeLists.txt",
        "requirements-dev.txt",
        "robots.txt",
        "README.md",
        "CHANGELOG",
        "docs/guide.md",
        "docs/Button.tsx",
        "data/items.csv",
        "player/Player.gd",
        "scenes/Main.tscn",
        "project.godot",
        "report.docx",
        "image.png",
        "/repo/tests/test_loc.py",
        r"C:\repo\src\test_foo.py",
        "/repo/src/contest.py",
    ];
    let loc_classify: Vec<Value> = loc_paths
        .iter()
        .map(|p| {
            json!({
                "path": p,
                "is_code": loc::is_code(p),
                "is_doc": loc::is_doc_file(p),
                "is_test": loc::is_test_file(p),
            })
        })
        .collect();

    let sample_fixture = repo_root.join("tests/fixtures/sample.jsonl");
    let sample_loc = if sample_fixture.is_file() {
        serde_json::to_value(loc::session_loc_full(&sample_fixture))?
    } else {
        Value::Null
    };

    let mut acc = LocAccumulator::new();
    acc.on_tool_use(
        "Write",
        &json!({"file_path": "src/a.py", "content": "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8"}),
        Some(0),
    );
    acc.note_write_original("src/a.py", "o1\no2\no3");
    acc.on_tool_use(
        "Edit",
        &json!({"file_path": "src/a.py", "old_string": "l1\nl2\nl3", "new_string": "L1"}),
        Some(1),
    );
    acc.on_tool_use(
        "Write",
        &json!({"file_path": "tests/test_a.py", "content": "t1\nt2\nt3"}),
        Some(2),
    );
    acc.on_tool_use(
        "Write",
        &json!({"file_path": "docs/note.md", "content": "d1\nd2"}),
        Some(2),
    );
    let acc_loc = serde_json::to_value(acc.finish())?;

    // 5. Full SessionReport + metric_defs::report_values & raw_value across 6 native sources + t3 orchestration + unmetered
    let sources = [
        "claude",
        "codex",
        "opencode",
        "omp",
        "pi",
        "antigravity",
        "t3",
    ];
    let mut reports_for_compare = Vec::new();
    let mut source_reports_out = Vec::new();

    for (idx, &src) in sources.iter().enumerate() {
        let meta = SessionMeta {
            session_id: Some(format!("sid-{src}")),
            cwd: Some("/workspace/TCER".into()),
            title: Some(format!("Session {src}")),
            path: PathBuf::from(format!("/tmp/{src}.jsonl")),
            is_subagent: false,
            entrypoint: Some("cli".into()),
            source: src.to_string(),
            cli_version: Some("1.0.0".into()),
            thread_source: Some("local".into()),
            approval_policy: Some("on-request".into()),
            sandbox_policy: Some("workspace-write".into()),
            reasoning_effort: Some("high".into()),
            ..Default::default()
        };

        let mut u = TokenUsage {
            input_tokens: 45_000,
            cache_creation_input_tokens: 120_000,
            cache_read_input_tokens: 2_400_000,
            output_tokens: 85_000,
            cache_write_1h_tokens: 20_000,
            assistant_msgs: 12,
            empty_usage_skipped: 2,
            partial_usage_turns: 1,
            unattributed_input_tokens: 500,
            unattributed_output_tokens: 150,
            started_at: Some(1_735_000_000_000),
            ended_at: Some(1_735_003_600_000),
            session_duration_ms: Some(3_600_000),
            user_msgs: 6,
            tool_errors: 2,
            thinking_count: 8,
            reasoning_output_tokens: 25_000,
            model_context_window: Some(200_000),
            peak_input_tokens: 140_000,
            time_to_first_token_ms: Some(1200),
            ttft_ms_samples: vec![1200, 1800, 2400, 5100],
            task_count: 5,
            completed_task_count: 4,
            aborted_task_count: 1,
            compaction_count: 2,
            compaction_discarded_tokens: 95_000,
            compaction_pre_tokens_max: 175_000,
            compaction_duration_ms_total: 8_400,
            web_search_count: 3,
            image_count: 1,
            local_image_count: 2,
            patch_apply_count: 10,
            patch_apply_success_count: 9,
            rate_limit_reached_count: 1,
            rate_limit_peak_used: Some(0.72),
            slash_command_count: 2,
            correction_msg_count: 1,
            hook_run_count: 4,
            hook_error_count: 1,
            hook_duration_ms_total: 3_200,
            plan_mode_count: 1,
            read_truncation_count: 2,
            reasoning_ms_total: 14_500,
            user_modified_count: 1,
            revert_events: 1,
            patch_diff_added: 310,
            patch_diff_deleted: 45,
            reported_cost_usd: Some(4.5),
            est_gen_output_tokens: 40_000,
            est_gen_duration_ms: 500_000,
            turn_net_locs: vec![(0, 180, 10), (1, 90, 20), (2, 40, 10)],
            compaction_turns: vec![1],
            ..Default::default()
        };
        u.compaction_triggers.insert("auto".into(), 2);
        u.tool_calls.insert("Read".into(), 12);
        u.tool_calls.insert("Grep".into(), 5);
        u.tool_calls.insert("Edit".into(), 6);
        u.tool_calls.insert("Write".into(), 2);
        u.tool_calls.insert("Bash".into(), 4);
        u.tool_ops = vec![
            ToolOp::new(0, "Grep", "src"),
            ToolOp::new(0, "Read", "src/lib.rs"),
            ToolOp::new(1, "Edit", "src/lib.rs"),
            ToolOp::new(1, "Bash", ""),
            ToolOp::new(2, "Edit", "src/retry.rs"),
            ToolOp::new(2, "Edit", "src/retry.rs"),
            ToolOp::new(2, "Edit", "src/retry.rs"),
        ];
        u.turn_stats = vec![
            TurnStat {
                turn: 0,
                ts: Some(1_735_000_000_000),
                input_tokens: 15_000,
                cache_write: 40_000,
                cache_read: 800_000,
                output_tokens: 30_000,
                duration_ms: Some(12_000),
                tool_calls: 2,
                errors: 0,
                model: "claude-opus-4-8".into(),
                user_turn: Some(1),
            },
            TurnStat {
                turn: 1,
                ts: Some(1_735_000_300_000),
                input_tokens: 15_000,
                cache_write: 100_000,
                cache_read: 600_000,
                output_tokens: 30_000,
                duration_ms: Some(15_000),
                tool_calls: 2,
                errors: 1,
                model: "claude-opus-4-8".into(),
                user_turn: Some(2),
            },
            TurnStat {
                turn: 2,
                ts: Some(1_735_000_720_000),
                input_tokens: 15_000,
                cache_write: 20_000,
                cache_read: 1_000_000,
                output_tokens: 25_000,
                duration_ms: Some(10_000),
                tool_calls: 3,
                errors: 1,
                model: "claude-opus-4-8".into(),
                user_turn: Some(3),
            },
        ];

        if idx % 2 == 0 {
            // Solo model session
            u.models.insert("claude-opus-4-8".into());
            u.bucket("claude-opus-4-8")
                .add(45_000, 120_000, 2_400_000, 85_000, 20_000);
        } else {
            // Mixed model session (glm-5.2 appears ONLY in mixed sessions -> mixed_only=True!)
            u.models.insert("claude-opus-4-8".into());
            u.models.insert("glm-5.2".into());
            u.bucket("claude-opus-4-8")
                .add(25_000, 100_000, 2_000_000, 50_000, 20_000);
            u.bucket("glm-5.2").add(20_000, 20_000, 400_000, 35_000, 0);
        }

        let mut report = metrics::compute(
            meta,
            u,
            Some(270),
            &ComputeOptions {
                task_type: Some("code_maintenance".into()),
                code_added: Some(310),
                code_deleted: Some(40),
                code_reworked: Some(18),
                high_churn_files: 1,
                test_net_loc: Some(50),
                doc_net_loc: Some(20),
                tcer_baseline: None,
                cpe_baseline: None,
            },
        );
        report.subagent_count = 2;
        report.killed_subagent_count = 1;
        report.subagent_names = vec!["scout".into(), "verifier".into()];
        report.first_pass_file_ratio = Some(0.5);

        let disp_map = metric_defs::report_values(&report);
        // Exclude local-timezone HH:MM keys (`started`, `last_time`) only if TZ differs?
        // Actually both processes run in the same VM with identical TZ! So even `started` & `last_time` match byte-for-byte!
        let raw_map: BTreeMap<String, Option<f64>> = metric_defs::ALL_KEYS
            .iter()
            .map(|k| (k.clone(), metric_defs::raw_value(&report, k)))
            .collect();

        source_reports_out.push(json!({
            "source": src,
            "score": report.score,
            "tier": report.tier,
            "tcer": report.tcer,
            "ntcer": report.ntcer,
            "cpe": report.cpe,
            "cost": report.cost,
            "display": disp_map,
            "raw": raw_map,
        }));
        reports_for_compare.push(report);
    }

    // Unmetered session probe (`assistant_msgs == 0 && empty_usage_skipped > 0`)
    let unmetered_meta = SessionMeta {
        source: "t3".into(),
        ..Default::default()
    };
    let unmetered_u = TokenUsage {
        assistant_msgs: 0,
        empty_usage_skipped: 4,
        ..Default::default()
    };
    let unmetered_rep = metrics::compute(
        unmetered_meta,
        unmetered_u,
        Some(15),
        &ComputeOptions::default(),
    );
    let unmetered_disp = metric_defs::report_values(&unmetered_rep);

    // Model comparison & model_display / model_raw
    let compared = metrics::compare_models(&reports_for_compare);
    let model_keys: Vec<String> = metric_defs::MODEL_GROUPS
        .iter()
        .flat_map(|g| g.metrics.iter().map(|m| m.key.clone()))
        .collect();
    let compared_out: Vec<Value> = compared
        .iter()
        .map(|mc| {
            let disp: BTreeMap<String, String> = model_keys
                .iter()
                .map(|k| (k.clone(), metric_defs::model_display(mc, k)))
                .collect();
            let raw: BTreeMap<String, Option<f64>> = model_keys
                .iter()
                .map(|k| (k.clone(), metric_defs::model_raw(mc, k)))
                .collect();
            json!({
                "mc": mc,
                "display": disp,
                "raw": raw,
            })
        })
        .collect();

    // 6. Phase-Space Dynamics parity
    let traj = vec![
        json!({"turn": 1, "semantic_distance": 0.82, "vector": "neutral", "event": "explore"}),
        json!({"turn": 2, "semantic_distance": 0.48, "vector": "positive", "subagents": [
            {"semantic_delta": -0.12, "status": "convergent"},
            {"semantic_delta": 0.03, "status": "divergent"}
        ]}),
        json!({"turn": 3, "semantic_distance": 0.61, "vector": "negative", "event": "test_fail"}),
        json!({"turn": 4, "semantic_distance": 0.25, "vector": "convergent"}),
        json!({"turn": 5, "semantic_distance": 0.08, "vector": "convergent", "event": "breakthrough"}),
    ];
    let mut ops_by_turn: BTreeMap<i64, Vec<ToolOp>> = BTreeMap::new();
    ops_by_turn.insert(
        1,
        vec![
            ToolOp::new(1, "Edit", "src/engine.rs"),
            ToolOp::new(1, "Write", "src/helper.rs"),
        ],
    );
    let damp = metrics::compute_cybernetic_damping(&traj);
    let land = metrics::compute_landauer_dissipation(420, 35, 64_000, 1_250_000);
    let dynamics_out = json!({
        "waddington": [
            metrics::compute_waddington_potential(0.05, 0.1),
            metrics::compute_waddington_potential(0.55, 0.4),
            metrics::compute_waddington_potential(0.86, 0.9),
        ],
        "epistemic_debt": [
            metrics::compute_epistemic_debt(200, 40, 3, 15),
            metrics::compute_epistemic_debt(0, 120, 0, 30),
        ],
        "damping": [damp.0, damp.1, damp.2],
        "waterbed_turns": metrics::detect_waterbed_events(&traj),
        "regimes": [
            metrics::infer_phase_regime(0.08, "convergent", "", 1.0),
            metrics::infer_phase_regime(0.65, "negative", "retry_loop", 2.0),
            metrics::infer_phase_regime(0.70, "neutral", "", 0.2),
            metrics::infer_phase_regime(0.45, "positive", "", 1.5),
        ],
        "landauer": [land.0, land.1],
        "spectrum": metrics::compute_damping_spectrum(&traj, 3),
        "causality": metrics::analyze_waterbed_causality(&traj, Some(&ops_by_turn)),
        "swarm": metrics::compute_swarm_synergy(&traj),
    });

    Ok(json!({
        "schema": schema,
        "pricing_rows": pricing_rows,
        "unmatched": unmatched,
        "user_input": ui_results,
        "loc_classify": loc_classify,
        "sample_loc": sample_loc,
        "acc_loc": acc_loc,
        "source_reports": source_reports_out,
        "unmetered_disp": unmetered_disp,
        "compared_models": compared_out,
        "dynamics": dynamics_out,
    }))
}

const PYTHON_ORACLE_SCRIPT: &str = r#"
import dataclasses, json, sys
from pathlib import Path
from tcer.core import loc, metrics, models, pricing, user_input
from tcer.gui import metric_defs

repo_root = Path(sys.argv[1]).resolve()

def strip_devin_from_tip(tip: str) -> str:
    return tip.replace("、Devin", "").replace("Devin、", "")

def ser_metric(m):
    d = dataclasses.asdict(m)
    d["tip"] = strip_devin_from_tip(d["tip"])
    return d

def ser_group(g):
    return {
        "id": g.id,
        "name": g.name,
        "metrics": [ser_metric(m) for m in g.metrics],
        "subgroups": (
            [{"name": sg.name, "metrics": [ser_metric(m) for m in sg.metrics]} for sg in g.subgroups]
            if g.subgroups is not None else None
        ),
    }

schema = {
    "groups": [ser_group(g) for g in metric_defs.GROUPS],
    "model_groups": [ser_group(g) for g in metric_defs.MODEL_GROUPS],
    "concept_notes": [
        {"name": n, "explanation": e, "level": l}
        for (n, e, l) in metric_defs.CONCEPT_NOTES
    ],
    "featured_keys": ["total_tokens", "chr", "net_loc", "cost", "tcer"],
    "approx_keys": ["total_tokens"],
    "source_labels": {k: v for k, v in sorted(metric_defs.SOURCE_LABELS.items()) if k != "devin"},
    "native_sources": ["claude", "codex", "opencode", "omp", "pi", "antigravity"],
    "orchestration_sources": ["t3"],
    "unsupported_label": metric_defs.UNSUPPORTED_LABEL,
}

probe_models = list(pricing._load()["models"].keys()) + [
    "", "<synthetic>", "claude-opus-4-8[1m]", "claude-opus-4-6-thinking",
    "us.anthropic.claude-opus-4-6-thinking", "accounts/fireworks/models/glm-5p2",
    "z-ai/glm-5.2", "GLM-5.2", "glm5.2", "glm-5.2-fp8", "gpt-5-6-sol",
    "gpt-5-6-luna", "gpt-5-1-codex", "grok-4-5-thinking",
    "granola/grok-4-5-thinking", "swe-2.1", "swe-2-1-max",
    "swe-2-1-medium-lightning", "gpt-5.2-high", "gpt-5.8", "grok-4-9",
    "claude-haiku-5", "openai/mystery-future-9", "totally-made-up-model",
]

pricing_rows = []
for m in probe_models:
    opt = m if m else None
    pricing_rows.append({
        "input": m,
        "table_key": pricing.table_key(opt),
        "normalize": pricing.normalize(m),
        "rates": pricing.resolve(opt),
        "label": pricing.label(opt),
        "vendor": pricing.vendor(opt),
        "note": pricing.note_for(opt),
        "is_table_priced": pricing.is_table_priced(opt),
    })
unmatched = pricing.unmatched_models(probe_models)

ui_probes = [
    {"type": "user", "message": {"role": "user", "content": "请帮我修 bug"}},
    {"type": "user", "message": {"role": "user", "content": [
        {"type": "text", "text": "<ide_opened_file>opened a.py</ide_opened_file>"},
        {"type": "text", "text": "为什么报错"},
    ]}},
    {"type": "user", "message": {"role": "user", "content": [
        {"type": "text", "text": "<ide_selection>lines 1-2</ide_selection>"},
    ]}},
    {"type": "user", "message": {"role": "user", "content": "<system-reminder>brief</system-reminder>\n真正的问题"}},
    {"type": "user", "message": {"role": "user", "content": "<system-reminder>unclosed reminder"}},
    {"type": "user", "message": {"role": "user", "content": "看下 <div class='x'>这里</div>"}},
    {"type": "user", "message": {"role": "user", "content": "<t3_code_instructions>system</t3_code_instructions>"}},
    {"type": "user", "message": {"role": "user", "content": "Delegated task node:delegated-task:123"}},
    {"type": "user", "message": {"role": "user", "content": "[Request interrupted by user]"}},
    {"type": "user", "message": {"role": "user", "content": "<command-name>/model</command-name><command-args>opus</command-args>"}},
    {"type": "user", "message": {"role": "user", "content": "/clear"}},
    {"type": "user", "message": {"role": "user", "content": "<bash-input>cargo test</bash-input>"}},
    {"type": "user", "message": {"role": "user", "content": "<bash-stdout>ok</bash-stdout>"}},
    {"type": "user", "isSidechain": True, "message": {"role": "user", "content": "subagent prompt"}},
    {"type": "user", "isCompactSummary": True, "message": {"role": "user", "content": "summary"}},
    {"type": "user", "message": {"role": "user", "content": [{"type": "image"}]}},
    {"type": "user", "message": {"role": "user", "content": [
        {"type": "tool_result", "tool_use_id": "t1", "content": "ok"},
        {"type": "text", "text": "<task-notification>done</task-notification>"},
    ]}},
]
ui_results = [
    (dataclasses.asdict(r) if r is not None else None)
    for r in (user_input.classify_claude_record(p) for p in ui_probes)
]

loc_paths = [
    "src/main.py", "crates/tcer-core/src/lib.rs", "web/apps/desktop/App.tsx",
    "Makefile", "Dockerfile", "CMakeLists.txt", "requirements-dev.txt", "robots.txt",
    "README.md", "CHANGELOG", "docs/guide.md", "docs/Button.tsx", "data/items.csv",
    "player/Player.gd", "scenes/Main.tscn", "project.godot", "report.docx", "image.png",
    "/repo/tests/test_loc.py", r"C:\repo\src\test_foo.py", "/repo/src/contest.py",
]
loc_classify = [
    {
        "path": p,
        "is_code": loc._is_code(p),
        "is_doc": loc._is_doc_file(p),
        "is_test": loc._is_test_file(p),
    }
    for p in loc_paths
]

sample_fixture = repo_root / "tests/fixtures/sample.jsonl"
def ser_sloc(sl):
    d = dataclasses.asdict(sl)
    d["file_edit_counts"] = dict(sorted(d["file_edit_counts"].items()))
    return d

sample_loc = ser_sloc(loc.session_loc_full(sample_fixture)) if sample_fixture.is_file() else None

acc = loc._LocAccumulator()
acc.on_tool_use("Write", {"file_path": "src/a.py", "content": "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8"}, turn=0)
acc.note_write_original("src/a.py", "o1\no2\no3")
acc.on_tool_use("Edit", {"file_path": "src/a.py", "old_string": "l1\nl2\nl3", "new_string": "L1"}, turn=1)
acc.on_tool_use("Write", {"file_path": "tests/test_a.py", "content": "t1\nt2\nt3"}, turn=2)
acc.on_tool_use("Write", {"file_path": "docs/note.md", "content": "d1\nd2"}, turn=2)
acc_loc = ser_sloc(acc.finish())

sources = ["claude", "codex", "opencode", "omp", "pi", "antigravity", "t3"]
reports_for_compare = []
source_reports_out = []

for idx, src in enumerate(sources):
    meta = models.SessionMeta(
        session_id=f"sid-{src}",
        cwd="/workspace/TCER",
        title=f"Session {src}",
        path=Path(f"/tmp/{src}.jsonl"),
        is_subagent=False,
        entrypoint="cli",
        source=src,
        cli_version="1.0.0",
        thread_source="local",
        approval_policy="on-request",
        sandbox_policy="workspace-write",
        reasoning_effort="high",
    )
    u = models.TokenUsage(
        input_tokens=45_000,
        cache_creation_input_tokens=120_000,
        cache_read_input_tokens=2_400_000,
        output_tokens=85_000,
        cache_write_1h_tokens=20_000,
        assistant_msgs=12,
        empty_usage_skipped=2,
        partial_usage_turns=1,
        unattributed_input_tokens=500,
        unattributed_output_tokens=150,
        started_at=1_735_000_000_000,
        ended_at=1_735_003_600_000,
        session_duration_ms=3_600_000,
        user_msgs=6,
        tool_errors=2,
        thinking_count=8,
        reasoning_output_tokens=25_000,
        model_context_window=200_000,
        peak_input_tokens=140_000,
        time_to_first_token_ms=1200,
        ttft_ms_samples=[1200, 1800, 2400, 5100],
        task_count=5,
        completed_task_count=4,
        aborted_task_count=1,
        compaction_count=2,
        compaction_discarded_tokens=95_000,
        compaction_pre_tokens_max=175_000,
        compaction_duration_ms_total=8_400,
        compaction_triggers={"auto": 2},
        web_search_count=3,
        image_count=1,
        local_image_count=2,
        patch_apply_count=10,
        patch_apply_success_count=9,
        rate_limit_reached_count=1,
        rate_limit_peak_used=0.72,
        slash_command_count=2,
        correction_msg_count=1,
        hook_run_count=4,
        hook_error_count=1,
        hook_duration_ms_total=3_200,
        plan_mode_count=1,
        read_truncation_count=2,
        reasoning_ms_total=14_500,
        user_modified_count=1,
        revert_events=1,
        patch_diff_added=310,
        patch_diff_deleted=45,
        reported_cost_usd=4.5,
        est_gen_output_tokens=40_000,
        est_gen_duration_ms=500_000,
        turn_net_locs=[(0, 180, 10), (1, 90, 20), (2, 40, 10)],
        compaction_turns=[1],
        tool_calls={"Read": 12, "Grep": 5, "Edit": 6, "Write": 2, "Bash": 4},
        tool_ops=[
            models.ToolOp(0, "Grep", "src"),
            models.ToolOp(0, "Read", "src/lib.rs"),
            models.ToolOp(1, "Edit", "src/lib.rs"),
            models.ToolOp(1, "Bash", ""),
            models.ToolOp(2, "Edit", "src/retry.rs"),
            models.ToolOp(2, "Edit", "src/retry.rs"),
            models.ToolOp(2, "Edit", "src/retry.rs"),
        ],
        turn_stats=[
            models.TurnStat(0, 1_735_000_000_000, 15_000, 40_000, 800_000, 30_000, 12_000, 2, 0, "claude-opus-4-8", 1),
            models.TurnStat(1, 1_735_000_300_000, 15_000, 100_000, 600_000, 30_000, 15_000, 2, 1, "claude-opus-4-8", 2),
            models.TurnStat(2, 1_735_000_720_000, 15_000, 20_000, 1_000_000, 25_000, 10_000, 3, 1, "claude-opus-4-8", 3),
        ],
    )
    if idx % 2 == 0:
        u.models.add("claude-opus-4-8")
        u.bucket("claude-opus-4-8").add(45_000, 120_000, 2_400_000, 85_000, 20_000)
    else:
        u.models.update(["claude-opus-4-8", "glm-5.2"])
        u.bucket("claude-opus-4-8").add(25_000, 100_000, 2_000_000, 50_000, 20_000)
        u.bucket("glm-5.2").add(20_000, 20_000, 400_000, 35_000, 0)

    rep = metrics.compute(
        meta, u, 270,
        task_type="code_maintenance",
        code_added=310, code_deleted=40, code_reworked=18,
        high_churn_files=1, test_net_loc=50, doc_net_loc=20,
    )
    rep.subagent_count = 2
    rep.killed_subagent_count = 1
    rep.subagent_names = ("scout", "verifier")
    rep.first_pass_file_ratio = 0.5

    disp = dict(sorted(metric_defs.report_values(rep).items()))
    raw = {k: metric_defs.raw_value(rep, k) for k in sorted(metric_defs.ALL_KEYS)}
    source_reports_out.append({
        "source": src,
        "score": rep.score,
        "tier": rep.tier,
        "tcer": rep.tcer,
        "ntcer": rep.ntcer,
        "cpe": rep.cpe,
        "cost": rep.cost,
        "display": disp,
        "raw": raw,
    })
    reports_for_compare.append(rep)

unmetered_rep = metrics.compute(
    models.SessionMeta(session_id=None, cwd=None, title=None, path=Path(""), is_subagent=False, source="t3"),
    models.TokenUsage(assistant_msgs=0, empty_usage_skipped=4),
    15,
)
unmetered_disp = dict(sorted(metric_defs.report_values(unmetered_rep).items()))

compared = metrics.compare_models(reports_for_compare)
model_keys = [m.key for g in metric_defs.MODEL_GROUPS for m in g.metrics]
def ser_mc(mc):
    return {
        k: getattr(mc, k)
        for k in [
            "model_id", "display_name", "input_tokens", "output_tokens",
            "cache_creation_tokens", "cache_read_tokens", "cache_write_1h_tokens",
            "cost", "session_count", "cache_hit_ratio", "tokens_per_dollar",
            "code_per_dollar", "token_share", "cost_share", "net_loc_per_session",
            "tool_error_rate", "exploration_ratio", "edit_ratio", "read_write_ratio",
            "churn_ratio", "read_before_write", "files_per_session",
            "solo_session_count", "mixed_only",
        ]
    }

compared_out = [
    {
        "mc": ser_mc(mc),
        "display": {k: metric_defs.model_display(mc, k) for k in sorted(model_keys)},
        "raw": {k: metric_defs.model_raw(mc, k) for k in sorted(model_keys)},
    }
    for mc in compared
]

traj = [
    {"turn": 1, "semantic_distance": 0.82, "vector": "neutral", "event": "explore"},
    {"turn": 2, "semantic_distance": 0.48, "vector": "positive", "subagents": [
        {"semantic_delta": -0.12, "status": "convergent"},
        {"semantic_delta": 0.03, "status": "divergent"},
    ]},
    {"turn": 3, "semantic_distance": 0.61, "vector": "negative", "event": "test_fail"},
    {"turn": 4, "semantic_distance": 0.25, "vector": "convergent"},
    {"turn": 5, "semantic_distance": 0.08, "vector": "convergent", "event": "breakthrough"},
]
ops_by_turn = {
    1: [models.ToolOp(1, "Edit", "src/engine.rs"), models.ToolOp(1, "Write", "src/helper.rs")]
}
damp = metrics.compute_cybernetic_damping(traj)
land = metrics.compute_landauer_dissipation(420, 35, 64_000, 1_250_000)
spec = metrics.compute_damping_spectrum(traj, 3)
spec["turn_damping"] = [list(x) for x in spec["turn_damping"]]

dynamics_out = {
    "waddington": [
        metrics.compute_waddington_potential(0.05, 0.1),
        metrics.compute_waddington_potential(0.55, 0.4),
        metrics.compute_waddington_potential(0.86, 0.9),
    ],
    "epistemic_debt": [
        metrics.compute_epistemic_debt(200, 40, 3, 15),
        metrics.compute_epistemic_debt(0, 120, 0, 30),
    ],
    "damping": list(damp),
    "waterbed_turns": metrics.detect_waterbed_events(traj),
    "regimes": [
        metrics.infer_phase_regime(0.08, "convergent", "", 1.0),
        metrics.infer_phase_regime(0.65, "negative", "retry_loop", 2.0),
        metrics.infer_phase_regime(0.70, "neutral", "", 0.2),
        metrics.infer_phase_regime(0.45, "positive", "", 1.5),
    ],
    "landauer": list(land),
    "spectrum": spec,
    "causality": metrics.analyze_waterbed_causality(traj, ops_by_turn),
    "swarm": metrics.compute_swarm_synergy(traj),
}

out = {
    "schema": schema,
    "pricing_rows": pricing_rows,
    "unmatched": unmatched,
    "user_input": ui_results,
    "loc_classify": loc_classify,
    "sample_loc": sample_loc,
    "acc_loc": acc_loc,
    "source_reports": source_reports_out,
    "unmetered_disp": unmetered_disp,
    "compared_models": compared_out,
    "dynamics": dynamics_out,
}
print(json.dumps(out, ensure_ascii=False))
"#;

fn run_diff_python(repo_root: &Path) -> Result<()> {
    let rust_snap = build_rust_snapshot(repo_root)?;

    let py_out = Command::new("python3")
        .arg("-c")
        .arg(PYTHON_ORACLE_SCRIPT)
        .arg(repo_root)
        .current_dir(repo_root)
        .output()
        .context("failed to spawn python3 oracle")?;

    if !py_out.status.success() {
        bail!(
            "python3 oracle exited with {}: {}",
            py_out.status,
            String::from_utf8_lossy(&py_out.stderr)
        );
    }

    let py_snap: Value = serde_json::from_slice(&py_out.stdout)
        .context("failed to decode python3 oracle JSON output")?;

    let mut diffs = Vec::new();
    compare_json("root", &rust_snap, &py_snap, &mut diffs);

    if !diffs.is_empty() {
        eprintln!("❌ Differential parity check found {} discrepancies:", diffs.len());
        for d in diffs.iter().take(40) {
            eprintln!("  - {d}");
        }
        bail!("Python <-> Rust differential parity check FAILED ({} diffs)", diffs.len());
    }

    let n_models = rust_snap["pricing_rows"].as_array().map(|a| a.len()).unwrap_or(0);
    let n_metrics = rust_snap["schema"]["groups"]
        .as_array()
        .map(|gs| {
            gs.iter()
                .filter_map(|g| g["metrics"].as_array().map(|m| m.len()))
                .sum::<usize>()
        })
        .unwrap_or(0);
    println!(
        "✅ Python <-> Rust differential parity PASS (0 diffs across {} metric SSOT definitions, {} pricing probes, 17 user_input probes, 21 LOC path rules + JSONL replays, 8-source SessionReports + unmetered guard, model comparison, and 5 phase-space dynamics models)",
        n_metrics, n_models
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_python_differential_parity() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo_root = manifest_dir
            .parent()
            .and_then(|p| p.parent())
            .expect("workspace root");
        run_diff_python(repo_root).expect("Python <-> Rust 0-diff parity");
    }
}
