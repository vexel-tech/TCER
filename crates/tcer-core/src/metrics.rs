//! TCER core metric formulas, model comparison, composite scoring, and
//! 5 phase-space convergence dynamics mathematical models.
//!
//! Ported 1:1 from `tcer/core/metrics.py` with `config/composite_baselines.json` SSOT.

use crate::models::{
    ModelUsage, SessionMeta, SessionReport, TokenUsage, ToolOp,
};
use crate::pricing::{self, Rates};
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::RwLock;

const RAW_COMPOSITE_JSON: &str = include_str!("../config/composite_baselines.json");

pub const DEFAULT_TASK_TYPE: &str = "code_creation";
pub const AUTO_TASK_TYPE: &str = "auto";
pub const MIN_BASELINE_SESSIONS: usize = 5;
pub const MIN_BASELINE_NET_LOC: i64 = 20;
pub const CACHE_1H_PREMIUM: f64 = 0.6;

const SKIP_MODELS: &[&str] = &["<synthetic>", ""];

const CANONICAL_TOOL_NAMES: &[&str] = &[
    "Read",
    "Write",
    "Edit",
    "MultiEdit",
    "NotebookEdit",
    "Grep",
    "Glob",
    "Bash",
    "PowerShell",
    "Task",
    "Agent",
    "WebSearch",
    "WebFetch",
    "TodoWrite",
    "TodoRead",
    "AskUserQuestion",
    "ToolSearch",
    "ExitPlanMode",
    "EnterPlanMode",
    "GetTaskOutput",
    "KillTask",
    "SearchTool",
    "UseTool",
    "SchedulerCreate",
    "SchedulerDelete",
    "ImageGen",
    "ImageEdit",
    "MemorySearch",
    "MemoryGet",
    "LSP",
    "Thinking",
];

static CANONICAL_TOOLS_SET: Lazy<HashSet<&'static str>> =
    Lazy::new(|| CANONICAL_TOOL_NAMES.iter().copied().collect());

/// Python-compatible `round(x, ndigits)` using IEEE-754 decimal round-half-to-even.
pub fn round_py(x: f64, ndigits: usize) -> f64 {
    if !x.is_finite() {
        return x;
    }
    let s = format!("{x:.ndigits$}");
    let parsed = s.parse::<f64>().unwrap_or(x);
    if parsed == 0.0 {
        0.0
    } else {
        parsed
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskCategoryInfo {
    pub key: String,
    pub name: String,
    pub description: String,
    pub ttaf: f64,
    pub typical_tcer_range: String,
    pub behavior_hints: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BaselinePair {
    pub tcer: f64,
    pub cpe: f64,
}

#[derive(Debug, Clone)]
pub struct CompositeState {
    pub task_categories: Vec<TaskCategoryInfo>,
    pub baselines: BaselinePair,
    pub baselines_per_source: HashMap<String, BaselinePair>,
    pub baselines_per_project: HashMap<String, BaselinePair>,
    pub chr_weight: f64,
    pub score_weights: (f64, f64, f64), // (output, cost, quality)
    pub shrink_k: f64,
    pub quality_weights: (f64, f64, f64), // (low_rework, low_tool_error, read_before_write)
    pub score_tier_bands: Vec<(String, f64)>,
    pub infer_thresholds: HashMap<String, f64>,
}

fn default_infer_thresholds() -> HashMap<String, f64> {
    HashMap::from([
        ("tcer_low".to_string(), 20.0),
        ("tcer_creation".to_string(), 60.0),
        ("exp_mid".to_string(), 0.15),
        ("exp_high".to_string(), 0.40),
        ("edit_write_heavy".to_string(), 0.30),
        ("edit_maint".to_string(), 0.60),
        ("rwr_maint".to_string(), 2.0),
        ("rwr_noncoding".to_string(), 5.0),
        ("doc_share_noncoding".to_string(), 0.8),
        ("test_share_maint".to_string(), 0.6),
        ("err_rate_maint".to_string(), 0.15),
        ("bash_maint".to_string(), 0.5),
        ("web_noncoding".to_string(), 3.0),
    ])
}

fn parse_composite_json(raw_json: &str) -> CompositeState {
    let root: Value = serde_json::from_str(raw_json).expect("valid composite_baselines.json");

    let mut task_categories = Vec::new();
    if let Some(tc) = root.get("task_categories").and_then(|v| v.as_object()) {
        for (k, val) in tc {
            if let Some(ttaf) = val.get("ttaf").and_then(|x| x.as_f64()) {
                task_categories.push(TaskCategoryInfo {
                    key: k.clone(),
                    name: val
                        .get("name")
                        .and_then(|x| x.as_str())
                        .unwrap_or(k)
                        .to_string(),
                    description: val
                        .get("description")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string(),
                    ttaf,
                    typical_tcer_range: val
                        .get("typical_tcer_range")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string(),
                    behavior_hints: val
                        .get("behavior_hints")
                        .and_then(|x| x.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|s| s.as_str().map(ToString::to_string))
                                .collect()
                        })
                        .unwrap_or_default(),
                });
            }
        }
    }

    let bl = &root["baselines"];
    let baselines = BaselinePair {
        tcer: bl["tcer"].as_f64().unwrap_or(26.220163629311674),
        cpe: bl["cpe"].as_f64().unwrap_or(13.619017038539553),
    };

    let parse_override_map = |field: &str| -> HashMap<String, BaselinePair> {
        let mut map = HashMap::new();
        if let Some(obj) = root.get(field).and_then(|v| v.as_object()) {
            for (k, v) in obj {
                if k.starts_with('_') {
                    continue;
                }
                if let Some(inner) = v.as_object() {
                    let t = inner
                        .get("tcer")
                        .and_then(|x| x.as_f64())
                        .unwrap_or(baselines.tcer);
                    let c = inner
                        .get("cpe")
                        .and_then(|x| x.as_f64())
                        .unwrap_or(baselines.cpe);
                    map.insert(k.clone(), BaselinePair { tcer: t, cpe: c });
                }
            }
        }
        map
    };

    let baselines_per_source = parse_override_map("baselines_per_source");
    let baselines_per_project = parse_override_map("baselines_per_project");
    let chr_weight = root
        .get("chr_weight")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.5);

    let sm = &root["score_model"];
    let w = &sm["weights"];
    let score_weights = (
        w["output"].as_f64().unwrap_or(0.5),
        w["cost"].as_f64().unwrap_or(0.3),
        w["quality"].as_f64().unwrap_or(0.2),
    );
    let shrink_k = sm["shrink_k"].as_f64().unwrap_or(200.0);
    let qw = &sm["quality_weights"];
    let quality_weights = (
        qw["low_rework"].as_f64().unwrap_or(0.4),
        qw["low_tool_error"].as_f64().unwrap_or(0.35),
        qw["read_before_write"].as_f64().unwrap_or(0.25),
    );

    let mut score_tier_bands = Vec::new();
    if let Some(bands) = root
        .get("score_tiers")
        .and_then(|st| st.get("bands"))
        .and_then(|b| b.as_array())
    {
        for item in bands {
            if let Some(arr) = item.as_array() {
                if arr.len() == 2 {
                    if let (Some(name), Some(lo)) = (arr[0].as_str(), arr[1].as_f64()) {
                        score_tier_bands.push((name.to_string(), lo));
                    }
                }
            }
        }
    }

    let mut infer_thresholds = default_infer_thresholds();
    if let Some(ti) = root.get("task_inference").and_then(|v| v.as_object()) {
        for (k, val) in ti {
            if infer_thresholds.contains_key(k) {
                if let Some(f) = val.as_f64() {
                    infer_thresholds.insert(k.clone(), f);
                }
            }
        }
    }

    CompositeState {
        task_categories,
        baselines,
        baselines_per_source,
        baselines_per_project,
        chr_weight,
        score_weights,
        shrink_k,
        quality_weights,
        score_tier_bands,
        infer_thresholds,
    }
}

static COMPOSITE_STATE: Lazy<RwLock<CompositeState>> =
    Lazy::new(|| RwLock::new(parse_composite_json(RAW_COMPOSITE_JSON)));

pub fn tcer_baseline() -> f64 {
    COMPOSITE_STATE.read().unwrap().baselines.tcer
}

pub fn cpe_baseline() -> f64 {
    COMPOSITE_STATE.read().unwrap().baselines.cpe
}

pub fn resolve_baselines(project_uid: Option<&str>, source: Option<&str>) -> BaselinePair {
    let st = COMPOSITE_STATE.read().unwrap();
    let mut out = st.baselines;
    if let Some(src) = source {
        if !src.is_empty() {
            if let Some(&ps) = st.baselines_per_source.get(src) {
                out = ps;
            }
        }
    }
    if let Some(uid) = project_uid {
        if !uid.is_empty() {
            if let Some(&pp) = st.baselines_per_project.get(uid) {
                out = pp;
            }
        }
    }
    out
}

pub fn is_auto_task_type(task_type: Option<&str>) -> bool {
    let Some(t) = task_type else {
        return false;
    };
    matches!(t.trim().to_lowercase().as_str(), "auto" | "自动")
}

fn map_alias(task_type: &str) -> &str {
    match task_type {
        "feature" => "code_creation",
        other => other,
    }
}

pub fn coerce_task_type(task_type: Option<&str>) -> Option<String> {
    let raw = task_type?;
    let candidate = map_alias(raw);
    let st = COMPOSITE_STATE.read().unwrap();
    if st.task_categories.iter().any(|c| c.key == candidate) {
        Some(candidate.to_string())
    } else {
        None
    }
}

pub fn resolve_task_type(task_type: Option<&str>) -> String {
    if let Some(t) = task_type {
        if !t.is_empty() {
            if let Some(coerced) = coerce_task_type(Some(t)) {
                return coerced;
            }
        }
    }
    let st = COMPOSITE_STATE.read().unwrap();
    if st
        .task_categories
        .iter()
        .any(|c| c.key == DEFAULT_TASK_TYPE)
    {
        DEFAULT_TASK_TYPE.to_string()
    } else {
        st.task_categories
            .first()
            .map(|c| c.key.clone())
            .unwrap_or_else(|| DEFAULT_TASK_TYPE.to_string())
    }
}

pub fn get_task_ttaf(task_type: Option<&str>) -> Option<f64> {
    let key = coerce_task_type(task_type)?;
    let st = COMPOSITE_STATE.read().unwrap();
    st.task_categories
        .iter()
        .find(|c| c.key == key)
        .map(|c| c.ttaf)
}

#[derive(Debug, Default, Clone)]
pub struct TaskInferInput {
    pub net_loc: Option<i64>,
    pub total_tokens: i64,
    pub exploration_ratio: Option<f64>,
    pub edit_ratio: Option<f64>,
    pub read_write_ratio: Option<f64>,
    pub test_net_loc: Option<i64>,
    pub doc_net_loc: Option<i64>,
    pub tool_error_rate: Option<f64>,
    pub bash_ratio: Option<f64>,
    pub web_search_count: Option<i64>,
}

