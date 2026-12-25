//! Diagnosis engine — manager-facing 6-domain diagnostic cards.
//!
//! 1:1 port of `server/backend/diagnosis.py`.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::db::{CommonFilters, Db, UploadRow, agg_metrics};
use crate::insights::{self, fmt_with_commas};
use crate::personas::{DAY, matrix, resolve_window, slice_rows};

const COST_SPIKE_REL: f64 = 0.30;
const CPE_WORSEN_REL: f64 = 0.20;
const CHR_LOW: f64 = 0.40;
const CHURN_HIGH: f64 = 0.35;
const CHURN_WORSEN_REL: f64 = 0.15;
const TOOL_ERROR_HIGH: f64 = 0.10;
const RBW_LOW: f64 = 0.50;
const ADOPTION_DROP_REL: f64 = 0.25;
const ENTITY_WORSE_REL: f64 = 0.20;
const CONCENTRATION: f64 = 0.60;
const MIN_SESSIONS: i64 = 5;

const DOMAIN_SPECS: &[(&str, &str)] = &[
    ("cost", "成本与 ROI"),
    ("quality", "交付质量"),
    ("people", "人员短板"),
    ("project", "项目短板"),
    ("adoption", "采用与风险"),
    ("config", "配置调优"),
];

fn sev_order(s: &str) -> u8 {
    match s {
        "high" => 0,
        "medium" => 1,
        "low" => 2,
        "ok" => 3,
        _ => 9,
    }
}

fn finding(
    domain: &str,
    severity: &str,
    title: String,
    detail: Vec<String>,
    action: String,
    subject: Option<&str>,
    metric: Option<&str>,
) -> Value {
    json!({
        "domain": domain,
        "severity": severity,
        "title": title,
        "detail": detail,
        "action": action,
        "subject": subject,
        "metric": metric,
    })
}

fn pct(v: Option<f64>) -> String {
    match v {
        None => "—".to_string(),
        Some(x) => format!("{:.1}%", x * 100.0),
    }
}

fn money(v: Option<f64>) -> String {
    match v {
        None => "—".to_string(),
        Some(x) => format!("${}", fmt_with_commas(x, 2)),
    }
}

fn rel(v: Option<f64>) -> String {
    match v {
        None => "—".to_string(),
        Some(x) => format!("{:+.0}%", x * 100.0),
    }
}

fn pp_rel(cur: Option<f64>, prev: Option<f64>) -> Option<f64> {
    match (cur, prev) {
        (Some(c), Some(p)) if p != 0.0 => Some((c - p) / p.abs()),
        _ => None,
    }
}

fn opt_f64(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(|x| x.as_f64())
}

