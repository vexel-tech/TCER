//! TCER Termbase core data model, validation, alias index, text matcher, and Markdown export.
//!
//! Pure offline implementation with CJK substring matching, short-slang protection
//! (`MIN_LABEL_LEN = 2`, `MIN_EN_LABEL_LEN = 4` Unicode chars), and strict ASCII word-boundary
//! matching for Latin terms (`edit` never matches `editor` / `edited` / `credits`).

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::Local;
use once_cell::sync::Lazy;
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::app_dirs::{atomic_write, prefs_dir};
use crate::prefs;

pub const MIN_LABEL_LEN: usize = 2;
pub const MIN_EN_LABEL_LEN: usize = 4;

static SLUG_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[a-z0-9-]+$").expect("valid slug regex"));
static SAVE_LOCK: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));

pub fn role_label(role: &str) -> Option<&'static str> {
    match role {
        "art" => Some("美术"),
        "designer" => Some("策划"),
        "ux" => Some("交互"),
        "eng" => Some("程序"),
        "audio" => Some("音频"),
        "qa" => Some("QA"),
        "pm" => Some("产品"),
        "mgmt" => Some("管理"),
        "ops" => Some("运维"),
        "data" => Some("数据"),
        _ => None,
    }
}

pub fn canonical_role(role: &str) -> &str {
    match role {
        "engineering" | "engineer" | "client" | "server" | "developer" | "program" | "dev"
        | "程序" | "工程" | "研发" => "eng",
        "design" | "planner" | "策划" | "设计" => "designer",
        "product" | "product_manager" | "po" | "产品" => "pm",
        "management" | "manager" | "lead" | "exec" | "admin" | "管理" => "mgmt",
        "ui" | "interaction" | "交互" => "ux",
        "artist" | "visual" | "美术" => "art",
        "test" | "testing" | "tester" | "测试" => "qa",
        "sound" | "music" | "sfx" | "音频" => "audio",
        "devops" | "sre" | "infra" | "运维" => "ops",
        "analytics" | "analyst" | "bi" | "数据" => "data",
        other => other,
    }
}

pub fn is_valid_role(role: &str) -> bool {
    let trimmed = role.trim();
    if role_label(canonical_role(trimmed)).is_some() {
        return true;
    }
    let low = trimmed.to_lowercase();
    role_label(canonical_role(&low)).is_some()
}

pub fn mda_layer_label(layer: &str) -> Option<&'static str> {
    match layer {
        "mechanics" => Some("机制"),
        "dynamics" => Some("动态"),
        "aesthetics" => Some("体验"),
        _ => None,
    }
}

