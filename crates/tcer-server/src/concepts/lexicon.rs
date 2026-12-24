//! S2 Lexicon layer — known term matching & Dunning G² candidate mining (`concepts/lexicon.py`).

use std::collections::{BTreeSet, HashMap, HashSet};

use once_cell::sync::Lazy;
use regex::Regex;
use tcer_core::termbase::{TermHit, Termbase, find_terms_in_text};

use crate::concepts::ingest::split_camel_word;
use crate::db::round_n;

pub const CJK_MIN_N: usize = 2;
pub const CJK_MAX_N: usize = 6;
pub const MIN_FREQ: usize = 5;
pub const IDENT_MIN_FREQ: usize = 2;
pub const MIN_PERSONS: usize = 2;
pub const MIN_ACCESSOR_VARIETY: usize = 2;
pub const MAX_CANDIDATES: usize = 300;
const SCAN_CHARS: usize = 2000;

pub const SEED_STOPWORDS: &[&str] = &[
    "重新", "准确", "审查", "排查", "后续", "检查", "调研", "操作", "优化", "迭代", "运行", "生成",
    "确认", "分析", "支持", "相关", "对应", "完成", "更新", "添加", "删除", "查看", "增加", "调整",
    "正常", "执行", "结果", "目录", "构建", "方案", "模块", "环境", "报错", "改动", "提交", "测试",
    "数据", "客户端", "工程", "交互", "tools", "source", "client", "server", "repos", "failed",
    "error", "errors", "build", "users", "codex", "claude", "agent", "agents", "user", "path",
    "name", "type", "data", "config", "script", "scripts", "output", "input", "result", "results",
    "status", "winget", "windows", "program", "install", "administrator", "downloads", "passed",
    "fatal", "found", "debug", "warning", "update", "version", "system", "loaded", "format",
    "exist", "head", "style", "kit", "dev", "review", "tasks", "workspace", "project", "editor",
    "framework", "component", "vendor", "games", "epic", "follow", "being", "because", "parallel",
    "blame", "utils", "target", "start", "publish", "development", "const", "catch", "virtual",
    "architecture", "setup", "local", "system32", "microsoft", "coverage", "binaries", "engine",
    "sdk",
];

const CJK_EDGE_STOP_CHARS: &str = "的了是在和就也都而及与着或一这那我你他她它们吗呢吧啊呀么个把被给让从对向到\
为以于之其并且但又再很太更最还只已要会能可将该每各些所如若则即便因此\
下上中里外来去说看做用有没不";

const CJK_STOP_GRAMS: &[&str] = &[
    "一下", "一个", "这个", "那个", "什么", "怎么", "为什么", "可以", "需要", "现在", "然后",
    "如果", "因为", "所以", "但是", "已经", "还是", "就是", "或者", "应该", "不要", "问题",
    "时候", "东西", "情况", "方式", "部分", "内容", "文件", "代码", "功能", "修改", "实现",
    "看看", "帮我", "一些", "这里", "那里", "所有", "继续", "直接", "目前", "当前", "之后",
    "之前", "以及", "进行", "处理", "使用", "没有", "不是", "我们", "你们", "他们", "自己",
];

const EN_STOP: &[&str] = &[
    "the", "and", "for", "that", "this", "with", "you", "are", "not", "but", "can", "have", "was",
    "all", "use", "from", "will", "should", "would", "could", "there", "then", "than", "what",
    "when", "which", "into", "your", "just", "like", "also", "please", "let", "make", "need",
    "want", "file", "files", "code", "line", "lines", "test", "tests", "run", "yes", "now", "here",
    "only", "one", "two", "new", "get", "set", "see", "try", "fix", "add", "http", "https", "www",
    "com", "true", "false", "none", "null", "json", "todo", "ok", "etc", "via", "per", "how",
    "why", "any", "each", "its", "our", "out", "has", "had",
];

