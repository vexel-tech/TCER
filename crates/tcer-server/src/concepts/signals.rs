//! S3 Signal layer — deterministic misread, substitution, subagent fidelity, and before/after intervention tests (`concepts/signals.py`).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde_json::{Value, json};
use tcer_core::parse_util::is_correction;
use tcer_core::pricing::{self, Rates};

use crate::analysis::DeterministicRng;
use crate::concepts::ingest::Item;
use crate::db::round_n;

pub const MISREAD_WINDOW: i64 = 3;
pub const BOOTSTRAP_SEED: u64 = 2026_0729;
pub const BOOTSTRAP_ITERS: usize = 1000;
pub const MIN_PRE_POST_USAGES: usize = 8;

#[derive(Debug, Clone)]
pub struct MisreadEvent {
    pub slug: String,
    pub usage_idx: usize,
    pub correction_idx: usize,
    pub user_turns_between: i64,
    pub ai_blocks_between: i64,
    pub cost_usd_est: Option<f64>,
    pub tokens_est: Option<i64>,
    pub cost_precision: &'static str,
    pub evidence: &'static str,
}

#[derive(Debug, Clone)]
pub struct SubstitutionEvent {
    pub from_slug: String,
    pub to_slug: String,
    pub user_idx: usize,
    pub ai_idx: usize,
}

#[derive(Debug, Clone)]
pub struct FidelityEvent {
    pub idx: usize,
    pub expected: Vec<String>,
    pub kept: Vec<String>,
}

struct PricedTurn {
    ut: Option<i64>,
    ts_ms: Option<i64>,
    cost: f64,
    tokens: i64,
}

fn norm_ts_ms(v: Option<&Value>) -> Option<i64> {
    let x = match v? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64))?,
        Value::String(s) => s.trim().parse::<i64>().ok()?,
        _ => return None,
    };
    Some(if x > 10_000_000_000 { x } else { x * 1000 })
}

fn val_i64_zero(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(0),
        _ => 0,
    }
}

