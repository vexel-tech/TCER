//! Self-contained single-file dark HTML efficiency report (`gui/html_report.py` port).
//!
//! Consumes `metric_defs` SSOT (`GROUPS`, `MODEL_GROUPS`, `display`, `model_display`) directly
//! so every rendered metric value matches the desktop UI byte-for-byte. Zero external assets.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::format as fmt;
use crate::metric_defs::{self, Group, Metric};
use crate::metrics;
use crate::models::SessionReport;

// Theme constants aligned with Workbench dark palette
const BG: &str = "#1e1e1e";
const PANEL: &str = "#272727";
const PANEL_2: &str = "#303030";
const FG: &str = "#e6edf3";
const MUTED: &str = "#9ca3af";
const ACCENT: &str = "#2563eb";
const SUCCESS: &str = "#22c55e";
const WARNING: &str = "#f59e0b";
const ERROR: &str = "#ef4444";
const LEVEL_BASIC: &str = "#e6edf3";
const LEVEL_COMPOUND: &str = "#eab308";
const VALUE_BEST: &str = "#eab308";
const TOK_INPUT: &str = "#569cd6";

pub const PROJECT_SECTIONS: &[&str] = &["kpi", "groups", "models", "sessions", "details"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OverviewRow {
    pub source: String,
    pub name: String,
    pub sessions: usize,
    pub tokens: i64,
    pub cost: Option<f64>,
    pub net: Option<i64>,
    pub tcer: Option<f64>,
    pub chr: Option<f64>,
    pub churn: Option<f64>,
}

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(ch),
        }
    }
    out
}

fn trunc_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

fn session_label(r: &SessionReport) -> String {
    r.meta
        .session_id
        .clone()
        .unwrap_or_else(|| {
            r.meta
                .path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string()
        })
}

fn session_title(r: &SessionReport) -> String {
    r.meta
        .title
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| session_label(r))
}

fn group_color(id: &str) -> &'static str {
    match id {
        "G1" => "#263238",
        "G2" => "#1a4f8b",
        "G3" => "#0e7490",
        "G4" => "#15803d",
        "G5" => "#a15209",
        "G6" => "#7e22ce",
        _ => "#263238",
    }
}

fn level_color(level: &str) -> &'static str {
    match level {
        "compound" => LEVEL_COMPOUND,
        _ => LEVEL_BASIC,
    }
}

