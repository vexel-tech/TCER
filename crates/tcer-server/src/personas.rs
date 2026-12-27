//! Persona views — executive ROI & engineering delivery quality dashboards.
//!
//! 1:1 port of `server/backend/personas.py`.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};
use tcer_core::pricing;

use crate::analysis::quantile;
use crate::db::{CommonFilters, Db, UploadRow, agg_metrics, model_display, round_n};

pub const DAY: i64 = 86_400;
const MIN_SESSIONS_FOR_FLAG: i64 = 5;

fn metric_quantiles<F>(rows: &[UploadRow], extract: F, decimals: u32) -> Value
where
    F: Fn(&UploadRow) -> Option<f64>,
{
    let mut vals: Vec<f64> = rows
        .iter()
        .filter(|r| r.kind == "session")
        .filter_map(&extract)
        .filter(|x| x.is_finite())
        .collect();
    if vals.len() < 2 {
        let single = vals.first().map(|&v| round_n(v, decimals));
        return json!({
            "n": vals.len(),
            "p25": single,
            "p50": single,
            "p75": single,
            "p90": single,
        });
    }
    vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    json!({
        "n": vals.len(),
        "p25": round_n(quantile(&vals, 0.25), decimals),
        "p50": round_n(quantile(&vals, 0.50), decimals),
        "p75": round_n(quantile(&vals, 0.75), decimals),
        "p90": round_n(quantile(&vals, 0.90), decimals),
    })
}

fn counterfactual_cache_economics(rows: &[UploadRow]) -> (Option<f64>, Option<f64>, Option<f64>, Option<f64>) {
    let mut actual_sum = 0.0;
    let mut uncached_sum = 0.0;
    let mut counted = 0usize;

    for r in rows {
        let Some(actual) = r.cost_usd.filter(|x| x.is_finite() && *x >= 0.0) else {
            continue;
        };
        let inp = r.input_tokens.unwrap_or(0).max(0) as f64;
        let cw = r.cache_write_tokens.unwrap_or(0).max(0) as f64;
        let cr = r.cache_read_tokens.unwrap_or(0).max(0) as f64;
        let out = r.output_tokens.unwrap_or(0).max(0) as f64;
        if (inp + cw + cr + out) <= 0.0 {
            continue;
        }
        let rates = pricing::resolve(Some(&r.c_model));
        let uncached = ((inp + cw + cr) * rates.input + out * rates.output) / 1_000_000.0;
        actual_sum += actual;
        uncached_sum += uncached;
        counted += 1;
    }

    if counted == 0 {
        return (None, None, None, None);
    }
    let saved = uncached_sum - actual_sum;
    let pct = if uncached_sum > 1e-9 {
        Some(round_n((saved / uncached_sum) * 100.0, 2))
    } else {
        None
    };
    (
        Some(round_n(saved, 4)),
        Some(round_n(uncached_sum, 4)),
        Some(round_n(actual_sum, 4)),
        pct,
    )
}

pub fn resolve_window(
    rows_all: &[UploadRow],
    start_ts: Option<i64>,
    end_ts: Option<i64>,
) -> (i64, i64) {
    let end = end_ts.unwrap_or_else(|| {
        rows_all
            .iter()
            .filter_map(|r| r.ts)
            .filter(|&t| t != 0)
            .max()
            .unwrap_or(0)
    });
    let start = start_ts.unwrap_or(end - 30 * DAY);
    (start, end)
}

pub fn slice_rows(rows: &[UploadRow], start_ts: i64, end_ts: i64) -> Vec<UploadRow> {
    rows.iter()
        .filter(|r| r.ts.is_some_and(|t| t >= start_ts && t <= end_ts))
        .cloned()
        .collect()
}

fn delta_kpi(value: &Value, cur: Option<f64>, prev: Option<f64>) -> Value {
    let (rel, abs) = match (cur, prev) {
        (Some(c), Some(p)) if p != 0.0 => (
            Some(round_n((c - p) / p.abs(), 4)),
            Some(round_n(c - p, 4)),
        ),
        _ => (None, None),
    };
    json!({
        "value": value,
        "cur": value,
        "prev": prev_json(value, prev),
        "rel": rel,
        "abs": abs,
    })
}

fn prev_json(cur_val: &Value, prev: Option<f64>) -> Value {
    match prev {
        None => Value::Null,
        Some(p) => {
            if cur_val.is_i64() || cur_val.is_u64() {
                json!(p as i64)
            } else {
                json!(p)
            }
        }
    }
}

