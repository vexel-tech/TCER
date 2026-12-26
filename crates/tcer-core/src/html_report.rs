//! Self-contained single-file Workbench 3.0 dark HTML efficiency report.
//!
//! Consumes `metric_defs` SSOT (`GROUPS`, `MODEL_GROUPS`, `display`, `model_display`) directly
//! so every rendered metric value matches the desktop UI byte-for-byte. Zero external assets.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::format as fmt;
use crate::metric_defs::{self, Group, Metric};
use crate::metrics;
use crate::models::SessionReport;

// Workbench 3.0 Precision Dark Observatory palette
const BG: &str = "#0b0e14";
const PANEL: &str = "#111621";
const PANEL_2: &str = "#161d2b";
const FG: &str = "#f3f4f6";
const FG_SEC: &str = "#9ca3af";
const MUTED: &str = "#6b7280";
const BORDER: &str = "rgba(255, 255, 255, 0.072)";
const HAIRLINE: &str = "rgba(255, 255, 255, 0.052)";
const ACCENT: &str = "#38bdf8";
const SUCCESS: &str = "#10b981";
const WARNING: &str = "#f59e0b";
const ERROR: &str = "#ef4444";
const LEVEL_BASIC: &str = "#f3f4f6";
const LEVEL_COMPOUND: &str = "#eab308";
const VALUE_BEST: &str = "#f59e0b";
const TOK_INPUT: &str = "#3b82f6";
const TOK_OUTPUT: &str = "#22d3ee";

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
    r.meta.session_id.clone().unwrap_or_else(|| {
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

fn group_accent(id: &str) -> &'static str {
    match id {
        "G1" => "#94a3b8",
        "G2" => "#3b82f6",
        "G3" => "#10b981",
        "G4" => "#22c55e",
        "G5" => "#f59e0b",
        "G6" => "#eab308",
        _ => "#38bdf8",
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
body {{
  margin: 0;
  padding: 28px 24px 48px;
  background: {BG};
  color: {FG};
  font: 13.5px/1.58 "Google Sans", "Inter", -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", "Microsoft YaHei", "Noto Sans CJK SC", sans-serif;
  -webkit-font-smoothing: antialiased;
}}
main {{ max-width: 1240px; margin: 0 auto; }}
.report-header {{
  display: flex;
  flex-direction: column;
  gap: 8px;
  margin-bottom: 18px;
  padding-bottom: 14px;
  border-bottom: 1px solid {BORDER};
}}
.brand-eyebrow {{
  display: inline-flex;
  align-items: center;
  gap: 8px;
  font-size: 11px;
  letter-spacing: 0.06em;
  text-transform: uppercase;
  color: {ACCENT};
  font-weight: 600;
}}
h1 {{ font-size: 21px; font-weight: 650; letter-spacing: -0.02em; margin: 0; color: {FG}; }}
h2 {{
  font-size: 14.5px;
  font-weight: 600;
  margin: 26px 0 10px;
  color: {FG};
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
}}
.meta {{
  display: flex;
  flex-wrap: wrap;
  gap: 8px 18px;
  color: {FG_SEC};
  font-size: 12px;
}}
.meta span {{ display: inline-flex; align-items: center; gap: 5px; }}
.meta b {{ color: {FG}; font-weight: 600; font-variant-numeric: tabular-nums; }}
.kpis {{
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(152px, 1fr));
  gap: 0;
  background: {PANEL};
  border: 1px solid {BORDER};
  border-radius: 12px;
  overflow: hidden;
  box-shadow: 0 10px 28px rgba(0, 0, 0, 0.28);
  margin-bottom: 16px;
}}
.kpi {{
  padding: 14px 16px;
  border-right: 1px solid {HAIRLINE};
  display: flex;
  flex-direction: column;
  gap: 5px;
}}
.kpi:last-child {{ border-right: none; }}
.kpi .l {{ color: {FG_SEC}; font-size: 11.5px; }}
.kpi .v {{
  font-size: 20px;
  font-weight: 650;
  line-height: 1.2;
  letter-spacing: -0.02em;
  font-variant-numeric: tabular-nums;
}}
.viz-strip {{
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(340px, 1fr));
  gap: 14px;
  margin: 14px 0 18px;
}}
.viz-card {{
  background: {PANEL};
  border: 1px solid {BORDER};
  border-radius: 11px;
  padding: 14px 16px;
}}
.viz-title {{
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 12.5px;
  font-weight: 600;
  color: {FG};
  margin-bottom: 10px;
}}
.viz-sub {{ font-size: 11.5px; color: {FG_SEC}; font-weight: 400; font-variant-numeric: tabular-nums; }}
.tok-bar {{
  display: flex;
  height: 10px;
  border-radius: 999px;
  overflow: hidden;
  background: rgba(255, 255, 255, 0.05);
  gap: 1px;
}}
.tok-legend {{
  display: flex;
  flex-wrap: wrap;
  gap: 8px 16px;
  margin-top: 10px;
  font-size: 11.5px;
  color: {FG_SEC};
  font-variant-numeric: tabular-nums;
}}
.tok-dot {{
  display: inline-block;
  width: 8px;
  height: 8px;
  border-radius: 2px;
  margin-right: 5px;
  vertical-align: middle;
}}
.section-toolbar {{
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 10px;
  margin: 22px 0 10px;
}}
.metric-filter {{
  background: {PANEL};
  border: 1px solid {BORDER};
  border-radius: 7px;
  color: {FG};
  padding: 6px 11px;
  font-size: 12px;
  min-width: 230px;
  outline: none;
}}
.metric-filter:focus {{ border-color: {ACCENT}; }}
.groups {{
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(380px, 1fr));
  gap: 14px;
}}
.card {{
  background: {PANEL};
  border: 1px solid {BORDER};
  border-radius: 10px;
  overflow: hidden;
}}
.card h3 {{
  margin: 0;
  padding: 9px 14px;
  font-size: 12.5px;
  font-weight: 600;
  color: {FG};
  background: {PANEL_2};
  border-bottom: 1px solid {HAIRLINE};
  display: flex;
  align-items: center;
  gap: 8px;
}}
.group-dot {{
  width: 3px;
  height: 12px;
  border-radius: 2px;
  display: inline-block;
}}
table {{ border-collapse: collapse; width: 100%; font-size: 12.5px; }}
td, th {{ padding: 6px 13px; border-top: 1px solid {HAIRLINE}; text-align: left; }}
tr:first-child td {{ border-top: none; }}
tbody tr:hover td {{ background: rgba(255, 255, 255, 0.02); }}
td.v, th.num {{
  text-align: right;
  font-family: "Google Sans Code", "JetBrains Mono", Consolas, Menlo, monospace;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}}
