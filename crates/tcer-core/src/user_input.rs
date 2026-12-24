//! User prompt classification SSOT (`core/user_input`).
//!
//! Ported 1:1 from `tcer/core/user_input.py` (cc-switch rules + TCER IDE block & T3
//! machine orchestration message rules).

use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const USER_TEXT_MAX: usize = 500;

pub const QUESTION: &str = "question";
pub const SLASH: &str = "slash";
pub const ABORTED: &str = "aborted";
pub const BASH: &str = "bash";
pub const BASH_OUTPUT: &str = "bash_output";
pub const INJECTED: &str = "injected";
pub const COMPACT: &str = "compact";
pub const TOOL_RESULT: &str = "tool_result";
pub const SIDECHAIN: &str = "sidechain";
pub const EMPTY: &str = "empty";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserInput {
    pub kind: &'static str,
    pub text: String,
    pub images: usize,
    pub has_tool_result: bool,
}

impl UserInput {
    pub fn new(
        kind: &'static str,
        text: impl Into<String>,
        images: usize,
        has_tool_result: bool,
    ) -> Self {
        Self {
            kind,
            text: text.into(),
            images,
            has_tool_result,
        }
    }

    pub fn empty_kind(kind: &'static str) -> Self {
        Self::new(kind, String::new(), 0, false)
    }

    pub fn is_question(&self) -> bool {
        self.kind == QUESTION
    }
}

static REMINDER_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?s)<system-reminder>.*?(?:</system-reminder>|\z)").unwrap());
static CMD_NAME_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?s)<command-name>(.*?)</command-name>").unwrap());
static CMD_ARGS_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?s)<command-args>(.*?)</command-args>").unwrap());
static BASH_INPUT_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?s)<bash-input>(.*?)(?:</bash-input>|\z)").unwrap());

const INJECTED_PREFIXES: &[&str] = &[
    "<local-command-stdout>",
    "<local-command-stderr>",
    "<task-notification>",
];
const BASH_OUTPUT_PREFIXES: &[&str] = &["<bash-stdout>", "<bash-stderr>"];
const COMPACT_PREFIX: &str = "This session is being continued from a previous conversation";
const MACHINE_ORCHESTRATION_PREFIXES: &[&str] = &[
    "<t3_code_instructions>",
    "Delegated task node:delegated-task:",
    "Context handoff (full_thread_summary):",
    "[T3 Code: the agent in T3 thread",
];

pub fn is_machine_orchestration_text(text: &str) -> bool {
    let trimmed = text.trim();
    MACHINE_ORCHESTRATION_PREFIXES
        .iter()
        .any(|p| trimmed.starts_with(p))
}

/// Deterministic linear-time replacement for `re.compile(r"<(ide_[a-z_]+)>.*?(?:</\1>|\Z)", re.S)`.
fn strip_ide_blocks(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(lt) = rest.find("<ide_") {
        out.push_str(&rest[..lt]);
        let after_lt = &rest[lt + 1..]; // starts with "ide_"
        // Parse tag name: "ide_" + 1+ of [a-z_] followed by '>'
        let tag_len = 4
            + after_lt[4..]
                .bytes()
                .take_while(|b| b.is_ascii_lowercase() || *b == b'_')
                .count();
        if tag_len > 4 && after_lt.as_bytes().get(tag_len) == Some(&b'>') {
            let tag_name = &after_lt[..tag_len];
            let body_after_open = &after_lt[tag_len + 1..];
            let close_tag = format!("</{tag_name}>");
            if let Some(close_pos) = body_after_open.find(&close_tag) {
                rest = &body_after_open[close_pos + close_tag.len()..];
            } else {
                // Unclosed IDE tag strips until end of string (`\Z`)
                return out;
            }
        } else {
            // Not a valid `<ide_[a-z_]+>` tag; preserve `<ide_` and continue
            out.push_str(&rest[lt..lt + 5]);
            rest = &rest[lt + 5..];
        }
    }
    out.push_str(rest);
    out
}

/// Strip `<system-reminder>` and `<ide_*>` context blocks, keeping remaining visible text.
pub fn strip_injections(text: &str) -> String {
    if !text.contains('<') {
        return text.trim().to_string();
    }
    let without_rem = REMINDER_RE.replace_all(text, "");
    let without_ide = strip_ide_blocks(&without_rem);
    without_ide.trim().to_string()
}

fn slash_text(first: &str) -> Option<String> {
    let caps = CMD_NAME_RE.captures(first)?;
    let name = caps.get(1)?.as_str().trim();
    if name.is_empty() {
        return None;
    }
    let args = CMD_ARGS_RE
        .captures(first)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().trim())
        .unwrap_or("");
    if args.is_empty() {
        Some(name.to_string())
    } else {
        Some(format!("{name} {args}"))
    }
}

