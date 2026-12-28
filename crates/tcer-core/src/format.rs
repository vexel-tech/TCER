//! Pure value formatters shared by GUI, HTML report, and export layers.
//!
//! Ported 1:1 from `tcer/core/format.py`.

use crate::models::TokenUsage;
use crate::pricing;
use chrono::{DateTime, Local, TimeZone};

pub const FMT_DATE: &str = "%Y-%m-%d";
pub const FMT_MINUTE: &str = "%Y-%m-%d %H:%M";
pub const FMT_SECOND: &str = "%Y-%m-%d %H:%M:%S";
pub const FMT_SHORT_MINUTE: &str = "%m-%d %H:%M";
pub const FMT_SHORT_SECOND: &str = "%m-%d %H:%M:%S";

pub fn fmt_int(x: Option<i64>) -> String {
    let Some(v) = x else {
        return "-".to_string();
    };
    format_thousands(v)
}

fn format_thousands(v: i64) -> String {
    let neg = v < 0;
    let digits = v.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    if neg {
        out.push('-');
    }
    let rem = digits.len() % 3;
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (i % 3 == rem) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub fn fmt_approx_cn(x: Option<f64>) -> Option<String> {
    let v = x?;
    if v < 1e4 {
        return None;
    }
    if v >= 1e7 {
        Some(format!("≈ {:.2}亿", v / 1e8))
    } else {
        Some(format!("≈ {:.0}万", v / 1e4))
    }
}

pub fn fmt_pct(x: Option<f64>) -> String {
    match x {
        Some(v) => format!("{:.1}%", v * 100.0),
        None => "-".to_string(),
    }
}

/// Format a float using a Python-compatible pattern string like `"0.00"` or `"0.0"`.
pub fn fmt_float(x: Option<f64>, p: &str) -> String {
    let Some(v) = x else {
        return "-".to_string();
    };
    let (w_str, prec_str) = match p.split_once('.') {
        Some((w, pr)) => (w, pr),
        None => (p, ""),
    };
    let width = if w_str.is_empty() {
        0usize
    } else {
        w_str.parse::<usize>().unwrap_or(0)
    };
    let prec = prec_str.len();
    format!("{v:width$.prec$}")
}

pub fn fmt_money(x: Option<f64>) -> String {
    match x {
        Some(v) => format!("${v:.4}"),
        None => "-".to_string(),
    }
}

/// Epoch-milliseconds -> local-time string. `"-"` on `None` / non-positive / out-of-range.
pub fn fmt_dt(ms: Option<i64>, fmt: &str) -> String {
    fmt_dt_in(ms, fmt, &Local)
}

pub(crate) fn fmt_dt_in<T: TimeZone>(ms: Option<i64>, fmt: &str, zone: &T) -> String
where
    T::Offset: std::fmt::Display,
{
    let Some(v) = ms else {
        return "-".to_string();
    };
    if v <= 0 {
        return "-".to_string();
    }
    let Some(utc) = DateTime::from_timestamp_millis(v) else {
        return "-".to_string();
    };
    utc.with_timezone(zone).format(fmt).to_string()
}

pub fn fmt_duration_ms(ms: Option<i64>, short: bool) -> String {
    let Some(v) = ms else {
        return "-".to_string();
    };
    if v <= 0 {
        return "-".to_string();
    }
    let vf = v as f64;
    if short {
        if v < 1000 {
            "<1s".to_string()
        } else if v < 60_000 {
            format!("{:.1}s", vf / 1000.0)
        } else if v < 3_600_000 {
            format!("{:.0}m", vf / 60_000.0)
        } else {
            format!("{:.1}h", vf / 3_600_000.0)
        }
    } else {
        let minutes = vf / 60_000.0;
        if minutes < 60.0 {
            format!("{:.0} 分钟", minutes)
        } else {
            format!("{:.1} 小时", minutes / 60.0)
        }
    }
}

pub fn fmt_now(fmt: &str) -> String {
    Local::now().format(fmt).to_string()
}

/// Friendly comma-joined model list sorted by raw model id, capped at `max_n` with trailing `…`.
pub fn models_label(u: &TokenUsage, max_n: usize) -> String {
    let is_skip = |m: &str| m.is_empty() || m == "<synthetic>";
    let active_models: Vec<&str> = u
        .per_model
        .iter()
        .filter(|(m, mu)| !is_skip(m) && mu.total_any() > 0)
        .map(|(m, _)| m.as_str())
        .collect();

    // `BTreeMap` and `BTreeSet` iterate in sorted key order automatically.
    let raw_ids: Vec<&str> = if !active_models.is_empty() {
        active_models
    } else {
        u.models
            .iter()
            .filter(|m| !is_skip(m))
            .map(|m| m.as_str())
            .collect()
    };

    if raw_ids.is_empty() {
        return "-".to_string();
    }

    let labels: Vec<String> = raw_ids
        .into_iter()
        .map(|m| pricing::label(Some(m)))
        .collect();

    if labels.len() > max_n {
        format!("{}, …", labels[..max_n].join(", "))
    } else {
        labels.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_formatters_match_python_contract() {
        assert_eq!(fmt_int(None), "-");
        assert_eq!(fmt_int(Some(0)), "0");
        assert_eq!(fmt_int(Some(41_041_696)), "41,041,696");
        assert_eq!(fmt_int(Some(-12345)), "-12,345");

        assert_eq!(fmt_duration_ms(None, true), "-");
        assert_eq!(fmt_duration_ms(Some(0), true), "-");
        assert_eq!(fmt_duration_ms(Some(500), true), "<1s");
        assert_eq!(fmt_duration_ms(Some(4300), true), "4.3s");
        assert_eq!(fmt_duration_ms(Some(720_000), true), "12m");
        assert_eq!(fmt_duration_ms(Some(7_200_000), true), "2.0h");

        assert_eq!(fmt_duration_ms(None, false), "-");
        assert_eq!(fmt_duration_ms(Some(0), false), "-");
        assert_eq!(fmt_duration_ms(Some(38 * 60_000), false), "38 分钟");
        assert_eq!(
            fmt_duration_ms(Some((2.4 * 3_600_000.0) as i64), false),
            "2.4 小时"
        );

        assert_eq!(fmt_dt(None, FMT_MINUTE), "-");
        assert_eq!(fmt_dt(Some(0), FMT_MINUTE), "-");

        assert_eq!(fmt_approx_cn(Some(41_041_696.0)).as_deref(), Some("≈ 0.41亿"));
        assert_eq!(fmt_approx_cn(Some(200_000_000.0)).as_deref(), Some("≈ 2.00亿"));
        assert_eq!(fmt_approx_cn(Some(150_000.0)).as_deref(), Some("≈ 15万"));
        assert_eq!(fmt_approx_cn(Some(9_999_999.0)).as_deref(), Some("≈ 1000万"));
        assert_eq!(fmt_approx_cn(Some(9999.0)), None);
        assert_eq!(fmt_approx_cn(None), None);
    }
}