static CJK_RUN_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"[\x{3400}-\x{4dbf}\x{4e00}-\x{9fff}]+").unwrap());
static LATIN_TOKEN_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"[A-Za-z][A-Za-z0-9_\-\.#+]*[A-Za-z0-9+#]|[A-Za-z]{2,}").unwrap()
});
static IDENT_TOKEN_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"[A-Za-z][A-Za-z0-9]*(?:[_\-][A-Za-z0-9]+)*").unwrap());
static BACKTICK_SEG_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"`([^`\n]{2,80})`").unwrap());
static BACKTICK_ANY_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"`[^`\n]*`").unwrap());
static PROSE_WORD_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"[A-Za-z]{3,}").unwrap());
static QUOTED_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"`([^`\n]{2,30})`|「([^」\n]{2,20})」|“([^”\n]{2,20})”|"([^"\n]{2,20})"|《([^》\n]{2,20})》"#,
    )
    .unwrap()
});
static CJK_EDGE_SET: Lazy<HashSet<char>> =
    Lazy::new(|| CJK_EDGE_STOP_CHARS.chars().collect());
static CJK_STOP_SET: Lazy<HashSet<&'static str>> =
    Lazy::new(|| CJK_STOP_GRAMS.iter().copied().collect());
static EN_STOP_SET: Lazy<HashSet<&'static str>> =
    Lazy::new(|| EN_STOP.iter().copied().collect());

#[derive(Debug, Clone)]
pub struct UserUtteranceSample {
    pub text: String,
    pub person: Option<String>,
    pub project: Option<String>,
}

#[derive(Debug, Clone)]
pub struct MinedCandidate {
    pub surface: String,
    pub g2: f64,
    pub freq: usize,
    pub persons: Vec<String>,
    pub projects: Vec<String>,
}

fn scan_prefix(s: &str) -> String {
    s.chars().take(SCAN_CHARS).collect()
}

fn is_cjk_only(s: &str) -> bool {
    !s.is_empty()
        && s.chars().all(|c| {
            ('\u{3400}'..='\u{4dbf}').contains(&c) || ('\u{4e00}'..='\u{9fff}').contains(&c)
        })
}

pub fn code_like(tok: &str) -> bool {
    if tok.contains('_') || tok.contains('-') || tok.chars().any(|c| c.is_ascii_digit()) {
        return true;
    }
    let low = tok.to_lowercase();
    let up = tok.to_uppercase();
    let mut chars = tok.chars();
    let cap = match chars.next() {
        None => String::new(),
        Some(first) => {
            let mut s = first.to_uppercase().to_string();
            s.push_str(&chars.as_str().to_lowercase());
            s
        }
    };
    tok != low && tok != cap && tok != up
}

pub fn extract_identifiers(texts: &[String]) -> HashMap<String, usize> {
    let mut raw: HashMap<String, usize> = HashMap::new();
    let mut prose: HashMap<String, usize> = HashMap::new();
    let mut code_set: HashSet<String> = HashSet::new();

    for full in texts {
        let t = scan_prefix(full);
        for caps in BACKTICK_SEG_RE.captures_iter(&t) {
            let Some(seg) = caps.get(1).map(|m| m.as_str()) else {
                continue;
            };
            let cleaned = seg.replace(['/', '\\', '.'], " ");
            for m in IDENT_TOKEN_RE.find_iter(&cleaned) {
                let tok = m.as_str();
                if tok.chars().count() < 3 {
                    continue;
                }
                let low = tok.to_lowercase();
                *raw.entry(low.clone()).or_insert(0) += 1;
                if code_like(tok) {
                    code_set.insert(low);
                }
                let spaced = tok.replace(['_', '-'], " ");
                let mut parts: Vec<&str> = Vec::new();
                for chunk in spaced.split_whitespace() {
                    for p in split_camel_word(chunk) {
                        if !p.trim().is_empty() {
                            parts.push(p.trim());
                        }
                    }
                }
                if parts.len() > 1 {
                    for p in parts {
                        if p.chars().count() >= 3 {
                            *raw.entry(p.to_lowercase()).or_insert(0) += 1;
                        }
                    }
                }
            }
        }
        let plain = BACKTICK_ANY_RE.replace_all(&t, " ").to_lowercase();
        let mut words_in_doc = HashSet::new();
        for m in PROSE_WORD_RE.find_iter(&plain) {
            words_in_doc.insert(m.as_str().to_string());
        }
        for w in words_in_doc {
            *prose.entry(w).or_insert(0) += 1;
        }
    }

    let mut out = HashMap::new();
    for (w, n) in raw {
        if code_set.contains(&w) || prose.get(&w).copied().unwrap_or(0) <= 1 {
            out.insert(w, n);
        }
    }
    out
}

