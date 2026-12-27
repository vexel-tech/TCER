//! Parallel project/session analysis & Two-Plane RealProject aggregation.
//!
//! Ported from `tcer/core/analyze.py` + `tcer/gui/app.py::real_projects_scan`:
//! - Uses `rayon` data-parallel scanning across sessions while preserving exact
//!   deterministic ordering and cooperative `AtomicBool` cancellation.
//! - Recomputes all aggregate ratios strictly as `sum(numerator) / sum(denominator)`
//!   (never averaging per-session ratios, preventing Simpson's paradox).
//! - Separates physical 6-source Native Execution Plane totals from T3 Orchestration
//!   Flow Plane coverage & non-overlapping deduplication in `real_projects_scan`.

use crate::cache;
use crate::cross_source;
use crate::loc::{SessionLoc, merge_session_locs};
use crate::metric_defs;
use crate::metrics::{self, ComputeOptions};
use crate::models::{
    ProjectRef, SessionMeta, SessionReport, SourcePlane, TokenUsage, source_plane,
};
use crate::parse_util::{norm_path, normcase_path};
use crate::paths::{self, project_has_sessions, ref_root};
use crate::pricing;
use crate::readers::{antigravity, claude, codex, omp, opencode, pi, t3};
use chrono::{Local, NaiveDate, TimeZone};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub const CROSS_SOURCE_MIN_CELL: usize = 3;

#[derive(Debug, Clone)]
pub enum AnalyzeError {
    Cancelled,
    NotFound(String),
    InvalidDate(String),
}

impl fmt::Display for AnalyzeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AnalyzeError::Cancelled => write!(f, "analysis cancelled"),
            AnalyzeError::NotFound(msg) => write!(f, "{msg}"),
            AnalyzeError::InvalidDate(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for AnalyzeError {}

#[derive(Debug, Clone, Default)]
pub struct AnalyzeOptions<'a> {
    pub source: &'a str,
    pub project_ref: Option<&'a ProjectRef>,
    pub session: Option<&'a str>,
    pub no_subagents: bool,
    pub no_loc: bool,
    pub task_type: Option<&'a str>,
    pub baseline_tcer: Option<f64>,
    pub baseline_cpe: Option<f64>,
    pub since: Option<&'a str>,
    pub until: Option<&'a str>,
    pub cancel_flag: Option<&'a AtomicBool>,
    pub exclude_keys: Option<&'a HashSet<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectAnalysis {
    pub project_hash: String,
    pub reports: Vec<SessionReport>,
    pub aggregate: SessionReport,
    pub code_dir: Option<PathBuf>,
    pub n_sessions: usize,
    pub n_subagents: usize,
    pub n_killed_subagents: i64,
    pub source: String,
    pub plane: SourcePlane,
    pub project_ref: Option<ProjectRef>,
}

// ---------------------------------------------------------------------------
// Project-level cross-session analytics (`file_hotspots`, `model_switch_stats`, `tool_profile`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileHotspot {
    pub path: String,
    pub sessions: i64,
    pub ops: i64,
    pub churn_sessions: i64,
    pub last_touched: Option<i64>,
}

fn is_hotspot_mutation_tool(tool: &str) -> bool {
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
    )
}

pub fn file_hotspots(reports: &[SessionReport], top_n: usize) -> Vec<FileHotspot> {
    let mut order: Vec<String> = Vec::new();
    let mut seen_order: HashSet<String> = HashSet::new();
    let mut info: HashMap<String, FileHotspot> = HashMap::new();
    for r in reports {
        let mut session_edits: BTreeMap<String, i64> = BTreeMap::new();
        for op in &r.usage.tool_ops {
            if !op.path.is_empty() && is_hotspot_mutation_tool(&op.tool) {
                if seen_order.insert(op.path.clone()) {
                    order.push(op.path.clone());
                }
                *session_edits.entry(op.path.clone()).or_insert(0) += 1;
            }
        }
        if let Some(hcd) = &r.high_churn_details {
            for (fp, &cnt) in hcd {
                if seen_order.insert(fp.clone()) {
                    order.push(fp.clone());
                }
                let entry = session_edits.entry(fp.clone()).or_insert(0);
                *entry = (*entry).max(cnt);
            }
        }
        if session_edits.is_empty()
            && r.usage.tool_ops.is_empty()
            && (r.code_added.unwrap_or(0) > 0 || r.code_deleted.unwrap_or(0) > 0)
        {
            if let Some(ftd) = &r.files_touched_details {
                for (fp, &ops) in ftd {
                    if seen_order.insert(fp.clone()) {
                        order.push(fp.clone());
                    }
                    session_edits.insert(fp.clone(), ops);
                }
            }
        }
        if session_edits.is_empty() {
            continue;
        }
        let ts = r.usage.started_at;
        for (fp, ops) in session_edits {
            let entry = info.entry(fp.clone()).or_insert_with(|| FileHotspot {
                path: fp.clone(),
                sessions: 0,
                ops: 0,
                churn_sessions: 0,
                last_touched: None,
            });
            entry.sessions += 1;
            entry.ops += ops;
            if r.high_churn_details
                .as_ref()
                .is_some_and(|m| m.contains_key(&fp))
            {
                entry.churn_sessions += 1;
            }
            if let Some(t) = ts {
                if t != 0 && entry.last_touched.is_none_or(|prev| t > prev) {
                    entry.last_touched = Some(t);
                }
            }
        }
    }
    let mut out: Vec<(usize, FileHotspot)> = order
        .into_iter()
        .enumerate()
        .filter_map(|(idx, fp)| info.remove(&fp).map(|h| (idx, h)))
        .collect();
    out.sort_by(|(ia, a), (ib, b)| {
        b.sessions
            .cmp(&a.sessions)
            .then_with(|| b.ops.cmp(&a.ops))
            .then_with(|| ia.cmp(ib))
    });
    out.into_iter().take(top_n).map(|(_, h)| h).collect()
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelSwitchStats {
    pub switch_sessions: usize,
    pub single_model_sessions: usize,
    pub switch_count: usize,
    pub delegations: usize,
    pub escalations: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelTransitionRow {
    pub from_model: String,
    pub from_label: String,
    pub to_model: String,
    pub to_label: String,
    pub count: usize,
    /// `"delegation"` | `"escalation"` | `"lateral"`
    pub kind: String,
}

pub fn model_transitions(reports: &[SessionReport]) -> Vec<ModelTransitionRow> {
    let mut pair_counts: BTreeMap<(String, String), usize> = BTreeMap::new();
    for r in reports {
        let mut uniq: Vec<String> = Vec::new();
        for t in &r.usage.turn_stats {
            if t.model.is_empty() {
                continue;
            }
            let norm = {
                let n = pricing::normalize(&t.model);
                if n.is_empty() {
                    t.model.clone()
                } else {
                    n
                }
            };
            if uniq.last() != Some(&norm) {
                uniq.push(norm);
            }
        }
        for pair in uniq.windows(2) {
            *pair_counts
                .entry((pair[0].clone(), pair[1].clone()))
                .or_insert(0) += 1;
        }
    }
    let mut rows: Vec<ModelTransitionRow> = pair_counts
        .into_iter()
        .map(|((a, b), count)| {
            let kind = if pricing::table_key(Some(&a)).is_some()
                && pricing::table_key(Some(&b)).is_some()
            {
                let pa = pricing::resolve(Some(&a)).output;
                let pb = pricing::resolve(Some(&b)).output;
                if (pa - pb).abs() < f64::EPSILON {
                    "lateral"
                } else if pb < pa {
                    "delegation"
                } else {
                    "escalation"
                }
            } else {
                "lateral"
            };
            ModelTransitionRow {
                from_label: pricing::label(Some(&a)),
                to_label: pricing::label(Some(&b)),
                from_model: a,
                to_model: b,
                count,
                kind: kind.to_string(),
            }
        })
        .collect();
    rows.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.from_model.cmp(&b.from_model))
            .then_with(|| a.to_model.cmp(&b.to_model))
    });
    rows
}

pub fn model_switch_stats(reports: &[SessionReport]) -> ModelSwitchStats {
    let mut out = ModelSwitchStats::default();
    for r in reports {
        let mut uniq: Vec<&str> = Vec::new();
        for t in &r.usage.turn_stats {
            if !t.model.is_empty() && uniq.last().copied() != Some(t.model.as_str()) {
                uniq.push(t.model.as_str());
            }
        }
        if uniq.len() <= 1 {
            if !uniq.is_empty() {
                out.single_model_sessions += 1;
            }
            continue;
        }
        out.switch_sessions += 1;
        for pair in uniq.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            out.switch_count += 1;
            if pricing::table_key(Some(a)).is_none() || pricing::table_key(Some(b)).is_none() {
                continue;
            }
            let pa = pricing::resolve(Some(a)).output;
            let pb = pricing::resolve(Some(b)).output;
            if (pa - pb).abs() < f64::EPSILON {
                continue;
            }
            if pb < pa {
                out.delegations += 1;
            } else {
                out.escalations += 1;
            }
        }
    }
    out
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolProfile {
    pub skills: Vec<(String, i64)>,
    pub agents: Vec<(String, i64)>,
    pub mcp: Vec<(String, i64)>,
    pub skills_sessions: usize,
    pub mcp_sessions: usize,
}

