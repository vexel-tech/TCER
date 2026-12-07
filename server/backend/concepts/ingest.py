"""S1 语料层：上传的 ``conversation`` → 按说话方分层的 utterance 序列（文档 §5.1）。

只做**纯函数**的切分与清洗；落库与信号计算在 ``pipeline``。

说话方分层（文档 E2）：
- ``user``            人的原话 = 人的理解
- ``assistant``       AI 的转述（只服务人↔AI 通道，不算到人头上）
- ``subagent_prompt`` 主代理派发给子代理的任务描述（AI↔AI 通道）
thinking / tool_result 不入库（体积大且不是沟通）；编辑类工具调用只作为位置标记
（误解信号需要知道「AI 改过文件没有」）。
"""
from __future__ import annotations

import json
import re
from dataclasses import dataclass, field
from datetime import datetime

from tcer.core.parse_util import is_slash_command
from tcer.core.user_input import is_machine_orchestration_text

# 注入块：Claude Code 的 system-reminder / 命令回显，Codex 的 environment_context，T3 编排指令等。
_INJECTED_BLOCK_RE = re.compile(
    r"<(system-reminder|command-name|command-message|command-args|local-command-stdout|"
    r"local-command-stderr|local-command-caveat|environment_context|user_instructions|"
    r"ide_selection|ide_opened_file|bash-input|bash-stdout|bash-stderr|t3_code_instructions)\b[^>]*>"
    r"[\s\S]*?</\1>",
    re.IGNORECASE,
)
_INJECTED_PREFIXES = (
    "# AGENTS.md instructions for",
    "Caveat: The messages below were generated",
    "This session is being continued from a previous conversation",
    "[Request interrupted by user",
)

# 脱敏（先脱敏再落库）。顺序：key → 邮箱 → 证件/卡号 → 手机 → 内网 IP。
_REDACTIONS: list[tuple[re.Pattern, str]] = [
    (re.compile(r"\b(?:sk|pk|rk)-[A-Za-z0-9_\-]{16,}\b"), "[密钥]"),
    (re.compile(r"\b(?:ghp|gho|ghs|github_pat|xox[abprs])_[A-Za-z0-9_\-]{10,}\b"), "[密钥]"),
    (re.compile(r"\bAKIA[0-9A-Z]{16}\b"), "[密钥]"),
    (re.compile(r"(?i)\b(?:api[_-]?key|secret|token|password|passwd)\s*[:=]\s*\S{6,}"), "[密钥]"),
    (re.compile(r"[A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,}"), "[邮箱]"),
    (re.compile(r"(?<!\d)\d{17}[\dXx](?!\d)"), "[证件号]"),
    (re.compile(r"(?<!\d)\d{16,19}(?!\d)"), "[卡号]"),
    (re.compile(r"(?<!\d)1[3-9]\d{9}(?!\d)"), "[手机号]"),
    (re.compile(r"\b(?:10|127)\.\d{1,3}\.\d{1,3}\.\d{1,3}\b"), "[内网IP]"),
    (re.compile(r"\b192\.168\.\d{1,3}\.\d{1,3}\b"), "[内网IP]"),
    (re.compile(r"\b172\.(?:1[6-9]|2\d|3[01])\.\d{1,3}\.\d{1,3}\b"), "[内网IP]"),
]

_FENCE_RE = re.compile(r"```[^\n]*\n([\s\S]*?)(?:```|$)")
_IDENT_RE = re.compile(r"[A-Za-z_][A-Za-z0-9_]{2,}")
_CAMEL_RE = re.compile(r"(?<=[a-z0-9])(?=[A-Z])")

MAX_UTTERANCE_CHARS = 4000

# 子代理派发工具（覆盖八源：Claude Task/Agent、Codex spawn_agent、OpenCode/T3/Devin subagent/sidekick/delegate_task、
# Antigravity invoke_subagent；另 swarm 仅 action=='add' 时视作派发）。
SUBAGENT_TOOLS = {
    "task", "agent", "spawn_agent", "subagent", "run_subagent",
    "sidekick", "invoke_subagent", "delegate_task",
}
# 编辑类工具（八源常见命名，小写比较）。
EDIT_TOOLS = {
    "edit", "write", "multiedit", "notebookedit", "notebook_edit",
    "apply_patch", "patch", "ast_edit", "create", "create_file",
    "edit_file", "write_file", "write_to_file", "replace_file_content",
    "multi_replace_file_content", "search_replace", "str_replace_editor", "file_change",
}
WRITE_FULL_TOOLS = {"write", "create", "create_file", "write_file", "write_to_file"}
# 读取类工具（仅作内存位置标记供上下文覆盖探测，不写 utterance 表；排除 read_terminal）。
READ_TOOLS = {"read", "view", "read_file", "view_file"}

