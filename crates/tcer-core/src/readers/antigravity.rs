//! Google Antigravity (`~/.gemini/antigravity-cli` / `antigravity` / `antigravity-ide` / T3 ACP)
//! multi-root SQLite + zero-dependency Protobuf wire format reader.
//!
//! Ported 1:1 from `tcer/core/antigravity_reader.py`:
//! - Immediate-close read-only SQLite connections (`AGENTS.md` #42/#47)
//! - Zero-dependency Protobuf wire decoder (`parse_proto_fields`)
//! - 5-channel parent pointer resolution (`conversation_summaries` ∪ `conversation_parents`
//!   ∪ `trajectory_metadata_blob` fields 5/6 ∪ `parent_references` field 6) with DB+WAL signature invalidation
//! - Swarm `killed=1` worker tracking & named `agent_name` list (excluding `"self"`)
//! - Step 23 compaction usage recovery (field `5.28.2`), Step 132 status-5 pruned tool-call echo (`5.4`)
//!   and LOC outcome gating (`status in (0, 3, 5)`), and `mcp_<server>_<tool>` longest-prefix splitting.

use crate::cache::{sqlite_db_signature, stat_signature};
use crate::loc::{is_code, merge_session_locs, nlines, LocAccumulator, SessionLoc};
use crate::models::{ProjectRef, SessionMeta, TokenUsage, ToolOp, TurnStat};
use crate::parse_util::{
    basename_of, is_correction, is_slash_command, is_windows_path, norm_path, normcase_path,
};
use crate::paths::{antigravity_conversations_dir, antigravity_roots};
use crate::pricing;
use crate::user_input::is_machine_orchestration_text;
use chrono::{DateTime, Utc};
use once_cell::sync::Lazy;
use regex::bytes::Regex as BytesRegex;
use regex::Regex;
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

static MCP_PERM_RE: Lazy<BytesRegex> =
    Lazy::new(|| BytesRegex::new(r"mcp\(([A-Za-z0-9_\-]+)/").unwrap());
static FILE_URI_RE: Lazy<BytesRegex> =
    Lazy::new(|| BytesRegex::new(r"file:///[^\x00-\x1f\x7f-\xff]+").unwrap());
static UUID_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$")
        .unwrap()
});
static EXITED_CODE_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"exited with code (\d+)").unwrap());

const MCP_KNOWN_SERVERS: &[&str] = &["chrome_devtools", "t3-code"];

pub fn map_static_tool(name: &str) -> &str {
    match name {
        "view_file" | "read_file" => "Read",
        "write_to_file" | "write_file" => "Write",
        "replace_file_content" | "edit_file" => "Edit",
        "run_command" => "Bash",
        "search_web" => "WebSearch",
        "read_url_content" => "WebFetch",
        "ask_question" => "Ask",
        "generate_image" => "Image",
        "invoke_subagent" => "Task",
        other => other,
    }
}

// ---------------------------------------------------------------------------
// Zero-dependency Protobuf wire format decoder
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub enum ProtoVal<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
}

pub fn parse_proto_fields(data: &[u8]) -> Vec<(u64, u8, ProtoVal<'_>)> {
    let mut pos = 0usize;
    let n = data.len();
    let mut res = Vec::new();

    while pos < n {
        let mut tag: u64;
        let b0 = data[pos];
        pos += 1;
        if b0 < 0x80 {
            tag = b0 as u64;
        } else {
            tag = (b0 & 0x7F) as u64;
            let mut shift = 7u32;
            while pos < n {
                let b = data[pos];
                pos += 1;
                if shift < 64 {
                    tag |= ((b & 0x7F) as u64) << shift;
                }
                if (b & 0x80) == 0 {
                    break;
                }
                shift = shift.saturating_add(7);
            }
        }

        let field_num = tag >> 3;
        let wire_type = (tag & 0x07) as u8;

        match wire_type {
            0 => {
                if pos >= n {
                    res.push((field_num, 0, ProtoVal::Varint(0)));
                    break;
                }
                let vb0 = data[pos];
                pos += 1;
                if vb0 < 0x80 {
                    res.push((field_num, 0, ProtoVal::Varint(vb0 as u64)));
                    continue;
                }
                let mut val = (vb0 & 0x7F) as u64;
                let mut shift = 7u32;
                while pos < n {
                    let b = data[pos];
                    pos += 1;
                    if shift < 64 {
                        val |= ((b & 0x7F) as u64) << shift;
                    }
                    if (b & 0x80) == 0 {
                        break;
                    }
                    shift = shift.saturating_add(7);
                }
                res.push((field_num, 0, ProtoVal::Varint(val)));
            }
            1 => {
                let end = (pos + 8).min(n);
                res.push((field_num, 1, ProtoVal::Bytes(&data[pos..end])));
                pos += 8;
            }
            2 => {
                let length: usize = if pos >= n {
                    0
                } else {
                    let lb0 = data[pos];
                    pos += 1;
                    if lb0 < 0x80 {
                        lb0 as usize
                    } else {
                        let mut len_u64 = (lb0 & 0x7F) as u64;
                        let mut shift = 7u32;
                        while pos < n {
                            let b = data[pos];
                            pos += 1;
                            if shift < 64 {
                                len_u64 |= ((b & 0x7F) as u64) << shift;
                            }
                            if (b & 0x80) == 0 {
                                break;
                            }
                            shift = shift.saturating_add(7);
                        }
                        len_u64 as usize
                    }
                };
                let start = pos.min(n);
                let end = pos.saturating_add(length).min(n);
                res.push((field_num, 2, ProtoVal::Bytes(&data[start..end])));
                pos = pos.saturating_add(length);
            }
            5 => {
                let end = (pos + 4).min(n);
                res.push((field_num, 5, ProtoVal::Bytes(&data[pos..end])));
                pos += 4;
            }
            _ => break,
        }
    }
    res
}

fn find_bytes<'a>(fields: &[(u64, u8, ProtoVal<'a>)], field_num: u64) -> Option<&'a [u8]> {
    for (f, _, val) in fields {
        if *f == field_num {
            if let ProtoVal::Bytes(b) = val {
                return Some(*b);
            }
            return None;
        }
    }
    None
}