pub fn tool_profile(reports: &[SessionReport]) -> ToolProfile {
    let mut skills: BTreeMap<String, i64> = BTreeMap::new();
    let mut agents: BTreeMap<String, i64> = BTreeMap::new();
    let mut mcp: BTreeMap<String, i64> = BTreeMap::new();
    let mut skills_sessions = 0usize;
    let mut mcp_sessions = 0usize;

    for r in reports {
        let u = &r.usage;
        let mut has_skill = false;
        let mut has_mcp = false;
        for (key, &cnt) in &u.tool_variants {
            if let Some(rest) = key.strip_prefix("Skill:") {
                *skills.entry(rest.to_string()).or_insert(0) += cnt;
                has_skill = true;
            } else if let Some(rest) = key
                .strip_prefix("Agent:")
                .or_else(|| key.strip_prefix("Task:"))
            {
                *agents.entry(rest.to_string()).or_insert(0) += cnt;
            }
        }
        for (key, &cnt) in &u.mcp_calls_by_attr {
            *mcp.entry(key.clone()).or_insert(0) += cnt;
            has_mcp = true;
        }
        if has_skill {
            skills_sessions += 1;
        }
        if has_mcp {
            mcp_sessions += 1;
        }
    }

    let sort_desc = |m: BTreeMap<String, i64>| -> Vec<(String, i64)> {
        let mut v: Vec<(String, i64)> = m.into_iter().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v
    };

    ToolProfile {
        skills: sort_desc(skills),
        agents: sort_desc(agents),
        mcp: sort_desc(mcp),
        skills_sessions,
        mcp_sessions,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrossSourceModelCell {
    pub source: String,
    pub n: usize,
    pub tcer: Option<f64>,
    pub cpe: Option<f64>,
    pub pbar: Option<f64>,
    pub chr: Option<f64>,
    pub score: Option<f64>,
    pub net_loc: Option<f64>,
    pub tools_per_100loc: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrossSourceModelRow {
    pub model: String,
    pub label: String,
    pub tokens: i64,
    pub sources: Vec<CrossSourceModelCell>,
}

fn median_f64(mut xs: Vec<f64>) -> Option<f64> {
    xs.retain(|v| v.is_finite());
    if xs.is_empty() {
        return None;
    }
    xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = xs.len();
    if n % 2 == 1 {
        Some(xs[n / 2])
    } else {
        Some((xs[n / 2 - 1] + xs[n / 2]) / 2.0)
    }
}

fn dominant_model_key(u: &TokenUsage) -> Option<String> {
    if u.per_model.is_empty() {
        return None;
    }
    let (best_k, _) = u.per_model.iter().max_by_key(|(_, mu)| {
        mu.input_tokens
            + mu.output_tokens
            + mu.cache_creation_input_tokens
            + mu.cache_read_input_tokens
    })?;
    let norm = pricing::normalize(best_k);
    if !norm.is_empty() {
        Some(norm)
    } else if !best_k.is_empty() {
        Some(best_k.clone())
    } else {
        None
    }
}

pub fn cross_source_models(reports: &[SessionReport]) -> Vec<CrossSourceModelRow> {
    let mut buckets: BTreeMap<String, BTreeMap<String, Vec<&SessionReport>>> = BTreeMap::new();
    for r in reports {
        if r.tcer.is_none() || r.net_loc.unwrap_or(0) <= 0 {
            continue;
        }
        let Some(key) = dominant_model_key(&r.usage) else {
            continue;
        };
        let src = if r.meta.source.is_empty() {
            "claude".to_string()
        } else {
            r.meta.source.clone()
        };
        buckets
            .entry(key)
            .or_default()
            .entry(src)
            .or_default()
            .push(r);
    }

    let mut out: Vec<CrossSourceModelRow> = Vec::new();
    for (key, by_src) in buckets {
        let mut cells: Vec<(String, Vec<&SessionReport>)> = by_src
            .into_iter()
            .filter(|(_, rs)| rs.len() >= CROSS_SOURCE_MIN_CELL)
            .collect();
        if cells.len() < 2 {
            continue;
        }
        cells.sort_by(|a, b| {
            let ta: i64 = a.1.iter().map(|r| r.usage.total()).sum();
            let tb: i64 = b.1.iter().map(|r| r.usage.total()).sum();
            tb.cmp(&ta).then_with(|| a.0.cmp(&b.0))
        });

        let mut total_tokens = 0i64;
        let mut srcs: Vec<CrossSourceModelCell> = Vec::with_capacity(cells.len());
        for (src, rs) in cells {
            total_tokens += rs.iter().map(|r| r.usage.total()).sum::<i64>();
            srcs.push(CrossSourceModelCell {
                source: src,
                n: rs.len(),
                tcer: median_f64(rs.iter().filter_map(|r| r.tcer).collect()),
                cpe: median_f64(rs.iter().filter_map(|r| r.cpe).collect()),
                pbar: median_f64(
                    rs.iter()
                        .filter_map(|r| {
                            let tot = r.usage.total();
                            if r.cost != 0.0 && tot != 0 {
                                Some(r.cost / ((tot as f64) / 1e6))
                            } else {
                                None
                            }
                        })
                        .collect(),
                ),
                chr: median_f64(rs.iter().filter_map(|r| r.chr).collect()),
                score: median_f64(rs.iter().filter_map(|r| r.score).collect()),
                net_loc: median_f64(
                    rs.iter()
                        .filter_map(|r| r.net_loc.filter(|&n| n != 0).map(|n| n as f64))
                        .collect(),
                ),
                tools_per_100loc: median_f64(
                    rs.iter()
                        .filter_map(|r| {
                            let nl = r.net_loc.unwrap_or(0);
                            let tc: i64 = r.usage.tool_calls.values().sum();
                            if nl > 0 && tc > 0 {
                                Some((tc as f64) / ((nl as f64) / 100.0))
                            } else {
                                None
                            }
                        })
                        .collect(),
                ),
            });
        }
        out.push(CrossSourceModelRow {
            label: pricing::label(Some(&key)),
            model: key,
            tokens: total_tokens,
            sources: srcs,
        });
    }
    out.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.model.cmp(&b.model)));
    out
}

// ---------------------------------------------------------------------------
// RealProject grouping & Two-Plane RealProject ledger
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RealProject {
    pub key: String,
    pub display: String,
    pub refs: Vec<ProjectRef>,
}

fn claude_hash_of_cwd(cwd: &str) -> String {
    let s = norm_path(cwd);
    paths::encode_hash(&s).to_lowercase()
}

pub fn resolve_claude_key_to_cwd(key: &str) -> Option<String> {
    let bytes = key.as_bytes();
    let (drive, remainder) =
        if bytes.len() >= 4 && bytes[0].is_ascii_alphabetic() && &bytes[1..3] == b"--" {
            (
                format!("{}:\\", (bytes[0] as char).to_ascii_uppercase()),
                &key[3..],
            )
        } else if let Some(rest) = key.strip_prefix('-') {
            ("/".to_string(), rest)
        } else {
            return None;
        };

    let tokens: Vec<&str> = remainder.split('-').filter(|t| !t.is_empty()).collect();
    let mut cur = PathBuf::from(&drive);
    if !cur.exists() {
        return None;
    }

    let mut i = 0usize;
    let n = tokens.len();
    while i < n {
        let mut matched = false;
        for j in (i + 1..=n).rev() {
            let cand_name = tokens[i..j].join("-");
            let cand_path = cur.join(&cand_name);
            if cand_path.exists() {
                cur = cand_path;
                i = j;
                matched = true;
                break;
            }
        }
        if !matched {
            return None;
        }
    }
    Some(cur.to_string_lossy().into_owned())
}

fn claude_ref_cwd(r: &ProjectRef) -> Option<String> {
    let roots = ref_root(r).map(|rt| vec![rt]);
    let files = claude::discover_jsonl(Some(&r.key), roots.as_deref());
    if let Some(main) = files.iter().find(|f| !claude::is_subagent(f)) {
        if let Some(cwd) = claude::read_session_meta(main).cwd.filter(|c| !c.is_empty()) {
            return Some(cwd);
        }
    }
    resolve_claude_key_to_cwd(&r.key)
}

fn display_cwd(cwd: &str) -> String {
    let bytes = cwd.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        let mut chars = cwd.chars();
        if let Some(first) = chars.next() {
            return format!("{}{}", first.to_ascii_uppercase(), chars.as_str());
        }
    }
    cwd.to_string()
}

