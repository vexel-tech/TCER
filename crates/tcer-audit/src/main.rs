use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tcer_core::analyze::{self, AnalyzeOptions};
use tcer_core::audit::{self, AuditManyOptions};
use tcer_core::cache;
use tcer_core::coverage;
use tcer_core::cross_source;
use tcer_core::loc::{self, LocAccumulator};
use tcer_core::metric_defs;
use tcer_core::metrics::{self, ComputeOptions};
use tcer_core::models::{
    ALL_SOURCES, NativeExecutionRef, SessionMeta, SourcePlane, TokenUsage, ToolOp, TurnStat,
};
use tcer_core::paths;
use tcer_core::pricing;
use tcer_core::readers::{antigravity, claude, codex, omp, opencode, pi, t3};
use tcer_core::user_input;

#[derive(Parser, Debug)]
#[command(
    name = "tcer-audit",
    about = "TCER closed-loop audit, 7-source coverage census, and Python differential oracle"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,

    /// Data source (`all`, `native`, `orchestration`, `claude`, `codex`, `opencode`, `omp`, `pi`, `antigravity`, `t3`)
    #[arg(long, default_value = "all")]
    source: String,

    /// Project key or substring (e.g. `TCER`, `c--GitHub-TCER`)
    #[arg(long)]
    project: Option<String>,

    /// Per project, audit only the top-N sessions by tokens (`0` = all)
    #[arg(long, default_value_t = 3)]
    top: usize,

    /// When no `--project`, audit at most N projects
    #[arg(long, default_value_t = 3)]
    limit_projects: usize,

    /// Audit every discovered project (ignores `--limit-projects`)
    #[arg(long)]
    all_projects: bool,

    /// Skip projects with zero sessions
    #[arg(long)]
    skip_empty: bool,

    /// Task type passed to analyze
    #[arg(long, default_value = "auto")]
    task_type: String,

    /// Skip LOC checks
    #[arg(long)]
    no_loc: bool,

    /// List discovered projects and exit
    #[arg(long)]
    list: bool,

    /// Write full JSON report (+summary) to PATH (`-` for stdout)
    #[arg(long)]
    json: Option<String>,

    /// Write compact CI summary JSON only (`-` for stdout)
    #[arg(long)]
    summary_json: Option<String>,

    /// Show passing checks too
    #[arg(short, long)]
    verbose: bool,

    /// One-line CI-friendly output
    #[arg(short, long)]
    quiet: bool,

    /// Fail if any model falls back to default list price
    #[arg(long)]
    strict_pricing: bool,

    /// CI preset: `--all-projects --skip-empty --top 1 --no-loc -q`
    #[arg(long)]
    ci: bool,

    /// Raw-data coverage & conservation census (7 sources: `claude`, `codex`, `opencode`, `omp`, `pi`, `antigravity`, `t3`, or `all`)
    #[arg(long)]
    coverage: bool,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Verify 0-diff parity against the frozen Python-verified golden telemetry snapshot (zero Python dependency)
    VerifyGolden {
        #[arg(long, default_value = ".")]
        repo_root: PathBuf,
    },
    /// Run field-by-field differential verification against a historic Python `tcer/` checkout
    DiffPython {
        /// Repository root containing the Python `tcer/` oracle package
        #[arg(long, default_value = ".")]
        repo_root: PathBuf,
    },
}

fn write_json_target(target: &str, payload: &Value, quiet: bool) -> Result<()> {
    let blob = serde_json::to_string_pretty(payload)?;
    if target == "-" {
        println!("{blob}");
    } else {
        fs::write(target, blob)?;
        if !quiet {
            eprintln!("JSON written to {target}");
        }
    }
    Ok(())
}

fn run_coverage_cli(cli: &Cli) -> Result<i32> {
    let sources: Vec<&str> = match cli.source.as_str() {
        "all" => ALL_SOURCES.to_vec(),
        "native" => tcer_core::models::NATIVE_SOURCES.to_vec(),
        "orchestration" => tcer_core::models::ORCHESTRATION_SOURCES.to_vec(),
        s if ALL_SOURCES.contains(&s) => vec![s],
        other => {
            eprintln!(
                "--coverage 支持 {} / all（收到 --source {other}）",
                ALL_SOURCES.join(" / ")
            );
            return Ok(2);
        }
    };

    let mut reports = Vec::with_capacity(sources.len());
    for src in sources {
        let Some(rep) = coverage::run_source_coverage(src) else {
            continue;
        };
        if cli.quiet {
            let max_v = if rep.max_version.is_empty() {
                "-"
            } else {
                &rep.max_version
            };
            println!(
                "coverage [{src}] {} · 文件 {} · 行 {} · 文本修复 {} · 解析失败 {} · 未知/异常 {} · 失败检查 {} · 最高版本 {max_v}",
                rep.verdict(),
                rep.files,
                rep.lines,
                rep.recovered_json,
                rep.bad_json,
                rep.issues().len(),
                rep.failed_checks().len(),
            );
        } else {
            println!("{}", coverage::format_report(&rep, cli.verbose));
        }
        reports.push(rep);
    }

    if let Some(jpath) = &cli.json {
        let data: Vec<Value> = reports.iter().map(coverage::CoverageReport::to_json).collect();
        let payload = if data.len() == 1 {
            data.into_iter().next().unwrap()
        } else {
            Value::Array(data)
        };
        write_json_target(jpath, &payload, cli.quiet)?;
    }

    let all_ok = reports.iter().all(coverage::CoverageReport::ok);
    Ok(if all_ok { 0 } else { 1 })
}

fn run_audit_cli(mut cli: Cli) -> Result<i32> {
    if cli.coverage {
        return run_coverage_cli(&cli);
    }
    if cli.ci {
        cli.all_projects = true;
        cli.skip_empty = true;
        if cli.top == 3 {
            cli.top = 1;
        }
        cli.no_loc = true;
        cli.quiet = true;
    }
    if cli.list {
        let refs = paths::list_project_refs(&cli.source);
        let multi_root = paths::claude_config_dirs().len() > 1;
        for r in &refs {
            let empty = if paths::project_has_sessions(r) {
                ""
            } else {
                " [empty]"
            };
            let mut n_str = String::new();
            let mut key_disp = r.key.clone();
            if r.source == "claude" {
                let root = paths::ref_root(r);
                let roots = root.clone().map(|rt| vec![rt]);
                let cnt = claude::discover_jsonl(Some(&r.key), roots.as_deref()).len();
                n_str = format!(" sessions≈{cnt}");
                if multi_root {
                    if let Some(rt) = root.and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())) {
                        key_disp = format!("{}@{rt}", r.key);
                    }
                }
            } else if !r.session_paths.is_empty() {
                n_str = format!(" sessions={}", r.session_paths.len());
            }
            println!(
                "{:<12} {:<40} {}{}{}",
                r.source, key_disp, r.display_name, n_str, empty
            );
        }
        return Ok(0);
    }

    cache::clear();
    cache::set_disk_enabled(false);

    let top = if cli.top == 0 { None } else { Some(cli.top) };
    let limit_projects = if cli.project.is_some() || cli.all_projects {
        None
    } else {
        Some(cli.limit_projects)
    };
    let mut results = audit::audit_many(&AuditManyOptions {
        source: &cli.source,
        project: cli.project.as_deref(),
        top,
        task_type: &cli.task_type,
        no_loc: cli.no_loc,
        limit_projects,
        skip_empty: cli.skip_empty,
    });

    if cli.strict_pricing {
        for pa in &mut results {
            pa.apply_strict_pricing();
        }
    }

    let summary = audit::summarize(&results);
    println!("{}", audit::format_report(&results, cli.verbose, cli.quiet));

    if let Some(sp) = &cli.summary_json {
        write_json_target(sp, &summary, cli.quiet)?;
    }
    if let Some(jp) = &cli.json {
        let payload = json!({
            "ok": summary["ok"],
            "summary": summary,
            "projects": results.iter().map(audit::ProjectAudit::to_json).collect::<Vec<_>>(),
        });
        write_json_target(jp, &payload, cli.quiet)?;
    }

    let ok = summary["ok"].as_bool().unwrap_or(false);
    Ok(if ok { 0 } else { 1 })
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Some(Commands::VerifyGolden { repo_root }) => return verify_golden_snapshot(&repo_root),
        Some(Commands::DiffPython { repo_root }) => return run_diff_python(&repo_root),
        None => {}
    }
    let code = run_audit_cli(cli)?;
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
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

