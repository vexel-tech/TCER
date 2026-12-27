//! Decision Lab — stratified cohort comparison over uploaded TCER sessions.
//!
//! 1:1 port of `server/backend/analysis.py`:
//! 1. Stratification by `(task_type × session-size tercile S/M/L)` with precision-weighted pooling.
//! 2. Robust center (median + 10% winsorized mean).
//! 3. Deterministic 1,000-iteration stratified bootstrap 95% confidence interval (`BOOTSTRAP_SEED = 20260729`).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde_json::{Map, Value, json};

use crate::db::UploadRow;

pub const MIN_COHORT_SESSIONS: usize = 5;
pub const MIN_STRATUM_PER_SIDE: usize = 2;
pub const BOOTSTRAP_ITERS: usize = 1000;
pub const BOOTSTRAP_SEED: u64 = 2026_0729;
pub const WINSOR_FRACTION: f64 = 0.10;
pub const CI_ALPHA: f64 = 0.05;
pub const PRIMARY_METRIC: &str = "tcer";

#[derive(Clone, Copy)]
pub struct AnalysisMetric {
    pub key: &'static str,
    pub label: &'static str,
    pub higher_is_better: bool,
    pub fmt: &'static str,
    pub guardrail: bool,
    pub hint: &'static str,
    pub get: fn(&UploadRow) -> Option<f64>,
}

fn finite(v: Option<f64>) -> Option<f64> {
    v.filter(|x| x.is_finite())
}

fn get_cpe(r: &UploadRow) -> Option<f64> {
    if let Some(v) = finite(r.cpe) {
        return Some(v);
    }
    let cost = finite(r.cost_usd)?;
    let net = r.net_loc?;
    if net <= 0 {
        return None;
    }
    let v = cost / ((net as f64) / 1000.0);
    if v.is_finite() { Some(v) } else { None }
}

pub const METRICS: &[AnalysisMetric] = &[
    AnalysisMetric {
        key: "tcer",
        label: "TCER（净增行/百万Token）",
        higher_is_better: true,
        fmt: "float2",
        guardrail: false,
        hint: "产出效率：每百万 token 换来多少净增代码行",
        get: |r| finite(r.tcer),
    },
    AnalysisMetric {
        key: "score",
        label: "综合效率分（0–100）",
        higher_is_better: true,
        fmt: "float2",
        guardrail: false,
        hint: "三正交轴（产出效率、成本、质量）各比参考线、按会话规模收缩后加权的 0–100 分",
        get: |r| finite(r.score),
    },
    AnalysisMetric {
        key: "net_loc",
        label: "净增代码行/会话",
        higher_is_better: true,
        fmt: "int",
        guardrail: false,
        hint: "单次会话的绝对产出规模",
        get: |r| r.net_loc.map(|v| v as f64),
    },
    AnalysisMetric {
        key: "cpe",
        label: "成本/千行（$）",
        higher_is_better: false,
        fmt: "money",
        guardrail: false,
        hint: "金钱效率：每千行净增代码的花费",
        get: get_cpe,
    },
    AnalysisMetric {
        key: "cost_usd",
        label: "成本/会话（$）",
        higher_is_better: false,
        fmt: "money",
        guardrail: false,
        hint: "",
        get: |r| finite(r.cost_usd),
    },
    AnalysisMetric {
        key: "total_tokens",
        label: "Token/会话",
        higher_is_better: false,
        fmt: "int",
        guardrail: false,
        hint: "",
        get: |r| r.total_tokens.map(|v| v as f64),
    },
    AnalysisMetric {
        key: "churn_ratio",
        label: "自返工率",
        higher_is_better: false,
        fmt: "pct",
        guardrail: true,
        hint: "本会话写出后又被自己删改的比例；GitClear 2026 显示 AI 代码两周内 churn 上升 15%",
        get: |r| finite(r.churn_ratio),
    },
    AnalysisMetric {
        key: "tool_error_rate",
        label: "工具错误率",
        higher_is_better: false,
        fmt: "pct",
        guardrail: true,
        hint: "工具调用失败占比，反映 harness / 权限配置是否顺手",
        get: |r| finite(r.tool_error_rate),
    },
    AnalysisMetric {
        key: "chr",
        label: "缓存命中率",
        higher_is_better: true,
        fmt: "pct",
        guardrail: false,
        hint: "缓存读占总输入的比例，直接决定单位成本",
        get: |r| finite(r.chr),
    },
    AnalysisMetric {
        key: "read_before_write",
        label: "先读后写率",
        higher_is_better: true,
        fmt: "pct",
        guardrail: true,
        hint: "修改文件前是否先读过；低值意味着盲写",
        get: |r| finite(r.read_before_write),
    },
    AnalysisMetric {
        key: "session_duration_minutes",
        label: "会话时长（分钟）",
        higher_is_better: false,
        fmt: "float1",
        guardrail: false,
        hint: "",
        get: |r| finite(r.session_duration_minutes),
    },
];