fn daily_rollup(rows: &[UploadRow], keys: &[&str]) -> Vec<Value> {
    let mut buckets: BTreeMap<i64, Vec<UploadRow>> = BTreeMap::new();
    for r in rows {
        let Some(ts) = r.ts else {
            continue;
        };
        let d = ts.div_euclid(DAY) * DAY;
        buckets.entry(d).or_default().push(r.clone());
    }
    let mut out = Vec::with_capacity(buckets.len());
    for (d, grp) in buckets {
        let m = agg_metrics(&grp);
        let mut point = Map::new();
        point.insert("ts".into(), json!(d));
        for &k in keys {
            point.insert(k.to_string(), m.get(k).cloned().unwrap_or(Value::Null));
        }
        out.push(Value::Object(point));
    }
    out
}

fn as_opt_f64(m: &Value, key: &str) -> Option<f64> {
    m.get(key).and_then(|v| v.as_f64())
}

pub fn executive(db: &Db, filters: &CommonFilters) -> rusqlite::Result<Value> {
    let mut unscoped_time = filters.clone();
    unscoped_time.start_ts = None;
    unscoped_time.end_ts = None;
    let rows_all = db.fetch_analysis_rows(&unscoped_time)?;

    let (start_ts, end_ts) = resolve_window(&rows_all, filters.start_ts, filters.end_ts);
    let span = (end_ts - start_ts).max(DAY);
    let cur = slice_rows(&rows_all, start_ts, end_ts);
    let prev = slice_rows(&rows_all, start_ts - span, start_ts - 1);

    let a = agg_metrics(&cur);
    let b = agg_metrics(&prev);

    let people: BTreeSet<&str> = cur.iter().map(|r| r.c_person.as_str()).collect();
    let proj_names: BTreeSet<&str> = cur.iter().map(|r| r.c_project.as_str()).collect();

    let kpis = json!({
        "cost_usd": delta_kpi(&a["cost_usd"], as_opt_f64(&a, "cost_usd"), as_opt_f64(&b, "cost_usd")),
        "net_loc": delta_kpi(&a["net_loc"], as_opt_f64(&a, "net_loc"), as_opt_f64(&b, "net_loc")),
        "cpe": delta_kpi(&a["cpe"], as_opt_f64(&a, "cpe"), as_opt_f64(&b, "cpe")),
        "tcer": delta_kpi(&a["tcer"], as_opt_f64(&a, "tcer"), as_opt_f64(&b, "tcer")),
        "total_tokens": delta_kpi(&a["total_tokens"], as_opt_f64(&a, "total_tokens"), as_opt_f64(&b, "total_tokens")),
        "sessions": delta_kpi(&a["sessions"], as_opt_f64(&a, "sessions"), as_opt_f64(&b, "sessions")),
    });

    let (saved_usd, uncached_cost_usd, actual_cost_usd, savings_pct) =
        counterfactual_cache_economics(&cur);

    let cache = json!({
        "chr": a["chr"],
        "cache_read_tokens": a["cache_read_tokens"],
        "cache_write_tokens": a["cache_write_tokens"],
        "input_tokens": a["input_tokens"],
        "output_tokens": a["output_tokens"],
        "total_tokens": a["total_tokens"],
        "saved_usd": saved_usd,
        "uncached_cost_usd": uncached_cost_usd,
        "actual_cost_usd": actual_cost_usd,
        "savings_pct": savings_pct,
    });

    let mut by_project: BTreeMap<String, Vec<UploadRow>> = BTreeMap::new();
    for r in &cur {
        by_project
            .entry(r.c_project.clone())
            .or_default()
            .push(r.clone());
    }

    let total_cost = as_opt_f64(&a, "cost_usd").unwrap_or(0.0);
    let mut projects_roi = Vec::with_capacity(by_project.len());
    for (name, grp) in by_project {
        let m = agg_metrics(&grp);
        let p_cost = as_opt_f64(&m, "cost_usd").unwrap_or(0.0);
        let cost_share = if total_cost != 0.0 {
            Some(round_n(p_cost / total_cost, 4))
        } else {
            None
        };
        projects_roi.push(json!({
            "project": name,
            "cost_usd": m["cost_usd"],
            "net_loc": m["net_loc"],
            "cpe": m["cpe"],
            "tcer": m["tcer"],
            "chr": m["chr"],
            "churn_ratio": m["churn_ratio"],
            "total_tokens": m["total_tokens"],
            "score": m["score"],
            "tier": m["tier"],
            "sessions": m["sessions"],
            "cost_share": cost_share,
        }));
    }
    projects_roi.sort_by(|x, y| {
        let cx = x.get("cost_usd").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let cy = y.get("cost_usd").and_then(|v| v.as_f64()).unwrap_or(0.0);
        cy.partial_cmp(&cx).unwrap_or(std::cmp::Ordering::Equal)
    });

    let trend = daily_rollup(
        &cur,
        &[
            "cost_usd",
            "net_loc",
            "cpe",
            "tcer",
            "sessions",
            "total_tokens",
            "chr",
        ],
    );

    let distributions = json!({
        "cost_usd": metric_quantiles(&cur, |r| r.cost_usd, 3),
        "net_loc": metric_quantiles(&cur, |r| r.net_loc.map(|v| v as f64), 0),
        "tcer": metric_quantiles(&cur, |r| r.tcer, 2),
        "cpe": metric_quantiles(
            &cur,
            |r| {
                r.cpe.or_else(|| {
                    let c = r.cost_usd?;
                    let n = r.net_loc?;
                    if n > 0 {
                        Some(c / ((n as f64) / 1000.0))
                    } else {
                        None
                    }
                })
            },
            2,
        ),
        "chr": metric_quantiles(&cur, |r| r.chr, 4),
    });

    Ok(json!({
        "window": {
            "start": start_ts,
            "end": end_ts,
            "span_days": span / DAY,
        },
        "kpis": kpis,
        "cache": cache,
        "projects": projects_roi,
        "trend": trend,
        "distributions": distributions,
        "coverage": {
            "people": people.len(),
            "projects": proj_names.len(),
            "sessions": a["sessions"],
        }
    }))
}