fn find_varint(fields: &[(u64, u8, ProtoVal<'_>)], field_num: u64) -> Option<u64> {
    for (f, _, val) in fields {
        if *f == field_num {
            if let ProtoVal::Varint(v) = val {
                return Some(*v);
            }
            return None;
        }
    }
    None
}

fn bstr_ignore(b: Option<&[u8]>) -> String {
    let Some(bytes) = b else {
        return String::new();
    };
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => String::from_utf8_lossy(bytes)
            .chars()
            .filter(|&c| c != '\u{FFFD}')
            .collect(),
    }
}

pub fn decode_timestamp(meta_blob: Option<&[u8]>) -> Option<f64> {
    let blob = meta_blob.filter(|b| !b.is_empty())?;
    let fields = parse_proto_fields(blob);
    let ts_blob = find_bytes(&fields, 1)?;
    let ts_fields = parse_proto_fields(ts_blob);
    let sec = find_varint(&ts_fields, 1).unwrap_or(0);
    let nanos = find_varint(&ts_fields, 2).unwrap_or(0);
    Some(sec as f64 + (nanos as f64) / 1e9)
}

fn format_timestamp_iso(ts: Option<f64>) -> Option<String> {
    let t = ts?;
    let secs = t.trunc() as i64;
    let nanos = ((t.fract() * 1e9).round() as u32).min(999_999_999);
    let dt: DateTime<Utc> = DateTime::from_timestamp(secs, nanos)?;
    Some(dt.to_rfc3339())
}

pub fn decode_gen_metadata(data: &[u8]) -> (String, i64, i64, i64, i64) {
    let fields = parse_proto_fields(data);
    let Some(inner_blob) = find_bytes(&fields, 1) else {
        return (String::new(), 0, 0, 0, 0);
    };
    let inner_fields = parse_proto_fields(inner_blob);
    let model = bstr_ignore(find_bytes(&inner_fields, 19));
    let Some(usage_blob) = find_bytes(&inner_fields, 4) else {
        return (model, 0, 0, 0, 0);
    };
    let u_fields = parse_proto_fields(usage_blob);
    let uncached_in = find_varint(&u_fields, 2).unwrap_or(0) as i64;
    let total_out = find_varint(&u_fields, 3).unwrap_or(0) as i64;
    let cached_in = find_varint(&u_fields, 5).unwrap_or(0) as i64;
    let reasoning = find_varint(&u_fields, 9).unwrap_or(0) as i64;
    (model, uncached_in, total_out, cached_in, reasoning)
}

fn usage_fields(blob: Option<&[u8]>) -> (i64, i64, i64, i64, String) {
    let Some(b) = blob else {
        return (0, 0, 0, 0, String::new());
    };
    let uf = parse_proto_fields(b);
    (
        find_varint(&uf, 2).unwrap_or(0) as i64,
        find_varint(&uf, 3).unwrap_or(0) as i64,
        find_varint(&uf, 5).unwrap_or(0) as i64,
        find_varint(&uf, 9).unwrap_or(0) as i64,
        bstr_ignore(find_bytes(&uf, 7)),
    )
}

fn gen_response_id(data: &[u8]) -> String {
    let fields = parse_proto_fields(data);
    let Some(inner) = find_bytes(&fields, 1) else {
        return String::new();
    };
    let inner_fields = parse_proto_fields(inner);
    usage_fields(find_bytes(&inner_fields, 4)).4
}

pub fn compaction_usage(payload: Option<&[u8]>) -> (i64, i64, i64, i64, String) {
    let Some(p) = payload.filter(|b| !b.is_empty()) else {
        return (0, 0, 0, 0, String::new());
    };
    let fields = parse_proto_fields(p);
    let Some(f5) = find_bytes(&fields, 5) else {
        return (0, 0, 0, 0, String::new());
    };
    let f5_fields = parse_proto_fields(f5);
    let Some(f28) = find_bytes(&f5_fields, 28) else {
        return (0, 0, 0, 0, String::new());
    };
    let f28_fields = parse_proto_fields(f28);
    usage_fields(find_bytes(&f28_fields, 2))
}

pub fn canon_tool(
    tool_name: &str,
    tool_args_json: &str,
    mcp_servers: &HashSet<String>,
) -> String {
    if tool_name == "call_mcp_tool" && !tool_args_json.is_empty() {
        if let Ok(a) = serde_json::from_str::<Value>(tool_args_json) {
            if let (Some(srv), Some(tl)) = (
                a.get("ServerName")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty()),
                a.get("ToolName")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty()),
            ) {
                return format!("mcp__{srv}__{tl}");
            }
        }
    } else if tool_name == "swarm" {
        let is_add = if !tool_args_json.is_empty() {
            serde_json::from_str::<Value>(tool_args_json)
                .ok()
                .and_then(|a| a.get("action").and_then(|v| v.as_str()).map(|s| s == "add"))
                .unwrap_or(false)
        } else {
            false
        };
        return if is_add {
            "Task".to_string()
        } else {
            "swarm".to_string()
        };
    } else if tool_name.starts_with("mcp_") && !tool_name.starts_with("mcp__") {
        let rest = &tool_name[4..];
        let mut servers: Vec<String> = MCP_KNOWN_SERVERS
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        for s in mcp_servers {
            if !servers.contains(s) {
                servers.push(s.clone());
            }
        }
        servers.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        for srv in servers {
            let underscored = srv.replace('-', "_");
            for wire in [srv.as_str(), underscored.as_str()] {
                let prefix = format!("{wire}_");
                if rest.starts_with(&prefix) && rest.len() > wire.len() + 1 {
                    return format!("mcp__{wire}__{}", &rest[wire.len() + 1..]);
                }
            }
        }
        return tool_name.to_string();
    }
    map_static_tool(tool_name).to_string()
}

pub fn mcp_servers_in(blob: &[u8]) -> HashSet<String> {
    if !blob.windows(4).any(|w| w == b"mcp(") {
        return HashSet::new();
    }
    MCP_PERM_RE
        .captures_iter(blob)
        .filter_map(|c| c.get(1))
        .filter_map(|m| std::str::from_utf8(m.as_bytes()).ok())
        .map(str::to_string)
        .collect()
}

fn first_arg(args: &Value, keys: &[&str]) -> String {
    let Some(m) = args.as_object() else {
        return String::new();
    };
    for &k in keys {
        if let Some(s) = m.get(k).and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            return s.to_string();
        }
    }
    String::new()
}