pub fn find_metric(key: &str) -> Option<&'static AnalysisMetric> {
    METRICS.iter().find(|m| m.key == key)
}

#[derive(Clone, Copy)]
pub struct AnalysisDimension {
    pub key: &'static str,
    pub label: &'static str,
    pub multi: bool,
    pub hint: &'static str,
    pub get: fn(&UploadRow) -> Vec<String>,
}

fn single_opt(v: Option<&str>) -> Vec<String> {
    match v.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => vec![s.to_string()],
        None => Vec::new(),
    }
}

fn parse_json_obj_keys(raw: Option<&str>) -> Vec<String> {
    let Some(s) = raw.filter(|x| !x.is_empty()) else {
        return Vec::new();
    };
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(s) else {
        return Vec::new();
    };
    map.keys().cloned().collect()
}

fn extract_mcp_servers(r: &UploadRow) -> Vec<String> {
    let mut out = BTreeSet::new();
    for name in parse_json_obj_keys(r.tool_calls_json.as_deref()) {
        if let Some(rest) = name.strip_prefix("mcp__") {
            if let Some((server, tool)) = rest.split_once("__") {
                if !server.is_empty() && !tool.is_empty() {
                    out.insert(server.to_string());
                }
            }
        }
    }
    out.into_iter().collect()
}

fn extract_variant_prefix(r: &UploadRow, prefix: &str) -> Vec<String> {
    let mut out = BTreeSet::new();
    for name in parse_json_obj_keys(r.tool_variants_json.as_deref()) {
        if let Some(rest) = name.strip_prefix(prefix) {
            let trimmed = rest.trim();
            if !trimmed.is_empty() {
                out.insert(trimmed.to_string());
            }
        }
    }
    out.into_iter().collect()
}

fn extract_subagents(r: &UploadRow) -> Vec<String> {
    let mut out: BTreeSet<String> = extract_variant_prefix(r, "Agent:").into_iter().collect();
    out.extend(extract_variant_prefix(r, "Task:"));
    out.into_iter().collect()
}

pub const DIMENSIONS: &[AnalysisDimension] = &[
    AnalysisDimension {
        key: "model",
        label: "模型",
        multi: false,
        hint: "按归一后的模型 id 分组",
        get: |r| single_opt(Some(&r.c_model)),
    },
    AnalysisDimension {
        key: "source",
        label: "Agent 工具",
        multi: false,
        hint: "Claude Code / Codex / OpenCode / omp / Pi / Antigravity / T3 编排流",
        get: |r| single_opt(r.source.as_deref()),
    },
    AnalysisDimension {
        key: "reasoning_effort",
        label: "推理档位",
        multi: false,
        hint: "",
        get: |r| single_opt(r.reasoning_effort.as_deref()),
    },
    AnalysisDimension {
        key: "permission_profile",
        label: "权限档",
        multi: false,
        hint: "",
        get: |r| single_opt(r.permission_profile.as_deref()),
    },
    AnalysisDimension {
        key: "approval_policy",
        label: "审批策略",
        multi: false,
        hint: "",
        get: |r| single_opt(r.approval_policy.as_deref()),
    },
    AnalysisDimension {
        key: "collaboration_mode",
        label: "协作模式",
        multi: false,
        hint: "",
        get: |r| single_opt(r.collaboration_mode.as_deref()),
    },
    AnalysisDimension {
        key: "cli_version",
        label: "CLI 版本",
        multi: false,
        hint: "",
        get: |r| single_opt(r.cli_version.as_deref()),
    },
    AnalysisDimension {
        key: "task_type",
        label: "任务类型",
        multi: false,
        hint: "",
        get: |r| single_opt(r.task_type.as_deref()),
    },
    AnalysisDimension {
        key: "person",
        label: "人员",
        multi: false,
        hint: "",
        get: |r| single_opt(Some(&r.c_person)),
    },
    AnalysisDimension {
        key: "project",
        label: "项目",
        multi: false,
        hint: "",
        get: |r| single_opt(Some(&r.c_project)),
    },
    AnalysisDimension {
        key: "skill",
        label: "Skill",
        multi: true,
        hint: "会话内调用过的 Skill（目前仅 Claude 源可解析）",
        get: |r| extract_variant_prefix(r, "Skill:"),
    },
    AnalysisDimension {
        key: "subagent",
        label: "子代理",
        multi: true,
        hint: "会话内派发过的 subagent 类型",
        get: extract_subagents,
    },
    AnalysisDimension {
        key: "mcp",
        label: "MCP / 插件",
        multi: true,
        hint: "从 mcp__<server>__<tool> 工具名派生，各数据源通用",
        get: extract_mcp_servers,
    },
];