td.u {{ color: {MUTED}; font-size: 11.5px; width: 68px; text-align: right; }}
tr.sub td {{
  background: rgba(255, 255, 255, 0.025);
  color: {FG_SEC};
  font-size: 11px;
  font-weight: 600;
  letter-spacing: 0.03em;
  padding: 4px 13px;
}}
.warn {{
  background: rgba(245, 158, 11, 0.09);
  border: 1px solid rgba(245, 158, 11, 0.35);
  border-radius: 9px;
  padding: 10px 14px;
  margin: 12px 0;
  font-size: 12.5px;
  color: #fde68a;
}}
.note {{ color: {FG_SEC}; font-size: 11.5px; margin: 6px 0 10px; }}
.scroll {{
  overflow-x: auto;
  background: {PANEL};
  border: 1px solid {BORDER};
  border-radius: 10px;
}}
table.sortable th {{
  cursor: pointer;
  user-select: none;
  background: {PANEL_2};
  color: {FG_SEC};
  font-weight: 600;
  font-size: 11.5px;
  position: sticky;
  top: 0;
  border-top: none;
  border-bottom: 1px solid {BORDER};
}}
table.sortable th:hover {{ color: {FG}; background: #1d2638; }}
table.sortable td {{ white-space: nowrap; }}
details {{
  background: {PANEL};
  border: 1px solid {BORDER};
  border-radius: 10px;
  margin: 8px 0;
  overflow: hidden;
}}
details summary {{
  cursor: pointer;
  padding: 10px 14px;
  font-size: 12.5px;
  font-weight: 500;
  background: rgba(255, 255, 255, 0.015);
}}
details summary:hover {{ background: rgba(255, 255, 255, 0.035); }}
details .groups {{ padding: 12px; }}
footer {{
  margin-top: 32px;
  color: {MUTED};
  font-size: 11.5px;
  border-top: 1px solid {BORDER};
  padding-top: 14px;
}}
.best {{ color: {VALUE_BEST}; font-weight: 700; }}
.inline-bar {{
  display: inline-block;
  height: 6px;
  border-radius: 3px;
  vertical-align: middle;
  margin-right: 6px;
}}
"#
    )
}