fn build_rust_snapshot(repo_root: &Path, golden: bool) -> Result<Value> {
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

    let bundled_sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/sample.jsonl");
    let sample_fixture = if bundled_sample.is_file() {
        bundled_sample
    } else {
        let cand = repo_root.join("crates/tcer-audit/fixtures/sample.jsonl");
        if cand.is_file() {
            cand
        } else {
            repo_root.join("tests/fixtures/sample.jsonl")
        }
    };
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
            u.models.insert("claude-opus-4-8".into());
            u.bucket("claude-opus-4-8")
                .add(45_000, 120_000, 2_400_000, 85_000, 20_000);
        } else {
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

        // The frozen fixture was recorded in UTC. A live Python oracle uses local time.
        let disp_map = if golden {
            metric_defs::report_values_in(&report, &chrono::Utc)
        } else {
            metric_defs::report_values(&report)
        };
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

const PYTHON_READERS_ORACLE_SCRIPT: &str = r####"
import dataclasses, json, os, sqlite3, sys
from pathlib import Path

sandbox = Path(sys.argv[1]).resolve()
os.environ["HOME"] = str(sandbox)
os.environ["USERPROFILE"] = str(sandbox)
for k in ("CLAUDE_CONFIG_DIR", "CODEX_HOME", "OPENCODE_DATA_DIR", "OPENCODE_DATA_HOME",
          "XDG_DATA_HOME", "PI_CONFIG_DIR", "OMP_HOME", "PI_CODING_AGENT_DIR",
          "ANTIGRAVITY_DIR", "ANTIGRAVITY_CLI_DIR", "GEMINI_CLI_DIR", "T3_STATE_DB"):
    os.environ.pop(k, None)

from tcer.core import (
    analyze,
    antigravity_reader,
    codex_reader,
    cross_source,
    file_cache,
    loc,
    models,
    omp_reader,
    opencode_reader,
    paths,
    pi_reader,
    reader,
    t3_reader,
    user_input,
)

file_cache.set_disk_enabled(False)
file_cache.clear()
paths.reset_claude_roots_cache()
antigravity_reader.reset_summaries_cache()
cross_source.clear_cache()

ws_dir = sandbox / "work" / "TCER"
ws_dir.mkdir(parents=True, exist_ok=True)
ws_str = str(ws_dir)

# 1. Claude fixture (.claude + .zclaude custom root + .workbuddy decoy)
c_proj = sandbox / ".claude" / "projects" / "-work-TCER"
c_proj.mkdir(parents=True, exist_ok=True)
z_proj = sandbox / ".zclaude" / "projects" / "-work-Other"
z_proj.mkdir(parents=True, exist_ok=True)
wb_proj = sandbox / ".workbuddy" / "projects" / "-work-Decoy"
wb_proj.mkdir(parents=True, exist_ok=True)
(wb_proj / "decoy.jsonl").write_text('{"type":"user","message":{"role":"user","content":"ignore"}}\n', encoding="utf-8")
(z_proj / "z1.jsonl").write_text(
    json.dumps({"type":"user","sessionId":"z1","cwd":str(sandbox / "work" / "Other"),"timestamp":"2026-12-20T10:00:00Z","message":{"role":"user","content":"zclaude prompt"}}) + "\n"
    + json.dumps({"type":"assistant","sessionId":"z1","timestamp":"2026-12-20T10:00:05Z","message":{"id":"mz1","role":"assistant","model":"claude-sonnet-4-6","stop_reason":"end_turn","usage":{"input_tokens":100,"output_tokens":50},"content":[{"type":"text","text":"done"}]}}) + "\n",
    encoding="utf-8"
)

c_main = c_proj / "c-sess-1.jsonl"
c_sub_dir = c_proj / "c-sess-1" / "subagents"
c_sub_dir.mkdir(parents=True, exist_ok=True)
(c_sub_dir / "journal.jsonl").write_text('{"type":"started"}\n', encoding="utf-8")

c_lines = [
    {"type": "ai-title", "aiTitle": "Stale Head Title"},
    {"type": "api-request-blob", "message": {"role": "user", "content": "archived duplicate question"}},
    {"type": "user", "uuid": "u1", "sessionId": "c-sess-1", "cwd": ws_str, "entrypoint": "cli", "version": "2.1.353", "gitBranch": "main", "effort": "high", "permissionMode": "default", "timestamp": "2026-12-20T12:00:00Z", "message": {"role": "user", "content": "<system-reminder>sys</system-reminder>\n请重构核心模块"}},
    {"type": "user", "uuid": "u1-meta", "parentUuid": "u1", "isMeta": True, "timestamp": "2026-12-20T12:00:01Z", "message": {"role": "user", "content": "meta link"}},
    # Zero-usage stub releasing mid1 lock, then real response + streaming growth
    {"type": "assistant", "uuid": "a1-stub", "parentUuid": "u1-meta", "timestamp": "2026-12-20T12:00:02Z", "message": {"id": "mid1", "role": "assistant", "model": "claude-opus-4-8", "usage": {"input_tokens": 0, "output_tokens": 0}, "content": [{"type": "thinking", "thinking": "hmm"}]}},
    {"type": "assistant", "uuid": "a1-first", "parentUuid": "u1-meta", "apiBlockIndex": 0, "timestamp": "2026-12-20T12:00:03Z", "message": {"id": "mid1", "role": "assistant", "model": "claude-opus-4-8", "usage": {"input_tokens": 500, "cache_creation_input_tokens": 200, "cache_creation": {"ephemeral_1h_input_tokens": 100}, "cache_read_input_tokens": 1000, "output_tokens": 40, "output_tokens_details": {"thinking_tokens": 15}, "server_tool_use": {"web_search_requests": 1}}, "content": [{"type": "text", "text": "开始处理"}]}},
    {"type": "assistant", "uuid": "a1-cont", "parentUuid": "a1-first", "apiBlockIndex": 1, "timestamp": "2026-12-20T12:00:06Z", "message": {"id": "mid1", "role": "assistant", "model": "claude-opus-4-8", "stop_reason": "tool_use", "usage": {"input_tokens": 500, "cache_creation_input_tokens": 200, "cache_creation": {"ephemeral_1h_input_tokens": 100}, "cache_read_input_tokens": 1000, "output_tokens": 260, "output_tokens_details": {"thinking_tokens": 50}}, "content": [
        {"type": "tool_use", "id": "tu_w1", "name": "Write", "input": {"file_path": "src/core.rs", "content": "fn a() {}\nfn b() {}\nfn c() {}\nfn d() {}\n"}},
        {"type": "tool_use", "id": "tu_e_fail", "name": "Edit", "input": {"file_path": "src/core.rs", "old_string": "missing", "new_string": "x\ny\nz\n"}},
        {"type": "tool_use", "id": "tu_skill", "name": "Skill", "input": {"skill": "rust-refactor"}},
        {"type": "mcp_tool_use", "id": "mcp_1", "server_name": "github", "name": "get_pr", "input": {}},
    ]}},
    # Synthetic zero-usage stub
    {"type": "assistant", "timestamp": "2026-12-20T12:00:07Z", "message": {"id": "syn1", "role": "assistant", "model": "<synthetic>", "usage": {"input_tokens": 0, "output_tokens": 0}, "content": []}},
    # Tool result with F1 originalFile (2 lines pre-existing) + failed edit + attributionMcpServer
    {"type": "user", "attributionMcpServer": "github", "attributionMcpTool": "get_pr", "toolUseResult": {"filePath": "src/core.rs", "originalFile": "old1\nold2\n", "userModified": True, "structuredPatch": [{"lines": ["+fn a() {}", "-old1"]}]}, "timestamp": "2026-12-20T12:00:08Z", "message": {"role": "user", "content": [
        {"type": "tool_result", "tool_use_id": "tu_w1", "content": "written"},
        {"type": "tool_result", "tool_use_id": "tu_e_fail", "is_error": True, "content": "Error: string not found"},
    ]}},
    {"type": "system", "subtype": "turn_duration", "durationMs": 6200},
    {"type": "system", "subtype": "stop_hook_summary", "hookCount": 2, "hookErrors": ["e1"], "hookInfos": [{"durationMs": 120}]},
    {"type": "system", "subtype": "compact_boundary", "compactMetadata": {"preTokens": 120000, "postTokens": 30000, "cumulativeDroppedTokens": 90000, "durationMs": 1500, "trigger": "auto"}},
    {"type": "user", "uuid": "u2", "timestamp": "2026-12-20T12:01:00Z", "message": {"role": "user", "content": "不对，撤销最后一行"}},
    {"type": "assistant", "uuid": "a2", "parentUuid": "u2", "timestamp": "2026-12-20T12:01:04Z", "message": {"id": "mid2", "role": "assistant", "model": "claude-opus-4-8", "stop_reason": "end_turn", "usage": {"input_tokens": 300, "cache_read_input_tokens": 800, "output_tokens": 90}, "content": [
        {"type": "tool_use", "id": "tu_e_ok", "name": "Edit", "input": {"file_path": "src/core.rs", "old_string": "fn c() {}\nfn d() {}", "new_string": "fn c_fixed() {}"}},
    ]}},
    {"type": "user", "timestamp": "2026-12-20T12:01:05Z", "message": {"role": "user", "content": [
        {"type": "tool_result", "tool_use_id": "tu_e_ok", "content": "ok"},
    ]}},
    {"type": "cost-state", "totalCostUSD": 1.23, "hasUnknownModelCost": False},
    {"type": "ai-title", "aiTitle": "Final Tail Title"},
]
c_main.write_text("\n".join(json.dumps(x, ensure_ascii=False) for x in c_lines) + "\n", encoding="utf-8")

c_sub = c_sub_dir / "agent-1.jsonl"
c_sub_lines = [
    {"type": "user", "timestamp": "2026-12-20T12:00:10Z", "message": {"role": "user", "content": "Subagent task dispatch prompt"}},
    {"type": "assistant", "timestamp": "2026-12-20T12:00:15Z", "message": {"id": "sub_m1", "role": "assistant", "model": "claude-haiku-4-5", "stop_reason": "end_turn", "usage": {"input_tokens": 200, "output_tokens": 80}, "content": [
        {"type": "tool_use", "id": "sub_w1", "name": "Write", "input": {"file_path": "tests/test_core.rs", "content": "#[test]\nfn t() {}\n"}},
    ]}},
    {"type": "user", "timestamp": "2026-12-20T12:00:16Z", "message": {"role": "user", "content": [
        {"type": "tool_result", "tool_use_id": "sub_w1", "content": "ok"},
    ]}},
]
c_sub.write_text("\n".join(json.dumps(x) for x in c_sub_lines) + "\n", encoding="utf-8")

# 2. Codex fixture (resume dedup + subagent thread + exec JS harness + apply_patch + RequestTimer)
cx_day = sandbox / ".codex" / "sessions" / "2026" / "12" / "20"
cx_day.mkdir(parents=True, exist_ok=True)
(sandbox / ".codex" / "session_index.jsonl").write_text(
    json.dumps({"id": "cx-main-uuid", "thread_name": "Codex Indexed Title"}) + "\n",
    encoding="utf-8"
)
cx_old = cx_day / "rollout-2026-12-20T10-00-00-cx-main-uuid_old.jsonl"
cx_old.write_text(json.dumps({"type": "session_meta", "payload": {"id": "cx-main-uuid", "cwd": ws_str}}) + "\n", encoding="utf-8")

patch_1 = "*** Begin Patch\n*** Add File: src/codex_mod.rs\n+pub fn one() {}\n+pub fn two() {}\n+pub fn three() {}\n*** End Patch"
patch_2 = "*** Begin Patch\n*** Update File: src/codex_mod.rs\n@@\n-pub fn two() {}\n+pub fn two_v2() {}\n*** End Patch"
cx_new = cx_day / "rollout-2026-12-20T11-00-00-cx-main-uuid_new.jsonl"
cx_events = [
    {"timestamp": "2026-12-20T11:00:00.000Z", "type": "session_meta", "payload": {"id": "cx-main-uuid", "cwd": ws_str, "originator": "codex_cli_rs", "cli_version": "0.174.0", "model_provider": "openai", "git": {"branch": "rust-rewrite"}}},
    {"timestamp": "2026-12-20T11:00:00.100Z", "type": "turn_context", "payload": {"model": "gpt-5.2-codex", "model_context_window": 272000, "approval_policy": "never", "sandbox_policy": {"mode": "workspace-write"}, "effort": "high"}},
    {"timestamp": "2026-12-20T11:00:01.000Z", "type": "event_msg", "payload": {"type": "task_started", "started_at": "2026-12-20T11:00:01.000Z"}},
    {"timestamp": "2026-12-20T11:00:01.050Z", "type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "实现 codex 模块"}]}},
    {"timestamp": "2026-12-20T11:00:01.055Z", "type": "event_msg", "payload": {"type": "user_message", "message": "实现 codex 模块"}},
    {"timestamp": "2026-12-20T11:00:02.000Z", "type": "response_item", "payload": {"type": "reasoning", "summary": [{"text": "先搜索再修改"}]}},
    {"timestamp": "2026-12-20T11:00:02.500Z", "type": "response_item", "payload": {"type": "custom_tool_call", "call_id": "c_exec", "name": "exec", "input": 'const r = await tools.shell_command({command: "rg -n foo src"});'}},
    {"timestamp": "2026-12-20T11:00:02.800Z", "type": "response_item", "payload": {"type": "custom_tool_call_output", "call_id": "c_exec", "output": "Exit code: 1\nno matches"}},
    {"timestamp": "2026-12-20T11:00:03.200Z", "type": "response_item", "payload": {"type": "custom_tool_call", "call_id": "c_p1", "name": "apply_patch", "input": patch_1}},
    {"timestamp": "2026-12-20T11:00:03.400Z", "type": "response_item", "payload": {"type": "custom_tool_call_output", "call_id": "c_p1", "output": "Exit code: 0\nSuccess"}},
    {"timestamp": "2026-12-20T11:00:04.000Z", "type": "response_item", "payload": {"type": "function_call", "call_id": "c_p2", "name": "apply_patch", "arguments": json.dumps({"patch": patch_2})}},
    {"timestamp": "2026-12-20T11:00:04.200Z", "type": "response_item", "payload": {"type": "function_call_output", "call_id": "c_p2", "output": "Process exited with code 0"}},
    {"timestamp": "2026-12-20T11:00:05.500Z", "type": "response_item", "payload": {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "已完成 codex 模块"}]}},
    {"timestamp": "2026-12-20T11:00:05.600Z", "type": "event_msg", "payload": {"type": "token_count", "rate_limits": {"limit_name": "codex-5h", "primary": {"used_percent": 42.5}}, "info": {"total_token_usage": {"input_tokens": 2000, "cached_input_tokens": 1200, "cache_write_input_tokens": 0, "output_tokens": 350, "reasoning_output_tokens": 100}, "last_token_usage": {"input_tokens": 2000, "cached_input_tokens": 1200, "cache_write_input_tokens": 0, "output_tokens": 350, "reasoning_output_tokens": 100}}}},
    {"timestamp": "2026-12-20T11:00:05.800Z", "type": "event_msg", "payload": {"type": "task_complete", "completed_at": "2026-12-20T11:00:05.800Z", "duration_ms": 4800, "time_to_first_token_ms": 650}},
]
cx_new.write_text("\n".join(json.dumps(x, ensure_ascii=False) for x in cx_events) + "\n", encoding="utf-8")
os.utime(cx_old, (1700000000, 1700000000))
os.utime(cx_new, (1700000100, 1700000100))

