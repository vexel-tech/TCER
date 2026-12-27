//! Per-model token pricing loaded from `config/model_pricing.json`.
//!
//! Ported 1:1 from `tcer/core/pricing.py` (4-level global priority matcher:
//! exact -> normalized exact -> forward prefix -> reverse prefix).

use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

const RAW_PRICING_JSON: &str = include_str!("../config/model_pricing.json");

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rates {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
}

#[derive(Debug, Clone)]
struct ModelEntry {
    key: String,
    rates: Rates,
    display_name: String,
    vendor: Option<String>,
    note: Option<String>,
}

struct PricingTable {
    default_rates: Rates,
    /// Ordered entries matching exact insertion order in `model_pricing.json`.
    entries: Vec<ModelEntry>,
    /// Exact key -> index into `entries`.
    exact_index: HashMap<String, usize>,
    /// Unambiguous normalized key -> index into `entries`.
    norm_index: HashMap<String, usize>,
}

static VERSION_P_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(\d)p(\d)").unwrap());
static VERSION_DASH_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(\d)-(\d)").unwrap());
static NAMESPACE_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)^(?:(?:us|eu|apac|global|jp|au|ca|us-gov)\.)?(?:anthropic|amazon|meta|mistral|cohere|ai21|deepseek|qwen|openai|google|bedrock|vertex)\.",
    )
    .unwrap()
});

const MODE_SUFFIXES: &[&str] = &["-thinking", "-reasoner", "-think"];
const SKIP_UNMATCHED: &[&str] = &["", "<synthetic>"];

fn parse_rates(v: &Value) -> Rates {
    let f = |k: &str| v.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0);
    Rates {
        input: f("input"),
        output: f("output"),
        cache_read: f("cache_read"),
        cache_write: f("cache_write"),
    }
}

/// Aggressive normalization for fallback matching (`5p2` -> `5.2`, `5-6` -> `5.6`, drop `-`/`_`).
/// Note: in Python two sequential `re.sub(r"(\d)-(\d)", ...)` calls run once across non-overlapping
/// matches (e.g. `swe-2-1` -> `swe-2.1`, `1-2-3` -> `1.2-3` then `-` stripped -> `1.23`).
fn aggressive_normalize(s: &str) -> String {
    let low = s.to_lowercase();
    let step1 = VERSION_P_RE.replace_all(&low, "$1.$2");
    let step2 = VERSION_DASH_RE.replace_all(&step1, "$1.$2");
    step2.replace(['-', '_'], "")
}

static TABLE: Lazy<PricingTable> = Lazy::new(|| {
    let root: Value = serde_json::from_str(RAW_PRICING_JSON).expect("valid model_pricing.json");
    let default_rates = parse_rates(&root["default"]);
    let models_obj = root["models"]
        .as_object()
        .expect("models object in model_pricing.json");

    let mut entries = Vec::with_capacity(models_obj.len());
    let mut exact_index = HashMap::with_capacity(models_obj.len());
    let mut norm_buckets: HashMap<String, Vec<usize>> = HashMap::new();

    for (k, v) in models_obj {
        let idx = entries.len();
        let rates = parse_rates(v);
        let display_name = v
            .get("display_name")
            .and_then(|x| x.as_str())
            .unwrap_or(k.as_str())
            .to_string();
        let vendor = v
            .get("vendor")
            .and_then(|x| x.as_str())
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let note = v
            .get("_note")
            .and_then(|x| x.as_str())
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        entries.push(ModelEntry {
            key: k.clone(),
            rates,
            display_name,
            vendor,
            note,
        });
        exact_index.insert(k.clone(), idx);
        norm_buckets
            .entry(aggressive_normalize(k))
            .or_default()
            .push(idx);
    }

    let norm_index = norm_buckets
        .into_iter()
        .filter_map(|(n, idxs)| if idxs.len() == 1 { Some((n, idxs[0])) } else { None })
        .collect();

    PricingTable {
        default_rates,
        entries,
        exact_index,
        norm_index,
    }
});

fn strip_mode_suffix(model: &str) -> Option<&str> {
    let low = model.to_ascii_lowercase();
    for suf in MODE_SUFFIXES {
        if low.ends_with(suf) && model.len() > suf.len() {
            return Some(&model[..model.len() - suf.len()]);
        }
    }
    None
}