pub fn engineering(db: &Db, filters: &CommonFilters) -> rusqlite::Result<Value> {
    let mut unscoped_time = filters.clone();
    unscoped_time.start_ts = None;
    unscoped_time.end_ts = None;
    let rows_all = db.fetch_analysis_rows(&unscoped_time)?;

    let (start_ts, end_ts) = resolve_window(&rows_all, filters.start_ts, filters.end_ts);
    let span = (end_ts - start_ts).max(DAY);
    let cur = slice_rows(&rows_all, start_ts, end_ts);
    let prev = slice_rows(&rows_all, start_ts - span, start_ts - 1);

    let a = agg_metrics(&cur);
    let b = agg_metrics(&prev);

    let cur_people = cur
        .iter()
        .map(|r| r.c_person.as_str())
        .collect::<BTreeSet<_>>()
        .len();
    let prev_people = prev
        .iter()
        .map(|r| r.c_person.as_str())
        .collect::<BTreeSet<_>>()
        .len();

    let kpis = json!({
        "sessions": delta_kpi(&a["sessions"], as_opt_f64(&a, "sessions"), as_opt_f64(&b, "sessions")),
        "active_people": delta_kpi(&json!(cur_people), Some(cur_people as f64), Some(prev_people as f64)),
        "score": delta_kpi(&a["score"], as_opt_f64(&a, "score"), as_opt_f64(&b, "score")),
        "churn_ratio": delta_kpi(&a["churn_ratio"], as_opt_f64(&a, "churn_ratio"), as_opt_f64(&b, "churn_ratio")),
        "tool_error_rate": delta_kpi(&a["tool_error_rate"], as_opt_f64(&a, "tool_error_rate"), as_opt_f64(&b, "tool_error_rate")),
        "read_before_write": delta_kpi(&a["read_before_write"], as_opt_f64(&a, "read_before_write"), as_opt_f64(&b, "read_before_write")),
    });

    let quality_trend = daily_rollup(&cur, &["churn_ratio", "tool_error_rate", "score", "read_before_write"]);
    let adoption_trend = daily_rollup(&cur, &["sessions", "net_loc", "cost_usd"]);

    let people = matrix(&cur, |r| &r.c_person, "person");
    let projects_health = matrix(&cur, |r| &r.c_project, "project");

    let mut models_out: Vec<Value> = matrix(&cur, |r| &r.c_model, "model")
        .into_iter()
        .filter(|m| m.get("sessions").and_then(|v| v.as_i64()).unwrap_or(0) > 0)
        .map(|mut m| {
            let mid = m
                .get("model")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let disp = model_display(&mid);
            if let Some(obj) = m.as_object_mut() {
                obj.insert("display".into(), json!(disp));
            }
            m
        })
        .collect();

    models_out.sort_by(|x, y| {
        let tx = x.get("tcer").and_then(|v| v.as_f64());
        let ty = y.get("tcer").and_then(|v| v.as_f64());
        match (tx, ty) {
            (Some(a_), Some(b_)) => b_.partial_cmp(&a_).unwrap_or(std::cmp::Ordering::Equal),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        }
    });

    let weak = weak_spots(&people, &projects_health, &a);
    let distributions = json!({
        "tcer": metric_quantiles(&cur, |r| r.tcer, 2),
        "churn_ratio": metric_quantiles(&cur, |r| r.churn_ratio, 4),
        "tool_error_rate": metric_quantiles(&cur, |r| r.tool_error_rate, 4),
        "read_before_write": metric_quantiles(&cur, |r| r.read_before_write, 4),
        "chr": metric_quantiles(&cur, |r| r.chr, 4),
    });

    Ok(json!({
        "window": {
            "start": start_ts,
            "end": end_ts,
            "span_days": span / DAY,
        },
        "kpis": kpis,
        "quality_trend": quality_trend,
        "adoption_trend": adoption_trend,
        "people": people,
        "projects": projects_health,
        "models": models_out,
        "weak_spots": weak,
        "distributions": distributions,
    }))
}