fn cost_rules(team: &Value, prev: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    let cur_cost = opt_f64(team, "cost_usd");
    let prev_cost = opt_f64(prev, "cost_usd");
    if let Some(c_rel) = pp_rel(cur_cost, prev_cost) {
        if c_rel >= COST_SPIKE_REL {
            let loc_rel = pp_rel(opt_f64(team, "net_loc"), opt_f64(prev, "net_loc"));
            if loc_rel.map_or(true, |lr| lr < c_rel * 0.5) {
                let cpe_line = opt_f64(team, "cpe")
                    .filter(|&c| c != 0.0)
                    .map(|c| format!("单位成本 {c:.2} $/千行"))
                    .unwrap_or_default();
                out.push(finding(
                    "cost",
                    "high",
                    format!("成本环比 {}，产出未同步跟上", rel(Some(c_rel))),
                    vec![
                        format!(
                            "本期成本 {} vs 上期 {}（{}）；同期净增行仅 {}",
                            money(cur_cost),
                            money(prev_cost),
                            rel(Some(c_rel)),
                            rel(loc_rel)
                        ),
                        cpe_line,
                    ],
                    "定位涨幅最大的项目/成员（见项目排名），确认是任务变重还是效率下降；若是效率问题，检查是否切了更贵的模型或放大了上下文。".to_string(),
                    None,
                    Some("cost_usd"),
                ));
            }
        }
    }

    let cur_cpe = opt_f64(team, "cpe");
    let prev_cpe = opt_f64(prev, "cpe");
    if let Some(cpe_rel) = pp_rel(cur_cpe, prev_cpe) {
        if cpe_rel >= CPE_WORSEN_REL {
            out.push(finding(
                "cost",
                "medium",
                format!("单位成本恶化 {}", rel(Some(cpe_rel))),
                vec![format!(
                    "每千行成本 {:.2} vs 上期 {:.2} $/千行",
                    cur_cpe.unwrap_or(0.0),
                    prev_cpe.unwrap_or(0.0)
                )],
                "同样的代码量花了更多钱：核对模型选型与缓存命中，高价模型应只用在难任务上。".to_string(),
                None,
                Some("cpe"),
            ));
        }
    }

    if let Some(chr_) = opt_f64(team, "chr") {
        if chr_ < CHR_LOW {
            out.push(finding(
                "cost",
                "medium",
                format!("缓存命中率偏低（{}）", pct(Some(chr_))),
                vec![format!(
                    "缓存命中率 {}，低于 {}——大量 Token 走全价输入而非低价缓存",
                    pct(Some(chr_)),
                    pct(Some(CHR_LOW))
                )],
                "缓存读的计费远低于全新输入。命中率低通常是频繁新开会话或上下文抖动，引导团队在同一任务内延续会话、复用系统提示。".to_string(),
                None,
                Some("chr"),
            ));
        }
    }
    out
}

fn quality_rules(team: &Value, prev: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    let churn = opt_f64(team, "churn_ratio");
    if let Some(ch) = churn {
        if ch >= CHURN_HIGH {
            out.push(finding(
                "quality",
                "high",
                format!("团队返工率偏高（{}）", pct(Some(ch))),
                vec![format!(
                    "自返工率 {}，高于阈值 {}——写出的代码有相当比例又被自己删改",
                    pct(Some(ch)),
                    pct(Some(CHURN_HIGH))
                )],
                "返工高通常是「方案没想清就动手」。推行小批量：每轮先确认方案再写、写完即验证。".to_string(),
                None,
                Some("churn_ratio"),
            ));
        } else if let Some(cw_rel) = pp_rel(churn, opt_f64(prev, "churn_ratio")) {
            if cw_rel >= CHURN_WORSEN_REL {
                out.push(finding(
                    "quality",
                    "medium",
                    format!("返工率环比上升 {}", rel(Some(cw_rel))),
                    vec![format!(
                        "本期 {} vs 上期 {}",
                        pct(churn),
                        pct(opt_f64(prev, "churn_ratio"))
                    )],
                    "质量在退坡。对照采用趋势看是否因为放量太快、或引入了不熟悉的技术栈。".to_string(),
                    None,
                    Some("churn_ratio"),
                ));
            }
        }
    }

    if let Some(err) = opt_f64(team, "tool_error_rate") {
        if err >= TOOL_ERROR_HIGH {
            out.push(finding(
                "quality",
                "medium",
                format!("工具错误率偏高（{}）", pct(Some(err))),
                vec![format!(
                    "工具调用失败率 {}，高于 {}",
                    pct(Some(err)),
                    pct(Some(TOOL_ERROR_HIGH))
                )],
                "高失败率拖慢每一步并浪费 Token。排查是权限/环境配置问题，还是模型频繁调错工具。".to_string(),
                None,
                Some("tool_error_rate"),
            ));
        }
    }

    if let Some(rbw) = opt_f64(team, "read_before_write") {
        if rbw < RBW_LOW {
            out.push(finding(
                "quality",
                "medium",
                format!("先读后写率偏低（{}）", pct(Some(rbw))),
                vec![format!(
                    "改动前先读文件的比例仅 {}，低于 {}——盲改风险高",
                    pct(Some(rbw)),
                    pct(Some(RBW_LOW))
                )],
                "盲写容易覆盖既有逻辑。要求编辑前先读目标文件，或在 harness 里强制先读。".to_string(),
                None,
                Some("read_before_write"),
            ));
        }
    }
    out
}

