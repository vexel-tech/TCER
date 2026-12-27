//! Git-free code-output measurement from session tool-call replay.
//!
//! Ported 1:1 from `tcer/core/loc.py` (productive file classification, self-rework
//! tracking, `toolUseResult.originalFile` F1 retroactive correction, and `SessionLoc`
//! aggregation with `high_churn` recomputation).

use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

const CODE_SUFFIXES: &[&str] = &[
    ".py", ".pyi", ".js", ".mjs", ".cjs", ".ts", ".tsx", ".jsx", ".rs", ".go",
    ".java", ".c", ".cpp", ".cc", ".cxx", ".h", ".hpp", ".hh", ".cs", ".rb",
    ".php", ".swift", ".kt", ".kts", ".scala", ".dart", ".lua", ".r", ".jl",
    ".ex", ".exs", ".erl", ".hs", ".ml", ".clj", ".groovy", ".pl", ".pm",
    ".zig", ".nim", ".v", ".m", ".mm",
    ".sh", ".bash", ".zsh", ".fish", ".ps1", ".psm1", ".bat", ".cmd",
    ".sql", ".graphql", ".gql", ".prisma",
    ".vue", ".svelte", ".astro", ".html", ".htm", ".xhtml",
    ".css", ".scss", ".sass", ".less", ".styl",
    ".ejs", ".pug", ".jinja", ".jinja2", ".j2", ".hbs", ".erb",
    ".gd", ".gdshader", ".gdshaderinc",
    ".shader", ".hlsl", ".glsl", ".vert", ".frag", ".comp", ".wgsl",
    ".cmake", ".gradle", ".bazel", ".bzl", ".nix", ".dockerfile",
    ".ipynb", ".proto",
];

const TEXT_SUFFIXES: &[&str] = &[
    ".md", ".mdx", ".markdown", ".txt", ".rtf", ".rst", ".org", ".adoc",
    ".asciidoc", ".tex", ".csv", ".tsv",
];

const CONFIG_SUFFIXES: &[&str] = &[
    ".json", ".jsonc", ".json5", ".yaml", ".yml", ".toml", ".ini", ".cfg",
    ".conf", ".properties", ".env", ".editorconfig", ".xml", ".plist",
    ".tscn", ".tres", ".godot", ".import", ".theme",
    ".escn", ".gdextension", ".uid", ".gdns", ".gdnlib",
    ".csproj", ".sln",
];

const PRODUCTIVE_BASENAMES: &[&str] = &[
    "dockerfile",
    "makefile",
    "gnumakefile",
    "justfile",
    "rakefile",
    "gemfile",
    "brewfile",
    "procfile",
    "vagrantfile",
    "jenkinsfile",
    "cmakelists.txt",
];

pub const EDIT_TOOLS: &[&str] = &["Write", "Edit", "MultiEdit", "NotebookEdit"];

static PRODUCTIVE_SUFFIX_SET: Lazy<HashSet<&'static str>> = Lazy::new(|| {
    let mut s = HashSet::new();
    s.extend(CODE_SUFFIXES.iter().copied());
    s.extend(TEXT_SUFFIXES.iter().copied());
    s.extend(CONFIG_SUFFIXES.iter().copied());
    s
});

static PRODUCTIVE_BASENAME_SET: Lazy<HashSet<&'static str>> =
    Lazy::new(|| PRODUCTIVE_BASENAMES.iter().copied().collect());

static TEST_RES: Lazy<Vec<Regex>> = Lazy::new(|| {
    [
        r"(?i)(?:^|/)tests?/",
        r"(?i)_tests?\.py$",
        r"(?i)(?:^|/)test_[^/]+\.py$",
        r"(?i)\.(?:test)\.(?:ts|js|tsx|jsx)$",
        r"(?i)(?:^|/)spec/",
    ]
    .into_iter()
    .map(|p| Regex::new(p).unwrap())
    .collect()
});