pub fn find_hits(text: &str, tb: &Termbase) -> Vec<TermHit> {
    let mut hits = find_terms_in_text(text, tb, false);
    hits.sort_by(|a, b| {
        a.start
            .cmp(&b.start)
            .then_with(|| (b.end - b.start).cmp(&(a.end - a.start)))
    });
    let mut out = Vec::new();
    let mut last_end: isize = -1;
    for h in hits {
        if (h.start as isize) < last_end {
            continue;
        }
        last_end = h.end as isize;
        out.push(h);
    }
    out
}

fn extract_grams(text: &str) -> HashSet<String> {
    let t = scan_prefix(text);
    let mut out = HashSet::new();

    for m in CJK_RUN_RE.find_iter(&t) {
        let chars: Vec<char> = m.as_str().chars().collect();
        let l = chars.len();
        for n in CJK_MIN_N..=CJK_MAX_N {
            if l < n {
                break;
            }
            for i in 0..=(l - n) {
                let first = chars[i];
                let last = chars[i + n - 1];
                if CJK_EDGE_SET.contains(&first) || CJK_EDGE_SET.contains(&last) {
                    continue;
                }
                let g: String = chars[i..i + n].iter().collect();
                if CJK_STOP_SET.contains(g.as_str()) {
                    continue;
                }
                out.insert(g);
            }
        }
    }

    let toks: Vec<&str> = LATIN_TOKEN_RE.find_iter(&t).map(|m| m.as_str()).collect();
    let norm: Vec<String> = toks
        .iter()
        .map(|w| w.trim_matches(['.', '-']).to_lowercase())
        .collect();

    for (w, &raw) in norm.iter().zip(toks.iter()) {
        if w.len() < 3
            || EN_STOP_SET.contains(w.as_str())
            || w.bytes().all(|b| b.is_ascii_digit())
        {
            continue;
        }
        let is_all_lower = raw.chars().all(|c| !c.is_alphabetic() || c.is_lowercase());
        if is_all_lower && w.len() < 5 {
            continue;
        }
        out.insert(w.clone());
    }

    for pair in norm.windows(2) {
        let a = &pair[0];
        let b = &pair[1];
        if a.len() >= 3
            && b.len() >= 3
            && !EN_STOP_SET.contains(a.as_str())
            && !EN_STOP_SET.contains(b.as_str())
        {
            out.insert(format!("{a} {b}"));
        }
    }

    out
}

fn extract_quoted(text: &str) -> HashSet<String> {
    let t = scan_prefix(text);
    let mut out = HashSet::new();
    for caps in QUOTED_RE.captures_iter(&t) {
        for idx in 1..=5 {
            if let Some(m) = caps.get(idx) {
                let s = m.as_str().trim().to_lowercase();
                if s.chars().count() >= 2 && !s.trim_matches('.').contains(' ') {
                    out.insert(s);
                }
                break;
            }
        }
    }
    out
}

pub fn g2(a: usize, b: usize, n1: usize, n2: usize) -> f64 {
    if n1 == 0 || a == 0 {
        return 0.0;
    }
    if n2 == 0 {
        return a as f64;
    }
    let af = a as f64;
    let bf = b as f64;
    let n1f = n1 as f64;
    let n2f = n2 as f64;
    if af / n1f <= bf / n2f {
        return 0.0;
    }
    let total = n1f + n2f;
    let e1 = n1f * (af + bf) / total;
    let e2 = n2f * (af + bf) / total;
    let term = |o: f64, e: f64| -> f64 {
        if o > 0.0 && e > 0.0 {
            o * (o / e).ln()
        } else {
            0.0
        }
    };
    2.0 * (term(af, e1) + term(bf, e2))
}

