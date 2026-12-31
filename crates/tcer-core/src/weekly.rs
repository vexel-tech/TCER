//! Weekly work retrospective (`core/weekly.py` port).
//!
//! Pure-offline personal work log aggregated by physical workspace directory across all 7 active
//! sources (`claude`, `codex`, `opencode`, `omp`, `pi`, `antigravity`, `t3`), anchored on
//! human-authored prompts (`user_input::read_user_messages_timed`) and Saturday-to-Friday
//! iteration weeks.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use chrono::{Datelike, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use once_cell::sync::Lazy;
use rayon::prelude::*;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::analyze::{self, AnalyzeOptions};
use crate::models::{ProjectRef, SessionReport};
use crate::parse_util::{is_windows_path, normcase_path};
use crate::paths;
use crate::transcript::Block;
use crate::transcript_sources;
use crate::user_input;

pub const PROMPT_CLIP: usize = 160;
pub const LLM_PROMPT_CLIP: usize = 300;
pub const FILES_SHOWN: usize = 8;

const WEEKDAY_NAMES: &[&str] = &["周一", "周二", "周三", "周四", "周五", "周六", "周日"];

const TRIVIAL_PROMPTS: &[&str] = &[
    "hello",
    "hi",
    "hey",
    "你好",
    "在吗",
    "继续",
    "继续吧",
    "继续推进",
    "好",
    "好的",
    "好吧",
    "行",
    "可以",
    "嗯",
    "嗯嗯",
    "是",
    "是的",
    "对",
    "对的",
    "ok",
    "okay",
    "yes",
    "y",
    "no",
    "n",
    "go",
    "开始",
    "确认",
    "同意",
    "收到",
    "谢谢",
    "thanks",
    "continue",
    "proceed",
    "下一步",
    "做吧",
    "改吧",
    "执行",
    "提交",
    "commit",
];

const TRIVIAL_STRIP_CHARS: &[char] = &[
    ' ', '\t', '\r', '\n', '。', '，', ',', '.', '!', '！', '?', '？', '~', '～', '…',
];

const EDIT_TOOLS: &[&str] = &[
    "Write",
    "Edit",
    "MultiEdit",
    "NotebookEdit",
    "write",
    "edit",
    "ast_edit",
    "apply_patch",
];

static WS_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s+").expect("valid ws regex"));

pub const WEEKLY_SYSTEM_PROMPT: &str = concat!(
    "你在帮一位开发者回顾 TA 自己这段时间做了什么。TA 的工作分散在多个 AI 编程助手",
    "（Claude Code、Antigravity 等）的会话里，下面给出的是每个会话里 TA 亲自发出的",
    "提问原文（已截断）和 AI 编辑过的文件。\n\n",
    "【要求】\n",
    "1. 目标是让 TA 快速想起「这周做了哪些事」。按项目归纳；同一件事分散在多条提问或",
    "多个会话里的，合并成一条。\n",
    "2. 每条事情写清楚：做的是什么、涉及哪些日期；只有从提问或编辑的文件能看出结果时才写",
    "结果，看不出就写「进行中」或不写，**不要猜、不要编**。\n",
    "3. 不评价效率，不分析 Token/成本，不写下周建议，不写套话和管理层汇报腔。\n",
    "4. 若提问里明确出现了未解决的问题或 TA 说要稍后处理的事，单独列在「悬而未决」；",
    "没有就省略这一节。\n",
    "5. 输出 Markdown，只用 #、##、### 标题和「- 」列表，可用 **粗体**，不要用表格。\n",
    "【格式】\n",
    "# 本周做了什么\n",
    "（2~3 句总述）\n",
    "## <项目名>\n",
    "- **<一件事>**（11-10、11-12）：……\n",
    "## 悬而未决\n",
    "- ……"
);

pub fn source_label(source: &str) -> &str {
    match source.to_lowercase().as_str() {
        "claude" => "Claude Code",
        "codex" => "Codex",
        "opencode" => "OpenCode",
        "omp" => "Oh My Pi",
        "pi" => "Pi",
        "antigravity" => "Antigravity",
        "t3" => "T3 Code",
        _ if source.is_empty() => "claude",
        _ => source,
    }
}

/// Resolves `(since, until, title_label)` for Saturday-to-Friday iteration weeks.
pub fn resolve_week_range(
    preset: &str,
    today: Option<NaiveDate>,
    workday_only: bool,
) -> (String, String, String) {
    let now = today.unwrap_or_else(|| Local::now().date_naive());
    let wd = now.weekday().num_days_from_monday() as i64; // Mon=0 .. Sat=5, Sun=6
    let days_back = (wd - 5).rem_euclid(7);
    let this_saturday = now - Duration::days(days_back);

    let fmt_range = |start: NaiveDate, days: i64| -> (String, String) {
        let end = start + Duration::days(days - 1);
        (
            start.format("%Y-%m-%d").to_string(),
            end.format("%Y-%m-%d").to_string(),
        )
    };

    match preset {
        "this_week" => {
            let start = if workday_only {
                this_saturday + Duration::days(2)
            } else {
                this_saturday
            };
            let (s, u) = fmt_range(start, if workday_only { 5 } else { 7 });
            let label = if workday_only { "本周工作日" } else { "本周" };
            (s.clone(), u.clone(), format!("{label} ({s} ~ {u})"))
        }
        "last_week" => {
            let last_sat = this_saturday - Duration::days(7);
            let start = if workday_only {
                last_sat + Duration::days(2)
            } else {
                last_sat
            };
            let (s, u) = fmt_range(start, if workday_only { 5 } else { 7 });
            let label = if workday_only { "上周工作日" } else { "上周" };
            (s.clone(), u.clone(), format!("{label} ({s} ~ {u})"))
        }
        "biweekly" | "two_weeks" => {
            let last_sat = this_saturday - Duration::days(7);
            let start = if workday_only {
                last_sat + Duration::days(2)
            } else {
                last_sat
            };
            let span = if workday_only { 12 } else { 14 };
            let (s, u) = fmt_range(start, span);
            let label = if workday_only { "近两周工作日" } else { "近两周" };
            (s.clone(), u.clone(), format!("{label} ({s} ~ {u})"))
        }
        "workdays" => {
            let last_monday = this_saturday - Duration::days(5);
            let (s, u) = fmt_range(last_monday, 5);
            (s.clone(), u.clone(), format!("工作日 ({s} ~ {u})"))
        }
        "last_30_days" => {
            let s = (now - Duration::days(30)).format("%Y-%m-%d").to_string();
            let u = now.format("%Y-%m-%d").to_string();
            (s.clone(), u.clone(), format!("近30天 ({s} ~ {u})"))
        }
        _ => {
            let start = if workday_only {
                this_saturday + Duration::days(2)
            } else {
                this_saturday
            };
            let (s, u) = fmt_range(start, if workday_only { 5 } else { 7 });
            (s.clone(), u.clone(), format!("周期 ({s} ~ {u})"))
        }
    }
}

pub fn format_date_span(since_str: &str, until_str: &str) -> String {
    let Ok(d1) = NaiveDate::parse_from_str(since_str.trim(), "%Y-%m-%d") else {
        return String::new();
    };
    let Ok(d2) = NaiveDate::parse_from_str(until_str.trim(), "%Y-%m-%d") else {
        return String::new();
    };
    let days = (d2 - d1).num_days() + 1;
    if days <= 0 {
        return String::new();
    }
    let w1 = d1.weekday().num_days_from_monday() as usize;
    let w2 = d2.weekday().num_days_from_monday() as usize;
    if days == 7 && w1 == 0 && w2 == 6 {
        "周一至周日，7天".to_string()
    } else if days == 5 && w1 == 0 && w2 == 4 {
        "周一至周五，5天".to_string()
    } else if days == 1 {
        format!("{}，1天", WEEKDAY_NAMES[w1])
    } else {
        format!("{}至{}，{days}天", WEEKDAY_NAMES[w1], WEEKDAY_NAMES[w2])
    }
}

pub fn is_trivial_prompt(text: &str) -> bool {
    let t = text
        .trim()
        .trim_matches(|c: char| TRIVIAL_STRIP_CHARS.contains(&c))
        .to_lowercase();
    t.chars().count() <= 1 || TRIVIAL_PROMPTS.contains(&t.as_str())
}

pub fn one_line(text: &str, max_chars: usize) -> String {
    let collapsed = WS_RE.replace_all(text, " ");
    let t = collapsed.trim();
    if t.chars().count() <= max_chars {
        t.to_string()
    } else {
        let prefix: String = t.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{prefix}…")
    }
}