fn price_turn_stats(turn_stats: Option<&[Value]>, session_cost: Option<f64>) -> Vec<PricedTurn> {
    let Some(list) = turn_stats.filter(|l| !l.is_empty()) else {
        return Vec::new();
    };
    let mut rate_cache: HashMap<String, Rates> = HashMap::new();
    let mut priced = Vec::with_capacity(list.len());

    for raw in list {
        let Some(obj) = raw.as_object() else {
            continue;
        };
        let inp = if obj.contains_key("in") {
            val_i64_zero(obj.get("in"))
        } else {
            val_i64_zero(obj.get("input_tokens"))
        };
        let cw = if obj.contains_key("cw") {
            val_i64_zero(obj.get("cw"))
        } else {
            val_i64_zero(obj.get("cache_write"))
        };
        let cr = if obj.contains_key("cr") {
            val_i64_zero(obj.get("cr"))
        } else {
            val_i64_zero(obj.get("cache_read"))
        };
        let out = if obj.contains_key("out") {
            val_i64_zero(obj.get("out"))
        } else {
            val_i64_zero(obj.get("output_tokens"))
        };
        let tok = inp + cw + cr + out;
        let model = obj
            .get("m")
            .or_else(|| obj.get("model"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let r = *rate_cache.entry(model.to_string()).or_insert_with(|| {
            if model.is_empty() {
                pricing::default_pricing()
            } else {
                pricing::resolve(Some(model))
            }
        });
        let cost = ((inp as f64) * r.input
            + (cw as f64) * r.cache_write
            + (cr as f64) * r.cache_read
            + (out as f64) * r.output)
            / 1_000_000.0;

        let ut_val = obj.get("ut").or_else(|| obj.get("user_turn"));
        let ut = match ut_val {
            Some(Value::Number(n)) => n.as_i64(),
            _ => None,
        };
        priced.push(PricedTurn {
            ut,
            ts_ms: norm_ts_ms(obj.get("ts")),
            cost,
            tokens: tok,
        });
    }

    let total_raw: f64 = priced.iter().map(|p| p.cost).sum();
    if let Some(sc) = session_cost {
        if sc > 0.0 && total_raw > 0.0 {
            let alpha = sc / total_raw;
            for p in &mut priced {
                p.cost *= alpha;
            }
        }
    }
    priced
}

fn interval_cost(
    u: &Item,
    v: &Item,
    ai_between: i64,
    ai_total: i64,
    priced_turns: &[PricedTurn],
    session_cost: Option<f64>,
    session_tokens: Option<i64>,
) -> (Option<f64>, Option<i64>, &'static str) {
    if !priced_turns.is_empty() {
        if priced_turns.iter().any(|p| p.ut.is_some()) {
            // Item.user_turn is 0-based; TurnStat.user_turn is 1-based.
            let lo = u.user_turn + 1;
            let hi = v.user_turn;
            let matched: Vec<&PricedTurn> = priced_turns
                .iter()
                .filter(|p| p.ut.is_some_and(|ut| ut >= lo && ut <= hi))
                .collect();
            if !matched.is_empty() {
                let c_sum: f64 = matched.iter().map(|p| p.cost).sum();
                let t_sum: i64 = matched.iter().map(|p| p.tokens).sum();
                return (Some(round_n(c_sum, 6)), Some(t_sum), "exact_turn");
            }
        }
        if let (Some(u_ts), Some(v_ts)) = (u.ts, v.ts) {
            if u_ts <= v_ts {
                let lo_ms = u_ts * 1000;
                let hi_ms = v_ts * 1000 + 999;
                let matched: Vec<&PricedTurn> = priced_turns
                    .iter()
                    .filter(|p| p.ts_ms.is_some_and(|t| t >= lo_ms && t <= hi_ms))
                    .collect();
                if !matched.is_empty() {
                    let c_sum: f64 = matched.iter().map(|p| p.cost).sum();
                    let t_sum: i64 = matched.iter().map(|p| p.tokens).sum();
                    return (Some(round_n(c_sum, 6)), Some(t_sum), "exact_ts");
                }
            }
        }
    }

    if let Some(sc) = session_cost {
        let share = if ai_total > 0 {
            (ai_between as f64) / (ai_total as f64)
        } else {
            0.0
        };
        let tok_est = session_tokens.map(|st| ((st as f64) * share) as i64);
        return (Some(round_n(sc * share, 6)), tok_est, "block_share_est");
    }

    (None, None, "unavailable")
}

pub fn misread_events(
    items: &[Item],
    hits: &HashMap<usize, BTreeSet<String>>,
    session_cost: Option<f64>,
    session_tokens: Option<i64>,
    turn_stats: Option<&[Value]>,
) -> Vec<MisreadEvent> {
    let mut user_by_turn: BTreeMap<i64, Vec<usize>> = BTreeMap::new();
    for (i, it) in items.iter().enumerate() {
        if it.kind == "user" {
            user_by_turn.entry(it.user_turn).or_default().push(i);
        }
    }

    let ai_total = items
        .iter()
        .filter(|it| matches!(it.kind.as_str(), "assistant" | "edit" | "subagent_prompt"))
        .count() as i64;
    let priced_turns = price_turn_stats(turn_stats, session_cost);
    let mut events = Vec::new();

    for (vi, v) in items.iter().enumerate() {
        if v.kind != "user" || !is_correction(&v.text) {
            continue;
        }
        if user_by_turn
            .get(&v.user_turn)
            .and_then(|idxs| idxs.first())
            .copied()
            != Some(vi)
        {
            continue;
        }
        let empty_set = BTreeSet::new();
        let v_slugs = hits.get(&vi).unwrap_or(&empty_set);
        let mut claimed: HashSet<String> = HashSet::new();

        for back in 1..=MISREAD_WINDOW {
            let t = v.user_turn - back;
            if t < 0 {
                break;
            }
            let Some(u_idxs) = user_by_turn.get(&t) else {
                continue;
            };
            for &ui in u_idxs.iter().rev() {
                let Some(u_slugs) = hits.get(&ui) else {
                    continue;
                };
                for slug in u_slugs {
                    if claimed.contains(slug) {
                        continue;
                    }
                    let between = &items[ui + 1..vi];
                    let edited = between.iter().any(|it| it.kind == "edit");
                    let evidence = if v_slugs.contains(slug) {
                        "rementioned"
                    } else if back == 1 && edited {
                        "edited"
                    } else {
                        continue;
                    };
                    claimed.insert(slug.clone());
                    let ai_between = between
                        .iter()
                        .filter(|it| {
                            matches!(it.kind.as_str(), "assistant" | "edit" | "subagent_prompt")
                        })
                        .count() as i64;
                    let (c_est, t_est, prec) = interval_cost(
                        &items[ui],
                        v,
                        ai_between,
                        ai_total,
                        &priced_turns,
                        session_cost,
                        session_tokens,
                    );
                    events.push(MisreadEvent {
                        slug: slug.clone(),
                        usage_idx: ui,
                        correction_idx: vi,
                        user_turns_between: back,
                        ai_blocks_between: ai_between,
                        cost_usd_est: c_est,
                        tokens_est: t_est,
                        cost_precision: prec,
                        evidence,
                    });
                }
            }
        }
    }
    events
}

pub fn compare_before_after(
    pre_sessions: &[(usize, usize)],
    post_sessions: &[(usize, usize)],
    n_persons: usize,
    min_usages: usize,
    min_persons: usize,
    iters: usize,
    seed: u64,
) -> Value {
    let u_pre: usize = pre_sessions.iter().map(|(u, _)| *u).sum();
    let m_pre: usize = pre_sessions.iter().map(|(_, m)| *m).sum();
    let u_post: usize = post_sessions.iter().map(|(u, _)| *u).sum();
    let m_post: usize = post_sessions.iter().map(|(_, m)| *m).sum();

    let r_pre = if u_pre > 0 {
        Some(round_n((m_pre as f64) / (u_pre as f64), 4))
    } else {
        None
    };
    let r_post = if u_post > 0 {
        Some(round_n((m_post as f64) / (u_post as f64), 4))
    } else {
        None
    };
    let delta = match (r_pre, r_post) {
        (Some(pre), Some(post)) => Some(round_n(post - pre, 4)),
        _ => None,
    };

    if n_persons < min_persons
        || u_pre < min_usages
        || u_post < min_usages
        || pre_sessions.len() < 2
        || post_sessions.len() < 2
    {
        return json!({
            "n_persons": n_persons,
            "pre_sessions": pre_sessions.len(),
            "post_sessions": post_sessions.len(),
            "pre_uses": u_pre,
            "pre_misreads": m_pre,
            "pre_rate": r_pre,
            "post_uses": u_post,
            "post_misreads": m_post,
            "post_rate": r_post,
            "delta": delta,
            "ci_low": null,
            "ci_high": null,
            "verdict": "insufficient",
        });
    }

    let mut rng = DeterministicRng::new(seed);
    let n1 = pre_sessions.len();
    let n2 = post_sessions.len();
    let mut diffs = Vec::with_capacity(iters);

    for _ in 0..iters {
        let mut u1 = 0usize;
        let mut m1 = 0usize;
        for _ in 0..n1 {
            let (u, m) = pre_sessions[rng.randrange(n1)];
            u1 += u;
            m1 += m;
        }
        let mut u2 = 0usize;
        let mut m2 = 0usize;
        for _ in 0..n2 {
            let (u, m) = post_sessions[rng.randrange(n2)];
            u2 += u;
            m2 += m;
        }
        if u1 > 0 && u2 > 0 {
            diffs.push((m2 as f64) / (u2 as f64) - (m1 as f64) / (u1 as f64));
        }
    }

    if diffs.is_empty() {
        return json!({
            "n_persons": n_persons,
            "pre_sessions": n1,
            "post_sessions": n2,
            "pre_uses": u_pre,
            "pre_misreads": m_pre,
            "pre_rate": r_pre,
            "post_uses": u_post,
            "post_misreads": m_post,
            "post_rate": r_post,
            "delta": delta,
            "ci_low": null,
            "ci_high": null,
            "verdict": "insufficient",
        });
    }

    diffs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let lo_idx = ((0.025 * (diffs.len() as f64)) as usize).min(diffs.len() - 1);
    let hi_idx = ((0.975 * (diffs.len() as f64)) as usize).min(diffs.len() - 1);
    let ci_lo = round_n(diffs[lo_idx], 4);
    let ci_hi = round_n(diffs[hi_idx], 4);
    let verdict = if ci_hi < 0.0 {
        "improved"
    } else if ci_lo > 0.0 {
        "regressed"
    } else {
        "inconclusive"
    };

    json!({
        "n_persons": n_persons,
        "pre_sessions": n1,
        "post_sessions": n2,
        "pre_uses": u_pre,
        "pre_misreads": m_pre,
        "pre_rate": r_pre,
        "post_uses": u_post,
        "post_misreads": m_post,
        "post_rate": r_post,
        "delta": delta,
        "ci_low": ci_lo,
        "ci_high": ci_hi,
        "verdict": verdict,
    })
}

pub fn substitution_events(
    items: &[Item],
    hits: &HashMap<usize, BTreeSet<String>>,
) -> Vec<SubstitutionEvent> {
    let mut turns: BTreeMap<i64, (Vec<usize>, Vec<usize>)> = BTreeMap::new();
    for (i, it) in items.iter().enumerate() {
        if it.user_turn < 0 {
            continue;
        }
        let entry = turns.entry(it.user_turn).or_default();
        if it.kind == "user" {
            entry.0.push(i);
        } else if it.kind == "assistant" {
            entry.1.push(i);
        }
    }

    let mut out = Vec::new();
    for (_t, (u_idxs, ai_idxs)) in turns {
        if u_idxs.is_empty() || ai_idxs.is_empty() {
            continue;
        }
        let mut user_slugs = BTreeSet::new();
        for &ui in &u_idxs {
            if let Some(s) = hits.get(&ui) {
                user_slugs.extend(s.iter().cloned());
            }
        }
        if user_slugs.is_empty() {
            continue;
        }
        let mut ai_slugs = BTreeSet::new();
        for &ai in &ai_idxs {
            if let Some(s) = hits.get(&ai) {
                ai_slugs.extend(s.iter().cloned());
            }
        }
        let dropped: Vec<&String> = user_slugs.difference(&ai_slugs).collect();
        let introduced: Vec<&String> = ai_slugs.difference(&user_slugs).collect();
        if dropped.len() != 1 || introduced.len() != 1 {
            continue;
        }
        let frm = dropped[0].clone();
        let to = introduced[0].clone();
        let ai_idx = ai_idxs
            .iter()
            .copied()
            .find(|ai| hits.get(ai).is_some_and(|s| s.contains(&to)))
            .unwrap_or(ai_idxs[0]);
        out.push(SubstitutionEvent {
            from_slug: frm,
            to_slug: to,
            user_idx: u_idxs[0],
            ai_idx,
        });
    }
    out
}

pub fn fidelity_events(
    items: &[Item],
    hits: &HashMap<usize, BTreeSet<String>>,
) -> Vec<FidelityEvent> {
    let mut out = Vec::new();
    for (i, it) in items.iter().enumerate() {
        if it.kind != "subagent_prompt" {
            continue;
        }
        let mut expected = BTreeSet::new();
        for j in 0..i {
            let u = &items[j];
            if u.kind == "user" && u.user_turn >= it.user_turn - 1 && u.user_turn <= it.user_turn {
                if let Some(s) = hits.get(&j) {
                    expected.extend(s.iter().cloned());
                }
            }
        }
        if expected.is_empty() {
            continue;
        }
        let kept: Vec<String> = match hits.get(&i) {
            Some(s) => expected.intersection(s).cloned().collect(),
            None => Vec::new(),
        };
        out.push(FidelityEvent {
            idx: i,
            expected: expected.into_iter().collect(),
            kept,
        });
    }
    out
}
