//! Project view — executive AI adoption vs. ROI board.
//!
//! 1:1 port of `server/backend/projectview.py`.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use tcer_core::metrics::tcer_baseline;

use crate::db::{
    CommonFilters, Db, UploadRow, agg_metrics, canonical_model, model_display, round_n,
};
use crate::personas::{resolve_window, slice_rows};

const LOC_PER_HOUR: f64 = 18.0;

fn primary_model(
    rows: &[UploadRow],
    model_amap: &BTreeMap<String, String>,
) -> Option<(String, String)> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for r in rows {
        if let Some(m) = r.model.as_deref().filter(|s| !s.is_empty()) {
            *counts.entry(m).or_insert(0) += 1;
        }
    }
    let (&raw, _) = counts.iter().max_by_key(|(_, n)| *n)?;
    let canon = canonical_model(Some(raw), model_amap);
    let disp = model_display(&canon);
    Some((canon, disp))
}

fn dominant_stack(rows: &[UploadRow]) -> Option<String> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for r in rows {
        let Ok(raw) = serde_json::from_str::<Value>(&r.raw_json) else {
            continue;
        };
        let langs = raw.get("languages").or_else(|| raw.get("tech_stack"));
        match langs {
            Some(Value::String(s)) if !s.trim().is_empty() => {
                *counts.entry(s.trim().to_string()).or_insert(0) += 1;
            }
            Some(Value::Array(arr)) => {
                for item in arr {
                    if let Some(s) = item.as_str().map(str::trim).filter(|x| !x.is_empty()) {
                        *counts.entry(s.to_string()).or_insert(0) += 1;
                    }
                }
            }
            _ => {}
        }
    }
    if counts.is_empty() {
        return None;
    }
    let mut vec: Vec<(String, usize)> = counts.into_iter().collect();
    vec.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let top: Vec<String> = vec.into_iter().take(2).map(|(k, _)| k).collect();
    Some(top.join(", "))
}

fn project_metrics(
    name: &str,
    rows: &[UploadRow],
    tcer_base: f64,
    model_amap: &BTreeMap<String, String>,
) -> Value {
    let m = agg_metrics(rows);
    let tcer = m.get("tcer").and_then(|v| v.as_f64());
    let roi = tcer
        .filter(|&t| t != 0.0 && tcer_base > 0.0)
        .map(|t| round_n(t / tcer_base, 2));
    let penetration = m.get("read_before_write").and_then(|v| v.as_f64());
    let churn = m.get("churn_ratio").and_then(|v| v.as_f64());
    let acceptance = churn.map(|c| round_n(1.0 - c, 4));
    let net = m.get("net_loc").and_then(|v| v.as_i64()).unwrap_or(0);
    let dur_min: f64 = rows
        .iter()
        .filter_map(|r| r.session_duration_minutes)
        .sum();
    let ai_hours = dur_min / 60.0;
    let hours_saved = if net != 0 {
        Some(round_n((net as f64) / LOC_PER_HOUR - ai_hours, 0))
    } else {
        None
    };
    let pm = primary_model(rows, model_amap);

    json!({
        "project": name,
        "stack": dominant_stack(rows),
        "penetration": penetration,
        "acceptance": acceptance,
        "hours_saved": hours_saved,
        "roi": roi,
        "primary_model": pm.as_ref().map(|(_, disp)| disp.as_str()),
        "primary_raw_model": pm.as_ref().map(|(canon, _)| canon.as_str()),
        "net_loc": net,
        "cost_usd": m["cost_usd"],
        "tcer": tcer,
        "chr": m["chr"],
        "score": m["score"],
        "tier": m["tier"],
        "sessions": m["sessions"],
        "total_tokens": m["total_tokens"],
        "churn_ratio": churn,
    })
}

fn stddev(vals: &[f64]) -> f64 {
    if vals.len() < 2 {
        return 0.0;
    }
    let mean = vals.iter().sum::<f64>() / (vals.len() as f64);
    let var = vals.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (vals.len() as f64);
    var.sqrt()
}