fn match_candidates(model: &str) -> Vec<String> {
    fn push_unique(out: &mut Vec<String>, seen: &mut HashSet<String>, s: &str) {
        if !s.is_empty() && seen.insert(s.to_string()) {
            out.push(s.to_string());
        }
    }

    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    push_unique(&mut out, &mut seen, model);
    if let Some((_, tail)) = model.rsplit_once('/') {
        push_unique(&mut out, &mut seen, tail);
    }

    let snapshot = out.clone();
    for base in &snapshot {
        if let Some(m) = NAMESPACE_RE.find(base) {
            push_unique(&mut out, &mut seen, &base[m.end()..]);
        }
    }

    let snapshot2 = out.clone();
    for base in &snapshot2 {
        if let Some(stripped) = strip_mode_suffix(base) {
            push_unique(&mut out, &mut seen, stripped);
        }
    }

    out
}

/// Check if `rest` after `prefix` is a valid suffix rather than a version continuation.
/// Matches Python `_prefix_boundary_ok(prefix, rest)`:
/// - `_SUFFIX_START = frozenset("-[:@_ /")`
/// - `_VERSION_CONT = re.compile(r"[-_]\d{1,2}(?!\d)")`
fn prefix_boundary_ok(prefix: &str, rest: &str) -> bool {
    if rest.is_empty() {
        return true;
    }
    let first = rest.chars().next().unwrap();
    if !matches!(first, '-' | '.' | '[' | ':' | '@' | '_' | ' ' | '/') {
        return false;
    }
    let prefix_ends_digit = prefix
        .chars()
        .last()
        .map(|c| c.is_numeric())
        .unwrap_or(false);
    if prefix_ends_digit && matches!(first, '-' | '_' | '.') {
        let mut chars = rest[first.len_utf8()..].chars();
        let d1 = chars.next().map(|c| c.is_numeric()).unwrap_or(false);
        if d1 {
            let d2 = chars.next().map(|c| c.is_numeric()).unwrap_or(false);
            if !d2 {
                // Exactly 1 digit followed by non-digit or EOF -> version continuation!
                return false;
            }
            let d3 = chars.next().map(|c| c.is_numeric()).unwrap_or(false);
            if !d3 {
                // Exactly 2 digits followed by non-digit or EOF -> version continuation!
                return false;
            }
        }
    }
    true
}

fn match_entry(model: &str) -> Option<&'static ModelEntry> {
    if model.is_empty() {
        return None;
    }
    let table = &*TABLE;
    let cands = match_candidates(model);

    // 1. Exact match
    for cand in &cands {
        if let Some(&idx) = table.exact_index.get(cand.as_str()) {
            return Some(&table.entries[idx]);
        }
    }

    // 2. Normalized exact match
    for cand in &cands {
        let norm = aggressive_normalize(cand);
        if let Some(&idx) = table.norm_index.get(&norm) {
            return Some(&table.entries[idx]);
        }
    }

    // 3. Forward prefix (cand starts with mid; longest mid wins)
    for cand in &cands {
        let mut best_fwd: Option<&ModelEntry> = None;
        for entry in &table.entries {
            let mid = &entry.key;
            if cand.starts_with(mid.as_str())
                && prefix_boundary_ok(mid, &cand[mid.len()..])
                && best_fwd.map_or(true, |b| mid.chars().count() > b.key.chars().count())
            {
                best_fwd = Some(entry);
            }
        }
        if best_fwd.is_some() {
            return best_fwd;
        }
    }

    // 4. Reverse prefix (mid starts with cand; shortest mid wins, first-in-table breaks ties)
    for cand in &cands {
        let mut best_rev: Option<&ModelEntry> = None;
        for entry in &table.entries {
            let mid = &entry.key;
            if mid.starts_with(cand.as_str())
                && prefix_boundary_ok(cand, &mid[cand.len()..])
                && best_rev.map_or(true, |b| mid.chars().count() < b.key.chars().count())
            {
                best_rev = Some(entry);
            }
        }
        if best_rev.is_some() {
            return best_rev;
        }
    }

    None
}

pub fn default_pricing() -> Rates {
    TABLE.default_rates
}

pub fn model_count() -> usize {
    TABLE.entries.len()
}

pub fn all_table_keys() -> Vec<&'static str> {
    TABLE.entries.iter().map(|e| e.key.as_str()).collect()
}