_PROMPT_KEYS = ("prompt", "Prompt", "brief", "task", "message", "description", "Description")
_PATH_KEYS = (
    "file_path", "filePath", "TargetFile", "target_file",
    "AbsolutePath", "absolute_path", "Path", "path", "notebook_path",
)
_WRITE_TEXT_KEYS = (
    "CodeContent", "code_content", "Content", "content",
    "ReplacementContent", "replacement_content", "Replacement", "new_string", "patch", "diff",
)
_PATCH_HEADER_RE = re.compile(r"\*\*\*\s+(?:Update|Add)\s+File:\s*([^\r\n]+)")

CONTEXT_BASENAMES = {
    "claude.md", "agents.md", "gemini.md", ".cursorrules",
    ".clinerules", ".windsurfrules", "copilot-instructions.md",
}
CONTEXT_PATH_PARTS = ("/.claude/rules/", "/.agent/rules/", "/.cursor/rules/")
_USER_INSTR_RE = re.compile(
    r"<(user_instructions|system-reminder)\b[^>]*>([\s\S]*?)</\1>", re.IGNORECASE
)


def _base_tool_name(name: str) -> str:
    """剥去 MCP 前缀以便识别 ``mcp__t3-code__delegate_task`` / ``mcp_t3-code_delegate_task``。"""
    low = (name or "").strip().lower()
    if low.startswith("mcp__"):
        parts = low.split("__", 2)
        if len(parts) == 3 and parts[2]:
            return parts[2]
    if low.startswith("mcp_t3-code_") or low.startswith("mcp_t3_code_"):
        return low.split("_", 2)[2] if low.startswith("mcp_t3-code_") else low[len("mcp_t3_code_"):]
    return low


def _first_nonempty_str(inp: dict, keys: tuple[str, ...]) -> str:
    for k in keys:
        v = inp.get(k)
        if isinstance(v, str) and v.strip():
            return v
    return ""


def _extract_tool_path(inp: dict) -> str:
    p = _first_nonempty_str(inp, _PATH_KEYS)
    if p:
        return p.strip()
    for k in ("patch", "diff", "command", "input"):
        v = inp.get(k)
        if isinstance(v, str) and "***" in v:
            m = _PATCH_HEADER_RE.search(v)
            if m:
                return m.group(1).strip()
    return ""


def is_context_path(path: str) -> bool:
    if not path:
        return False
    norm = "/" + path.replace("\\", "/").lstrip("/")
    low = norm.lower()
    base = low.rsplit("/", 1)[-1]
    if base in CONTEXT_BASENAMES:
        return True
    return any(seg in low for seg in CONTEXT_PATH_PARTS)


def norm_context_hint(path: str) -> str:
    norm = path.replace("\\", "/").strip()
    low = norm.lower()
    for seg in CONTEXT_PATH_PARTS:
        idx = low.find(seg)
        if idx >= 0:
            return norm[idx + 1:]
    return norm.rsplit("/", 1)[-1] or norm


def _iso_to_ms(v) -> int | None:
    if isinstance(v, (int, float)):
        x = int(v)
        return x if x > 10_000_000_000 else x * 1000
    if isinstance(v, str) and v.strip():
        s = v.strip()
        if s.isdigit():
            x = int(s)
            return x if x > 10_000_000_000 else x * 1000
        try:
            dt = datetime.fromisoformat(s.replace("Z", "+00:00"))
            return int(dt.timestamp() * 1000)
        except ValueError:
            return None
    return None


def normalize_block(b: dict) -> dict | None:
    """兼容旧版 Antigravity 上传块（``{role, content, tool_call, tool_args, timestamp}``）并归一为标准块。"""
    if not isinstance(b, dict):
        return None
    if b.get("type"):
        return b
    role = b.get("role")
    ts = b.get("ts") if b.get("ts") is not None else _iso_to_ms(b.get("timestamp"))
    if role == "user" and "content" in b:
        return {"role": "user", "type": "text", "text": str(b.get("content") or ""), "ts": ts,
                "subagent": bool(b.get("subagent"))}
    if role == "assistant" and "tool_call" in b:
        raw_args = b.get("tool_args")
        inp: dict = {}
        if isinstance(raw_args, dict):
            inp = raw_args
        elif isinstance(raw_args, str) and raw_args.strip():
            try:
                parsed = json.loads(raw_args)
                if isinstance(parsed, dict):
                    inp = parsed
            except Exception:
                inp = {}
        return {"role": "assistant", "type": "tool_use", "name": str(b.get("tool_call") or ""),
                "id": b.get("call_id"), "input": inp, "ts": ts,
                "subagent": bool(b.get("subagent"))}
    if role == "tool_result":
        ec = b.get("exit_code")
        return {"role": "tool", "type": "tool_result", "tool_use_id": b.get("call_id"),
                "is_error": bool(ec), "text": str(b.get("content") or ""), "ts": ts,
                "subagent": bool(b.get("subagent"))}
    return b