pub fn infer_task_type(inp: &TaskInferInput) -> String {
    let st = COMPOSITE_STATE.read().unwrap();
    let th = &st.infer_thresholds;
    let total = inp.total_tokens.max(0);

    let mut scores: [(&str, f64); 3] = [
        ("code_creation", 0.0),
        ("code_maintenance", 0.0),
        ("non_coding", 0.0),
    ];
    let add_score = |scores: &mut [(&str, f64); 3], k: &str, delta: f64| {
        for (name, v) in scores.iter_mut() {
            if *name == k {
                *v += delta;
                break;
            }
        }
    };

    if let Some(net) = inp.net_loc {
        let tcer_like = if total > 0 {
            (net as f64) / ((total as f64) / 1_000_000.0)
        } else if net > 0 {
            f64::INFINITY
        } else {
            0.0
        };
        if net <= 0 {
            add_score(&mut scores, "non_coding", 3.0);
        } else if tcer_like < th["tcer_low"] {
            add_score(&mut scores, "non_coding", 1.0);
            add_score(&mut scores, "code_maintenance", 2.0);
        } else if tcer_like < th["tcer_creation"] {
            add_score(&mut scores, "code_maintenance", 1.5);
            add_score(&mut scores, "code_creation", 1.0);
        } else {
            add_score(&mut scores, "code_creation", 3.0);
        }
    }

    if let Some(exp) = inp.exploration_ratio {
        if exp >= th["exp_high"] {
            add_score(&mut scores, "non_coding", 2.0);
            add_score(&mut scores, "code_maintenance", 1.0);
        } else if exp >= th["exp_mid"] {
            add_score(&mut scores, "code_maintenance", 2.0);
        } else {
            add_score(&mut scores, "code_creation", 1.0);
        }
    }

    if let Some(edit) = inp.edit_ratio {
        if edit >= th["edit_maint"] {
            add_score(&mut scores, "code_maintenance", 2.0);
        } else if edit <= th["edit_write_heavy"] {
            add_score(&mut scores, "code_creation", 1.5);
        }
    }

    if let Some(rwr) = inp.read_write_ratio {
        if rwr >= th["rwr_noncoding"] {
            add_score(&mut scores, "non_coding", 2.0);
        } else if rwr >= th["rwr_maint"] {
            add_score(&mut scores, "code_maintenance", 1.0);
        } else if rwr < 1.0 {
            add_score(&mut scores, "code_creation", 0.5);
        }
    }

    if let Some(net) = inp.net_loc {
        if net > 0 {
            if let Some(doc_net) = inp.doc_net_loc {
                if (doc_net as f64) / (net as f64) >= th["doc_share_noncoding"] {
                    add_score(&mut scores, "non_coding", 2.5);
                }
            }
            if let Some(test_net) = inp.test_net_loc {
                if (test_net as f64) / (net as f64) >= th["test_share_maint"] {
                    add_score(&mut scores, "code_maintenance", 1.0);
                }
            }
        }
    }

    if let Some(err) = inp.tool_error_rate {
        if err >= th["err_rate_maint"] {
            add_score(&mut scores, "code_maintenance", 1.0);
        }
    }
    if let Some(br) = inp.bash_ratio {
        if br >= th["bash_maint"] {
            add_score(&mut scores, "code_maintenance", 1.0);
        }
    }
    if let Some(ws) = inp.web_search_count {
        if (ws as f64) >= th["web_noncoding"] {
            add_score(&mut scores, "non_coding", 1.0);
        }
    }

    // Sort descending by score, breaking ties alphabetically by key (`(-kv[1], kv[0])`)
    scores.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(b.0))
    });

    for (key, _) in scores {
        if st.task_categories.iter().any(|c| c.key == key) {
            return key.to_string();
        }
    }
    DEFAULT_TASK_TYPE.to_string()
}

pub fn infer_task_type_from_usage(
    u: &TokenUsage,
    net_loc: Option<i64>,
    test_net_loc: Option<i64>,
    doc_net_loc: Option<i64>,
) -> String {
    let tm = tool_usage_metrics(u);
    let total_tools: i64 = u.tool_calls.values().sum();
    infer_task_type(&TaskInferInput {
        net_loc,
        total_tokens: u.total(),
        exploration_ratio: tm.exploration_ratio,
        edit_ratio: tm.edit_ratio,
        read_write_ratio: tm.read_write_ratio,
        test_net_loc,
        doc_net_loc,
        tool_error_rate: if total_tools > 0 {
            Some((u.tool_errors as f64) / (total_tools as f64))
        } else {
            None
        },
        bash_ratio: tm.bash_ratio,
        web_search_count: Some(u.web_search_count),
    })
}

pub fn majority_task_type<'a, I>(types: I) -> String
where
    I: IntoIterator<Item = Option<&'a str>>,
{
    let mut counts: HashMap<String, usize> = HashMap::new();
    for t in types {
        if let Some(key) = coerce_task_type(t) {
            *counts.entry(key).or_insert(0) += 1;
        }
    }
    if counts.is_empty() {
        return DEFAULT_TASK_TYPE.to_string();
    }
    let best_n = *counts.values().max().unwrap();
    let st = COMPOSITE_STATE.read().unwrap();
    for key in ["code_creation", "code_maintenance", "non_coding"] {
        if counts.get(key).copied().unwrap_or(0) == best_n
            && st.task_categories.iter().any(|c| c.key == key)
        {
            return key.to_string();
        }
    }
    counts
        .into_iter()
        .max_by_key(|(_, n)| *n)
        .map(|(k, _)| k)
        .unwrap_or_else(|| DEFAULT_TASK_TYPE.to_string())
}

pub fn baseline_eligible_reports<'a>(
    reports: &'a [SessionReport],
    min_net_loc: Option<i64>,
) -> Vec<&'a SessionReport> {
    let floor = min_net_loc.unwrap_or(MIN_BASELINE_NET_LOC).max(0);
    reports
        .iter()
        .filter(|r| {
            r.tcer.is_some() && r.cpe.is_some() && r.net_loc.unwrap_or(0) >= floor
        })
        .collect()
}

fn median_f64(mut vals: Vec<f64>) -> f64 {
    vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mid = vals.len() / 2;
    if vals.len() % 2 == 1 {
        vals[mid]
    } else {
        (vals[mid - 1] + vals[mid]) / 2.0
    }
}

pub fn compute_baselines(
    reports: &[SessionReport],
    min_sessions: Option<usize>,
    min_net_loc: Option<i64>,
    method: &str,
) -> Option<BaselinePair> {
    let need = min_sessions.unwrap_or(MIN_BASELINE_SESSIONS);
    let valid = baseline_eligible_reports(reports, min_net_loc);
    if valid.len() < need || valid.is_empty() {
        return None;
    }
    let tcers: Vec<f64> = valid.iter().filter_map(|r| r.tcer).collect();
    let cpes: Vec<f64> = valid.iter().filter_map(|r| r.cpe).collect();
    if method == "mean" {
        Some(BaselinePair {
            tcer: tcers.iter().sum::<f64>() / (tcers.len() as f64),
            cpe: cpes.iter().sum::<f64>() / (cpes.len() as f64),
        })
    } else {
        Some(BaselinePair {
            tcer: median_f64(tcers),
            cpe: median_f64(cpes),
        })
    }
}

// ============================================================
// Cost & Per-Model Pricing
// ============================================================

fn cost_from_counts(
    input_tokens: i64,
    cache_creation_input_tokens: i64,
    cache_read_input_tokens: i64,
    output_tokens: i64,
    cache_write_1h_tokens: i64,
    r: Rates,
) -> f64 {
    ((input_tokens as f64) * r.input
        + (cache_creation_input_tokens as f64) * r.cache_write
        + (cache_write_1h_tokens as f64) * r.cache_write * CACHE_1H_PREMIUM
        + (cache_read_input_tokens as f64) * r.cache_read
        + (output_tokens as f64) * r.output)
        / 1_000_000.0
}

pub fn cost_from_model_usage(mu: &ModelUsage, r: Rates) -> f64 {
    cost_from_counts(
        mu.input_tokens,
        mu.cache_creation_input_tokens,
        mu.cache_read_input_tokens,
        mu.output_tokens,
        mu.cache_write_1h_tokens,
        r,
    )
}

pub fn cost_by_model(u: &TokenUsage) -> BTreeMap<String, f64> {
    u.per_model
        .iter()
        .map(|(mid, mu)| (mid.clone(), cost_from_model_usage(mu, pricing::resolve(Some(mid)))))
        .collect()
}

pub fn unmatched_pricing_models(u: &TokenUsage) -> Vec<String> {
    pricing::unmatched_models(u.per_model.keys().map(|s| s.as_str()))
}

pub fn cost_usd(u: &TokenUsage, model: Option<&str>) -> f64 {
    let model_key = model.filter(|s| !s.is_empty());
    if model_key.is_none() && !u.per_model.is_empty() {
        return cost_by_model(u).values().sum();
    }
    let rates = if let Some(mk) = model_key {
        pricing::resolve(Some(mk))
    } else if u.models.len() == 1 {
        pricing::resolve(u.models.iter().next().map(|s| s.as_str()))
    } else {
        pricing::default_pricing()
    };
    cost_from_counts(
        u.input_tokens,
        u.cache_creation_input_tokens,
        u.cache_read_input_tokens,
        u.output_tokens,
        u.cache_write_1h_tokens,
        rates,
    )
}

// ============================================================
// Model Comparison (`compare_models`)
// ============================================================

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelComparison {
    pub model_id: String,
    pub display_name: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_creation_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_1h_tokens: i64,
    pub cost: f64,
    pub session_count: i64,
    pub cache_hit_ratio: Option<f64>,
    pub tokens_per_dollar: Option<f64>,
    pub code_per_dollar: Option<f64>,
    pub token_share: f64,
    pub cost_share: f64,
    pub net_loc_per_session: Option<f64>,
    pub tool_error_rate: Option<f64>,
    pub exploration_ratio: Option<f64>,
    pub edit_ratio: Option<f64>,
    pub read_write_ratio: Option<f64>,
    pub churn_ratio: Option<f64>,
    pub read_before_write: Option<f64>,
    pub files_per_session: Option<f64>,
    pub solo_session_count: i64,
    pub mixed_only: bool,
}

impl ModelComparison {
    pub fn total_tokens(&self) -> i64 {
        self.input_tokens
            + self.output_tokens
            + self.cache_creation_tokens
            + self.cache_read_tokens
    }
}

#[derive(Default)]
struct SoloAccum {
    cost: f64,
    read_first_files: i64,
    write_edit_files: i64,
    tool_calls: BTreeMap<String, i64>,
    tool_errors: i64,
    code_added: i64,
    code_deleted: i64,
    code_reworked: i64,
    net_loc: i64,
    files_touched: i64,
}