static DOC_EXCLUDE_RES: Lazy<Vec<Regex>> = Lazy::new(|| {
    [
        r"(?i)CMakeLists\.txt$",
        r"(?i)requirements[^/]*\.txt$",
        r"(?i)robots\.txt$",
    ]
    .into_iter()
    .map(|p| Regex::new(p).unwrap())
    .collect()
});

static DOC_RES: Lazy<Vec<Regex>> = Lazy::new(|| {
    [
        r"(?i)\.(?:md|mdx|markdown|txt|rtf|rst|org|adoc|asciidoc|tex)$",
        r"(?i)(?:^|/)(?:readme|changelog|license|contributing)(?:\.[^/]+)?$",
    ]
    .into_iter()
    .map(|p| Regex::new(p).unwrap())
    .collect()
});

pub fn is_edit_tool(name: &str) -> bool {
    EDIT_TOOLS.contains(&name)
}

pub fn is_test_file(file_path: &str) -> bool {
    let normalized = file_path.replace('\\', "/");
    TEST_RES.iter().any(|rx| rx.is_match(&normalized))
}

pub fn is_doc_file(file_path: &str) -> bool {
    let normalized = file_path.replace('\\', "/");
    if DOC_EXCLUDE_RES.iter().any(|rx| rx.is_match(&normalized)) {
        return false;
    }
    DOC_RES.iter().any(|rx| rx.is_match(&normalized))
}

/// True for any countable text output — code, planner text, or config (`_is_code` gate).
/// Matches Python `Path(file_path).suffix.lower()` and `Path(file_path).name.lower()`.
pub fn is_code(file_path: &str) -> bool {
    let trimmed = file_path.trim_end_matches(['/', '\\']);
    let name = trimmed.rsplit(['/', '\\']).next().unwrap_or("");
    if name.is_empty() || name == "." || name == ".." {
        return false;
    }
    if let Some(dot) = name.rfind('.') {
        if dot > 0 {
            let suffix = name[dot..].to_ascii_lowercase();
            if PRODUCTIVE_SUFFIX_SET.contains(suffix.as_str()) {
                return true;
            }
        }
    }
    let lower_name = name.to_ascii_lowercase();
    PRODUCTIVE_BASENAME_SET.contains(lower_name.as_str())
}

/// Exact Python `len(s.splitlines())` implementation (handles `\n`, `\r\n`, `\r`,
/// `\x0b`, `\x0c`, `\x1c`, `\x1d`, `\x1e`, `\u{0085}`, `\u{2028}`, `\u{2029}`).
pub fn nlines(s: &str) -> i64 {
    if s.is_empty() {
        return 0;
    }
    // Fast path when none of the rare line-break chars (`\r`, `\x0b`..`\x1e`, non-ASCII) exist
    let bytes = s.as_bytes();
    if !bytes
        .iter()
        .any(|&b| b == b'\r' || (0x0b..=0x1e).contains(&b) || b >= 0x80)
    {
        let nl = bytes.iter().filter(|&&b| b == b'\n').count() as i64;
        return if bytes.last() == Some(&b'\n') {
            nl
        } else {
            nl + 1
        };
    }

    let mut count = 0i64;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        count += 1;
        // Consume characters until next Python splitlines boundary
        let mut broke = false;
        let check = |ch: char| {
            matches!(
                ch,
                '\n' | '\r'
                    | '\x0b'
                    | '\x0c'
                    | '\x1c'
                    | '\x1d'
                    | '\x1e'
                    | '\u{0085}'
                    | '\u{2028}'
                    | '\u{2029}'
            )
        };
        if check(c) {
            if c == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            broke = true;
        }
        while !broke {
            match chars.next() {
                Some(nc) if check(nc) => {
                    if nc == '\r' && chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    broke = true;
                }
                Some(_) => {}
                None => break,
            }
        }
    }
    count
}

pub fn nlines_val(v: Option<&Value>) -> i64 {
    v.and_then(|x| x.as_str()).map(nlines).unwrap_or(0)
}