pub fn find_dimension(key: &str) -> Option<&'static AnalysisDimension> {
    DIMENSIONS.iter().find(|d| d.key == key)
}

pub fn dimensions_payload() -> Value {
    let dims: Vec<Value> = DIMENSIONS
        .iter()
        .map(|d| {
            json!({
                "key": d.key,
                "label": d.label,
                "multi": d.multi,
                "hint": d.hint,
            })
        })
        .collect();
    let mets: Vec<Value> = METRICS
        .iter()
        .map(|m| {
            json!({
                "key": m.key,
                "label": m.label,
                "fmt": m.fmt,
                "higher_is_better": m.higher_is_better,
                "guardrail": m.guardrail,
                "hint": m.hint,
            })
        })
        .collect();
    json!({
        "dimensions": dims,
        "metrics": mets,
        "min_sessions": MIN_COHORT_SESSIONS,
    })
}

// ---------------------------------------------------------------------------
// Deterministic SplitMix64 PRNG (fixed seed = repeatable bootstrap intervals)
// ---------------------------------------------------------------------------
pub struct DeterministicRng {
    state: u64,
}

impl DeterministicRng {
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn randrange(&mut self, n: usize) -> usize {
        if n <= 1 {
            return 0;
        }
        (self.next_u64() % (n as u64)) as usize
    }
}

// ---------------------------------------------------------------------------
// Robust Statistics
// ---------------------------------------------------------------------------
pub fn median(vals: &[f64]) -> Option<f64> {
    if vals.is_empty() {
        return None;
    }
    let mut s = vals.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    median_sorted(&s)
}

fn median_sorted(s: &[f64]) -> Option<f64> {
    if s.is_empty() {
        return None;
    }
    let m = s.len() / 2;
    if s.len() % 2 == 1 {
        Some(s[m])
    } else {
        Some((s[m - 1] + s[m]) / 2.0)
    }
}

pub fn quantile(sorted_vals: &[f64], q: f64) -> f64 {
    if sorted_vals.is_empty() {
        return 0.0;
    }
    if sorted_vals.len() == 1 {
        return sorted_vals[0];
    }
    let pos = q * ((sorted_vals.len() - 1) as f64);
    let lo = pos.floor() as usize;
    let hi = (lo + 1).min(sorted_vals.len() - 1);
    let frac = pos - (lo as f64);
    sorted_vals[lo] * (1.0 - frac) + sorted_vals[hi] * frac
}

pub fn winsorized_mean(vals: &[f64], frac: f64) -> Option<f64> {
    if vals.is_empty() {
        return None;
    }
    let mut s = vals.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let lo = quantile(&s, frac);
    let hi = quantile(&s, 1.0 - frac);
    let sum: f64 = s.iter().map(|v| v.clamp(lo, hi)).sum();
    Some(sum / (s.len() as f64))
}

pub fn describe(vals: &[f64]) -> Value {
    if vals.is_empty() {
        return json!({
            "n": 0,
            "median": null,
            "winsor_mean": null,
            "p25": null,
            "p75": null,
            "min": null,
            "max": null,
        });
    }
    let mut s = vals.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    json!({
        "n": s.len(),
        "median": median_sorted(&s),
        "winsor_mean": winsorized_mean(&s, WINSOR_FRACTION),
        "p25": quantile(&s, 0.25),
        "p75": quantile(&s, 0.75),
        "min": s[0],
        "max": s[s.len() - 1],
    })
}