pub fn mine_candidates(
    user_utts: &[UserUtteranceSample],
    background_texts: &[String],
    known_labels: &HashSet<String>,
    identifiers: &HashMap<String, usize>,
    stopwords: &HashSet<String>,
) -> Vec<MinedCandidate> {
    let mut freq: HashMap<String, usize> = HashMap::new();
    let mut persons: HashMap<String, BTreeSet<String>> = HashMap::new();
    let mut projects: HashMap<String, BTreeSet<String>> = HashMap::new();
    let mut proj_cnt: HashMap<String, HashMap<String, usize>> = HashMap::new();
    let mut quoted: HashMap<String, usize> = HashMap::new();

    let n_projects_all = user_utts
        .iter()
        .filter_map(|u| u.project.as_deref().filter(|s| !s.is_empty()))
        .collect::<HashSet<_>>()
        .len();

    for u in user_utts {
        for g in extract_grams(&u.text) {
            *freq.entry(g.clone()).or_insert(0) += 1;
            if let Some(p) = u.person.as_deref().filter(|s| !s.is_empty()) {
                persons.entry(g.clone()).or_default().insert(p.to_string());
            }
            if let Some(pr) = u.project.as_deref().filter(|s| !s.is_empty()) {
                projects
                    .entry(g.clone())
                    .or_default()
                    .insert(pr.to_string());
                *proj_cnt
                    .entry(g.clone())
                    .or_default()
                    .entry(pr.to_string())
                    .or_insert(0) += 1;
            }
        }
        for q in extract_quoted(&u.text) {
            *quoted.entry(q).or_insert(0) += 1;
        }
    }

    let mut pool: Vec<String> = freq
        .iter()
        .filter_map(|(g, &n)| {
            let low = g.to_lowercase();
            let ident_hit = identifiers.get(&low).copied().unwrap_or(0) >= 2;
            let freq_ok = n >= MIN_FREQ || (n >= IDENT_MIN_FREQ && ident_hit);
            let p_cnt = persons.get(g).map_or(0, |s| s.len());
            if freq_ok
                && p_cnt >= MIN_PERSONS
                && !known_labels.contains(&low)
                && !stopwords.contains(&low)
            {
                Some(g.clone())
            } else {
                None
            }
        })
        .collect();

    pool = accessor_filter(pool, user_utts);
    if pool.is_empty() {
        return Vec::new();
    }

    let pool_set: HashSet<&str> = pool.iter().map(String::as_str).collect();
    let mut bg: HashMap<String, usize> = HashMap::new();
    for t in background_texts {
        for g in extract_grams(t) {
            if pool_set.contains(g.as_str()) {
                *bg.entry(g).or_insert(0) += 1;
            }
        }
    }

    let n1 = user_utts.len();
    let n2 = background_texts.len();
    let mut scored: Vec<(f64, String)> = Vec::new();

    for g in pool {
        let g_projs = projects.get(&g).map_or(0, |s| s.len());
        if n_projects_all >= 4 && (g_projs as f64) / (n_projects_all as f64) > 0.5 {
            continue;
        }
        let conc = if let Some(pc) = proj_cnt.get(&g) {
            let tot: usize = pc.values().sum();
            if pc.len() > 1 && tot > 0 {
                let tot_f = tot as f64;
                let ent: f64 = -pc
                    .values()
                    .map(|&c| {
                        let p = (c as f64) / tot_f;
                        if p > 0.0 { p * p.ln() } else { 0.0 }
                    })
                    .sum::<f64>()
                    / (pc.len() as f64).ln();
                1.0 - ent
            } else {
                1.0
            }
        } else {
            1.0
        };

        let f_g = freq[&g];
        let b_g = bg.get(&g).copied().unwrap_or(0);
        let base_raw = if n2 > 0 { g2(f_g, b_g, n1, n2) } else { 0.0 };
        let base = if base_raw > 0.0 { base_raw } else { f_g as f64 };
        let mut s = base * (0.3 + 0.7 * conc);

        if quoted.get(&g).copied().unwrap_or(0) >= 2 {
            s *= 3.0;
        }
        let low = g.to_lowercase();
        if identifiers.get(&low).copied().unwrap_or(0) >= 2 {
            s *= 6.0;
            if code_like(&g) {
                s *= 3.0;
            }
        }
        scored.push((s, g));
    }

    scored.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.1.cmp(&a.1))
    });

    let score_of: HashMap<String, f64> = scored.iter().map(|(s, g)| (g.clone(), *s)).collect();
    let top: Vec<String> = scored
        .into_iter()
        .take(MAX_CANDIDATES * 3)
        .map(|(_, g)| g)
        .collect();
    let kept = absorb_substrings(&top, &freq);

    kept.into_iter()
        .take(MAX_CANDIDATES)
        .map(|g| MinedCandidate {
            g2: round_n(score_of.get(&g).copied().unwrap_or(0.0), 3),
            freq: freq.get(&g).copied().unwrap_or(0),
            persons: persons
                .remove(&g)
                .unwrap_or_default()
                .into_iter()
                .collect(),
            projects: projects
                .remove(&g)
                .unwrap_or_default()
                .into_iter()
                .collect(),
            surface: g,
        })
        .collect()
}