cx_sub = cx_day / "rollout-2026-12-20T11-01-00-cx-sub-uuid.jsonl"
cx_sub.write_text("\n".join(json.dumps(x) for x in [
    {"timestamp": "2026-12-20T11:01:00Z", "type": "session_meta", "payload": {"id": "cx-sub-uuid", "session_id": "cx-main-uuid", "cwd": ws_str, "source": {"subagent": {"thread_spawn": {"parent_thread_id": "cx-main-uuid"}}}}},
    {"timestamp": "2026-12-20T11:01:00.100Z", "type": "turn_context", "payload": {"model": "gpt-5.2-codex"}},
    {"timestamp": "2026-12-20T11:01:01Z", "type": "event_msg", "payload": {"type": "user_message", "message": "subagent dispatch"}},
    {"timestamp": "2026-12-20T11:01:03Z", "type": "event_msg", "payload": {"type": "token_count", "info": {"total_token_usage": {"input_tokens": 500, "cached_input_tokens": 100, "cache_write_input_tokens": 0, "output_tokens": 90, "reasoning_output_tokens": 20}}}},
]) + "\n", encoding="utf-8")

# 3. omp fixture (main + subagent + advisor synthetic + snapshotsPruned diff)
omp_proj = sandbox / ".omp" / "agent" / "sessions" / "work-tcer"
omp_proj.mkdir(parents=True, exist_ok=True)
(omp_proj / "changes.jsonl").write_text('{"ignore":true}\n', encoding="utf-8")
omp_main = omp_proj / "100_omp-1.jsonl"
omp_main.write_text("\n".join(json.dumps(x, ensure_ascii=False) for x in [
    {"type": "session", "id": "omp-1", "cwd": ws_str, "version": 2, "timestamp": "2026-12-20T13:00:00Z"},
    {"type": "title_change", "title": "OMP Feature Session", "timestamp": "2026-12-20T13:00:01Z"},
    {"type": "model_change", "model": "anthropic/claude-sonnet-4-6", "timestamp": "2026-12-20T13:00:01Z"},
    {"type": "thinking_level_change", "thinkingLevel": "medium"},
    {"type": "mode_change", "mode": "plan"},
    {"type": "message", "timestamp": "2026-12-20T13:00:02Z", "message": {"role": "user", "content": "添加 omp 解析支持"}},
    {"type": "message", "timestamp": "2026-12-20T13:00:06Z", "message": {
        "role": "assistant", "provider": "anthropic", "model": "claude-sonnet-4-6",
        "duration": 2500, "ttft": 420, "contextSnapshot": {"promptTokens": 4500},
        "usage": {"input": 1500, "cacheRead": 2500, "cacheWrite": 500, "output": 300, "reasoningTokens": 80, "cost": {"total": 0.015}},
        "content": [
            {"type": "thinking", "thinking": "plan"},
            {"type": "toolCall", "id": "oc1", "name": "write", "arguments": {"path": "src/omp.rs", "content": "line1\nline2\nline3\n"}},
            {"type": "toolCall", "id": "oc2", "name": "edit", "arguments": {"path": "src/omp.rs"}},
        ]
    }},
    {"type": "message", "timestamp": "2026-12-20T13:00:07Z", "message": {"role": "toolResult", "toolCallId": "oc1", "isError": False, "details": {"resolvedPath": "src/omp.rs"}, "content": "ok"}},
    {"type": "message", "timestamp": "2026-12-20T13:00:08Z", "message": {"role": "toolResult", "toolCallId": "oc2", "isError": False, "details": {"path": "src/omp.rs", "diff": "-2|line2\n+2|line2_new\n+3|line2_extra"}, "content": "edited"}},
]) + "\n", encoding="utf-8")
omp_sub_dir = omp_proj / "100_omp-1"
omp_sub_dir.mkdir(parents=True, exist_ok=True)
(omp_sub_dir / "__advisor.jsonl").write_text("\n".join(json.dumps(x) for x in [
    {"type": "session", "id": "adv-1", "cwd": ws_str},
    {"type": "message", "timestamp": "2026-12-20T13:00:09Z", "message": {"role": "user", "synthetic": True, "attribution": "agent", "content": "advisor internal review"}},
    {"type": "message", "timestamp": "2026-12-20T13:00:10Z", "message": {"role": "assistant", "model": "claude-haiku-4-5", "usage": {"input": 300, "output": 60}, "content": [{"type": "text", "text": "looks good"}]}},
]) + "\n", encoding="utf-8")

# 4. Pi fixture
pi_proj = sandbox / ".pi" / "agent" / "sessions" / "work-tcer"
pi_proj.mkdir(parents=True, exist_ok=True)
pi_main = pi_proj / "200_pi-1.jsonl"
pi_main.write_text("\n".join(json.dumps(x, ensure_ascii=False) for x in [
    {"type": "session", "id": "pi-1", "cwd": ws_str, "timestamp": "2026-12-20T14:00:00Z"},
    {"type": "model_change", "provider": "anthropic", "modelId": "claude-opus-4-8"},
    {"type": "message", "timestamp": "2026-12-20T14:00:01Z", "message": {"role": "user", "content": [{"type": "text", "text": "测试 Pi 1h 缓存"}]}},
    {"type": "message", "timestamp": "2026-12-20T14:00:05Z", "message": {
        "role": "assistant", "durationMs": 3200,
        "usage": {"input": 800, "cacheRead": 1200, "cacheWrite": 400, "cacheWrite1h": 200, "output": 250, "reasoning": 90},
        "content": [
            {"type": "toolCall", "id": "pc1", "name": "edit", "arguments": {"path": "src/pi.rs", "edits": [{"oldText": "old_a", "newText": "new_a\nnew_b"}]}},
        ]
    }},
    {"type": "message", "timestamp": "2026-12-20T14:00:06Z", "message": {"role": "toolResult", "toolCallId": "pc1", "isError": False, "details": {"path": "src/pi.rs"}, "content": "ok"}},
]) + "\n", encoding="utf-8")

# 5. OpenCode SQLite fixture
oc_dir = sandbox / ".local" / "share" / "opencode"
oc_dir.mkdir(parents=True, exist_ok=True)
oc_db = oc_dir / "opencode.db"
with sqlite3.connect(oc_db) as con:
    con.executescript("""
        CREATE TABLE project (id TEXT PRIMARY KEY, worktree TEXT, name TEXT);
        CREATE TABLE session (
            id TEXT PRIMARY KEY, project_id TEXT, parent_id TEXT, directory TEXT, title TEXT,
            version TEXT, model TEXT, permission TEXT, time_created INTEGER, time_updated INTEGER,
            tokens_input INTEGER, tokens_output INTEGER, tokens_cache_read INTEGER,
            tokens_cache_write INTEGER, tokens_reasoning INTEGER,
            summary_additions INTEGER, summary_deletions INTEGER, summary_files INTEGER, summary_diffs TEXT,
            revert TEXT, cost REAL
        );
        CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER, data TEXT);
        CREATE TABLE part (id TEXT PRIMARY KEY, session_id TEXT, message_id TEXT, time_created INTEGER, data TEXT);
    """)
    con.execute("INSERT INTO project VALUES ('global', '/', 'global')")
    con.execute(
        "INSERT INTO session VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        ("oc-main", "global", None, ws_str, "OC Main", "1.19.4",
         json.dumps({"providerID": "anthropic", "modelID": "claude-sonnet-4-6"}),
         json.dumps({"mode": "auto"}), 1735000000000, 1735000060000,
         1000, 400, 2000, 300, 100, 0, 0, 0, None, '{"step":1}', 0.025)
    )
    con.execute(
        "INSERT INTO session VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        ("oc-child", "global", "oc-main", ws_str, "OC Subagent", "1.19.4",
         json.dumps({"providerID": "anthropic", "modelID": "claude-haiku-4-5"}),
         None, 1735000010000, 1735000020000,
         200, 80, 0, 0, 20, 0, 0, 0, None, None, 0.0)
    )
    con.execute("INSERT INTO message VALUES ('m1', 'oc-main', 1735000001000, ?)", (json.dumps({"role": "user"}),))
    con.execute("INSERT INTO part VALUES ('p1', 'oc-main', 'm1', 1735000001000, ?)", (json.dumps({"type": "text", "text": "OpenCode 提问"}),))
    con.execute("INSERT INTO part VALUES ('p1_syn', 'oc-main', 'm1', 1735000001100, ?)", (json.dumps({"type": "text", "synthetic": True, "text": "injected file"}),))
    con.execute("INSERT INTO message VALUES ('m2', 'oc-main', 1735000005000, ?)", (json.dumps({
        "role": "assistant", "providerID": "anthropic", "modelID": "claude-sonnet-4-6",
        "tokens": {"input": 1000, "output": 400, "reasoning": 100, "cache": {"read": 2000, "write": 300}},
        "time": {"created": 1735000002000, "streamed": 1735000005000, "completed": 1735000005500}
    }),))
    con.execute("INSERT INTO part VALUES ('p2', 'oc-main', 'm2', 1735000003000, ?)", (json.dumps({
        "type": "tool", "tool": "apply_patch", "callID": "oc_call_1",
        "state": {
            "status": "completed",
            "input": {"filePath": "src/oc.rs", "patchText": "*** Begin Patch\n*** Add File: src/oc.rs\n+pub fn oc() {}\n*** End Patch"},
            "metadata": {"files": [
                {"filePath": "src/oc.rs", "type": "add", "additions": 6, "deletions": 0}
            ]}
        }
    }),))
    con.execute("INSERT INTO part VALUES ('p3', 'oc-main', 'm2', 1735000005000, ?)", (json.dumps({
        "type": "step-finish", "tokens": {"input": 1000, "output": 400, "reasoning": 100, "cache": {"read": 2000, "write": 300}}
    }),))