pub fn real_projects(refs: &[ProjectRef]) -> Vec<RealProject> {
    let mut known_cwds: HashMap<String, String> = HashMap::new();
    for r in refs {
        if let Some(cwd) = r.cwd.as_deref().filter(|c| !c.is_empty()) {
            known_cwds.insert(claude_hash_of_cwd(cwd), cwd.to_string());
        }
    }

    let mut group_order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, RealProject> = HashMap::new();
    let mut single_order: Vec<String> = Vec::new();
    let mut singles: HashMap<String, RealProject> = HashMap::new();

    for r in refs {
        let mut cwd = r.cwd.clone().filter(|c| !c.is_empty());
        if cwd.is_none() && r.source == "claude" {
            cwd = claude_ref_cwd(r);
            if cwd.is_none() {
                if let Some(mapped) = known_cwds.get(&r.key.to_lowercase()) {
                    cwd = Some(mapped.clone());
                }
            }
        }
        let Some(cwd_str) = cwd.filter(|c| !c.is_empty()) else {
            let s_key = format!("ref:{}:{}", r.source, r.key);
            let disp = if r.display_name.is_empty() {
                r.key.clone()
            } else {
                r.display_name.clone()
            };
            let sg = singles.entry(s_key.clone()).or_insert_with(|| {
                single_order.push(s_key);
                RealProject {
                    key: format!("ref:{}:{}", r.source, r.key),
                    display: disp,
                    refs: Vec::new(),
                }
            });
            sg.refs.push(r.clone());
            continue;
        };

        let key = normcase_path(&cwd_str);
        let g = groups.entry(key.clone()).or_insert_with(|| {
            group_order.push(key.clone());
            RealProject {
                key,
                display: display_cwd(&cwd_str),
                refs: Vec::new(),
            }
        });
        g.refs.push(r.clone());
    }

    let mut out: Vec<RealProject> = group_order
        .into_iter()
        .filter_map(|k| groups.remove(&k))
        .chain(single_order.into_iter().filter_map(|k| singles.remove(&k)))
        .collect();
    out.sort_by(|a, b| {
        b.refs
            .len()
            .cmp(&a.refs.len())
            .then_with(|| a.display.to_lowercase().cmp(&b.display.to_lowercase()))
    });
    out
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RealProjectDedupeInfo {
    pub scope: String,
    pub tokens: i64,
    pub cost: f64,
    pub linked: usize,
    pub loc_net: i64,
    pub loc_linked: usize,
    pub user_msgs: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RealProjectRefRow {
    pub source: String,
    pub plane: SourcePlane,
    pub label: String,
    pub sub: String,
    pub n: usize,
    pub requests: i64,
    pub user_msgs: i64,
    pub tokens: i64,
    pub cost: f64,
    pub net: i64,
    pub tcer: Option<f64>,
    pub cpe: Option<f64>,
    pub chr: Option<f64>,
    pub dedupe: Option<RealProjectDedupeInfo>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PlaneAggregateMetrics {
    pub n: usize,
    pub requests: i64,
    pub user_msgs: i64,
    pub tokens: i64,
    #[serde(default)]
    pub cache_read_tokens: i64,
    #[serde(default)]
    pub total_input_tokens: i64,
    pub cost: f64,
    pub net: i64,
    pub tcer: Option<f64>,
    pub cpe: Option<f64>,
    pub chr: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OrchestrationPlaneSummary {
    pub t3_tasks: usize,
    pub raw_tokens: i64,
    pub raw_cost: f64,
    pub raw_net: i64,
    pub residual_tokens: i64,
    pub residual_cost: f64,
    pub residual_net: i64,
    pub dedupe_tokens: i64,
    pub dedupe_cost: f64,
    pub dedupe_loc: i64,
    pub dedupe_user_msgs: i64,
    pub linked_visible_executions: usize,
    pub t3_only_executions: usize,
    pub conflict_tokens: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RealProjectTotals {
    pub n: usize,
    pub tasks: usize,
    pub executions: usize,
    pub t3_tasks: usize,
    pub native_tasks: usize,
    pub visible_executions: usize,
    pub linked_visible_executions: usize,
    pub t3_only_executions: usize,
    pub tokens: i64,
    #[serde(default)]
    pub cache_read_tokens: i64,
    #[serde(default)]
    pub total_input_tokens: i64,
    pub cost: f64,
    pub net: i64,
    pub requests: i64,
    pub user_msgs: i64,
    pub tcer: Option<f64>,
    pub cpe: Option<f64>,
    pub chr: Option<f64>,
    pub dedupe_tokens: i64,
    pub dedupe_cost: f64,
    pub dedupe_linked: usize,
    pub dedupe_loc: i64,
    pub dedupe_loc_linked: usize,
    pub dedupe_user_msgs: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RealProjectSummaryRow {
    pub key: String,
    pub display: String,
    pub refs: Vec<RealProjectRefRow>,
    /// Plane 1: Physical 6-source Native Harness Totals (pure execution ground truth).
    pub native_totals: PlaneAggregateMetrics,
    /// Plane 2: Orchestration Flow Control-Plane Coverage & Reconciliation Ledger.
    pub orchestration: OrchestrationPlaneSummary,
    /// Unified deduplicated totals across both planes (`sum(numerator) / sum(denominator)`).
    pub totals: RealProjectTotals,
}

/// Scan and aggregate all non-empty project cards grouped by normalized real workspace directory,
/// preserving both the Two-Plane separation (`native_totals` vs `orchestration`) and exact
/// non-overlapping deduplicated project totals (`totals`).
pub fn real_projects_scan(
    projects: &[ProjectRef],
    since: Option<&str>,
    until: Option<&str>,
    hidden_by_source: Option<&HashMap<String, HashSet<String>>>,
    cancel_flag: Option<&AtomicBool>,
) -> Result<(Vec<RealProjectSummaryRow>, usize), AnalyzeError> {
    let active_refs: Vec<ProjectRef> = projects
        .iter()
        .filter(|p| project_has_sessions(p))
        .cloned()
        .collect();
    let groups = real_projects(&active_refs);
    let mut rows: Vec<RealProjectSummaryRow> = Vec::new();
    let mut errors = 0usize;

    for g in groups {
        check_cancel(cancel_flag)?;
        let analyzed: Vec<Result<(ProjectRef, ProjectAnalysis), AnalyzeError>> = g
            .refs
            .par_iter()
            .map(|r| {
                check_cancel(cancel_flag)?;
                let ex = hidden_by_source.and_then(|m| m.get(&r.source));
                let res = analyze_project(
                    &r.key,
                    &AnalyzeOptions {
                        source: &r.source,
                        project_ref: Some(r),
                        task_type: Some("auto"),
                        since,
                        until,
                        cancel_flag,
                        exclude_keys: ex,
                        ..AnalyzeOptions::default()
                    },
                )?;
                Ok((r.clone(), res))
            })
            .collect();

        let mut ref_results: Vec<(ProjectRef, ProjectAnalysis)> = Vec::new();
        for item in analyzed {
            match item {
                Ok(pair) => ref_results.push(pair),
                Err(AnalyzeError::Cancelled) => return Err(AnalyzeError::Cancelled),
                Err(_) => errors += 1,
            }
        }
        if ref_results.is_empty() {
            continue;
        }

        let present_native: HashSet<(String, String)> = ref_results
            .iter()
            .filter(|(r, _)| r.source != "t3")
            .flat_map(|(r, a)| {
                a.reports.iter().filter_map(move |rep| {
                    rep.meta
                        .session_id
                        .as_ref()
                        .filter(|s| !s.is_empty())
                        .map(|sid| (r.source.clone(), sid.clone()))
                })
            })
            .collect();

        let t3_recon_all: Vec<_> = ref_results
            .iter()
            .filter(|(r, _)| r.source == "t3")
            .flat_map(|(_, a)| a.reports.iter().flat_map(|rep| rep.reconciliation.iter()))
            .cloned()
            .collect();
        let linked_native_keys: HashSet<(String, String)> = t3_recon_all
            .iter()
            .map(|r| (r.source.clone(), r.native_id.clone()))
            .collect();
        let ledger = cross_source::reconciliation_ledger(&t3_recon_all);

        let mut ref_rows: Vec<RealProjectRefRow> = Vec::new();
        let mut tot = RealProjectTotals::default();
        let mut native_tot = PlaneAggregateMetrics::default();
        let mut orch = OrchestrationPlaneSummary {
            conflict_tokens: ledger.conflict,
            ..OrchestrationPlaneSummary::default()
        };
        let (mut sum_cr, mut sum_inp, mut sum_cw) = (0i64, 0i64, 0i64);
        let (mut nat_cr, mut nat_inp, mut nat_cw) = (0i64, 0i64, 0i64);
        let mut t3_task_count = 0usize;
        let mut visible_native_keys: HashSet<(String, String)> = HashSet::new();

        for (r, a) in &ref_results {
            let agg = &a.aggregate;
            let mut u = agg.usage.clone();
            let mut cost = agg.cost;
            let mut net_loc = agg.net_loc.unwrap_or(0);
            let mut dedupe_info: Option<RealProjectDedupeInfo> = None;

            if r.source == "t3" {
                t3_task_count += a.n_sessions;
                orch.raw_tokens += u.total();
                orch.raw_cost += cost;
                orch.raw_net += net_loc;

                let recon_rows: Vec<_> = a
                    .reports
                    .iter()
                    .flat_map(|rep| rep.reconciliation.iter().cloned())
                    .collect();
                let adj = cross_source::dedupe_adjustments(&recon_rows, &present_native);
                if !adj.keys.is_empty() || !adj.loc_keys.is_empty() || adj.user_msg_overlap > 0 {
                    let dup_tok = adj.usage.total();
                    u = cross_source::subtract_usage(&u, &adj.usage);
                    cost = (cost - adj.cost_usd).max(0.0);
                    net_loc -= adj.loc_net;
                    u.user_msgs = (u.user_msgs - adj.user_msg_overlap).max(0);
                    dedupe_info = Some(RealProjectDedupeInfo {
                        scope: "token_cost_loc_exact".to_string(),
                        tokens: dup_tok,
                        cost: adj.cost_usd,
                        linked: adj.keys.len(),
                        loc_net: adj.loc_net,
                        loc_linked: adj.loc_keys.len(),
                        user_msgs: adj.user_msg_overlap,
                    });
                    tot.dedupe_tokens += dup_tok;
                    tot.dedupe_cost += adj.cost_usd;
                    tot.dedupe_linked += adj.keys.len();
                    tot.dedupe_loc += adj.loc_net;
                    tot.dedupe_loc_linked += adj.loc_keys.len();
                    tot.dedupe_user_msgs += adj.user_msg_overlap;

                    orch.dedupe_tokens += dup_tok;
                    orch.dedupe_cost += adj.cost_usd;
                    orch.dedupe_loc += adj.loc_net;
                    orch.dedupe_user_msgs += adj.user_msg_overlap;
                }
                orch.residual_tokens += u.total();
                orch.residual_cost += cost;
                orch.residual_net += net_loc;
            } else {
                for rep in &a.reports {
                    if let Some(sid) = rep.meta.session_id.as_ref().filter(|s| !s.is_empty()) {
                        visible_native_keys.insert((r.source.clone(), sid.clone()));
                    }
                }
                native_tot.n += a.n_sessions;
                native_tot.tokens += u.total();
                native_tot.cost += cost;
                native_tot.net += net_loc;
                native_tot.requests += u.assistant_msgs;
                native_tot.user_msgs += u.user_msgs;
                nat_cr += u.cache_read_input_tokens;
                nat_inp += u.input_tokens;
                nat_cw += u.cache_creation_input_tokens;
            }

            tot.n += a.n_sessions;
            tot.tokens += u.total();
            tot.cost += cost;
            tot.net += net_loc;
            tot.requests += u.assistant_msgs;
            tot.user_msgs += u.user_msgs;
            sum_cr += u.cache_read_input_tokens;
            sum_inp += u.input_tokens;
            sum_cw += u.cache_creation_input_tokens;

            let sub = if r.source == "claude" {
                r.config_root
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| r.key.clone())
            } else {
                r.key.clone()
            };
            let denom = u.total_input();
            let u_tot = u.total();
            ref_rows.push(RealProjectRefRow {
                source: r.source.clone(),
                plane: source_plane(&r.source),
                label: String::new(),
                sub,
                n: a.n_sessions,
                requests: u.assistant_msgs,
                user_msgs: u.user_msgs,
                tokens: u_tot,
                cost,
                net: net_loc,
                tcer: if u_tot != 0 {
                    Some((net_loc as f64) / ((u_tot as f64) / 1e6))
                } else {
                    None
                },
                cpe: if net_loc > 0 {
                    Some(cost / (net_loc as f64) * 1000.0)
                } else {
                    None
                },
                chr: if denom != 0 {
                    Some((u.cache_read_input_tokens as f64) / (denom as f64))
                } else {
                    None
                },
                dedupe: dedupe_info,
            });
        }

        let mut src_count: HashMap<String, usize> = HashMap::new();
        for r in &ref_rows {
            *src_count.entry(r.source.clone()).or_insert(0) += 1;
        }
        for r in &mut ref_rows {
            let base_lbl = metric_defs::SOURCE_LABELS
                .iter()
                .find(|(k, _)| *k == r.source)
                .map(|(_, v)| *v)
                .unwrap_or(&r.source);
            let mut label = base_lbl.to_string();
            if src_count.get(&r.source).copied().unwrap_or(0) > 1 {
                label.push_str(&format!("（{}）", r.sub));
            }
            if r.dedupe.is_some() {
                label.push_str("（已去重）");
            }
            r.label = label;
        }

        let (task_units, execution_units) = cross_source::task_execution_counts(
            t3_task_count,
            &visible_native_keys,
            &linked_native_keys,
        );
        tot.tasks = task_units;
        tot.executions = execution_units;
        tot.t3_tasks = t3_task_count;
        tot.native_tasks = visible_native_keys.difference(&linked_native_keys).count();
        tot.visible_executions = visible_native_keys.len();
        tot.linked_visible_executions =
            visible_native_keys.intersection(&linked_native_keys).count();
        tot.t3_only_executions = linked_native_keys.difference(&visible_native_keys).count();

        orch.t3_tasks = t3_task_count;
        orch.linked_visible_executions = tot.linked_visible_executions;
        orch.t3_only_executions = tot.t3_only_executions;

        let denom_in = sum_inp + sum_cw + sum_cr;
        tot.cache_read_tokens = sum_cr;
        tot.total_input_tokens = denom_in;
        tot.chr = if denom_in != 0 {
            Some((sum_cr as f64) / (denom_in as f64))
        } else {
            None
        };
        tot.tcer = if tot.tokens != 0 {
            Some((tot.net as f64) / ((tot.tokens as f64) / 1e6))
        } else {
            None
        };
        tot.cpe = if tot.net > 0 {
            Some(tot.cost / (tot.net as f64) * 1000.0)
        } else {
            None
        };

        let nat_denom = nat_inp + nat_cw + nat_cr;
        native_tot.cache_read_tokens = nat_cr;
        native_tot.total_input_tokens = nat_denom;
        native_tot.chr = if nat_denom != 0 {
            Some((nat_cr as f64) / (nat_denom as f64))
        } else {
            None
        };
        native_tot.tcer = if native_tot.tokens != 0 {
            Some((native_tot.net as f64) / ((native_tot.tokens as f64) / 1e6))
        } else {
            None
        };
        native_tot.cpe = if native_tot.net > 0 {
            Some(native_tot.cost / (native_tot.net as f64) * 1000.0)
        } else {
            None
        };

        rows.push(RealProjectSummaryRow {
            key: g.key,
            display: g.display,
            refs: ref_rows,
            native_totals: native_tot,
            orchestration: orch,
            totals: tot,
        });
    }

    Ok((rows, errors))
}

// ---------------------------------------------------------------------------
// Core per-project analysis (`analyze_project`)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct MetricCtx<'a> {
    task_type: &'a str,
    baseline_tcer: f64,
    baseline_cpe: f64,
    auto_infer: bool,
}

#[derive(Default)]
struct LocTotals {
    added: i64,
    deleted: i64,
    unseen: i64,
    rework: i64,
    test_added: i64,
    test_deleted: i64,
    doc_added: i64,
    doc_deleted: i64,
    file_edit_counts: BTreeMap<String, i64>,
}

impl LocTotals {
    fn accumulate(&mut self, sloc: &SessionLoc) {
        self.added += sloc.added;
        self.deleted += sloc.deleted;
        self.unseen += sloc.unseen_writes;
        self.rework += sloc.rework_deleted;
        self.test_added += sloc.test_added;
        self.test_deleted += sloc.test_deleted;
        self.doc_added += sloc.doc_added;
        self.doc_deleted += sloc.doc_deleted;
        for (fp, &cnt) in &sloc.file_edit_counts {
            *self.file_edit_counts.entry(fp.clone()).or_insert(0) += cnt;
        }
    }

    fn into_sloc(self) -> SessionLoc {
        let mut sl = SessionLoc {
            added: self.added,
            deleted: self.deleted,
            unseen_writes: self.unseen,
            rework_deleted: self.rework,
            test_added: self.test_added,
            test_deleted: self.test_deleted,
            doc_added: self.doc_added,
            doc_deleted: self.doc_deleted,
            file_edit_counts: self.file_edit_counts,
            high_churn_files: 0,
        };
        sl.recompute_high_churn(3);
        sl
    }
}

#[inline]
fn check_cancel(flag: Option<&AtomicBool>) -> Result<(), AnalyzeError> {
    if flag.is_some_and(|f| f.load(Ordering::Relaxed)) {
        Err(AnalyzeError::Cancelled)
    } else {
        Ok(())
    }
}

pub fn parse_date_to_ms(date_str: &str, end_of_day: bool) -> Result<i64, AnalyzeError> {
    let date = NaiveDate::parse_from_str(date_str.trim(), "%Y-%m-%d").map_err(|_| {
        AnalyzeError::InvalidDate(format!(
            "Invalid date format '{date_str}' (expected YYYY-MM-DD)"
        ))
    })?;
    let naive_dt = if end_of_day {
        date.and_hms_micro_opt(23, 59, 59, 999_999)
    } else {
        date.and_hms_opt(0, 0, 0)
    }
    .ok_or_else(|| AnalyzeError::InvalidDate(format!("Invalid date '{date_str}'")))?;
    let local_dt = Local
        .from_local_datetime(&naive_dt)
        .earliest()
        .or_else(|| Local.from_local_datetime(&naive_dt).latest())
        .ok_or_else(|| AnalyzeError::InvalidDate(format!("Ambiguous local date '{date_str}'")))?;
    Ok(local_dt.timestamp_millis())
}

fn parse_window_bounds(
    since: Option<&str>,
    until: Option<&str>,
) -> Result<(Option<i64>, Option<i64>), AnalyzeError> {
    let since_ms = match since.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => Some(parse_date_to_ms(s, false)?),
        None => None,
    };
    let until_ms = match until.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => Some(parse_date_to_ms(s, true)?),
        None => None,
    };
    Ok((since_ms, until_ms))
}

fn usage_overlaps_window(u: &TokenUsage, since_ms: Option<i64>, until_ms: Option<i64>) -> bool {
    if since_ms.is_none() && until_ms.is_none() {
        return true;
    }
    let Some(started) = u.started_at else {
        return false;
    };
    let active_until = u.ended_at.filter(|&e| e != 0).unwrap_or(started);
    if let Some(s) = since_ms {
        if active_until < s {
            return false;
        }
    }
    if let Some(u_end) = until_ms {
        if started > u_end {
            return false;
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn mk_report(
    meta: SessionMeta,
    u: TokenUsage,
    net: Option<i64>,
    added: Option<i64>,
    deleted: Option<i64>,
    ctx: MetricCtx<'_>,
    n_sub: usize,
    n_killed: i64,
    names: Vec<String>,
    unseen: i64,
    sloc: Option<&SessionLoc>,
    set_subagent_density: bool,
    task_type_override: Option<&str>,
) -> SessionReport {
    let (high_churn, test_net, doc_net, reworked) = if let Some(sl) = sloc {
        (
            sl.high_churn_files,
            Some(sl.test_added - sl.test_deleted),
            Some(sl.doc_added - sl.doc_deleted),
            Some(sl.rework_deleted),
        )
    } else {
        (0, None, None, None)
    };

    let tt: String = if let Some(ov) = task_type_override.filter(|s| !s.is_empty()) {
        ov.to_string()
    } else if ctx.auto_infer {
        metrics::infer_task_type_from_usage(&u, net, test_net, doc_net)
    } else {
        ctx.task_type.to_string()
    };

    let eff_turns = u.effective_turns();
    let mut rep = metrics::compute(
        meta,
        u,
        net,
        &ComputeOptions {
            task_type: Some(tt),
            code_added: added,
            code_deleted: deleted,
            code_reworked: reworked,
            high_churn_files: high_churn,
            test_net_loc: test_net,
            doc_net_loc: doc_net,
            tcer_baseline: Some(ctx.baseline_tcer),
            cpe_baseline: Some(ctx.baseline_cpe),
        },
    );
    rep.subagent_count = n_sub as i64;
    rep.killed_subagent_count = n_killed;
    rep.subagent_names = names;
    rep.unseen_writes = unseen;
    if let Some(sl) = sloc {
        let mut details = BTreeMap::new();
        for (fp, &cnt) in &sl.file_edit_counts {
            if cnt >= 3 {
                details.insert(fp.clone(), cnt);
            }
        }
        if !details.is_empty() {
            rep.high_churn_details = Some(details);
        }
        if !sl.file_edit_counts.is_empty() {
            let first_pass = sl.file_edit_counts.values().filter(|&&c| c == 1).count();
            rep.first_pass_file_ratio =
                Some((first_pass as f64) / (sl.file_edit_counts.len() as f64));
        }
    }
    if set_subagent_density && eff_turns != 0 {
        rep.subagent_density = Some((n_sub as f64) / (eff_turns as f64));
    }
    rep
}

fn synth_meta(session_id: &str, sample: &Path) -> SessionMeta {
    SessionMeta {
        session_id: Some(session_id.to_string()),
        cwd: None,
        title: None,
        path: sample.to_path_buf(),
        is_subagent: false,
        ..SessionMeta::default()
    }
}

pub fn analyze_project(
    project: &str,
    opts: &AnalyzeOptions<'_>,
) -> Result<ProjectAnalysis, AnalyzeError> {
    let eff_source = opts
        .project_ref
        .map(|r| r.source.as_str())
        .unwrap_or_else(|| {
            if opts.source.is_empty() {
                "claude"
            } else {
                opts.source
            }
        });
    let pb = metrics::resolve_baselines(None, Some(eff_source));
    let baseline_tcer = opts.baseline_tcer.unwrap_or(pb.tcer);
    let baseline_cpe = opts.baseline_cpe.unwrap_or(pb.cpe);

    let raw_tt = opts.task_type.unwrap_or(metrics::DEFAULT_TASK_TYPE);
    let auto_infer = metrics::is_auto_task_type(Some(raw_tt));
    let resolved_tt = if auto_infer {
        metrics::DEFAULT_TASK_TYPE.to_string()
    } else {
        metrics::resolve_task_type(Some(raw_tt))
    };

    let ctx = MetricCtx {
        task_type: &resolved_tt,
        baseline_tcer,
        baseline_cpe,
        auto_infer,
    };

    match eff_source {
        "claude" => analyze_claude_project(project, opts, ctx),
        "codex" => analyze_path_adapter(
            "codex",
            "codex",
            project,
            opts,
            ctx,
            codex::resolve_project,
            codex::sessions_for_ref,
            codex::read_session_meta,
            |f| {
                let sub = sub_files_sig(&codex::folded_children(f));
                cache::get_or_compute(f, &format!("codex_usage:{sub}"), || {
                    codex::aggregate_usage(f)
                })
            },
            None,
            |f| {
                let sub = sub_files_sig(&codex::folded_children(f));
                cache::get_or_compute(f, &format!("codex_loc:{sub}"), || codex::loc_scan(f))
            },
            |f| codex::folded_children(f).len(),
            |_| (0, Vec::new()),
            &format!("codex project '{project}' not found under ~/.codex/sessions"),
            "no Codex session files",
            "no Codex session matches",
        ),
        "omp" => analyze_path_adapter(
            "omp",
            "omp",
            project,
            opts,
            ctx,
            omp::resolve_project,
            omp::sessions_for_ref,
            omp::read_session_meta,
            |f| {
                let sub = sub_files_sig(&omp::subagent_files(f));
                cache::get_or_compute(f, &format!("omp_folded:{sub}"), || omp::scan_folded(f)).0
            },
            None,
            |f| {
                let sub = sub_files_sig(&omp::subagent_files(f));
                cache::get_or_compute(f, &format!("omp_folded:{sub}"), || omp::scan_folded(f)).1
            },
            |f| omp::subagent_files(f).len(),
            |_| (0, Vec::new()),
            &format!("omp project '{project}' not found under ~/.omp/agent/sessions"),
            "no omp session files",
            "no omp session matches",
        ),
        "pi" => analyze_path_adapter(
            "pi",
            "pi",
            project,
            opts,
            ctx,
            pi::resolve_project,
            pi::sessions_for_ref,
            pi::read_session_meta,
            |f| {
                let sub = sub_files_sig(&omp::subagent_files(f));
                cache::get_or_compute(f, &format!("pi_folded:{sub}"), || omp::scan_folded(f)).0
            },
            None,
            |f| {
                let sub = sub_files_sig(&omp::subagent_files(f));
                cache::get_or_compute(f, &format!("pi_folded:{sub}"), || omp::scan_folded(f)).1
            },
            |f| omp::subagent_files(f).len(),
            |_| (0, Vec::new()),
            &format!("pi project '{project}' not found under ~/.pi/agent/sessions"),
            "no pi session files",
            "no pi session matches",
        ),
        "antigravity" => analyze_path_adapter(
            "antigravity",
            "agy",
            project,
            opts,
            ctx,
            antigravity::resolve_project,
            antigravity::discover_sessions_for_ref,
            antigravity::read_session_meta,
            |f| {
                let main_wal = cache::sqlite_wal_signature(f);
                let sub = sub_files_sig(&antigravity::subagent_dbs(f));
                cache::get_or_compute(f, &format!("antigravity_scan:{main_wal:?}:{sub}"), || {
                    antigravity::scan_usage_loc(f, None)
                })
                .0
            },
            Some(&|f: &Path| {
                let main_wal = cache::sqlite_wal_signature(f);
                let sub = sub_files_sig(&antigravity::subagent_dbs(f));
                cache::get_or_compute(f, &format!("antigravity_usage:{main_wal:?}:{sub}"), || {
                    antigravity::aggregate_usage(f, None)
                })
            }),
            |f| {
                let main_wal = cache::sqlite_wal_signature(f);
                let sub = sub_files_sig(&antigravity::subagent_dbs(f));
                cache::get_or_compute(f, &format!("antigravity_scan:{main_wal:?}:{sub}"), || {
                    antigravity::scan_usage_loc(f, None)
                })
                .1
            },
            |f| antigravity::subagent_dbs(f).len(),
            |f| (antigravity::killed_subagent_count(f), antigravity::subagent_names(f)),
            &format!("antigravity project '{project}' not found"),
            "no antigravity session files",
            "no antigravity session matches",
        ),
        "opencode" => analyze_opencode_project(project, opts, ctx),
        "t3" => analyze_t3_project(project, opts, ctx),
        other => Err(AnalyzeError::NotFound(format!("unsupported source '{other}'"))),
    }
}

fn sub_files_sig(subs: &[PathBuf]) -> String {
    let mut parts = Vec::with_capacity(subs.len());
    for sub in subs {
        let name = sub
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (mt, sz) = cache::stat_signature(sub).unwrap_or((0, 0));
        if sub.extension().and_then(|e| e.to_str()) == Some("db") {
            let wal = cache::sqlite_wal_signature(sub);
            parts.push(format!("{name}:{mt}:{sz}:{wal:?}"));
        } else {
            parts.push(format!("{name}:{mt}:{sz}"));
        }
    }
    parts.join(",")
}

fn analyze_claude_project(
    project: &str,
    opts: &AnalyzeOptions<'_>,
    ctx: MetricCtx<'_>,
) -> Result<ProjectAnalysis, AnalyzeError> {
    let (since_ms, until_ms) = parse_window_bounds(opts.since, opts.until)?;
    let (proj, mut files) = if let Some(pref) = opts.project_ref.filter(|r| r.source == "claude") {
        let root = ref_root(pref).map(|r| vec![r]);
        let discovered = claude::discover_jsonl(Some(&pref.key), root.as_deref());
        let p = pref
            .path
            .clone()
            .or_else(|| paths::resolve_project(project))
            .ok_or_else(|| {
                AnalyzeError::NotFound(format!(
                    "project '{project}' not found under ~/.claude/projects"
                ))
            })?;
        (p, discovered)
    } else {
        let p = paths::resolve_project(project).ok_or_else(|| {
            AnalyzeError::NotFound(format!(
                "project '{project}' not found under ~/.claude/projects"
            ))
        })?;
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| project.to_string());
        let discovered = claude::discover_jsonl(Some(&name), None);
        (p, discovered)
    };

    if files.is_empty() {
        return Err(AnalyzeError::NotFound(format!(
            "no session files in {}",
            proj.display()
        )));
    }
    if opts.no_subagents {
        files.retain(|f| !claude::is_subagent(f));
    }
    if let Some(ex) = opts.exclude_keys {
        files.retain(|f| !ex.contains(&claude::parent_session_id(f)));
    }

    // Group files in insertion order (excluding `journal.jsonl`).
    let build_groups = |fs_list: &[PathBuf]| -> Vec<(String, Vec<PathBuf>)> {
        let mut order: Vec<String> = Vec::new();
        let mut map: HashMap<String, Vec<PathBuf>> = HashMap::new();
        for f in fs_list {
            if f.file_name().and_then(|n| n.to_str()) == Some("journal.jsonl") {
                continue;
            }
            let pid = claude::parent_session_id(f);
            map.entry(pid.clone())
                .or_insert_with(|| {
                    order.push(pid);
                    Vec::new()
                })
                .push(f.clone());
        }
        order
            .into_iter()
            .filter_map(|k| {
                map.remove(&k).map(|mut v| {
                    v.sort_by_key(|f| claude::is_subagent(f));
                    (k, v)
                })
            })
            .collect()
    };

    let mut groups = build_groups(&files);
    if groups.is_empty() {
        return Err(AnalyzeError::NotFound(format!(
            "no session files in {}",
            proj.display()
        )));
    }

    // Parallel scan across all session + subagent files!
    let cancel_flag = opts.cancel_flag;
    let with_loc = !opts.no_loc;
    let scanned_vec: Vec<(PathBuf, (TokenUsage, Option<SessionLoc>))> = files
        .par_iter()
        .filter(|f| f.file_name().and_then(|n| n.to_str()) != Some("journal.jsonl"))
        .map(|f| {
            check_cancel(cancel_flag)?;
            let cancel_cb = || cancel_flag.is_some_and(|fl| fl.load(Ordering::Relaxed));
            let res = claude::scan_session(f, with_loc, false, true, Some(&cancel_cb));
            check_cancel(cancel_flag)?;
            Ok((f.clone(), res))
        })
        .collect::<Result<Vec<_>, AnalyzeError>>()?;
    let scan_memo: HashMap<PathBuf, (TokenUsage, Option<SessionLoc>)> =
        scanned_vec.into_iter().collect();

    let mut metas: HashMap<String, SessionMeta> = HashMap::with_capacity(groups.len());
    for (key, gfiles) in &groups {
        check_cancel(cancel_flag)?;
        let meta = if let Some(main) = gfiles.iter().find(|f| !claude::is_subagent(f)) {
            claude::read_session_meta(main)
        } else {
            synth_meta(key, &gfiles[0])
        };
        metas.insert(key.clone(), meta);
    }

    if since_ms.is_some() || until_ms.is_some() {
        groups.retain(|(_, gfiles)| {
            let group_usages: Vec<&TokenUsage> = gfiles
                .iter()
                .filter_map(|f| scan_memo.get(f).map(|(u, _)| u))
                .collect();
            let gu = TokenUsage::merge_many(group_usages);
            usage_overlaps_window(&gu, since_ms, until_ms)
        });
    }

    if let Some(sess_needle) = opts.session.filter(|s| !s.is_empty()) {
        groups.retain(|(k, _)| k.contains(sess_needle));
        if groups.is_empty() {
            return Err(AnalyzeError::NotFound(format!(
                "no session matches '{sess_needle}'"
            )));
        }
    }

    let mut code_dir: Option<PathBuf> = None;
    for (key, _) in &groups {
        if let Some(cwd) = metas.get(key).and_then(|m| m.cwd.as_deref()).filter(|c| !c.is_empty()) {
            code_dir = Some(PathBuf::from(cwd));
            break;
        }
    }

    let mut reports: Vec<SessionReport> = Vec::with_capacity(groups.len());
    let mut totals = LocTotals::default();
    let mut total_subs = 0usize;
    let mut usages: Vec<TokenUsage> = Vec::with_capacity(groups.len());

    for (key, gfiles) in &groups {
        check_cancel(cancel_flag)?;
        let group_usages: Vec<&TokenUsage> = gfiles
            .iter()
            .filter_map(|f| scan_memo.get(f).map(|(u, _)| u))
            .collect();
        let gu = TokenUsage::merge_many(group_usages);
        let n_sub = gfiles.iter().filter(|f| claude::is_subagent(f)).count();
        total_subs += n_sub;
        let meta = metas
            .get(key)
            .cloned()
            .unwrap_or_else(|| synth_meta(key, &gfiles[0]));
        usages.push(gu.clone());

        if opts.no_loc {
            reports.push(mk_report(
                meta,
                gu,
                None,
                None,
                None,
                ctx,
                n_sub,
                0,
                Vec::new(),
                0,
                None,
                true,
                None,
            ));
            continue;
        }
        let slocs: Vec<SessionLoc> = gfiles
            .iter()
            .filter_map(|f| scan_memo.get(f).and_then(|(_, sl)| sl.clone()))
            .collect();
        let merged_sloc = merge_session_locs(&slocs);
        totals.accumulate(&merged_sloc);
        let unseen = merged_sloc.unseen_writes;
        reports.push(mk_report(
            meta,
            gu,
            Some(merged_sloc.added - merged_sloc.deleted),
            Some(merged_sloc.added),
            Some(merged_sloc.deleted),
            ctx,
            n_sub,
            0,
            Vec::new(),
            unseen,
            Some(&merged_sloc),
            true,
            None,
        ));
    }

    let agg_u = TokenUsage::merge_many(&usages);
    let agg_meta = SessionMeta {
        session_id: Some("(aggregate)".to_string()),
        cwd: code_dir.as_ref().map(|p| p.to_string_lossy().into_owned()),
        title: None,
        path: proj.clone(),
        is_subagent: false,
        source: "claude".to_string(),
        ..SessionMeta::default()
    };
    let agg_tt = if ctx.auto_infer && !reports.is_empty() {
        Some(metrics::majority_task_type(
            reports.iter().map(|r| r.task_type.as_deref()),
        ))
    } else {
        None
    };

    let mut agg = if opts.no_loc {
        mk_report(
            agg_meta,
            agg_u,
            None,
            None,
            None,
            ctx,
            total_subs,
            0,
            Vec::new(),
            0,
            None,
            true,
            agg_tt.as_deref(),
        )
    } else {
        let agg_sloc = totals.into_sloc();
        let unseen = agg_sloc.unseen_writes;
        mk_report(
            agg_meta,
            agg_u,
            Some(agg_sloc.added - agg_sloc.deleted),
            Some(agg_sloc.added),
            Some(agg_sloc.deleted),
            ctx,
            total_subs,
            0,
            Vec::new(),
            unseen,
            Some(&agg_sloc),
            true,
            agg_tt.as_deref(),
        )
    };

    let mem_dir = proj.join("memory");
    if mem_dir.is_dir() {
        if let Ok(rd) = fs::read_dir(&mem_dir) {
            let mut memory_files: Vec<String> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_file())
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            memory_files.sort();
            let memory_dir_str = Some(mem_dir.to_string_lossy().into_owned());
            agg.memory_files = Some(memory_files.clone());
            agg.memory_dir = memory_dir_str.clone();
            for rep in &mut reports {
                rep.memory_files = Some(memory_files.clone());
                rep.memory_dir = memory_dir_str.clone();
            }
        }
    }

    let project_hash = proj
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| project.to_string());
    let n_sessions = reports.len();
    Ok(ProjectAnalysis {
        project_hash,
        reports,
        aggregate: agg,
        code_dir,
        n_sessions,
        n_subagents: total_subs,
        n_killed_subagents: 0,
        source: "claude".to_string(),
        plane: SourcePlane::NativeHarness,
        project_ref: opts.project_ref.cloned(),
    })
}

#[allow(clippy::too_many_arguments)]
fn analyze_path_adapter<FRes, FSess, FMeta, FUsage, FLoc, FSubs, FSubDet>(
    source: &str,
    entrypoint: &str,
    project: &str,
    opts: &AnalyzeOptions<'_>,
    ctx: MetricCtx<'_>,
    resolve_fn: FRes,
    sessions_fn: FSess,
    meta_fn: FMeta,
    usage_fn: FUsage,
    usage_no_loc_fn: Option<&(dyn Fn(&Path) -> TokenUsage + Sync)>,
    loc_fn: FLoc,
    subs_fn: FSubs,
    sub_detail_fn: FSubDet,
    not_found_msg: &str,
    no_sessions_prefix: &str,
    no_match_prefix: &str,
) -> Result<ProjectAnalysis, AnalyzeError>
where
    FRes: Fn(&str) -> Option<ProjectRef>,
    FSess: Fn(&ProjectRef) -> Vec<PathBuf>,
    FMeta: Fn(&Path) -> SessionMeta + Sync,
    FUsage: Fn(&Path) -> TokenUsage + Sync,
    FLoc: Fn(&Path) -> (SessionLoc, bool) + Sync,
    FSubs: Fn(&Path) -> usize + Sync,
    FSubDet: Fn(&Path) -> (i64, Vec<String>) + Sync,
{
    let (since_ms, until_ms) = parse_window_bounds(opts.since, opts.until)?;
    let pref = match opts.project_ref {
        Some(r) => r.clone(),
        None => resolve_fn(project).ok_or_else(|| AnalyzeError::NotFound(not_found_msg.to_string()))?,
    };
    let mut handles = sessions_fn(&pref);
    if handles.is_empty() {
        return Err(AnalyzeError::NotFound(format!(
            "{no_sessions_prefix} for '{}'",
            pref.display_name
        )));
    }

    let cancel_flag = opts.cancel_flag;
    let scanned: Vec<(PathBuf, SessionMeta, String, TokenUsage)> = handles
        .par_iter()
        .map(|h| {
            check_cancel(cancel_flag)?;
            let meta = meta_fn(h);
            let skey = meta
                .session_id
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    h.file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default()
                });
            let u = if opts.no_loc {
                if let Some(f_fast) = usage_no_loc_fn {
                    f_fast(h)
                } else {
                    usage_fn(h)
                }
            } else {
                usage_fn(h)
            };
            Ok((h.clone(), meta, skey, u))
        })
        .collect::<Result<Vec<_>, AnalyzeError>>()?;

    let mut filtered: Vec<(PathBuf, SessionMeta, String, TokenUsage)> = scanned
        .into_iter()
        .filter(|(_, _, skey, _)| {
            opts.exclude_keys
                .is_none_or(|ex| !ex.contains(skey.as_str()))
        })
        .filter(|(_, _, _, u)| usage_overlaps_window(u, since_ms, until_ms))
        .collect();

    if let Some(sess_needle) = opts.session.filter(|s| !s.is_empty()) {
        filtered.retain(|(_, _, skey, _)| skey.contains(sess_needle));
        if filtered.is_empty() {
            return Err(AnalyzeError::NotFound(format!(
                "{no_match_prefix} '{sess_needle}'"
            )));
        }
    }

    handles = filtered.iter().map(|(h, _, _, _)| h.clone()).collect();
    let code_dir = pref.cwd.as_deref().filter(|c| !c.is_empty()).map(PathBuf::from);

    let per_session: Vec<(SessionReport, TokenUsage, Option<SessionLoc>)> = filtered
        .into_par_iter()
        .map(|(h, meta, _skey, u)| {
            check_cancel(cancel_flag)?;
            let n_sub = subs_fn(&h);
            let (n_killed, names) = sub_detail_fn(&h);
            if opts.no_loc {
                let rep = mk_report(
                    meta,
                    u.clone(),
                    None,
                    None,
                    None,
                    ctx,
                    n_sub,
                    n_killed,
                    names,
                    0,
                    None,
                    false,
                    None,
                );
                Ok((rep, u, None))
            } else {
                let (mut sloc, has_sig) = loc_fn(&h);
                if !has_sig {
                    sloc = SessionLoc::default();
                }
                let unseen = sloc.unseen_writes;
                let rep = mk_report(
                    meta,
                    u.clone(),
                    Some(sloc.added - sloc.deleted),
                    Some(sloc.added),
                    Some(sloc.deleted),
                    ctx,
                    n_sub,
                    n_killed,
                    names,
                    unseen,
                    Some(&sloc),
                    false,
                    None,
                );
                Ok((rep, u, Some(sloc)))
            }
        })
        .collect::<Result<Vec<_>, AnalyzeError>>()?;

    let mut reports = Vec::with_capacity(per_session.len());
    let mut usages = Vec::with_capacity(per_session.len());
    let mut totals = LocTotals::default();
    for (rep, u, sl_opt) in per_session {
        if let Some(sl) = &sl_opt {
            totals.accumulate(sl);
        }
        usages.push(u);
        reports.push(rep);
    }

    let agg_u = TokenUsage::merge_many(&usages);
    let agg_path = pref
        .path
        .clone()
        .or_else(|| handles.first().and_then(|p| p.parent().map(Path::to_path_buf)))
        .unwrap_or_else(|| PathBuf::from("."));
    let agg_meta = SessionMeta {
        session_id: Some("(aggregate)".to_string()),
        cwd: code_dir
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .or_else(|| pref.cwd.clone()),
        title: None,
        path: agg_path,
        is_subagent: false,
        entrypoint: Some(entrypoint.to_string()),
        source: source.to_string(),
        ..SessionMeta::default()
    };
    let agg_tt = if ctx.auto_infer && !reports.is_empty() {
        Some(metrics::majority_task_type(
            reports.iter().map(|r| r.task_type.as_deref()),
        ))
    } else {
        None
    };

    let n_subagents: usize = reports.iter().map(|r| r.subagent_count.max(0) as usize).sum();
    let n_killed: i64 = reports.iter().map(|r| r.killed_subagent_count).sum();
    let agg = if opts.no_loc {
        mk_report(
            agg_meta,
            agg_u,
            None,
            None,
            None,
            ctx,
            n_subagents,
            n_killed,
            Vec::new(),
            0,
            None,
            false,
            agg_tt.as_deref(),
        )
    } else {
        let agg_sloc = totals.into_sloc();
        let unseen = agg_sloc.unseen_writes;
        mk_report(
            agg_meta,
            agg_u,
            Some(agg_sloc.added - agg_sloc.deleted),
            Some(agg_sloc.added),
            Some(agg_sloc.deleted),
            ctx,
            n_subagents,
            n_killed,
            Vec::new(),
            unseen,
            Some(&agg_sloc),
            false,
            agg_tt.as_deref(),
        )
    };

    let n_sessions = reports.len();
    Ok(ProjectAnalysis {
        project_hash: pref.key.clone(),
        reports,
        aggregate: agg,
        code_dir,
        n_sessions,
        n_subagents,
        n_killed_subagents: n_killed,
        source: source.to_string(),
        plane: source_plane(source),
        project_ref: Some(pref),
    })
}