fn md_safe(text: &str) -> String {
    let cleaned = if text.contains("```") || text.matches('`').count() % 2 != 0 {
        text.replace('`', "'")
    } else {
        text.to_string()
    };
    cleaned.replace("**", "").replace('*', "×")
}

fn path_basename(p: &str) -> &str {
    let trimmed = p.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(p)
}

fn path_parent_name(p: &str) -> &str {
    let trimmed = p.trim_end_matches(['/', '\\']);
    match trimmed.rfind(['/', '\\']) {
        Some(idx) => {
            let parent = trimmed[..idx].trim_end_matches(['/', '\\']);
            parent.rsplit(['/', '\\']).next().unwrap_or("")
        }
        None => "",
    }
}

fn rel_display(path: &str, cwd: Option<&str>) -> String {
    if let Some(c) = cwd.filter(|s| !s.is_empty()) {
        let norm_p = if is_windows_path(path) || is_windows_path(c) {
            path.replace('\\', "/")
        } else {
            path.to_string()
        };
        let norm_c = if is_windows_path(path) || is_windows_path(c) {
            c.replace('\\', "/").trim_end_matches('/').to_string()
        } else {
            c.trim_end_matches('/').to_string()
        };
        let cmp_p = if is_windows_path(path) || is_windows_path(c) {
            norm_p.to_lowercase()
        } else {
            norm_p.clone()
        };
        let cmp_c = if is_windows_path(path) || is_windows_path(c) {
            norm_c.to_lowercase()
        } else {
            norm_c.clone()
        };
        let prefix = format!("{cmp_c}/");
        if cmp_p.starts_with(&prefix) && norm_p.is_char_boundary(prefix.len()) {
            return norm_p[prefix.len()..].to_string();
        }
    }
    path_basename(path).to_string()
}

fn edited_files(rep: &SessionReport, start_ms: Option<i64>, end_ms: Option<i64>) -> Vec<String> {
    let u = &rep.usage;
    let mut turn_ts: HashMap<i64, i64> = HashMap::new();
    if start_ms.is_some() {
        for t in &u.turn_stats {
            if let Some(ts) = t.ts.filter(|&x| x > 0) {
                turn_ts.entry(t.turn).or_insert(ts);
            }
        }
    }
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::new();
    for op in &u.tool_ops {
        if op.path.is_empty()
            || !EDIT_TOOLS.contains(&op.tool.as_str())
            || seen.contains(&op.path)
        {
            continue;
        }
        if let (Some(lo), Some(hi), Some(&ts)) = (start_ms, end_ms, turn_ts.get(&op.turn)) {
            if ts < lo || ts > hi {
                continue;
            }
        }
        seen.insert(op.path.clone());
        out.push(op.path.clone());
    }
    out
}

fn project_name(cwd: Option<&str>, fallback: &str) -> String {
    let Some(c) = cwd.filter(|s| !s.is_empty()) else {
        return fallback.to_string();
    };
    let home = paths::home_dir();
    if normcase_path(c) == normcase_path(&home.to_string_lossy()) {
        return "~（用户主目录）".to_string();
    }
    let name = path_basename(c);
    if name.is_empty() {
        c.to_string()
    } else {
        name.to_string()
    }
}

fn local_dt_from_ms(ms: i64) -> Option<chrono::DateTime<Local>> {
    Local.timestamp_millis_opt(ms).single()
}