# 6. Antigravity SQLite + Protobuf fixture (multi-root + killed Swarm worker + research field-6 subagent + step 23 compaction + step 132 status-5 recovery)
def enc_varint(val: int) -> bytes:
    out = bytearray()
    while val > 0x7F:
        out.append((val & 0x7F) | 0x80)
        val >>= 7
    out.append(val & 0x7F)
    return bytes(out)

def pf(fnum: int, wt: int, val) -> bytes:
    out = bytearray(enc_varint((fnum << 3) | wt))
    if wt == 0:
        out.extend(enc_varint(int(val)))
    elif wt == 2:
        b = val.encode("utf-8") if isinstance(val, str) else val
        out.extend(enc_varint(len(b)))
        out.extend(b)
    return bytes(out)

def ts_meta(sec: int) -> bytes:
    return pf(1, 2, pf(1, 0, sec) + pf(2, 0, 0))

def gen_blob(model: str, u_in: int, t_out: int, c_in: int, reas: int, rid: str, extra: bytes = b"") -> bytes:
    u = pf(2, 0, u_in) + pf(3, 0, t_out) + pf(5, 0, c_in) + pf(7, 2, rid) + pf(9, 0, reas)
    return pf(1, 2, pf(4, 2, u) + pf(19, 2, model)) + extra

agy_root = sandbox / ".gemini" / "antigravity-cli"
(agy_root / "conversations").mkdir(parents=True, exist_ok=True)
# Backup dir must NEVER be scanned
agy_bak = sandbox / ".gemini" / "antigravity-backup" / "conversations"
agy_bak.mkdir(parents=True, exist_ok=True)

with sqlite3.connect(agy_root / "conversation_summaries.db") as con:
    con.executescript("""
        CREATE TABLE conversation_summaries (
            conversation_id TEXT PRIMARY KEY,
            workspace_uris TEXT,
            last_modified_time INTEGER,
            parent_conversation_id TEXT,
            agent_name TEXT,
            killed INTEGER,
            title TEXT,
            nesting_depth INTEGER
        );
    """)
    ws_uri_app = "file:///c%3A/work/TCER"
    ws_uri_cli = "file:///C:/work/TCER"
    con.execute("INSERT INTO conversation_summaries VALUES (?,?,?,?,?,?,?,?)",
                ("agy-root", json.dumps([ws_uri_app]), 1735000100, None, None, 0, "AGY Swarm Root", 0))
    con.execute("INSERT INTO conversation_summaries VALUES (?,?,?,?,?,?,?,?)",
                ("agy-worker-1", json.dumps([ws_uri_cli]), 1735000090, "agy-root", "verifier", 1, "Killed Worker", 1))
    # Research subagent drift shape: par is NULL, but nesting_depth=1 and db blob field 6 points to agy-root
    con.execute("INSERT INTO conversation_summaries VALUES (?,?,?,?,?,?,?,?)",
                ("agy-research-1", json.dumps([ws_uri_cli]), 1735000095, None, "self", 0, "", 1))

def init_agy_conv(db_path: Path, blob_data: bytes, gens: list[bytes], steps: list[tuple[int, int, int, bytes, bytes]]):
    with sqlite3.connect(db_path) as con:
        con.executescript("""
            CREATE TABLE trajectory_metadata_blob (id TEXT PRIMARY KEY, data BLOB);
            CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB);
            CREATE TABLE steps (idx INTEGER PRIMARY KEY, step_type INTEGER, status INTEGER, metadata BLOB, step_payload BLOB);
        """)
        con.execute("INSERT INTO trajectory_metadata_blob VALUES ('main', ?)", (blob_data,))
        for i, g in enumerate(gens):
            con.execute("INSERT INTO gen_metadata VALUES (?, ?)", (i, g))
        for idx, stype, status, meta, pl in steps:
            con.execute("INSERT INTO steps VALUES (?, ?, ?, ?, ?)", (idx, stype, status, meta, pl))

call_w = pf(1, 2, "cid_w") + pf(2, 2, "write_to_file") + pf(3, 2, json.dumps({"TargetFile": "src/agy.rs", "CodeContent": "pub fn agy() {}\npub fn two() {}\n"}))
call_swarm = pf(1, 2, "cid_sw") + pf(2, 2, "swarm") + pf(3, 2, json.dumps({"action": "add"}))
call_mcp = pf(1, 2, "cid_mcp") + pf(2, 2, "mcp_chrome_devtools_click") + pf(3, 2, json.dumps({"Path": "ui"}))
# Pruned call echoed only in step 132 field 5.4
call_pruned_edit = pf(1, 2, "cid_pe") + pf(2, 2, "replace_file_content") + pf(3, 2, json.dumps({"TargetFile": "src/agy.rs", "TargetContent": "pub fn two() {}", "ReplacementContent": "pub fn two_ok() {}\npub fn three() {}"}))
call_failed_edit = pf(1, 2, "cid_fe") + pf(2, 2, "replace_file_content") + pf(3, 2, json.dumps({"TargetFile": "src/agy.rs", "TargetContent": "nope", "ReplacementContent": "bad\nbad\nbad"}))

comp_usage = pf(5, 2, pf(28, 2, pf(2, 2, pf(2, 0, 300) + pf(3, 0, 80) + pf(5, 0, 600) + pf(7, 2, "rid_comp") + pf(9, 0, 20))))

init_agy_conv(
    agy_root / "conversations" / "agy-root.db",
    pf(1, 2, "file:///C:/work/TCER"),
    [
        gen_blob("gemini-3.1-pro", 0, 0, 0, 0, "rid_zero"), # zero-usage stub skipped
        gen_blob("gemini-3.1-pro", 1200, 320, 4000, 110, "rid_1", b"perm mcp(chrome_devtools/click)"),
        gen_blob("gemini-3.1-pro", 900, 180, 4500, 40, "rid_2"),
    ],
    [
        (0, 14, 3, ts_meta(1735000000), pf(19, 2, pf(2, 2, "<t3_code_instructions>machine</t3_code_instructions>"))),
        (1, 14, 3, ts_meta(1735000001), pf(19, 2, pf(2, 2, "构建 Antigravity 解析器"))),
        (2, 15, 3, ts_meta(1735000005), pf(20, 2, pf(7, 2, call_w) + pf(7, 2, call_swarm) + pf(7, 2, call_mcp))),
        (3, 132, 3, ts_meta(1735000006), pf(5, 2, pf(4, 2, call_w)) + pf(140, 2, pf(2, 2, pf(1, 2, "written")))),
        (4, 132, 6, ts_meta(1735000007), pf(5, 2, pf(4, 2, call_mcp)) + pf(140, 2, pf(2, 2, pf(1, 2, "background")))),
        (5, 23, 3, ts_meta(1735000010), comp_usage),
        (6, 15, 5, ts_meta(1735000015), b""), # status 5 pruned step 15!
        (7, 132, 5, ts_meta(1735000016), pf(5, 2, pf(4, 2, call_pruned_edit))),
        (8, 132, 7, ts_meta(1735000017), pf(5, 2, pf(4, 2, call_failed_edit))), # status 7 failed edit!
    ]
)
init_agy_conv(
    agy_root / "conversations" / "agy-worker-1.db",
    pf(5, 2, "agy-root"),
    [gen_blob("gemini-3.1-flash-lite-preview", 400, 100, 200, 0, "rid_w1")],
    [(0, 15, 3, ts_meta(1735000020), b"")]
)
init_agy_conv(
    agy_root / "conversations" / "agy-research-1.db",
    pf(6, 2, "agy-root"),
    [gen_blob("gemini-3.1-flash-lite-preview", 250, 70, 100, 10, "rid_r1")],
    [(0, 15, 3, ts_meta(1735000022), b"")]
)
# Copy in backup dir that must NOT be scanned
init_agy_conv(
    agy_bak / "agy-backup-only.db",
    pf(1, 2, "file:///C:/work/TCER"),
    [gen_blob("gemini-3.1-pro", 9999, 9999, 0, 0, "rid_bak")],
    [(0, 15, 3, ts_meta(1735000030), b"")]
)
# Also add memory file under Claude project to test memory_files discovery in analyze_project!
(c_proj / "memory").mkdir(parents=True, exist_ok=True)
(c_proj / "memory" / "MEMORY.md").write_text("# Memory\n", encoding="utf-8")