fn analyze_opencode_project(
    project: &str,
    opts: &AnalyzeOptions<'_>,
    ctx: MetricCtx<'_>,
) -> Result<ProjectAnalysis, AnalyzeError> {
    let (since_ms, until_ms) = parse_window_bounds(opts.since, opts.until)?;
    let pref = match opts.project_ref {
        Some(r) => r.clone(),
        None => opencode::resolve_project(project).ok_or_else(|| {
            AnalyzeError::NotFound(format!(
                "opencode project '{project}' not found under ~/.local/share/opencode"
            ))
        })?,
    };
    let db_path = pref.path.clone().ok_or_else(|| {
        AnalyzeError::NotFound(format!(
            "opencode project '{project}' missing SQLite database path"
        ))
    })?;
    let mut sids = opencode::sessions_for_ref(&pref);
    if sids.is_empty() {
        return Err(AnalyzeError::NotFound(format!(
            "no OpenCode sessions for '{}'",
            pref.display_name
        )));
    }
    if let Some(ex) = opts.exclude_keys {
        sids.retain(|s| !ex.contains(s));
    }

    let cancel_flag = opts.cancel_flag;
    let wal = cache::sqlite_wal_signature(&db_path);
    let scanned: Vec<(String, TokenUsage)> = sids
        .par_iter()
        .map(|sid| {
            check_cancel(cancel_flag)?;
            let extra = format!("opencode_usage:{sid}|wal:{wal:?}");
            let u = cache::get_or_compute(&db_path, &extra, || {
                opencode::aggregate_usage(&db_path, sid).unwrap_or_default()
            });
            Ok((sid.clone(), u))
        })
        .collect::<Result<Vec<_>, AnalyzeError>>()?;

    let mut filtered: Vec<(String, TokenUsage)> = scanned
        .into_iter()
        .filter(|(_, u)| usage_overlaps_window(u, since_ms, until_ms))
        .collect();

    if let Some(sess_needle) = opts.session.filter(|s| !s.is_empty()) {
        filtered.retain(|(sid, _)| sid.contains(sess_needle));
        if filtered.is_empty() {
            return Err(AnalyzeError::NotFound(format!(
                "no OpenCode session matches '{sess_needle}'"
            )));
        }
    }

    let code_dir = pref.cwd.as_deref().filter(|c| !c.is_empty()).map(PathBuf::from);
    let per_session: Vec<(SessionReport, TokenUsage, Option<SessionLoc>)> = filtered
        .into_par_iter()
        .map(|(sid, u)| {
            check_cancel(cancel_flag)?;
            let meta = opencode::read_session_meta(&db_path, &sid)
                .unwrap_or_else(|| synth_meta(&sid, &db_path));
            let n_sub = opencode::subagent_ids(&db_path, &sid).len();
            if opts.no_loc {
                let rep = mk_report(
                    meta,
                    u.clone(),
                    None,
                    None,
                    None,
                    ctx,
                    n_sub,
                    0,
                    Vec::new(),
                    0,
                    None,
                    false,
                    None,
                );
                Ok((rep, u, None))
            } else {
                let extra = format!("opencode_loc:{sid}|wal:{wal:?}");
                let (mut sloc, has_sig) = cache::get_or_compute(&db_path, &extra, || {
                    opencode::loc_scan(&db_path, &sid).unwrap_or_else(|| (SessionLoc::default(), false))
                });
                if !has_sig {
                    sloc = SessionLoc::default();
                }
                let unseen = sloc.unseen_writes;
                let rep = mk_report(
                    meta,
                    u.clone(),
                    Some(sloc.added - sloc.deleted),
                    Some(sloc.added),
                    Some(sloc.deleted),
                    ctx,
                    n_sub,
                    0,
                    Vec::new(),
                    unseen,
                    Some(&sloc),
                    false,
                    None,
                );
                Ok((rep, u, Some(sloc)))
            }
        })
        .collect::<Result<Vec<_>, AnalyzeError>>()?;

    let mut reports = Vec::with_capacity(per_session.len());
    let mut usages = Vec::with_capacity(per_session.len());
    let mut totals = LocTotals::default();
    for (rep, u, sl_opt) in per_session {
        if let Some(sl) = &sl_opt {
            totals.accumulate(sl);
        }
        usages.push(u);
        reports.push(rep);
    }

    let agg_u = TokenUsage::merge_many(&usages);
    let agg_meta = SessionMeta {
        session_id: Some("(aggregate)".to_string()),
        cwd: code_dir
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .or_else(|| pref.cwd.clone()),
        title: None,
        path: db_path,
        is_subagent: false,
        entrypoint: Some("opencode".to_string()),
        source: "opencode".to_string(),
        ..SessionMeta::default()
    };
    let agg_tt = if ctx.auto_infer && !reports.is_empty() {
        Some(metrics::majority_task_type(
            reports.iter().map(|r| r.task_type.as_deref()),
        ))
    } else {
        None
    };
    let n_subagents: usize = reports.iter().map(|r| r.subagent_count.max(0) as usize).sum();
    let agg = if opts.no_loc {
        mk_report(
            agg_meta,
            agg_u,
            None,
            None,
            None,
            ctx,
            n_subagents,
            0,
            Vec::new(),
            0,
            None,
            false,
            agg_tt.as_deref(),
        )
    } else {
        let agg_sloc = totals.into_sloc();
        let unseen = agg_sloc.unseen_writes;
        mk_report(
            agg_meta,
            agg_u,
            Some(agg_sloc.added - agg_sloc.deleted),
            Some(agg_sloc.added),
            Some(agg_sloc.deleted),
            ctx,
            n_subagents,
            0,
            Vec::new(),
            unseen,
            Some(&agg_sloc),
            false,
            agg_tt.as_deref(),
        )
    };

    let n_sessions = reports.len();
    Ok(ProjectAnalysis {
        project_hash: pref.key.clone(),
        reports,
        aggregate: agg,
        code_dir,
        n_sessions,
        n_subagents,
        n_killed_subagents: 0,
        source: "opencode".to_string(),
        plane: SourcePlane::NativeHarness,
        project_ref: Some(pref),
    })
}