def strip_injected(text: str) -> str:
    if is_machine_orchestration_text(text or ""):
        return ""
    t = _INJECTED_BLOCK_RE.sub(" ", text or "")
    t = t.strip()
    if is_machine_orchestration_text(t):
        return ""
    for p in _INJECTED_PREFIXES:
        if t.startswith(p):
            return ""
    return t


def redact(text: str) -> str:
    for pat, repl in _REDACTIONS:
        text = pat.sub(repl, text)
    return text


def _code_to_identifiers(code: str) -> str:
    """代码块只保留有信息量的标识符并拆 camel/snake（``useEffect`` → ``use Effect``）。"""
    seen: list[str] = []
    for m in _IDENT_RE.finditer(code):
        w = m.group(0)
        parts = [p for p in _CAMEL_RE.split(w.replace("_", " ")) if p.strip()]
        piece = " ".join(" ".join(parts).split())
        if piece and piece not in seen:
            seen.append(piece)
        if len(seen) >= 60:
            break
    return " ".join(seen)


def clean_text(text: str) -> str:
    t = strip_injected(text)
    if not t:
        return ""
    t = _FENCE_RE.sub(lambda m: " " + _code_to_identifiers(m.group(1)) + " ", t)
    t = redact(t)
    t = re.sub(r"[ \t]+", " ", t)
    t = re.sub(r"\n{3,}", "\n\n", t).strip()
    if len(t) > MAX_UTTERANCE_CHARS:
        t = t[:MAX_UTTERANCE_CHARS] + "…"
    return t


@dataclass
class Item:
    """一个清洗后的对话单元（utterance 或位置标记）。"""
    kind: str                 # user | assistant | subagent_prompt | edit
    block_idx: int
    user_turn: int
    ts: int | None = None
    text: str = ""
    tool: str = ""
    extra: dict = field(default_factory=dict)


def _ts_seconds(v) -> int | None:
    try:
        x = int(v)
    except (TypeError, ValueError):
        return None
    return x // 1000 if x > 10_000_000_000 else x


def split_conversation(blocks: list) -> list[Item]:
    """把 conversation 块切成 Item 序列。

    - ``subagent=True`` 的子代理转录块，以及未改动客户端拼接在会话尾部的子代理转录轮次
      （首句精确命中主会话已派发的 ``subagent_prompt`` 指纹）硬隔离跳过，不计入真人发言、
      不移动 ``user_turn``。
    - ``user_turn``：每遇到一段（相邻 user 文本块合并计一次）真实用户输入 +1，
      其后的 AI 输出沿用该轮号；0-based，首个用户消息之前的块记 -1。
    """
    items: list[Item] = []
    turn = -1
    prev_user = False
    dispatched_fps: set[str] = set()
    skip_sub_turn = False
    for idx, raw_b in enumerate(blocks or []):
        b = normalize_block(raw_b)
        if not isinstance(b, dict) or b.get("subagent") is True:
            continue
        role, typ = b.get("role"), b.get("type")
        ts = _ts_seconds(b.get("ts"))
        if role == "user" and typ == "text":
            raw = b.get("text") or ""
            if is_slash_command(raw.strip()):
                prev_user = False
                skip_sub_turn = False
                continue
            t = clean_text(raw)
            if not t:
                continue
            if raw_b.get("subagent") is None and len(t) >= 12 and t[:200] in dispatched_fps:
                skip_sub_turn = True
                prev_user = False
                continue
            skip_sub_turn = False
            if not prev_user:
                turn += 1
            prev_user = True
            items.append(Item("user", idx, turn, ts, t))
            continue
        if skip_sub_turn:
            continue
        prev_user = False if role != "user" else prev_user
        if role == "assistant" and typ == "text":
            t = clean_text(b.get("text") or "")
            if t:
                items.append(Item("assistant", idx, turn, ts, t))
        elif role == "assistant" and typ == "tool_use":
            name = str(b.get("name") or "")
            base = _base_tool_name(name)
            inp = b.get("input") if isinstance(b.get("input"), dict) else {}
            is_sub_dispatch = (
                base in SUBAGENT_TOOLS
                or (base == "swarm" and str(inp.get("action") or "").lower() == "add")
            )
            if is_sub_dispatch:
                prompt = _first_nonempty_str(inp, _PROMPT_KEYS)
                t = clean_text(str(prompt))
                if t:
                    if len(t) >= 12:
                        dispatched_fps.add(t[:200])
                    items.append(Item("subagent_prompt", idx, turn, ts, t, tool=name,
                                      extra={"subagent_type": inp.get("subagent_type") or inp.get("TypeName")}))
            elif base in EDIT_TOOLS:
                path = _extract_tool_path(inp)
                items.append(Item("edit", idx, turn, ts, tool=name, extra={"path": str(path)}))
            elif base in READ_TOOLS:
                path = _extract_tool_path(inp)
                items.append(Item("read", idx, turn, ts, tool=name, extra={"path": str(path)}))
    return items