/// LOC breakdown for one session (or project aggregate).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionLoc {
    pub added: i64,
    pub deleted: i64,
    pub unseen_writes: i64,
    pub rework_deleted: i64,
    pub high_churn_files: i64,
    pub test_added: i64,
    pub test_deleted: i64,
    pub doc_added: i64,
    pub doc_deleted: i64,
    pub file_edit_counts: BTreeMap<String, i64>,
}

impl SessionLoc {
    pub fn recompute_high_churn(&mut self, threshold: i64) {
        self.high_churn_files = high_churn_from_counts(&self.file_edit_counts, threshold);
    }

    pub fn net(&self) -> i64 {
        self.added - self.deleted
    }
}

pub fn high_churn_from_counts(counts: &BTreeMap<String, i64>, threshold: i64) -> i64 {
    counts.values().filter(|&&c| c >= threshold).count() as i64
}

pub fn merge_session_locs(slocs: &[SessionLoc]) -> SessionLoc {
    if slocs.is_empty() {
        return SessionLoc::default();
    }
    if slocs.len() == 1 {
        let mut out = slocs[0].clone();
        out.recompute_high_churn(3);
        return out;
    }

    let mut out = SessionLoc::default();
    for s in slocs {
        out.added += s.added;
        out.deleted += s.deleted;
        out.unseen_writes += s.unseen_writes;
        out.rework_deleted += s.rework_deleted;
        out.test_added += s.test_added;
        out.test_deleted += s.test_deleted;
        out.doc_added += s.doc_added;
        out.doc_deleted += s.doc_deleted;
        for (fp, &cnt) in &s.file_edit_counts {
            *out.file_edit_counts.entry(fp.clone()).or_insert(0) += cnt;
        }
    }
    out.recompute_high_churn(3);
    out
}

/// Incremental LOC state while replaying edit tool_use blocks (single-pass).
#[derive(Debug, Default, Clone)]
pub struct LocAccumulator {
    pub file_lines: BTreeMap<String, i64>,
    pub session_authored: BTreeMap<String, i64>,
    pub file_edits: BTreeMap<String, i64>,
    pub added: i64,
    pub deleted: i64,
    pub unseen: i64,
    pub rework: i64,
    pub test_added: i64,
    pub test_deleted: i64,
    pub doc_added: i64,
    pub doc_deleted: i64,
    pending_f1: BTreeMap<String, i64>,
    pending_f1_turn: BTreeMap<String, Option<i64>>,
    pub turn_records: Vec<(i64, i64, i64)>,
}

impl LocAccumulator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn on_tool_use(&mut self, name: &str, inp: &Value, turn: Option<i64>) {
        if !is_edit_tool(name) {
            return;
        }
        let fp = inp
            .get("file_path")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                inp.get("notebook_path")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or("");
        if fp.is_empty() || !is_code(fp) {
            return;
        }

        let a0 = self.added;
        let d0 = self.deleted;
        *self.file_edits.entry(fp.to_string()).or_insert(0) += 1;

        let was_unseen = name == "Write" && !self.file_lines.contains_key(fp);
        if was_unseen {
            self.unseen += 1;
            self.pending_f1
                .insert(fp.to_string(), nlines_val(inp.get("content")));
            self.pending_f1_turn.insert(fp.to_string(), turn);
        }

        let authored_before = self.session_authored.get(fp).copied().unwrap_or(0);
        let (a, d) = delta_for_tool(name, inp, &mut self.file_lines, fp);
        self.added += a;
        self.deleted += d;
        let rework_part = d.min(authored_before);
        self.rework += rework_part;

        if name == "Write" && was_unseen {
            let cur = self.file_lines.get(fp).copied().unwrap_or(0);
            self.session_authored.insert(fp.to_string(), cur);
        } else {
            self.session_authored
                .insert(fp.to_string(), (authored_before - rework_part + a).max(0));
        }