fn analyze_t3_project(
    project: &str,
    opts: &AnalyzeOptions<'_>,
    ctx: MetricCtx<'_>,
) -> Result<ProjectAnalysis, AnalyzeError> {
    let (since_ms, until_ms) = parse_window_bounds(opts.since, opts.until)?;
    let pref = match opts.project_ref {
        Some(r) => r.clone(),
        None => t3::resolve_project(project).ok_or_else(|| {
            AnalyzeError::NotFound(format!(
                "t3 project '{project}' not found under ~/.t3/userdata"
            ))
        })?,
    };
    let db_path = pref
        .path
        .clone()
        .or_else(paths::t3_state_db)
        .ok_or_else(|| {
            AnalyzeError::NotFound(format!(
                "t3 project '{project}' missing statev2.sqlite path"
            ))
        })?;
    let mut tids = t3::sessions_for_ref(&pref);
    if tids.is_empty() {
        return Err(AnalyzeError::NotFound(format!(
            "no T3 threads for '{}'",
            pref.display_name
        )));
    }
    if let Some(ex) = opts.exclude_keys {
        tids.retain(|s| !ex.contains(s));
    }

    let cancel_flag = opts.cancel_flag;
    let wal = cache::sqlite_wal_signature(&db_path);
    let scanned: Vec<(String, TokenUsage)> = tids
        .par_iter()
        .map(|tid| {
            check_cancel(cancel_flag)?;
            let extra = format!("t3_usage:{tid}|wal:{wal:?}");
            let u = cache::get_or_compute(&db_path, &extra, || {
                t3::aggregate_usage(&db_path, tid).unwrap_or_default()
            });
            Ok((tid.clone(), u))
        })
        .collect::<Result<Vec<_>, AnalyzeError>>()?;

    let mut filtered: Vec<(String, TokenUsage)> = scanned
        .into_iter()
        .filter(|(_, u)| usage_overlaps_window(u, since_ms, until_ms))
        .collect();

    if let Some(sess_needle) = opts.session.filter(|s| !s.is_empty()) {
        filtered.retain(|(tid, _)| tid.contains(sess_needle));
        if filtered.is_empty() {
            return Err(AnalyzeError::NotFound(format!(
                "no T3 thread matches '{sess_needle}'"
            )));
        }
    }

    let code_dir = pref.cwd.as_deref().filter(|c| !c.is_empty()).map(PathBuf::from);
    let per_session: Vec<(SessionReport, TokenUsage, Option<SessionLoc>)> = filtered
        .into_par_iter()
        .map(|(tid, u)| {
            check_cancel(cancel_flag)?;
            let meta = t3::read_session_meta(&db_path, &tid)
                .unwrap_or_else(|| synth_meta(&tid, &db_path));
            let n_sub = t3::subagents_of(&db_path, &tid);
            let (mut rep, sl_opt) = if opts.no_loc {
                (
                    mk_report(
                        meta,
                        u.clone(),
                        None,
                        None,
                        None,
                        ctx,
                        n_sub,
                        0,
                        Vec::new(),
                        0,
                        None,
                        false,
                        None,
                    ),
                    None,
                )
            } else {
                let extra = format!("t3_loc:{tid}|wal:{wal:?}");
                let (mut sloc, has_sig) = cache::get_or_compute(&db_path, &extra, || {
                    t3::loc_scan(&db_path, &tid)
                });
                if !has_sig {
                    sloc = SessionLoc::default();
                }
                let unseen = sloc.unseen_writes;
                let r = mk_report(
                    meta,
                    u.clone(),
                    Some(sloc.added - sloc.deleted),
                    Some(sloc.added),
                    Some(sloc.deleted),
                    ctx,
                    n_sub,
                    0,
                    Vec::new(),
                    unseen,
                    Some(&sloc),
                    false,
                    None,
                );
                (r, Some(sloc))
            };
            let orch = t3::orchestration_info(&db_path, &tid);
            let recon = cross_source::reconcile_orchestration(&db_path, &tid, &orch);
            rep.orchestration = Some(orch);
            rep.reconciliation = recon;
            Ok((rep, u, sl_opt))
        })
        .collect::<Result<Vec<_>, AnalyzeError>>()?;

    let mut reports = Vec::with_capacity(per_session.len());
    let mut usages = Vec::with_capacity(per_session.len());
    let mut totals = LocTotals::default();
    for (rep, u, sl_opt) in per_session {
        if let Some(sl) = &sl_opt {
            totals.accumulate(sl);
        }
        usages.push(u);
        reports.push(rep);
    }

    let agg_u = TokenUsage::merge_many(&usages);
    let agg_meta = SessionMeta {
        session_id: Some("(aggregate)".to_string()),
        cwd: code_dir
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .or_else(|| pref.cwd.clone()),
        title: None,
        path: db_path,
        is_subagent: false,
        entrypoint: Some("t3".to_string()),
        source: "t3".to_string(),
        ..SessionMeta::default()
    };
    let agg_tt = if ctx.auto_infer && !reports.is_empty() {
        Some(metrics::majority_task_type(
            reports.iter().map(|r| r.task_type.as_deref()),
        ))
    } else {
        None
    };
    let n_subagents: usize = reports.iter().map(|r| r.subagent_count.max(0) as usize).sum();
    let agg = if opts.no_loc {
        mk_report(
            agg_meta,
            agg_u,
            None,
            None,
            None,
            ctx,
            n_subagents,
            0,
            Vec::new(),
            0,
            None,
            false,
            agg_tt.as_deref(),
        )
    } else {
        let agg_sloc = totals.into_sloc();
        let unseen = agg_sloc.unseen_writes;
        mk_report(
            agg_meta,
            agg_u,
            Some(agg_sloc.added - agg_sloc.deleted),
            Some(agg_sloc.added),
            Some(agg_sloc.deleted),
            ctx,
            n_subagents,
            0,
            Vec::new(),
            unseen,
            Some(&agg_sloc),
            false,
            agg_tt.as_deref(),
        )
    };

    let n_sessions = reports.len();
    Ok(ProjectAnalysis {
        project_hash: pref.key.clone(),
        reports,
        aggregate: agg,
        code_dir,
        n_sessions,
        n_subagents,
        n_killed_subagents: 0,
        source: "t3".to_string(),
        plane: SourcePlane::OrchestrationFlow,
        project_ref: Some(pref),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ToolOp, TurnStat};

    #[test]
    fn test_file_hotspots_excludes_readonly_and_model_transitions() {
        let mut u = TokenUsage {
            started_at: Some(1_760_000_000_000),
            tool_ops: vec![
                ToolOp::new(0, "Read", "crates/tcer-core/src/metric_defs.rs"),
                ToolOp::new(1, "Read", "crates/tcer-core/src/metric_defs.rs"),
                ToolOp::new(2, "Edit", "crates/tcer-core/src/analyze.rs"),
                ToolOp::new(3, "Edit", "crates/tcer-core/src/analyze.rs"),
                ToolOp::new(4, "Write", "crates/tcer-core/src/new_mod.rs"),
            ],
            turn_stats: vec![
                TurnStat {
                    turn: 0,
                    model: "claude-opus-4-6".into(),
                    ..Default::default()
                },
                TurnStat {
                    turn: 1,
                    model: "claude-haiku-4-5".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        u.tool_calls.insert("Read".into(), 2);
        u.tool_calls.insert("Edit".into(), 2);
        u.tool_calls.insert("Write".into(), 1);
        let rep = metrics::compute(
            SessionMeta::default(),
            u,
            Some(30),
            &ComputeOptions {
                code_added: Some(35),
                code_deleted: Some(5),
                ..Default::default()
            },
        );
        let hot = file_hotspots(&[rep.clone()], 10);
        assert!(
            hot.iter().all(|h| !h.path.contains("metric_defs.rs")),
            "read-only files must not appear in edit hotspots"
        );
        assert_eq!(hot.len(), 2);
        assert_eq!(hot[0].path, "crates/tcer-core/src/analyze.rs");
        assert_eq!(hot[0].ops, 2);

        let trans = model_transitions(&[rep]);
        assert_eq!(trans.len(), 1);
        assert_eq!(trans[0].kind, "delegation");
        assert_eq!(trans[0].count, 1);
    }
}