pub fn extract_user_text(payload: Option<&[u8]>) -> String {
    let Some(p) = payload.filter(|b| !b.is_empty()) else {
        return String::new();
    };
    let fields = parse_proto_fields(p);
    if let Some(f19) = find_bytes(&fields, 19) {
        let sub_fields = parse_proto_fields(f19);
        if let Some(txt) = find_bytes(&sub_fields, 2) {
            return bstr_ignore(Some(txt)).trim().to_string();
        }
        for (fnum, _, val) in &sub_fields {
            if *fnum == 3 {
                if let ProtoVal::Bytes(f3) = val {
                    let f3_fields = parse_proto_fields(f3);
                    if let Some(t) = find_bytes(&f3_fields, 1) {
                        let s = bstr_ignore(Some(t)).trim().to_string();
                        if !s.is_empty() {
                            return s;
                        }
                    }
                }
            }
        }
        return String::new();
    }

    for (fnum, wt, val) in &fields {
        if *fnum == 5 {
            continue;
        }
        if *wt == 2 {
            if let ProtoVal::Bytes(b) = val {
                for (_, swt, sval) in parse_proto_fields(b) {
                    if swt == 2 {
                        if let ProtoVal::Bytes(sb) = sval {
                            if let Ok(raw_s) = std::str::from_utf8(sb) {
                                let s = raw_s.trim();
                                if s.chars().count() > 1
                                    && !s.chars().any(|ch| {
                                        (ch as u32) < 32 && !matches!(ch, '\n' | '\r' | '\t')
                                    })
                                    && !s.starts_with('{')
                                    && !s.starts_with("type.googleapis.com")
                                    && !s.starts_with("file:///")
                                    && !UUID_RE.is_match(s)
                                {
                                    return s.to_string();
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    String::new()
}

pub fn extract_tool_calls(payload: Option<&[u8]>) -> Vec<(String, String, String)> {
    let Some(p) = payload.filter(|b| !b.is_empty()) else {
        return Vec::new();
    };
    let top = parse_proto_fields(p);
    let Some(f20) = find_bytes(&top, 20) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (fn_num, wt, val) in parse_proto_fields(f20) {
        if fn_num != 7 || wt != 2 {
            continue;
        }
        if let ProtoVal::Bytes(f7) = val {
            let sf7 = parse_proto_fields(f7);
            let name = bstr_ignore(find_bytes(&sf7, 2));
            if !name.is_empty() {
                let args = bstr_ignore(find_bytes(&sf7, 3));
                let cid = bstr_ignore(find_bytes(&sf7, 1));
                out.push((name, args, cid));
            }
        }
    }
    out
}

pub fn extract_result_call(payload: Option<&[u8]>) -> (String, String, String) {
    let Some(p) = payload.filter(|b| !b.is_empty()) else {
        return (String::new(), String::new(), String::new());
    };
    let top = parse_proto_fields(p);
    let Some(f5) = find_bytes(&top, 5) else {
        return (String::new(), String::new(), String::new());
    };
    let f5_fields = parse_proto_fields(f5);
    let Some(f4) = find_bytes(&f5_fields, 4) else {
        return (String::new(), String::new(), String::new());
    };
    let sf = parse_proto_fields(f4);
    (
        bstr_ignore(find_bytes(&sf, 2)),
        bstr_ignore(find_bytes(&sf, 3)),
        bstr_ignore(find_bytes(&sf, 1)),
    )
}

pub fn extract_tool_result(payload: Option<&[u8]>) -> (String, i64) {
    let Some(p) = payload.filter(|b| !b.is_empty()) else {
        return (String::new(), 0);
    };
    let top = parse_proto_fields(p);
    let Some(f140) = find_bytes(&top, 140) else {
        return (String::new(), 0);
    };
    let sf140 = parse_proto_fields(f140);
    let Some(f2) = find_bytes(&sf140, 2) else {
        return (String::new(), 0);
    };
    let sf2 = parse_proto_fields(f2);
    let out_text = bstr_ignore(find_bytes(&sf2, 1));
    let exit_code = EXITED_CODE_RE
        .captures(&out_text)
        .and_then(|c| c.get(1))
        .and_then(|m| m.as_str().parse::<i64>().ok())
        .unwrap_or(0);
    (out_text, exit_code)
}

pub fn result_ok(status: i64, exit_code: i64) -> bool {
    exit_code == 0 && matches!(status, 0 | 3 | 5)
}

pub fn result_failed(status: i64, exit_code: i64) -> bool {
    if exit_code == 0 && matches!(status, 1 | 2 | 6 | 9) {
        return false;
    }
    !result_ok(status, exit_code)
}

// ---------------------------------------------------------------------------
// Workspace URI & immediate-close read-only SQLite connection (#47)
// ---------------------------------------------------------------------------

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let h1 = (bytes[i + 1] as char).to_digit(16);
            let h2 = (bytes[i + 2] as char).to_digit(16);
            if let (Some(d1), Some(d2)) = (h1, h2) {
                out.push(((d1 << 4) | d2) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn normalize_workspace_uri(uri: &str) -> String {
    if uri.is_empty() {
        return String::new();
    }
    if let Some(after3) = uri.strip_prefix("file:///") {
        let unquoted3 = percent_decode(after3);
        if is_windows_path(&unquoted3) {
            let p = norm_path(&unquoted3);
            let mut chars = p.chars();
            if let Some(first) = chars.next() {
                return format!("{}{}", first.to_ascii_uppercase(), chars.as_str());
            }
            return p;
        }
        let unquoted_posix = percent_decode(&uri[7..]);
        let pb = PathBuf::from(&unquoted_posix);
        return fs::canonicalize(&pb)
            .unwrap_or(pb)
            .to_string_lossy()
            .into_owned();
    }
    let raw = uri.strip_prefix("file://").unwrap_or(uri);
    let unquoted = percent_decode(raw);
    if is_windows_path(&unquoted) {
        let p = norm_path(&unquoted);
        let mut chars = p.chars();
        if let Some(first) = chars.next() {
            return format!("{}{}", first.to_ascii_uppercase(), chars.as_str());
        }
        return p;
    }
    let pb = PathBuf::from(&unquoted);
    fs::canonicalize(&pb)
        .unwrap_or(pb)
        .to_string_lossy()
        .into_owned()
}

fn project_display_name(workspace_dir: &str) -> String {
    if workspace_dir.is_empty() {
        return "Antigravity 项目".to_string();
    }
    let base = basename_of(workspace_dir);
    if base.is_empty() {
        workspace_dir.to_string()
    } else {
        base
    }
}

/// Open an Antigravity SQLite DB strictly read-only (`SQLITE_OPEN_READ_ONLY`); dropped immediately at scope exit (`#47`).
pub fn connect_ro(path: &Path) -> rusqlite::Result<Connection> {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    Connection::open_with_flags(&resolved, flags)
}

// ---------------------------------------------------------------------------
// 5-Channel Parent Pointer Index, Summaries Cache & Multi-Root Grouping
// ---------------------------------------------------------------------------

type DbSig = (Option<(i128, u64)>, Option<(i128, u64)>);

#[derive(Clone, Default)]
struct SummariesInfo {
    parents: HashMap<String, String>,
    names: HashMap<String, String>,
    killed: HashSet<String>,
    titles: HashMap<String, String>,
    cids: HashSet<String>,
    deep: HashSet<String>,
}

static SUMMARIES_CACHE: Lazy<Mutex<HashMap<String, (DbSig, Arc<SummariesInfo>)>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
static BLOB_PARENT_CACHE: Lazy<Mutex<HashMap<String, (DbSig, String)>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

type ParentIndexKey = Vec<(String, DbSig, Option<(i128, u64)>)>;
type Parents = HashMap<String, String>;
type Children = HashMap<String, Vec<String>>;
static PARENT_INDEX_CACHE: Lazy<
    Mutex<Option<(ParentIndexKey, Arc<Parents>, Arc<Children>)>>,
> = Lazy::new(|| Mutex::new(None));

type WsCacheKey = Vec<(String, DbSig, Vec<(String, i128, u64)>)>;
static WS_CACHE: Lazy<Mutex<Option<(WsCacheKey, Vec<(String, Vec<PathBuf>)>)>>> =
    Lazy::new(|| Mutex::new(None));

pub fn reset_summaries_cache() {
    if let Ok(mut g) = SUMMARIES_CACHE.lock() {
        g.clear();
    }
    if let Ok(mut g) = BLOB_PARENT_CACHE.lock() {
        g.clear();
    }
    if let Ok(mut g) = PARENT_INDEX_CACHE.lock() {
        *g = None;
    }
    if let Ok(mut g) = WS_CACHE.lock() {
        *g = None;
    }
}

fn summaries_info(root: &Path) -> (Arc<SummariesInfo>, bool) {
    let key = normcase_path(&root.to_string_lossy());
    let summaries_db = root.join("conversation_summaries.db");
    let sig = sqlite_db_signature(&summaries_db);
    if let Ok(g) = SUMMARIES_CACHE.lock() {
        if let Some((csig, info)) = g.get(&key) {
            if *csig == sig {
                return (info.clone(), true);
            }
        }
    }

    let mut info = SummariesInfo::default();
    let mut cacheable = true;

    if summaries_db.is_file() {
        let read_res = (|| -> rusqlite::Result<()> {
            let conn = connect_ro(&summaries_db)?;
            let mut cols = HashSet::new();
            {
                let mut stmt = conn.prepare("PRAGMA table_info(conversation_summaries)")?;
                let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
                for col in rows.flatten() {
                    cols.insert(col);
                }
            }
            let opt_cols: Vec<&str> = [
                "parent_conversation_id",
                "agent_name",
                "killed",
                "title",
                "nesting_depth",
            ]
            .into_iter()
            .filter(|c| cols.contains(*c))
            .collect();

            if !cols.is_empty() {
                let mut sel = vec!["conversation_id"];
                sel.extend_from_slice(&opt_cols);
                let sql = format!("SELECT {} FROM conversation_summaries", sel.join(", "));
                let mut stmt = conn.prepare(&sql)?;
                let mut rows = stmt.query([])?;
                while let Some(row) = rows.next()? {
                    let cid: String = row.get::<_, Option<String>>(0)?.unwrap_or_default();
                    if cid.is_empty() {
                        continue;
                    }
                    info.cids.insert(cid.clone());
                    for (idx, &cname) in opt_cols.iter().enumerate() {
                        let col_idx = idx + 1;
                        match cname {
                            "parent_conversation_id" => {
                                if let Ok(Some(par)) = row.get::<_, Option<String>>(col_idx) {
                                    if !par.is_empty() && par != cid {
                                        info.parents.insert(cid.clone(), par);
                                    }
                                }
                            }
                            "agent_name" => {
                                if let Ok(Some(an)) = row.get::<_, Option<String>>(col_idx) {
                                    if !an.is_empty() {
                                        info.names.insert(cid.clone(), an);
                                    }
                                }
                            }
                            "killed" => {
                                let k = row
                                    .get::<_, Option<i64>>(col_idx)
                                    .ok()
                                    .flatten()
                                    .unwrap_or(0);
                                if k != 0 {
                                    info.killed.insert(cid.clone());
                                }
                            }
                            "title" => {
                                if let Ok(Some(t)) = row.get::<_, Option<String>>(col_idx) {
                                    let trimmed = t.trim();
                                    if !trimmed.is_empty() {
                                        info.titles.insert(cid.clone(), trimmed.to_string());
                                    }
                                }
                            }
                            "nesting_depth" => {
                                let depth = row
                                    .get::<_, Option<i64>>(col_idx)
                                    .ok()
                                    .flatten()
                                    .unwrap_or(0);
                                if depth > 0 {
                                    info.deep.insert(cid.clone());
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }

            let has_cp = conn
                .query_row(
                    "SELECT 1 FROM sqlite_master WHERE type='table' AND name='conversation_parents'",
                    [],
                    |_| Ok(()),
                )
                .is_ok();
            if has_cp {
                let mut stmt =
                    conn.prepare("SELECT conversation_id, parent_id FROM conversation_parents")?;
                let pairs = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                        r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    ))
                })?;
                for (cid2, par2) in pairs.flatten() {
                    if !cid2.is_empty() && !par2.is_empty() && par2 != cid2 {
                        info.parents.entry(cid2).or_insert(par2);
                    }
                }
            }
            Ok(())
        })();

        if let Err(err) = read_res {
            let msg = err.to_string().to_lowercase();
            if !msg.contains("no such column") && !msg.contains("no such table") {
                cacheable = false;
            }
        }
    }

    let info = Arc::new(info);
    if cacheable {
        if let Ok(mut g) = SUMMARIES_CACHE.lock() {
            g.insert(key, (sig, info.clone()));
        }
    }
    (info, cacheable)
}

fn blob_parent(db: &Path) -> Option<String> {
    let key = normcase_path(&db.to_string_lossy());
    let sig = sqlite_db_signature(db);
    if let Ok(g) = BLOB_PARENT_CACHE.lock() {
        if let Some((csig, par)) = g.get(&key) {
            if *csig == sig {
                return Some(par.clone());
            }
        }
    }

    let stem = db
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut par = String::new();
    let res = (|| -> rusqlite::Result<()> {
        let conn = connect_ro(db)?;
        if let Ok(blob) = conn.query_row(
            "SELECT data FROM trajectory_metadata_blob WHERE id='main'",
            [],
            |r| r.get::<_, Vec<u8>>(0),
        ) {
            let fields = parse_proto_fields(&blob);
            for fn_num in [5u64, 6u64] {
                if let Some(v) = find_bytes(&fields, fn_num) {
                    let s = bstr_ignore(Some(v)).trim().to_string();
                    if !s.is_empty() {
                        par = s;
                        break;
                    }
                }
            }
        }
        if par.is_empty() || par == stem {
            let has_pref = conn
                .query_row(
                    "SELECT 1 FROM sqlite_master WHERE type='table' AND name='parent_references'",
                    [],
                    |_| Ok(()),
                )
                .is_ok();
            if has_pref {
                let mut stmt = conn.prepare("SELECT data FROM parent_references")?;
                let rows = stmt.query_map([], |r| r.get::<_, Option<Vec<u8>>>(0))?;
                for pdata in rows.flatten().flatten() {
                    if pdata.is_empty() {
                        continue;
                    }
                    let fields = parse_proto_fields(&pdata);
                    if let Some(v) = find_bytes(&fields, 6) {
                        let s = bstr_ignore(Some(v)).trim().to_string();
                        if !s.is_empty() && s != stem {
                            par = s;
                            break;
                        }
                    }
                }
            }
        }
        Ok(())
    })();

    if let Err(err) = res {
        if !err.to_string().to_lowercase().contains("no such table") {
            return None;
        }
    }
    if par == stem {
        par.clear();
    }
    if let Ok(mut g) = BLOB_PARENT_CACHE.lock() {
        g.insert(key, (sig, par.clone()));
    }
    Some(par)
}

pub fn parent_index_full() -> (HashMap<String, String>, HashMap<String, Vec<String>>) {
    let (parents, children) = shared_parent_index(&antigravity_roots());
    ((*parents).clone(), (*children).clone())
}

fn shared_parent_index(roots: &[PathBuf]) -> (Arc<Parents>, Arc<Children>) {
    let key: ParentIndexKey = roots
        .iter()
        .map(|r| {
            (
                normcase_path(&r.to_string_lossy()),
                sqlite_db_signature(&r.join("conversation_summaries.db")),
                stat_signature(&r.join("conversations")),
            )
        })
        .collect();

    if let Ok(g) = PARENT_INDEX_CACHE.lock() {
        if let Some((ref ckey, ref parents, ref children)) = *g {
            if ckey == &key {
                return (parents.clone(), children.clone());
            }
        }
    }

    let mut cacheable = true;
    let mut parents: HashMap<String, String> = HashMap::new();
    let mut known: HashSet<String> = HashSet::new();
    let mut workerish: HashSet<String> = HashSet::new();

    for root in roots {
        let (info, ok) = summaries_info(root);
        if !ok {
            cacheable = false;
        }
        parents.extend(info.parents.clone());
        known.extend(info.cids.iter().cloned());
        workerish.extend(info.names.keys().cloned());
        workerish.extend(info.killed.iter().cloned());
        workerish.extend(info.deep.iter().cloned());
    }

    for root in roots {
        let Ok(rd) = fs::read_dir(root.join("conversations")) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.ends_with(".db") {
                continue;
            }
            let cid = &name[..name.len() - 3];
            if parents.contains_key(cid) || (known.contains(cid) && !workerish.contains(cid)) {
                continue;
            }
            match blob_parent(&p) {
                None => cacheable = false,
                Some(par) if !par.is_empty() => {
                    parents.insert(cid.to_string(), par);
                }
                Some(_) => {}
            }
        }
    }

    let mut children: HashMap<String, Vec<String>> = HashMap::new();
    for (cid, par) in &parents {
        children.entry(par.clone()).or_default().push(cid.clone());
    }
    for list in children.values_mut() {
        list.sort();
    }

    let parents = Arc::new(parents);
    let children = Arc::new(children);
    if cacheable {
        if let Ok(mut g) = PARENT_INDEX_CACHE.lock() {
            *g = Some((key, parents.clone(), children.clone()));
        }
    }
    (parents, children)
}

pub fn session_title(cid: &str) -> String {
    for root in antigravity_roots() {
        if let Some(t) = summaries_info(&root).0.titles.get(cid) {
            if !t.is_empty() {
                return t.clone();
            }
        }
    }
    String::new()
}

pub fn killed_subagent_cids() -> HashSet<String> {
    let mut out = HashSet::new();
    for root in antigravity_roots() {
        out.extend(summaries_info(&root).0.killed.iter().cloned());
    }
    out
}

pub fn killed_subagent_count(path: &Path) -> i64 {
    child_details(&subagent_dbs(path)).0
}

/// Resolve both annotations from the same descendant list as the usage scan.
pub(crate) fn child_details(subs: &[PathBuf]) -> (i64, Vec<String>) {
    if subs.is_empty() {
        return (0, Vec::new());
    }
    let summaries: Vec<_> = antigravity_roots().iter().map(|r| summaries_info(r).0).collect();
    let mut killed = 0;
    let mut names = Vec::new();
    for stem in subs.iter().filter_map(|p| p.file_stem()?.to_str()) {
        if summaries.iter().any(|s| s.killed.contains(stem)) {
            killed += 1;
        }
        if let Some(name) = summaries.iter().rev().find_map(|s| s.names.get(stem)) {
            if !name.is_empty() && name != "self" {
                names.push(name.clone());
            }
        }
    }
    (killed, names)
}

pub fn subagent_names(path: &Path) -> Vec<String> {
    child_details(&subagent_dbs(path)).1
}

fn is_subagent_cid(cid: &str, index: &HashMap<String, String>, roots: &[PathBuf]) -> bool {
    let Some(par) = index.get(cid).filter(|s| !s.is_empty()) else {
        return false;
    };
    let db_name = format!("{par}.db");
    roots
        .iter()
        .any(|r| r.join("conversations").join(&db_name).is_file())
}

/// Descendant subagent conversation `.db` files of `path` across all Antigravity roots, sorted by stem.
pub fn subagent_dbs(path: &Path) -> Vec<PathBuf> {
    if !path.is_file() {
        return Vec::new();
    }
    let Some(root_stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return Vec::new();
    };
    let roots = antigravity_roots();
    let (_, by_parent) = shared_parent_index(&roots);
    let conv_dirs: Vec<PathBuf> = roots.into_iter().map(|r| r.join("conversations")).collect();

    let mut visited: HashSet<String> = HashSet::new();
    visited.insert(root_stem.to_string());
    let mut queue: VecDeque<String> = VecDeque::new();
    queue.push_back(root_stem.to_string());
    let mut out: Vec<PathBuf> = Vec::new();

    while let Some(cur) = queue.pop_front() {
        let Some(children) = by_parent.get(&cur) else {
            continue;
        };
        for cid in children {
            if !visited.insert(cid.clone()) {
                continue;
            }
            let db_name = format!("{cid}.db");
            let cands: Vec<PathBuf> = conv_dirs
                .iter()
                .map(|d| d.join(&db_name))
                .filter(|p| p.is_file())
                .collect();
            if !cands.is_empty() {
                let best = if cands.len() == 1 {
                    cands.into_iter().next().unwrap()
                } else {
                    cands
                        .into_iter()
                        .max_by_key(|p| stat_signature(p).map(|(mt, _)| mt).unwrap_or(0))
                        .unwrap()
                };
                out.push(best);
                queue.push_back(cid.clone());
            }
        }
    }

    out.sort_by(|a, b| a.file_stem().cmp(&b.file_stem()));
    out
}

fn conv_listing_sig(root: &Path) -> Vec<(String, i128, u64)> {
    let Ok(rd) = fs::read_dir(root.join("conversations")) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for e in rd.flatten() {
        let p = e.path();
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.ends_with(".db") && !name.ends_with(".db-wal") {
            continue;
        }
        if let Some((mt, sz)) = stat_signature(&p) {
            items.push((name.to_string(), mt, sz));
        }
    }
    items.sort();
    items
}

fn root_entries(root: &Path) -> (Vec<(String, Vec<String>)>, bool) {
    let mut entries: Vec<(String, Vec<String>)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut clean = true;

    let summaries_db = root.join("conversation_summaries.db");
    if summaries_db.is_file() {
        let res = (|| -> rusqlite::Result<()> {
            let conn = connect_ro(&summaries_db)?;
            let mut stmt = conn.prepare(
                "SELECT conversation_id, workspace_uris FROM conversation_summaries \
                 ORDER BY last_modified_time DESC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                ))
            })?;
            for item in rows {
                let (cid, uris_raw) = item?;
                if cid.is_empty() || uris_raw.is_empty() {
                    continue;
                }
                let uris: Vec<String> =
                    serde_json::from_str::<Vec<String>>(&uris_raw).unwrap_or_else(|_| vec![uris_raw]);
                let mut wss = Vec::new();
                for u in uris {
                    let ws = normalize_workspace_uri(&u);
                    if !ws.is_empty() && !wss.contains(&ws) {
                        wss.push(ws);
                    }
                }
                if !wss.is_empty() {
                    seen.insert(cid.clone());
                    entries.push((cid, wss));
                }
            }
            Ok(())
        })();
        if res.is_err() {
            clean = false;
        }
    }

    let conv_dir = root.join("conversations");
    if !conv_dir.is_dir() {
        return (entries, clean);
    }
    let Ok(rd) = fs::read_dir(&conv_dir) else {
        return (entries, clean);
    };
    let mut db_files: Vec<(i128, PathBuf)> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("db"))
        .map(|p| {
            let mt = stat_signature(&p).map(|(m, _)| m).unwrap_or(0);
            (mt, p)
        })
        .collect();
    db_files.sort_by(|a, b| b.0.cmp(&a.0));

    for (_, db_file) in db_files {
        let Some(stem) = db_file.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if seen.contains(stem) {
            continue;
        }
        let res = (|| -> rusqlite::Result<Option<String>> {
            let conn = connect_ro(&db_file)?;
            let mut stmt =
                conn.prepare("SELECT data FROM trajectory_metadata_blob WHERE id='main'")?;
            let mut rows = stmt.query([])?;
            if let Some(row) = rows.next()? {
                let blob: Vec<u8> = row.get(0)?;
                if let Some(m) = FILE_URI_RE.find(&blob) {
                    let uri = bstr_ignore(Some(m.as_bytes()));
                    let ws = normalize_workspace_uri(&uri);
                    if !ws.is_empty() {
                        return Ok(Some(ws));
                    }
                }
            }
            Ok(None)
        })();
        match res {
            Ok(Some(ws)) => {
                seen.insert(stem.to_string());
                entries.push((stem.to_string(), vec![ws]));
            }
            Ok(None) => {}
            Err(_) => {
                clean = false;
            }
        }
    }

    (entries, clean)
}

fn workspace_sessions_ordered() -> Vec<(String, Vec<PathBuf>)> {
    let roots = antigravity_roots();
    let key: WsCacheKey = roots
        .iter()
        .map(|r| {
            (
                normcase_path(&r.to_string_lossy()),
                sqlite_db_signature(&r.join("conversation_summaries.db")),
                conv_listing_sig(r),
            )
        })
        .collect();

    if let Ok(g) = WS_CACHE.lock() {
        if let Some((ref ckey, ref groups)) = *g {
            if ckey == &key {
                return groups.clone();
            }
        }
    }

    let mut all_entries: Vec<(String, Vec<String>)> = Vec::new();
    let mut best: HashMap<String, (i128, PathBuf)> = HashMap::new();
    let mut clean = true;
    let (index, _) = shared_parent_index(&roots);

    for root in &roots {
        let conv_dir = root.join("conversations");
        let (r_entries, r_clean) = root_entries(root);
        clean = clean && r_clean;
        for (cid, wss) in r_entries {
            if is_subagent_cid(&cid, &index, &roots) {
                continue;
            }
            all_entries.push((cid.clone(), wss));
            let p = conv_dir.join(format!("{cid}.db"));
            if !p.is_file() {
                continue;
            }
            let Some((mt, _)) = stat_signature(&p) else {
                continue;
            };
            match best.get(&cid) {
                None => {
                    best.insert(cid, (mt, p));
                }
                Some((prev_mt, _)) if mt > *prev_mt => {
                    best.insert(cid, (mt, p));
                }
                _ => {}
            }
        }
    }

    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, Vec<PathBuf>> = HashMap::new();
    let mut canon: HashMap<String, String> = HashMap::new();

    for (cid, wss) in all_entries {
        let chosen = best.get(&cid).map(|(_, p)| p);
        for ws in wss {
            let nc = normcase_path(&ws);
            let ws_key = canon.entry(nc).or_insert_with(|| ws.clone()).clone();
            if !groups.contains_key(&ws_key) {
                order.push(ws_key.clone());
            }
            let lst = groups.entry(ws_key).or_default();
            if let Some(p) = chosen {
                if !lst.contains(p) {
                    lst.push(p.clone());
                }
            }
        }
    }

    let out: Vec<(String, Vec<PathBuf>)> = order
        .into_iter()
        .map(|ws| {
            let ps = groups.remove(&ws).unwrap_or_default();
            (ws, ps)
        })
        .collect();

    if clean {
        if let Ok(mut g) = WS_CACHE.lock() {
            *g = Some((key, out.clone()));
        }
    }
    out
}

pub fn workspace_sessions() -> HashMap<String, Vec<PathBuf>> {
    workspace_sessions_ordered().into_iter().collect()
}

/// A conversation may be listed under multiple workspaces. Only for additive
/// reports, assign each physical DB to the first declared workspace in scope.
/// Never modify the per-workspace discovery index used by the explorer.
pub(crate) fn deduplicate_rollup_refs(refs: &mut Vec<ProjectRef>) {
    let mut memberships: HashMap<PathBuf, Vec<usize>> = HashMap::new();
    for (idx, r) in refs.iter_mut().enumerate() {
        if r.source != "antigravity" {
            continue;
        }
        if r.session_paths.is_empty() {
            r.session_paths = discover_sessions_for_ref(r);
        }
        for path in &r.session_paths {
            memberships.entry(path.clone()).or_default().push(idx);
        }
    }
    for (path, indices) in memberships.into_iter().filter(|(_, ids)| ids.len() > 1) {
        let workspaces = declared_workspaces(&path).unwrap_or_default();
        let owner = indices.iter().copied().min_by_key(|&idx| {
            let cwd = normcase_path(refs[idx].cwd.as_deref().unwrap_or(""));
            let rank = workspaces.iter().position(|ws| *ws == cwd).unwrap_or(usize::MAX);
            (rank, cwd)
        });
        for idx in indices {
            if Some(idx) != owner {
                refs[idx].session_paths.retain(|p| p != &path);
            }
        }
    }
    // Empty paths otherwise trigger rediscovery and put duplicate sessions back.
    refs.retain(|r| r.source != "antigravity" || !r.session_paths.is_empty());
}

fn declared_workspaces(path: &Path) -> Option<Vec<String>> {
    let db = path.parent()?.parent()?.join("conversation_summaries.db");
    let conn = connect_ro(&db).ok()?;
    let raw: String = conn.query_row(
        "SELECT workspace_uris FROM conversation_summaries WHERE conversation_id = ?1",
        [path.file_stem()?.to_str()?],
        |row| row.get(0),
    ).ok()?;
    let uris = serde_json::from_str::<Vec<String>>(&raw).unwrap_or_else(|_| vec![raw]);
    Some(uris.iter().map(|uri| normcase_path(&normalize_workspace_uri(uri))).collect())
}

#[cfg(test)]
mod rollup_tests {
    use super::*;

    #[test]
    fn shared_conversation_follows_declared_order_within_selected_scope() {
        let root = std::env::temp_dir().join(format!("agy_rollup_{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let db_path = root.join("conversation_summaries.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(r#"
            CREATE TABLE conversation_summaries(conversation_id, workspace_uris);
            INSERT INTO conversation_summaries VALUES ('same', '["file:///C:/z","file:///C:/a"]');
        "#).unwrap();
        drop(conn);
        let project = |key: &str| ProjectRef {
            source: "antigravity".into(),
            key: key.into(),
            display_name: key.into(),
            cwd: Some(normalize_workspace_uri(&format!("file:///C:/{key}"))),
            path: None,
            session_paths: vec![root.join("conversations/same.db")],
            config_root: None,
        };
        let mut both = vec![project("a"), project("z")];
        let mut subset = vec![project("a")];
        deduplicate_rollup_refs(&mut both);
        deduplicate_rollup_refs(&mut subset);
        fs::remove_file(db_path).unwrap();
        fs::remove_dir(&root).unwrap();
        assert_eq!(both, [project("z")]);
        assert_eq!(subset, [project("a")]);
    }
}

pub fn list_project_refs() -> Vec<ProjectRef> {
    let ws_list = workspace_sessions_ordered();
    let mut name_counts: HashMap<String, usize> = HashMap::new();
    for (ws, _) in &ws_list {
        let disp = project_display_name(ws);
        *name_counts.entry(disp.to_lowercase()).or_insert(0) += 1;
    }

    let mut refs = Vec::new();
    let fallback_conv = antigravity_conversations_dir();
    for (ws, paths) in ws_list {
        let base_disp = project_display_name(&ws);
        let collides = name_counts
            .get(&base_disp.to_lowercase())
            .copied()
            .unwrap_or(0)
            > 1;
        let (key, disp) = if collides {
            let norm_ws = crate::parse_util::norm_path(&ws);
            let trimmed = norm_ws.trim_end_matches(['/', '\\']);
            let parent = trimmed
                .rsplit_once(['/', '\\'])
                .map(|(p, _)| basename_of(p))
                .unwrap_or_default();
            let disp_label = if parent.is_empty() {
                base_disp.clone()
            } else {
                format!("{parent}/{base_disp}")
            };
            let mut h: u64 = 0xcbf29ce484222325;
            for b in normcase_path(&ws).as_bytes() {
                h ^= u64::from(*b);
                h = h.wrapping_mul(0x100000001b3);
            }
            (format!("{base_disp}::{h:08x}"), disp_label)
        } else {
            (base_disp.clone(), base_disp)
        };
        let dir_path = paths
            .first()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| fallback_conv.clone());
        refs.push(ProjectRef {
            source: "antigravity".to_string(),
            key,
            display_name: disp,
            cwd: Some(ws),
            path: Some(dir_path),
            session_paths: paths,
            config_root: None,
        });
    }
    refs.sort_by_key(|r| r.display_name.to_lowercase());
    refs
}

pub fn resolve_project(project: &str) -> Option<ProjectRef> {
    let refs = list_project_refs();
    for r in &refs {
        if r.key == project || r.display_name == project {
            return Some(r.clone());
        }
    }
    let needle = project.to_lowercase();
    let matches: Vec<&ProjectRef> = refs
        .iter()
        .filter(|r| {
            r.key.to_lowercase().contains(&needle)
                || r.display_name.to_lowercase().contains(&needle)
                || r.cwd
                    .as_ref()
                    .map(|c| c.to_lowercase().contains(&needle))
                    .unwrap_or(false)
        })
        .collect();
    if matches.len() == 1 {
        Some(matches[0].clone())
    } else {
        None
    }
}

pub fn discover_sessions_for_ref(r: &ProjectRef) -> Vec<PathBuf> {
    if !r.session_paths.is_empty() {
        return r
            .session_paths
            .iter()
            .filter(|p| p.is_file())
            .cloned()
            .collect();
    }
    workspace_sessions()
        .remove(r.cwd.as_deref().unwrap_or(""))
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p.is_file())
        .collect()
}

pub fn discover_sessions(project: &str) -> Vec<PathBuf> {
    resolve_project(project)
        .map(|r| discover_sessions_for_ref(&r))
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Metadata, Metering, and LOC Replay
// ---------------------------------------------------------------------------

pub fn read_session_meta(path: &Path) -> SessionMeta {
    let session_id = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut fallback_title: Option<String> = None;
    let mut cwd: Option<String> = None;

    if let Ok(conn) = connect_ro(path) {
        if let Ok(blob) = conn.query_row(
            "SELECT data FROM trajectory_metadata_blob WHERE id='main'",
            [],
            |r| r.get::<_, Vec<u8>>(0),
        ) {
            if let Some(m) = FILE_URI_RE.find(&blob) {
                let ws = normalize_workspace_uri(&bstr_ignore(Some(m.as_bytes())));
                if !ws.is_empty() {
                    cwd = Some(ws);
                }
            }
        }
        if let Ok(mut stmt) = conn.prepare(
            "SELECT step_type, step_payload FROM steps ORDER BY idx ASC LIMIT 5",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, Option<i64>>(0)?.unwrap_or(0),
                    r.get::<_, Option<Vec<u8>>>(1)?,
                ))
            }) {
                for (stype, payload) in rows.flatten() {
                    if fallback_title.is_none() && stype == 14 {
                        let txt = extract_user_text(payload.as_deref());
                        if !txt.is_empty() {
                            fallback_title = Some(txt.chars().take(80).collect());
                        }
                    }
                }
            }
        }
    }

    let sum_title = session_title(&session_id);
    let title = if !sum_title.is_empty() {
        Some(sum_title)
    } else {
        fallback_title
    };
    let roots = antigravity_roots();
    let (index, _) = shared_parent_index(&roots);
    let is_subagent = is_subagent_cid(&session_id, &index, &roots);

    SessionMeta {
        session_id: Some(session_id),
        cwd,
        title,
        path: path.to_path_buf(),
        is_subagent,
        entrypoint: Some("agy".to_string()),
        source: "antigravity".to_string(),
        ..SessionMeta::default()
    }
}

/// Combined single-pass `(TokenUsage, (SessionLoc, has_signal), user_messages)` with subagent folding.
pub fn scan_usage_loc(
    path: &Path,
    cancel_check: Option<&dyn Fn() -> bool>,
) -> (TokenUsage, (SessionLoc, bool), Vec<(String, Option<i64>)>) {
    scan_with_children(path, &subagent_dbs(path), cancel_check)
}

pub(crate) fn scan_with_children(
    path: &Path,
    subs: &[PathBuf],
    cancel_check: Option<&dyn Fn() -> bool>,
) -> (TokenUsage, (SessionLoc, bool), Vec<(String, Option<i64>)>) {
    let (u, sloc, has_signal, msgs) = scan_single(path, false, cancel_check);
    if subs.is_empty() {
        return (u, (sloc, has_signal), msgs);
    }
    let mut slocs = Vec::new();
    if has_signal {
        slocs.push(sloc);
    }
    let mut any_signal = has_signal;
    let mut usages = vec![u];
    for sub in subs {
        if cancel_check.is_some_and(|check| check()) {
            break;
        }
        let (su, sl, hs, _) = scan_single(sub, true, cancel_check);
        usages.push(su);
        if hs {
            slocs.push(sl);
            any_signal = true;
        }
    }
    let u = TokenUsage::merge_many(&usages);
    if slocs.is_empty() {
        return (u, (SessionLoc::default(), false), msgs);
    }
    (u, (merge_session_locs(&slocs), any_signal), msgs)
}

fn scan_single(
    path: &Path,
    is_sub: bool,
    cancel_check: Option<&dyn Fn() -> bool>,
) -> (TokenUsage, SessionLoc, bool, Vec<(String, Option<i64>)>) {
    let mut acc = LocAccumulator::new();
    let mut has_signal = false;
    let mut msgs = Vec::new();
    let u = aggregate_single_impl(
        path,
        is_sub,
        Some((&mut acc, &mut has_signal)),
        Some(&mut msgs),
        cancel_check,
    );
    (u, acc.finish(), has_signal, msgs)
}

pub fn aggregate_usage(path: &Path, cancel_check: Option<&dyn Fn() -> bool>) -> TokenUsage {
    let mut u = aggregate_single_impl(path, false, None, None, cancel_check);
    for sub in subagent_dbs(path) {
        let su = aggregate_single_impl(&sub, true, None, None, cancel_check);
        u = u.merge(&su);
    }
    u
}

pub fn summaries_parents(root: &Path) -> HashMap<String, String> {
    summaries_info(root).0.parents.clone()
}

pub fn aggregate_single(path: &Path) -> TokenUsage {
    aggregate_single_impl(path, false, None, None, None)
}

fn aggregate_single_impl(
    path: &Path,
    is_sub: bool,
    mut loc_ctx: Option<(&mut LocAccumulator, &mut bool)>,
    mut user_msgs_out: Option<&mut Vec<(String, Option<i64>)>>,
    cancel_check: Option<&dyn Fn() -> bool>,
) -> TokenUsage {
    let mut u = TokenUsage::default();
    if !path.is_file() {
        return u;
    }
    let Ok(conn) = connect_ro(path) else {
        return u;
    };

    let mut decoded_gens: Vec<(String, i64, i64, i64, i64)> = Vec::new();
    let mut gen_ids: HashSet<String> = HashSet::new();
    let mut mcp_servers: HashSet<String> = HashSet::new();

    if let Ok(mut stmt) = conn.prepare("SELECT idx, data FROM gen_metadata ORDER BY idx ASC") {
        if let Ok(rows) = stmt.query_map([], |r| r.get::<_, Option<Vec<u8>>>(1)) {
            for data in rows.flatten().flatten() {
                if cancel_check.map_or(false, |chk| chk()) {
                    return u;
                }
                if data.is_empty() {
                    continue;
                }
                mcp_servers.extend(mcp_servers_in(&data));
                let rid = gen_response_id(&data);
                if !rid.is_empty() {
                    gen_ids.insert(rid);
                }
                let (model, uncached_in, total_out, cached_in, reasoning) =
                    decode_gen_metadata(&data);
                let total_in = uncached_in + cached_in;
                decoded_gens.push((model.clone(), uncached_in, total_out, cached_in, reasoning));
                if total_in == 0 && total_out == 0 {
                    u.empty_usage_skipped += 1;
                    continue;
                }

                u.input_tokens += uncached_in;
                u.output_tokens += total_out;
                u.cache_read_input_tokens += cached_in;
                u.reasoning_output_tokens += reasoning;
                u.peak_input_tokens = u.peak_input_tokens.max(total_in);

                let norm_m = if !model.is_empty() {
                    let nm = pricing::normalize(&model);
                    u.models.insert(nm.clone());
                    nm
                } else {
                    String::new()
                };
                let mu = u.bucket(&norm_m);
                mu.input_tokens += uncached_in;
                mu.output_tokens += total_out;
                mu.cache_read_input_tokens += cached_in;
            }
        }
    }

    let mut first_ts: Option<f64> = None;
    let mut last_ts: Option<f64> = None;
    let mut current_turn = -1i64;
    let mut seen_calls: HashSet<String> = HashSet::new();
    let mut call_id_to_tool: HashMap<String, String> = HashMap::new();
    let mut pending_loc_calls: Vec<(String, String, String)> = Vec::new();
    let mut compaction_extra_stats: Vec<TurnStat> = Vec::new();

    let record_call =
        |u: &mut TokenUsage, name: &str, args_json: &str, current_turn: i64| -> String {
            let ct = canon_tool(name, args_json, &mcp_servers);
            *u.tool_calls.entry(ct.clone()).or_insert(0) += 1;
            let fp_hint = if !args_json.is_empty() {
                serde_json::from_str::<Value>(args_json)
                    .ok()
                    .map(|a| {
                        first_arg(
                            &a,
                            &["TargetFile", "AbsolutePath", "Path", "file_path", "path"],
                        )
                    })
                    .unwrap_or_default()
            } else {
                String::new()
            };
            u.tool_ops.push(ToolOp::new(current_turn.max(0), ct.clone(), fp_hint));
            ct
        };

    if let Ok(mut stmt) = conn.prepare(
        "SELECT step_type, status, metadata, step_payload FROM steps ORDER BY idx ASC",
    ) {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, Option<i64>>(0)?.unwrap_or(0),
                r.get::<_, Option<i64>>(1)?.unwrap_or(0),
                r.get::<_, Option<Vec<u8>>>(2)?,
                r.get::<_, Option<Vec<u8>>>(3)?,
            ))
        }) {
            for item in rows.flatten() {
                if cancel_check.map_or(false, |chk| chk()) {
                    return u;
                }
                let (stype, status, meta, payload) = item;
                let ts = decode_timestamp(meta.as_deref());
                if let Some(t) = ts {
                    if first_ts.is_none() {
                        first_ts = Some(t);
                    }
                    last_ts = Some(t);
                }
                let ts_ms = ts.map(|t| (t * 1000.0) as i64);

                match stype {
                    14 => {
                        if is_sub {
                            continue;
                        }
                        let txt = extract_user_text(payload.as_deref());
                        if is_machine_orchestration_text(&txt) {
                            continue;
                        }
                        if let Some(out) = user_msgs_out.as_deref_mut() {
                            if !txt.is_empty() {
                                out.push((txt.clone(), ts_ms));
                            }
                        }
                        u.user_msgs += 1;
                        if u.first_prompt_chars == 0 && !txt.is_empty() {
                            u.first_prompt_chars = txt.chars().count() as i64;
                        }
                        if is_slash_command(&txt) {
                            u.slash_command_count += 1;
                        }
                        if is_correction(&txt) {
                            u.correction_msg_count += 1;
                        }
                    }
                    15 => {
                        current_turn += 1;
                        u.assistant_msgs += 1;
                        let calls = extract_tool_calls(payload.as_deref());
                        for (tool_name, tool_args_json, call_id) in &calls {
                            if !call_id.is_empty() {
                                seen_calls.insert(call_id.clone());
                            }
                            let ct = record_call(&mut u, tool_name, tool_args_json, current_turn);
                            if !call_id.is_empty() {
                                call_id_to_tool.insert(call_id.clone(), ct);
                            }
                        }
                        let n_calls = calls.len() as i64;
                        if loc_ctx.is_some() {
                            pending_loc_calls.extend(calls);
                        }
                        u.turn_stats.push(TurnStat {
                            turn: current_turn,
                            ts: ts_ms,
                            tool_calls: n_calls,
                            errors: 0,
                            user_turn: Some(if u.user_msgs > 0 { u.user_msgs } else { 1 }),
                            ..TurnStat::default()
                        });
                    }
                    132 => {
                        let (r_name, r_args, r_cid) = extract_result_call(payload.as_deref());
                        if !r_name.is_empty() && !r_cid.is_empty() && seen_calls.insert(r_cid.clone())
                        {
                            let ct = record_call(&mut u, &r_name, &r_args, current_turn);
                            call_id_to_tool.insert(r_cid.clone(), ct);
                            if let Some(last) = u.turn_stats.last_mut() {
                                last.tool_calls += 1;
                            }
                        }
                        let (_, exit_code) = extract_tool_result(payload.as_deref());
                        if result_failed(status, exit_code) {
                            u.tool_errors += 1;
                            if let Some(last) = u.turn_stats.last_mut() {
                                last.errors += 1;
                            }
                            let err_tool = if !r_cid.is_empty() {
                                call_id_to_tool.get(&r_cid).cloned()
                            } else {
                                None
                            }
                            .or_else(|| {
                                if !r_name.is_empty() {
                                    Some(canon_tool(&r_name, &r_args, &mcp_servers))
                                } else {
                                    None
                                }
                            });
                            if let Some(et) = err_tool {
                                *u.tool_errors_by_tool.entry(et).or_insert(0) += 1;
                            }
                        }
                        if let Some((ref mut loc_acc, ref mut has_sig)) = loc_ctx {
                            let (mut tname, mut targs) = (r_name, r_args);
                            if !tname.is_empty() {
                                if !r_cid.is_empty() {
                                    pending_loc_calls.retain(|c| c.2 != r_cid);
                                }
                            } else if !pending_loc_calls.is_empty() {
                                let popped = pending_loc_calls.remove(0);
                                tname = popped.0;
                                targs = popped.1;
                            }
                            if !tname.is_empty() && matches!(status, 0 | 3 | 5) {
                                replay_agy_edit(loc_acc, has_sig, &tname, &targs, current_turn);
                            }
                        }
                    }
                    23 => {
                        u.compaction_count += 1;
                        u.compaction_turns.push(current_turn + 1);
                        let (c_unc, c_out, c_cached, c_reas, c_rid) =
                            compaction_usage(payload.as_deref());
                        if (c_unc != 0 || c_out != 0 || c_cached != 0)
                            && !(!c_rid.is_empty() && gen_ids.contains(&c_rid))
                        {
                            if !c_rid.is_empty() {
                                gen_ids.insert(c_rid);
                            }
                            u.input_tokens += c_unc;
                            u.output_tokens += c_out;
                            u.cache_read_input_tokens += c_cached;
                            u.reasoning_output_tokens += c_reas;
                            u.peak_input_tokens = u.peak_input_tokens.max(c_unc + c_cached);

                            let mut prev_model = String::new();
                            if !decoded_gens.is_empty() && current_turn >= 0 {
                                let start_idx =
                                    (current_turn as usize).min(decoded_gens.len() - 1);
                                for gi in (0..=start_idx).rev() {
                                    if !decoded_gens[gi].0.is_empty() {
                                        prev_model = decoded_gens[gi].0.clone();
                                        break;
                                    }
                                }
                            }
                            if prev_model.is_empty() {
                                if let Some((m, _, _, _, _)) =
                                    decoded_gens.iter().find(|g| !g.0.is_empty())
                                {
                                    prev_model = m.clone();
                                }
                            }
                            let norm_prev = if prev_model.is_empty() {
                                String::new()
                            } else {
                                pricing::normalize(&prev_model)
                            };
                            let mu = u.bucket(&norm_prev);
                            mu.input_tokens += c_unc;
                            mu.output_tokens += c_out;
                            mu.cache_read_input_tokens += c_cached;
                            compaction_extra_stats.push(TurnStat {
                                turn: current_turn.max(0),
                                ts: ts_ms,
                                input_tokens: c_unc,
                                cache_read: c_cached,
                                output_tokens: c_out,
                                model: norm_prev,
                                user_turn: Some(if u.user_msgs > 0 { u.user_msgs } else { 1 }),
                                ..TurnStat::default()
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    for (i, (m, u_in, t_out, c_in, _)) in decoded_gens.into_iter().enumerate() {
        let norm_m = if m.is_empty() {
            String::new()
        } else {
            pricing::normalize(&m)
        };
        if let Some(stat) = u.turn_stats.get_mut(i) {
            stat.input_tokens = u_in;
            stat.cache_read = c_in;
            stat.output_tokens = t_out;
            if !norm_m.is_empty() {
                stat.model = norm_m;
            }
        } else if u_in + c_in + t_out > 0 {
            let next_turn = u.turn_stats.len() as i64;
            u.turn_stats.push(TurnStat {
                turn: next_turn,
                ts: last_ts.map(|lt| (lt * 1000.0) as i64),
                input_tokens: u_in,
                cache_read: c_in,
                output_tokens: t_out,
                model: norm_m,
                user_turn: Some(if u.user_msgs > 0 { u.user_msgs } else { 1 }),
                ..TurnStat::default()
            });
        }
    }
    for mut extra_st in compaction_extra_stats {
        extra_st.turn = u.turn_stats.len() as i64;
        u.turn_stats.push(extra_st);
    }

    for i in 0..u.turn_stats.len().saturating_sub(1) {
        if let (Some(cur_t), Some(nxt_t)) = (u.turn_stats[i].ts, u.turn_stats[i + 1].ts) {
            if nxt_t >= cur_t {
                u.turn_stats[i].duration_ms = Some(nxt_t - cur_t);
            }
        }
    }

    if let (Some(ft), Some(lt)) = (first_ts, last_ts) {
        if lt >= ft {
            u.started_at = Some((ft * 1000.0) as i64);
            u.ended_at = Some((lt * 1000.0) as i64);
            u.session_duration_ms = Some(((lt - ft) * 1000.0) as i64);
        }
    }

    u
}

fn replay_agy_edit(
    loc_acc: &mut LocAccumulator,
    has_signal: &mut bool,
    tool_name: &str,
    tool_args_json: &str,
    current_turn: i64,
) {
    let ct = map_static_tool(tool_name);
    if !matches!(ct, "Write" | "Edit") {
        return;
    }
    let args = serde_json::from_str::<Value>(tool_args_json)
        .ok()
        .filter(|v| v.is_object())
        .unwrap_or_else(|| json!({}));
    let target = first_arg(&args, &["TargetFile", "target_file", "Path", "file_path"]);
    if target.is_empty() {
        return;
    }
    *has_signal = true;
    if ct == "Write" {
        let content = first_arg(&args, &["CodeContent", "code_content", "Content", "content"]);
        loc_acc.on_tool_use(
            "Write",
            &json!({"file_path": target, "content": content}),
            Some(current_turn),
        );
    } else {
        let old_c = first_arg(&args, &["TargetContent", "target_content", "Target"]);
        let new_c = first_arg(
            &args,
            &["ReplacementContent", "replacement_content", "Replacement"],
        );
        loc_acc.on_tool_use(
            "Edit",
            &json!({
                "file_path": target,
                "old_string": old_c,
                "new_string": new_c,
            }),
            Some(current_turn),
        );
    }
}

pub fn session_loc_full(
    path: &Path,
    cancel_check: Option<&dyn Fn() -> bool>,
) -> (SessionLoc, bool) {
    let (sloc, has_signal) = loc_single(path, cancel_check);
    let subs = subagent_dbs(path);
    if subs.is_empty() {
        return (sloc, has_signal);
    }
    let mut slocs = Vec::new();
    if has_signal {
        slocs.push(sloc);
    }
    let mut any_signal = has_signal;
    for sub in subs {
        let (sl, hs) = loc_single(&sub, cancel_check);
        if hs {
            slocs.push(sl);
            any_signal = true;
        }
    }
    if slocs.is_empty() {
        return (SessionLoc::default(), false);
    }
    (merge_session_locs(&slocs), any_signal)
}

pub fn loc_single(
    path: &Path,
    cancel_check: Option<&dyn Fn() -> bool>,
) -> (SessionLoc, bool) {
    let mut acc = LocAccumulator::new();
    let mut has_signal = false;
    if !path.is_file() {
        return (acc.finish(), false);
    }
    let Ok(conn) = connect_ro(path) else {
        return (acc.finish(), false);
    };
    let Ok(mut stmt) =
        conn.prepare("SELECT step_type, status, step_payload FROM steps ORDER BY idx ASC")
    else {
        return (acc.finish(), false);
    };
    let Ok(rows) = stmt.query_map([], |r| {
        Ok((
            r.get::<_, Option<i64>>(0)?.unwrap_or(0),
            r.get::<_, Option<i64>>(1)?.unwrap_or(0),
            r.get::<_, Option<Vec<u8>>>(2)?,
        ))
    }) else {
        return (acc.finish(), false);
    };

    let mut current_turn = -1i64;
    let mut pending: Vec<(String, String, String)> = Vec::new();
    for item in rows.flatten() {
        if cancel_check.map_or(false, |chk| chk()) {
            return (acc.finish(), has_signal);
        }
        let (stype, status, payload) = item;
        if stype == 15 {
            current_turn += 1;
            pending.extend(extract_tool_calls(payload.as_deref()));
            continue;
        }
        if stype != 132 {
            continue;
        }
        let (mut tool_name, mut tool_args_json, call_id) =
            extract_result_call(payload.as_deref());
        if !tool_name.is_empty() {
            if !call_id.is_empty() {
                pending.retain(|c| c.2 != call_id);
            }
        } else if !pending.is_empty() {
            let popped = pending.remove(0);
            tool_name = popped.0;
            tool_args_json = popped.1;
        }
        if tool_name.is_empty() || !matches!(status, 0 | 3 | 5) {
            continue;
        }
        replay_agy_edit(&mut acc, &mut has_signal, &tool_name, &tool_args_json, current_turn);
    }
    (acc.finish(), has_signal)
}

/// Successful Write tool events as `call_id -> (path, added, deleted)` for T3 cross-source stitching.
pub fn successful_write_events(path: &Path) -> BTreeMap<String, (String, i64, i64)> {
    let mut out = BTreeMap::new();
    if !path.is_file() {
        return out;
    }
    let Ok(conn) = connect_ro(path) else {
        return out;
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT status, step_payload FROM steps WHERE step_type = 132 ORDER BY idx ASC",
    ) else {
        return out;
    };
    let Ok(rows) = stmt.query_map([], |r| {
        Ok((
            r.get::<_, Option<i64>>(0)?.unwrap_or(0),
            r.get::<_, Option<Vec<u8>>>(1)?,
        ))
    }) else {
        return out;
    };

    for (status, payload) in rows.flatten() {
        if !matches!(status, 0 | 3 | 5) {
            continue;
        }
        let (tool_name, tool_args_json, call_id) = extract_result_call(payload.as_deref());
        if call_id.is_empty() || map_static_tool(&tool_name) != "Write" {
            continue;
        }
        let args = serde_json::from_str::<Value>(&tool_args_json)
            .ok()
            .filter(|v| v.is_object())
            .unwrap_or_else(|| json!({}));
        let target = first_arg(&args, &["TargetFile", "target_file", "Path", "file_path"]);
        if target.is_empty() || !is_code(&target) {
            continue;
        }
        let content = first_arg(&args, &["CodeContent", "code_content", "Content", "content"]);
        out.entry(call_id).or_insert((target, nlines(&content), 0));
    }
    out
}

pub fn read_user_messages_timed(path: &Path) -> Vec<(String, Option<i64>)> {
    let mut msgs = Vec::new();
    if !path.is_file() {
        return msgs;
    }
    let Ok(conn) = connect_ro(path) else {
        return msgs;
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT metadata, step_payload FROM steps WHERE step_type = 14 ORDER BY idx ASC",
    ) else {
        return msgs;
    };
    let Ok(rows) = stmt.query_map([], |r| {
        Ok((
            r.get::<_, Option<Vec<u8>>>(0)?,
            r.get::<_, Option<Vec<u8>>>(1)?,
        ))
    }) else {
        return msgs;
    };
    for (meta, payload) in rows.flatten() {
        let txt = extract_user_text(payload.as_deref());
        if !txt.is_empty() && !is_machine_orchestration_text(&txt) {
            let ts_ms = decode_timestamp(meta.as_deref()).map(|t| (t * 1000.0) as i64);
            msgs.push((txt, ts_ms));
        }
    }
    msgs
}

pub fn read_user_messages(path: &Path) -> Vec<String> {
    read_user_messages_timed(path)
        .into_iter()
        .map(|(t, _)| t)
        .collect()
}

pub fn read_conversation(path: &Path) -> Vec<Value> {
    let mut events = Vec::new();
    if !path.is_file() {
        return events;
    }
    let Ok(conn) = connect_ro(path) else {
        return events;
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT idx, step_type, metadata, step_payload FROM steps ORDER BY idx ASC",
    ) else {
        return events;
    };
    let Ok(rows) = stmt.query_map([], |r| {
        Ok((
            r.get::<_, Option<i64>>(0)?.unwrap_or(0),
            r.get::<_, Option<i64>>(1)?.unwrap_or(0),
            r.get::<_, Option<Vec<u8>>>(2)?,
            r.get::<_, Option<Vec<u8>>>(3)?,
        ))
    }) else {
        return events;
    };
    for (idx, stype, meta, payload) in rows.flatten() {
        let ts = decode_timestamp(meta.as_deref());
        let iso_ts = format_timestamp_iso(ts);
        match stype {
            14 => {
                let txt = extract_user_text(payload.as_deref());
                events.push(json!({
                    "role": "user",
                    "content": txt,
                    "timestamp": iso_ts,
                    "idx": idx,
                }));
            }
            15 => {
                let first_call = extract_tool_calls(payload.as_deref()).into_iter().next();
                let (tname, targs, cid) =
                    first_call.unwrap_or_else(|| (String::new(), String::new(), String::new()));
                events.push(json!({
                    "role": "assistant",
                    "tool_call": tname,
                    "tool_args": targs,
                    "call_id": cid,
                    "timestamp": iso_ts,
                    "idx": idx,
                }));
            }
            132 => {
                let (out_text, exit_code) = extract_tool_result(payload.as_deref());
                events.push(json!({
                    "role": "tool_result",
                    "content": out_text,
                    "exit_code": exit_code,
                    "timestamp": iso_ts,
                    "idx": idx,
                }));
            }
            _ => {}
        }
    }
    events
}