fn accessor_filter(pool: Vec<String>, user_utts: &[UserUtteranceSample]) -> Vec<String> {
    let cjk: HashSet<String> = pool.iter().filter(|g| is_cjk_only(g)).cloned().collect();
    if cjk.is_empty() {
        return pool;
    }

    let mut left: HashMap<String, HashSet<String>> = HashMap::new();
    let mut right: HashMap<String, HashSet<String>> = HashMap::new();
    let mut edge = 0usize;

    for u in user_utts {
        let t = scan_prefix(&u.text);
        for m in CJK_RUN_RE.find_iter(&t) {
            let chars: Vec<char> = m.as_str().chars().collect();
            let l = chars.len();
            let max_n = CJK_MAX_N.min(l);
            for n in CJK_MIN_N..=max_n {
                for i in 0..=(l - n) {
                    let g: String = chars[i..i + n].iter().collect();
                    if !cjk.contains(&g) {
                        continue;
                    }
                    edge += 1;
                    let l_tok = if i > 0 {
                        chars[i - 1].to_string()
                    } else {
                        format!("^{edge}")
                    };
                    let r_tok = if i + n < l {
                        chars[i + n].to_string()
                    } else {
                        format!("${edge}")
                    };
                    left.entry(g.clone()).or_default().insert(l_tok);
                    right.entry(g).or_default().insert(r_tok);
                }
            }
        }
    }

    let real_cnt = |xs: Option<&HashSet<String>>| -> usize {
        xs.map_or(0, |set| {
            set.iter()
                .filter(|s| !s.starts_with('^') && !s.starts_with('$'))
                .count()
        })
    };

    pool.into_iter()
        .filter(|g| {
            if !cjk.contains(g) {
                return true;
            }
            let l_set = left.get(g);
            let r_set = right.get(g);
            let l_len = l_set.map_or(0, |s| s.len());
            let r_len = r_set.map_or(0, |s| s.len());
            l_len >= MIN_ACCESSOR_VARIETY
                && r_len >= MIN_ACCESSOR_VARIETY
                && real_cnt(l_set).max(real_cnt(r_set)) >= MIN_ACCESSOR_VARIETY
        })
        .collect()
}

fn absorb_substrings(cands: &[String], freq: &HashMap<String, usize>) -> Vec<String> {
    let mut drop_set: HashSet<&str> = HashSet::new();
    for s in cands {
        let s_len = s.chars().count();
        let f_s = freq.get(s).copied().unwrap_or(0) as f64;
        for l in cands {
            if l == s || l.chars().count() <= s_len || !l.contains(s.as_str()) {
                continue;
            }
            let f_l = freq.get(l).copied().unwrap_or(0) as f64;
            if f_l >= 0.9 * f_s {
                drop_set.insert(s.as_str());
            } else if f_l < 0.5 * f_s {
                drop_set.insert(l.as_str());
            }
        }
    }
    cands
        .iter()
        .filter(|c| !drop_set.contains(c.as_str()))
        .cloned()
        .collect()
}

pub fn nearest_slug(surface: &str, tb: &Termbase) -> Option<String> {
    let s = surface.to_lowercase();
    let s_chars: Vec<char> = s.chars().collect();
    let s_is_cjk = is_cjk_only(&s);
    let mut best: Option<String> = None;

    for t in &tb.terms {
        let mut labels: Vec<&str> = vec![t.pref_label.as_str(), t.term_en.as_str()];
        for alt in &t.alt_labels {
            labels.push(alt.as_str());
        }
        for lbl in labels {
            let l = lbl.to_lowercase();
            if l.chars().count() < 2 {
                continue;
            }
            if l.contains(&s) || s.contains(&l) {
                return Some(t.slug.clone());
            }
            if best.is_none() && s_is_cjk && s_chars.len() >= 2 {
                let has_bigram = s_chars.windows(2).any(|w| {
                    let bg: String = w.iter().collect();
                    l.contains(&bg)
                });
                if has_bigram {
                    best = Some(t.slug.clone());
                }
            }
        }
    }
    best
}

pub fn known_label_set(tb: &Termbase) -> HashSet<String> {
    let mut out = HashSet::new();
    for t in &tb.terms {
        for lbl in [t.pref_label.as_str(), t.term_en.as_str()]
            .into_iter()
            .chain(t.alt_labels.iter().map(String::as_str))
        {
            let trimmed = lbl.trim();
            if !trimmed.is_empty() {
                out.insert(trimmed.to_lowercase());
            }
        }
    }
    out
}