fn entity_rules<F>(
    rows: &[UploadRow],
    team: &Value,
    key_fn: F,
    label_field: &str,
    domain: &str,
    noun: &str,
) -> Vec<Value>
where
    F: Fn(&UploadRow) -> &str,
{
    let mat: Vec<Value> = matrix(rows, key_fn, label_field)
        .into_iter()
        .filter(|m| m.get("sessions").and_then(|v| v.as_i64()).unwrap_or(0) >= MIN_SESSIONS)
        .collect();
    if mat.is_empty() {
        return Vec::new();
    }

    let t_tcer = opt_f64(team, "tcer");
    let t_churn = opt_f64(team, "churn_ratio");
    let t_err = opt_f64(team, "tool_error_rate");
    let mut out = Vec::new();

    for m in &mat {
        let name = m.get(label_field).and_then(|v| v.as_str()).unwrap_or("");
        let sessions = m.get("sessions").and_then(|v| v.as_i64()).unwrap_or(0);

        let mut reasons = Vec::new();
        if let (Some(tt), Some(mt)) = (t_tcer, opt_f64(m, "tcer")) {
            if tt > 0.0 && mt < tt * (1.0 - ENTITY_WORSE_REL) {
                reasons.push(format!("TCER {mt:.1} vs 团队 {tt:.1}"));
            }
        }
        if let (Some(tc), Some(mc)) = (t_churn, opt_f64(m, "churn_ratio")) {
            if tc > 0.0 && mc > tc * (1.0 + ENTITY_WORSE_REL) {
                reasons.push(format!("返工率 {} vs 团队 {}", pct(Some(mc)), pct(Some(tc))));
            }
        }
        if let (Some(te), Some(me)) = (t_err, opt_f64(m, "tool_error_rate")) {
            if te > 0.0 && me > te * (1.0 + ENTITY_WORSE_REL) {
                reasons.push(format!(
                    "工具错误率 {} vs 团队 {}",
                    pct(Some(me)),
                    pct(Some(te))
                ));
            }
        }
        if reasons.is_empty() {
            continue;
        }
        let sev = if reasons.len() >= 2 {
            "high"
        } else {
            "medium"
        };
        let action = if domain == "people" {
            format!(
                "和 {name} 一起看一个高返工会话，定位是方案拆解习惯还是工具用法问题；把团队内低返工、高产出成员的做法沉淀成上手清单。"
            )
        } else {
            format!(
                "复盘「{name}」的技术栈与任务类型：是项目本身难，还是缺少约定（测试、代码规范、上下文文档）导致反复返工。"
            )
        };
        out.push(finding(
            domain,
            sev,
            format!("{noun}「{name}」是当前短板"),
            vec![format!("{}（{sessions} 会话）", reasons.join("，"))],
            action,
            Some(name),
            Some("tcer"),
        ));
    }

    if out.is_empty() {
        let measured: Vec<&Value> = mat.iter().filter(|m| opt_f64(m, "tcer").is_some()).collect();
        if measured.len() >= 2 {
            let worst = measured
                .iter()
                .min_by(|a, b| {
                    opt_f64(a, "tcer")
                        .unwrap()
                        .partial_cmp(&opt_f64(b, "tcer").unwrap())
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .copied()
                .unwrap();
            let best = measured
                .iter()
                .max_by(|a, b| {
                    opt_f64(a, "tcer")
                        .unwrap()
                        .partial_cmp(&opt_f64(b, "tcer").unwrap())
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .copied()
                .unwrap();
            let w_tcer = opt_f64(worst, "tcer").unwrap_or(0.0);
            let b_tcer = opt_f64(best, "tcer").unwrap_or(0.0);
            let rel_gap = if b_tcer > 0.0 {
                ((b_tcer - w_tcer) / b_tcer).max(0.0)
            } else {
                0.0
            };
            let name = worst
                .get(label_field)
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let best_name = best.get(label_field).and_then(|v| v.as_str()).unwrap_or("");
            let sessions = worst.get("sessions").and_then(|v| v.as_i64()).unwrap_or(0);

            let action = if rel_gap < 0.15 {
                format!("整体都在健康区间，无需干预；若想拉齐，可让 {best_name} 与 {name} 结对交流一次。")
            } else {
                format!(
                    "单位 Token 产出较队内前列低 {:.0}%，值得关注 {name} 的上下文复用、返工率与工具用法。",
                    rel_gap * 100.0
                )
            };
            out.push(finding(
                domain,
                "low",
                format!("{noun}「{name}」相对靠后（非告警）"),
                vec![
                    format!("TCER {w_tcer:.1}，队内靠后；前列 {best_name} {b_tcer:.1}"),
                    format!(
                        "返工率 {}，错误率 {}（{sessions} 会话）",
                        pct(opt_f64(worst, "churn_ratio")),
                        pct(opt_f64(worst, "tool_error_rate"))
                    ),
                ],
                action,
                Some(name),
                Some("tcer"),
            ));
        }
    }

    out.truncate(4);
    out
}

fn adoption_rules(cur_rows: &[UploadRow], team: &Value, prev: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    let cur_sess = opt_f64(team, "sessions");
    let prev_sess = opt_f64(prev, "sessions");
    if let Some(s_rel) = pp_rel(cur_sess, prev_sess) {
        if s_rel <= -ADOPTION_DROP_REL {
            out.push(finding(
                "adoption",
                "medium",
                format!("会话量环比下滑 {}", rel(Some(s_rel))),
                vec![format!(
                    "本期 {} 个会话 vs 上期 {}",
                    team.get("sessions").and_then(|v| v.as_i64()).unwrap_or(0),
                    prev.get("sessions").and_then(|v| v.as_i64()).unwrap_or(0)
                )],
                "采用在退坡。确认是项目节奏正常波动，还是工具体验/信任出了问题，找几个人聊聊。".to_string(),
                None,
                Some("sessions"),
            ));
        }
    }

    let mut by_person: BTreeMap<&str, usize> = BTreeMap::new();
    for r in cur_rows {
        *by_person.entry(r.c_person.as_str()).or_insert(0) += 1;
    }
    let total: usize = by_person.values().sum();
    if total > 0 && by_person.len() > 1 {
        if let Some((&top_name, &top_cnt)) = by_person.iter().max_by_key(|(_, n)| *n) {
            let share = (top_cnt as f64) / (total as f64);
            if share >= CONCENTRATION {
                out.push(finding(
                    "adoption",
                    "low",
                    format!("使用高度集中在 {top_name}（{} 会话）", pct(Some(share))),
                    vec![format!("{top_name} 贡献了 {top_cnt}/{total} 个会话")],
                    "单点依赖：经验没有扩散到团队。让 TA 带一次分享，或结对把用法传出去。".to_string(),
                    Some(top_name),
                    Some("sessions"),
                ));
            }
        }
    }
    out
}

fn config_rules(rows: &[UploadRow]) -> Vec<Value> {
    let mut out = Vec::new();
    let rep = insights::generate(rows);
    let Some(arr) = rep.get("findings").and_then(|v| v.as_array()) else {
        return out;
    };
    for f in arr.iter().take(4) {
        let mut detail: Vec<String> = f
            .get("evidence")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(ToString::to_string))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(gl) = f
            .get("grade_label")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            detail.push(format!("证据等级：{gl}"));
        }
        out.push(finding(
            "config",
            f.get("severity").and_then(|v| v.as_str()).unwrap_or("low"),
            f.get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            detail,
            f.get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            f.get("subject").and_then(|v| v.as_str()),
            None,
        ));
    }
    out
}

fn healthy_card(domain: &str, team: &Value) -> Value {
    let msg = match domain {
        "cost" => match opt_f64(team, "cpe").filter(|&c| c != 0.0) {
            Some(cpe) => format!(
                "成本处于正常区间——单位成本 {cpe:.2} $/千行、缓存命中率 {}，无环比异常。",
                pct(opt_f64(team, "chr"))
            ),
            None => "成本无异常。".to_string(),
        },
        "quality" => format!(
            "交付质量健康——返工率 {}、工具错误率 {}、先读后写率 {} 均在阈值内。",
            pct(opt_f64(team, "churn_ratio")),
            pct(opt_f64(team, "tool_error_rate")),
            pct(opt_f64(team, "read_before_write"))
        ),
        "people" => "无人员达到点名阈值，且样本量足够的成员表现接近。".to_string(),
        "project" => "各项目健康度接近，无明显掉队项目。".to_string(),
        "adoption" => format!(
            "采用平稳——本期 {} 个会话，无骤降或单点依赖。",
            team.get("sessions").and_then(|v| v.as_i64()).unwrap_or(0)
        ),
        "config" => "暂无达到统计门槛的配置优化结论（样本或差异不足）。".to_string(),
        _ => "无异常。".to_string(),
    };
    finding(
        domain,
        "ok",
        "健康".to_string(),
        vec![msg],
        String::new(),
        None,
        None,
    )
}

pub fn diagnose(db: &Db, filters: &CommonFilters) -> rusqlite::Result<Value> {
    let mut unscoped_time = filters.clone();
    unscoped_time.start_ts = None;
    unscoped_time.end_ts = None;
    let rows_all = db.fetch_analysis_rows(&unscoped_time)?;

    let (start_ts, end_ts) = resolve_window(&rows_all, filters.start_ts, filters.end_ts);
    let span = (end_ts - start_ts).max(DAY);
    let cur_rows = slice_rows(&rows_all, start_ts, end_ts);
    let prev_rows = slice_rows(&rows_all, start_ts - span, start_ts - 1);

    let team = agg_metrics(&cur_rows);
    let prev = agg_metrics(&prev_rows);

    let mut domain_map: Vec<(&str, &str, Vec<Value>)> = vec![
        ("cost", "成本与 ROI", cost_rules(&team, &prev)),
        ("quality", "交付质量", quality_rules(&team, &prev)),
        (
            "people",
            "人员短板",
            entity_rules(&cur_rows, &team, |r| &r.c_person, "person", "people", "成员"),
        ),
        (
            "project",
            "项目短板",
            entity_rules(
                &cur_rows,
                &team,
                |r| &r.c_project,
                "project",
                "project",
                "项目",
            ),
        ),
        (
            "adoption",
            "采用与风险",
            adoption_rules(&cur_rows, &team, &prev),
        ),
        ("config", "配置调优", config_rules(&cur_rows)),
    ];

    let mut high = 0usize;
    let mut medium = 0usize;
    let mut low = 0usize;
    let mut ok = 0usize;

    let mut domains = Vec::with_capacity(DOMAIN_SPECS.len());
    for (key, label, fs) in &mut domain_map {
        if fs.is_empty() {
            fs.push(healthy_card(key, &team));
        }
        fs.sort_by_key(|f| sev_order(f.get("severity").and_then(|v| v.as_str()).unwrap_or("ok")));
        for f in fs.iter() {
            match f.get("severity").and_then(|v| v.as_str()).unwrap_or("ok") {
                "high" => high += 1,
                "medium" => medium += 1,
                "low" => low += 1,
                _ => ok += 1,
            }
        }
        domains.push(json!({
            "key": *key,
            "label": *label,
            "findings": fs,
        }));
    }

    Ok(json!({
        "window": {
            "start": start_ts,
            "end": end_ts,
            "span_days": span / DAY,
        },
        "sessions_analyzed": team["sessions"],
        "counts": {
            "high": high,
            "medium": medium,
            "low": low,
            "ok": ok,
        },
        "domains": domains,
        "healthy": (high + medium + low) == 0,
        "caveat": format!(
            "诊断基于本地上传的观测数据（非随机实验），是相关性线索而非因果定论；阈值可在后端 diagnosis.TH 调整。个体短板仅在样本 ≥ {MIN_SESSIONS} 个会话时点名。"
        ),
    }))
}