const INTERACTIVE_JS: &str = r#"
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
document.querySelectorAll("input.metric-filter").forEach(function (inp) {
  inp.addEventListener("input", function () {
    var q = inp.value.trim().toLowerCase();
    var root = inp.closest("main") || document;
    root.querySelectorAll(".primary-groups .card").forEach(function (card) {
      var anyVis = false;
      card.querySelectorAll("tr.m-row").forEach(function (tr) {
        var show = !q || tr.textContent.toLowerCase().indexOf(q) !== -1;
        tr.style.display = show ? "" : "none";
        if (show) anyVis = true;
      });
      card.style.display = (!q || anyVis) ? "" : "none";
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
        r#"<div class="kpi"><div class="l">{}</div><div class="v"{style}>{}</div></div>"#,
        esc(label),
        esc(value),
    )
}

fn kpi_section(rep: &SessionReport, n_sessions: Option<usize>) -> String {
    let mut cards = Vec::new();
    if let Some(n) = n_sessions {
        cards.push(kpi("会话数", &n.to_string(), ""));
    }
    cards.push(kpi("计费成本", &metric_defs::display(rep, "cost"), WARNING));
    cards.push(kpi("总 Token", &metric_defs::display(rep, "total_tokens"), ""));
    cards.push(kpi("代码净增行", &metric_defs::display(rep, "net_loc"), SUCCESS));
    cards.push(kpi(
        "TCER（行/百万）",
        &metric_defs::display(rep, "tcer"),
        LEVEL_COMPOUND,
    ));
    cards.push(kpi("缓存命中率", &metric_defs::display(rep, "chr"), ""));
    cards.push(kpi("千行代码成本", &metric_defs::display(rep, "cpe"), ""));
    format!(r#"<div class="kpis">{}</div>"#, cards.join(""))
}

fn token_economy_card(rep: &SessionReport) -> String {
    let u = &rep.usage;
    let total = u.total().max(1) as f64;
    let cr_pct = (u.cache_read_input_tokens.max(0) as f64 / total) * 100.0;
    let cw_pct = (u.cache_creation_input_tokens.max(0) as f64 / total) * 100.0;
    let in_pct = (u.input_tokens.max(0) as f64 / total) * 100.0;
    let out_pct = (u.output_tokens.max(0) as f64 / total) * 100.0;
    let savings = metric_defs::display(rep, "cache_savings");
    let sub = if savings != "-" && savings != "不适用" {
        format!("缓存净节省 {savings}")
    } else {
        format!("共 {} Token", fmt::fmt_int(Some(u.total())))
    };
    let seg = |pct: f64, color: &str| -> String {
        if pct <= 0.05 {
            String::new()
        } else {
            format!(r#"<span style="width:{pct:.2}%;background:{color}"></span>"#)
        }
    };
    format!(
        concat!(
            r#"<div class="viz-card"><div class="viz-title"><span>Token 与缓存经济构成</span>"#,
            r#"<span class="viz-sub">{}</span></div>"#,
            r#"<div class="tok-bar">{}{}{}{}</div>"#,
            r#"<div class="tok-legend">"#,
            r#"<span><i class="tok-dot" style="background:{SUCCESS}"></i>缓存读 {:.1}% ({})</span>"#,
            r#"<span><i class="tok-dot" style="background:{WARNING}"></i>缓存写 {:.1}% ({})</span>"#,
            r#"<span><i class="tok-dot" style="background:{TOK_INPUT}"></i>新输入 {:.1}% ({})</span>"#,
            r#"<span><i class="tok-dot" style="background:{TOK_OUTPUT}"></i>输出 {:.1}% ({})</span>"#,
            r#"</div></div>"#
        ),
        esc(&sub),
        seg(cr_pct, SUCCESS),
        seg(cw_pct, WARNING),
        seg(in_pct, TOK_INPUT),
        seg(out_pct, TOK_OUTPUT),
        cr_pct,
        fmt::fmt_int(Some(u.cache_read_input_tokens)),
        cw_pct,
        fmt::fmt_int(Some(u.cache_creation_input_tokens)),
        in_pct,
        fmt::fmt_int(Some(u.input_tokens)),
        out_pct,
        fmt::fmt_int(Some(u.output_tokens)),
        SUCCESS = SUCCESS,
        WARNING = WARNING,
        TOK_INPUT = TOK_INPUT,
        TOK_OUTPUT = TOK_OUTPUT,
    )
}

fn convergence_svg_card(reports: &[SessionReport]) -> String {
    if reports.len() < 2 {
        return String::new();
    }
    let mut ordered: Vec<&SessionReport> = reports.iter().collect();
    ordered.sort_by_key(|r| r.usage.started_at.unwrap_or(0));

    let mut cum_cost = 0.0f64;
    let mut cum_loc = 0i64;
    let mut pts_cost: Vec<f64> = Vec::with_capacity(ordered.len());
    let mut pts_loc: Vec<f64> = Vec::with_capacity(ordered.len());
    for r in &ordered {
        cum_cost += r.cost.max(0.0);
        cum_loc += r.net_loc.unwrap_or(0);
        pts_cost.push(cum_cost);
        pts_loc.push(cum_loc.max(0) as f64);
    }
    let max_cost = pts_cost.iter().copied().fold(0.0001f64, f64::max);
    let max_loc = pts_loc.iter().copied().fold(1.0f64, f64::max);

    let w = 480.0f64;
    let h = 84.0f64;
    let pad_x = 8.0f64;
    let pad_y = 10.0f64;
    let n = ordered.len();
    let x_at = |i: usize| -> f64 {
        pad_x + (i as f64 / ((n - 1).max(1) as f64)) * (w - 2.0 * pad_x)
    };
    let y_cost = |v: f64| -> f64 { h - pad_y - (v / max_cost).clamp(0.0, 1.0) * (h - 2.0 * pad_y) };
    let y_loc = |v: f64| -> f64 { h - pad_y - (v / max_loc).clamp(0.0, 1.0) * (h - 2.0 * pad_y) };

    let cost_poly: String = pts_cost
        .iter()
        .enumerate()
        .map(|(i, &v)| format!("{:.1},{:.1}", x_at(i), y_cost(v)))
        .collect::<Vec<_>>()
        .join(" ");
    let loc_poly: String = pts_loc
        .iter()
        .enumerate()
        .map(|(i, &v)| format!("{:.1},{:.1}", x_at(i), y_loc(v)))
        .collect::<Vec<_>>()
        .join(" ");

    format!(
        concat!(
            r#"<div class="viz-card"><div class="viz-title"><span>累计成本与代码产出收敛曲线</span>"#,
            r#"<span class="viz-sub"><span style="color:{WARNING}">● 累计成本 {}</span> &nbsp; "#,
            r#"<span style="color:{TOK_INPUT}">● 累计净增 {} 行</span></span></div>"#,
            r#"<svg viewBox="0 0 480 84" width="100%" height="84" style="display:block;overflow:visible">"#,
            r#"<line x1="8" y1="74" x2="472" y2="74" stroke="rgba(255,255,255,0.07)" stroke-width="1"/>"#,
            r#"<polyline fill="none" stroke="{TOK_INPUT}" stroke-width="2" points="{}"/>"#,
            r#"<polyline fill="none" stroke="{WARNING}" stroke-width="2" points="{}"/>"#,
            r#"</svg></div>"#
        ),
        esc(&fmt::fmt_money(Some(cum_cost))),
        fmt::fmt_int(Some(cum_loc)),
        loc_poly,
        cost_poly,
        WARNING = WARNING,
        TOK_INPUT = TOK_INPUT,
    )
}

fn metric_row(rep: &SessionReport, m: &Metric) -> String {
    let val = metric_defs::display(rep, &m.key);
    let color = if val == "不适用" || val == "-" {
        MUTED
    } else {
        level_color(&m.level)
    };
    let tip = if m.tip.is_empty() {
        String::new()
    } else {
        format!(r#" title="{}""#, esc(&m.tip))
    };
    format!(
        r#"<tr class="m-row"><td{tip}>{}</td><td class="v" style="color:{color}">{}</td><td class="u">{}</td></tr>"#,
        esc(&m.name),
        esc(&val),
        esc(&m.unit)
    )
}

fn group_card(rep: &SessionReport, g: &Group) -> String {
    let accent = group_accent(&g.id);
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
        r#"<div class="card"><h3><span class="group-dot" style="background:{accent}"></span>{}</h3><table>{}</table></div>"#,
        esc(&g.name),
        rows.join("")
    )
}

fn groups_section(rep: &SessionReport, primary: bool) -> String {
    let cards: Vec<String> = metric_defs::GROUPS
        .iter()
        .map(|g| group_card(rep, g))
        .collect();
    let cls = if primary {
        "groups primary-groups"
    } else {
        "groups"
    };
    format!(r#"<div class="{cls}">{}</div>"#, cards.join(""))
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
    let max_cost = reports
        .iter()
        .map(|r| r.cost)
        .fold(0.0001f64, f64::max);
    let mut rows = Vec::new();
    for r in reports {
        let u = &r.usage;
        let title = trunc_chars(&session_title(r), 50);
        let started = fmt::fmt_dt(u.started_at, fmt::FMT_MINUTE);
        let cost_w = ((r.cost / max_cost).clamp(0.0, 1.0) * 44.0).round() as i64;
        let cost_bar = if cost_w > 0 {
            format!(
                r#"<span class="inline-bar" style="width:{cost_w}px;background:{WARNING}"></span>"#
            )
        } else {
            String::new()
        };
        let cost_cell = format!(
            r#"<td class="v" data-v="{}">{cost_bar}<span style="color:{WARNING}">{}</span></td>"#,
            r.cost,
            esc(&metric_defs::display(r, "cost"))
        );
        rows.push(format!(
            "<tr><td title=\"{}\">{}</td><td data-v=\"{}\">{}</td>{}{}{cost_cell}{}{}</tr>",
            esc(&session_label(r)),
            esc(&title),
            u.started_at.unwrap_or(0),
            esc(&started),
            num_td(Some(u.assistant_msgs as f64), &metric_defs::display(r, "turns")),
            num_td(Some(u.total() as f64), &metric_defs::display(r, "total_tokens")),
            num_td(r.net_loc.map(|x| x as f64), &metric_defs::display(r, "net_loc")),
            num_td(r.tcer, &metric_defs::display(r, "tcer")),
        ));
    }
    format!(
        r#"<div class="scroll"><table class="sortable"><thead>{head}</thead><tbody>{}</tbody></table></div><p class="note">点击任意列标题切换升降序排序。</p>"#,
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
        r#"<p class="note">琥珀色高亮 = 该行最优值（按指标优劣方向判定）。"#,
        "Token、成本与缓存按各模型真实用量分桶统计；代码产出与行为指标仅统计单模型独立会话，",
        "多模型混用会话绝不按比例编造（仅混用时显示「不适用」）。</p>"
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
        let mut tip = format!("回合 {} ({} tok)", t.turn + 1, fmt::fmt_int(Some(tot)));
        if let Some(dur) = t.duration_ms {
            tip.push_str(&format!(", {}", fmt::fmt_duration_ms(Some(dur), true)));
        }
        spans.push(format!(
            r#"<span title="{}" style="display:inline-block;width:3px;margin-right:1px;height:{h}px;background:{color};border-radius:1px;vertical-align:bottom"></span>"#,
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
        r#"<div style="line-height:0;padding:8px 14px 2px">{}{note}</div>"#,
        spans.join("")
    )
}

fn session_details_section(reports: &[SessionReport]) -> String {
    reports
        .iter()
        .map(|r| {
            let summary = format!(
                "{}<span style=\"color:{FG_SEC};float:right;font-variant-numeric:tabular-nums\">{} &nbsp; {} tok &nbsp; <b style=\"color:{WARNING}\">{}</b></span>",
                esc(&trunc_chars(&session_title(r), 60)),
                esc(&fmt::fmt_dt(r.usage.started_at, fmt::FMT_MINUTE)),
                esc(&metric_defs::display(r, "total_tokens")),
                esc(&metric_defs::display(r, "cost"))
            );
            format!(
                "<details><summary>{summary}</summary>{}{}</details>",
                mini_timeline(r, 200),
                groups_section(r, false)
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
            r#"<div class="warn"><b>{} 次未见原文件盲写</b>（F1 边界披露）："#,
            "Write 工具默认写入新文件（原大小 = 0）；若覆盖已有文件且会话日志未携带 ",
            "originalFile 回溯信息，写入行数可能存在高估（Edit 调用不受影响）。</div>"
        ),
        rep.unseen_writes
    )
}

fn header_block(eyebrow: &str, heading: &str, meta_html: &str) -> String {
    format!(
        r#"<header class="report-header"><div class="brand-eyebrow">{}</div><h1>{}</h1>{}</header>"#,
        esc(eyebrow),
        esc(heading),
        meta_html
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
        format!("<span>来源 <b>{}</b></span>", esc(src_disp)),
        format!("<span>时间窗 <b>{}</b></span>", esc(&span)),
        format!("<span>模型 <b>{}</b></span>", esc(&fmt::models_label(u, 4))),
    ];
    if !extra.is_empty() {
        parts.push(format!("<span>{extra}</span>"));
    }
    parts.push(format!(
        "<span>生成于 <b>{}</b> (TCER v{})</span>",
        fmt::fmt_now(fmt::FMT_MINUTE),
        esc(env!("CARGO_PKG_VERSION"))
    ));
    format!(r#"<div class="meta">{}</div>"#, parts.join(""))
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
        INTERACTIVE_JS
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
        extra.push_str(&format!("（已并入 {n_subagents} 个子代理）"));
    }
    let mut body = vec![header_block(
        "TCER Observatory 离线遥测报告",
        &format!("工程效能报告 — {project_name}"),
        &meta_line(agg, source_label, &extra),
    )];
    if sel.contains("kpi") {
        body.push(kpi_section(agg, Some(n)));
        body.push(format!(
            r#"<div class="viz-strip">{}{}</div>"#,
            token_economy_card(agg),
            convergence_svg_card(reports)
        ));
        body.push(unseen_warning(agg));
    }
    if sel.contains("sessions") {
        body.push("<h2>会话遥测明细</h2>".to_string());
        body.push(sessions_table(reports));
    }
    if sel.contains("models") {
        body.push("<h2>多模型效率与成本矩阵</h2>".to_string());
        body.push(models_section(reports));
    }
    if sel.contains("groups") {
        body.push(
            concat!(
                r#"<div class="section-toolbar"><h2 style="margin:0">底层 89 项完整计量字典（六组分类）</h2>"#,
                r#"<input type="search" class="metric-filter" placeholder="搜索指标名称、数值或单位…"></div>"#
            )
            .to_string(),
        );
        body.push(
            concat!(
                r#"<p class="note">白色数值 = 本地实测真值；琥珀黄数值 = 含基准或拟合参数，仅作参考。"#,
                "聚合比率严格按「Σ分子 ÷ Σ分母」重算，避免均值失真。</p>"
            )
            .to_string(),
        );
        body.push(groups_section(agg, true));
    }
    if sel.contains("details") {
        body.push("<h2>单会话逐条指标档案</h2>".to_string());
        body.push(
            r#"<p class="note">点击任意会话行展开其回合脉冲与完整六组指标明细。</p>"#
                .to_string(),
        );
        body.push(session_details_section(reports));
    }
    body.push(format!(
        concat!(
            "<footer>由 TCER v{} 纯离线生成。代码变更行数来自本地会话工具调用确定性回放（不依赖 git）；",
            "计费成本按各模型官方 API 单价分桶核算，与桌面端 89 项 SSOT 指标网格逐字节一致。</footer>"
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
            (t.cache_read, SUCCESS),
            (t.cache_write, WARNING),
            (t.input_tokens, TOK_INPUT),
            (t.output_tokens, TOK_OUTPUT),
        ]
        .iter()
        .filter(|(v, _)| *v > 0)
        .map(|(v, color)| {
            let w = ((*v as f64 / max_tok as f64 * 190.0).round() as i64).max(2);
            format!(
                r#"<span style="display:inline-block;height:8px;width:{w}px;background:{color};margin-right:1px;border-radius:1px"></span>"#
            )
        })
        .collect();
        let dur = fmt::fmt_duration_ms(t.duration_ms, true);
        let err = if t.errors > 0 {
            format!(r#"<span style="color:{ERROR}">报错 {}</span>"#, t.errors)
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
            "<tr><td class='v'>#{}</td><td>{}</td><td>{segs}</td>{}{}<td class='v'>{}</td><td class='v'>{tc_disp}</td><td>{err}</td></tr>",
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
        "<tr><th class='num'>回合</th><th>时间</th><th>上下文与输出瀑布</th>",
        "<th class='num'>总 Token</th><th class='num'>输出</th>",
        "<th class='num'>耗时</th><th class='num'>工具</th><th>异常</th></tr>"
    );
    let legend = format!(
        concat!(
            r#"<p class="note">瀑布构成：<span style="color:{}">■ 缓存读</span> &nbsp; "#,
            r#"<span style="color:{}">■ 缓存写</span> &nbsp; "#,
            r#"<span style="color:{}">■ 新输入</span> &nbsp; "#,
            r#"<span style="color:{}">■ 输出</span>；"#,
            "单轮耗时仅在数据源提供权威生成耗时（不含用户思考等待）时显示。</p>"
        ),
        SUCCESS, WARNING, TOK_INPUT, TOK_OUTPUT
    );
    format!(
        r#"<h2>逐轮调用瀑布（{} 回合）</h2>{legend}<div class="scroll"><table class="sortable"><thead>{head}</thead><tbody>{}</tbody></table></div>"#,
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
        header_block(
            "TCER Observatory 单会话取证报告",
            &trunc_chars(&title, 64),
            &meta_line(
                report,
                source_label,
                &format!("所属项目 <b>{}</b>", esc(project_name)),
            ),
        ),
        kpi_section(report, None),
        format!(r#"<div class="viz-strip">{}</div>"#, token_economy_card(report)),
        unseen_warning(report),
        timeline_section(report),
        "<h2>本会话多模型矩阵</h2>".to_string(),
        models_section(std::slice::from_ref(report)),
        concat!(
            r#"<div class="section-toolbar"><h2 style="margin:0">底层 89 项完整计量字典（六组分类）</h2>"#,
            r#"<input type="search" class="metric-filter" placeholder="搜索指标名称、数值或单位…"></div>"#
        )
        .to_string(),
        r#"<p class="note">白色数值 = 本地实测真值；琥珀黄数值 = 含基准或拟合参数，仅作参考。</p>"#
            .to_string(),
        groups_section(report, true),
        format!(
            concat!(
                "<footer>由 TCER v{} 纯离线生成。代码变更行数来自会话内工具调用确定性回放（不依赖 git）；",
                "计费成本按 API 官方单价估算，非订阅实际扣费。</footer>"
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
    let total_sessions: usize = rows.iter().map(|d| d.sessions).sum();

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

    let max_cost = sorted
        .iter()
        .filter_map(|d| d.cost)
        .fold(0.0001f64, f64::max);

    let body: String = sorted
        .iter()
        .map(|d| {
            let bar_w = ((d.cost.unwrap_or(0.0) / max_cost).clamp(0.0, 1.0) * 44.0).round() as i64;
            let bar = if bar_w > 0 {
                format!(
                    r#"<span class="inline-bar" style="width:{bar_w}px;background:{WARNING}"></span>"#
                )
            } else {
                String::new()
            };
            let cost_td = match d.cost {
                Some(c) => format!(
                    r#"<td class="v" data-v="{c}">{bar}<span style="color:{WARNING}">{}</span></td>"#,
                    esc(&fmt::fmt_money(d.cost))
                ),
                None => num_td(None, &fmt::fmt_money(None)),
            };
            format!(
                "<tr><td>{}</td><td><b>{}</b></td>{}{}{cost_td}{}{}{}{}</tr>",
                esc(&d.source),
                esc(&d.name),
                num_td(Some(d.sessions as f64), &d.sessions.to_string()),
                num_td(Some(d.tokens as f64), &fmt::fmt_int(Some(d.tokens))),
                num_td(d.net.map(|x| x as f64), &fmt::fmt_int(d.net)),
                num_td(d.tcer, &fmt::fmt_float(d.tcer, "0.0")),
                num_td(d.chr, &fmt::fmt_pct(d.chr)),
                num_td(d.churn, &fmt::fmt_pct(d.churn)),
            )
        })
        .collect();

    let agg_tcer = if total_tok > 0 {
        Some((total_net as f64) / ((total_tok as f64) / 1_000_000.0))
    } else {
        None
    };

    let overview_kpis = format!(
        r#"<div class="kpis">{}{}{}{}{}</div>"#,
        kpi("活跃项目", &rows.len().to_string(), ""),
        kpi("总会话", &total_sessions.to_string(), ""),
        kpi("累计计费成本", &fmt::fmt_money(Some(total_cost)), WARNING),
        kpi("累计总 Token", &fmt::fmt_int(Some(total_tok)), ""),
        kpi(
            "全盘聚合 TCER",
            &fmt::fmt_float(agg_tcer, "0.0"),
            LEVEL_COMPOUND
        ),
    );

    let meta_html = format!(
        concat!(
            r#"<div class="meta"><span>项目 <b>{}</b></span>"#,
            r#"<span>总净增 <b>{}</b> 行</span>"#,
            r#"<span>生成于 <b>{}</b> (TCER v{})</span></div>"#
        ),
        rows.len(),
        fmt::fmt_int(Some(total_net)),
        fmt::fmt_now(fmt::FMT_MINUTE),
        esc(env!("CARGO_PKG_VERSION"))
    );

    let body_html = [
        header_block("TCER Observatory 全盘汇总报告", "多项目工程效能总览", &meta_html),
        overview_kpis,
        format!(
            r#"<div class="scroll"><table class="sortable"><thead>{head}</thead><tbody>{body}</tbody></table></div>"#
        ),
        r#"<p class="note">点击任意列标题切换排序；全盘 TCER 按「Σ净增行 ÷ Σ百万 Token」无偏重算。</p>"#.to_string(),
        format!(
            "<footer>由 TCER v{} 纯离线生成，聚合口径与桌面端项目聚合视图一致。</footer>",
            esc(env!("CARGO_PKG_VERSION"))
        ),
    ];
    shell("TCER 多项目工程效能总览", &body_html.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::ComputeOptions;
    use crate::models::{SessionMeta, TokenUsage};
    use std::path::PathBuf;

    fn sample_report(title: &str, inp: i64, cr: i64, out: i64, added: i64, started: i64) -> SessionReport {
        let mut u = TokenUsage::default();
        u.input_tokens = inp;
        u.cache_read_input_tokens = cr;
        u.output_tokens = out;
        u.assistant_msgs = 3;
        u.user_msgs = 1;
        u.started_at = Some(started);
        u.ended_at = Some(started + 30_000);
        u.models.insert("claude-sonnet-4-6".to_string());
        u.bucket("claude-sonnet-4-6").add(inp, 0, cr, out, 0);

        let meta = SessionMeta {
            source: "claude".to_string(),
            path: PathBuf::from("/tmp/s1.jsonl"),
            session_id: Some(format!("sid-{started}")),
            title: Some(title.to_string()),
            cwd: Some("/workspace/TCER".to_string()),
            ..SessionMeta::default()
        };
        metrics::compute(
            meta,
            u,
            Some(added),
            &ComputeOptions {
                code_added: Some(added),
                ..ComputeOptions::default()
            },
        )
    }

    #[test]
    fn test_observatory_html_reports_ssot_and_svg() {
        let r1 = sample_report("重构指标引擎", 20_000, 120_000, 4_000, 85, 1_766_000_000_000);
        let r2 = sample_report("升级无框线报告", 15_000, 90_000, 3_500, 62, 1_766_086_400_000);
        let agg_u = TokenUsage::merge_many([&r1.usage, &r2.usage]);
        let agg = metrics::compute(
            SessionMeta {
                source: "claude".to_string(),
                ..SessionMeta::default()
            },
            agg_u,
            Some(147),
            &ComputeOptions {
                code_added: Some(147),
                ..ComputeOptions::default()
            },
        );

        let proj_html = render_project_html(&[r1.clone(), r2], &agg, "TCER", "Claude Code", Some(2), 1, None);
        assert!(proj_html.contains("<!DOCTYPE html>"));
        assert!(proj_html.contains("Google Sans"));
        assert!(proj_html.contains("<svg viewBox=\"0 0 480 84\""));
        assert!(proj_html.contains("metric-filter"));
        assert!(proj_html.contains(&metric_defs::display(&agg, "total_tokens")));
        assert!(proj_html.contains(&metric_defs::display(&agg, "tcer")));

        let sess_html = render_session_html(&r1, "TCER", "Claude Code");
        assert!(sess_html.contains("重构指标引擎"));
        assert!(sess_html.contains("Token 与缓存经济构成"));

        let ov_html = render_overview_html(&[OverviewRow {
            source: "Claude Code".to_string(),
            name: "TCER".to_string(),
            sessions: 2,
            tokens: agg.usage.total(),
            cost: Some(agg.cost),
            net: agg.net_loc,
            tcer: agg.tcer,
            chr: agg.chr,
            churn: metric_defs::raw_value(&agg, "churn"),
        }]);
        assert!(ov_html.contains("多项目工程效能总览"));
    }
}