/// Classify a user record's text blocks according to cc-switch + TCER rules.
pub fn classify_text_blocks<S: AsRef<str>>(
    texts: &[S],
    images: usize,
    has_tool_result: bool,
) -> UserInput {
    let first = texts
        .iter()
        .map(|t| t.as_ref().trim())
        .find(|t| !t.is_empty())
        .unwrap_or("");

    if first.is_empty() {
        if images > 0 {
            return UserInput::new(QUESTION, "[图片消息]", images, has_tool_result);
        }
        return UserInput::new(
            if has_tool_result { TOOL_RESULT } else { EMPTY },
            String::new(),
            0,
            has_tool_result,
        );
    }

    if is_machine_orchestration_text(first) {
        return UserInput::new(INJECTED, first, 0, has_tool_result);
    }
    if first.starts_with("[Request interrupted by user") {
        return UserInput::new(ABORTED, first, 0, has_tool_result);
    }
    if first.starts_with("<command-") {
        if let Some(slash) = slash_text(first) {
            return UserInput::new(SLASH, slash, 0, has_tool_result);
        }
    }
    if first.starts_with("<bash-input>") {
        let cmd = BASH_INPUT_RE
            .captures(first)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().trim())
            .unwrap_or("");
        return UserInput::new(BASH, cmd, 0, has_tool_result);
    }
    if BASH_OUTPUT_PREFIXES.iter().any(|p| first.starts_with(p)) {
        return UserInput::new(BASH_OUTPUT, first, 0, has_tool_result);
    }
    if first.contains("<local-command-caveat>")
        || INJECTED_PREFIXES.iter().any(|p| first.starts_with(p))
    {
        let joined = if has_tool_result {
            String::new()
        } else {
            join_texts(texts)
        };
        return UserInput::new(
            if has_tool_result { TOOL_RESULT } else { INJECTED },
            joined,
            0,
            has_tool_result,
        );
    }

    let visible: Vec<String> = texts
        .iter()
        .map(|t| t.as_ref())
        .filter(|t| !t.is_empty())
        .map(strip_injections)
        .filter(|v| !v.is_empty())
        .collect();

    if visible.is_empty() {
        if images > 0 {
            return UserInput::new(QUESTION, "[图片消息]", images, has_tool_result);
        }
        if has_tool_result {
            return UserInput::new(TOOL_RESULT, String::new(), 0, true);
        }
        return UserInput::new(INJECTED, join_texts(texts), 0, false);
    }

    let body = visible.join("\n\n");
    if body.starts_with(COMPACT_PREFIX) {
        return UserInput::new(COMPACT, body, 0, has_tool_result);
    }
    if body == "/clear" || body.starts_with("/clear ") {
        return UserInput::new(SLASH, body.trim_start_matches('/'), 0, has_tool_result);
    }
    UserInput::new(QUESTION, body, images, has_tool_result)
}

fn join_texts<S: AsRef<str>>(texts: &[S]) -> String {
    let mut out = String::new();
    for (i, t) in texts.iter().enumerate() {
        if i > 0 {
            out.push_str("\n\n");
        }
        out.push_str(t.as_ref());
    }
    out
}

/// Classify a Claude JSONL record (`Value::Object`); returns `None` for non-user rows.
pub fn classify_claude_record(obj: &Value) -> Option<UserInput> {
    let msg = obj.get("message")?.as_object()?;
    if msg.get("role")?.as_str() != Some("user") {
        return None;
    }
    if obj.get("isSidechain").and_then(|v| v.as_bool()) == Some(true) {
        return Some(UserInput::empty_kind(SIDECHAIN));
    }

    let mut texts: Vec<&str> = Vec::new();
    let mut images = 0usize;
    let mut has_tr = false;

    match msg.get("content") {
        Some(Value::String(s)) => texts.push(s.as_str()),
        Some(Value::Array(arr)) => {
            for it in arr {
                let Some(map) = it.as_object() else {
                    continue;
                };
                match map.get("type").and_then(|t| t.as_str()) {
                    Some("text") => {
                        if let Some(s) = map.get("text").and_then(|v| v.as_str()) {
                            texts.push(s);
                        }
                    }
                    Some("image") => images += 1,
                    Some("tool_result") => has_tr = true,
                    _ => {}
                }
            }
        }
        _ => return Some(UserInput::empty_kind(EMPTY)),
    }

    if obj.get("isCompactSummary").and_then(|v| v.as_bool()) == Some(true) {
        return Some(UserInput::new(COMPACT, texts.join("\n\n"), 0, has_tr));
    }
    Some(classify_text_blocks(&texts, images, has_tr))
}

/// Truncate `text` to at most `n` Unicode characters (code points), matching Python `text[:n]`.
pub fn clip(text: &str, n: usize) -> String {
    if text.chars().count() <= n {
        text.to_string()
    } else {
        text.chars().take(n).collect()
    }
}