pub fn compare_models(reports: &[SessionReport]) -> Vec<ModelComparison> {
    let mut order: Vec<String> = Vec::new();
    let mut buckets: HashMap<String, (ModelComparison, SoloAccum)> = HashMap::new();

    for r in reports {
        let u = &r.usage;
        let real_count = u
            .per_model
            .keys()
            .filter(|mid| !SKIP_MODELS.contains(&mid.as_str()))
            .count();
        let is_single_model = real_count == 1;

        for (model_id, mu) in &u.per_model {
            if SKIP_MODELS.contains(&model_id.as_str()) {
                continue;
            }
            if !buckets.contains_key(model_id) {
                order.push(model_id.clone());
                buckets.insert(
                    model_id.clone(),
                    (
                        ModelComparison {
                            model_id: model_id.clone(),
                            display_name: pricing::label(Some(model_id)),
                            ..Default::default()
                        },
                        SoloAccum::default(),
                    ),
                );
            }
            let (mc, solo) = buckets.get_mut(model_id).unwrap();
            mc.input_tokens += mu.input_tokens;
            mc.output_tokens += mu.output_tokens;
            mc.cache_creation_tokens += mu.cache_creation_input_tokens;
            mc.cache_read_tokens += mu.cache_read_input_tokens;
            mc.cache_write_1h_tokens += mu.cache_write_1h_tokens;
            mc.session_count += 1;

            if is_single_model {
                mc.solo_session_count += 1;
                solo.cost += cost_from_model_usage(mu, pricing::resolve(Some(model_id)));
                for (tool, &cnt) in &u.tool_calls {
                    *solo.tool_calls.entry(tool.clone()).or_insert(0) += cnt;
                }
                solo.tool_errors += u.tool_errors;
                solo.code_added += r.code_added.unwrap_or(0);
                solo.code_deleted += r.code_deleted.unwrap_or(0);
                let reworked = r.code_reworked.or(r.code_deleted).unwrap_or(0);
                solo.code_reworked += reworked;
                solo.net_loc += r.net_loc.unwrap_or(0);
                solo.files_touched += r.files_touched;
                let (rf, we) = read_before_write_counts(u);
                solo.read_first_files += rf;
                solo.write_edit_files += we;
            }
        }
    }

    // Disambiguate colliding display names across distinct raw model keys
    let mut by_label: HashMap<String, Vec<String>> = HashMap::new();
    for mid in &order {
        let label = buckets[mid].0.display_name.clone();
        by_label.entry(label).or_default().push(mid.clone());
    }
    for (label, mids) in by_label {
        if mids.len() > 1 {
            for mid in mids {
                buckets.get_mut(&mid).unwrap().0.display_name = format!("{label}（{mid}）");
            }
        }
    }

    let grand_tokens: i64 = order.iter().map(|m| buckets[m].0.total_tokens()).sum();
    let mut grand_cost = 0.0f64;

    for mid in &order {
        let (mc, solo) = buckets.get_mut(mid).unwrap();
        mc.cost = cost_from_counts(
            mc.input_tokens,
            mc.cache_creation_tokens,
            mc.cache_read_tokens,
            mc.output_tokens,
            mc.cache_write_1h_tokens,
            pricing::resolve(Some(&mc.model_id)),
        );
        grand_cost += mc.cost;
        let total_input = mc.input_tokens + mc.cache_creation_tokens + mc.cache_read_tokens;
        mc.cache_hit_ratio = if total_input > 0 {
            Some((mc.cache_read_tokens as f64) / (total_input as f64))
        } else {
            None
        };
        let tot = mc.total_tokens();
        mc.tokens_per_dollar = if mc.cost > 0.0 {
            Some((tot as f64) / mc.cost)
        } else {
            None
        };
        mc.token_share = if grand_tokens > 0 {
            (tot as f64) / (grand_tokens as f64) * 100.0
        } else {
            0.0
        };
        mc.mixed_only = mc.session_count > 0 && mc.solo_session_count == 0;

        if mc.solo_session_count > 0 {
            mc.code_per_dollar = if solo.cost > 0.0 {
                Some((solo.net_loc as f64) / solo.cost)
            } else {
                None
            };
            mc.net_loc_per_session = Some((solo.net_loc as f64) / (mc.solo_session_count as f64));
            let total_tools: i64 = solo.tool_calls.values().sum();
            if total_tools > 0 {
                let mut fake = TokenUsage::default();
                fake.tool_calls = solo.tool_calls.clone();
                let tm = tool_usage_metrics(&fake);
                mc.exploration_ratio = tm.exploration_ratio;
                let edit = solo.tool_calls.get("Edit").copied().unwrap_or(0)
                    + solo.tool_calls.get("MultiEdit").copied().unwrap_or(0);
                let edit_write = edit + solo.tool_calls.get("Write").copied().unwrap_or(0);
                mc.edit_ratio = if edit_write > 0 {
                    Some((edit as f64) / (edit_write as f64))
                } else {
                    None
                };
                mc.read_write_ratio = tm.read_write_ratio;
                mc.tool_error_rate = Some((solo.tool_errors as f64) / (total_tools as f64));
            }
            mc.churn_ratio = if solo.code_added > 0 {
                Some((solo.code_reworked as f64) / (solo.code_added as f64))
            } else {
                None
            };
            mc.read_before_write = if solo.write_edit_files > 0 {
                Some((solo.read_first_files as f64) / (solo.write_edit_files as f64))
            } else {
                None
            };
            mc.files_per_session =
                Some((solo.files_touched as f64) / (mc.solo_session_count as f64));
        }
    }

    let mut out: Vec<ModelComparison> = order
        .into_iter()
        .map(|mid| {
            let mut mc = buckets.remove(&mid).unwrap().0;
            mc.cost_share = if grand_cost > 0.0 {
                mc.cost / grand_cost * 100.0
            } else {
                0.0
            };
            mc
        })
        .collect();

    // Stable sort descending by total_tokens (matches Python Timsort)
    out.sort_by(|a, b| b.total_tokens().cmp(&a.total_tokens()));
    out
}

// ============================================================
// Timing, Tool Usage, Context & Behavioral Metrics
// ============================================================

pub fn avg_request_latency_ms(u: &TokenUsage) -> Option<f64> {
    let mut sum = 0i64;
    let mut cnt = 0usize;
    for t in &u.turn_stats {
        if let Some(d) = t.duration_ms {
            if d != 0 {
                sum += d;
                cnt += 1;
            }
        }
    }
    if cnt == 0 {
        None
    } else {
        Some((sum as f64) / (cnt as f64))
    }
}

fn tool_leaf(name: &str) -> String {
    if name.is_empty() {
        return String::new();
    }
    if name.starts_with("mcp__") {
        name.rsplit_once("__")
            .map(|(_, r)| r)
            .unwrap_or(name)
            .to_lowercase()
    } else {
        name.to_lowercase()
    }
}

fn leaf_has_keyword(leaf: &str, key: &str) -> bool {
    if leaf.is_empty() || key.is_empty() {
        return false;
    }
    if leaf == key {
        return true;
    }
    leaf.split(['_', '-']).any(|seg| seg == key)
}

pub fn is_code_search_tool(name: &str) -> bool {
    if matches!(name, "Grep" | "Glob") {
        return true;
    }
    if CANONICAL_TOOLS_SET.contains(name) {
        return false;
    }
    let leaf = tool_leaf(name);
    ["search", "grep", "find", "query", "map"]
        .iter()
        .any(|k| leaf_has_keyword(&leaf, k))
}

#[derive(Debug, Clone, Default)]
pub struct RetryLoopMetrics {
    pub count: i64,
    pub max_len: i64,
    pub details: Option<BTreeMap<String, i64>>,
    pub spans: Vec<(i64, i64)>,
}

pub fn retry_loop_metrics(u: &TokenUsage, min_run: i64) -> RetryLoopMetrics {
    let mut loops = 0i64;
    let mut max_len = 0i64;
    let mut details: BTreeMap<String, i64> = BTreeMap::new();
    let mut spans: Vec<(i64, i64)> = Vec::new();
    let mut run_key: Option<(&str, &str)> = None;
    let mut run_len = 0i64;
    let mut run_start_turn = 0i64;
    let mut run_end_turn = 0i64;

    let flush = |run_key: Option<(&str, &str)>,
                 run_len: i64,
                 run_start_turn: i64,
                 run_end_turn: i64,
                 loops: &mut i64,
                 max_len: &mut i64,
                 details: &mut BTreeMap<String, i64>,
                 spans: &mut Vec<(i64, i64)>| {
        if let Some((tool, path)) = run_key {
            if run_len >= min_run {
                *loops += 1;
                let label = format!("{tool}:{path}");
                let entry = details.entry(label).or_insert(0);
                *entry = (*entry).max(run_len);
                *max_len = (*max_len).max(run_len);
                spans.push((run_start_turn, run_end_turn));
            }
        }
    };

    for op in &u.tool_ops {
        let key = if !op.path.is_empty() {
            Some((op.tool.as_str(), op.path.as_str()))
        } else {
            None
        };
        if key.is_some() && key == run_key {
            run_len += 1;
            run_end_turn = op.turn;
            continue;
        }
        flush(
            run_key,
            run_len,
            run_start_turn,
            run_end_turn,
            &mut loops,
            &mut max_len,
            &mut details,
            &mut spans,
        );
        run_key = key;
        run_len = if key.is_some() { 1 } else { 0 };
        run_start_turn = op.turn;
        run_end_turn = op.turn;
    }
    flush(
        run_key,
        run_len,
        run_start_turn,
        run_end_turn,
        &mut loops,
        &mut max_len,
        &mut details,
        &mut spans,
    );

    RetryLoopMetrics {
        count: loops,
        max_len,
        details: if details.is_empty() {
            None
        } else {
            Some(details)
        },
        spans,
    }
}

#[derive(Debug, Clone, Default)]
pub struct TurnCostAnalysis {
    pub max_turn_cost: Option<f64>,
    pub max_turn_share: Option<f64>,
    pub spike_turn: Option<i64>,
    pub cache_invalidation_events: i64,
    pub turn_costs: Vec<(i64, f64)>,
    pub cache_invalidation_turns: Vec<i64>,
}