fn css() -> String {
    format!(
        r#"
:root {{ color-scheme: dark; }}
* {{ box-sizing: border-box; }}
body {{ margin: 0; padding: 24px; background: {BG}; color: {FG};
       font: 14px/1.6 "Microsoft YaHei", "PingFang SC", "Noto Sans CJK SC", sans-serif; }}
main {{ max-width: 1150px; margin: 0 auto; }}
h1 {{ font-size: 22px; margin: 0 0 4px; }}
h2 {{ font-size: 16px; margin: 28px 0 10px; border-left: 3px solid {ACCENT}; padding-left: 8px; }}
.meta {{ color: {MUTED}; font-size: 12px; margin-bottom: 18px; }}
.meta b {{ color: {FG}; font-weight: 600; }}
.kpis {{ display: grid; grid-template-columns: repeat(auto-fit, minmax(150px, 1fr)); gap: 10px; }}
.kpi {{ background: {PANEL_2}; border: 1px solid #3a3a3e; border-radius: 8px; padding: 10px 14px; }}
.kpi .v {{ font: 700 20px/1.3 Consolas, Menlo, monospace; font-variant-numeric: tabular-nums; }}
.kpi .l {{ color: {MUTED}; font-size: 12px; }}
.groups {{ display: grid; grid-template-columns: repeat(auto-fit, minmax(460px, 1fr)); gap: 12px; }}
.card {{ background: {PANEL}; border: 1px solid #333; border-radius: 8px; overflow: hidden; }}
.card h3 {{ margin: 0; padding: 6px 12px; font-size: 13px; color: #fff; }}
table {{ border-collapse: collapse; width: 100%; font-size: 13px; }}
td, th {{ padding: 4px 12px; border-top: 1px solid #303034; text-align: left; }}
td.v, th.num {{ text-align: right; font-family: Consolas, Menlo, monospace; font-variant-numeric: tabular-nums; white-space: nowrap; }}
td.u {{ color: {MUTED}; font-size: 12px; width: 70px; }}
tr.sub td {{ background: #2b2b2f; color: {MUTED}; font-size: 12px; padding: 2px 12px; }}
.warn {{ background: #3a2a1e; border: 1px solid {WARNING}; border-radius: 8px;
        padding: 10px 14px; margin: 14px 0; font-size: 13px; }}
.note {{ color: {MUTED}; font-size: 12px; margin: 6px 0; }}
.scroll {{ overflow-x: auto; }}
table.sortable th {{ cursor: pointer; user-select: none; background: #2f2f33; position: sticky; top: 0; }}
table.sortable th:hover {{ background: #3a3a3f; }}
table.sortable td {{ white-space: nowrap; }}
details {{ background: {PANEL}; border: 1px solid #333; border-radius: 8px;
          margin: 8px 0; padding: 0; }}
details summary {{ cursor: pointer; padding: 8px 12px; font-size: 13px; }}
details summary:hover {{ background: #2d2d31; }}
details .groups {{ padding: 10px; }}
footer {{ margin-top: 28px; color: {MUTED}; font-size: 12px;
         border-top: 1px solid #333; padding-top: 10px; }}
.best {{ color: {VALUE_BEST}; font-weight: 700; }}
"#
    )
}

const SORT_JS: &str = r#"
document.querySelectorAll("table.sortable").forEach(function (tbl) {
  tbl.querySelectorAll("th").forEach(function (th, idx) {
    th.addEventListener("click", function () {
      var tbody = tbl.tBodies[0];
      var rows = Array.from(tbody.rows);
      var asc = th.dataset.asc !== "1";
      tbl.querySelectorAll("th").forEach(function (h) { delete h.dataset.asc; });
      th.dataset.asc = asc ? "1" : "0";
      rows.sort(function (a, b) {
        var ca = a.cells[idx], cb = b.cells[idx];
        var va = ca.dataset.v, vb = cb.dataset.v;
        var r;
        if (va !== undefined && vb !== undefined) r = parseFloat(va) - parseFloat(vb);
        else if (va !== undefined) r = 1;
        else if (vb !== undefined) r = -1;
        else r = ca.textContent.localeCompare(cb.textContent, "zh");
        return asc ? r : -r;
      });
      rows.forEach(function (r) { tbody.appendChild(r); });
    });
  });
});
"#;

fn kpi(label: &str, value: &str, color: &str) -> String {
    let style = if color.is_empty() {
        String::new()
    } else {
        format!(r#" style="color:{color}""#)
    };
    format!(
        r#"<div class="kpi"><div class="v"{style}>{}</div><div class="l">{}</div></div>"#,
        esc(value),
        esc(label)
    )
}

fn kpi_section(rep: &SessionReport, n_sessions: Option<usize>) -> String {
    let mut cards = Vec::new();
    if let Some(n) = n_sessions {
        cards.push(kpi("会话数", &n.to_string(), ""));
    }
    cards.push(kpi("总 Token", &metric_defs::display(rep, "total_tokens"), ""));
    cards.push(kpi("总成本", &metric_defs::display(rep, "cost"), ""));
    cards.push(kpi("净增行", &metric_defs::display(rep, "net_loc"), ""));
    cards.push(kpi(
        "TCER（行/百万）",
        &metric_defs::display(rep, "tcer"),
        SUCCESS,
    ));
    cards.push(kpi("缓存命中率", &metric_defs::display(rep, "chr"), ""));
    cards.push(kpi("千行代码成本", &metric_defs::display(rep, "cpe"), ""));
    format!(r#"<div class="kpis">{}</div>"#, cards.join(""))
}

fn metric_row(rep: &SessionReport, m: &Metric) -> String {
    let val = metric_defs::display(rep, &m.key);
    let color = level_color(&m.level);
    let tip = if m.tip.is_empty() {
        String::new()
    } else {
        format!(r#" title="{}""#, esc(&m.tip))
    };
    format!(
        r#"<tr><td{tip}>{}</td><td class="v" style="color:{color}">{}</td><td class="u">{}</td></tr>"#,
        esc(&m.name),
        esc(&val),
        esc(&m.unit)
    )
}

fn group_card(rep: &SessionReport, g: &Group) -> String {
    let head_bg = group_color(&g.id);
    let mut rows = Vec::new();
    if let Some(ref sgs) = g.subgroups.as_ref().filter(|s| !s.is_empty()) {
        for sg in *sgs {
            rows.push(format!(
                r#"<tr class="sub"><td colspan="3">{}</td></tr>"#,
                esc(&sg.name)
            ));
            for m in &sg.metrics {
                rows.push(metric_row(rep, m));
            }
        }
    } else {
        for m in &g.metrics {
            rows.push(metric_row(rep, m));
        }
    }
    format!(
        r#"<div class="card"><h3 style="background:{head_bg}">{}</h3><table>{}</table></div>"#,
        esc(&g.name),
        rows.join("")
    )
}

fn groups_section(rep: &SessionReport) -> String {
    let cards: Vec<String> = metric_defs::GROUPS
        .iter()
        .map(|g| group_card(rep, g))
        .collect();
    format!(r#"<div class="groups">{}</div>"#, cards.join(""))
}

fn num_td(raw: Option<f64>, text: &str) -> String {
    let dv = match raw {
        Some(v) => format!(r#" data-v="{v}""#),
        None => String::new(),
    };
    format!(r#"<td class="v"{dv}>{}</td>"#, esc(text))
}

fn sessions_table(reports: &[SessionReport]) -> String {
    let head = concat!(
        "<tr><th>会话</th><th>开始时间</th><th class='num'>回合</th>",
        "<th class='num'>总 Token</th><th class='num'>成本</th>",
        "<th class='num'>净增行</th><th class='num'>TCER</th></tr>"
    );
    let mut rows = Vec::new();
    for r in reports {
        let u = &r.usage;
        let title = trunc_chars(&session_title(r), 48);
        let started = fmt::fmt_dt(u.started_at, fmt::FMT_MINUTE);
        rows.push(format!(
            "<tr><td title=\"{}\">{}</td><td data-v=\"{}\">{}</td>{}{}{}{}{}</tr>",
            esc(&session_label(r)),
            esc(&title),
            u.started_at.unwrap_or(0),
            esc(&started),
            num_td(Some(u.assistant_msgs as f64), &metric_defs::display(r, "turns")),
            num_td(Some(u.total() as f64), &metric_defs::display(r, "total_tokens")),
            num_td(Some(r.cost), &metric_defs::display(r, "cost")),
            num_td(r.net_loc.map(|x| x as f64), &metric_defs::display(r, "net_loc")),
            num_td(r.tcer, &metric_defs::display(r, "tcer")),
        ));
    }
    format!(
        r#"<div class="scroll"><table class="sortable"><thead>{head}</thead><tbody>{}</tbody></table></div><p class="note">点击表头排序。</p>"#,
        rows.join("")
    )
}

fn models_section(reports: &[SessionReport]) -> String {
    let comps = metrics::compare_models(reports);
    if comps.is_empty() {
        return r#"<p class="note">无逐模型数据。</p>"#.to_string();
    }
    let head_cols: String = comps
        .iter()
        .map(|mc| format!("<th class='num'>{}</th>", esc(&mc.display_name)))
        .collect();
    let head = format!("<tr><th>指标</th>{head_cols}</tr>");
    let mut body = Vec::new();

    for g in metric_defs::MODEL_GROUPS.iter() {
        body.push(format!(
            r#"<tr class="sub"><td colspan="{}">{}</td></tr>"#,
            comps.len() + 1,
            esc(&g.name)
        ));
        for m in &g.metrics {
            let raws: Vec<Option<f64>> = comps
                .iter()
                .map(|mc| metric_defs::model_raw(mc, &m.key))
                .collect();
            let disps: Vec<String> = comps
                .iter()
                .map(|mc| metric_defs::model_display(mc, &m.key))
                .collect();

            let mut best_disp: Option<String> = None;
            if (m.sentiment == "up" || m.sentiment == "down") && comps.len() > 1 {
                let valid: Vec<(f64, &String)> = raws
                    .iter()
                    .zip(disps.iter())
                    .filter_map(|(v, d)| v.map(|val| (val, d)))
                    .collect();
                let distinct_disps: HashSet<&str> =
                    valid.iter().map(|(_, d)| d.as_str()).collect();
                if distinct_disps.len() >= 2 {
                    let best_val = if m.sentiment == "up" {
                        valid
                            .iter()
                            .map(|(v, _)| *v)
                            .fold(f64::NEG_INFINITY, f64::max)
                    } else {
                        valid
                            .iter()
                            .map(|(v, _)| *v)
                            .fold(f64::INFINITY, f64::min)
                    };
                    best_disp = valid
                        .iter()
                        .find(|(v, _)| (*v - best_val).abs() < 1e-12)
                        .map(|(_, d)| (*d).clone());
                }
            }

            let tip_attr = match metric_defs::model_tip(&m.key).filter(|t| !t.is_empty()) {
                Some(tip) => format!(r#" title="{}""#, esc(&tip)),
                None => String::new(),
            };
            let cells: String = disps
                .iter()
                .map(|disp| {
                    let cls = if best_disp.as_deref() == Some(disp.as_str()) {
                        "v best"
                    } else {
                        "v"
                    };
                    format!(r#"<td class="{cls}">{}</td>"#, esc(disp))
                })
                .collect();
            body.push(format!(
                "<tr><td{tip_attr}>{}</td>{cells}</tr>",
                esc(&m.name)
            ));
        }
    }
    let note = concat!(
        r#"<p class="note">金色 = 该行最优值（按指标好坏方向）。"#,
        "Token/成本/缓存按各模型真实用量统计；代码效率与代码质量/行为仅统计单模型独立会话，",
        "多模型混用会话不按比例编造（仅混用时显示「不适用」）。</p>"
    );
    format!(
        r#"<div class="scroll"><table>{head}{}</table></div>{note}"#,
        body.join("")
    )
}

fn mini_timeline(report: &SessionReport, cap: usize) -> String {
    let stats = &report.usage.turn_stats;
    if stats.is_empty() {
        return String::new();
    }
    let shown = &stats[..stats.len().min(cap)];
    let max_tok = shown
        .iter()
        .map(|t| t.input_tokens + t.cache_write + t.cache_read + t.output_tokens)
        .max()
        .unwrap_or(1)
        .max(1);
    let mut spans = Vec::new();
    for t in shown {
        let tot = t.input_tokens + t.cache_write + t.cache_read + t.output_tokens;
        let h = ((tot as f64 / max_tok as f64 * 24.0).round() as i64).max(2);
        let color = if t.errors > 0 { ERROR } else { ACCENT };
        let mut tip = format!(
            "回合 {} ({} tok)",
            t.turn + 1,
            fmt::fmt_int(Some(tot))
        );
        if let Some(dur) = t.duration_ms {
            tip.push_str(&format!(", {}", fmt::fmt_duration_ms(Some(dur), true)));
        }
        spans.push(format!(
            r#"<span title="{}" style="display:inline-block;width:3px;margin-right:1px;height:{h}px;background:{color};vertical-align:bottom"></span>"#,
            esc(&tip)
        ));
    }
    let note = if stats.len() > cap {
        format!(
            r#"<span style="color:{MUTED};font-size:11px"> 前 {cap}/{} 回合</span>"#,
            stats.len()
        )
    } else {
        String::new()
    };
    format!(
        r#"<div style="line-height:0;padding:6px 14px 0">{}{note}</div>"#,
        spans.join("")
    )
}

fn session_details_section(reports: &[SessionReport]) -> String {
    reports
        .iter()
        .map(|r| {
            let summary = format!(
                "{}<span style=\"color:{MUTED}\"> &nbsp; {} &nbsp; {} tok &nbsp; {}</span>",
                esc(&trunc_chars(&session_title(r), 60)),
                esc(&fmt::fmt_dt(r.usage.started_at, fmt::FMT_MINUTE)),
                esc(&metric_defs::display(r, "total_tokens")),
                esc(&metric_defs::display(r, "cost"))
            );
            format!(
                "<details><summary>{summary}</summary>{}{}</details>",
                mini_timeline(r, 200),
                groups_section(r)
            )
        })
        .collect()
}

fn unseen_warning(rep: &SessionReport) -> String {
    if rep.unseen_writes <= 0 {
        return String::new();
    }
    format!(
        concat!(
            r#"<div class="warn">⚠️ <b>{} 次盲写文件</b>（F1 暴露）——"#,
            "Write 工具假设写入新文件（原大小 = 0）；若覆盖已有文件且会话数据未携带 ",
            "originalFile 修正，写入行会高估、删除行会遗漏（Edit 不受影响）。",
            "该计数是净增行潜在高估的上界。</div>"
        ),
        rep.unseen_writes
    )
}

fn meta_line(rep: &SessionReport, source_label: &str, extra: &str) -> String {
    let u = &rep.usage;
    let span = format!(
        "{} → {}",
        fmt::fmt_dt(u.started_at, fmt::FMT_MINUTE),
        fmt::fmt_dt(u.ended_at, fmt::FMT_MINUTE)
    );
    let src_disp = if source_label.is_empty() {
        "-"
    } else {
        source_label
    };
    let mut parts = vec![
        format!("来源 <b>{}</b>", esc(src_disp)),
        format!("时间窗 <b>{}</b>", esc(&span)),
        format!("模型 <b>{}</b>", esc(&fmt::models_label(u, 4))),
    ];
    if !extra.is_empty() {
        parts.push(extra.to_string());
    }
    parts.push(format!(
        "生成于 <b>{}</b> (TCER v{})",
        fmt::fmt_now(fmt::FMT_MINUTE),
        esc(env!("CARGO_PKG_VERSION"))
    ));
    format!(r#"<div class="meta">{}</div>"#, parts.join(" ｜ "))
}

fn shell(title: &str, body: &str) -> String {
    format!(
        concat!(
            "<!DOCTYPE html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\">\n",
            "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n",
            "<title>{}</title>\n<style>{}</style>\n</head>\n",
            "<body>\n<main>\n{}\n</main>\n<script>{}</script>\n</body>\n</html>\n"
        ),
        esc(title),
        css(),
        body,
        SORT_JS
    )
}

pub fn render_project_html(
    reports: &[SessionReport],
    agg: &SessionReport,
    project_name: &str,
    source_label: &str,
    n_sessions: Option<usize>,
    n_subagents: usize,
    sections: Option<&[&str]>,
) -> String {
    let sel: HashSet<&str> = match sections {
        Some(s) => s.iter().copied().collect(),
        None => PROJECT_SECTIONS.iter().copied().collect(),
    };
    let n = n_sessions.unwrap_or(reports.len());
    let mut extra = format!("会话 <b>{n}</b>");
    if n_subagents > 0 {
        extra.push_str(&format!("（含 {n_subagents} 个子代理）"));
    }
    let mut body = vec![
        format!("<h1>TCER 效率报告 — {}</h1>", esc(project_name)),
        meta_line(agg, source_label, &extra),
    ];
    if sel.contains("kpi") {
        body.push(kpi_section(agg, Some(n)));
        body.push(unseen_warning(agg));
    }
    if sel.contains("groups") {
        body.push("<h2>聚合指标（六组分类）</h2>".to_string());
        body.push(
            concat!(
                r#"<p class="note">白色 = 基准值/纯数据；黄色 = 含 magic number，仅作参考。"#,
                "聚合视图比率按聚合口径重算（分子和 ÷ 分母和）。</p>"
            )
            .to_string(),
        );
        body.push(groups_section(agg));
    }
    if sel.contains("models") {
        body.push("<h2>模型对比</h2>".to_string());
        body.push(models_section(reports));
    }
    if sel.contains("sessions") {
        body.push("<h2>会话明细</h2>".to_string());
        body.push(sessions_table(reports));
    }
    if sel.contains("details") {
        body.push("<h2>每会话完整指标</h2>".to_string());
        body.push(
            r#"<p class="note">点击展开单个会话的全部指标（与 GUI 指标分类页一致）。</p>"#
                .to_string(),
        );
        body.push(session_details_section(reports));
    }
    body.push(format!(
        concat!(
            "<footer>由 TCER v{} 生成，离线分析，LOC 来自会话内工具调用回放，",
            "不依赖 git；成本按 API 官方标价估算，非订阅实际扣费。</footer>"
        ),
        esc(env!("CARGO_PKG_VERSION"))
    ));
    shell(&format!("TCER 效率报告 — {project_name}"), &body.join("\n"))
}

fn timeline_section(report: &SessionReport) -> String {
    let stats = &report.usage.turn_stats;
    if stats.is_empty() {
        return String::new();
    }
    let max_tok = stats
        .iter()
        .map(|t| t.input_tokens + t.cache_write + t.cache_read + t.output_tokens)
        .max()
        .unwrap_or(1)
        .max(1);
    let mut rows = Vec::new();
    for t in stats {
        let total = t.input_tokens + t.cache_write + t.cache_read + t.output_tokens;
        let segs: String = [
            (t.input_tokens, TOK_INPUT),
            (t.cache_write, WARNING),
            (t.cache_read, SUCCESS),
            (t.output_tokens, LEVEL_COMPOUND),
        ]
        .iter()
        .filter(|(v, _)| *v > 0)
        .map(|(v, color)| {
            let w = (*v as f64 / max_tok as f64 * 200.0).round() as i64;
            format!(
                r#"<span style="display:inline-block;height:10px;width:{w}px;background:{color}"></span>"#
            )
        })
        .collect();
        let dur = fmt::fmt_duration_ms(t.duration_ms, true);
        let err = if t.errors > 0 {
            format!(r#"<span style="color:{ERROR}">⚠ {}</span>"#, t.errors)
        } else {
            String::new()
        };
        let ts_disp = match t.ts {
            Some(_) => fmt::fmt_dt(t.ts, fmt::FMT_SHORT_SECOND),
            None => "-".to_string(),
        };
        let tc_disp = if t.tool_calls > 0 {
            t.tool_calls.to_string()
        } else {
            String::new()
        };
        rows.push(format!(
            "<tr><td class='v'>{}</td><td>{}</td><td>{segs}</td>{}{}<td class='v'>{}</td><td class='v'>{tc_disp}</td><td>{err}</td></tr>",
            t.turn + 1,
            esc(&ts_disp),
            num_td(Some(total as f64), &fmt::fmt_int(Some(total))),
            num_td(
                Some(t.output_tokens as f64),
                &fmt::fmt_int(Some(t.output_tokens))
            ),
            esc(&dur),
        ));
    }
    let head = concat!(
        "<tr><th class='num'>回合</th><th>时间</th><th>Token 构成</th>",
        "<th class='num'>总 Token</th><th class='num'>输出</th>",
        "<th class='num'>耗时</th><th class='num'>工具</th><th>错误</th></tr>"
    );
    let legend = format!(
        concat!(
            r#"<p class="note">构成条：<span style="color:{}">■输入</span> "#,
            r#"<span style="color:{}">■缓存写</span> "#,
            r#"<span style="color:{}">■缓存读</span> "#,
            r#"<span style="color:{}">■输出</span>；"#,
            "耗时仅在数据源提供权威回合耗时（不含用户暂停）时显示。</p>"
        ),
        TOK_INPUT, WARNING, SUCCESS, LEVEL_COMPOUND
    );
    format!(
        r#"<h2>会话时间线（{} 回合）</h2>{legend}<div class="scroll"><table class="sortable"><thead>{head}</thead><tbody>{}</tbody></table></div>"#,
        stats.len(),
        rows.join("")
    )
}

pub fn render_session_html(
    report: &SessionReport,
    project_name: &str,
    source_label: &str,
) -> String {
    let title = session_title(report);
    let body = [
        format!("<h1>TCER 会话报告 — {}</h1>", esc(&trunc_chars(&title, 60))),
        meta_line(
            report,
            source_label,
            &format!("项目 <b>{}</b>", esc(project_name)),
        ),
        kpi_section(report, None),
        unseen_warning(report),
        "<h2>全部指标（六组分类）</h2>".to_string(),
        r#"<p class="note">白色 = 基准值/纯数据；黄色 = 含 magic number，仅作参考。</p>"#
            .to_string(),
        groups_section(report),
        timeline_section(report),
        "<h2>模型对比（本会话）</h2>".to_string(),
        models_section(std::slice::from_ref(report)),
        format!(
            concat!(
                "<footer>由 TCER v{} 生成，离线分析，LOC 来自会话内工具调用回放，",
                "不依赖 git；成本按 API 官方标价估算，非订阅实际扣费。</footer>"
            ),
            esc(env!("CARGO_PKG_VERSION"))
        ),
    ];
    shell(
        &format!("TCER 会话报告 — {}", trunc_chars(&title, 40)),
        &body.join("\n"),
    )
}

pub fn render_overview_html(rows: &[OverviewRow]) -> String {
    let total_cost: f64 = rows.iter().map(|d| d.cost.unwrap_or(0.0)).sum();
    let total_tok: i64 = rows.iter().map(|d| d.tokens).sum();
    let total_net: i64 = rows.iter().map(|d| d.net.unwrap_or(0)).sum();

    let head = concat!(
        "<tr><th>来源</th><th>项目</th><th class='num'>会话</th>",
        "<th class='num'>总 Token</th><th class='num'>成本</th>",
        "<th class='num'>净增行</th><th class='num'>TCER</th>",
        "<th class='num'>缓存命中</th><th class='num'>返工率</th></tr>"
    );

    let mut sorted = rows.to_vec();
    sorted.sort_by(|a, b| {
        b.cost
            .unwrap_or(0.0)
            .partial_cmp(&a.cost.unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let body: String = sorted
        .iter()
        .map(|d| {
            format!(
                "<tr><td>{}</td><td>{}</td>{}{}{}{}{}{}{}</tr>",
                esc(&d.source),
                esc(&d.name),
                num_td(Some(d.sessions as f64), &d.sessions.to_string()),
                num_td(Some(d.tokens as f64), &fmt::fmt_int(Some(d.tokens))),
                num_td(d.cost, &fmt::fmt_money(d.cost)),
                num_td(d.net.map(|x| x as f64), &fmt::fmt_int(d.net)),
                num_td(d.tcer, &fmt::fmt_float(d.tcer, "0.0")),
                num_td(d.chr, &fmt::fmt_pct(d.chr)),
                num_td(d.churn, &fmt::fmt_pct(d.churn)),
            )
        })
        .collect();

    let body_html = [
        "<h1>TCER 项目总览</h1>".to_string(),
        format!(
            concat!(
                r#"<div class="meta">{} 个项目 ｜ <b>{}</b> Token ｜ "#,
                "<b>{}</b> ｜ 净增 <b>{}</b> 行 ｜ 生成于 <b>{}</b> (TCER v{})</div>"
            ),
            rows.len(),
            fmt::fmt_int(Some(total_tok)),
            esc(&fmt::fmt_money(Some(total_cost))),
            fmt::fmt_int(Some(total_net)),
            fmt::fmt_now(fmt::FMT_MINUTE),
            esc(env!("CARGO_PKG_VERSION"))
        ),
        format!(
            r#"<div class="scroll"><table class="sortable"><thead>{head}</thead><tbody>{body}</tbody></table></div>"#
        ),
        r#"<p class="note">点击表头排序。</p>"#.to_string(),
        format!(
            "<footer>由 TCER v{} 生成，聚合口径与桌面端项目总览一致。</footer>",
            esc(env!("CARGO_PKG_VERSION"))
        ),
    ];
    shell("TCER 项目总览", &body_html.join("\n"))
}