/// Unified cross-source SSOT for reading main-session human prompts with timestamps (`AGENTS.md` #15).
pub fn read_user_messages_timed(
    source: &str,
    path: Option<&std::path::Path>,
    session_id: Option<&str>,
) -> Vec<(String, Option<i64>)> {
    let Some(p) = path else {
        return Vec::new();
    };
    match source {
        "claude" => {
            let main_p = if crate::readers::claude::is_subagent(p) {
                let (_, main, _) = crate::readers::claude::session_artifacts(p);
                main
            } else {
                p.to_path_buf()
            };
            if main_p.is_file() {
                crate::readers::claude::read_user_messages_timed(&main_p)
            } else {
                Vec::new()
            }
        }
        "codex" => crate::readers::codex::read_user_messages_timed(p),
        "omp" => crate::readers::omp::read_user_messages_timed(p),
        "pi" => crate::readers::pi::read_user_messages_timed(p),
        "opencode" => match session_id {
            Some(sid) if !sid.is_empty() => {
                crate::readers::opencode::read_user_messages_timed(p, sid)
            }
            _ => Vec::new(),
        },
        "antigravity" => crate::readers::antigravity::read_user_messages_timed(p),
        "t3" => match session_id {
            Some(tid) if !tid.is_empty() => crate::readers::t3::read_user_messages_timed(p, tid),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

pub fn read_user_messages(
    source: &str,
    path: Option<&std::path::Path>,
    session_id: Option<&str>,
) -> Vec<String> {
    read_user_messages_timed(source, path, session_id)
        .into_iter()
        .map(|(t, _)| t)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_classify_claude_records_parity() {
        let cases: Vec<(Value, &str, Option<&str>)> = vec![
            (json!("请帮我修 bug"), QUESTION, Some("请帮我修 bug")),
            (
                json!([
                    {"type": "text", "text": "<ide_opened_file>The user opened the file a.py</ide_opened_file>"},
                    {"type": "text", "text": "为什么报错"}
                ]),
                QUESTION,
                Some("为什么报错"),
            ),
            (
                json!([{"type": "text", "text": "<ide_selection>The user selected the lines 1 to 2</ide_selection>"}]),
                INJECTED,
                None,
            ),
            (
                json!("<system-reminder>be brief</system-reminder>\n真正的问题"),
                QUESTION,
                Some("真正的问题"),
            ),
            (json!("<system-reminder>only reminder</system-reminder>"), INJECTED, None),
            (json!("<system-reminder>未闭合直到末尾"), INJECTED, None),
            (
                json!("看下 <div class='x'>这里</div>"),
                QUESTION,
                Some("看下 <div class='x'>这里</div>"),
            ),
            (json!("<task-notification>done</task-notification>"), INJECTED, None),
            (json!("<local-command-stdout>ok</local-command-stdout>"), INJECTED, None),
            (json!("<local-command-caveat>x</local-command-caveat>"), INJECTED, None),
            (json!("[Request interrupted by user]"), ABORTED, None),
            (
                json!("<command-name>/model</command-name><command-args>opus</command-args>"),
                SLASH,
                Some("/model opus"),
            ),
            (
                json!("<command-message>review</command-message>\n<command-name>/review</command-name>"),
                SLASH,
                Some("/review"),
            ),
            (json!("/clear"), SLASH, Some("clear")),
            (json!("<bash-input>railway login</bash-input>"), BASH, Some("railway login")),
            (json!("<bash-stdout>ok</bash-stdout><bash-stderr></bash-stderr>"), BASH_OUTPUT, None),
            (
                json!("This session is being continued from a previous conversation that ran out"),
                COMPACT,
                None,
            ),
        ];

        for (content, want_kind, want_text) in cases {
            let rec = json!({"type": "user", "message": {"role": "user", "content": content}});
            let got = classify_claude_record(&rec).expect("user record");
            assert_eq!(got.kind, want_kind, "failed kind for {rec}");
            if let Some(wt) = want_text {
                assert_eq!(got.text, wt, "failed text for {rec}");
            }
        }
    }

    #[test]
    fn test_sidechain_compact_image_and_tool_result() {
        let sc = json!({"type": "user", "isSidechain": true, "message": {"role": "user", "content": "派发 prompt"}});
        assert_eq!(classify_claude_record(&sc).unwrap().kind, SIDECHAIN);

        let cs = json!({"type": "user", "isCompactSummary": true, "message": {"role": "user", "content": "摘要"}});
        assert_eq!(classify_claude_record(&cs).unwrap().kind, COMPACT);

        let img = json!({"type": "user", "message": {"role": "user", "content": [{"type": "image"}]}});
        let got_img = classify_claude_record(&img).unwrap();
        assert!(got_img.is_question());
        assert_eq!(got_img.images, 1);

        let tr_inj = json!({
            "type": "user",
            "message": {
                "role": "user",
                "content": [
                    {"type": "tool_result", "tool_use_id": "t1", "content": "out"},
                    {"type": "text", "text": "<task-notification>x</task-notification>"}
                ]
            }
        });
        assert_eq!(classify_claude_record(&tr_inj).unwrap().kind, TOOL_RESULT);
    }
}