def extract_context_observations(blocks: list, fallback_ts: int | None = None) -> list[dict]:
    """从原始 conversation 中抽取项目上下文文件（CLAUDE.md / AGENTS.md 等）的正文观测（文档 §5.7.3）。

    返回 ``[{channel, file_hint, complete_body, text, ts}]``；``tool_result`` 正文仅在此处做内存扫描，
    不落入 ``utterance`` 表。
    """
    pending_reads: dict[str, tuple[str, bool, int | None]] = {}
    unnamed_reads: list[tuple[str, bool, int | None]] = []
    found: dict[tuple[str, str], dict] = {}

    for raw_b in blocks or []:
        b = normalize_block(raw_b)
        if not isinstance(b, dict) or b.get("subagent") is True:
            continue
        role, typ = b.get("role"), b.get("type")
        ts = _ts_seconds(b.get("ts")) or fallback_ts

        if role == "user" and typ == "text":
            raw = b.get("text") or ""
            if raw.lstrip().startswith("# AGENTS.md instructions"):
                found[("injected_header", "AGENTS.md")] = {
                    "channel": "injected_header", "file_hint": "AGENTS.md",
                    "complete_body": 0, "text": raw, "ts": ts,
                }
            for m in _USER_INSTR_RE.finditer(raw):
                seg = m.group(2) or ""
                low = seg.lower()
                if "agents.md" in low or "claude.md" in low or "## 团队术语" in seg:
                    hint = "CLAUDE.md" if "claude.md" in low and "agents.md" not in low else "AGENTS.md"
                    found[("injected_header", hint)] = {
                        "channel": "injected_header", "file_hint": hint,
                        "complete_body": 0, "text": seg, "ts": ts,
                    }

        elif role == "assistant" and typ == "tool_use":
            base = _base_tool_name(str(b.get("name") or ""))
            inp = b.get("input") if isinstance(b.get("input"), dict) else {}
            path = _extract_tool_path(inp)
            if not is_context_path(path):
                continue
            hint = norm_context_hint(path)
            if base in READ_TOOLS:
                partial = any(inp.get(k) not in (None, "", 0, 1)
                              for k in ("offset", "StartLine", "start_line")) or any(
                              inp.get(k) not in (None, "", 0)
                              for k in ("limit", "EndLine", "end_line"))
                cid = str(b.get("id") or "")
                if cid:
                    pending_reads[cid] = (hint, not partial, ts)
                else:
                    unnamed_reads.append((hint, not partial, ts))
            elif base in EDIT_TOOLS:
                body = _first_nonempty_str(inp, _WRITE_TEXT_KEYS)
                if body:
                    is_full = base in WRITE_FULL_TOOLS
                    found[("edit_tool", hint)] = {
                        "channel": "edit_tool", "file_hint": hint,
                        "complete_body": 1 if is_full else 0, "text": body, "ts": ts,
                    }

        elif role == "tool" and typ == "tool_result":
            if b.get("is_error"):
                continue
            cid = str(b.get("tool_use_id") or "")
            rec = pending_reads.pop(cid, None) if cid else None
            if rec is None and not cid and unnamed_reads:
                rec = unnamed_reads.pop(0)
            if rec is None:
                continue
            hint, full_req, r_ts = rec
            txt = str(b.get("text") or "").strip()
            if not txt:
                continue
            truncated = ("truncated" in txt[:240].lower() or "partial read" in txt[:240].lower())
            complete = 1 if (full_req and not truncated) else 0
            prev = found.get(("read_tool", hint))
            # 同一会话多次读取时，优先保留全文未截断的那次观测。
            if prev is None or complete >= prev["complete_body"]:
                found[("read_tool", hint)] = {
                    "channel": "read_tool", "file_hint": hint,
                    "complete_body": complete, "text": txt, "ts": ts or r_ts,
                }

    return list(found.values())