        if is_test_file(fp) {
            self.test_added += a;
            self.test_deleted += d;
        } else if is_doc_file(fp) {
            self.doc_added += a;
            self.doc_deleted += d;
        }

        if let Some(t) = turn {
            if a != 0 || d != 0 {
                self.turn_records
                    .push((t, self.added - a0, self.deleted - d0));
            }
        }
    }

    /// Retroactively correct F1 assumption using `toolUseResult.originalFile`.
    pub fn note_write_original(&mut self, fp: &str, original_text: &str) {
        let Some(new) = self.pending_f1.remove(fp) else {
            return;
        };
        let f1_turn = self.pending_f1_turn.remove(fp).flatten();
        self.unseen -= 1;
        let orig = nlines(original_text);
        if orig <= 0 {
            return;
        }
        let (ta, td) = if new >= orig {
            (new - orig, 0)
        } else {
            (0, orig - new)
        };
        let d_add = ta - new; // <= 0: undo over-counted added lines
        self.added += d_add;
        self.deleted += td;
        if let Some(cur_auth) = self.session_authored.get_mut(fp) {
            *cur_auth = (*cur_auth + d_add).max(0);
        }
        if let Some(t) = f1_turn {
            self.turn_records.push((t, d_add, td));
        }
        if is_test_file(fp) {
            self.test_added += d_add;
            self.test_deleted += td;
        } else if is_doc_file(fp) {
            self.doc_added += d_add;
            self.doc_deleted += td;
        }
    }

    pub fn finish(self) -> SessionLoc {
        let high_churn_files = high_churn_from_counts(&self.file_edits, 3);
        SessionLoc {
            added: self.added,
            deleted: self.deleted,
            unseen_writes: self.unseen,
            rework_deleted: self.rework,
            high_churn_files,
            test_added: self.test_added,
            test_deleted: self.test_deleted,
            doc_added: self.doc_added,
            doc_deleted: self.doc_deleted,
            file_edit_counts: self.file_edits,
        }
    }
}

fn delta_for_tool(
    name: &str,
    inp: &Value,
    file_lines: &mut BTreeMap<String, i64>,
    fp: &str,
) -> (i64, i64) {
    match name {
        "Write" => {
            let new = nlines_val(inp.get("content"));
            let old = file_lines.get(fp).copied().unwrap_or(0);
            file_lines.insert(fp.to_string(), new);
            if new >= old {
                (new - old, 0)
            } else {
                (0, old - new)
            }
        }
        "Edit" => apply_edit(inp.get("new_string"), inp.get("old_string"), file_lines, fp),
        "MultiEdit" => {
            let mut a = 0i64;
            let mut d = 0i64;
            if let Some(arr) = inp.get("edits").and_then(|v| v.as_array()) {
                for e in arr {
                    if e.is_object() {
                        let (ea, ed) =
                            apply_edit(e.get("new_string"), e.get("old_string"), file_lines, fp);
                        a += ea;
                        d += ed;
                    }
                }
            }
            (a, d)
        }
        "NotebookEdit" => {
            let mode = inp
                .get("edit_mode")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("replace");
            let new = nlines_val(inp.get("new_source"));
            if mode == "delete" {
                (0, new)
            } else {
                (new, 0)
            }
        }
        _ => (0, 0),
    }
}

fn apply_edit(
    new_string: Option<&Value>,
    old_string: Option<&Value>,
    file_lines: &mut BTreeMap<String, i64>,
    fp: &str,
) -> (i64, i64) {
    let a = nlines_val(new_string);
    let d = nlines_val(old_string);
    let prev = file_lines.get(fp).copied().unwrap_or(0);
    file_lines.insert(fp.to_string(), (prev + (a - d)).max(0));
    ((a - d).max(0), (d - a).max(0))
}

