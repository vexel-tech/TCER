//! Decision Lab recommendation engine (`server/backend/insights.py`).

use std::collections::{BTreeMap, HashMap};

use serde_json::{Value, json};

use crate::analysis::{
    self as an, BOOTSTRAP_ITERS, MIN_COHORT_SESSIONS, PRIMARY_METRIC, find_dimension, find_metric,
    grade, grade_label, median, size_bands,
};
use crate::db::UploadRow;

pub const SCAN_DIMENSIONS: &[&str] = &[
    "model",
    "source",
    "reasoning_effort",
    "permission_profile",
    "skill",
    "mcp",
    "subagent",
];

pub const MIN_RELEVANT_REL: f64 = 0.10;
pub const COST_PREMIUM_REL: f64 = 0.20;

fn severity_order(sev: &str) -> u8 {
    match sev {
        "high" => 0,
        "medium" => 1,
        "low" => 2,
        _ => 3,
    }
}

pub fn fmt_pct_signed(v: Option<f64>) -> String {
    match v {
        None => "—".to_string(),
        Some(x) => format!("{:+.0}%", x * 100.0),
    }
}

pub fn fmt_with_commas(v: f64, decimals: usize) -> String {
    let neg = v < 0.0;
    let abs_v = v.abs();
    let formatted = format!("{abs_v:.decimals$}");
    let (int_part, frac_part) = match formatted.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (formatted.as_str(), None),
    };
    let mut rev_chars = Vec::with_capacity(int_part.len() + int_part.len() / 3);
    for (idx, ch) in int_part.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            rev_chars.push(',');
        }
        rev_chars.push(ch);
    }
    let grouped: String = rev_chars.into_iter().rev().collect();
    let sign = if neg && grouped != "0" || (neg && frac_part.is_some_and(|f| f.chars().any(|c| c != '0'))) {
        "-"
    } else {
        ""
    };
    match frac_part {
        Some(f) => format!("{sign}{grouped}.{f}"),
        None => format!("{sign}{grouped}"),
    }
}

pub fn fmt_abs(v: Option<f64>, fmt: &str) -> String {
    let Some(x) = v else {
        return "—".to_string();
    };
    match fmt {
        "pct" => format!("{:.1}%", x * 100.0),
        "money" => format!("${}", fmt_with_commas(x, 2)),
        "int" => fmt_with_commas(x, 0),
        "float1" => fmt_with_commas(x, 1),
        _ => fmt_with_commas(x, 2),
    }
}

fn format_evidence(c: &Value, metric_label: &str, fmt: &str) -> String {
    let ci_low = c.get("ci_low").and_then(|v| v.as_f64());
    let ci_high = c.get("ci_high").and_then(|v| v.as_f64());
    let ci = match (ci_low, ci_high) {
        (Some(lo), Some(hi)) => {
            format!("，95%区间 [{}, {}]", fmt_abs(Some(lo), fmt), fmt_abs(Some(hi), fmt))
        }
        _ => String::new(),
    };
    let diff = c.get("diff").and_then(|v| v.as_f64());
    let rel_diff = c.get("rel_diff").and_then(|v| v.as_f64());
    let stratified = c
        .get("stratified")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let strata_used = c.get("strata_used").and_then(|v| v.as_u64()).unwrap_or(0);

    let head = if stratified {
        format!(
            "{metric_label} 分层后效应 {}（相对基准 {}{ci}）；已按任务类型×会话规模分 {strata_used} 层",
            fmt_abs(diff, fmt),
            fmt_pct_signed(rel_diff)
        )
    } else {
        format!(
            "{metric_label} 整体差异 {}（相对 {}{ci}）；样本不足以分层",
            fmt_abs(diff, fmt),
            fmt_pct_signed(rel_diff)
        )
    };

    let med_a = c.pointer("/stats/median").and_then(|v| v.as_f64());
    let med_b = c.pointer("/contrast_stats/median").and_then(|v| v.as_f64());
    let naive_rel = c.get("naive_rel_diff").and_then(|v| v.as_f64());
    let n_a = c.pointer("/stats/n").and_then(|v| v.as_u64()).unwrap_or(0);
    let n_b = c
        .pointer("/contrast_stats/n")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);

    let raw = format!(
        "未分层中位数 {} vs 其余 {}（{}）",
        fmt_abs(med_a, fmt),
        fmt_abs(med_b, fmt),
        fmt_pct_signed(naive_rel)
    );
    format!("{head}；{raw}；n={n_a} vs {n_b}")
}