// ---------------------------------------------------------------------------
// Stratification & Bootstrap Comparison
// ---------------------------------------------------------------------------
pub fn size_bands(rows: &[UploadRow]) -> Vec<&'static str> {
    if rows.len() < 3 {
        return vec!["M"; rows.len()];
    }
    let mut vals: Vec<f64> = rows
        .iter()
        .map(|r| r.total_tokens.unwrap_or(0) as f64)
        .collect();
    vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let t1 = quantile(&vals, 1.0 / 3.0);
    let t2 = quantile(&vals, 2.0 / 3.0);
    rows.iter()
        .map(|r| {
            let v = r.total_tokens.unwrap_or(0) as f64;
            if v <= t1 {
                "S"
            } else if v <= t2 {
                "M"
            } else {
                "L"
            }
        })
        .collect()
}

pub fn stratum_key(row: &UploadRow, band: &str) -> String {
    let task = row
        .task_type
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("未标注");
    format!("{task}|{band}")
}

fn pooled_diff(strata: &[(Vec<f64>, Vec<f64>)]) -> Option<f64> {
    let mut num = 0.0;
    let mut den = 0.0;
    for (a, b) in strata {
        let (Some(ma), Some(mb)) = (median(a), median(b)) else {
            continue;
        };
        let w = ((a.len() * b.len()) as f64) / ((a.len() + b.len()) as f64);
        num += w * (ma - mb);
        den += w;
    }
    if den != 0.0 { Some(num / den) } else { None }
}

#[derive(Debug, Clone)]
pub struct GroupComparison {
    pub diff: Option<f64>,
    pub ci_low: Option<f64>,
    pub ci_high: Option<f64>,
    pub stratified: bool,
    pub strata_used: usize,
    pub effective_n_a: usize,
    pub effective_n_b: usize,
}

pub fn compare_groups(
    a_vals_by_stratum: &BTreeMap<String, Vec<f64>>,
    b_vals_by_stratum: &BTreeMap<String, Vec<f64>>,
    iters: usize,
) -> GroupComparison {
    let mut usable: Vec<(Vec<f64>, Vec<f64>)> = Vec::new();
    for (k, a_vs) in a_vals_by_stratum {
        if a_vs.len() < MIN_STRATUM_PER_SIDE {
            continue;
        }
        if let Some(b_vs) = b_vals_by_stratum.get(k) {
            if b_vs.len() >= MIN_STRATUM_PER_SIDE {
                usable.push((a_vs.clone(), b_vs.clone()));
            }
        }
    }

    let stratified = !usable.is_empty();
    if !stratified {
        let flat_a: Vec<f64> = a_vals_by_stratum
            .values()
            .flat_map(|vs| vs.iter().copied())
            .collect();
        let flat_b: Vec<f64> = b_vals_by_stratum
            .values()
            .flat_map(|vs| vs.iter().copied())
            .collect();
        if flat_a.is_empty() || flat_b.is_empty() {
            return GroupComparison {
                diff: None,
                ci_low: None,
                ci_high: None,
                stratified: false,
                strata_used: 0,
                effective_n_a: 0,
                effective_n_b: 0,
            };
        }
        usable = vec![(flat_a, flat_b)];
    }

    let effective_n_a: usize = usable.iter().map(|(a, _)| a.len()).sum();
    let effective_n_b: usize = usable.iter().map(|(_, b)| b.len()).sum();

    let Some(point) = pooled_diff(&usable) else {
        return GroupComparison {
            diff: None,
            ci_low: None,
            ci_high: None,
            stratified,
            strata_used: usable.len(),
            effective_n_a,
            effective_n_b,
        };
    };

    let mut rng = DeterministicRng::new(BOOTSTRAP_SEED);
    let mut draws = Vec::with_capacity(iters);
    for _ in 0..iters {
        let resampled: Vec<(Vec<f64>, Vec<f64>)> = usable
            .iter()
            .map(|(a, b)| {
                let ra: Vec<f64> = (0..a.len()).map(|_| a[rng.randrange(a.len())]).collect();
                let rb: Vec<f64> = (0..b.len()).map(|_| b[rng.randrange(b.len())]).collect();
                (ra, rb)
            })
            .collect();
        if let Some(d) = pooled_diff(&resampled) {
            draws.push(d);
        }
    }

    if draws.is_empty() {
        return GroupComparison {
            diff: Some(point),
            ci_low: None,
            ci_high: None,
            stratified,
            strata_used: usable.len(),
            effective_n_a,
            effective_n_b,
        };
    }

    draws.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    GroupComparison {
        diff: Some(point),
        ci_low: Some(quantile(&draws, CI_ALPHA / 2.0)),
        ci_high: Some(quantile(&draws, 1.0 - CI_ALPHA / 2.0)),
        stratified,
        strata_used: usable.len(),
        effective_n_a,
        effective_n_b,
    }
}