pub fn status_label(status: &str) -> Option<&'static str> {
    match status {
        "active" => Some("活跃"),
        "draft" => Some("草稿"),
        "deprecated" => Some("已废弃"),
        _ => None,
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Misconception {
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub wrong: String,
    #[serde(default)]
    pub actual: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TermEntry {
    pub slug: String,
    pub pref_label: String,
    #[serde(default)]
    pub term_en: String,
    #[serde(default)]
    pub alt_labels: Vec<String>,
    #[serde(default)]
    pub mda_layer: String,
    #[serde(default = "default_active_status")]
    pub status: String,
    #[serde(default)]
    pub owner: String,
    #[serde(default)]
    pub definition: String,
    #[serde(default)]
    pub renderings: BTreeMap<String, String>,
    #[serde(default)]
    pub misconceptions: Vec<Misconception>,
    #[serde(default)]
    pub notes: String,
    #[serde(flatten, default)]
    pub extra: Map<String, Value>,
}

fn default_active_status() -> String {
    "active".to_string()
}

impl Default for TermEntry {
    fn default() -> Self {
        Self {
            slug: String::new(),
            pref_label: String::new(),
            term_en: String::new(),
            alt_labels: Vec::new(),
            mda_layer: String::new(),
            status: "active".to_string(),
            owner: String::new(),
            definition: String::new(),
            renderings: BTreeMap::new(),
            misconceptions: Vec::new(),
            notes: String::new(),
            extra: Map::new(),
        }
    }
}

impl TermEntry {
    pub fn from_json_map(data: &Map<String, Value>) -> Self {
        const KNOWN: &[&str] = &[
            "slug",
            "pref_label",
            "term_en",
            "alt_labels",
            "mda_layer",
            "status",
            "owner",
            "definition",
            "renderings",
            "misconceptions",
            "notes",
        ];
        let mut extra = Map::new();
        for (k, v) in data {
            if !KNOWN.contains(&k.as_str()) {
                extra.insert(k.clone(), v.clone());
            }
        }
        let str_field = |k: &str| -> String {
            data.get(k)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string()
        };
        let alt_labels = data
            .get("alt_labels")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();

        let mut renderings = BTreeMap::new();
        if let Some(rends) = data.get("renderings").and_then(|v| v.as_object()) {
            for (k, v) in rends {
                let low = k.trim().to_lowercase();
                let ck = canonical_role(&low).to_string();
                let val = v.as_str().unwrap_or("").trim().to_string();
                renderings.insert(ck, val);
            }
        }

        let mut misconceptions = Vec::new();
        if let Some(miscs) = data.get("misconceptions").and_then(|v| v.as_array()) {
            for item in miscs {
                if let Some(m) = item.as_object() {
                    let raw_role = m
                        .get("role")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim();
                    let role = if raw_role.is_empty() {
                        String::new()
                    } else {
                        let low = raw_role.to_lowercase();
                        canonical_role(&low).to_string()
                    };
                    let wrong = m
                        .get("wrong")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let actual = m
                        .get("actual")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    misconceptions.push(Misconception {
                        role,
                        wrong,
                        actual,
                    });
                }
            }
        }

        let mut status = str_field("status");
        if status.is_empty() {
            status = "active".to_string();
        }

        Self {
            slug: str_field("slug"),
            pref_label: str_field("pref_label"),
            term_en: str_field("term_en"),
            alt_labels,
            mda_layer: str_field("mda_layer"),
            status,
            owner: str_field("owner"),
            definition: str_field("definition"),
            renderings,
            misconceptions,
            notes: str_field("notes"),
            extra,
        }
    }

    pub fn to_json_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("slug".into(), json!(self.slug));
        m.insert("pref_label".into(), json!(self.pref_label));
        m.insert("term_en".into(), json!(self.term_en));
        m.insert("alt_labels".into(), json!(self.alt_labels));
        m.insert("mda_layer".into(), json!(self.mda_layer));
        m.insert("status".into(), json!(self.status));
        m.insert("owner".into(), json!(self.owner));
        m.insert("definition".into(), json!(self.definition));
        m.insert("renderings".into(), json!(self.renderings));
        m.insert("misconceptions".into(), json!(self.misconceptions));
        m.insert("notes".into(), json!(self.notes));
        for (k, v) in &self.extra {
            m.insert(k.clone(), v.clone());
        }
        Value::Object(m)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TermHit {
    pub term: TermEntry,
    pub matched_label: String,
    /// Unicode character start index in `text`.
    pub start: usize,
    /// Unicode character end index in `text`.
    pub end: usize,
    /// UTF-8 byte start offset in `text`.
    pub byte_start: usize,
    /// UTF-8 byte end offset in `text`.
    pub byte_end: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Termbase {
    pub version: i64,
    pub terms: Vec<TermEntry>,
    #[serde(default)]
    pub errors: Vec<String>,
}

impl Default for Termbase {
    fn default() -> Self {
        Self {
            version: 1,
            terms: Vec::new(),
            errors: Vec::new(),
        }
    }
}

impl Termbase {
    pub fn term_count(&self) -> usize {
        self.terms.len()
    }

    pub fn active_terms(&self) -> Vec<&TermEntry> {
        self.terms
            .iter()
            .filter(|t| t.status == "active")
            .collect()
    }

    pub fn by_slug(&self, slug: &str) -> Option<&TermEntry> {
        self.terms.iter().find(|t| t.slug == slug)
    }
}

pub fn validate_entry_json(
    entry: &Map<String, Value>,
    existing_slugs: Option<&HashSet<String>>,
) -> Vec<String> {
    let mut errs = Vec::new();
    let slug = entry
        .get("slug")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let pref_label = entry
        .get("pref_label")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let status = entry
        .get("status")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("active");
    let mda_layer = entry
        .get("mda_layer")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();

    if slug.is_empty() {
        errs.push("slug 必填且不能为空".to_string());
    } else if !SLUG_RE.is_match(slug) {
        errs.push(format!(
            "slug '{slug}' 格式非法（只能包含小写字母、数字和连字符，如 [a-z0-9-]）"
        ));
    } else if let Some(seen) = existing_slugs {
        if seen.contains(slug) {
            errs.push(format!("slug '{slug}' 已存在，不能重复"));
        }
    }

    if pref_label.is_empty() {
        errs.push("中文主标签 pref_label 必填且不能为空".to_string());
    }

    if !status.is_empty() && status_label(status).is_none() {
        errs.push(format!(
            "status '{status}' 非法（必须为 active, deprecated, draft 之一）"
        ));
    }

    if !mda_layer.is_empty() && mda_layer_label(mda_layer).is_none() {
        errs.push(format!(
            "mda_layer '{mda_layer}' 非法（必须为 aesthetics, dynamics, mechanics 或留空）"
        ));
    }

    if let Some(rends) = entry.get("renderings") {
        if let Some(obj) = rends.as_object() {
            for rk in obj.keys() {
                if !is_valid_role(rk.trim()) {
                    errs.push(format!(
                        "renderings 职能 '{rk}' 非法（必须为 eng, pm, designer, ux, qa, mgmt, ops, data, art, audio 之一）"
                    ));
                }
            }
        } else if !rends.is_null() {
            errs.push("renderings 必须为字典".to_string());
        }
    }

    if let Some(miscs) = entry.get("misconceptions") {
        if let Some(arr) = miscs.as_array() {
            for (idx, item) in arr.iter().enumerate() {
                let Some(obj) = item.as_object() else {
                    errs.push(format!("misconceptions[{idx}] 必须为字典对象"));
                    continue;
                };
                if let Some(r) = obj.get("role").and_then(|v| v.as_str()).map(str::trim) {
                    if !r.is_empty() && !is_valid_role(r) {
                        errs.push(format!(
                            "misconceptions[{idx}] 职能 '{r}' 非法（必须为 eng, pm, designer, ux, qa, mgmt, ops, data, art, audio 之一）"
                        ));
                    }
                }
                let wrong = obj
                    .get("wrong")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                if wrong.is_empty() {
                    errs.push(format!(
                        "misconceptions[{idx}] 误解描述 wrong 必填且不能为空"
                    ));
                }
            }
        } else if !miscs.is_null() {
            errs.push("misconceptions 必须为列表".to_string());
        }
    }

    errs
}

pub fn validate_entry(entry: &TermEntry, existing_slugs: Option<&HashSet<String>>) -> Vec<String> {
    match entry.to_json_value() {
        Value::Object(map) => validate_entry_json(&map, existing_slugs),
        _ => vec!["内部序列化失败".to_string()],
    }
}

pub fn default_termbase_path() -> PathBuf {
    if let Some(custom) = prefs::ui::get_termbase_path() {
        return PathBuf::from(custom);
    }
    prefs_dir().join("termbase.json")
}

pub fn load_termbase(path: Option<&Path>) -> Termbase {
    let p = path
        .map(|x| x.to_path_buf())
        .unwrap_or_else(default_termbase_path);
    if !p.exists() {
        return Termbase::default();
    }
    let raw = match fs::read_to_string(&p) {
        Ok(s) => s,
        Err(e) => {
            return Termbase {
                version: 1,
                terms: Vec::new(),
                errors: vec![format!("读取或解析 JSON 失败: {e}")],
            };
        }
    };
    let parsed: Value = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(e) => {
            return Termbase {
                version: 1,
                terms: Vec::new(),
                errors: vec![format!("读取或解析 JSON 失败: {e}")],
            };
        }
    };
    let Some(root) = parsed.as_object() else {
        return Termbase {
            version: 1,
            terms: Vec::new(),
            errors: vec!["根节点必须为 JSON 对象".to_string()],
        };
    };
    let version = root.get("version").and_then(|v| v.as_i64()).unwrap_or(1);
    let terms_val = root.get("terms");
    let terms_arr = match terms_val {
        None => &Vec::new(),
        Some(Value::Array(arr)) => arr,
        Some(_) => {
            return Termbase {
                version,
                terms: Vec::new(),
                errors: vec!["'terms' 字段必须为列表".to_string()],
            };
        }
    };

    let mut terms = Vec::new();
    let mut errors = Vec::new();
    let mut seen_slugs = HashSet::new();

    for (idx, item) in terms_arr.iter().enumerate() {
        let Some(map) = item.as_object() else {
            errors.push(format!("条目 #{} 格式非法，不是 JSON 对象", idx + 1));
            continue;
        };
        let val_errs = validate_entry_json(map, Some(&seen_slugs));
        if !val_errs.is_empty() {
            let slug_disp = map
                .get("slug")
                .and_then(|v| v.as_str())
                .unwrap_or("无slug");
            for e in val_errs {
                errors.push(format!("条目 #{} ({slug_disp}): {e}", idx + 1));
            }
            continue;
        }
        let entry = TermEntry::from_json_map(map);
        seen_slugs.insert(entry.slug.clone());
        terms.push(entry);
    }

    Termbase {
        version,
        terms,
        errors,
    }
}

pub fn save_termbase(tb: &Termbase, path: Option<&Path>) -> std::io::Result<()> {
    let p = path
        .map(|x| x.to_path_buf())
        .unwrap_or_else(default_termbase_path);
    let payload = json!({
        "version": tb.version,
        "terms": tb.terms.iter().map(|t| t.to_json_value()).collect::<Vec<_>>(),
    });
    let content = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string());
    let _guard = SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    atomic_write(&p, content.as_bytes())
}

pub fn build_alias_index(tb: &Termbase) -> BTreeMap<String, Vec<String>> {
    let mut index: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for term in &tb.terms {
        let mut candidates: Vec<&str> = Vec::new();
        candidates.push(&term.pref_label);
        for alt in &term.alt_labels {
            candidates.push(alt);
        }
        if term.term_en.trim().chars().count() >= MIN_EN_LABEL_LEN {
            candidates.push(&term.term_en);
        }
        for label in candidates {
            let k = label.trim().to_lowercase();
            if k.chars().count() < MIN_LABEL_LEN {
                continue;
            }
            let list = index.entry(k).or_default();
            if !list.iter().any(|s| s == &term.slug) {
                list.push(term.slug.clone());
            }
        }
    }
    index
}

fn has_cjk(s: &str) -> bool {
    s.chars().any(|ch| {
        ('\u{4e00}'..='\u{9fff}').contains(&ch)
            || ('\u{3400}'..='\u{4dbf}').contains(&ch)
            || ('\u{20000}'..='\u{2a6df}').contains(&ch)
    })
}

fn next_char_boundary(s: &str, pos: usize) -> usize {
    let mut next = pos + 1;
    while next < s.len() && !s.is_char_boundary(next) {
        next += 1;
    }
    next
}

pub fn find_terms_in_text(text: &str, tb: &Termbase, include_deprecated: bool) -> Vec<TermHit> {
    if text.is_empty() {
        return Vec::new();
    }

    // Build O(1) UTF-8 byte -> Unicode scalar index table
    let mut byte_to_char = vec![0usize; text.len() + 1];
    let mut char_idx = 0usize;
    for (b_idx, _) in text.char_indices() {
        byte_to_char[b_idx] = char_idx;
        char_idx += 1;
    }
    byte_to_char[text.len()] = char_idx;

    let mut hits: Vec<TermHit> = Vec::new();
    let mut seen: HashSet<(String, usize, usize, String)> = HashSet::new();
    let bytes = text.as_bytes();

    let terms = &tb.terms;
    type CompiledLabel = (TermEntry, String, bool, Regex);
    static COMPILED_CACHE: once_cell::sync::Lazy<
        std::sync::Mutex<Option<(String, bool, std::sync::Arc<Vec<CompiledLabel>>)>>,
    > = once_cell::sync::Lazy::new(|| std::sync::Mutex::new(None));

    let mut sig = String::with_capacity(terms.len() * 32);
    for t in terms {
        sig.push_str(&t.slug);
        sig.push('\x1f');
        sig.push_str(&t.status);
        sig.push('\x1f');
        sig.push_str(&t.pref_label);
        sig.push('\x1f');
        sig.push_str(&t.term_en);
        for a in &t.alt_labels {
            sig.push('\x1e');
            sig.push_str(a);
        }
        sig.push('\n');
    }

    let compiled_arc = {
        let cached = COMPILED_CACHE.lock().ok().and_then(|g| {
            g.as_ref().and_then(|(csig, cinc, carc)| {
                if csig == &sig && *cinc == include_deprecated {
                    Some(carc.clone())
                } else {
                    None
                }
            })
        });
        if let Some(found) = cached {
            found
        } else {
            let mut list: Vec<CompiledLabel> = Vec::new();
            for term in terms {
                if !include_deprecated && term.status == "deprecated" {
                    continue;
                }
                let mut labels_to_check: Vec<&str> = Vec::new();
                if !term.pref_label.is_empty() {
                    labels_to_check.push(&term.pref_label);
                }
                for alt in &term.alt_labels {
                    if !alt.is_empty() {
                        labels_to_check.push(alt);
                    }
                }
                if term.term_en.trim().chars().count() >= MIN_EN_LABEL_LEN {
                    labels_to_check.push(&term.term_en);
                }
                for raw_label in labels_to_check {
                    let clean_lbl = raw_label.trim();
                    if clean_lbl.chars().count() < MIN_LABEL_LEN {
                        continue;
                    }
                    if let Ok(re) = RegexBuilder::new(&regex::escape(clean_lbl))
                        .case_insensitive(true)
                        .build()
                    {
                        list.push((
                            term.clone(),
                            clean_lbl.to_string(),
                            has_cjk(clean_lbl),
                            re,
                        ));
                    }
                }
            }
            let arc = std::sync::Arc::new(list);
            if let Ok(mut g) = COMPILED_CACHE.lock() {
                *g = Some((sig, include_deprecated, arc.clone()));
            }
            arc
        }
    };

    let is_latin_word_char = |ch: char| -> bool {
        (ch.is_alphanumeric() || ch == '_') && !has_cjk(&ch.to_string())
    };

    for (term, clean_lbl, is_cjk_lbl, re) in compiled_arc.iter() {
        if *is_cjk_lbl {
            let mut pos = 0usize;
            while pos < text.len() {
                let Some(m) = re.find_at(text, pos) else {
                    break;
                };
                let b_start = m.start();
                let b_end = m.end();
                let c_start = byte_to_char[b_start];
                let c_end = byte_to_char[b_end];
                let key = (term.slug.clone(), c_start, c_end, clean_lbl.clone());
                if seen.insert(key) {
                    hits.push(TermHit {
                        term: term.clone(),
                        matched_label: clean_lbl.clone(),
                        start: c_start,
                        end: c_end,
                        byte_start: b_start,
                        byte_end: b_end,
                    });
                }
                pos = next_char_boundary(text, b_start);
            }
        } else {
            let mut pos = 0usize;
            while pos < text.len() {
                let Some(m) = re.find_at(text, pos) else {
                    break;
                };
                let b_start = m.start();
                let b_end = m.end();
                let left_ok = b_start == 0
                    || text[..b_start]
                        .chars()
                        .next_back()
                        .is_none_or(|ch| !is_latin_word_char(ch));
                let right_ok = b_end == bytes.len()
                    || text[b_end..]
                        .chars()
                        .next()
                        .is_none_or(|ch| !is_latin_word_char(ch));
                if left_ok && right_ok {
                    let c_start = byte_to_char[b_start];
                    let c_end = byte_to_char[b_end];
                    let key = (term.slug.clone(), c_start, c_end, clean_lbl.clone());
                    if seen.insert(key) {
                        hits.push(TermHit {
                            term: term.clone(),
                            matched_label: clean_lbl.clone(),
                            start: c_start,
                            end: c_end,
                            byte_start: b_start,
                            byte_end: b_end,
                        });
                    }
                }
                pos = next_char_boundary(text, b_start);
            }
        }
    }

    // Greedy longest-span non-overlapping selection so compound terms (e.g. "自返工率")
    // suppress overlapping shorter substrings (e.g. "返工率").
    hits.sort_by(|a, b| {
        let len_a = a.end.saturating_sub(a.start);
        let len_b = b.end.saturating_sub(b.start);
        len_b
            .cmp(&len_a)
            .then_with(|| a.start.cmp(&b.start))
            .then_with(|| a.term.slug.cmp(&b.term.slug))
    });

    let mut chosen: Vec<TermHit> = Vec::with_capacity(hits.len());
    for cand in hits {
        let overlaps = chosen
            .iter()
            .any(| ex| cand.start < ex.end && ex.start < cand.end);
        if !overlaps {
            chosen.push(cand);
        }
    }

    chosen.sort_by(|a, b| {
        a.start
            .cmp(&b.start)
            .then_with(|| a.end.cmp(&b.end))
            .then_with(|| a.term.slug.cmp(&b.term.slug))
    });
    chosen
}

pub fn export_markdown(tb: &Termbase) -> String {
    let now_str = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let mut lines: Vec<String> = vec![
        format!("# TCER 术语库导出（{} 词条）", tb.terms.len()),
        format!("> 生成时间: {now_str}"),
        String::new(),
    ];

    let mut active_draft: Vec<&TermEntry> = tb
        .terms
        .iter()
        .filter(|t| t.status != "deprecated")
        .collect();
    let mut deprecated: Vec<&TermEntry> = tb
        .terms
        .iter()
        .filter(|t| t.status == "deprecated")
        .collect();

    active_draft.sort_by(|a, b| {
        let rank_a = if a.status == "active" { 0 } else { 1 };
        let rank_b = if b.status == "active" { 0 } else { 1 };
        rank_a.cmp(&rank_b).then_with(|| a.slug.cmp(&b.slug))
    });
    deprecated.sort_by(|a, b| a.slug.cmp(&b.slug));

    for t in active_draft.into_iter().chain(deprecated.into_iter()) {
        let en_part = if t.term_en.is_empty() {
            String::new()
        } else {
            format!("（{}）", t.term_en)
        };
        let dep_part = if t.status == "deprecated" {
            " （已废弃）"
        } else {
            ""
        };
        lines.push(format!("## {}{}{}", t.pref_label, en_part, dep_part));
        lines.push(String::new());

        let mut meta_parts: Vec<String> = Vec::new();
        let status_cn = status_label(&t.status).unwrap_or(&t.status);
        meta_parts.push(format!("**状态**: {status_cn}"));
        if !t.owner.is_empty() {
            meta_parts.push(format!("**负责人**: {}", t.owner));
        }
        if !t.mda_layer.is_empty() {
            let mda_cn = mda_layer_label(&t.mda_layer).unwrap_or(&t.mda_layer);
            meta_parts.push(format!("**MDA 维度**: {mda_cn}"));
        }
        lines.push(meta_parts.join(" | "));
        lines.push(String::new());

        if !t.definition.is_empty() {
            lines.push(format!("- **定义**: {}", t.definition));
        }
        if !t.alt_labels.is_empty() {
            lines.push(format!("- **别名**: {}", t.alt_labels.join("、")));
        }
        if !t.notes.is_empty() {
            lines.push(format!("- **备注**: {}", t.notes));
        }
        lines.push(String::new());

        if !t.renderings.is_empty() {
            lines.push("### 各职能理解".to_string());
            for (rk, rv) in &t.renderings {
                let r_label = role_label(rk).unwrap_or(rk);
                lines.push(format!("- **{r_label}**: {rv}"));
            }
            lines.push(String::new());
        }

        if !t.misconceptions.is_empty() {
            lines.push("### 常见误解".to_string());
            for m in &t.misconceptions {
                let r_label = if m.role.is_empty() {
                    "全员"
                } else {
                    role_label(&m.role).unwrap_or(&m.role)
                };
                lines.push(format!(
                    "- **{r_label}**: 以为 {} → 实际 {}",
                    m.wrong, m.actual
                ));
            }
            lines.push(String::new());
        }

        lines.push("---".to_string());
        lines.push(String::new());
    }

    format!("{}\n", lines.join("\n").trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_term() -> TermEntry {
        let mut renderings = BTreeMap::new();
        renderings.insert(
            "art".into(),
            "出手瞬间画面就动，服务器稍后盖章；被打断时画面回跳。".into(),
        );
        renderings.insert(
            "eng".into(),
            "Client simulates ahead; server reconciles on snapshot.".into(),
        );
        TermEntry {
            slug: "client-prediction".into(),
            pref_label: "客户端预测".into(),
            term_en: "client-side prediction".into(),
            alt_labels: vec!["预表现".into(), "抢跑".into()],
            mda_layer: "mechanics".into(),
            status: "active".into(),
            owner: "张三".into(),
            definition: "本地先按假设模拟并立刻呈现，服务器权威结果到达后校正，不一致则回滚。"
                .into(),
            renderings,
            misconceptions: vec![Misconception {
                role: "art".into(),
                wrong: "以为手感回跳是动画资源问题".into(),
                actual: "预测回滚阈值改动导致".into(),
            }],
            notes: "核心战斗手感依赖项".into(),
            extra: Map::new(),
        }
    }

    #[test]
    fn test_latin_word_boundary_and_cjk_short_protection() {
        let tb = Termbase {
            version: 1,
            terms: vec![
                TermEntry {
                    slug: "edit-cmd".into(),
                    pref_label: "编辑命令".into(),
                    term_en: "edit".into(),
                    ..Default::default()
                },
                TermEntry {
                    slug: "short-cn".into(),
                    pref_label: "飘".into(),
                    alt_labels: vec!["X".into()],
                    ..Default::default()
                },
                TermEntry {
                    slug: "short-en".into(),
                    pref_label: "视距".into(),
                    term_en: "los".into(),
                    ..Default::default()
                },
                TermEntry {
                    slug: "valid-en".into(),
                    pref_label: "延迟".into(),
                    term_en: "ping".into(),
                    ..Default::default()
                },
                sample_term(),
            ],
            errors: Vec::new(),
        };

        assert!(
            find_terms_in_text(
                "The editor opened an edited file with many credits.",
                &tb,
                false
            )
            .is_empty()
        );

        let hit_text = "Please edit this code now. (edit) fast-edit";
        let hits = find_terms_in_text(hit_text, &tb, false);
        assert_eq!(hits.len(), 3);
        assert_eq!(&hit_text[hits[0].byte_start..hits[0].byte_end], "edit");

        let cjk_hits = find_terms_in_text(
            "当前战斗手感有问题，客户端预测和预表现逻辑似乎冲突了。",
            &tb,
            false,
        );
        assert_eq!(cjk_hits.len(), 2);
        assert_eq!(cjk_hits[0].matched_label, "客户端预测");
        assert_eq!(cjk_hits[1].matched_label, "预表现");

        let short_hits = find_terms_in_text(
            "视野 los 飘了，网络 ping 太高，连按 X 键测试。",
            &tb,
            false,
        );
        let labels: Vec<&str> = short_hits.iter().map(|h| h.matched_label.as_str()).collect();
        assert_eq!(labels, vec!["ping"]);
    }

    #[test]
    fn test_pm_mgmt_roles_and_longest_span_overlap_dedupe() {
        let entry_json = json!({
            "slug": "self-rework-rate",
            "pref_label": "自返工率",
            "status": "active",
            "mda_layer": "dynamics",
            "renderings": {
                "pm": "迭代需求变更与 AI 自我推翻分离计量",
                "mgmt": "反映提示清晰度与一次成型质量",
                "Product": "产品验收口径"
            },
            "misconceptions": [
                { "role": "PM", "wrong": "把重构删代码算成返工", "actual": "仅计本会话先写后删的行" }
            ]
        });
        let map = entry_json.as_object().unwrap();
        assert!(validate_entry_json(map, None).is_empty());
        let parsed = TermEntry::from_json_map(map);
        assert_eq!(role_label("pm"), Some("产品"));
        assert_eq!(role_label("mgmt"), Some("管理"));
        assert!(parsed.renderings.contains_key("pm"));
        assert!(parsed.renderings.contains_key("mgmt"));

        let tb = Termbase {
            version: 1,
            terms: vec![
                parsed,
                TermEntry {
                    slug: "rework-rate".into(),
                    pref_label: "返工率".into(),
                    ..Default::default()
                },
            ],
            errors: Vec::new(),
        };
        let hits = find_terms_in_text("本轮会话的自返工率很低，但历史返工率偏高。", &tb, false);
        let matched: Vec<&str> = hits.iter().map(|h| h.matched_label.as_str()).collect();
        assert_eq!(matched, vec!["自返工率", "返工率"]);
    }
}