fn date_of_ms(ms: i64) -> String {
    local_dt_from_ms(ms)
        .map(|dt| dt.format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

fn datetime_of_ms(ms: i64) -> String {
    local_dt_from_ms(ms)
        .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

fn short_date(date_str: &str) -> String {
    let Ok(d) = NaiveDate::parse_from_str(date_str, "%Y-%m-%d") else {
        return date_str.to_string();
    };
    let wd = d.weekday().num_days_from_monday() as usize;
    format!("{} {}", d.format("%m-%d"), WEEKDAY_NAMES[wd])
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionItem {
    pub session_id: String,
    pub source: String,
    pub project: String,
    pub datetime_str: String,
    pub date_str: String,
    pub net_loc: i64,
    pub added: i64,
    pub deleted: i64,
    pub rework: i64,
    pub cost: f64,
    pub tokens: i64,
    pub models: Vec<String>,
    pub duration_min: f64,
    pub prompts: Vec<String>,
    pub prompt_times: Vec<Option<i64>>,
    pub trivial_prompts: usize,
    pub prompts_outside: usize,
    pub edited_files: Vec<String>,
    pub active_dates: Vec<String>,
    pub end_str: String,
    pub outside_range: bool,
    pub cwd: Option<String>,
    pub tool_errors: i64,
    pub corrections: i64,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub title: String,
}

impl SessionItem {
    pub fn is_substantive(&self) -> bool {
        !self.prompts.is_empty() || !self.edited_files.is_empty()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectSummary {
    pub name: String,
    pub source: String,
    pub cwd: Option<String>,
    pub sources: Vec<String>,
    pub sessions: Vec<SessionItem>,
    pub total_net_loc: i64,
    pub total_added: i64,
    pub total_deleted: i64,
    pub total_rework: i64,
    pub total_cost: f64,
    pub total_tokens: i64,
    pub total_duration_hours: f64,
    pub total_prompts: usize,
    pub models: BTreeSet<String>,
    pub edited_files: Vec<String>,
    pub active_dates: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WeeklyAggregate {
    pub since: String,
    pub until: String,
    pub title_label: String,
    pub total_sessions: usize,
    pub skipped_sessions: usize,
    pub skipped_examples: Vec<String>,
    pub total_prompts: usize,
    pub total_trivial_prompts: usize,
    pub total_prompts_outside: usize,
    pub undated_prompts: usize,
    pub active_days: usize,
    pub total_net_loc: i64,
    pub total_added: i64,
    pub total_deleted: i64,
    pub total_rework: i64,
    pub total_cost: f64,
    pub total_tokens: i64,
    pub total_tool_errors: i64,
    pub total_corrections: i64,
    pub cross_range_sessions: usize,
    pub source_counts: BTreeMap<String, usize>,
    pub model_counts: BTreeMap<String, usize>,
    pub project_summaries: Vec<ProjectSummary>,
    pub day_index: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub dedupe_tokens: i64,
    #[serde(default)]
    pub dedupe_cost: f64,
    #[serde(default)]
    pub dedupe_net_loc: i64,
    #[serde(default)]
    pub dedupe_linked_executions: usize,
}

fn range_ms(since: &str, until: &str) -> (i64, i64) {
    let start_ms = NaiveDate::parse_from_str(since, "%Y-%m-%d")
        .ok()
        .and_then(|d| {
            Local
                .from_local_datetime(&NaiveDateTime::new(d, NaiveTime::MIN))
                .earliest()
        })
        .map(|dt| dt.timestamp_millis())
        .unwrap_or(0);
    let end_ms = NaiveDate::parse_from_str(until, "%Y-%m-%d")
        .ok()
        .and_then(|d| {
            let next = d + Duration::days(1);
            Local
                .from_local_datetime(&NaiveDateTime::new(next, NaiveTime::MIN))
                .earliest()
        })
        .map(|dt| dt.timestamp_millis() - 1)
        .unwrap_or(9_999_999_999_999);
    (start_ms, end_ms)
}

fn session_activity(
    rep: &SessionReport,
    start_ms: i64,
    end_ms: i64,
) -> (Vec<String>, bool, Option<i64>) {
    let u = &rep.usage;
    let stamps: Vec<i64> = u
        .turn_stats
        .iter()
        .filter_map(|t| t.ts.filter(|&x| x > 0))
        .collect();
    if !stamps.is_empty() {
        let mut inside: BTreeSet<String> = BTreeSet::new();
        for &t in &stamps {
            if t >= start_ms && t <= end_ms {
                let d = date_of_ms(t);
                if !d.is_empty() {
                    inside.insert(d);
                }
            }
        }
        let outside = stamps.iter().any(|&t| t < start_ms || t > end_ms);
        let last = stamps.into_iter().max();
        return (inside.into_iter().collect(), outside, last);
    }
    let Some(st) = u.started_at.filter(|&x| x > 0) else {
        return (Vec::new(), false, None);
    };
    let en = u.ended_at.filter(|&x| x > 0).unwrap_or(st);
    if en < start_ms || st > end_ms {
        return (Vec::new(), true, Some(en));
    }
    let lo = st.max(start_ms);
    let hi = en.min(end_ms);
    let mut dates = Vec::new();
    if let (Some(d_lo), Some(d_hi)) = (local_dt_from_ms(lo), local_dt_from_ms(hi)) {
        let mut cur = d_lo.date_naive();
        let last = d_hi.date_naive();
        while cur <= last {
            dates.push(cur.format("%Y-%m-%d").to_string());
            cur += Duration::days(1);
        }
    }
    (dates, st < start_ms || en > end_ms, Some(en))
}

pub fn read_session_user_prompts_timed(
    rep: &SessionReport,
    source: &str,
) -> Vec<(String, Option<i64>)> {
    user_input::read_user_messages_timed(
        source,
        Some(rep.meta.path.as_path()),
        rep.meta.session_id.as_deref(),
    )
    .into_iter()
    .filter_map(|(m, ts)| {
        let trimmed = m.trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some((trimmed, ts))
        }
    })
    .collect()
}

pub fn collect_weekly_data(
    since: &str,
    until: &str,
    project_refs: Option<&[ProjectRef]>,
    scope_source: &str,
    mut progress: Option<&mut dyn FnMut(usize, usize, &str)>,
) -> WeeklyAggregate {
    let (start_ms, end_ms) = range_ms(since, until);
    let mut projs = project_refs
        .map(<[ProjectRef]>::to_vec)
        .unwrap_or_else(|| paths::list_project_refs(scope_source));
    crate::readers::antigravity::deduplicate_rollup_refs(&mut projs);

    let mut items: Vec<SessionItem> = Vec::new();
    let mut t3_recons: Vec<(usize, Vec<crate::models::ExecutionReconciliation>)> = Vec::new();
    let mut skipped: Vec<SessionItem> = Vec::new();
    let total_proj = projs.len();

    for (i, p) in projs.iter().enumerate() {
        let pname = if p.display_name.is_empty() {
            &p.key
        } else {
            &p.display_name
        };
        if let Some(ref mut cb) = progress {
            cb(i + 1, total_proj, pname);
        }
        let src = if p.source.is_empty() {
            "claude"
        } else {
            p.source.as_str()
        };
        let excl = crate::hidden_store::hidden_keys(src);
        let Ok(a) = analyze::analyze_project(
            &p.key,
            &AnalyzeOptions {
                source: src,
                project_ref: Some(p),
                exclude_keys: if excl.is_empty() { None } else { Some(&excl) },
                ..AnalyzeOptions::default()
            },
        ) else {
            continue;
        };

        for r in &a.reports {
            let (mut dates, outside, last_ms) = session_activity(r, start_ms, end_ms);
            let u = &r.usage;
            if dates.is_empty() {
                let st0 = u.started_at.unwrap_or(0);
                let en0 = u.ended_at.unwrap_or(st0);
                if st0 <= 0 || st0 > end_ms || en0 < start_ms {
                    continue;
                }
            }
            let st = u
                .started_at
                .filter(|&x| x > 0)
                .or(last_ms)
                .unwrap_or(start_ms);
            let cwd = r.meta.cwd.clone().or_else(|| p.cwd.clone());
            let timed = read_session_user_prompts_timed(r, src);
            let inside: Vec<(String, Option<i64>)> = timed
                .iter()
                .filter(|(_, ts)| match ts {
                    None => true,
                    Some(t) => *t >= start_ms && *t <= end_ms,
                })
                .cloned()
                .collect();

            let mut date_set: BTreeSet<String> = dates.into_iter().collect();
            for (_, ts) in &inside {
                if let Some(t) = ts {
                    let d = date_of_ms(*t);
                    if !d.is_empty() {
                        date_set.insert(d);
                    }
                }
            }
            dates = date_set.into_iter().collect();
            if dates.is_empty() {
                continue;
            }
            let keep: Vec<(String, Option<i64>)> = inside
                .iter()
                .filter(|(m, _)| !is_trivial_prompt(m))
                .cloned()
                .collect();
            let prompts: Vec<String> = keep.iter().map(|(m, _)| m.clone()).collect();
            let prompt_times: Vec<Option<i64>> = keep.iter().map(|(_, t)| *t).collect();
            let sid = r.meta.session_id.clone().unwrap_or_else(|| {
                r.meta
                    .path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_string()
            });
            let item = SessionItem {
                session_id: sid,
                source: src.to_string(),
                project: project_name(cwd.as_deref(), pname),
                datetime_str: datetime_of_ms(st),
                date_str: date_of_ms(st),
                net_loc: r.net_loc.unwrap_or(0),
                added: r.code_added.unwrap_or(0),
                deleted: r.code_deleted.unwrap_or(0),
                rework: r.code_reworked.unwrap_or(0),
                cost: r.cost,
                tokens: u.total(),
                models: u.per_model.keys().cloned().collect(),
                duration_min: r.session_duration_minutes.unwrap_or(0.0),
                prompts,
                prompt_times,
                trivial_prompts: inside.len().saturating_sub(keep.len()),
                prompts_outside: timed.len().saturating_sub(inside.len()),
                edited_files: edited_files(r, Some(start_ms), Some(end_ms)),
                active_dates: dates,
                end_str: last_ms.map(datetime_of_ms).unwrap_or_default(),
                outside_range: outside || timed.len() > inside.len(),
                cwd,
                tool_errors: u.tool_errors,
                corrections: u.correction_msg_count,
                path: Some(r.meta.path.to_string_lossy().into_owned()),
                title: r.meta.title.clone().unwrap_or_default(),
            };
            if item.is_substantive() {
                if src == "t3" && !r.reconciliation.is_empty() {
                    t3_recons.push((items.len(), r.reconciliation.clone()));
                }
                items.push(item);
            } else {
                skipped.push(item);
            }
        }
    }

    // Two-Plane exact overlap deduplication (`AGENTS.md` #46): deduct proven T3/Native overlap
    // when both the T3 orchestration workflow and its linked native session are counted in `items`.
    let mut dedupe_tokens = 0i64;
    let mut dedupe_cost = 0.0f64;
    let mut dedupe_net_loc = 0i64;
    let mut dedupe_linked_executions = 0usize;
    if !t3_recons.is_empty() {
        let present_native: HashSet<(String, String)> = items
            .iter()
            .filter(|s| s.source != "t3" && !s.session_id.is_empty())
            .map(|s| (s.source.clone(), s.session_id.clone()))
            .collect();
        for (idx, recons) in t3_recons {
            let adj = crate::cross_source::dedupe_adjustments(&recons, &present_native);
            if !adj.keys.is_empty() || !adj.loc_keys.is_empty() {
                let dup_tok = adj.usage.total();
                let slot = &mut items[idx];
                slot.tokens = (slot.tokens - dup_tok).max(0);
                slot.cost = (slot.cost - adj.cost_usd).max(0.0);
                slot.added = (slot.added - adj.loc_added).max(0);
                slot.deleted = (slot.deleted - adj.loc_deleted).max(0);
                slot.net_loc -= adj.loc_net;
                dedupe_tokens += dup_tok;
                dedupe_cost += adj.cost_usd;
                dedupe_net_loc += adj.loc_net;
                dedupe_linked_executions += adj.keys.len();
            }
        }
    }

    items.sort_by(|a, b| a.datetime_str.cmp(&b.datetime_str));
    let mut agg = aggregate_weekly(since, until, items, skipped);
    agg.dedupe_tokens = dedupe_tokens;
    agg.dedupe_cost = dedupe_cost;
    agg.dedupe_net_loc = dedupe_net_loc;
    agg.dedupe_linked_executions = dedupe_linked_executions;
    agg
}

fn aggregate_weekly(
    since: &str,
    until: &str,
    items: Vec<SessionItem>,
    skipped: Vec<SessionItem>,
) -> WeeklyAggregate {
    let mut agg = WeeklyAggregate {
        since: since.to_string(),
        until: until.to_string(),
        title_label: format!("周报 ({since} ~ {until})"),
        ..Default::default()
    };

    let mut group_order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, ProjectSummary> = HashMap::new();
    let mut src_by_group: HashMap<String, HashMap<String, usize>> = HashMap::new();
    let mut day_proj: BTreeMap<String, HashMap<String, usize>> = BTreeMap::new();

    for s in &items {
        let key = match s.cwd.as_deref().filter(|c| !c.is_empty()) {
            Some(c) => normcase_path(c),
            None => format!("name:{}:{}", s.source, s.project),
        };
        if !groups.contains_key(&key) {
            group_order.push(key.clone());
            groups.insert(
                key.clone(),
                ProjectSummary {
                    name: s.project.clone(),
                    source: s.source.clone(),
                    cwd: s.cwd.clone(),
                    ..Default::default()
                },
            );
            src_by_group.insert(key.clone(), HashMap::new());
        }
        let ps = groups.get_mut(&key).unwrap();
        ps.sessions.push(s.clone());
        *src_by_group
            .get_mut(&key)
            .unwrap()
            .entry(s.source.clone())
            .or_insert(0) += 1;
        ps.total_net_loc += s.net_loc;
        ps.total_added += s.added;
        ps.total_deleted += s.deleted;
        ps.total_rework += s.rework;
        ps.total_cost += s.cost;
        ps.total_tokens += s.tokens;
        ps.total_duration_hours += s.duration_min / 60.0;
        ps.total_prompts += s.prompts.len();
        for m in &s.models {
            ps.models.insert(m.clone());
        }
        for f in &s.edited_files {
            if !ps.edited_files.contains(f) {
                ps.edited_files.push(f.clone());
            }
        }
        for d in &s.active_dates {
            if !ps.active_dates.contains(d) {
                ps.active_dates.push(d.clone());
            }
        }

        agg.total_prompts += s.prompts.len();
        agg.total_trivial_prompts += s.trivial_prompts;
        agg.total_prompts_outside += s.prompts_outside;
        agg.undated_prompts += s.prompt_times.iter().filter(|t| t.is_none()).count();
        agg.total_net_loc += s.net_loc;
        agg.total_added += s.added;
        agg.total_deleted += s.deleted;
        agg.total_rework += s.rework;
        agg.total_cost += s.cost;
        agg.total_tokens += s.tokens;
        agg.total_tool_errors += s.tool_errors;
        agg.total_corrections += s.corrections;
        if s.outside_range {
            agg.cross_range_sessions += 1;
        }
        *agg.source_counts.entry(s.source.clone()).or_insert(0) += 1;
        for m in &s.models {
            *agg.model_counts.entry(m.clone()).or_insert(0) += 1;
        }
    }

    // Disambiguate colliding display names by parent directory or source label
    let mut by_name: HashMap<String, Vec<String>> = HashMap::new();
    for k in &group_order {
        let name = groups[k].name.clone();
        by_name.entry(name).or_default().push(k.clone());
    }
    let mut used_names: HashSet<String> = by_name.keys().cloned().collect();
    for keys in by_name.values() {
        if keys.len() > 1 {
            for k in keys {
                let ps = groups.get_mut(k).unwrap();
                let parent = ps
                    .cwd
                    .as_deref()
                    .map(path_parent_name)
                    .filter(|s| !s.is_empty());
                let suffix = parent.unwrap_or_else(|| source_label(&ps.source));
                let base_name = ps.name.clone();
                let mut candidate = format!("{base_name}（{suffix}）");
                let mut idx = 2usize;
                while used_names.contains(&candidate) {
                    candidate = format!("{base_name}（{suffix} {idx}）");
                    idx += 1;
                }
                ps.name = candidate.clone();
                used_names.insert(candidate);
            }
        }
    }

    for k in &group_order {
        let ps = groups.get_mut(k).unwrap();
        let counts = &src_by_group[k];
        let mut srcs: Vec<String> = counts.keys().cloned().collect();
        srcs.sort_by(|a, b| counts[b].cmp(&counts[a]).then_with(|| a.cmp(b)));
        if let Some(first) = srcs.first() {
            ps.source = first.clone();
        }
        ps.sources = srcs;
        ps.active_dates.sort();
        let final_name = ps.name.clone();
        for s in &mut ps.sessions {
            s.project = final_name.clone();
            for d in &s.active_dates {
                *day_proj
                    .entry(d.clone())
                    .or_default()
                    .entry(final_name.clone())
                    .or_insert(0) += 1;
            }
        }
    }

    let mut summaries: Vec<ProjectSummary> = groups.into_values().collect();
    summaries.sort_by(|a, b| {
        b.total_prompts
            .cmp(&a.total_prompts)
            .then_with(|| b.edited_files.len().cmp(&a.edited_files.len()))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    let mut day_index = BTreeMap::new();
    for (d, counts) in day_proj {
        let mut names: Vec<String> = counts.keys().cloned().collect();
        names.sort_by(|a, b| {
            counts[b]
                .cmp(&counts[a])
                .then_with(|| a.to_lowercase().cmp(&b.to_lowercase()))
        });
        day_index.insert(d, names);
    }

    agg.active_days = day_index.len();
    agg.day_index = day_index;
    agg.project_summaries = summaries;
    agg.total_sessions = items.len();
    agg.skipped_sessions = skipped.len();

    let mut ex = Vec::new();
    for s in &skipped {
        if !ex.contains(&s.project) {
            ex.push(s.project.clone());
            if ex.len() >= 6 {
                break;
            }
        }
    }
    agg.skipped_examples = ex;
    agg
}

fn fmt_signed_comma(n: i64) -> String {
    let sign = if n >= 0 { "+" } else { "-" };
    let abs_str = crate::format::fmt_int(Some(n.abs()));
    format!("{sign}{abs_str}")
}

fn format_short_session_id(sid: &str) -> String {
    let chars: Vec<char> = sid.chars().collect();
    if chars.len() <= 16 {
        return sid.to_string();
    }
    if chars[..8].iter().all(|c| c.is_ascii_hexdigit()) {
        return chars[..8].iter().collect();
    }
    let head: String = chars[..8].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}…{tail}")
}

fn session_header(idx: usize, s: &SessionItem) -> String {
    let start_hm = s.datetime_str.get(11..16).unwrap_or("");
    let mut head = format!("{} {start_hm}", short_date(&s.date_str));
    if !s.end_str.is_empty() && s.end_str.len() >= 16 {
        let end_date = &s.end_str[..10];
        let end_hm = &s.end_str[11..16];
        if end_date == s.date_str {
            head.push_str(&format!("–{end_hm}"));
        } else {
            head.push_str(&format!(" → {} {end_hm}", short_date(end_date)));
        }
    }
    let mut bits = vec![
        format!("**{idx}. {head}**"),
        source_label(&s.source).to_string(),
    ];
    if !s.edited_files.is_empty() {
        bits.push(format!("编辑 {} 个文件", s.edited_files.len()));
    }
    if s.net_loc != 0 {
        let suffix = if s.outside_range {
            "（整个会话）"
        } else {
            ""
        };
        bits.push(format!("净增 {} 行{suffix}", fmt_signed_comma(s.net_loc)));
    }
    if s.outside_range {
        bits.push("跨周期".to_string());
    }
    let short_sid = format_short_session_id(&s.session_id);
    bits.push(format!("会话 {short_sid}"));
    bits.join("，")
}

fn prompt_time_prefix(ts: Option<i64>, with_date: bool) -> String {
    let Some(ms) = ts else {
        return String::new();
    };
    let Some(dt) = local_dt_from_ms(ms) else {
        return String::new();
    };
    if with_date {
        dt.format("%m-%d %H:%M ").to_string()
    } else {
        dt.format("%H:%M ").to_string()
    }
}

fn files_line(files: &[String], cwd: Option<&str>, max_shown: usize) -> String {
    let shown: Vec<String> = files
        .iter()
        .take(max_shown)
        .map(|f| format!("`{}`", rel_display(f, cwd)))
        .collect();
    let more = if files.len() > max_shown {
        format!(" 等 {} 个", files.len())
    } else {
        String::new()
    };
    format!("{}{more}", shown.join("、"))
}

pub fn render_session_details(agg: &WeeklyAggregate) -> Vec<String> {
    render_session_details_with_digests(agg, None)
}

fn pick_concise_session_conclusions(
    replies: &[SessionAssistantReply],
) -> Vec<&SessionAssistantReply> {
    // Keep up to the last 2 substantive assistant replies (preferring replies >= 24 chars)
    // so each local session entry clearly shows what was delivered/concluded.
    let substantive: Vec<&SessionAssistantReply> = replies
        .iter()
        .filter(|r| r.text.trim().chars().count() >= 24)
        .collect();
    let pool = if substantive.is_empty() {
        replies.iter().collect::<Vec<_>>()
    } else {
        substantive
    };
    let take_n = pool.len().min(2);
    pool[pool.len().saturating_sub(take_n)..].to_vec()
}

pub fn render_session_details_with_digests(
    agg: &WeeklyAggregate,
    digests: Option<&HashMap<String, SessionTranscriptDigest>>,
) -> Vec<String> {
    let mut lines = Vec::new();
    if agg.project_summaries.is_empty() {
        lines.push("所选区间内没有有内容的会话。".to_string());
        return lines;
    }
    for ps in &agg.project_summaries {
        lines.push(format!("### {}", ps.name));
        let mut meta = Vec::new();
        if let Some(ref c) = ps.cwd {
            meta.push(format!("`{c}`"));
        }
        meta.push(
            ps.sources
                .iter()
                .map(|x| source_label(x))
                .collect::<Vec<_>>()
                .join(" + "),
        );
        meta.push(format!("{} 个会话", ps.sessions.len()));
        meta.push(format!("{} 条提问", ps.total_prompts));
        if !ps.edited_files.is_empty() {
            meta.push(format!("编辑 {} 个文件", ps.edited_files.len()));
        }
        lines.push(meta.join("，"));
        lines.push(String::new());
        for (i, s) in ps.sessions.iter().enumerate() {
            let title_part = if !s.title.trim().is_empty() {
                format!(" · {}", md_safe(&one_line(&s.title, 72)))
            } else {
                String::new()
            };
            lines.push(format!("#### {}{title_part}", session_header(i + 1, s)));
            let multi_day = s.active_dates.len() > 1;
            for (idx, p) in s.prompts.iter().enumerate() {
                let ts = s.prompt_times.get(idx).copied().flatten();
                lines.push(format!(
                    "- {}{}",
                    prompt_time_prefix(ts, multi_day),
                    md_safe(&one_line(p, PROMPT_CLIP))
                ));
            }
            let mut extra = Vec::new();
            if s.trivial_prompts > 0 {
                extra.push(format!(
                    "另有 {} 条简短回复，如「继续」「好的」",
                    s.trivial_prompts
                ));
            }
            if s.prompts_outside > 0 {
                extra.push(format!("{} 条提问在区间外，未列出", s.prompts_outside));
            }
            if !extra.is_empty() {
                lines.push(format!("- （{}）", extra.join("；")));
            }
            if let Some(dg) =
                digests.and_then(|m| m.get(&weekly_digest_key(&s.source, &s.session_id)))
            {
                let conclusions = pick_concise_session_conclusions(&dg.assistant_replies);
                for rep in conclusions {
                    let t = prompt_time_prefix(rep.ts, multi_day);
                    let t = t.trim();
                    let label = if t.is_empty() {
                        "**AI 结论**".to_string()
                    } else {
                        format!("**AI 结论**（{t}）")
                    };
                    lines.push(format!(
                        "- {label}：{}",
                        md_safe(&one_line(&rep.text, 320))
                    ));
                }
                let failed_tools: Vec<String> = dg
                    .tool_actions
                    .iter()
                    .filter(|a| {
                        a.status.eq_ignore_ascii_case("error")
                            || a.status.eq_ignore_ascii_case("failed")
                            || a.exit_code.is_some_and(|c| c != 0)
                    })
                    .take(3)
                    .map(|a| {
                        if a.detail.is_empty() {
                            md_safe(&a.title)
                        } else {
                            format!("{}（{}）", md_safe(&a.title), md_safe(&one_line(&a.detail, 80)))
                        }
                    })
                    .collect();
                if !failed_tools.is_empty() {
                    lines.push(format!("- **异常命令/工具**：{}", failed_tools.join("；")));
                }
            }
            if !s.edited_files.is_empty() {
                lines.push(format!(
                    "> 编辑过：{}",
                    files_line(&s.edited_files, s.cwd.as_deref(), FILES_SHOWN)
                ));
            }
            lines.push(String::new());
        }
    }
    lines
}

fn overview_lines(agg: &WeeklyAggregate) -> Vec<String> {
    let mut lines = vec![
        format!(
            "> 活跃 {} 天，涉及 {} 个项目，共 {} 个会话，发出 {} 条提问",
            agg.active_days,
            agg.project_summaries.len(),
            agg.total_sessions,
            agg.total_prompts
        ),
        String::new(),
        "## 每日概览".to_string(),
    ];
    let parsed = NaiveDate::parse_from_str(&agg.since, "%Y-%m-%d")
        .ok()
        .zip(NaiveDate::parse_from_str(&agg.until, "%Y-%m-%d").ok());
    if let Some((mut cur, last)) = parsed.filter(|(a, b)| (*b - *a).num_days() <= 31) {
        while cur <= last {
            let key = cur.format("%Y-%m-%d").to_string();
            let rhs = match agg.day_index.get(&key) {
                Some(projs) if !projs.is_empty() => projs.join("、"),
                _ => "无记录".to_string(),
            };
            lines.push(format!("- **{}**：{rhs}", short_date(&key)));
            cur += Duration::days(1);
        }
    } else {
        for (key, projs) in &agg.day_index {
            lines.push(format!("- **{}**：{}", short_date(key), projs.join("、")));
        }
    }
    lines.push(String::new());
    lines
}

fn footer_lines(agg: &WeeklyAggregate) -> Vec<String> {
    let mut lines = vec![
        "---".to_string(),
        format!(
            "本期数据：{} 个会话，{} 条提问，净增 {} 行，成本 {}",
            agg.total_sessions,
            agg.total_prompts,
            fmt_signed_comma(agg.total_net_loc),
            crate::format::fmt_money(Some(agg.total_cost))
        ),
    ];
    if agg.skipped_sessions > 0 {
        lines.push(format!(
            "未列出：{} 个无实质内容的会话（无提问或只有简短回复，且没有编辑文件；涉及 {}）。",
            agg.skipped_sessions,
            agg.skipped_examples.join("、")
        ));
    }
    if agg.cross_range_sessions > 0 {
        let mut note = format!(
            "注：{} 个会话标记「跨周期」——只列出区间内发出的提问与区间内回合编辑的文件",
            agg.cross_range_sessions
        );
        if agg.total_prompts_outside > 0 {
            note.push_str(&format!(
                "（区间外 {} 条提问未列出）",
                agg.total_prompts_outside
            ));
        }
        note.push_str("；净增行数按整个会话统计。");
        lines.push(note);
    }
    if agg.undated_prompts > 0 {
        lines.push(format!(
            "注：{} 条提问数据源未记录时间，按所属会话列出。",
            agg.undated_prompts
        ));
    }
    if agg.dedupe_tokens > 0 || agg.dedupe_cost > 0.0 {
        lines.push(format!(
            "注：双平面同源对账已自动扣减 T3 编排流与本地原生会话重叠计量（{} Token，成本 {}）。",
            crate::format::fmt_int(Some(agg.dedupe_tokens)),
            crate::format::fmt_money(Some(agg.dedupe_cost))
        ));
    }
    lines.push("「编辑过」统计的是编辑类工具调用涉及的文件（含失败的尝试）。".to_string());
    lines
}

pub fn generate_offline_markdown(agg: &WeeklyAggregate) -> String {
    let span = format_date_span(&agg.since, &agg.until);
    let title = if span.is_empty() {
        format!("# 工作回顾 {} ~ {}", agg.since, agg.until)
    } else {
        format!("# 工作回顾 {} ~ {}（{span}）", agg.since, agg.until)
    };
    let mut lines = vec![title, String::new()];
    lines.extend(overview_lines(agg));
    lines.push("## 按项目".to_string());
    lines.push(String::new());
    lines.extend(render_session_details(agg));
    lines.extend(footer_lines(agg));
    format!("{}\n", lines.join("\n").trim_end())
}

#[derive(Debug, Clone, Default)]
pub struct SessionAssistantReply {
    pub ts: Option<i64>,
    pub text: String,
}

#[derive(Debug, Clone, Default)]
pub struct SessionToolAction {
    pub ts: Option<i64>,
    pub kind: String,
    pub title: String,
    pub detail: String,
    pub status: String,
    pub exit_code: Option<i64>,
    pub error_preview: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct SessionTranscriptDigest {
    pub assistant_replies: Vec<SessionAssistantReply>,
    pub tool_actions: Vec<SessionToolAction>,
}

pub fn weekly_digest_key(source: &str, session_id: &str) -> String {
    format!("{source}:{session_id}")
}

fn is_substantive_weekly_tool(kind: &str, status: &str, exit_code: Option<i64>) -> bool {
    let failed = status.eq_ignore_ascii_case("error")
        || status.eq_ignore_ascii_case("failed")
        || exit_code.is_some_and(|c| c != 0);
    if failed {
        return true;
    }
    matches!(
        kind.to_lowercase().as_str(),
        "edit"
            | "write"
            | "bash"
            | "shell"
            | "exec"
            | "run"
            | "command"
            | "terminal"
            | "agent"
            | "subagent"
            | "mcp"
            | "patch"
            | "delete"
    )
}

fn extract_one_session_digest(
    item: &SessionItem,
    start_ms: i64,
    end_ms: i64,
) -> SessionTranscriptDigest {
    let Some(path_str) = item.path.as_deref().filter(|s| !s.is_empty()) else {
        return SessionTranscriptDigest::default();
    };
    let Ok(tr) = transcript_sources::build_transcript(
        &item.source,
        Path::new(path_str),
        if item.session_id.is_empty() {
            None
        } else {
            Some(item.session_id.as_str())
        },
        None,
    ) else {
        return SessionTranscriptDigest::default();
    };

    let mut assistant_replies: Vec<SessionAssistantReply> = Vec::new();
    let mut tool_actions: Vec<SessionToolAction> = Vec::new();
    let mut call_index_by_id: HashMap<String, usize> = HashMap::new();

    for msg in &tr.messages {
        if msg.injected {
            continue;
        }
        if let Some(t) = msg.ts.filter(|&x| x > 0) {
            if t < start_ms || t > end_ms {
                continue;
            }
        }
        if msg.role == "assistant" {
            let mut text_parts: Vec<&str> = Vec::new();
            for blk in &msg.blocks {
                if let Block::Text(tb) = blk {
                    let trimmed = tb.text.trim();
                    if !trimmed.is_empty() {
                        text_parts.push(trimmed);
                    }
                }
            }
            if !text_parts.is_empty() {
                let joined = text_parts.join("\n");
                assistant_replies.push(SessionAssistantReply {
                    ts: msg.ts,
                    text: joined,
                });
            }
        }

        for blk in &msg.blocks {
            match blk {
                Block::ToolCall(tc) => {
                    let idx = tool_actions.len();
                    let detail = tc
                        .detail
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(&tc.input_preview);
                    tool_actions.push(SessionToolAction {
                        ts: msg.ts,
                        kind: if tc.kind.is_empty() {
                            tc.raw_name.clone()
                        } else {
                            tc.kind.clone()
                        },
                        title: if tc.title.is_empty() {
                            tc.raw_name.clone()
                        } else {
                            tc.title.clone()
                        },
                        detail: one_line(detail, 180),
                        status: "ok".to_string(),
                        exit_code: None,
                        error_preview: None,
                    });
                    if !tc.id.is_empty() {
                        call_index_by_id.insert(tc.id.clone(), idx);
                    }
                }
                Block::ToolResult(trb) => {
                    if let Some(&idx) = call_index_by_id.get(&trb.call_id) {
                        if let Some(slot) = tool_actions.get_mut(idx) {
                            if !trb.status.is_empty() {
                                slot.status = trb.status.clone();
                            }
                            slot.exit_code = trb.exit_code;
                            let is_err = trb.status.eq_ignore_ascii_case("error")
                                || trb.status.eq_ignore_ascii_case("failed")
                                || trb.exit_code.is_some_and(|c| c != 0);
                            if is_err && !trb.preview.trim().is_empty() {
                                slot.error_preview = Some(one_line(&trb.preview, 200));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    tool_actions.retain(|a| is_substantive_weekly_tool(&a.kind, &a.status, a.exit_code));
    SessionTranscriptDigest {
        assistant_replies,
        tool_actions,
    }
}

/// Lazily extracts AI assistant progress replies and key tool actions in parallel across all
/// substantive sessions in `agg`, bounded to `[agg.since, agg.until]`.
pub fn extract_weekly_transcript_digests(
    agg: &WeeklyAggregate,
) -> HashMap<String, SessionTranscriptDigest> {
    let (start_ms, end_ms) = range_ms(&agg.since, &agg.until);
    let sessions: Vec<&SessionItem> = agg
        .project_summaries
        .iter()
        .flat_map(|ps| ps.sessions.iter())
        .collect();

    sessions
        .par_iter()
        .map(|s| {
            let key = weekly_digest_key(&s.source, &s.session_id);
            let digest = extract_one_session_digest(s, start_ms, end_ms);
            (key, digest)
        })
        .collect()
}

struct WeeklyDetailProfile {
    prompt_clip: usize,
    max_prompts: usize,
    reply_clip: usize,
    max_replies: usize,
    max_files: usize,
    max_tools: usize,
    char_budget: usize,
}

fn weekly_detail_profile(detail: &str) -> WeeklyDetailProfile {
    match detail.trim().to_lowercase().as_str() {
        "standard" => WeeklyDetailProfile {
            prompt_clip: 300,
            max_prompts: 24,
            reply_clip: 500,
            max_replies: 2,
            max_files: 15,
            max_tools: 10,
            char_budget: 80_000,
        },
        "rich" => WeeklyDetailProfile {
            prompt_clip: 800,
            max_prompts: 60,
            reply_clip: 1000,
            max_replies: 8,
            max_files: 40,
            max_tools: 25,
            char_budget: 260_000,
        },
        _ => WeeklyDetailProfile {
            // "full" — high detail while staying safely inside typical gateway body & 200K+ context limits
            prompt_clip: 2500,
            max_prompts: 180,
            reply_clip: 2500,
            max_replies: 32,
            max_files: 100,
            max_tools: 60,
            char_budget: 500_000,
        },
    }
}

fn sample_indices_preserve_tail(total: usize, limit: usize, keep_tail: usize) -> Vec<usize> {
    if total == 0 || limit == 0 {
        return Vec::new();
    }
    if total <= limit {
        return (0..total).collect();
    }
    if limit == 1 {
        return vec![total - 1];
    }
    let tail = keep_tail.min(limit.saturating_sub(1)).min(total);
    let head_budget = limit.saturating_sub(tail);
    let head_span = total.saturating_sub(tail);
    let mut picked: BTreeSet<usize> = BTreeSet::new();
    if head_budget == 1 && head_span > 0 {
        picked.insert(0);
    } else if head_budget > 1 && head_span > 0 {
        for i in 0..head_budget {
            let idx = (i * (head_span - 1)) / (head_budget - 1);
            picked.insert(idx);
        }
    }
    for idx in (total - tail)..total {
        picked.insert(idx);
    }
    picked.into_iter().collect()
}

fn build_weekly_system_prompt(include_metrics: bool, include_dialog: bool, include_tools: bool) -> String {
    let mut sources_desc = Vec::new();
    if include_metrics {
        sources_desc.push("项目与会话概览、净增代码行、纠偏/报错计数和编辑过的文件");
    }
    if include_dialog {
        sources_desc.push("TA 亲自发出的提问原文以及 AI 在对话中的阶段性进展与交付总结回复");
    }
    if include_tools {
        sources_desc.push("关键工具操作、测试/构建命令执行结果与报错摘要");
    }
    let facts_line = if sources_desc.is_empty() {
        "每个会话的工作记录摘要".to_string()
    } else {
        sources_desc.join("、")
    };
    format!(
        "你在帮一位研发工程师整理「研发周报」并做一周复盘。TA 的工作分散在多个 AI 编程助手（Claude Code、Codex、Antigravity、T3 Code 等）和多个代码仓库里，下面提供的是{facts_line}。\n\n\
【写作要求】\n\
1. **讲人话，禁黑话**：禁止使用互联网黑话、造词和汇报套话（例如赋能、沉淀、抓手、闭环、高杠杆、收口、生态、矩阵、链路、维度、心智等），直接用工程师日常交流的平实语言写清楚事实和判断。\n\
2. **不要写流水账**：程序会在你的输出下方自动拼接「按会话整理的本地详细记录」，因此你**不要**再写「项目详细进展」，也不要按时间复述每场会话的过程。\n\
3. **按项目归纳 + 编号（1. 2. 3.）**：\n\
   - 同一个项目的工作全部归到同一个 `### <项目名>` 下面（按主要项目在前排序），不要把同一个项目拆成好几块。\n\
   - 每个项目下用 `1.` `2.` `3.` 列出合并后的事情；同一件事跨多天或多场会话的合并成一条。每条 1~2 句，写清做了什么、涉及日期和目前结果（已完成/已验证/进行中/待提交）。\n\
   - `## 悬而未决` 同样按 `### <项目名>` + `1.` `2.` `3.` 列出还没解决的问题、没合入的改动、失败的测试或外部卡点；没有就省略这一节。\n\
4. **写好「本周复盘」，真正帮人想明白问题**（有真话才写，没证据就少写，绝不凑字数）：\n\
   - `这周重心分布`：概括这周主要时间花在哪些大块上（业务开发 / 工具脚本 / 环境维护），客观指出有没有同时开太多线导致进度分散。\n\
   - `定下来的关键方案`：从本周的重构、拆仓、推翻重写或范围调整里，挑出 3~5 个真正定下来的技术或产品决定（写清定下了什么、为什么这么定）。\n\
   - `反复折腾的地方`：跨会话找出这周反复出现或最耗时间的问题（环境、构建、依赖、或者让 AI 干活时老跑偏的地方），给出具体能落地的改法（精确到文件、规则或脚本）。\n\
   - `下周优先收尾`：从快做完但还没提交/没验证、或者一直挡着其他事的项目里，挑出下周开工最值得先处理的 2~3 件事，说明原因。\n\
5. **严守事实**：所有结论、数字和状态必须来自输入数据，**不要猜、不要编**；看不出结果的写「进行中」或「待验证」。不评人为效率分，不分析 Token 和费用。\n\
6. **排版**：输出 Markdown，只用 `#`、`##`、`###` 标题和 `1.` `2.` `3.` 有序列表（或简短段落），可用 **粗体** 和行内代码，不要用表格。\n\n\
【输出格式】\n\
# 研发周报（<起始日期> ~ <结束日期>）\n\
（2~3 句说清这周主要做了什么、整体进度如何）\n\n\
## 按项目汇总\n\n\
### <项目名 A>\n\
1. **<事情 1>**（MM-DD ~ MM-DD · 已完成/已验证）：具体改动与结果……\n\
2. **<事情 2>**（MM-DD · 进行中）：目前进度与卡点……\n\n\
### <项目名 B>\n\
1. **<事情 1>**（MM-DD · 已发布）：……\n\n\
## 悬而未决\n\n\
### <项目名 A>\n\
1. **<待办/问题 1>**：卡在哪里或还缺哪一步。\n\n\
## 本周复盘\n\n\
### 这周重心分布\n\
1. ……\n\n\
### 定下来的关键方案\n\
1. **<方案/决定>**（涉及项目）：定下了什么做法，原因是什么。\n\n\
### 反复折腾的地方\n\
1. **<问题>**（涉及项目/现象）：为什么反复耗时间，具体怎么改能省事。\n\n\
### 下周优先收尾\n\
1. **<事项>**（所属项目）：为什么下周先处理它最划算。"
    )
}

fn format_ts_short(ts: Option<i64>) -> Value {
    ts.and_then(local_dt_from_ms)
        .map(|dt| Value::String(dt.format("%m-%d %H:%M").to_string()))
        .unwrap_or(Value::Null)
}

fn render_weekly_payload_json(
    agg: &WeeklyAggregate,
    include_metrics: bool,
    include_dialog: bool,
    include_tools: bool,
    digests: Option<&HashMap<String, SessionTranscriptDigest>>,
    prof: &WeeklyDetailProfile,
    scale_pct: usize,
) -> String {
    let scale = |v: usize, min_v: usize| -> usize {
        if scale_pct >= 100 {
            v
        } else {
            ((v * scale_pct) / 100).max(min_v)
        }
    };
    let prompt_clip = scale(prof.prompt_clip, 180);
    let max_prompts = scale(prof.max_prompts, 8);
    let reply_clip = scale(prof.reply_clip, 280);
    let max_replies = scale(prof.max_replies, 1);
    let max_files = scale(prof.max_files, 8);
    let max_tools = scale(prof.max_tools, 5);

    let projects: Vec<Value> = agg
        .project_summaries
        .iter()
        .map(|ps| {
            let sessions: Vec<Value> = ps
                .sessions
                .iter()
                .map(|s| {
                    let mut obj = serde_json::Map::new();
                    if !s.title.trim().is_empty() {
                        obj.insert("title".into(), Value::String(one_line(&s.title, 120)));
                    }
                    obj.insert("start".into(), Value::String(s.datetime_str.clone()));
                    if !s.end_str.is_empty() {
                        obj.insert("last_activity".into(), Value::String(s.end_str.clone()));
                    }
                    obj.insert("active_dates_in_range".into(), json!(s.active_dates));
                    obj.insert("tool".into(), Value::String(source_label(&s.source).to_string()));
                    if s.outside_range {
                        obj.insert("spans_outside_range".into(), Value::Bool(true));
                    }

                    if include_metrics {
                        let edited: Vec<String> = s
                            .edited_files
                            .iter()
                            .take(max_files)
                            .map(|f| rel_display(f, s.cwd.as_deref()))
                            .collect();
                        obj.insert("edited_files".into(), json!(edited));
                        obj.insert("edited_files_total".into(), json!(s.edited_files.len()));
                        obj.insert("net_loc".into(), json!(s.net_loc));
                        obj.insert("added_loc".into(), json!(s.added));
                        obj.insert("deleted_loc".into(), json!(s.deleted));
                        if s.tool_errors > 0 {
                            obj.insert("tool_errors".into(), json!(s.tool_errors));
                        }
                        if s.corrections > 0 {
                            obj.insert("user_corrections".into(), json!(s.corrections));
                        }
                    }

                    let digest = digests.and_then(|m| m.get(&weekly_digest_key(&s.source, &s.session_id)));

                    if include_dialog {
                        let p_idxs = sample_indices_preserve_tail(s.prompts.len(), max_prompts, 4);
                        let user_prompts: Vec<Value> = p_idxs
                            .into_iter()
                            .map(|idx| {
                                let p = &s.prompts[idx];
                                let ts = s.prompt_times.get(idx).copied().flatten();
                                json!({
                                    "time": format_ts_short(ts),
                                    "text": one_line(p, prompt_clip),
                                })
                            })
                            .collect();
                        obj.insert("user_prompts".into(), Value::Array(user_prompts));
                        if s.prompts.len() > max_prompts {
                            obj.insert("user_prompts_total".into(), json!(s.prompts.len()));
                        }
                        if s.trivial_prompts > 0 {
                            obj.insert("short_replies_omitted".into(), json!(s.trivial_prompts));
                        }
                        if s.prompts_outside > 0 {
                            obj.insert(
                                "prompts_outside_range_omitted".into(),
                                json!(s.prompts_outside),
                            );
                        }

                        if let Some(dg) = digest {
                            if !dg.assistant_replies.is_empty() {
                                let keep_tail = if max_replies >= 6 { 3 } else { 1 };
                                let r_idxs = sample_indices_preserve_tail(
                                    dg.assistant_replies.len(),
                                    max_replies,
                                    keep_tail,
                                );
                                let replies: Vec<Value> = r_idxs
                                    .into_iter()
                                    .map(|idx| {
                                        let r = &dg.assistant_replies[idx];
                                        json!({
                                            "time": format_ts_short(r.ts),
                                            "text": one_line(&r.text, reply_clip),
                                        })
                                    })
                                    .collect();
                                obj.insert("assistant_progress_replies".into(), Value::Array(replies));
                                if dg.assistant_replies.len() > max_replies {
                                    obj.insert(
                                        "assistant_replies_total".into(),
                                        json!(dg.assistant_replies.len()),
                                    );
                                }
                            }
                        }
                    }

                    if include_tools {
                        if let Some(dg) = digest {
                            if !dg.tool_actions.is_empty() {
                                let t_idxs = sample_indices_preserve_tail(
                                    dg.tool_actions.len(),
                                    max_tools,
                                    5,
                                );
                                let actions: Vec<Value> = t_idxs
                                    .into_iter()
                                    .map(|idx| {
                                        let a = &dg.tool_actions[idx];
                                        let mut to = serde_json::Map::new();
                                        to.insert("kind".into(), Value::String(a.kind.clone()));
                                        to.insert("title".into(), Value::String(a.title.clone()));
                                        if !a.detail.is_empty() {
                                            to.insert("detail".into(), Value::String(a.detail.clone()));
                                        }
                                        to.insert("status".into(), Value::String(a.status.clone()));
                                        if let Some(code) = a.exit_code {
                                            to.insert("exit_code".into(), json!(code));
                                        }
                                        if let Some(ref err) = a.error_preview {
                                            to.insert("error".into(), Value::String(err.clone()));
                                        }
                                        Value::Object(to)
                                    })
                                    .collect();
                                obj.insert("key_tool_actions".into(), Value::Array(actions));
                                if dg.tool_actions.len() > max_tools {
                                    obj.insert(
                                        "key_tool_actions_total".into(),
                                        json!(dg.tool_actions.len()),
                                    );
                                }
                            }
                        }
                    }

                    Value::Object(obj)
                })
                .collect();

            let mut p_obj = serde_json::Map::new();
            p_obj.insert("project".into(), Value::String(ps.name.clone()));
            if include_metrics {
                if let Some(ref c) = ps.cwd {
                    p_obj.insert("path".into(), Value::String(c.clone()));
                }
                p_obj.insert("total_net_loc".into(), json!(ps.total_net_loc));
            }
            p_obj.insert("sessions".into(), Value::Array(sessions));
            Value::Object(p_obj)
        })
        .collect();

    let data_payload = json!({
        "date_range": format!("{} ~ {}", agg.since, agg.until),
        "projects": projects,
    });
    serde_json::to_string_pretty(&data_payload).unwrap_or_else(|_| "{}".to_string())
}

pub fn build_weekly_prompt_payload_with_options(
    agg: &WeeklyAggregate,
    scopes: &[String],
    detail: &str,
    digests: Option<&HashMap<String, SessionTranscriptDigest>>,
) -> (String, String) {
    let has = |k: &str| scopes.iter().any(|s| s == k || s == "full");
    let include_metrics = has("metrics");
    let include_dialog = has("dialog");
    let include_tools = has("tools");
    let prof = weekly_detail_profile(detail);

    let mut pretty = render_weekly_payload_json(
        agg,
        include_metrics,
        include_dialog,
        include_tools,
        digests,
        &prof,
        100,
    );
    for pct in [70usize, 45, 25] {
        if pretty.chars().count() <= prof.char_budget {
            break;
        }
        pretty = render_weekly_payload_json(
            agg,
            include_metrics,
            include_dialog,
            include_tools,
            digests,
            &prof,
            pct,
        );
    }

    let system_prompt = build_weekly_system_prompt(include_metrics, include_dialog, include_tools);
    let user_payload = format!(
        "以下是这段时间跨项目、跨会话的真实工作记录，请用平实的工程师语言整理研发周报并做复盘：\n\n```json\n{pretty}\n```"
    );
    (system_prompt, user_payload)
}

pub fn build_weekly_prompt_payload(agg: &WeeklyAggregate) -> (String, String) {
    let default_scopes = vec![
        "metrics".to_string(),
        "dialog".to_string(),
        "tools".to_string(),
    ];
    build_weekly_prompt_payload_with_options(agg, &default_scopes, "full", None)
}

pub fn append_offline_appendix(llm_markdown: &str, agg: &WeeklyAggregate) -> String {
    append_offline_appendix_with_digests(llm_markdown, agg, None)
}

pub fn append_offline_appendix_with_digests(
    llm_markdown: &str,
    agg: &WeeklyAggregate,
    digests: Option<&HashMap<String, SessionTranscriptDigest>>,
) -> String {
    let llm_text = llm_markdown.trim();
    let mut appendix = vec![
        String::new(),
        "---".to_string(),
        String::new(),
        "## 附：按会话整理的详细记录（本地离线生成，可核对上文）".to_string(),
        String::new(),
    ];
    appendix.extend(render_session_details_with_digests(agg, digests));
    appendix.extend(footer_lines(agg));
    format!("{llm_text}\n{}\n", appendix.join("\n").trim_end())
}

pub fn compose_report(
    agg: &WeeklyAggregate,
    use_llm: bool,
    chat: Option<&dyn Fn(&str, &str) -> Result<String, String>>,
    model_name: &str,
) -> (String, String) {
    let offline = generate_offline_markdown(agg);
    let (true, Some(chat_fn)) = (use_llm, chat) else {
        return (offline, "离线规则聚合".to_string());
    };
    let (sys_p, user_p) = build_weekly_prompt_payload(agg);
    match chat_fn(&sys_p, &user_p) {
        Ok(raw_text) => {
            let label = if model_name.is_empty() {
                "LLM".to_string()
            } else {
                model_name.to_string()
            };
            (append_offline_appendix(&raw_text, agg), label)
        }
        Err(err) => (
            format!("> 调用大模型失败（{err}），已回退为本地离线版本。\n\n{offline}"),
            "离线规则聚合".to_string(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_saturday_to_friday_week_resolution() {
        // Friday 2026-10-02 belongs to Saturday 2026-09-26 .. Friday 2026-10-02
        let fri = NaiveDate::from_ymd_opt(2026, 10, 2).unwrap();
        let (s, u, _) = resolve_week_range("this_week", Some(fri), false);
        assert_eq!(s, "2026-09-26");
        assert_eq!(u, "2026-10-02");
        assert_eq!(format_date_span(&s, &u), "周六至周五，7天");

        let (ws, wu, _) = resolve_week_range("this_week", Some(fri), true);
        assert_eq!(ws, "2026-09-28");
        assert_eq!(wu, "2026-10-02");
        assert_eq!(format_date_span(&ws, &wu), "周一至周五，5天");

        let (bs, bu, _) = resolve_week_range("biweekly", Some(fri), false);
        assert_eq!(bs, "2026-09-19");
        assert_eq!(bu, "2026-10-02");
        assert_eq!(format_date_span(&bs, &bu), "周六至周五，14天");
    }

    #[test]
    fn test_trivial_prompt_detection() {
        assert!(is_trivial_prompt("继续！"));
        assert!(is_trivial_prompt("好的。"));
        assert!(is_trivial_prompt("嗯"));
        assert!(!is_trivial_prompt("请重构 tcer-core 的审计引擎"));
    }

    #[test]
    fn test_short_session_id_and_inline_backticks() {
        assert_eq!(format_short_session_id("c-sess-01"), "c-sess-01");
        assert_eq!(format_short_session_id("c-sess-12"), "c-sess-12");
        assert_eq!(
            format_short_session_id("86382a5c-de42-0af3-67f5-dd1cf682dbc4"),
            "86382a5c"
        );
        assert_eq!(
            md_safe("请检查 `Cargo.toml` 的依赖"),
            "请检查 `Cargo.toml` 的依赖"
        );
    }

    #[test]
    fn test_weekly_prompt_payload_respects_scopes_and_detail_tiers() {
        let item = SessionItem {
            session_id: "s-1".to_string(),
            source: "claude".to_string(),
            project: "TCER".to_string(),
            datetime_str: "2026-12-30 10:00".to_string(),
            date_str: "2026-12-30".to_string(),
            net_loc: 120,
            added: 150,
            deleted: 30,
            prompts: vec!["请实现周报 AI 总结的详细进展提取，需要包含每场会话的最终交付结论与测试结果。".to_string()],
            prompt_times: vec![None],
            edited_files: vec!["crates/tcer-core/src/weekly.rs".to_string()],
            active_dates: vec!["2026-12-30".to_string()],
            cwd: Some("C:/GitHub/TCER".to_string()),
            title: "周报 AI 总结增强".to_string(),
            ..Default::default()
        };
        let agg = aggregate_weekly("2026-12-26", "2027-01-01", vec![item], Vec::new());
        let mut digests = HashMap::new();
        digests.insert(
            weekly_digest_key("claude", "s-1"),
            SessionTranscriptDigest {
                assistant_replies: vec![
                    SessionAssistantReply {
                        ts: None,
                        text: "已完成 weekly.rs 转录提取并全部测试通过。".to_string(),
                    },
                ],
                tool_actions: vec![SessionToolAction {
                    ts: None,
                    kind: "bash".to_string(),
                    title: "cargo test".to_string(),
                    detail: "cargo test --workspace".to_string(),
                    status: "ok".to_string(),
                    exit_code: Some(0),
                    error_preview: None,
                }],
            },
        );

        let (sys_full, user_full) = build_weekly_prompt_payload_with_options(
            &agg,
            &["metrics".into(), "dialog".into(), "tools".into()],
            "full",
            Some(&digests),
        );
        assert!(sys_full.contains("AI 在对话中的阶段性进展"));
        assert!(user_full.contains("assistant_progress_replies"));
        assert!(user_full.contains("已完成 weekly.rs 转录提取"));
        assert!(user_full.contains("key_tool_actions"));
        assert!(user_full.contains("cargo test --workspace"));

        let (_, user_metrics_only) = build_weekly_prompt_payload_with_options(
            &agg,
            &["metrics".into()],
            "standard",
            Some(&digests),
        );
        assert!(user_metrics_only.contains("edited_files"));
        assert!(!user_metrics_only.contains("assistant_progress_replies"));
        assert!(!user_metrics_only.contains("key_tool_actions"));

        let combined = append_offline_appendix_with_digests("# 本周工作总结", &agg, Some(&digests));
        assert!(combined.contains("## 附：按会话整理的详细记录"));
        assert!(combined.contains("#### **1."));
        assert!(combined.contains("周报 AI 总结增强"));
        assert!(combined.contains("- **AI 结论**：已完成 weekly.rs 转录提取并全部测试通过。"));
        assert!(!combined.contains("AI 结论**（）"));
    }
}