pub fn grade(n_a: usize, n_b: usize, cmp: &GroupComparison) -> &'static str {
    if n_a < MIN_COHORT_SESSIONS || n_b < MIN_COHORT_SESSIONS {
        return "insufficient";
    }
    let eff_a = if cmp.effective_n_a > 0 {
        cmp.effective_n_a
    } else {
        n_a
    };
    let eff_b = if cmp.effective_n_b > 0 {
        cmp.effective_n_b
    } else {
        n_b
    };
    if cmp.stratified && eff_a.min(eff_b) < MIN_COHORT_SESSIONS {
        return "weak";
    }
    let (Some(lo), Some(hi)) = (cmp.ci_low, cmp.ci_high) else {
        return "weak";
    };
    if lo <= 0.0 && 0.0 <= hi {
        return "none";
    }
    if !cmp.stratified || eff_a.min(eff_b) < 10 {
        return "moderate";
    }
    "strong"
}

pub fn grade_label(g: &str) -> &'static str {
    match g {
        "strong" => "证据较强",
        "moderate" => "证据中等",
        "weak" => "证据薄弱",
        "none" => "无显著差异",
        "insufficient" => "样本不足",
        _ => "样本不足",
    }
}

fn by_stratum_indices(
    rows: &[UploadRow],
    indices: &[usize],
    metric: &AnalysisMetric,
    bands: &[&str],
) -> BTreeMap<String, Vec<f64>> {
    let mut out: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    for &idx in indices {
        if let Some(v) = (metric.get)(&rows[idx]) {
            out.entry(stratum_key(&rows[idx], bands[idx]))
                .or_default()
                .push(v);
        }
    }
    out
}

pub fn session_only_rows(rows: &[UploadRow]) -> Vec<UploadRow> {
    rows.iter()
        .filter(|r| r.kind == "session")
        .cloned()
        .collect()
}