pub fn turn_cost_analysis(u: &TokenUsage) -> TurnCostAnalysis {
    let stats = &u.turn_stats;
    if stats.is_empty() {
        return TurnCostAnalysis::default();
    }
    let mut rate_cache: HashMap<&str, Rates> = HashMap::new();
    let mut costs: Vec<f64> = Vec::with_capacity(stats.len());

    for t in stats {
        let key = t.model.as_str();
        let r = *rate_cache.entry(key).or_insert_with(|| {
            if key.is_empty() {
                pricing::default_pricing()
            } else {
                pricing::resolve(Some(key))
            }
        });
        let c = (t.input_tokens as f64) * r.input / 1e6
            + (t.cache_write as f64) * r.cache_write / 1e6
            + (t.cache_read as f64) * r.cache_read / 1e6
            + (t.output_tokens as f64) * r.output / 1e6;
        costs.push(c);
    }

    let total: f64 = costs.iter().sum();
    if total <= 0.0 {
        return TurnCostAnalysis::default();
    }

    // First index wins on tie (matching Python `max(range(len(costs)), key=...)`)
    let mut best_idx = 0usize;
    for i in 1..costs.len() {
        if costs[i] > costs[best_idx] {
            best_idx = i;
        }
    }

    let mut events = 0i64;
    let mut inv_turns = Vec::new();
    for i in 1..stats.len() {
        let prev = &stats[i - 1];
        let cur = &stats[i];
        if cur.cache_write > prev.cache_write * 2
            && cur.cache_write >= 2000
            && cur.cache_read < prev.cache_read
        {
            events += 1;
            inv_turns.push(cur.turn);
        }
    }

    TurnCostAnalysis {
        max_turn_cost: Some(costs[best_idx]),
        max_turn_share: Some(costs[best_idx] / total),
        spike_turn: Some(stats[best_idx].turn),
        cache_invalidation_events: events,
        turn_costs: stats.iter().zip(costs).map(|(t, c)| (t.turn, c)).collect(),
        cache_invalidation_turns: inv_turns,
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ActivityMetrics {
    pub ai_active_ratio: Option<f64>,
    pub user_gap_median_min: Option<f64>,
}

pub fn activity_metrics(u: &TokenUsage) -> ActivityMetrics {
    let total_ms = u.session_duration_ms.unwrap_or(0);
    let dur: i64 = u
        .turn_stats
        .iter()
        .filter_map(|t| t.duration_ms.filter(|&d| d != 0))
        .sum();
    let ai_active_ratio = if dur > 0 && total_ms > 0 {
        Some(((dur as f64) / (total_ms as f64)).min(1.0))
    } else {
        None
    };

    let mut gaps: Vec<i64> = Vec::new();
    let mut ts_prev: Option<i64> = None;
    for t in &u.turn_stats {
        let Some(ts) = t.ts else {
            continue;
        };
        if let Some(prev) = ts_prev {
            let g = ts - prev;
            if (60_000..=30 * 60_000).contains(&g) {
                gaps.push(g);
            }
        }
        ts_prev = Some(ts);
    }

    let user_gap_median_min = if !gaps.is_empty() {
        gaps.sort_unstable();
        let mid = gaps.len() / 2;
        let med = if gaps.len() % 2 == 1 {
            gaps[mid] as f64
        } else {
            ((gaps[mid - 1] + gaps[mid]) as f64) / 2.0
        };
        Some(med / 60_000.0)
    } else {
        None
    };

    ActivityMetrics {
        ai_active_ratio,
        user_gap_median_min,
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SegmentStat {
    pub tokens: i64,
    pub added: i64,
    pub deleted: i64,
    pub compactions: i64,
    pub tcer: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SegmentMetrics {
    pub segments: Vec<SegmentStat>,
    pub decay_ratio: Option<f64>,
}

pub fn segment_metrics(u: &TokenUsage, n_segments: usize) -> SegmentMetrics {
    let n_seg = n_segments.max(1);
    let mut segs = vec![SegmentStat::default(); n_seg];
    let stats = &u.turn_stats;
    if stats.is_empty() {
        return SegmentMetrics {
            segments: segs,
            decay_ratio: None,
        };
    }

    let n = stats.len();
    let bounds: Vec<(usize, usize)> = (0..n_seg)
        .map(|i| (i * n / n_seg, (i + 1) * n / n_seg))
        .collect();

    let mut turn_to_seg: HashMap<i64, usize> = HashMap::new();
    for (i, &(lo, hi)) in bounds.iter().enumerate() {
        for t in &stats[lo..hi] {
            turn_to_seg.insert(t.turn, i);
        }
    }
    let seg_first_turn: Vec<Option<i64>> = bounds
        .iter()
        .map(|&(lo, _)| stats.get(lo).map(|t| t.turn))
        .collect();

    let seg_of_turn = |turn: i64| -> usize {
        if let Some(&s) = turn_to_seg.get(&turn) {
            return s;
        }
        for i in (0..n_seg).rev() {
            if let Some(ft) = seg_first_turn[i] {
                if turn >= ft {
                    return i;
                }
            }
        }
        0
    };

    let mut loc_by_turn: BTreeMap<i64, (i64, i64)> = BTreeMap::new();
    for &(turn, a, d) in &u.turn_net_locs {
        let entry = loc_by_turn.entry(turn).or_insert((0, 0));
        entry.0 += a;
        entry.1 += d;
    }

    for (i, &(lo, hi)) in bounds.iter().enumerate() {
        for t in &stats[lo..hi] {
            segs[i].tokens += t.input_tokens + t.cache_write + t.cache_read + t.output_tokens;
        }
    }

    for (turn, (a, d)) in loc_by_turn {
        let s = &mut segs[seg_of_turn(turn)];
        s.added += a;
        s.deleted += d;
    }

    let has_turn_locs = !u.turn_net_locs.is_empty();
    for seg in &mut segs {
        let mt = (seg.tokens as f64) / 1e6;
        let net = seg.added - seg.deleted;
        seg.tcer = if mt > 0.0 && has_turn_locs {
            Some((net as f64) / mt)
        } else {
            None
        };
    }

    for &ct in &u.compaction_turns {
        segs[seg_of_turn(ct)].compactions += 1;
    }

    let decay_ratio = match (segs.first().and_then(|s| s.tcer), segs.last().and_then(|s| s.tcer)) {
        (Some(first), Some(last)) if first > 0.0 => Some(last / first),
        _ => None,
    };

    SegmentMetrics {
        segments: segs,
        decay_ratio,
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ToolUsageMetrics {
    pub read_write_ratio: Option<f64>,
    pub edit_ratio: Option<f64>,
    pub exploration_ratio: Option<f64>,
    pub bash_ratio: Option<f64>,
    pub bash_like: i64,
    pub explore_count: i64,
}

pub fn tool_usage_metrics(u: &TokenUsage) -> ToolUsageMetrics {
    let mut read = u.tool_calls.get("Read").copied().unwrap_or(0);
    let write = u.tool_calls.get("Write").copied().unwrap_or(0);
    let edit = u.tool_calls.get("Edit").copied().unwrap_or(0)
        + u.tool_calls.get("MultiEdit").copied().unwrap_or(0);
    let bash = u.tool_calls.get("Bash").copied().unwrap_or(0)
        + u.tool_calls.get("PowerShell").copied().unwrap_or(0);
    let mut grep = u.tool_calls.get("Grep").copied().unwrap_or(0);
    let glob = u.tool_calls.get("Glob").copied().unwrap_or(0);
    let web = u.tool_calls.get("WebSearch").copied().unwrap_or(0)
        + u.tool_calls.get("WebFetch").copied().unwrap_or(0);

    for (name, &cnt) in &u.tool_calls {
        if CANONICAL_TOOLS_SET.contains(name.as_str()) {
            continue;
        }
        let leaf = tool_leaf(name);
        if leaf.is_empty() {
            continue;
        }
        if ["search", "grep", "find", "query", "map"]
            .iter()
            .any(|k| leaf_has_keyword(&leaf, k))
        {
            grep += cnt;
        } else if ["scrape", "fetch", "extract", "read", "get", "crawl"]
            .iter()
            .any(|k| leaf_has_keyword(&leaf, k))
        {
            read += cnt;
        }
    }

    let total_tools: i64 = u.tool_calls.values().sum();
    let explore = grep + glob + web;
    let we = write + edit;

    ToolUsageMetrics {
        read_write_ratio: if we != 0 {
            Some((read as f64) / (we as f64))
        } else {
            None
        },
        edit_ratio: if we != 0 {
            Some((edit as f64) / (we as f64))
        } else {
            None
        },
        exploration_ratio: if total_tools != 0 {
            Some((explore as f64) / (total_tools as f64))
        } else {
            None
        },
        bash_ratio: if total_tools != 0 {
            Some((bash as f64) / (total_tools as f64))
        } else {
            None
        },
        bash_like: bash,
        explore_count: explore,
    }
}

pub fn cache_efficiency(u: &TokenUsage) -> Option<f64> {
    let cw = u.cache_creation_input_tokens;
    if cw != 0 {
        Some((u.cache_read_input_tokens as f64) / (cw as f64))
    } else {
        None
    }
}

pub fn output_tps(u: &TokenUsage) -> Option<f64> {
    let mut out = 0i64;
    let mut ms = 0i64;
    for t in &u.turn_stats {
        if let Some(d) = t.duration_ms {
            if d > 0 {
                out += t.output_tokens;
                ms += d;
            }
        }
    }
    if ms <= 0 || out <= 0 {
        None
    } else {
        Some((out as f64) / ((ms as f64) / 1000.0))
    }
}

pub fn est_output_tps(u: &TokenUsage) -> Option<f64> {
    if u.est_gen_duration_ms <= 0 || u.est_gen_output_tokens <= 0 {
        None
    } else {
        Some((u.est_gen_output_tokens as f64) / ((u.est_gen_duration_ms as f64) / 1000.0))
    }
}

pub fn ttft_primary_sec(u: &TokenUsage) -> Option<f64> {
    if !u.ttft_ms_samples.is_empty() {
        let mut s = u.ttft_ms_samples.clone();
        s.sort_unstable();
        let mid = s.len() / 2;
        let med = if s.len() % 2 == 1 {
            s[mid] as f64
        } else {
            ((s[mid - 1] + s[mid]) as f64) / 2.0
        };
        return Some(med / 1000.0);
    }
    u.time_to_first_token_ms
        .filter(|&v| v != 0)
        .map(|v| (v as f64) / 1000.0)
}

fn read_before_write_counts(u: &TokenUsage) -> (i64, i64) {
    let mut file_ops: HashMap<&str, Vec<&str>> = HashMap::new();
    for op in &u.tool_ops {
        if !op.path.is_empty() {
            file_ops
                .entry(op.path.as_str())
                .or_default()
                .push(op.tool.as_str());
        }
    }
    let mut write_edit_files = 0i64;
    let mut read_first_files = 0i64;
    for ops in file_ops.values() {
        let mut has_prior_read = false;
        for &tool in ops {
            if tool == "Read" {
                has_prior_read = true;
            } else if matches!(tool, "Write" | "Edit" | "MultiEdit") {
                write_edit_files += 1;
                if has_prior_read {
                    read_first_files += 1;
                }
                break;
            }
        }
    }
    (read_first_files, write_edit_files)
}

#[derive(Debug, Clone, Copy, Default)]
pub struct FileQualityMetrics {
    pub search_edit_ratio: Option<f64>,
    pub read_before_write: Option<f64>,
    pub edit_verify_ratio: Option<f64>,
    pub first_edit_turn: Option<i64>,
}

pub fn file_quality_metrics(u: &TokenUsage) -> FileQualityMetrics {
    const WINDOW: i64 = 3;
    let is_we = |t: &str| matches!(t, "Write" | "Edit" | "MultiEdit");

    let (read_first_files, write_edit_files) = read_before_write_counts(u);
    let read_before_write = if write_edit_files != 0 {
        Some((read_first_files as f64) / (write_edit_files as f64))
    } else {
        None
    };

    let followed_within = |turn: i64, sorted_turns: &[i64]| -> bool {
        let idx = sorted_turns.partition_point(|&x| x <= turn);
        idx < sorted_turns.len() && sorted_turns[idx] <= turn + WINDOW
    };

    let edit_turns: Vec<i64> = u
        .tool_ops
        .iter()
        .filter(|op| is_we(&op.tool))
        .map(|op| op.turn)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let mut searches = 0i64;
    let mut searches_with_edit = 0i64;
    for op in &u.tool_ops {
        if !is_code_search_tool(&op.tool) {
            continue;
        }
        searches += 1;
        if followed_within(op.turn, &edit_turns) {
            searches_with_edit += 1;
        }
    }
    let search_edit_ratio = if searches != 0 {
        Some((searches_with_edit as f64) / (searches as f64))
    } else {
        None
    };

    let verify_turns: Vec<i64> = u
        .tool_ops
        .iter()
        .filter(|op| matches!(op.tool.as_str(), "Bash" | "PowerShell"))
        .map(|op| op.turn)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let mut edits = 0i64;
    let mut edits_with_verify = 0i64;
    for op in &u.tool_ops {
        if !is_we(&op.tool) {
            continue;
        }
        edits += 1;
        if followed_within(op.turn, &verify_turns) {
            edits_with_verify += 1;
        }
    }
    let edit_verify_ratio = if edits != 0 {
        Some((edits_with_verify as f64) / (edits as f64))
    } else {
        None
    };

    let first_edit_turn = edit_turns.first().map(|&t| t + 1);

    FileQualityMetrics {
        search_edit_ratio,
        read_before_write,
        edit_verify_ratio,
        first_edit_turn,
    }
}

// ============================================================
// Composite Layer & Efficiency Score v2 (preserved for CSV/Upload/Server)
// ============================================================

pub fn caf(u: &TokenUsage) -> Option<f64> {
    let denom = u.input_tokens + u.cache_creation_input_tokens;
    if denom != 0 {
        Some((u.total_input() as f64) / (denom as f64))
    } else {
        None
    }
}

pub fn normalized_tcer(tcer: Option<f64>, task_type: Option<&str>) -> Option<f64> {
    let t = tcer?;
    let factor = get_task_ttaf(task_type)?;
    if factor == 0.0 {
        None
    } else {
        Some(t / factor)
    }
}

pub fn churn_ratio(added: Option<i64>, reworked: Option<i64>) -> Option<f64> {
    let a = added?;
    if a == 0 {
        return None;
    }
    let r = reworked?;
    Some((r as f64) / (a as f64))
}

fn half_sat(x: Option<f64>, baseline: f64) -> Option<f64> {
    let v = x?;
    if baseline <= 0.0 {
        return None;
    }
    let clamped = v.max(0.0);
    Some(clamped / (clamped + baseline))
}

pub fn output_axis(ntcer: Option<f64>, baseline: Option<f64>) -> Option<f64> {
    let b = baseline.unwrap_or_else(tcer_baseline);
    half_sat(ntcer, b)
}

pub fn cost_axis(cpe: Option<f64>, baseline: Option<f64>) -> Option<f64> {
    let b = baseline.unwrap_or_else(cpe_baseline);
    let c = cpe?;
    if c < 0.0 || b <= 0.0 {
        return None;
    }
    Some(b / (c + b))
}

pub fn quality_axis(
    churn_ratio_: Option<f64>,
    tool_error_rate: Option<f64>,
    read_before_write: Option<f64>,
) -> Option<f64> {
    let (w_rework, w_err, w_rbw) = COMPOSITE_STATE.read().unwrap().quality_weights;
    let mut parts: Vec<(f64, f64)> = Vec::with_capacity(3);
    if let Some(ch) = churn_ratio_ {
        parts.push((w_rework, 1.0 - ch.clamp(0.0, 1.0)));
    }
    if let Some(er) = tool_error_rate {
        parts.push((w_err, 1.0 - er.clamp(0.0, 1.0)));
    }
    if let Some(rbw) = read_before_write {
        parts.push((w_rbw, rbw.clamp(0.0, 1.0)));
    }
    if parts.is_empty() {
        return None;
    }
    let wsum: f64 = parts.iter().map(|(w, _)| *w).sum();
    if wsum == 0.0 {
        None
    } else {
        Some(parts.iter().map(|(w, v)| w * v).sum::<f64>() / wsum)
    }
}

fn shrink(axis: Option<f64>, evidence: Option<i64>, shrink_k: f64) -> Option<f64> {
    let a = axis?;
    let m = (evidence.unwrap_or(0) as f64).max(0.0);
    let w = if m + shrink_k > 0.0 {
        m / (m + shrink_k)
    } else {
        0.0
    };
    Some(0.5 + w * (a - 0.5))
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ScoreAxes {
    pub output: Option<f64>,
    pub cost: Option<f64>,
    pub quality: Option<f64>,
}

pub fn score_axes(
    ntcer: Option<f64>,
    cpe: Option<f64>,
    churn_ratio_: Option<f64>,
    tool_error_rate: Option<f64>,
    read_before_write: Option<f64>,
    net_loc: Option<i64>,
    tcer_bl: Option<f64>,
    cpe_bl: Option<f64>,
) -> ScoreAxes {
    let Some(nl) = net_loc else {
        return ScoreAxes::default();
    };
    if nl <= 0 {
        return ScoreAxes::default();
    }
    let shrink_k = COMPOSITE_STATE.read().unwrap().shrink_k;
    ScoreAxes {
        output: shrink(output_axis(ntcer, tcer_bl), Some(nl), shrink_k),
        cost: shrink(cost_axis(cpe, cpe_bl), Some(nl), shrink_k),
        quality: shrink(
            quality_axis(churn_ratio_, tool_error_rate, read_before_write),
            Some(nl),
            shrink_k,
        ),
    }
}

pub fn efficiency_score(
    ntcer: Option<f64>,
    cpe: Option<f64>,
    churn_ratio_: Option<f64>,
    tool_error_rate: Option<f64>,
    read_before_write: Option<f64>,
    net_loc: Option<i64>,
    tcer_bl: Option<f64>,
    cpe_bl: Option<f64>,
) -> Option<f64> {
    let axes = score_axes(
        ntcer,
        cpe,
        churn_ratio_,
        tool_error_rate,
        read_before_write,
        net_loc,
        tcer_bl,
        cpe_bl,
    );
    let out_v = axes.output?;
    let (w_out, w_cost, w_qual) = COMPOSITE_STATE.read().unwrap().score_weights;
    let mut wsum = w_out;
    let mut acc = w_out * out_v;
    if let Some(c) = axes.cost {
        wsum += w_cost;
        acc += w_cost * c;
    }
    if let Some(q) = axes.quality {
        wsum += w_qual;
        acc += w_qual * q;
    }
    if wsum <= 0.0 {
        return None;
    }
    let blended = acc / wsum;
    Some(round_py(100.0 * blended, 2))
}

pub fn score_tier_bands() -> Vec<(String, f64)> {
    COMPOSITE_STATE.read().unwrap().score_tier_bands.clone()
}

pub fn tier(score: Option<f64>) -> Option<String> {
    let s = score?;
    let st = COMPOSITE_STATE.read().unwrap();
    let bands = &st.score_tier_bands;
    if bands.is_empty() {
        return None;
    }
    if s > bands[0].1 {
        return Some(bands[0].0.clone());
    }
    for (label, lo) in &bands[1..] {
        if s >= *lo {
            return Some(label.clone());
        }
    }
    Some(bands.last().unwrap().0.clone())
}

#[derive(Debug, Default, Clone)]
pub struct ComputeOptions {
    pub task_type: Option<String>,
    pub code_added: Option<i64>,
    pub code_deleted: Option<i64>,
    pub code_reworked: Option<i64>,
    pub high_churn_files: i64,
    pub test_net_loc: Option<i64>,
    pub doc_net_loc: Option<i64>,
    pub tcer_baseline: Option<f64>,
    pub cpe_baseline: Option<f64>,
}

pub fn compute(
    meta: SessionMeta,
    u: TokenUsage,
    net_loc: Option<i64>,
    opts: &ComputeOptions,
) -> SessionReport {
    let total_input = u.total_input();
    let total = u.total();

    let chr = if total_input != 0 {
        Some((u.cache_read_input_tokens as f64) / (total_input as f64))
    } else {
        None
    };
    let io_ratio = if u.output_tokens != 0 {
        Some((total_input as f64) / (u.output_tokens as f64))
    } else {
        None
    };
    let cost = cost_usd(&u, None);
    let cost_per_mt = if total != 0 {
        Some(cost / ((total as f64) / 1_000_000.0))
    } else {
        None
    };

    let mut tcer: Option<f64> = None;
    let mut cpe: Option<f64> = None;
    if let Some(nl) = net_loc {
        if total != 0 {
            let total_mt = (total as f64) / 1_000_000.0;
            if total_mt != 0.0 {
                tcer = Some((nl as f64) / total_mt);
            }
            if nl > 0 {
                cpe = Some(cost / (nl as f64) * 1000.0);
            }
        }
    }

    let task_type = coerce_task_type(opts.task_type.as_deref());
    let task_category = task_type.clone();
    let ttaf_value = get_task_ttaf(task_type.as_deref());

    let caf_ = caf(&u);
    let ta = normalized_tcer(tcer, task_type.as_deref());

    let dur_ok = matches!(meta.source.as_str(), "omp" | "pi");
    let avg_turn_lat = if dur_ok {
        avg_request_latency_ms(&u)
    } else {
        None
    };
    let session_dur_min = u
        .session_duration_ms
        .filter(|&d| d != 0)
        .map(|d| (d as f64) / 60_000.0);
    let active_dur_min = if dur_ok {
        u.active_duration_ms()
            .filter(|&d| d != 0)
            .map(|d| (d as f64) / 60_000.0)
    } else {
        None
    };

    let tool_m = tool_usage_metrics(&u);
    let cache_eff = cache_efficiency(&u);
    let cache_wr = if total_input != 0 {
        Some((u.cache_creation_input_tokens as f64) / (total_input as f64))
    } else {
        None
    };
    let non_cached = if total_input != 0 {
        Some((u.input_tokens as f64) / (total_input as f64))
    } else {
        None
    };

    let test_ratio = match (net_loc, opts.test_net_loc) {
        (Some(nl), Some(tnl)) if nl > 0 => Some((tnl as f64) / (nl as f64)),
        _ => None,
    };
    let doc_ratio = match (net_loc, opts.doc_net_loc) {
        (Some(nl), Some(dnl)) if nl > 0 => Some((dnl as f64) / (nl as f64)),
        _ => None,
    };

    let total_tools: i64 = u.tool_calls.values().sum();
    let tool_err_rate = if total_tools != 0 {
        Some((u.tool_errors as f64) / (total_tools as f64))
    } else {
        None
    };

    let ttft_sec = ttft_primary_sec(&u);
    let ttft_p95 = if !u.ttft_ms_samples.is_empty() {
        let mut ordered = u.ttft_ms_samples.clone();
        ordered.sort_unstable();
        let last = ordered.len() - 1;
        let p95_idx = last.min((0.95 * (last as f64) + 0.5) as usize);
        Some((ordered[p95_idx] as f64) / 1000.0)
    } else {
        None
    };

    let task_completion = if u.task_count != 0 {
        Some((u.completed_task_count as f64) / (u.task_count as f64))
    } else {
        None
    };
    let patch_success = if u.patch_apply_count != 0 {
        Some((u.patch_apply_success_count as f64) / (u.patch_apply_count as f64))
    } else {
        None
    };
    let context_window_ratio = match u.model_context_window {
        Some(win) if win != 0 && u.peak_input_tokens > 0 => {
            Some((u.peak_input_tokens as f64) / (win as f64))
        }
        _ => None,
    };
    let reasoning_ratio = if u.output_tokens != 0 {
        Some((u.reasoning_output_tokens as f64) / (u.output_tokens as f64))
    } else {
        None
    };

    let mut searched: BTreeMap<String, i64> = BTreeMap::new();
    let mut non_search: HashSet<&str> = HashSet::new();
    for op in &u.tool_ops {
        if !op.path.is_empty() {
            if is_code_search_tool(&op.tool) {
                *searched.entry(op.path.clone()).or_insert(0) += 1;
            } else {
                non_search.insert(op.path.as_str());
            }
        }
    }
    let mut ftd: BTreeMap<String, i64> = BTreeMap::new();
    for op in &u.tool_ops {
        if !op.path.is_empty() && (!searched.contains_key(&op.path) || non_search.contains(op.path.as_str())) {
            *ftd.entry(op.path.clone()).or_insert(0) += 1;
        }
    }
    let files_touched = ftd.len() as i64;

    let fq = file_quality_metrics(&u);
    let rl = retry_loop_metrics(&u, 3);
    let cost_reported_ratio = match u.reported_cost_usd {
        Some(rc) if rc > 0.0 => Some(cost / rc),
        _ => None,
    };

    let patch_a = u.patch_diff_added;
    let patch_d = u.patch_diff_deleted;
    let loc_patch_agreement = if patch_a != 0 || patch_d != 0 {
        let diff = (opts.code_added.unwrap_or(0) - patch_a).abs()
            + (opts.code_deleted.unwrap_or(0) - patch_d).abs();
        let denom = (patch_a + patch_d).max(1) as f64;
        Some((1.0 - (diff as f64) / denom).max(0.0))
    } else {
        None
    };

    let tc = turn_cost_analysis(&u);
    let act = activity_metrics(&u);
    let decay_ratio = segment_metrics(&u, 3).decay_ratio;
    let out_tps = if dur_ok { output_tps(&u) } else { None };
    let est_tps = est_output_tps(&u);
    let thinking_count = u.thinking_count;

    let churn_ = churn_ratio(opts.code_added, opts.code_reworked.or(opts.code_deleted));
    let axes = score_axes(
        ta,
        cpe,
        churn_,
        tool_err_rate,
        fq.read_before_write,
        net_loc,
        opts.tcer_baseline,
        opts.cpe_baseline,
    );
    let score_ = efficiency_score(
        ta,
        cpe,
        churn_,
        tool_err_rate,
        fq.read_before_write,
        net_loc,
        opts.tcer_baseline,
        opts.cpe_baseline,
    );
    let tier_ = tier(score_);

    SessionReport {
        meta,
        usage: u,
        chr,
        io_ratio,
        cost,
        cost_per_mt,
        net_loc,
        tcer,
        cpe,
        caf: caf_,
        task_type,
        task_category,
        ttaf: ttaf_value,
        ntcer: ta,
        ta_tcer: ta,
        score: score_,
        tier: tier_,
        score_output_axis: axes.output,
        score_cost_axis: axes.cost,
        score_quality_axis: axes.quality,
        code_added: opts.code_added,
        code_deleted: opts.code_deleted,
        code_reworked: opts.code_reworked,
        subagent_count: 0,
        killed_subagent_count: 0,
        subagent_names: Vec::new(),
        orchestration: None,
        reconciliation: Vec::new(),
        churn_ratio: churn_,
        unseen_writes: 0,
        avg_request_latency_ms: avg_turn_lat,
        session_duration_minutes: session_dur_min,
        active_duration_minutes: active_dur_min,
        read_write_ratio: tool_m.read_write_ratio,
        edit_ratio: tool_m.edit_ratio,
        exploration_ratio: tool_m.exploration_ratio,
        subagent_density: None,
        cache_efficiency: cache_eff,
        cache_write_ratio: cache_wr,
        non_cached_input_ratio: non_cached,
        high_churn_file_count: opts.high_churn_files,
        high_churn_details: None,
        first_pass_file_ratio: None,
        test_net_loc: opts.test_net_loc,
        doc_net_loc: opts.doc_net_loc,
        test_loc_ratio: test_ratio,
        doc_loc_ratio: doc_ratio,
        tool_error_rate: tool_err_rate,
        files_touched,
        files_touched_details: if ftd.is_empty() { None } else { Some(ftd) },
        searched_paths_details: if searched.is_empty() {
            None
        } else {
            Some(searched)
        },
        thinking_count,
        search_edit_ratio: fq.search_edit_ratio,
        read_before_write: fq.read_before_write,
        edit_verify_ratio: fq.edit_verify_ratio,
        first_edit_turn: fq.first_edit_turn,
        bash_ratio: tool_m.bash_ratio,
        retry_loop_count: rl.count,
        retry_loop_max_len: rl.max_len,
        retry_loop_details: rl.details,
        turn_cost_max_share: tc.max_turn_share,
        turn_cost_spike_turn: tc.spike_turn,
        cache_invalidation_events: tc.cache_invalidation_events,
        ai_active_ratio: act.ai_active_ratio,
        user_gap_median_min: act.user_gap_median_min,
        efficiency_decay_ratio: decay_ratio,
        memory_files: None,
        memory_dir: None,
        time_to_first_token_sec: ttft_sec,
        ttft_p95_sec: ttft_p95,
        task_completion_rate: task_completion,
        patch_apply_success_rate: patch_success,
        context_window_used_ratio: context_window_ratio,
        reasoning_output_ratio: reasoning_ratio,
        est_output_tps: est_tps,
        output_tps: out_tps,
        cost_reported_ratio,
        loc_patch_agreement,
    }
}

// ============================================================
// Phase Space Convergence Dynamics Theory (5 Models + Swarm Synergy)
// ============================================================

pub fn compute_waddington_potential(ds: f64, cost_fraction: f64) -> f64 {
    let ds_val = if ds.is_finite() {
        ds.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let cost_val = if cost_fraction.is_finite() {
        cost_fraction.max(0.0)
    } else {
        0.0
    };

    let v_dirac: f64 = 1.0;
    let d_target: f64 = 0.05;
    let sigma_dirac: f64 = 0.08;

    let v_trap: f64 = 0.6;
    let d_trap: f64 = 0.86;
    let sigma_trap: f64 = 0.35;

    let alpha: f64 = 0.45;
    let d_barrier: f64 = 0.55;
    let sigma_barrier: f64 = 0.12;

    let beta: f64 = 0.15;

    let term_dirac = -v_dirac / (1.0 + ((ds_val - d_target) / sigma_dirac).powi(2));
    let term_trap = -v_trap / (1.0 + ((ds_val - d_trap) / sigma_trap).powi(2));
    let term_barrier =
        alpha * (-((ds_val - d_barrier).powi(2)) / (2.0 * sigma_barrier.powi(2))).exp();
    let term_cost = beta * cost_val;

    let total_v = (term_dirac + term_trap + term_barrier + term_cost).clamp(-1.2, 0.8);
    round_py(total_v, 4)
}

pub fn compute_epistemic_debt(
    read_lines: i64,
    write_lines: i64,
    grep_ops: i64,
    edit_lines: i64,
) -> f64 {
    let j_epistemic = (read_lines as f64).max(0.0) + (grep_ops as f64).max(0.0) * 20.0;
    let j_pragmatic = (write_lines as f64).max(0.0) + (edit_lines as f64).max(0.0);
    let ed = j_pragmatic / j_epistemic.max(1.0);
    round_py(ed, 3)
}

pub fn ds_of(pt: &Value) -> f64 {
    let raw = match pt.get("semantic_distance") {
        Some(v) if !v.is_null() => Some(v),
        _ => pt.get("ds").filter(|v| !v.is_null()),
    };
    let Some(val) = raw else {
        return 0.5;
    };
    let parsed = if let Some(f) = val.as_f64() {
        Some(f)
    } else if let Some(s) = val.as_str() {
        s.parse::<f64>().ok()
    } else {
        None
    };
    match parsed {
        Some(f) if f.is_finite() => f.clamp(0.0, 1.0),
        _ => 0.5,
    }
}

fn turn_failed(node: &Value) -> bool {
    let evt = node
        .get("event")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_lowercase();
    let note = node
        .get("note")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_lowercase();
    matches!(
        evt.as_str(),
        "test_fail" | "retry_loop" | "waterbed" | "break_other"
    ) || note.contains("test_fail")
        || note.contains("retry_loop")
        || note.contains("waterbed")
}

pub fn compute_cybernetic_damping(traj: &[Value]) -> (f64, &'static str, &'static str) {
    if traj.len() < 2 {
        return (1.0, "critical", "临界收敛");
    }
    let ds_list: Vec<f64> = traj.iter().map(ds_of).collect();
    let diffs: Vec<f64> = ds_list.windows(2).map(|w| w[1] - w[0]).collect();

    let non_zeros: Vec<i32> = diffs
        .iter()
        .filter_map(|&d| {
            if d > 0.005 {
                Some(1)
            } else if d < -0.005 {
                Some(-1)
            } else {
                None
            }
        })
        .collect();

    let reversals = non_zeros
        .windows(2)
        .filter(|w| w[0] * w[1] < 0)
        .count();

    let n_steps = ds_list.len();
    let overshoot_ratio = (reversals as f64) / ((n_steps - 1).max(1) as f64);
    let mut zeta = 1.0 - 0.8 * (overshoot_ratio * 2.0).min(1.0);

    if overshoot_ratio <= 0.15 && n_steps >= 3 {
        let net_prog = ds_list[0] - ds_list[ds_list.len() - 1];
        let avg_abs_diff =
            diffs.iter().map(|d| d.abs()).sum::<f64>() / (diffs.len().max(1) as f64);
        if (net_prog < 0.05 && avg_abs_diff < 0.04) || (net_prog <= -0.02 && reversals == 0) {
            zeta = 1.40;
        }
    }

    let z = round_py(zeta, 2);
    if z < 0.70 {
        (z, "underdamped", "欠阻尼震荡")
    } else if z > 1.10 {
        (z, "overdamped", "过阻尼迟缓")
    } else {
        (z, "critical", "临界收敛")
    }
}

pub fn detect_waterbed_events(traj: &[Value]) -> Vec<i64> {
    if traj.len() < 2 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for i in 1..traj.len() {
        let prev_node = &traj[i - 1];
        let cur_node = &traj[i];
        let prev_vec = prev_node
            .get("vector")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_lowercase();
        let prev_ds = ds_of(prev_node);
        let cur_ds = ds_of(cur_node);

        let prev_is_positive =
            matches!(prev_vec.as_str(), "positive" | "convergent") || (cur_ds < prev_ds - 0.02);

        let cur_turn_num = cur_node
            .get("turn")
            .and_then(|v| v.as_f64())
            .filter(|&t| t >= 1.0)
            .map(|t| t as i64)
            .unwrap_or((i + 1) as i64);

        if prev_is_positive && turn_failed(cur_node) {
            out.push(cur_turn_num);
        }
    }
    out
}

pub fn infer_phase_regime(
    ds: f64,
    vector: &str,
    event: &str,
    epistemic_debt: f64,
) -> &'static str {
    let ds_val = ds.clamp(0.0, 1.0);
    let evt = event.to_lowercase();
    let vec = vector.to_lowercase();
    let ed = epistemic_debt.max(0.0);

    if ds_val <= 0.15
        || matches!(
            evt.as_str(),
            "breakthrough" | "dirac" | "crystal" | "escaped"
        )
    {
        return "crystal";
    }
    if matches!(
        evt.as_str(),
        "retry_loop" | "test_fail" | "glass" | "deadlock"
    ) || ed >= 4.0
    {
        return "glass";
    }
    if matches!(evt.as_str(), "explore" | "gas" | "search")
        || (ed < 0.5 && !matches!(vec.as_str(), "positive" | "convergent"))
    {
        return "gas";
    }
    if matches!(vec.as_str(), "positive" | "convergent") || (0.5..=3.5).contains(&ed) {
        return "liquid";
    }
    if ed < 0.5 {
        "gas"
    } else {
        "glass"
    }
}

pub fn compute_landauer_dissipation(
    net_loc: i64,
    rework_loc: i64,
    compaction_tokens: i64,
    total_tokens: i64,
) -> (f64, f64) {
    let w_useful = (net_loc as f64).max(0.0);
    let q_diss = (rework_loc as f64).max(0.0) + (compaction_tokens as f64).max(0.0) / 80.0;
    let tot_tok = (total_tokens as f64).max(0.0);

    let denom_eta = w_useful + q_diss + (tot_tok / 1000.0).max(1.0);
    let eta = w_useful / denom_eta.max(1.0);

    let denom_diss = (w_useful + q_diss).max(1.0);
    let q_ratio = q_diss / denom_diss;

    (
        round_py(q_ratio.clamp(0.0, 1.0), 4),
        round_py(eta.clamp(0.0, 1.0), 4),
    )
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BifurcationPoint {
    pub turn: i64,
    pub from_cat: String,
    pub to_cat: String,
    pub local_zeta: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DampingSpectrum {
    pub turn_damping: Vec<(i64, f64)>,
    pub bifurcations: Vec<BifurcationPoint>,
    pub mean_damping: f64,
    pub instability_share: f64,
}

pub fn compute_damping_spectrum(traj: &[Value], window_size: usize) -> DampingSpectrum {
    if traj.is_empty() {
        return DampingSpectrum {
            turn_damping: Vec::new(),
            bifurcations: Vec::new(),
            mean_damping: 1.0,
            instability_share: 0.0,
        };
    }

    let mut turn_damping = Vec::with_capacity(traj.len());
    let mut bifurcations = Vec::new();
    let mut prev_cat: Option<&str> = None;
    let mut underdamped_count = 0usize;
    let w_size = window_size.max(2);

    for (i, pt) in traj.iter().enumerate() {
        let turn = pt
            .get("turn")
            .and_then(|v| v.as_i64())
            .unwrap_or((i + 1) as i64);
        let start = (i + 1).saturating_sub(w_size);
        let sub_traj = &traj[start..=i];
        let (local_zeta, cat_key) = if sub_traj.len() < 2 {
            (1.00, "critical")
        } else {
            let (z, ck, _) = compute_cybernetic_damping(sub_traj);
            (z, ck)
        };

        turn_damping.push((turn, local_zeta));
        if cat_key == "underdamped" {
            underdamped_count += 1;
        }
        if let Some(prev) = prev_cat {
            if cat_key != prev {
                bifurcations.push(BifurcationPoint {
                    turn,
                    from_cat: prev.to_string(),
                    to_cat: cat_key.to_string(),
                    local_zeta,
                });
            }
        }
        prev_cat = Some(cat_key);
    }

    let len = turn_damping.len().max(1) as f64;
    let mean_z = turn_damping.iter().map(|(_, z)| *z).sum::<f64>() / len;
    let instability_pct = (underdamped_count as f64) / len;

    DampingSpectrum {
        turn_damping,
        bifurcations,
        mean_damping: round_py(mean_z, 2),
        instability_share: round_py(instability_pct, 3),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaterbedCausalityLink {
    pub source_turn: i64,
    pub target_turn: i64,
    pub lag_turns: i64,
    pub source_file: String,
    pub trigger_tool: String,
    pub kind: String,
    pub blast_radius: usize,
}

fn node_turn_1based(node: &Value, fallback: usize) -> i64 {
    match node.get("turn") {
        Some(Value::Number(n)) => {
            let v = n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(0);
            if v != 0 {
                v
            } else {
                fallback as i64
            }
        }
        Some(Value::String(s)) if !s.is_empty() => s.parse::<i64>().unwrap_or(fallback as i64),
        _ => fallback as i64,
    }
}

pub fn analyze_waterbed_causality(
    traj: &[Value],
    ops_by_turn: Option<&BTreeMap<i64, Vec<ToolOp>>>,
) -> Vec<WaterbedCausalityLink> {
    if traj.len() < 2 {
        return Vec::new();
    }

    let mut edits_by_turn: HashMap<i64, Vec<(String, String)>> = HashMap::new();
    if let Some(obt) = ops_by_turn {
        for (&t, ops) in obt {
            for op in ops {
                if matches!(
                    op.tool.as_str(),
                    "Write" | "Edit" | "MultiEdit" | "search_replace" | "replace"
                ) && !op.path.is_empty()
                {
                    edits_by_turn
                        .entry(t)
                        .or_default()
                        .push((op.path.clone(), op.tool.clone()));
                }
            }
        }
    }

    let mut links = Vec::new();
    for i in 1..traj.len() {
        let cur_node = &traj[i];
        let cur_turn_int = node_turn_1based(cur_node, i + 1);
        if turn_failed(cur_node) {
            let max_lb = 4.min(i + 1);
            for lookback in 1..max_lb {
                let prev_idx = i - lookback;
                let prev_node = &traj[prev_idx];
                let prev_turn_int = node_turn_1based(prev_node, prev_idx + 1);
                let prev_vec = prev_node
                    .get("vector")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_lowercase();
                let prev_ds = ds_of(prev_node);
                let cur_ds = ds_of(cur_node);

                if matches!(prev_vec.as_str(), "positive" | "convergent") || cur_ds < prev_ds {
                    let edited = edits_by_turn.get(&(prev_turn_int - 1));
                    let (source_file, trigger_tool, blast_radius) = match edited {
                        Some(list) if !list.is_empty() => {
                            let uniq: HashSet<&str> =
                                list.iter().map(|(f, _)| f.as_str()).collect();
                            (list[0].0.clone(), list[0].1.clone(), uniq.len())
                        }
                        _ => ("code_asset".to_string(), "Edit".to_string(), 1),
                    };
                    links.push(WaterbedCausalityLink {
                        source_turn: prev_turn_int,
                        target_turn: cur_turn_int,
                        lag_turns: (cur_turn_int - prev_turn_int).max(0),
                        source_file,
                        trigger_tool,
                        kind: "asset_coupling_regression".to_string(),
                        blast_radius,
                    });
                    break;
                }
            }
        }
    }
    links
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SwarmSynergy {
    pub total_subagents: i64,
    pub synergy_score: Option<f64>,
    pub convergent_count: i64,
    pub divergent_count: i64,
    pub net_semantic_delta: f64,
    pub active_turns: Vec<i64>,
}

pub fn compute_swarm_synergy(traj: &[Value]) -> SwarmSynergy {
    let empty = SwarmSynergy {
        total_subagents: 0,
        synergy_score: None,
        convergent_count: 0,
        divergent_count: 0,
        net_semantic_delta: 0.0,
        active_turns: Vec::new(),
    };
    if traj.is_empty() {
        return empty;
    }

    let mut total_subs = 0i64;
    let mut conv_count = 0i64;
    let mut div_count = 0i64;
    let mut net_delta = 0.0f64;
    let mut active_turns = Vec::new();

    for (i, pt) in traj.iter().enumerate() {
        let Some(subs) = pt.get("subagents").and_then(|v| v.as_array()) else {
            continue;
        };
        if subs.is_empty() {
            continue;
        }
        let turn_num = match pt.get("turn") {
            Some(Value::Number(n)) => n
                .as_i64()
                .or_else(|| n.as_f64().map(|f| f as i64))
                .unwrap_or((i + 1) as i64),
            Some(Value::String(s)) => s.parse::<i64>().unwrap_or((i + 1) as i64),
            _ => (i + 1) as i64,
        };
        active_turns.push(turn_num);

        for sub in subs {
            let Some(smap) = sub.as_object() else {
                continue;
            };
            total_subs += 1;
            let delta = match smap.get("semantic_delta") {
                Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
                Some(Value::String(s)) => s.parse::<f64>().unwrap_or(0.0),
                _ => 0.0,
            };
            let delta = if delta.is_finite() { delta } else { 0.0 };
            net_delta += delta;
            let stat = smap
                .get("status")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("convergent")
                .to_lowercase();
            if stat == "convergent" || delta < 0.0 {
                conv_count += 1;
            } else {
                div_count += 1;
            }
        }
    }

    if total_subs == 0 {
        return empty;
    }

    let conv_ratio = (conv_count as f64) / (total_subs.max(1) as f64);
    let delta_bonus = (-net_delta * 200.0).clamp(-20.0, 20.0);
    let raw_score = 40.0 + conv_ratio * 45.0 + delta_bonus;
    let final_score = round_py(raw_score.clamp(10.0, 98.0), 1);

    SwarmSynergy {
        total_subagents: total_subs,
        synergy_score: Some(final_score),
        convergent_count: conv_count,
        divergent_count: div_count,
        net_semantic_delta: round_py(net_delta, 4),
        active_turns,
    }
}

// ---------------------------------------------------------------------------
// Additive Turn-Level Forensics, Cache Invalidation & Workflow Discipline
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CacheInvalidationDiagnostic {
    pub turn: i64,
    /// `"compaction"` | `"model_switch"` | `"ttl_idle_expiry"` | `"prefix_mutation"`
    pub cause: String,
    pub cache_write_tokens: i64,
    pub prev_cache_read_tokens: i64,
    pub idle_gap_ms: Option<i64>,
    pub penalty_usd: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CompactionImpactDiagnostic {
    pub turn: i64,
    pub pre_prompt_tokens: Option<i64>,
    pub post_prompt_tokens: Option<i64>,
    pub shrink_pct: Option<f64>,
    pub rebuild_cost_usd: f64,
    pub pre_tcer: Option<f64>,
    pub post_tcer: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetrySpanDiagnostic {
    pub start_turn: i64,
    pub end_turn: i64,
    pub tool: String,
    pub path: String,
    pub run_len: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ToolReliabilityRow {
    pub tool: String,
    pub calls: i64,
    pub errors: i64,
    pub error_rate: f64,
    pub error_share_pct: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowDisciplineCounts {
    pub read_first_files: i64,
    pub write_edit_files: i64,
    pub blind_touched_files: Vec<String>,
    pub searches_with_edit: i64,
    pub total_searches: i64,
    pub edits_with_verify: i64,
    pub total_edits: i64,
    pub edit_calls: i64,
    pub write_calls: i64,
    pub read_truncations: i64,
    pub user_modified_count: i64,
    pub revert_events: i64,
    pub correction_msg_count: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionForensics {
    pub segments: Vec<SegmentStat>,
    pub cache_invalidations: Vec<CacheInvalidationDiagnostic>,
    pub total_invalidation_penalty_usd: f64,
    pub compaction_impacts: Vec<CompactionImpactDiagnostic>,
    pub retry_spans: Vec<RetrySpanDiagnostic>,
    pub tool_reliability: Vec<ToolReliabilityRow>,
    pub workflow_discipline: WorkflowDisciplineCounts,
}

fn build_tool_reliability_map(
    calls_map: &BTreeMap<String, i64>,
    errs_map: &BTreeMap<String, i64>,
) -> Vec<ToolReliabilityRow> {
    let total_errors: i64 = errs_map.values().sum();
    let mut all_tools: BTreeSet<&str> = BTreeSet::new();
    for k in calls_map.keys() {
        all_tools.insert(k.as_str());
    }
    for k in errs_map.keys() {
        all_tools.insert(k.as_str());
    }
    let mut rows: Vec<ToolReliabilityRow> = all_tools
        .into_iter()
        .filter_map(|tool| {
            let calls = calls_map.get(tool).copied().unwrap_or(0);
            let errors = errs_map.get(tool).copied().unwrap_or(0);
            if calls <= 0 && errors <= 0 {
                return None;
            }
            let denom = calls.max(errors);
            let error_rate = if denom > 0 {
                (errors as f64) / (denom as f64)
            } else {
                0.0
            };
            let error_share_pct = if total_errors > 0 && errors > 0 {
                ((errors as f64) / (total_errors as f64)) * 100.0
            } else {
                0.0
            };
            Some(ToolReliabilityRow {
                tool: tool.to_string(),
                calls,
                errors,
                error_rate,
                error_share_pct,
            })
        })
        .collect();
    rows.sort_by(|a, b| {
        b.errors
            .cmp(&a.errors)
            .then_with(|| b.calls.cmp(&a.calls))
            .then_with(|| a.tool.cmp(&b.tool))
    });
    rows
}

pub fn aggregate_tool_reliability(reports: &[SessionReport]) -> Vec<ToolReliabilityRow> {
    let mut calls: BTreeMap<String, i64> = BTreeMap::new();
    let mut errs: BTreeMap<String, i64> = BTreeMap::new();
    for r in reports {
        for (k, &v) in &r.usage.tool_calls {
            *calls.entry(k.clone()).or_insert(0) += v;
        }
        for (k, &v) in &r.usage.tool_errors_by_tool {
            *errs.entry(k.clone()).or_insert(0) += v;
        }
    }
    build_tool_reliability_map(&calls, &errs)
}

pub fn aggregate_workflow_discipline(
    items: &[&WorkflowDisciplineCounts],
) -> WorkflowDisciplineCounts {
    let mut out = WorkflowDisciplineCounts::default();
    let mut seen_blind: HashSet<String> = HashSet::new();
    for w in items {
        out.read_first_files += w.read_first_files;
        out.write_edit_files += w.write_edit_files;
        out.searches_with_edit += w.searches_with_edit;
        out.total_searches += w.total_searches;
        out.edits_with_verify += w.edits_with_verify;
        out.total_edits += w.total_edits;
        out.edit_calls += w.edit_calls;
        out.write_calls += w.write_calls;
        out.read_truncations += w.read_truncations;
        out.user_modified_count += w.user_modified_count;
        out.revert_events += w.revert_events;
        out.correction_msg_count += w.correction_msg_count;
        for fp in &w.blind_touched_files {
            if out.blind_touched_files.len() < 12 && seen_blind.insert(fp.clone()) {
                out.blind_touched_files.push(fp.clone());
            }
        }
    }
    out
}

pub fn compute_session_forensics(u: &TokenUsage) -> SessionForensics {
    let segments = segment_metrics(u, 3).segments;
    let fallback_model = if u.models.len() == 1 {
        u.models.iter().next().map(String::as_str)
    } else {
        None
    };

    let resolve_turn_rates = |model: &str| -> Rates {
        if !model.is_empty() && model != "<synthetic>" {
            pricing::resolve(Some(model))
        } else if let Some(fm) = fallback_model {
            pricing::resolve(Some(fm))
        } else {
            pricing::default_pricing()
        }
    };

    let mut stats: Vec<&crate::models::TurnStat> = u.turn_stats.iter().collect();
    stats.sort_by_key(|t| t.turn);
    let comp_set: HashSet<i64> = u.compaction_turns.iter().copied().collect();
    let ttl_threshold_ms: i64 = if u.cache_write_1h_tokens > 0
        && u.cache_write_1h_tokens * 2 >= u.cache_creation_input_tokens.max(1)
    {
        3_600_000
    } else {
        300_000
    };

    let mut cache_invalidations = Vec::new();
    let mut total_invalidation_penalty_usd = 0.0;
    for pair in stats.windows(2) {
        let prev = pair[0];
        let cur = pair[1];
        if cur.cache_write > prev.cache_write * 2
            && cur.cache_write >= 2_000
            && cur.cache_read < prev.cache_read
        {
            let idle_gap_ms = match (prev.ts, cur.ts) {
                (Some(a), Some(b)) if b >= a => Some(b - a),
                _ => None,
            };
            let cause = if comp_set.contains(&cur.turn) || comp_set.contains(&prev.turn) {
                "compaction"
            } else if !cur.model.is_empty()
                && !prev.model.is_empty()
                && pricing::normalize(&cur.model) != pricing::normalize(&prev.model)
            {
                "model_switch"
            } else if idle_gap_ms.is_some_and(|gap| gap > ttl_threshold_ms) {
                "ttl_idle_expiry"
            } else {
                "prefix_mutation"
            };
            let rates = resolve_turn_rates(&cur.model);
            let cw_rate_delta = (rates.cache_write - rates.cache_read).max(0.0);
            let penalty_usd = ((cur.cache_write as f64) * cw_rate_delta) / 1_000_000.0;
            total_invalidation_penalty_usd += penalty_usd;
            cache_invalidations.push(CacheInvalidationDiagnostic {
                turn: cur.turn,
                cause: cause.to_string(),
                cache_write_tokens: cur.cache_write,
                prev_cache_read_tokens: prev.cache_read,
                idle_gap_ms,
                penalty_usd,
            });
        }
    }

    let mut loc_by_turn: HashMap<i64, i64> = HashMap::new();
    for &(turn, added, deleted) in &u.turn_net_locs {
        *loc_by_turn.entry(turn).or_insert(0) += added - deleted;
    }
    let has_turn_locs = !u.turn_net_locs.is_empty();

    let mut compaction_impacts = Vec::new();
    for &ct in &u.compaction_turns {
        let pos_opt = stats.iter().position(|t| t.turn >= ct);
        let (pre_prompt_tokens, post_prompt_tokens, rebuild_cost_usd) = match pos_opt {
            Some(pos) => {
                let cur = stats[pos];
                let post = cur.input_tokens + cur.cache_write + cur.cache_read;
                let pre = if pos > 0 {
                    let p = stats[pos - 1];
                    Some(p.input_tokens + p.cache_write + p.cache_read)
                } else {
                    None
                };
                let rates = resolve_turn_rates(&cur.model);
                let rebuild = ((cur.cache_write as f64) * rates.cache_write) / 1_000_000.0;
                (pre, Some(post), rebuild)
            }
            None => (None, None, 0.0),
        };
        let shrink_pct = match (pre_prompt_tokens, post_prompt_tokens) {
            (Some(pre), Some(post)) if pre > 0 && pre > post => {
                Some(((pre - post) as f64 / (pre as f64)) * 100.0)
            }
            _ => None,
        };
        let (pre_tcer, post_tcer) = if has_turn_locs {
            if let Some(pos) = pos_opt {
                let pre_slice = &stats[pos.saturating_sub(3)..pos];
                let end_post = (pos + 3).min(stats.len());
                let post_slice = &stats[pos..end_post];
                let calc_window_tcer = |sl: &[&crate::models::TurnStat]| -> Option<f64> {
                    if sl.is_empty() {
                        return None;
                    }
                    let tok: i64 = sl
                        .iter()
                        .map(|t| t.input_tokens + t.cache_write + t.cache_read + t.output_tokens)
                        .sum();
                    if tok <= 0 {
                        return None;
                    }
                    let net: i64 = sl
                        .iter()
                        .map(|t| loc_by_turn.get(&t.turn).copied().unwrap_or(0))
                        .sum();
                    Some((net as f64) / ((tok as f64) / 1_000_000.0))
                };
                (calc_window_tcer(pre_slice), calc_window_tcer(post_slice))
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };
        compaction_impacts.push(CompactionImpactDiagnostic {
            turn: ct,
            pre_prompt_tokens,
            post_prompt_tokens,
            shrink_pct,
            rebuild_cost_usd,
            pre_tcer,
            post_tcer,
        });
    }

    // Retry spans with tool + path attribution (consecutive identical `(tool, non-empty path)` runs >= 3)
    let mut retry_spans = Vec::new();
    let ops = &u.tool_ops;
    let mut idx = 0usize;
    while idx < ops.len() {
        let base = &ops[idx];
        let mut end = idx + 1;
        while end < ops.len() && ops[end].tool == base.tool && ops[end].path == base.path {
            end += 1;
        }
        let run_len = (end - idx) as i64;
        if run_len >= 3 && !base.path.is_empty() {
            retry_spans.push(RetrySpanDiagnostic {
                start_turn: base.turn,
                end_turn: ops[end - 1].turn,
                tool: base.tool.clone(),
                path: base.path.clone(),
                run_len,
            });
        }
        idx = end;
    }

    // Exact Simpson-summable workflow discipline numerators & denominators
    let mut first_op_by_file: BTreeMap<String, String> = BTreeMap::new();
    let mut search_positions: Vec<(usize, i64)> = Vec::new();
    let mut edit_positions: Vec<(usize, i64)> = Vec::new();
    let mut verify_positions: Vec<(usize, i64)> = Vec::new();
    let mut edit_calls = 0i64;
    let mut write_calls = 0i64;

    for (pos, op) in ops.iter().enumerate() {
        let t = op.tool.as_str();
        if !op.path.is_empty() && is_file_op_tool(t) {
            first_op_by_file
                .entry(op.path.clone())
                .or_insert_with(|| op.tool.clone());
        }
        if is_search_op_tool(t) {
            search_positions.push((pos, op.turn));
        }
        if is_edit_mutation_tool(t) {
            edit_positions.push((pos, op.turn));
        }
        if is_bash_verify_tool(t) {
            verify_positions.push((pos, op.turn));
        }
        if matches!(t, "Edit" | "MultiEdit" | "NotebookEdit" | "edit" | "ast_edit" | "apply_patch") {
            edit_calls += 1;
        } else if matches!(t, "Write" | "write") {
            write_calls += 1;
        }
    }

    let mut read_first_files = 0i64;
    let mut write_edit_files = 0i64;
    let mut blind_touched_files = Vec::new();
    let mut edited_set: HashSet<&str> = HashSet::new();
    for op in ops {
        if !op.path.is_empty() && is_edit_mutation_tool(&op.tool) {
            edited_set.insert(op.path.as_str());
        }
    }
    for (fp, first_tool) in &first_op_by_file {
        if edited_set.contains(fp.as_str()) {
            write_edit_files += 1;
            if is_read_op_tool(first_tool) {
                read_first_files += 1;
            } else if blind_touched_files.len() < 8 {
                blind_touched_files.push(fp.clone());
            }
        }
    }

    let total_searches = search_positions.len() as i64;
    let searches_with_edit = search_positions
        .iter()
        .filter(|&&(s_pos, st)| {
            edit_positions
                .iter()
                .any(|&(e_pos, et)| e_pos > s_pos && et >= st && et <= st + 3)
        })
        .count() as i64;

    let total_edits = edit_positions.len() as i64;
    let edits_with_verify = edit_positions
        .iter()
        .filter(|&&(e_pos, et)| {
            verify_positions
                .iter()
                .any(|&(v_pos, vt)| v_pos > e_pos && vt >= et && vt <= et + 3)
        })
        .count() as i64;

    let tool_reliability = build_tool_reliability_map(&u.tool_calls, &u.tool_errors_by_tool);
    let workflow_discipline = WorkflowDisciplineCounts {
        read_first_files,
        write_edit_files,
        blind_touched_files,
        searches_with_edit,
        total_searches,
        edits_with_verify,
        total_edits,
        edit_calls,
        write_calls,
        read_truncations: u.read_truncation_count,
        user_modified_count: u.user_modified_count,
        revert_events: u.revert_events,
        correction_msg_count: u.correction_msg_count,
    };

    SessionForensics {
        segments,
        cache_invalidations,
        total_invalidation_penalty_usd,
        compaction_impacts,
        retry_spans,
        tool_reliability,
        workflow_discipline,
    }
}

fn is_read_op_tool(tool: &str) -> bool {
    matches!(tool, "Read" | "NotebookRead" | "read" | "view_file" | "read_file")
}

fn is_search_op_tool(tool: &str) -> bool {
    matches!(
        tool,
        "Grep" | "Glob" | "grep" | "glob" | "search" | "find" | "SearchTool" | "MemorySearch"
    ) || ((tool.starts_with("mcp__") || tool.starts_with("mcp_"))
        && (tool.to_lowercase().contains("search")
            || tool.to_lowercase().contains("grep")
            || tool.to_lowercase().contains("find")))
}

fn is_edit_mutation_tool(tool: &str) -> bool {
    matches!(
        tool,
        "Write"
            | "Edit"
            | "MultiEdit"
            | "NotebookEdit"
            | "apply_patch"
            | "write"
            | "edit"
            | "ast_edit"
            | "replace"
            | "search_replace"
            | "replace_file_content"
            | "multi_replace_file_content"
            | "write_to_file"
    )
}

fn is_file_op_tool(tool: &str) -> bool {
    is_read_op_tool(tool) || is_edit_mutation_tool(tool)
}

fn is_bash_verify_tool(tool: &str) -> bool {
    matches!(
        tool,
        "Bash" | "bash" | "PowerShell" | "powershell" | "eval" | "ssh" | "run_command"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_cost_and_1h_premium() {
        let mut u = TokenUsage::default();
        u.cache_creation_input_tokens = 1_000_000;
        u.models.insert("claude-opus-4-8".into());
        let base = cost_usd(&u, None);
        assert_eq!(base, 6.25);

        u.cache_write_1h_tokens = 1_000_000;
        let hot = cost_usd(&u, None);
        assert!((hot - base * (1.0 + CACHE_1H_PREMIUM)).abs() < 1e-9);
    }

    #[test]
    fn test_dynamics_models() {
        let v_dirac = compute_waddington_potential(0.05, 0.0);
        let v_barrier = compute_waddington_potential(0.55, 0.0);
        assert!(v_dirac < v_barrier);
        assert_eq!(compute_epistemic_debt(100, 50, 2, 10), round_py(60.0 / 140.0, 3));

        let traj = vec![
            json!({"turn": 1, "ds": 0.8, "vector": "positive"}),
            json!({"turn": 2, "ds": 0.3, "vector": "positive"}),
            json!({"turn": 3, "ds": 0.4, "event": "test_fail"}),
            json!({"turn": 4, "ds": 0.1, "event": "breakthrough"}),
        ];
        assert_eq!(detect_waterbed_events(&traj), vec![3]);
        assert_eq!(infer_phase_regime(0.1, "positive", "", 1.0), "crystal");
        assert_eq!(infer_phase_regime(0.6, "neutral", "retry_loop", 1.0), "glass");
    }
}