# 7. T3 Orchestration Flow fixture (~/.t3/userdata/statev2.sqlite)
t3_dir = sandbox / ".t3" / "userdata"
t3_dir.mkdir(parents=True, exist_ok=True)
t3_db = t3_dir / "statev2.sqlite"
with sqlite3.connect(t3_db) as con:
    con.executescript("""
        CREATE TABLE projection_projects (
            project_id TEXT PRIMARY KEY,
            title TEXT,
            workspace_root TEXT,
            deleted_at TEXT,
            archived_at TEXT
        );
        CREATE TABLE orchestration_v2_projection_threads (
            thread_id TEXT PRIMARY KEY,
            project_id TEXT,
            title TEXT,
            default_provider TEXT,
            provider_instance_id TEXT,
            created_at TEXT,
            updated_at TEXT,
            deleted_at TEXT,
            payload_json TEXT
        );
        CREATE TABLE orchestration_v2_projection_provider_threads (
            provider_thread_id TEXT PRIMARY KEY,
            thread_id TEXT,
            provider TEXT,
            provider_instance_id TEXT,
            first_run_ordinal INTEGER,
            payload_json TEXT
        );
        CREATE TABLE orchestration_v2_projection_provider_sessions (
            session_id TEXT PRIMARY KEY,
            thread_id TEXT,
            model TEXT,
            updated_at TEXT,
            payload_json TEXT
        );
        CREATE TABLE orchestration_v2_projection_provider_turns (
            provider_turn_id TEXT PRIMARY KEY,
            thread_id TEXT,
            provider_thread_id TEXT,
            ordinal INTEGER,
            status TEXT,
            started_at TEXT,
            completed_at TEXT,
            payload_json TEXT
        );
        CREATE TABLE orchestration_v2_projection_turn_items (
            item_id TEXT PRIMARY KEY,
            thread_id TEXT,
            provider_turn_id TEXT,
            ordinal INTEGER,
            type TEXT,
            status TEXT,
            payload_json TEXT
        );
        CREATE TABLE orchestration_v2_projection_subagents (
            subagent_id TEXT PRIMARY KEY,
            thread_id TEXT,
            run_id TEXT,
            parent_node_id TEXT,
            provider TEXT,
            driver TEXT,
            provider_instance_id TEXT,
            child_thread_id TEXT,
            origin TEXT,
            status TEXT,
            started_at TEXT,
            completed_at TEXT,
            payload_json TEXT
        );
    """)
    con.execute("INSERT INTO projection_projects VALUES (?,?,?,?,?)",
                ("p-tcer", "TCER Orchestration", ws_str, None, None))
    # Root orchestration thread
    con.execute("INSERT INTO orchestration_v2_projection_threads VALUES (?,?,?,?,?,?,?,?,?)",
                ("t3-root-1", "p-tcer", "T3 Multi-Agent Refactor", "claudeAgent", "claudeAgent_default",
                 "2026-12-20T12:00:00Z", "2026-12-20T12:05:00Z", None,
                 json.dumps({"modelSelection": {"model": "claude-opus-4-8"}})))
    # Imported external thread decoy — MUST be skipped!
    con.execute("INSERT INTO orchestration_v2_projection_threads VALUES (?,?,?,?,?,?,?,?,?)",
                ("import:claudeAgent:c-sess-1", "p-tcer", "Imported Copy", "claudeAgent", "claudeAgent",
                 "2026-12-20T12:00:00Z", "2026-12-20T12:05:00Z", None, json.dumps({})))
    # Delegated child thread (subagent) + grandchild thread
    con.execute("INSERT INTO orchestration_v2_projection_threads VALUES (?,?,?,?,?,?,?,?,?)",
                ("t3-child-1", "p-tcer", "AGY Delegated Verifier", "antigravity", "antigravity",
                 "2026-12-20T12:01:00Z", "2026-12-20T12:03:00Z", None,
                 json.dumps({"lineage": {"relationshipToParent": "subagent"}, "modelSelection": {"model": "gemini-3.1-pro"}})))
    con.execute("INSERT INTO orchestration_v2_projection_threads VALUES (?,?,?,?,?,?,?,?,?)",
                ("t3-grandchild-1", "p-tcer", "Internal Task Helper", "claudeAgent", "claudeAgent",
                 "2026-12-20T12:02:00Z", "2026-12-20T12:02:30Z", None,
                 json.dumps({"lineage": {"relationshipToParent": "subagent"}, "modelSelection": {"model": "claude-haiku-4-5"}})))

    # Provider handoff segments on root: claudeAgent (native_detailed vs c-sess-1 main) -> missing strong ref
    con.execute("INSERT INTO orchestration_v2_projection_provider_threads VALUES (?,?,?,?,?,?)",
                ("pt-claude-1", "t3-root-1", "claudeAgent", "claudeAgent_default", 1,
                 json.dumps({"providerInstanceId": "claudeAgent_default",
                             "nativeThreadRef": {"nativeId": "c-sess-1", "driver": "claudeAgent", "strength": "strong"}})))
    con.execute("INSERT INTO orchestration_v2_projection_provider_threads VALUES (?,?,?,?,?,?)",
                ("pt-missing-2", "t3-root-1", "claudeAgent", "claudeAgent_default", 2,
                 json.dumps({"providerInstanceId": "claudeAgent_default",
                             "nativeThreadRef": {"nativeId": "missing-claude-id", "driver": "claudeAgent", "strength": "strong"}})))
    # Provider thread on child pointing to local Antigravity root `agy-root` (native_covering + cid_w Write LOC overlap!)
    con.execute("INSERT INTO orchestration_v2_projection_provider_threads VALUES (?,?,?,?,?,?)",
                ("pt-agy-child", "t3-child-1", "antigravity", "antigravity", 1,
                 json.dumps({"providerInstanceId": "antigravity",
                             "nativeThreadRef": {"nativeId": "agy-root", "driver": "antigravity", "strength": "strong"}})))

    # Subagent delegation edges: root -> child -> grandchild
    con.execute("INSERT INTO orchestration_v2_projection_subagents VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)",
                ("sa-1", "t3-root-1", "run-1", "node-1", "antigravity", "antigravity", "antigravity",
                 "t3-child-1", "delegate_task", "completed", "2026-12-20T12:01:00Z", "2026-12-20T12:03:00Z",
                 json.dumps({"title": "AGY Delegated Verifier", "model": "gemini-3.1-pro"})))
    con.execute("INSERT INTO orchestration_v2_projection_subagents VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)",
                ("sa-2", "t3-child-1", "run-2", "node-2", "claudeAgent", "claudeAgent", "claudeAgent",
                 "t3-grandchild-1", "delegate_task", "completed", "2026-12-20T12:02:00Z", "2026-12-20T12:02:30Z",
                 json.dumps({"nativeTaskRef": {"nativeId": "internal-task-9", "driver": "claudeAgent", "strength": "strong"}})))

    # Provider turns:
    # 1) Root pt-claude-1: matches c-sess-1 main file tokens (in=800+1800=2600 gross without cacheRead split -> native_detailed!, cw=200, out=350)
    con.execute("INSERT INTO orchestration_v2_projection_provider_turns VALUES (?,?,?,?,?,?,?,?)",
                ("turn-r1", "t3-root-1", "pt-claude-1", 1, "completed",
                 "2026-12-20T12:00:01Z", "2026-12-20T12:00:20Z",
                 json.dumps({"turnTokenUsage": {
                     "usageStatus": "complete",
                     "models": ["claude-opus-4-8"],
                     "inputTokens": 2800,
                     "cachedInputTokens": 0,
                     "cacheCreationTokens": 200,
                     "outputTokens": 350,
                     "reasoningTokens": 50,
                     "otherUsage": {"inputTokens": 45, "outputTokens": 15}
                 }})))
    # 2) Root pt-missing-2: unavailable turn (must increment empty_usage_skipped, never fabricate 0!)
    con.execute("INSERT INTO orchestration_v2_projection_provider_turns VALUES (?,?,?,?,?,?,?,?)",
                ("turn-r2", "t3-root-1", "pt-missing-2", 2, "completed",
                 "2026-12-20T12:03:10Z", "2026-12-20T12:03:20Z",
                 json.dumps({"turnTokenUsage": {"usageStatus": "unavailable"}})))
    # 3) Child pt-agy-child: partial turn strictly covered by agy-root folded usage (native_covering!)
    con.execute("INSERT INTO orchestration_v2_projection_provider_turns VALUES (?,?,?,?,?,?,?,?)",
                ("turn-c1", "t3-child-1", "pt-agy-child", 1, "completed",
                 "2026-12-20T12:01:02Z", "2026-12-20T12:02:50Z",
                 json.dumps({"turnTokenUsage": {
                     "usageStatus": "partial",
                     "models": ["gemini-3.1-pro"],
                     "inputTokens": 2000,
                     "cachedInputTokens": 1000,
                     "cacheCreationTokens": 0,
                     "outputTokens": 250,
                     "reasoningTokens": 40
                 }})))

    # Turn items:
    hunk_diff = "--- a/docs/plan.md\n+++ b/docs/plan.md\n@@ -1,2 +1,3 @@\n keep\n---old-bullet\n+++new-bullet\n+extra\n"
    agy_match_diff = "--- /dev/null\n+++ b/src/agy.rs\n@@ -0,0 +1,2 @@\n+pub fn agy() {}\n+pub fn two() {}\n"
    items_data = [
        ("it-1", "t3-root-1", "turn-r1", 1, "user_message", "completed",
         {"text": "请重构核心模块", "createdBy": "user", "providerThreadId": "pt-claude-1", "startedAt": "2026-12-20T12:00:00.500Z"}),
        ("it-2", "t3-root-1", "turn-r1", 2, "reasoning", "completed",
         {"text": "thinking...", "startedAt": "2026-12-20T12:00:02Z", "completedAt": "2026-12-20T12:00:03Z"}),
        ("it-3", "t3-root-1", "turn-r1", 3, "dynamic_tool", "completed",
         {"toolName": "firecrawl.scrape", "toolSource": {"key": "mcp:firecrawl"}, "input": {"url": "https://example.com"}, "output": "ok", "startedAt": "2026-12-20T12:00:03Z", "completedAt": "2026-12-20T12:00:04Z"}),
        ("it-4", "t3-root-1", "turn-r1", 4, "dynamic_tool", "completed",
         {"toolName": "called delegate-task from t3-code", "input": {"target": "agy"}, "output": "spawned", "startedAt": "2026-12-20T12:00:04Z", "completedAt": "2026-12-20T12:00:05Z"}),
        ("it-5", "t3-root-1", "turn-r1", 5, "command_execution", "completed",
         {"input": "cargo test", "exitCode": 1, "output": "test failed", "startedAt": "2026-12-20T12:00:05Z", "completedAt": "2026-12-20T12:00:06Z"}),
        ("it-6", "t3-root-1", "turn-r1", 6, "file_change", "completed",
         {"fileName": "docs/plan.md", "diffStr": hunk_diff, "startedAt": "2026-12-20T12:00:06Z", "completedAt": "2026-12-20T12:00:07Z"}),
        ("it-7", "t3-root-1", "turn-r1", 7, "file_change", "failed",
         {"fileName": "docs/ignored.md", "diffStr": hunk_diff}),
        ("it-8", "t3-root-1", "turn-r1", 8, "assistant_message", "completed",
         {"text": "编排完成", "startedAt": "2026-12-20T12:00:08Z", "completedAt": "2026-12-20T12:00:10Z"}),
        # Child agent-dispatched prompt (createdBy='agent' -> must NOT count as human user_msgs!)
        ("it-c1", "t3-child-1", "turn-c1", 1, "user_message", "completed",
         {"text": "Delegated instructions from orchestrator", "createdBy": "agent", "startedAt": "2026-12-20T12:01:01Z"}),
        # Child human follow-up matching agy-root prompt timestamp (1735000001000 ms = 2024-12-24T00:26:41Z)
        ("it-c2", "t3-child-1", "turn-c1", 2, "user_message", "completed",
         {"text": "构建 Antigravity 解析器", "createdBy": "user", "startedAt": "2024-12-24T00:26:41.500Z"}),
        # Child file_change carrying strong nativeItemRef "cid_w" matching Antigravity's write_to_file!
        ("it-c3", "t3-child-1", "turn-c1", 3, "file_change", "completed",
         {"fileName": "src/agy.rs", "diffStr": agy_match_diff,
          "nativeItemRef": {"nativeId": "cid_w", "strength": "strong"}}),
    ]
    for iid, tid, ptid, ord_i, itype, st, pl in items_data:
        con.execute("INSERT INTO orchestration_v2_projection_turn_items VALUES (?,?,?,?,?,?,?)",
                    (iid, tid, ptid, ord_i, itype, st, json.dumps(pl, ensure_ascii=False)))