fn guardrail_warnings(c: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let Some(guards) = c.get("guardrails").and_then(|v| v.as_object()) else {
        return out;
    };
    for g in guards.values() {
        let gr = g.get("grade").and_then(|v| v.as_str()).unwrap_or("");
        let diff_or = g
            .get("diff_oriented")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        if matches!(gr, "strong" | "moderate") && diff_or < 0.0 {
            let lbl = g.get("label").and_then(|v| v.as_str()).unwrap_or("");
            let fmt = g.get("fmt").and_then(|v| v.as_str()).unwrap_or("float2");
            let med = g.get("median").and_then(|v| v.as_f64());
            let c_med = g.get("contrast_median").and_then(|v| v.as_f64());
            out.push(format!(
                "{lbl} {}（其余 {}）明显更差",
                fmt_abs(med, fmt),
                fmt_abs(c_med, fmt)
            ));
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn make_finding(
    severity: &str,
    kind: &str,
    dimension: &str,
    dim_label: &str,
    subject: &str,
    title: String,
    action: String,
    evidence: Vec<String>,
    g: &str,
    caveats: Vec<String>,
) -> Value {
    json!({
        "severity": severity,
        "kind": kind,
        "dimension": dimension,
        "dimension_label": dim_label,
        "subject": subject,
        "title": title,
        "action": action,
        "evidence": evidence,
        "grade": g,
        "grade_label": grade_label(g),
        "caveats": caveats,
    })
}

fn rule_best_choice(rows: &[UploadRow], dimension: &str) -> Vec<Value> {
    let Some(dim) = find_dimension(dimension) else {
        return Vec::new();
    };
    if dim.multi {
        return Vec::new();
    }
    let Ok(rep) = an::compare(rows, dimension, PRIMARY_METRIC) else {
        return Vec::new();
    };
    let Some(cohorts) = rep.get("cohorts").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    if cohorts.len() < 2 {
        return Vec::new();
    }
    let metric_label = rep
        .get("metric_label")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let fmt = rep.get("fmt").and_then(|v| v.as_str()).unwrap_or("float2");

    let mut out = Vec::new();
    for c in cohorts {
        let g = c.get("grade").and_then(|v| v.as_str()).unwrap_or("");
        if !matches!(g, "strong" | "moderate") {
            continue;
        }
        let rel = c.get("rel_diff").and_then(|v| v.as_f64()).unwrap_or(0.0);
        if rel.abs() < MIN_RELEVANT_REL {
            continue;
        }
        let better = c
            .get("diff_oriented")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0)
            > 0.0;
        let label = c.get("label").and_then(|v| v.as_str()).unwrap_or("");
        let warns = guardrail_warnings(c);
        let (title, action, sev, caveats) = if better {
            (
                format!("{}「{label}」产出效率更高", dim.label),
                format!(
                    "在当前筛选范围内，优先把 {} 设为「{label}」；若要推广到全团队，建议先在一个项目上按同样口径复核一轮。",
                    dim.label
                ),
                if warns.is_empty() { "high" } else { "medium" },
                warns
                    .into_iter()
                    .map(|w| format!("注意：{w}——效率提升可能是以质量为代价换来的。"))
                    .collect(),
            )
        } else {
            (
                format!("{}「{label}」产出效率明显偏低", dim.label),
                format!("复核为什么会用到「{label}」，考虑收敛到表现更好的取值。"),
                "medium",
                Vec::new(),
            )
        };
        out.push(make_finding(
            sev,
            "choice",
            dimension,
            dim.label,
            label,
            title,
            action,
            vec![format_evidence(c, metric_label, fmt)],
            g,
            caveats,
        ));
    }
    out
}

fn rule_cost_not_worth_it(rows: &[UploadRow], dimension: &str) -> Vec<Value> {
    let Some(dim) = find_dimension(dimension) else {
        return Vec::new();
    };
    let (Ok(out_rep), Ok(cost_rep)) = (
        an::compare(rows, dimension, PRIMARY_METRIC),
        an::compare(rows, dimension, "cpe"),
    ) else {
        return Vec::new();
    };

    let mut out_by: HashMap<String, &Value> = HashMap::new();
    if let Some(arr) = out_rep.get("cohorts").and_then(|v| v.as_array()) {
        for c in arr {
            if let Some(lbl) = c.get("label").and_then(|v| v.as_str()) {
                out_by.insert(lbl.to_string(), c);
            }
        }
    }

    let cost_label = cost_rep
        .get("metric_label")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let cost_fmt = cost_rep
        .get("fmt")
        .and_then(|v| v.as_str())
        .unwrap_or("money");
    let out_label = out_rep
        .get("metric_label")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let out_fmt = out_rep
        .get("fmt")
        .and_then(|v| v.as_str())
        .unwrap_or("float2");

    let mut findings = Vec::new();
    let Some(cost_cohorts) = cost_rep.get("cohorts").and_then(|v| v.as_array()) else {
        return findings;
    };

    for c in cost_cohorts {
        let g = c.get("grade").and_then(|v| v.as_str()).unwrap_or("");
        if !matches!(g, "strong" | "moderate") {
            continue;
        }
        let diff_or = c
            .get("diff_oriented")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let rel = c.get("rel_diff").and_then(|v| v.as_f64()).unwrap_or(0.0);
        if diff_or >= 0.0 || rel < COST_PREMIUM_REL {
            continue;
        }
        let label = c.get("label").and_then(|v| v.as_str()).unwrap_or("");
        let Some(&peer) = out_by.get(label) else {
            continue;
        };
        let peer_g = peer.get("grade").and_then(|v| v.as_str()).unwrap_or("");
        let peer_or = peer
            .get("diff_oriented")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        if matches!(peer_g, "strong" | "moderate") && peer_or > 0.0 {
            continue;
        }
        findings.push(make_finding(
            "high",
            "cost",
            dimension,
            dim.label,
            label,
            format!("{}「{label}」更贵，但没换来可测的产出提升", dim.label),
            format!(
                "把 {}=「{label}」降档或限定到确实需要它的任务上；先在低风险任务上试一周，对比同口径的 TCER 与返工率。",
                dim.label
            ),
            vec![
                format_evidence(c, cost_label, cost_fmt),
                format!(
                    "同期产出侧：{}（{}）",
                    grade_label(peer_g),
                    format_evidence(peer, out_label, out_fmt)
                ),
            ],
            g,
            Vec::new(),
        ));
    }
    findings
}

fn rule_addon_value(rows: &[UploadRow], dimension: &str) -> Vec<Value> {
    let Some(dim) = find_dimension(dimension) else {
        return Vec::new();
    };
    if !dim.multi {
        return Vec::new();
    }
    let (Ok(rep), Ok(tok_rep)) = (
        an::compare(rows, dimension, PRIMARY_METRIC),
        an::compare(rows, dimension, "total_tokens"),
    ) else {
        return Vec::new();
    };

    let mut tok_by: HashMap<String, &Value> = HashMap::new();
    if let Some(arr) = tok_rep.get("cohorts").and_then(|v| v.as_array()) {
        for c in arr {
            if let Some(lbl) = c.get("label").and_then(|v| v.as_str()) {
                tok_by.insert(lbl.to_string(), c);
            }
        }
    }

    let noun = match dimension {
        "skill" => "Skill",
        "mcp" => "MCP 插件",
        "subagent" => "子代理",
        _ => dim.label,
    };
    let metric_label = rep
        .get("metric_label")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let fmt = rep.get("fmt").and_then(|v| v.as_str()).unwrap_or("float2");
    let tok_label = tok_rep
        .get("metric_label")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let tok_fmt = tok_rep.get("fmt").and_then(|v| v.as_str()).unwrap_or("int");

    let mut out = Vec::new();
    let Some(cohorts) = rep.get("cohorts").and_then(|v| v.as_array()) else {
        return out;
    };

    for c in cohorts {
        let g = c.get("grade").and_then(|v| v.as_str()).unwrap_or("");
        if !matches!(g, "strong" | "moderate") {
            continue;
        }
        let rel = c.get("rel_diff").and_then(|v| v.as_f64()).unwrap_or(0.0);
        if rel.abs() < MIN_RELEVANT_REL {
            continue;
        }
        let label = c.get("label").and_then(|v| v.as_str()).unwrap_or("");
        let diff_or = c
            .get("diff_oriented")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        if diff_or > 0.0 {
            out.push(make_finding(
                "high",
                "addon_keep",
                dimension,
                dim.label,
                label,
                format!("{noun}「{label}」参与的会话产出效率更高"),
                format!("把「{label}」纳入默认配置并写进团队上手文档。"),
                vec![format_evidence(c, metric_label, fmt)],
                g,
                vec!["用了它的会话本身可能就是更适合它的任务，差异含自选择成分。".to_string()],
            ));
        } else {
            let mut ev = vec![format_evidence(c, metric_label, fmt)];
            if let Some(&tc) = tok_by.get(label) {
                let tg = tc.get("grade").and_then(|v| v.as_str()).unwrap_or("");
                let tor = tc
                    .get("diff_oriented")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0);
                if matches!(tg, "strong" | "moderate") && tor < 0.0 {
                    ev.push(format!(
                        "并且这些会话的 token 消耗显著更高：{}",
                        format_evidence(tc, tok_label, tok_fmt)
                    ));
                }
            }
            out.push(make_finding(
                "medium",
                "addon_drop",
                dimension,
                dim.label,
                label,
                format!("{noun}「{label}」未见收益"),
                format!(
                    "复核「{label}」的触发条件：是被无差别加载、还是描述过宽导致误触发。确认无收益后从默认配置里摘掉，再看一周对比。"
                ),
                ev,
                g,
                Vec::new(),
            ));
        }
    }
    out
}

fn rule_batch_size(rows: &[UploadRow]) -> Vec<Value> {
    let Some(m) = find_metric("churn_ratio") else {
        return Vec::new();
    };
    let bands = size_bands(rows);
    let mut large = Vec::new();
    let mut small = Vec::new();
    for (idx, r) in rows.iter().enumerate() {
        match bands[idx] {
            "L" => large.push(r),
            "S" => small.push(r),
            _ => {}
        }
    }
    if large.len() < MIN_COHORT_SESSIONS || small.len() < MIN_COHORT_SESSIONS {
        return Vec::new();
    }

    let by_task = |rs: &[&UploadRow]| -> BTreeMap<String, Vec<f64>> {
        let mut out: BTreeMap<String, Vec<f64>> = BTreeMap::new();
        for r in rs {
            if let Some(v) = (m.get)(r) {
                let k = r
                    .task_type
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("未标注")
                    .to_string();
                out.entry(k).or_default().push(v);
            }
        }
        out
    };

    let cmp = an::compare_groups(&by_task(&large), &by_task(&small), BOOTSTRAP_ITERS);
    let lv: Vec<f64> = large.iter().filter_map(|r| (m.get)(r)).collect();
    let sv: Vec<f64> = small.iter().filter_map(|r| (m.get)(r)).collect();
    let g = grade(lv.len(), sv.len(), &cmp);
    if !matches!(g, "strong" | "moderate") || cmp.diff.unwrap_or(0.0) <= 0.0 {
        return Vec::new();
    }

    vec![make_finding(
        "medium",
        "workflow",
        "session_size",
        "会话规模",
        "大会话（Token 量前 1/3）",
        "大会话的自返工率显著更高".to_string(),
        "把大任务拆成多轮小会话：每轮先确认方案再动手，写完即验证。对应 DORA 2025「小批量工作」能力。".to_string(),
        vec![format!(
            "自返工率中位数 {} vs 小会话 {}（差 {}，95%区间 [{}, {}]；n={} vs {}）",
            fmt_abs(median(&lv), "pct"),
            fmt_abs(median(&sv), "pct"),
            fmt_abs(cmp.diff, "pct"),
            fmt_abs(cmp.ci_low, "pct"),
            fmt_abs(cmp.ci_high, "pct"),
            lv.len(),
            sv.len()
        )],
        g,
        Vec::new(),
    )]
}

fn coverage_notes(rows: &[UploadRow]) -> Vec<Value> {
    let mut notes = Vec::new();
    for &key in SCAN_DIMENSIONS {
        let Some(dim) = find_dimension(key) else {
            continue;
        };
        let mut members: BTreeMap<String, usize> = BTreeMap::new();
        for r in rows {
            for lbl in (dim.get)(r) {
                *members.entry(lbl).or_insert(0) += 1;
            }
        }
        if members.is_empty() {
            notes.push(json!({
                "dimension": key,
                "dimension_label": dim.label,
                "reason": "上传数据里没有这个维度的取值",
                "detail": dim.hint,
            }));
            continue;
        }
        let ok_count = members
            .values()
            .filter(|&&n| n >= MIN_COHORT_SESSIONS)
            .count();
        if dim.multi {
            if ok_count == 0 {
                notes.push(json!({
                    "dimension": key,
                    "dimension_label": dim.label,
                    "reason": format!("所有取值都不足 {MIN_COHORT_SESSIONS} 次会话"),
                    "detail": "继续上传即可解锁对比",
                }));
            }
        } else if members.len() < 2 {
            let only = members.keys().next().cloned().unwrap_or_default();
            notes.push(json!({
                "dimension": key,
                "dimension_label": dim.label,
                "reason": format!("只有 1 个取值（{only}），无从对比"),
                "detail": "",
            }));
        } else if ok_count < 2 {
            notes.push(json!({
                "dimension": key,
                "dimension_label": dim.label,
                "reason": format!("{} 个取值中只有 {ok_count} 个达到 {MIN_COHORT_SESSIONS} 次会话的最小样本量", members.len()),
                "detail": "继续上传即可解锁对比",
            }));
        }
    }
    notes
}

pub fn generate(raw_rows: &[UploadRow]) -> Value {
    let filtered = an::session_only_rows(raw_rows);
    let rows: &[UploadRow] = &filtered;
    let mut findings = Vec::new();
    if rows.len() >= MIN_COHORT_SESSIONS * 2 {
        for &key in SCAN_DIMENSIONS {
            let Some(dim) = find_dimension(key) else {
                continue;
            };
            if dim.multi {
                findings.extend(rule_addon_value(rows, key));
            } else {
                findings.extend(rule_best_choice(rows, key));
                findings.extend(rule_cost_not_worth_it(rows, key));
            }
        }
        findings.extend(rule_batch_size(rows));
    }

    let mut seen: HashMap<(String, String, String), Value> = HashMap::new();
    let mut order_keys: Vec<(String, String, String)> = Vec::new();
    for f in findings {
        let dim = f
            .get("dimension")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let subj = f
            .get("subject")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let kind = f
            .get("kind")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let k = (dim, subj, kind);
        let new_sev = severity_order(f.get("severity").and_then(|v| v.as_str()).unwrap_or("info"));
        match seen.get(&k) {
            None => {
                order_keys.push(k.clone());
                seen.insert(k, f);
            }
            Some(cur) => {
                let cur_sev = severity_order(
                    cur.get("severity")
                        .and_then(|v| v.as_str())
                        .unwrap_or("info"),
                );
                if new_sev < cur_sev {
                    seen.insert(k, f);
                }
            }
        }
    }

    let mut ranked: Vec<Value> = order_keys
        .into_iter()
        .filter_map(|k| seen.remove(&k))
        .collect();
    ranked.sort_by(|a, b| {
        let sa = severity_order(a.get("severity").and_then(|v| v.as_str()).unwrap_or("info"));
        let sb = severity_order(b.get("severity").and_then(|v| v.as_str()).unwrap_or("info"));
        let ga = if a.get("grade").and_then(|v| v.as_str()) == Some("strong") {
            0u8
        } else {
            1u8
        };
        let gb = if b.get("grade").and_then(|v| v.as_str()) == Some("strong") {
            0u8
        } else {
            1u8
        };
        let da = a.get("dimension").and_then(|v| v.as_str()).unwrap_or("");
        let db_ = b.get("dimension").and_then(|v| v.as_str()).unwrap_or("");
        sa.cmp(&sb).then_with(|| ga.cmp(&gb)).then_with(|| da.cmp(db_))
    });

    json!({
        "findings": ranked,
        "coverage": coverage_notes(rows),
        "sessions_analyzed": rows.len(),
        "min_sessions": MIN_COHORT_SESSIONS,
        "caveat": "全部结论基于本地上传的观测数据，非随机对照实验，因此是相关性而非因果。分层仅控制了任务类型与会话规模；「难任务更常派给某个模型/工具」这类选择偏差无法排除。请把它当作值得验证的线索，而不是定论。",
    })
}