pub fn table_key(model: Option<&str>) -> Option<&'static str> {
    let m = model?;
    if m.is_empty() {
        return None;
    }
    match_entry(m).map(|e| e.key.as_str())
}

pub fn normalize(model: &str) -> String {
    match match_entry(model) {
        Some(e) => e.key.clone(),
        None => model.to_string(),
    }
}

pub fn resolve(model: Option<&str>) -> Rates {
    if let Some(m) = model {
        if !m.is_empty() {
            if let Some(e) = match_entry(m) {
                return e.rates;
            }
        }
    }
    default_pricing()
}

pub fn label(model: Option<&str>) -> String {
    let Some(m) = model else {
        return "-".to_string();
    };
    if m.is_empty() {
        return "-".to_string();
    }
    match match_entry(m) {
        Some(e) => e.display_name.clone(),
        None => m.to_string(),
    }
}

pub fn vendor(model: Option<&str>) -> String {
    let Some(m) = model else {
        return String::new();
    };
    if m.is_empty() {
        return String::new();
    }
    if let Some(e) = match_entry(m) {
        if let Some(v) = &e.vendor {
            return v.clone();
        }
    }
    if let Some((v, _)) = m.split_once('/') {
        return v.to_string();
    }
    String::new()
}

pub fn note_for(model: Option<&str>) -> Option<&'static str> {
    let m = model?;
    if m.is_empty() {
        return None;
    }
    match_entry(m).and_then(|e| e.note.as_deref())
}

pub fn description(model: Option<&str>) -> Option<&'static str> {
    note_for(model)
}

pub fn is_table_priced(model: Option<&str>) -> bool {
    let Some(m) = model else {
        return true;
    };
    if SKIP_UNMATCHED.contains(&m) {
        return true;
    }
    table_key(Some(m)).is_some()
}

pub fn unmatched_models<'a, I>(model_ids: I) -> Vec<String>
where
    I: IntoIterator<Item = &'a str>,
{
    let mut seen: HashSet<&str> = HashSet::new();
    let mut out: Vec<String> = Vec::new();
    for mid in model_ids {
        if SKIP_UNMATCHED.contains(&mid) || !seen.insert(mid) {
            continue;
        }
        if table_key(Some(mid)).is_none() {
            out.push(mid.to_string());
        }
    }
    out.sort_by_key(|s| s.to_lowercase());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pricing_resolution_rules() {
        assert!(model_count() >= 400);
        assert_eq!(
            resolve(Some("claude-opus-4-8")),
            Rates {
                input: 5.0,
                output: 25.0,
                cache_read: 0.5,
                cache_write: 6.25,
            }
        );
        assert_eq!(
            resolve(Some("claude-opus-4-8[1m]")),
            resolve(Some("claude-opus-4-8"))
        );
        assert_eq!(normalize("glm5.2"), "glm-5.2");
        assert_eq!(normalize("z-ai/glm-5.2"), "glm-5.2");
        assert_eq!(normalize("accounts/fireworks/models/glm-5p2"), "glm-5.2");
        assert_eq!(normalize("glm-5.2-fp8"), "glm-5.2");
        assert_eq!(normalize("gpt-5-6-sol"), "gpt-5.6-sol");
        assert_ne!(table_key(Some("gpt-5-6-sol")), Some("gpt-5"));
        assert_eq!(normalize("grok-4-5-thinking"), "grok-4.5");
        assert_eq!(normalize("granola/grok-4-5-thinking"), "grok-4.5");
        assert_eq!(table_key(Some("swe-2.1")), Some("swe-2-1"));
        assert_eq!(table_key(Some("swe-2-1-max")), Some("swe-2-1"));
        assert_eq!(table_key(Some("claude-opus-4-6-thinking")), Some("claude-opus-4-6"));
        assert_eq!(table_key(Some("gpt-5.2-high")), Some("gpt-5.2-high"));
        assert_eq!(table_key(Some("totally-made-up-model")), None);
        assert_eq!(
            unmatched_models([
                "claude-opus-4-8",
                "totally-made-up-model",
                "another-unknown-v2",
                "",
                "<synthetic>",
                "totally-made-up-model",
            ]),
            vec!["another-unknown-v2".to_string(), "totally-made-up-model".to_string()]
        );
    }
}