def ser_usage(u):
    d = dataclasses.asdict(u)
    d["models"] = sorted(d["models"])
    d["rate_limit_names"] = sorted(d["rate_limit_names"])
    d["per_model"] = {k: dataclasses.asdict(v) for k, v in sorted(u.per_model.items())}
    d["tool_calls"] = dict(sorted(d["tool_calls"].items()))
    d["tool_variants"] = dict(sorted(d["tool_variants"].items()))
    d["tool_errors_by_tool"] = dict(sorted(d["tool_errors_by_tool"].items()))
    d["compaction_triggers"] = dict(sorted(d["compaction_triggers"].items()))
    d["abort_reasons"] = dict(sorted(d["abort_reasons"].items()))
    d["mcp_calls_by_attr"] = dict(sorted(d["mcp_calls_by_attr"].items()))
    d["turn_net_locs"] = [list(x) for x in d["turn_net_locs"]]
    return d

def ser_sloc(sl):
    d = dataclasses.asdict(sl)
    d["file_edit_counts"] = dict(sorted(d["file_edit_counts"].items()))
    return d

def ser_meta(m):
    d = dataclasses.asdict(m)
    d["path"] = str(d["path"])
    return d

def ser_ref(r):
    return {
        "source": r.source,
        "key": r.key,
        "display_name": r.display_name,
        "cwd": r.cwd,
        "path": str(r.path) if r.path is not None else None,
        "session_paths": [str(p) for p in r.session_paths],
        "config_root": str(r.config_root) if r.config_root is not None else None,
        "has_sessions": paths.project_has_sessions(r),
        "latest_activity_ms": paths.project_latest_activity_ms(r),
    }

def ser_recon(rc):
    return {
        "key": rc.key,
        "native_id": rc.native_id,
        "source": rc.source,
        "status": rc.status,
        "note": rc.note,
        "t3_loc_added": rc.t3_loc_added,
        "t3_loc_deleted": rc.t3_loc_deleted,
        "native_loc_added": rc.native_loc_added,
        "native_loc_deleted": rc.native_loc_deleted,
        "loc_status": rc.loc_status,
        "loc_overlap_added": rc.loc_overlap_added,
        "loc_overlap_deleted": rc.loc_overlap_deleted,
        "loc_matched_events": rc.loc_matched_events,
        "t3_user_msgs": rc.t3_user_msgs,
        "native_user_msgs": rc.native_user_msgs,
        "user_msg_overlap": rc.user_msg_overlap,
    }

def ser_orch(oi):
    if oi is None:
        return None
    return {
        "provider_chain": list(oi.provider_chain),
        "native_refs": [dataclasses.asdict(r) for r in oi.native_refs],
        "units": [dataclasses.asdict(u) for u in oi.units],
    }

def ser_report_summary(rep):
    return {
        "session_id": rep.meta.session_id,
        "source": rep.meta.source,
        "cwd": rep.meta.cwd,
        "title": rep.meta.title,
        "total_tokens": rep.usage.total,
        "cost": rep.cost,
        "net_loc": rep.net_loc,
        "code_added": rep.code_added,
        "code_deleted": rep.code_deleted,
        "code_reworked": rep.code_reworked,
        "tcer": rep.tcer,
        "cpe": rep.cpe,
        "chr": rep.chr,
        "score": rep.score,
        "task_type": rep.task_type,
        "subagent_count": rep.subagent_count,
        "killed_subagent_count": rep.killed_subagent_count,
        "subagent_names": list(rep.subagent_names),
        "subagent_density": rep.subagent_density,
        "unseen_writes": rep.unseen_writes,
        "high_churn_file_count": rep.high_churn_file_count,
        "first_pass_file_ratio": rep.first_pass_file_ratio,
        "memory_files": rep.memory_files,
        "orchestration": ser_orch(rep.orchestration),
        "reconciliation": [ser_recon(x) for x in (rep.reconciliation or ())],
    }

def ser_analysis(pa):
    return {
        "project_hash": pa.project_hash,
        "source": pa.source,
        "code_dir": str(pa.code_dir) if pa.code_dir is not None else None,
        "n_sessions": pa.n_sessions,
        "n_subagents": pa.n_subagents,
        "n_killed_subagents": pa.n_killed_subagents,
        "reports": [ser_report_summary(r) for r in pa.reports],
        "aggregate": ser_report_summary(pa.aggregate),
        "hotspots": analyze.file_hotspots(pa.reports),
        "model_switches": analyze.model_switch_stats(pa.reports),
        "tool_profile": {
            "skills": [list(x) for x in analyze.tool_profile(pa.reports)["skills"]],
            "agents": [list(x) for x in analyze.tool_profile(pa.reports)["agents"]],
            "mcp": [list(x) for x in analyze.tool_profile(pa.reports)["mcp"]],
            "skills_sessions": analyze.tool_profile(pa.reports)["skills_sessions"],
            "mcp_sessions": analyze.tool_profile(pa.reports)["mcp_sessions"],
        },
    }

all_refs = [r for r in paths.list_project_refs("all") if r.source != "devin"]

# Claude folded check (main + subagent)
cu_main, cl_main = reader.scan_session(c_main, with_loc=True, include_user_texts=True, use_cache=False)
cu_sub, cl_sub = reader.scan_session(c_sub, with_loc=True, include_user_texts=True, use_cache=False)
cu_folded = models.TokenUsage.merge_many([cu_main, cu_sub])
cl_folded = loc.merge_session_locs([cl_main, cl_sub])

# Antigravity scan_usage_loc vs independent aggregate_usage + session_loc_full
agy_db = agy_root / "conversations" / "agy-root.db"
agy_u_ind = antigravity_reader.aggregate_usage(agy_db)
agy_l_ind, agy_sig_ind = antigravity_reader.session_loc_full(agy_db)

# T3 orchestration & cross-source reconciliation
t3_orch = t3_reader.orchestration_info(t3_db, "t3-root-1")
t3_recon = cross_source.reconcile_orchestration(t3_db, "t3-root-1", t3_orch)
t3_ledger = cross_source.reconciliation_ledger(t3_recon)
present_set = {("claude", "c-sess-1"), ("antigravity", "agy-root")}
t3_adj = cross_source.dedupe_adjustments(t3_recon, present_set)

analyzed_by_ref = {}
for r in all_refs:
    pa = analyze.analyze_project(r.key, source=r.source, project_ref=r, task_type="auto")
    analyzed_by_ref[f"{r.source}:{r.key}"] = ser_analysis(pa)

real_proj_groups = [
    {"key": g.key, "display": g.display, "refs": [f"{x.source}:{x.key}" for x in g.refs]}
    for g in analyze.real_projects(all_refs)
]

out = {
    "project_refs": [ser_ref(r) for r in all_refs],
    "real_projects": real_proj_groups,
    "analyzed": dict(sorted(analyzed_by_ref.items())),
    "claude": {
        "meta": ser_meta(reader.read_session_meta(c_main)),
        "main_usage": ser_usage(cu_main),
        "main_loc": ser_sloc(cl_main),
        "indep_loc": ser_sloc(loc.session_loc_full(c_main)),
        "folded_usage": ser_usage(cu_folded),
        "folded_loc": ser_sloc(cl_folded),
        "user_msgs": [[t, ts] for t, ts in user_input.read_user_messages_timed("claude", c_main)],
        "convo": reader.read_conversation(c_main),
        "dialogue_rich": reader.read_dialogue(c_main, "rich"),
    },
    "codex": {
        "sessions": [str(p) for p in codex_reader.sessions_for_project(paths.encode_hash(ws_str))],
        "meta": ser_meta(codex_reader.read_session_meta(cx_new)),
        "usage": ser_usage(codex_reader.aggregate_usage(cx_new)),
        "loc": ser_sloc(codex_reader.session_loc_full(cx_new)),
        "has_loc": codex_reader.has_loc_signal(cx_new),
        "user_msgs": [[t, ts] for t, ts in user_input.read_user_messages_timed("codex", cx_new)],
        "convo": codex_reader.read_conversation(cx_new),
    },
    "omp": {
        "meta": ser_meta(omp_reader.read_session_meta(omp_main)),
        "usage": ser_usage(omp_reader.aggregate_usage(omp_main)),
        "loc": ser_sloc(omp_reader.session_loc_full(omp_main)),
        "has_loc": omp_reader.has_loc_signal(omp_main),
        "user_msgs": [[t, ts] for t, ts in user_input.read_user_messages_timed("omp", omp_main)],
        "convo": omp_reader.read_conversation(omp_main),
    },
    "pi": {
        "meta": ser_meta(pi_reader.read_session_meta(pi_main)),
        "usage": ser_usage(pi_reader.aggregate_usage(pi_main)),
        "loc": ser_sloc(pi_reader.session_loc_full(pi_main)),
        "has_loc": pi_reader.has_loc_signal(pi_main),
        "user_msgs": [[t, ts] for t, ts in user_input.read_user_messages_timed("pi", pi_main)],
        "convo": pi_reader.read_conversation(pi_main),
    },
    "opencode": {
        "sessions": opencode_reader.sessions_for_project(ws_str),
        "meta": ser_meta(opencode_reader.read_session_meta(oc_db, "oc-main")),
        "usage": ser_usage(opencode_reader.aggregate_usage(oc_db, "oc-main")),
        "loc": ser_sloc(opencode_reader.session_loc_full(oc_db, "oc-main")),
        "has_loc": opencode_reader.has_loc_signal(oc_db, "oc-main"),
        "user_msgs": [[t, ts] for t, ts in user_input.read_user_messages_timed("opencode", oc_db, "oc-main")],
        "convo": opencode_reader.read_conversation(oc_db, "oc-main"),
    },
    "antigravity": {
        "meta": ser_meta(antigravity_reader.read_session_meta(agy_db)),
        "usage": ser_usage(agy_u_ind),
        "loc": ser_sloc(agy_l_ind),
        "has_loc": agy_sig_ind,
        "killed_count": antigravity_reader.killed_subagent_count(agy_db),
        "subagent_names": list(antigravity_reader.subagent_names(agy_db)),
        "write_events": {k: list(v) for k, v in antigravity_reader.successful_write_events(agy_db).items()},
        "user_msgs": [[t, ts] for t, ts in user_input.read_user_messages_timed("antigravity", agy_db)],
        "convo": antigravity_reader.read_conversation(agy_db),
    },
    "t3": {
        "sessions": t3_reader.sessions_for_project("t3::p-tcer"),
        "meta": ser_meta(t3_reader.read_session_meta(t3_db, "t3-root-1")),
        "usage": ser_usage(t3_reader.aggregate_usage(t3_db, "t3-root-1")),
        "loc": ser_sloc(t3_reader.session_loc_full(t3_db, "t3-root-1")),
        "has_loc": t3_reader.has_loc_signal(t3_db, "t3-root-1"),
        "subagents_of": t3_reader.subagents_of(t3_db, "t3-root-1"),
        "user_msgs": [[t, ts] for t, ts in user_input.read_user_messages_timed("t3", t3_db, "t3-root-1")],
        "convo": t3_reader.read_conversation(t3_db, "t3-root-1"),
        "orch": ser_orch(t3_orch),
        "link_summary": list(cross_source.orchestration_link_summary(t3_orch)),
        "recon": [ser_recon(x) for x in t3_recon],
        "ledger": t3_ledger,
        "dedupe": {
            "usage": ser_usage(t3_adj["usage"]),
            "cost_usd": t3_adj["cost_usd"],
            "keys": t3_adj["keys"],
            "loc_added": t3_adj["loc_added"],
            "loc_deleted": t3_adj["loc_deleted"],
            "loc_net": t3_adj["loc_net"],
            "loc_keys": t3_adj["loc_keys"],
            "user_msg_overlap": t3_adj["user_msg_overlap"],
            "skipped_absent_native": t3_adj["skipped_absent_native"],
            "loc_skipped_absent_native": t3_adj["loc_skipped_absent_native"],
        },
    },
}
print(json.dumps(out, ensure_ascii=False))
"####;