pub fn project_board(db: &Db, filters: &CommonFilters) -> rusqlite::Result<Value> {
    let mut unscoped_time = filters.clone();
    unscoped_time.start_ts = None;
    unscoped_time.end_ts = None;
    let rows_all = db.fetch_analysis_rows(&unscoped_time)?;
    let model_amap = db.get_aliases("model").unwrap_or_default();

    let tcer_base = {
        let b = tcer_baseline();
        if b > 0.0 { b } else { 26.22 }
    };

    let (start_ts, end_ts) = resolve_window(&rows_all, filters.start_ts, filters.end_ts);
    let cur = slice_rows(&rows_all, start_ts, end_ts);
    let prev = slice_rows(
        &rows_all,
        start_ts - (end_ts - start_ts) - 1,
        start_ts - 1,
    );

    let mut by_proj: BTreeMap<String, Vec<UploadRow>> = BTreeMap::new();
    for r in &cur {
        by_proj
            .entry(r.c_project.clone())
            .or_default()
            .push(r.clone());
    }

    let mut projs: Vec<Value> = by_proj
        .iter()
        .map(|(n, rs)| project_metrics(n, rs, tcer_base, &model_amap))
        .collect();
    projs.sort_by(|a, b| {
        let ra = a.get("roi").and_then(|v| v.as_f64());
        let rb = b.get("roi").and_then(|v| v.as_f64());
        match (ra, rb) {
            (Some(x), Some(y)) => y.partial_cmp(&x).unwrap_or(std::cmp::Ordering::Equal),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        }
    });

    let n_proj = projs.len();
    let prev_projs: BTreeSet<&str> = prev.iter().map(|r| r.c_project.as_str()).collect();
    let new_active = by_proj
        .keys()
        .filter(|k| !prev_projs.contains(k.as_str()))
        .count();

    let pen_vals: Vec<f64> = projs
        .iter()
        .filter_map(|p| p.get("penetration").and_then(|v| v.as_f64()))
        .collect();
    let mean_pen = if !pen_vals.is_empty() {
        Some(pen_vals.iter().sum::<f64>() / (pen_vals.len() as f64))
    } else {
        None
    };

    let mut by_prev_proj: BTreeMap<String, Vec<UploadRow>> = BTreeMap::new();
    for r in &prev {
        by_prev_proj
            .entry(r.c_project.clone())
            .or_default()
            .push(r.clone());
    }
    let prev_pen: Vec<f64> = by_prev_proj
        .iter()
        .filter_map(|(n, rs)| {
            project_metrics(n, rs, tcer_base, &model_amap)
                .get("penetration")
                .and_then(|v| v.as_f64())
        })
        .collect();
    let prev_mean_pen = if !prev_pen.is_empty() {
        Some(prev_pen.iter().sum::<f64>() / (prev_pen.len() as f64))
    } else {
        None
    };

    let roi_vals: Vec<f64> = projs
        .iter()
        .filter_map(|p| p.get("roi").and_then(|v| v.as_f64()))
        .collect();
    let blended_roi = if !roi_vals.is_empty() {
        Some(round_n(
            roi_vals.iter().sum::<f64>() / (roi_vals.len() as f64),
            1,
        ))
    } else {
        None
    };
    let roi_sd = stddev(&roi_vals);
    let roi_mean = if !roi_vals.is_empty() {
        roi_vals.iter().sum::<f64>() / (roi_vals.len() as f64)
    } else {
        0.0
    };
    let variance_pct = if roi_mean != 0.0 {
        Some(round_n((roi_sd / roi_mean) * 100.0, 0))
    } else {
        None
    };

    let mut outliers = Vec::new();
    for p in &projs {
        let Some(r_val) = p.get("roi").and_then(|v| v.as_f64()) else {
            continue;
        };
        if roi_sd == 0.0 {
            continue;
        }
        let z = (r_val - roi_mean) / roi_sd;
        if z.abs() >= 1.5 {
            let over = z > 0.0;
            let mut reason = Vec::new();
            if let Some(pen) = p.get("penetration").and_then(|v| v.as_f64()) {
                reason.push(format!("渗透率 {:.0}%", pen * 100.0));
            }
            if let Some(acc) = p.get("acceptance").and_then(|v| v.as_f64()) {
                let prefix = if over { "采纳率高" } else { "采纳率低" };
                reason.push(format!("{prefix} {:.0}%", acc * 100.0));
            }
            outliers.push(json!({
                "project": p["project"],
                "roi": r_val,
                "z": round_n(z, 2),
                "over": over,
                "reason": reason.join("，"),
            }));
        }
    }
    outliers.sort_by(|a, b| {
        let za = a.get("z").and_then(|v| v.as_f64()).unwrap_or(0.0).abs();
        let zb = b.get("z").and_then(|v| v.as_f64()).unwrap_or(0.0).abs();
        zb.partial_cmp(&za).unwrap_or(std::cmp::Ordering::Equal)
    });
    outliers.truncate(4);

    let pen_mom = match (mean_pen, prev_mean_pen) {
        (Some(cur_p), Some(prev_p)) if cur_p != 0.0 && prev_p != 0.0 => {
            Some(round_n((cur_p - prev_p) / prev_p, 4))
        }
        _ => None,
    };

    Ok(json!({
        "window": {
            "start": start_ts,
            "end": end_ts,
        },
        "kpis": {
            "total_projects": n_proj,
            "new_active": new_active,
            "mean_penetration": mean_pen,
            "penetration_mom": pen_mom,
            "blended_roi": blended_roi,
            "efficiency_variance": variance_pct,
        },
        "projects": projs,
        "outliers": outliers,
        "baseline_tcer": round_n(tcer_base, 2),
    }))
}