pub fn compare(
    raw_rows: &[UploadRow],
    dimension_key: &str,
    metric_key: &str,
) -> Result<Value, String> {
    let dim = find_dimension(dimension_key)
        .ok_or_else(|| format!("unknown dimension: {dimension_key}"))?;
    let metric =
        find_metric(metric_key).ok_or_else(|| format!("unknown metric: {metric_key}"))?;

    let filtered = session_only_rows(raw_rows);
    let rows: &[UploadRow] = &filtered;

    let bands = size_bands(rows);
    let mut members: HashMap<String, Vec<usize>> = HashMap::new();
    let mut label_order: Vec<String> = Vec::new();

    for (idx, r) in rows.iter().enumerate() {
        for lbl in (dim.get)(r) {
            if !members.contains_key(&lbl) {
                label_order.push(lbl.clone());
            }
            members.entry(lbl).or_default().push(idx);
        }
    }

    let mut cohorts: Vec<Value> = Vec::with_capacity(label_order.len());
    for label in label_order {
        let grp_idxs = &members[&label];
        let grp_set: HashSet<usize> = grp_idxs.iter().copied().collect();
        let rest_idxs: Vec<usize> = (0..rows.len()).filter(|i| !grp_set.contains(i)).collect();

        let vals: Vec<f64> = grp_idxs
            .iter()
            .filter_map(|&i| (metric.get)(&rows[i]))
            .collect();
        let rest_vals: Vec<f64> = rest_idxs
            .iter()
            .filter_map(|&i| (metric.get)(&rows[i]))
            .collect();

        let cmp = compare_groups(
            &by_stratum_indices(rows, grp_idxs, metric, &bands),
            &by_stratum_indices(rows, &rest_idxs, metric, &bands),
            BOOTSTRAP_ITERS,
        );
        let g = grade(vals.len(), rest_vals.len(), &cmp);
        let base = median(&rest_vals);
        let rel = match (cmp.diff, base) {
            (Some(d), Some(b)) if b != 0.0 => Some(d / b.abs()),
            _ => None,
        };

        let med_a = median(&vals);
        let med_b = base;
        let naive = match (med_a, med_b) {
            (Some(a), Some(b)) => Some(a - b),
            _ => None,
        };
        let naive_rel = match (naive, base) {
            (Some(n), Some(b)) if b != 0.0 => Some(n / b.abs()),
            _ => None,
        };

        let signed = cmp
            .diff
            .map(|d| if metric.higher_is_better { d } else { -d });

        let guardrails = guardrail_summary(rows, grp_idxs, &rest_idxs, &bands);

        cohorts.push(json!({
            "label": label,
            "sessions": grp_idxs.len(),
            "stats": describe(&vals),
            "contrast_stats": describe(&rest_vals),
            "diff": cmp.diff,
            "diff_oriented": signed,
            "rel_diff": rel,
            "naive_diff": naive,
            "naive_rel_diff": naive_rel,
            "ci_low": cmp.ci_low,
            "ci_high": cmp.ci_high,
            "stratified": cmp.stratified,
            "strata_used": cmp.strata_used,
            "grade": g,
            "grade_label": grade_label(g),
            "guardrails": guardrails,
        }));
    }

    cohorts.sort_by(|a, b| {
        let ga = a.get("grade").and_then(|v| v.as_str()).unwrap_or("");
        let gb = b.get("grade").and_then(|v| v.as_str()).unwrap_or("");
        let ca = matches!(ga, "strong" | "moderate");
        let cb = matches!(gb, "strong" | "moderate");
        match (ca, cb) {
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            (true, true) => {
                let ea = a
                    .get("diff_oriented")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(f64::NEG_INFINITY);
                let eb = b
                    .get("diff_oriented")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(f64::NEG_INFINITY);
                eb.partial_cmp(&ea).unwrap_or(std::cmp::Ordering::Equal)
            }
            (false, false) => {
                let orient = |v: Option<f64>| match v {
                    Some(x) => {
                        if metric.higher_is_better {
                            x
                        } else {
                            -x
                        }
                    }
                    None => f64::NEG_INFINITY,
                };
                let ma = orient(a.pointer("/stats/median").and_then(|v| v.as_f64()));
                let mb = orient(b.pointer("/stats/median").and_then(|v| v.as_f64()));
                mb.partial_cmp(&ma).unwrap_or(std::cmp::Ordering::Equal)
            }
        }
    });

    Ok(json!({
        "dimension": dimension_key,
        "dimension_label": dim.label,
        "multi": dim.multi,
        "metric": metric_key,
        "metric_label": metric.label,
        "higher_is_better": metric.higher_is_better,
        "fmt": metric.fmt,
        "min_sessions": MIN_COHORT_SESSIONS,
        "total_sessions": rows.len(),
        "cohorts": cohorts,
        "caveat": "观测数据、非随机分配：分层只能控住任务类型与会话规模两个混杂因素，无法排除「难题更常派给某个模型」这类选择偏差。结论为相关性，不是因果。",
    }))
}

fn guardrail_summary(
    rows: &[UploadRow],
    grp_idxs: &[usize],
    rest_idxs: &[usize],
    bands: &[&str],
) -> Value {
    let mut out = Map::new();
    for m in METRICS.iter().filter(|m| m.guardrail) {
        let vals: Vec<f64> = grp_idxs
            .iter()
            .filter_map(|&i| (m.get)(&rows[i]))
            .collect();
        let rest_vals: Vec<f64> = rest_idxs
            .iter()
            .filter_map(|&i| (m.get)(&rows[i]))
            .collect();
        let cmp = compare_groups(
            &by_stratum_indices(rows, grp_idxs, m, bands),
            &by_stratum_indices(rows, rest_idxs, m, bands),
            BOOTSTRAP_ITERS,
        );
        let g = grade(vals.len(), rest_vals.len(), &cmp);
        let signed = cmp.diff.map(|d| if m.higher_is_better { d } else { -d });
        out.insert(
            m.key.to_string(),
            json!({
                "label": m.label,
                "median": median(&vals),
                "contrast_median": median(&rest_vals),
                "diff_oriented": signed,
                "grade": g,
                "fmt": m.fmt,
            }),
        );
    }
    Value::Object(out)
}