struct TempSandboxGuard(PathBuf);
impl Drop for TempSandboxGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn ser_rust_recon(rc: &tcer_core::models::ExecutionReconciliation) -> Value {
    json!({
        "key": rc.key,
        "native_id": rc.native_id,
        "source": rc.source,
        "status": rc.status,
        "note": rc.note,
        "t3_loc_added": rc.t3_loc_added,
        "t3_loc_deleted": rc.t3_loc_deleted,
        "native_loc_added": rc.native_loc_added,
        "native_loc_deleted": rc.native_loc_deleted,
        "loc_status": rc.loc_status,
        "loc_overlap_added": rc.loc_overlap_added,
        "loc_overlap_deleted": rc.loc_overlap_deleted,
        "loc_matched_events": rc.loc_matched_events,
        "t3_user_msgs": rc.t3_user_msgs,
        "native_user_msgs": rc.native_user_msgs,
        "user_msg_overlap": rc.user_msg_overlap,
    })
}

fn ser_rust_report_summary(rep: &tcer_core::models::SessionReport) -> Value {
    json!({
        "session_id": rep.meta.session_id,
        "source": rep.meta.source,
        "cwd": rep.meta.cwd,
        "title": rep.meta.title,
        "total_tokens": rep.usage.total(),
        "cost": rep.cost,
        "net_loc": rep.net_loc,
        "code_added": rep.code_added,
        "code_deleted": rep.code_deleted,
        "code_reworked": rep.code_reworked,
        "tcer": rep.tcer,
        "cpe": rep.cpe,
        "chr": rep.chr,
        "score": rep.score,
        "task_type": rep.task_type,
        "subagent_count": rep.subagent_count,
        "killed_subagent_count": rep.killed_subagent_count,
        "subagent_names": rep.subagent_names,
        "subagent_density": rep.subagent_density,
        "unseen_writes": rep.unseen_writes,
        "high_churn_file_count": rep.high_churn_file_count,
        "first_pass_file_ratio": rep.first_pass_file_ratio,
        "memory_files": rep.memory_files,
        "orchestration": rep.orchestration,
        "reconciliation": rep.reconciliation.iter().map(ser_rust_recon).collect::<Vec<_>>(),
    })
}

fn build_rust_readers_snapshot(sandbox: &Path) -> Result<Value> {
    cache::set_disk_enabled(false);
    cache::clear();
    paths::reset_claude_roots_cache();
    antigravity::reset_summaries_cache();
    cross_source::clear_cache();

    let ws_dir = sandbox.join("work").join("TCER");
    let ws_str = ws_dir.to_string_lossy().into_owned();

    let c_proj = sandbox.join(".claude").join("projects").join("-work-TCER");
    let c_main = c_proj.join("c-sess-1.jsonl");
    let c_sub = c_proj.join("c-sess-1").join("subagents").join("agent-1.jsonl");
    let cx_new = sandbox
        .join(".codex")
        .join("sessions")
        .join("2026")
        .join("12")
        .join("20")
        .join("rollout-2026-12-20T11-00-00-cx-main-uuid_new.jsonl");
    let omp_main = sandbox
        .join(".omp")
        .join("agent")
        .join("sessions")
        .join("work-tcer")
        .join("100_omp-1.jsonl");
    let pi_main = sandbox
        .join(".pi")
        .join("agent")
        .join("sessions")
        .join("work-tcer")
        .join("200_pi-1.jsonl");
    let oc_db = sandbox
        .join(".local")
        .join("share")
        .join("opencode")
        .join("opencode.db");
    let agy_db = sandbox
        .join(".gemini")
        .join("antigravity-cli")
        .join("conversations")
        .join("agy-root.db");
    let t3_db = sandbox.join(".t3").join("userdata").join("statev2.sqlite");

    let raw_refs = paths::list_project_refs("all");
    let all_refs: Vec<Value> = raw_refs
        .iter()
        .map(|r| {
            let has = paths::project_has_sessions(r);
            let act = paths::project_latest_activity_ms(r);
            json!({
                "source": r.source,
                "key": r.key,
                "display_name": r.display_name,
                "cwd": r.cwd,
                "path": r.path.as_ref().map(|p| p.to_string_lossy().into_owned()),
                "session_paths": r.session_paths.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>(),
                "config_root": r.config_root.as_ref().map(|p| p.to_string_lossy().into_owned()),
                "has_sessions": has,
                "latest_activity_ms": act,
            })
        })
        .collect();

    let real_proj_groups: Vec<Value> = analyze::real_projects(&raw_refs)
        .into_iter()
        .map(|g| {
            json!({
                "key": g.key,
                "display": g.display,
                "refs": g.refs.iter().map(|x| format!("{}:{}", x.source, x.key)).collect::<Vec<_>>(),
            })
        })
        .collect();

    let mut analyzed_by_ref: BTreeMap<String, Value> = BTreeMap::new();
    for r in &raw_refs {
        let pa = analyze::analyze_project(
            &r.key,
            &AnalyzeOptions {
                source: &r.source,
                project_ref: Some(r),
                task_type: Some("auto"),
                ..AnalyzeOptions::default()
            },
        )?;
        let tp = analyze::tool_profile(&pa.reports);
        analyzed_by_ref.insert(
            format!("{}:{}", r.source, r.key),
            json!({
                "project_hash": pa.project_hash,
                "source": pa.source,
                "code_dir": pa.code_dir.as_ref().map(|p| p.to_string_lossy().into_owned()),
                "n_sessions": pa.n_sessions,
                "n_subagents": pa.n_subagents,
                "n_killed_subagents": pa.n_killed_subagents,
                "reports": pa.reports.iter().map(ser_rust_report_summary).collect::<Vec<_>>(),
                "aggregate": ser_rust_report_summary(&pa.aggregate),
                "hotspots": analyze::file_hotspots(&pa.reports, 20),
                "model_switches": analyze::model_switch_stats(&pa.reports),
                "tool_profile": {
                    "skills": tp.skills,
                    "agents": tp.agents,
                    "mcp": tp.mcp,
                    "skills_sessions": tp.skills_sessions,
                    "mcp_sessions": tp.mcp_sessions,
                },
            }),
        );
    }

    // Verify Two-Plane `real_projects_scan` ledger invariants AND Codex nativeThreadRef resolution!
    let (rp_rows, rp_errs) = analyze::real_projects_scan(&raw_refs, None, None, None, None)?;
    assert_eq!(rp_errs, 0, "real_projects_scan should encounter 0 errors");
    let main_rp = rp_rows
        .iter()
        .find(|row| row.refs.iter().any(|rr| rr.source == "t3"))
        .expect("RealProject containing T3 orchestration flow");
    assert!(
        main_rp
            .refs
            .iter()
            .any(|rr| rr.source == "t3" && rr.plane == SourcePlane::OrchestrationFlow),
        "T3 ref must be classified on SourcePlane::OrchestrationFlow"
    );
    assert!(
        main_rp.native_totals.tokens > 0 && main_rp.orchestration.dedupe_tokens > 0,
        "Two-plane aggregation must separate Native Execution Totals and deduct proven T3/Claude token overlap"
    );
    let codex_link = cross_source::resolve_native_ref(Some(&NativeExecutionRef {
        native_id: "cx-main-uuid".to_string(),
        driver: "codex".to_string(),
        strength: "strong".to_string(),
        kind: "thread".to_string(),
        provider_instance_id: "codex".to_string(),
    }))
    .expect("Codex NativeLink");
    assert!(
        codex_link.exists && codex_link.path.as_deref() == Some(cx_new.as_path()),
        "Cross-source index must resolve strong Codex nativeThreadRef to winning resume rollout"
    );

    // Closed-loop audit across ALL 7 sandbox projects (`claude`, `codex`, `omp`, `pi`, `opencode`, `antigravity`, `t3`)!
    let audit_results = audit::audit_many(&AuditManyOptions {
        source: "all",
        project: None,
        top: None,
        task_type: "auto",
        no_loc: false,
        limit_projects: None,
        skip_empty: true,
    });
    assert!(
        audit_results.len() >= 7,
        "Closed-loop audit must cover all 7 sources in sandbox, got {}",
        audit_results.len()
    );
    for pa in &audit_results {
        assert!(
            pa.ok(),
            "Closed-loop audit failed for {}:{} -> {}",
            pa.source,
            pa.project_key,
            audit::format_report(std::slice::from_ref(pa), true, false)
        );
    }

    // 7-source raw-data coverage & conservation census across ALL 7 sandbox stores!
    for &src in ALL_SOURCES {
        let cov = coverage::run_source_coverage(src)
            .unwrap_or_else(|| panic!("missing coverage runner for {src}"));
        assert!(
            cov.ok(),
            "Coverage census failed for {src}:\n{}",
            coverage::format_report(&cov, true)
        );
    }

    let (cu_main, cl_main_opt) = claude::scan_session(&c_main, true, true, false, None);
    let cl_main = cl_main_opt.unwrap_or_default();
    let (cu_sub, cl_sub_opt) = claude::scan_session(&c_sub, true, true, false, None);
    let cl_sub = cl_sub_opt.unwrap_or_default();
    let cu_folded = TokenUsage::merge_many([&cu_main, &cu_sub]);
    let cl_folded = loc::merge_session_locs(&[cl_main.clone(), cl_sub]);

    let (agy_u_fast, (agy_l_fast, agy_sig_fast), _) = antigravity::scan_usage_loc(&agy_db, None);
    let agy_u_ind = antigravity::aggregate_usage(&agy_db, None);
    let (agy_l_ind, agy_sig_ind) = antigravity::session_loc_full(&agy_db, None);
    assert_eq!(
        serde_json::to_value(&agy_u_fast)?,
        serde_json::to_value(&agy_u_ind)?,
        "Antigravity fast single-pass usage must equal independent aggregate_usage"
    );
    assert_eq!(
        (agy_l_fast, agy_sig_fast),
        (agy_l_ind.clone(), agy_sig_ind),
        "Antigravity fast single-pass LOC must equal independent session_loc_full"
    );

    // Also verify `.jsonl.zst` cold-rollout transparent decompression in Rust!
    let raw_cx_bytes = fs::read(&cx_new)?;
    let zst_bytes = zstd::encode_all(raw_cx_bytes.as_slice(), 1)?;
    let zst_tmp = sandbox.join("cold_rollout_check.jsonl.zst");
    fs::write(&zst_tmp, zst_bytes)?;
    assert_eq!(
        serde_json::to_value(codex::aggregate_single(&zst_tmp))?,
        serde_json::to_value(codex::aggregate_single(&cx_new))?,
        "Codex .jsonl.zst usage must match plain .jsonl byte-for-byte"
    );
    assert_eq!(
        codex::loc_scan_single(&zst_tmp),
        codex::loc_scan_single(&cx_new),
        "Codex .jsonl.zst LOC must match plain .jsonl byte-for-byte"
    );

    let write_events: BTreeMap<String, Value> = antigravity::successful_write_events(&agy_db)
        .into_iter()
        .map(|(k, (p, a, d))| (k, json!([p, a, d])))
        .collect();

    let t3_orch = t3::orchestration_info(&t3_db, "t3-root-1");
    let t3_recon = cross_source::reconcile_orchestration(&t3_db, "t3-root-1", &t3_orch);
    let t3_ledger = cross_source::reconciliation_ledger(&t3_recon);
    let present_set: HashSet<(String, String)> = HashSet::from([
        ("claude".to_string(), "c-sess-1".to_string()),
        ("antigravity".to_string(), "agy-root".to_string()),
    ]);
    let t3_adj = cross_source::dedupe_adjustments(&t3_recon, &present_set);
    let (ls_strong, ls_found, ls_internal) = cross_source::orchestration_link_summary(&t3_orch);

    Ok(json!({
        "project_refs": all_refs,
        "real_projects": real_proj_groups,
        "analyzed": analyzed_by_ref,
        "claude": {
            "meta": claude::read_session_meta(&c_main),
            "main_usage": cu_main,
            "main_loc": cl_main,
            "indep_loc": loc::session_loc_full(&c_main),
            "folded_usage": cu_folded,
            "folded_loc": cl_folded,
            "user_msgs": user_input::read_user_messages_timed("claude", Some(&c_main), None),
            "convo": claude::read_conversation(&c_main),
            "dialogue_rich": claude::read_dialogue(&c_main, "rich"),
        },
        "codex": {
            "sessions": codex::sessions_for_project(&paths::encode_hash(&ws_str))
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            "meta": codex::read_session_meta(&cx_new),
            "usage": codex::aggregate_usage(&cx_new),
            "loc": codex::session_loc_full(&cx_new),
            "has_loc": codex::has_loc_signal(&cx_new),
            "user_msgs": user_input::read_user_messages_timed("codex", Some(&cx_new), None),
            "convo": codex::read_conversation(&cx_new),
        },
        "omp": {
            "meta": omp::read_session_meta(&omp_main),
            "usage": omp::aggregate_usage(&omp_main),
            "loc": omp::session_loc_full(&omp_main),
            "has_loc": omp::has_loc_signal(&omp_main),
            "user_msgs": user_input::read_user_messages_timed("omp", Some(&omp_main), None),
            "convo": omp::read_conversation(&omp_main),
        },
        "pi": {
            "meta": pi::read_session_meta(&pi_main),
            "usage": pi::aggregate_usage(&pi_main),
            "loc": pi::session_loc_full(&pi_main),
            "has_loc": pi::has_loc_signal(&pi_main),
            "user_msgs": user_input::read_user_messages_timed("pi", Some(&pi_main), None),
            "convo": pi::read_conversation(&pi_main),
        },
        "opencode": {
            "sessions": opencode::sessions_for_project(&ws_str),
            "meta": opencode::read_session_meta(&oc_db, "oc-main"),
            "usage": opencode::aggregate_usage(&oc_db, "oc-main"),
            "loc": opencode::session_loc_full(&oc_db, "oc-main"),
            "has_loc": opencode::has_loc_signal(&oc_db, "oc-main"),
            "user_msgs": user_input::read_user_messages_timed("opencode", Some(&oc_db), Some("oc-main")),
            "convo": opencode::read_conversation(&oc_db, "oc-main"),
        },
        "antigravity": {
            "meta": antigravity::read_session_meta(&agy_db),
            "usage": agy_u_ind,
            "loc": agy_l_ind,
            "has_loc": agy_sig_ind,
            "killed_count": antigravity::killed_subagent_count(&agy_db),
            "subagent_names": antigravity::subagent_names(&agy_db),
            "write_events": write_events,
            "user_msgs": user_input::read_user_messages_timed("antigravity", Some(&agy_db), None),
            "convo": antigravity::read_conversation(&agy_db),
        },
        "t3": {
            "sessions": t3::sessions_for_project("t3::p-tcer"),
            "meta": t3::read_session_meta(&t3_db, "t3-root-1"),
            "usage": t3::aggregate_usage(&t3_db, "t3-root-1"),
            "loc": t3::session_loc_full(&t3_db, "t3-root-1"),
            "has_loc": t3::has_loc_signal(&t3_db, "t3-root-1"),
            "subagents_of": t3::subagents_of(&t3_db, "t3-root-1"),
            "user_msgs": user_input::read_user_messages_timed("t3", Some(&t3_db), Some("t3-root-1")),
            "convo": t3::read_conversation(&t3_db, "t3-root-1"),
            "orch": t3_orch,
            "link_summary": [ls_strong, ls_found, ls_internal],
            "recon": t3_recon.iter().map(ser_rust_recon).collect::<Vec<_>>(),
            "ledger": t3_ledger,
            "dedupe": {
                "usage": t3_adj.usage,
                "cost_usd": t3_adj.cost_usd,
                "keys": t3_adj.keys,
                "loc_added": t3_adj.loc_added,
                "loc_deleted": t3_adj.loc_deleted,
                "loc_net": t3_adj.loc_net,
                "loc_keys": t3_adj.loc_keys,
                "user_msg_overlap": t3_adj.user_msg_overlap,
                "skipped_absent_native": t3_adj.skipped_absent_native,
                "loc_skipped_absent_native": t3_adj.loc_skipped_absent_native,
            },
        },
    }))
}