/// Standalone uncached Claude JSONL LOC replay (kept independent for closed-loop audit cross-check).
pub fn session_loc_full(path: &Path) -> SessionLoc {
    let mut acc = LocAccumulator::new();
    // Preserve insertion order for pending edits flushed at EOF
    let mut pending_edits: Vec<(String, String, Value)> = Vec::new();
    let mut seen_tool_uses: HashSet<String> = HashSet::new();
    let mut orig_pending: Option<(Option<String>, Option<String>)> = None;

    crate::readers::claude::iter_messages(path, false, |obj| {
        if let Some((fp_opt, txt_opt)) = orig_pending.take() {
            if let (Some(fp), Some(txt)) = (fp_opt, txt_opt) {
                acc.note_write_original(&fp, &txt);
            }
        }

        if let Some(tur) = obj.get("toolUseResult").and_then(|v| v.as_object()) {
            if tur.contains_key("originalFile") {
                let fp = tur
                    .get("filePath")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string);
                let txt = tur
                    .get("originalFile")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string);
                orig_pending = Some((fp, txt));
            }
        }

        let Some(content) = obj
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(|c| c.as_array())
        else {
            return true;
        };

        for item in content {
            let Some(imap) = item.as_object() else {
                continue;
            };
            match imap.get("type").and_then(|t| t.as_str()) {
                Some("tool_use") => {
                    let tuid = imap
                        .get("id")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty());
                    if let Some(id) = tuid {
                        if !seen_tool_uses.insert(id.to_string()) {
                            continue;
                        }
                    }
                    let Some(name) = imap.get("name").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    let inp = match imap.get("input") {
                        Some(v) if v.is_object() => v.clone(),
                        _ => Value::Object(Default::default()),
                    };
                    if is_edit_tool(name) {
                        if let Some(cid) = tuid {
                            if let Some(pos) =
                                pending_edits.iter().position(|(id, _, _)| id == cid)
                            {
                                pending_edits.remove(pos);
                            }
                            pending_edits.push((cid.to_string(), name.to_string(), inp));
                            continue;
                        }
                    }
                    acc.on_tool_use(name, &inp, None);
                }
                Some("tool_result") => {
                    if let Some(tid) = imap.get("tool_use_id").and_then(|v| v.as_str()) {
                        if let Some(pos) = pending_edits.iter().position(|(id, _, _)| id == tid) {
                            let (_, ename, einp) = pending_edits.remove(pos);
                            let is_err = imap
                                .get("is_error")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            if !is_err {
                                acc.on_tool_use(&ename, &einp, None);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        true
    });

    if let Some((Some(fp), Some(txt))) = orig_pending.take() {
        acc.note_write_original(&fp, &txt);
    }
    for (_, ename, einp) in pending_edits {
        acc.on_tool_use(&ename, &einp, None);
    }
    acc.finish()
}

pub fn session_loc(path: &Path) -> (i64, i64) {
    let r = session_loc_full(path);
    (r.added, r.deleted)
}

pub fn net_loc(path: &Path) -> i64 {
    let (a, d) = session_loc(path);
    a - d
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_file_classification_contract() {
        for p in [
            "src/main.py", "lib/app.ts", "a/b.rs", "x.go", "y.java", "z.cpp",
            "fx/blur.hlsl", "build.ps1", "Makefile", "Dockerfile", "ci/Jenkinsfile",
            "CMakeLists.txt", "config.yaml", "design/plot.md", "notes.txt", "data/items.csv",
            "player/Player.gd", "fx/water.gdshader", "scenes/Main.tscn", "themes/ui.tres",
            "project.godot", "assets/hero.png.import", "player/Player.gd.uid",
        ] {
            assert!(is_code(p), "expected is_code({p}) == true");
        }

        for p in [
            "image.png", "video.mp4", "report.docx", "sheet.xlsx", "binary",
            "scenes/Main.scn", "res/pack.res", "game.pck", "locale/zh.translation",
        ] {
            assert!(!is_code(p), "expected is_code({p}) == false");
        }

        assert!(is_doc_file("README.md"));
        assert!(is_doc_file("CHANGELOG"));
        assert!(is_doc_file("docs/guide.md"));
        assert!(!is_doc_file("docs/Button.tsx"));
        assert!(!is_doc_file("data/items.csv"));
        assert!(!is_doc_file("CMakeLists.txt"));
        assert!(!is_doc_file("requirements-dev.txt"));
        assert!(!is_doc_file("robots.txt"));

        assert!(is_test_file("/repo/tests/test_loc.py"));
        assert!(is_test_file(r"C:\repo\src\test_foo.py"));
        assert!(is_test_file("foo.test.tsx"));
        assert!(!is_test_file("/repo/src/contest.py"));
    }

    #[test]
    fn test_loc_accumulator_f1_and_rework() {
        let mut acc = LocAccumulator::new();
        acc.on_tool_use(
            "Write",
            &json!({"file_path": "a.py", "content": "0\n1\n2\n3\n4\n5\n6\n7\n8\n9"}),
            Some(0),
        );
        assert_eq!(acc.added, 10);
        assert_eq!(acc.unseen, 1);
        acc.note_write_original("a.py", "o0\no1\no2\no3\no4\no5");
        assert_eq!(acc.added, 4);
        assert_eq!(acc.deleted, 0);
        assert_eq!(acc.unseen, 0);

        // Edit deleting 2 lines of session-authored content -> rework = 2
        acc.on_tool_use(
            "Edit",
            &json!({"file_path": "a.py", "old_string": "0\n1\n2", "new_string": "zero"}),
            Some(1),
        );
        let sl = acc.finish();
        assert_eq!(sl.added, 4);
        assert_eq!(sl.deleted, 2);
        assert_eq!(sl.rework_deleted, 2);
    }

    #[test]
    fn test_loc_f1_and_overwrite_do_not_inflate_self_rework() {
        // Case 1: F1 Write of 10 lines over a 6-line existing file -> only 4 lines authored by session!
        // Deleting 5 lines afterwards can at most rework 4 session-authored lines (not 5).
        let mut acc = LocAccumulator::new();
        acc.on_tool_use(
            "Write",
            &json!({"file_path": "exist.py", "content": "0\n1\n2\n3\n4\n5\n6\n7\n8\n9"}),
            Some(0),
        );
        acc.note_write_original("exist.py", "o0\no1\no2\no3\no4\no5");
        acc.on_tool_use(
            "Edit",
            &json!({"file_path": "exist.py", "old_string": "0\n1\n2\n3\n4\n5", "new_string": "kept"}),
            Some(1),
        );
        let sl = acc.finish();
        assert_eq!(sl.added, 4);
        assert_eq!(sl.deleted, 5);
        assert_eq!(sl.rework_deleted, 4);

        // Case 2: F1 learns file has 100 pre-existing lines (+2 session-authored), then a second Write
        // overwrites with 105 lines (+3), then Edit deletes 20 pre-existing lines -> rework capped at 5!
        let mut acc2 = LocAccumulator::new();
        let hundred = (0..100).map(|i| format!("L{i}")).collect::<Vec<_>>().join("\n");
        let hundred_two = format!("{hundred}\nN1\nN2");
        acc2.on_tool_use(
            "Write",
            &json!({"file_path": "big.rs", "content": hundred_two}),
            Some(0),
        );
        acc2.note_write_original("big.rs", &hundred);
        let hundred_five = format!("{hundred_two}\nN3\nN4\nN5");
        acc2.on_tool_use(
            "Write",
            &json!({"file_path": "big.rs", "content": hundred_five}),
            Some(1),
        );
        let twenty = (0..21).map(|i| format!("L{i}")).collect::<Vec<_>>().join("\n");
        acc2.on_tool_use(
            "Edit",
            &json!({"file_path": "big.rs", "old_string": twenty, "new_string": "L0"}),
            Some(2),
        );
        let sl2 = acc2.finish();
        assert_eq!(sl2.added, 5);
        assert_eq!(sl2.deleted, 20);
        assert_eq!(sl2.rework_deleted, 5);
    }
}