pub fn matrix<F>(rows: &[UploadRow], key_fn: F, label_field: &str) -> Vec<Value>
where
    F: Fn(&UploadRow) -> &str,
{
    let mut groups: BTreeMap<String, Vec<UploadRow>> = BTreeMap::new();
    for r in rows {
        let k_raw = key_fn(r);
        let k = if k_raw.is_empty() { "未标注" } else { k_raw };
        groups.entry(k.to_string()).or_default().push(r.clone());
    }
    let mut out = Vec::with_capacity(groups.len());
    for (name, grp) in groups {
        let m = agg_metrics(&grp);
        let mut obj = Map::new();
        obj.insert(label_field.to_string(), json!(name));
        for k in [
            "sessions",
            "total_tokens",
            "score",
            "tier",
            "tcer",
            "cpe",
            "net_loc",
            "cost_usd",
            "chr",
            "churn_ratio",
            "tool_error_rate",
            "read_before_write",
        ] {
            obj.insert(k.to_string(), m.get(k).cloned().unwrap_or(Value::Null));
        }
        out.push(Value::Object(obj));
    }

    // Sort worst-score first for triage (`None` last)
    out.sort_by(|a, b| {
        let sa = a.get("score").and_then(|v| v.as_f64());
        let sb = b.get("score").and_then(|v| v.as_f64());
        match (sa, sb) {
            (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        }
    });
    out
}

fn weak_spots(people: &[Value], projects: &[Value], team: &Value) -> Vec<Value> {
    let mut flags = Vec::new();
    let t_churn = as_opt_f64(team, "churn_ratio");
    let t_err = as_opt_f64(team, "tool_error_rate");

    let worst = |rows: &[Value],
                 field: &str,
                 team_val: Option<f64>,
                 kind: &str,
                 label_field: &str|
     -> Option<Value> {
        let tv = team_val?;
        let mut best_row: Option<(&Value, f64)> = None;
        for r in rows {
            if r.get("sessions").and_then(|v| v.as_i64()).unwrap_or(0) < MIN_SESSIONS_FOR_FLAG {
                continue;
            }
            let Some(val) = r.get(field).and_then(|v| v.as_f64()) else {
                continue;
            };
            if best_row.map_or(true, |(_, cur)| val > cur) {
                best_row = Some((r, val));
            }
        }
        let (w, v) = best_row?;
        if v <= tv * 1.2 {
            return None;
        }
        Some(json!({
            "kind": kind,
            "subject": w.get(label_field).cloned().unwrap_or(Value::Null),
            "field": field,
            "value": v,
            "team": tv,
            "sessions": w.get("sessions").cloned().unwrap_or(Value::Null),
        }))
    };

    if let Some(f) = worst(people, "churn_ratio", t_churn, "person_churn", "person") {
        flags.push(f);
    }
    if let Some(f) = worst(people, "tool_error_rate", t_err, "person_error", "person") {
        flags.push(f);
    }
    if let Some(f) = worst(
        projects,
        "churn_ratio",
        t_churn,
        "project_churn",
        "project",
    ) {
        flags.push(f);
    }
    if let Some(f) = worst(
        projects,
        "tool_error_rate",
        t_err,
        "project_error",
        "project",
    ) {
        flags.push(f);
    }
    flags
}