fn run_native_readers_diff_python(repo_root: &Path) -> Result<()> {
    let sandbox = std::env::temp_dir().join(format!(
        "tcer_readers_oracle_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    fs::create_dir_all(&sandbox)?;
    let _guard = TempSandboxGuard(sandbox.clone());

    let py_out = Command::new("python3")
        .arg("-c")
        .arg(PYTHON_READERS_ORACLE_SCRIPT)
        .arg(&sandbox)
        .current_dir(repo_root)
        .output()
        .context("failed to spawn python3 native readers oracle")?;

    if !py_out.status.success() {
        bail!(
            "python3 native readers oracle exited with {}: {}",
            py_out.status,
            String::from_utf8_lossy(&py_out.stderr)
        );
    }

    let py_snap: Value = serde_json::from_slice(&py_out.stdout)
        .context("failed to decode python3 native readers JSON")?;

    // Scope HOME/USERPROFILE to sandbox for Rust readers discovery
    let prev_home = std::env::var_os("HOME");
    let prev_up = std::env::var_os("USERPROFILE");
    // SAFETY: Single-threaded oracle execution inside tcer-audit CLI / test
    unsafe {
        std::env::set_var("HOME", &sandbox);
        std::env::set_var("USERPROFILE", &sandbox);
        for k in [
            "CLAUDE_CONFIG_DIR",
            "CODEX_HOME",
            "OPENCODE_DATA_DIR",
            "OPENCODE_DATA_HOME",
            "XDG_DATA_HOME",
            "PI_CONFIG_DIR",
            "OMP_HOME",
            "PI_CODING_AGENT_DIR",
            "ANTIGRAVITY_DIR",
            "ANTIGRAVITY_CLI_DIR",
            "GEMINI_CLI_DIR",
            "T3_STATE_DB",
        ] {
            std::env::remove_var(k);
        }
    }

    let rust_res = build_rust_readers_snapshot(&sandbox);

    unsafe {
        if let Some(h) = prev_home {
            std::env::set_var("HOME", h);
        }
        if let Some(u) = prev_up {
            std::env::set_var("USERPROFILE", u);
        }
    }
    paths::reset_claude_roots_cache();
    antigravity::reset_summaries_cache();
    cache::clear();

    let rust_snap = rust_res?;
    let mut diffs = Vec::new();
    compare_json("readers", &rust_snap, &py_snap, &mut diffs);

    if !diffs.is_empty() {
        eprintln!(
            "❌ Native Readers differential parity check found {} discrepancies:",
            diffs.len()
        );
        for d in diffs.iter().take(40) {
            eprintln!("  - {d}");
        }
        bail!(
            "Python <-> Rust 6-source native readers parity FAILED ({} diffs)",
            diffs.len()
        );
    }
    Ok(())
}

fn run_diff_python(repo_root: &Path) -> Result<()> {
    let rust_snap = build_rust_snapshot(repo_root, false)?;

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
        eprintln!(
            "❌ Differential parity check found {} discrepancies:",
            diffs.len()
        );
        for d in diffs.iter().take(40) {
            eprintln!("  - {d}");
        }
        bail!(
            "Python <-> Rust differential parity check FAILED ({} diffs)",
            diffs.len()
        );
    }

    run_native_readers_diff_python(repo_root)?;

    let n_models = rust_snap["pricing_rows"]
        .as_array()
        .map(|a| a.len())
        .unwrap_or(0);
    let n_metrics = rust_snap["schema"]["groups"]
        .as_array()
        .map(|gs| {
            gs.iter()
                .filter_map(|g| g["metrics"].as_array().map(|m| m.len()))
                .sum::<usize>()
        })
        .unwrap_or(0);
    println!(
        "✅ Python <-> Rust differential parity PASS (0 diffs across {} metric SSOT definitions, {} pricing probes, 17 user_input probes, 21 LOC path rules, 7-source SessionReports, and ALL 6 Native Readers + subagent folding + SQLite/Protobuf/.zst)",
        n_metrics, n_models
    );
    Ok(())
}

const PYTHON_PARITY_GOLDEN_JSON: &str = include_str!("../fixtures/python_parity_golden.json");

fn verify_golden_snapshot(repo_root: &Path) -> Result<()> {
    let rust_snap = build_rust_snapshot(repo_root, true)?;
    let golden_snap: Value = serde_json::from_str(PYTHON_PARITY_GOLDEN_JSON)
        .context("failed to parse bundled python_parity_golden.json")?;
    let mut diffs = Vec::new();
    compare_json("golden", &rust_snap, &golden_snap, &mut diffs);
    if !diffs.is_empty() {
        eprintln!(
            "❌ Golden parity check found {} discrepancies:",
            diffs.len()
        );
        for d in diffs.iter().take(40) {
            eprintln!("  - {d}");
        }
        bail!(
            "Golden parity verification FAILED ({} diffs)",
            diffs.len()
        );
    }
    println!(
        "✅ Golden parity PASS (0 diffs across 89 metric SSOT definitions, 438 pricing probes, 17 user_input probes, 21 LOC path rules, sample.jsonl replay, and 7-source SessionReports)"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_golden_telemetry_parity() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo_root = manifest_dir
            .parent()
            .and_then(|p| p.parent())
            .expect("workspace root");
        verify_golden_snapshot(repo_root).expect("Golden 0-diff parity");
        if repo_root.join("tcer/__init__.py").is_file() {
            run_diff_python(repo_root).expect("Live Python <-> Rust 0-diff parity");
        }
    }
}
