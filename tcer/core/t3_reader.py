"""T3 Code (statev2) local-session reader.

T3 Code is an orchestration workbench: it drives provider instances
(``acpRegistry_devin`` → real Devin sessions, ``antigravity``, ``claudeAgent``,
``codex``, …) and persists an event-sourced projection in
``~/.t3/userdata/statev2.sqlite`` (``T3_STATE_DB`` override).

Relevant projection tables:

* ``projection_projects`` — workspace grouping (``workspace_root``).
* ``orchestration_v2_projection_threads`` — one row per chat thread;
  ``payload_json.modelSelection.model`` carries the model id.
* ``orchestration_v2_projection_provider_turns`` — provider turns;
  ``payload_json.turnTokenUsage`` is per-turn usage with an explicit
  ``usageStatus`` (``complete`` → real counters; ``unavailable`` → the
  provider does not report → TCER shows 不适用, never fabricates).
* ``orchestration_v2_projection_turn_items`` — ordered items:
  ``user_message`` / ``assistant_message`` / ``reasoning`` /
  ``command_execution`` (``exitCode``) / ``dynamic_tool`` (``toolName``+``input``)
  / ``file_change`` (``fileName``+``diffStr`` unified diff → LOC replay) /
  ``file_search`` / ``todo_list`` / ``checkpoint`` / ``notification``.
* ``orchestration_v2_projection_subagents`` — ``child_thread_id`` folds a
  spawned subagent thread into its parent.

**Skip list**: ``import:*`` threads (``import:claudeAgent:*`` etc.) are
imported copies of external sessions — counting them would double-count the
originating source.  ``usage-scan-cache-v17.json`` is likewise ignored (T3's
secondhand cache of other providers' files).
"""
from __future__ import annotations

import json

from tcer.core import json_fast
import os
import re
import sqlite3
from pathlib import Path

from tcer.core import pricing
from tcer.core.models import (
    NativeExecutionRef,
    OrchestrationInfo,
    OrchestrationUnit,
    ProjectRef,
    SessionMeta,
    TokenUsage,
    ToolOp,
    TurnStat,
)
from tcer.core.parse_util import as_int as _as_int, first_str as _first_str
from tcer.core.reader import parse_timestamp_ms, truncate_summary

_T3_THREADS = "orchestration_v2_projection_threads"
_T3_PTURNS = "orchestration_v2_projection_provider_turns"
_T3_ITEMS = "orchestration_v2_projection_turn_items"
_T3_PSESSIONS = "orchestration_v2_projection_provider_sessions"
_T3_PTHREADS = "orchestration_v2_projection_provider_threads"
_T3_SUBAGENTS = "orchestration_v2_projection_subagents"
_T3_PROJECTS = "projection_projects"

_SKIP_ITEM_TYPES = frozenset({
    "checkpoint", "notification", "run_interrupt_result", "system_notice",
})


# --------------------------------------------------------------------------- #
# Roots / discovery
# --------------------------------------------------------------------------- #

def t3_state_db() -> Path | None:
    """Path to ``statev2.sqlite`` (``T3_STATE_DB`` override → ``~/.t3/userdata``)."""
    env = os.environ.get("T3_STATE_DB")
    if env:
        p = Path(env)
        return p if p.is_file() else None
    cand = Path.home() / ".t3" / "userdata" / "statev2.sqlite"
    return cand if cand.is_file() else None


def _connect(path: Path) -> sqlite3.Connection:
    resolved = path.resolve()
    try:
        uri = resolved.as_uri() + "?mode=ro"
        con = sqlite3.connect(uri, uri=True, timeout=5.0)
    except (sqlite3.OperationalError, OSError):
        con = sqlite3.connect(str(resolved), timeout=5.0)
    con.row_factory = sqlite3.Row
    try:
        con.execute("PRAGMA busy_timeout=5000")
    except sqlite3.Error:
        pass
    return con


def _has_table(con: sqlite3.Connection, name: str) -> bool:
    return con.execute(
        "select 1 from sqlite_master where type='table' and name=?", (name,),
    ).fetchone() is not None


def _json_obj(value):
    if isinstance(value, (dict, list)):
        return value
    if isinstance(value, bytes):
        if not value:
            return {}
        try:
            return json_fast.loads_bytes(value)
        except Exception:
            return {}
    if not isinstance(value, str) or not value:
        return {}
    try:
        return json.loads(value)
    except json.JSONDecodeError:
        return {}


def _norm_cwd(cwd: str | None) -> str:
    if not cwd:
        return ""
    s = os.path.normpath(str(cwd).strip())
    if len(s) >= 2 and s[1] == ":":
        s = s[0].upper() + s[1:]
    return s


def _ts(value) -> int | None:
    """T3 stores ISO-8601 strings everywhere."""
    return parse_timestamp_ms(value)


# --------------------------------------------------------------------------- #
# Projects / sessions
# --------------------------------------------------------------------------- #

def list_project_refs() -> list[ProjectRef]:
    db = t3_state_db()
    if db is None:
        return []
    refs: list[ProjectRef] = []
    with _connect(db) as con:
        if not _has_table(con, _T3_PROJECTS):
            return []
        rows = con.execute(
            "select project_id, title, workspace_root from projection_projects "
            "where deleted_at is null and archived_at is null "
            "order by title, project_id").fetchall()
        for r in rows:
            root_where = _root_threads_where(con)
            n = con.execute(
                f"select count(*) from {_T3_THREADS} where project_id = ? "
                f"and deleted_at is null and {root_where}",
                (r["project_id"],),
            ).fetchone()[0]
            if n <= 0:
                continue
            cwd = _norm_cwd(r["workspace_root"]) or None
            title = r["title"] if isinstance(r["title"], str) and r["title"] else None
            refs.append(ProjectRef(
                source="t3",
                key=f"t3::{r['project_id']}",
                display_name=title or (Path(cwd).name if cwd else "T3 未知项目"),
                cwd=cwd,
                path=db,
            ))
    return refs


def resolve_project(project: str) -> ProjectRef | None:
    refs = list_project_refs()
    for ref in refs:
        if ref.key == project:
            return ref
    needle = project.lower()
    matches = [
        r for r in refs
        if needle in r.key.lower()
        or needle in r.display_name.lower()
        or (r.cwd and needle in r.cwd.lower())
    ]
    return matches[0] if len(matches) == 1 else None


def _project_id(ref: ProjectRef) -> str:
    return ref.key[len("t3::"):] if ref.key.startswith("t3::") else ref.key


def _root_threads_where(con: sqlite3.Connection) -> str:
    """SQL predicate for top-level orchestration threads (not delegated children)."""
    clauses = [
        "thread_id not like 'import:%'",
        "coalesce(json_extract(payload_json, '$.lineage.relationshipToParent'), '') <> 'subagent'",
    ]
    if _has_table(con, _T3_SUBAGENTS):
        clauses.append(
            f"thread_id not in (select child_thread_id from {_T3_SUBAGENTS} "
            "where child_thread_id is not null)"
        )
    return " and ".join(clauses)


def _db_cached(db_path: Path, key, factory):
    """Process cache for immutable T3 projection slices; invalidated by db/WAL stat."""
    from tcer.core import file_cache
    return file_cache.get_or_compute(
        db_path, (key, file_cache.sqlite_wal_signature(db_path)), factory)


def _has_table_cached(db_path: Path, con: sqlite3.Connection, name: str) -> bool:
    """Schema probe cached at the same invalidation boundary as projection rows."""
    return _db_cached(db_path, ("t3_has_table", name),
                      lambda: _has_table(con, name))


def thread_is_child(db_path: Path, thread_id: str) -> bool:
    """True when *thread_id* is a delegated child thread of another T3 thread."""
    return _db_cached(db_path, ("t3_thread_is_child", thread_id),
                      lambda: _thread_is_child_uncached(db_path, thread_id))


def _thread_is_child_uncached(db_path: Path, thread_id: str) -> bool:
    try:
        with _connect(db_path) as con:
            if _has_table_cached(db_path, con, _T3_SUBAGENTS) and con.execute(
                    f"select 1 from {_T3_SUBAGENTS} where child_thread_id = ? limit 1",
                    (thread_id,)).fetchone():
                return True
            if not _has_table_cached(db_path, con, _T3_THREADS):
                return False
            row = con.execute(
                f"select payload_json from {_T3_THREADS} where thread_id = ?",
                (thread_id,)).fetchone()
    except sqlite3.Error:
        return False
    if row is None:
        return False
    lineage = _json_obj(row["payload_json"]).get("lineage")
    return isinstance(lineage, dict) and lineage.get("relationshipToParent") == "subagent"


def _is_real_user_message(payload: dict, *, legacy_allow: bool) -> bool:
    """Whether a T3 user_message came from a real person.

    Delegated children store dispatch prompts as user_message rows with
    ``createdBy='agent'``; server continuations are not user input either.
    Older rows without createdBy are accepted only for root threads.
    """
    created = payload.get("createdBy")
    if created is not None:
        return str(created).lower() == "user"
    return legacy_allow


def sessions_for_project(project: str | ProjectRef) -> list[str]:
    """Thread ids for the project (imported copies excluded)."""
    ref = project if isinstance(project, ProjectRef) else resolve_project(project)
    db = t3_state_db()
    if ref is None or db is None:
        return []
    pid = _project_id(ref)
    with _connect(db) as con:
        if not _has_table(con, _T3_THREADS):
            return []
        root_where = _root_threads_where(con)
        rows = con.execute(
            f"select thread_id from {_T3_THREADS} where project_id = ? "
            f"and deleted_at is null and {root_where} "
            "order by created_at, thread_id",
            (pid,),
        ).fetchall()
    return [str(r["thread_id"]) for r in rows]


def latest_activity_ms(project: str | ProjectRef) -> int | None:
    ref = project if isinstance(project, ProjectRef) else resolve_project(project)
    db = t3_state_db()
    if ref is None or db is None:
        return None
    with _connect(db) as con:
        if not _has_table(con, _T3_THREADS):
            return None
        root_where = _root_threads_where(con)
        row = con.execute(
            f"select max(updated_at) as m from {_T3_THREADS} where project_id = ? "
            f"and deleted_at is null and {root_where}",
            (_project_id(ref),),
        ).fetchone()
    return _ts(row["m"]) if row and row["m"] else None


# --------------------------------------------------------------------------- #
# Session meta / subagents
# --------------------------------------------------------------------------- #

def read_session_meta(db_path: Path, thread_id: str) -> SessionMeta:
    with _connect(db_path) as con:
        row = con.execute(
            f"select t.thread_id, t.title, t.default_provider, t.payload_json, "
            f"t.provider_instance_id, p.workspace_root, p.title as ptitle "
            f"from {_T3_THREADS} t left join {_T3_PROJECTS} p "
            f"on p.project_id = t.project_id where t.thread_id = ?",
            (thread_id,),
        ).fetchone()
    if row is None:
        raise FileNotFoundError(f"T3 thread '{thread_id}' not found")
    payload = _json_obj(row["payload_json"])
    sel = payload.get("modelSelection") if isinstance(payload.get("modelSelection"), dict) else {}
    model = _first_str(sel.get("model"))
    provider = _first_str(row["provider_instance_id"], row["default_provider"])
    return SessionMeta(
        session_id=thread_id,
        cwd=_norm_cwd(row["workspace_root"]) or None,
        title=row["title"] or None,
        path=db_path,
        is_subagent=False,
        entrypoint="t3",
        source="t3",
        model_provider=pricing.normalize(model) if model else None,
        thread_source=provider_key(provider),
    )


# T3 是编排器：providerInstanceId 才是真正干活的代理（驱动来源）。
# ``acpRegistry_devin``/``claudeAgent``/``antigravity`` 等 → 图标/显示用 key。
_PROVIDER_ALIASES = {
    "acpregistry_devin": "devin", "devin": "devin",
    "claudeagent": "claude", "claude": "claude",
    "antigravity": "antigravity",
    "codex": "codex", "opencode": "opencode",
    "omp": "omp", "pi": "pi", "gemini": "antigravity",
}


def provider_key(provider_instance_id: str | None) -> str:
    """Provider-instance → harness key；账号/配置后缀不冒充新 harness。"""
    s = str(provider_instance_id or "").strip()
    low = s.lower()
    if low.startswith("acpregistry_"):
        low = low[len("acpregistry_"):]
    if low in _PROVIDER_ALIASES:
        return _PROVIDER_ALIASES[low]
    for base in ("antigravity", "claudeagent", "codex", "opencode", "omp", "pi", "devin"):
        if low.startswith(base + "_"):
            return _PROVIDER_ALIASES.get(base, base)
    return low


def _native_ref(obj, *, kind: str, provider_instance_id: str | None = None,
                key: str = "nativeThreadRef") -> NativeExecutionRef | None:
    """Normalize T3 nativeThreadRef/nativeTaskRef payloads."""
    if not isinstance(obj, dict):
        return None
    ref = obj.get(key)
    if not isinstance(ref, dict):
        return None
    native_id = str(ref.get("nativeId") or "").strip()
    if not native_id:
        return None
    return NativeExecutionRef(
        native_id=native_id,
        driver=str(ref.get("driver") or obj.get("driver") or ""),
        strength=str(ref.get("strength") or ""),
        kind=kind,
        provider_instance_id=str(provider_instance_id or obj.get("providerInstanceId") or ""),
    )


def subagent_ids(db_path: Path, thread_id: str) -> list[str]:
    """``child_thread_id`` values recorded for this thread."""
    return _db_cached(db_path, ("t3_subagent_ids", thread_id),
                      lambda: _subagent_ids_uncached(db_path, thread_id))


def _subagent_ids_uncached(db_path: Path, thread_id: str) -> list[str]:
    try:
        with _connect(db_path) as con:
            if not _has_table_cached(db_path, con, _T3_SUBAGENTS):
                return []
            rows = con.execute(
                f"select child_thread_id from {_T3_SUBAGENTS} "
                "where thread_id = ? and child_thread_id is not null "
                "order by started_at",
                (thread_id,),
            ).fetchall()
    except sqlite3.Error:
        return []
    return [str(r["child_thread_id"]) for r in rows]


def descendant_subagent_ids(db_path: Path, thread_id: str) -> list[str]:
    """All reachable delegated descendants, depth-first, each exactly once."""
    out: list[str] = []
    seen = {thread_id}

    def walk(tid: str) -> None:
        for child in subagent_ids(db_path, tid):
            if child in seen:
                continue
            seen.add(child)
            out.append(child)
            walk(child)

    walk(thread_id)
    return out


def subagents_of(db_path: Path, thread_id: str) -> int:
    return len(descendant_subagent_ids(db_path, thread_id))


def provider_chain(db_path: Path, thread_id: str) -> tuple[str, ...]:
    """Ordered providerInstanceId segments for a thread, including handoffs."""
    try:
        with _connect(db_path) as con:
            if not _has_table_cached(db_path, con, _T3_PTHREADS):
                raise sqlite3.Error("provider_threads projection unavailable")
            rows = con.execute(
                f"select provider_instance_id, provider, payload_json "
                f"from {_T3_PTHREADS} where thread_id = ? and first_run_ordinal is not null "
                "order by first_run_ordinal, provider_thread_id",
                (thread_id,),
            ).fetchall()
    except sqlite3.Error:
        rows = []
    chain: list[str] = []
    for r in rows:
        p = _json_obj(r["payload_json"])
        inst = _first_str(r["provider_instance_id"], p.get("providerInstanceId"),
                          r["provider"])
        if inst and (not chain or chain[-1] != inst):
            chain.append(str(inst))
    if chain:
        return tuple(chain)
    try:
        meta = read_session_meta(db_path, thread_id)
    except FileNotFoundError:
        return ()
    # SessionMeta only carries the harness key; without provider_threads we can
    # at least expose the current instance recorded on the thread row.
    try:
        with _connect(db_path) as con:
            row = con.execute(
                f"select provider_instance_id, default_provider from {_T3_THREADS} "
                "where thread_id = ?", (thread_id,)).fetchone()
    except sqlite3.Error:
        row = None
    inst = _first_str(row["provider_instance_id"] if row else None,
                      row["default_provider"] if row else None)
    return (str(inst),) if inst else ()


def _orchestration_info_uncached(db_path: Path, thread_id: str) -> OrchestrationInfo:
    """Delegated execution tree + provider handoff chain for a root thread.

    The function intentionally uses direct per-thread usage for every child:
    nested children appear as their own rows, so visible rows add up without
    double-counting.  Costs are the exact priced portion only; unavailable and
    unattributed portions stay visible as counters rather than fake dollars.
    """
    from tcer.core import metrics

    try:
        with _connect(db_path) as con:
            if not _has_table_cached(db_path, con, _T3_SUBAGENTS):
                return OrchestrationInfo(provider_chain=provider_chain(db_path, thread_id))
            edge_rows = con.execute(
                f"select subagent_id, thread_id, run_id, parent_node_id, provider, driver, "
                f"provider_instance_id, child_thread_id, origin, status, started_at, "
                f"completed_at, payload_json from {_T3_SUBAGENTS} "
                "where child_thread_id is not null"
            ).fetchall()
            thread_rows = con.execute(
                f"select thread_id, title, payload_json from {_T3_THREADS}"
            ).fetchall() if _has_table_cached(db_path, con, _T3_THREADS) else []
            provider_rows = con.execute(
                f"select thread_id, provider_instance_id, first_run_ordinal, payload_json "
                f"from {_T3_PTHREADS}"
            ).fetchall() if _has_table_cached(db_path, con, _T3_PTHREADS) else []
    except sqlite3.Error:
        return OrchestrationInfo(provider_chain=provider_chain(db_path, thread_id))

    thread_meta: dict[str, tuple[str | None, dict]] = {}
    for tr in thread_rows:
        thread_meta[str(tr["thread_id"])] = (tr["title"], _json_obj(tr["payload_json"]))

    provider_refs: dict[str, list[tuple[int, str, NativeExecutionRef]]] = {}
    for pr in provider_rows:
        pp = _json_obj(pr["payload_json"])
        inst = _first_str(pr["provider_instance_id"], pp.get("providerInstanceId"))
        ref = _native_ref(pp, kind="thread", provider_instance_id=inst)
        if ref is not None:
            provider_refs.setdefault(str(pr["thread_id"]), []).append(
                (_as_int(pr["first_run_ordinal"]) or 0, str(inst or ""), ref))

    root_native_refs = tuple(
        ref for _ordinal, _inst, ref in sorted(provider_refs.get(thread_id, [])))

    def _thread_native_ref(tid: str, inst: str | None) -> NativeExecutionRef | None:
        rows = provider_refs.get(tid, [])
        if inst:
            rows = [row for row in rows if row[1] == inst] or rows
        return rows[-1][2] if rows else None

    children: dict[str, list[sqlite3.Row]] = {}
    for er in edge_rows:
        children.setdefault(str(er["thread_id"]), []).append(er)
    for rows in children.values():
        rows.sort(key=lambda r: (str(r["started_at"] or ""), str(r["subagent_id"] or "")))

    units: list[OrchestrationUnit] = []
    seen = {thread_id}

    def walk(parent: str, depth: int) -> None:
        for er in children.get(parent, []):
            child = str(er["child_thread_id"] or "")
            if not child or child in seen:
                continue
            seen.add(child)
            ep = _json_obj(er["payload_json"])
            child_title, child_tp = thread_meta.get(child, (None, {}))
            csel = child_tp.get("modelSelection") if isinstance(child_tp.get("modelSelection"), dict) else {}
            esel = ep.get("modelSelection") if isinstance(ep.get("modelSelection"), dict) else {}
            raw_model = _first_str(ep.get("model"), esel.get("model"), csel.get("model"))
            inst = _first_str(er["provider_instance_id"], ep.get("providerInstanceId"),
                              er["provider"], er["driver"])
            try:
                from tcer.core import file_cache
                u = file_cache.get_or_compute(
                    db_path,
                    ("t3_direct_usage", child, False,
                     file_cache.sqlite_wal_signature(db_path)),
                    lambda: _aggregate_single(
                        db_path, child, legacy_user_messages=False))
            except FileNotFoundError:
                u = TokenUsage()
            cost = metrics.cost_usd(u) if u.assistant_msgs else None
            native_ref = (_native_ref(ep, kind="task", provider_instance_id=inst,
                                      key="nativeTaskRef")
                          or _thread_native_ref(child, str(inst or "")))
            units.append(OrchestrationUnit(
                unit_id=child,
                title=_first_str(ep.get("title"), child_title),
                status=str(er["status"] or ep.get("status") or "").lower(),
                origin=str(er["origin"] or ep.get("origin") or ""),
                provider_instance_id=str(inst or ""),
                provider_key=provider_key(inst),
                driver=str(er["driver"] or ep.get("driver") or ""),
                model=pricing.normalize(raw_model) if raw_model else "",
                depth=depth,
                started_at=_ts(er["started_at"] or ep.get("startedAt")),
                completed_at=_ts(er["completed_at"] or ep.get("completedAt")),
                cost_usd=cost,
                input_tokens=u.input_tokens,
                cache_creation_input_tokens=u.cache_creation_input_tokens,
                cache_read_input_tokens=u.cache_read_input_tokens,
                output_tokens=u.output_tokens,
                assistant_turns=u.assistant_msgs,
                partial_usage_turns=u.partial_usage_turns,
                empty_usage_skipped=u.empty_usage_skipped,
                unattributed_input_tokens=u.unattributed_input_tokens,
                unattributed_output_tokens=u.unattributed_output_tokens,
                native_ref=native_ref,
            ))
            walk(child, depth + 1)

    walk(thread_id, 1)
    return OrchestrationInfo(
        provider_chain=provider_chain(db_path, thread_id),
        units=tuple(units),
        native_refs=root_native_refs,
    )


def orchestration_info(db_path: Path, thread_id: str) -> OrchestrationInfo:
    """Cached immutable orchestration projection for one root thread."""
    return _db_cached(db_path, ("t3_orchestration_info", thread_id),
                      lambda: _orchestration_info_uncached(db_path, thread_id))


# --------------------------------------------------------------------------- #
# Usage aggregation
# --------------------------------------------------------------------------- #

# T3 item type / dynamic tool name → canonical tool.
_T3_TOOL_MAP = {
    "read": "Read",
    "edit": "Edit",
    "write": "Write",
    "multiedit": "Edit",
    "multi_edit": "Edit",
    "notebookedit": "NotebookEdit",
    "notebook_edit": "NotebookEdit",
    "exec": "Bash",
    "bash": "Bash",
    "shell": "Bash",
    "run_terminal_command": "Bash",
    "runcommand": "Bash",
    "run_command": "Bash",
    "command": "Bash",
    "grep": "Grep",
    "search": "Grep",
    "file_search": "Grep",
    "find_file_by_name": "Glob",
    "glob": "Glob",
    "ls": "Glob",
    "list": "Glob",
    "read_terminal": "Read",
    "view": "Read",
    "webfetch": "WebFetch",
    "web_fetch": "WebFetch",
    "websearch": "WebSearch",
    "web_search": "WebSearch",
    "fetch": "WebFetch",
    "task": "Task",
    "run_subagent": "Task",
    "invoke_subagent": "Task",
    "subagent": "Task",
    "todowrite": "TodoWrite",
    "todo_write": "TodoWrite",
    "todo_list": "TodoWrite",
    "skill": "Skill",
    "askuserquestion": "AskUserQuestion",
    "ask_user_question": "AskUserQuestion",
    "mcp_call_tool": "mcp",
    # T3 编排控制面：不是文件编辑工具，统一归入 Task（子代理/委派维度）。
    "delegate_task": "Task",
    "task_status": "Task",
    "task_cancel": "Task",
    "t3_thread_read": "Task",
    "orchestrator_capabilities": "Task",
}

_T3_ITEM_TOOL = {
    "command_execution": "Bash",
    "file_search": "Glob",
    "file_change": "Edit",
    "todo_list": "TodoWrite",
}


def _mcp_server_from_source(payload: dict) -> str:
    """Extract MCP server name from T3 ``toolSource`` (``{"key": "mcp:<srv>"}``)."""
    ts = payload.get("toolSource")
    if not isinstance(ts, dict):
        return ""
    key = ts.get("key")
    if isinstance(key, str) and key.lower().startswith("mcp:"):
        return key[4:].strip()
    return ""


def _canonical_tool(raw: str, item_type: str, payload: dict) -> str:
    """Map a T3 item to a canonical tool name ("" → not a real tool call)."""
    if item_type == "dynamic_tool":
        name = _first_str(payload.get("toolName"), payload.get("name"))
        if not name:
            nref = payload.get("nativeItemRef")
            nid = nref.get("nativeId") if isinstance(nref, dict) else None
            if isinstance(nid, str) and ":" in nid:
                name = nid.split(":", 1)[0]
        if not name:
            return "Tool"
        lower = str(name).lower().strip()
        # External MCP integrations declare toolSource={"key": "mcp:<srv>"} and
        # emit dotted "<srv>.<tool>" names (e.g. firecrawl.firecrawl_scrape);
        # normalize to mcp__<srv>__<tool> to match Claude/Antigravity (#28).
        # Built-in t3-code tools stay on the control-plane mapping path below.
        srv = _mcp_server_from_source(payload)
        if srv and srv.lower() != "t3-code" and not lower.startswith("mcp__"):
            raw_s = str(name).strip()
            pref = srv + "."
            leaf = raw_s[len(pref):] if raw_s.lower().startswith(pref.lower()) else raw_s
            if leaf:
                return f"mcp__{srv}__{leaf}"
        m = re.fullmatch(r"called\s+(.+?)\s+from\s+t3-code", lower)
        if m:
            lower = m.group(1).replace("-", "_")
        for prefix in ("mcp__t3-code__", "t3-code."):
            if lower.startswith(prefix):
                lower = lower[len(prefix):]
        lower = lower.replace("-", "_")
        if lower in _T3_TOOL_MAP:
            return _T3_TOOL_MAP[lower]
        if lower.startswith("mcp__") or lower.startswith("mcp_"):
            return str(name)
        for canon in ("Read", "Edit", "Write", "Grep", "Glob", "Bash", "Task",
                      "WebSearch", "WebFetch", "TodoWrite"):
            if lower == canon.lower():
                return canon
        return str(name)
    if item_type == "file_search":
        nref = payload.get("nativeItemRef")
        nid = nref.get("nativeId") if isinstance(nref, dict) else None
        if isinstance(nid, str) and ":" in nid:
            head = nid.split(":", 1)[0].lower()
            if head in _T3_TOOL_MAP:
                return _T3_TOOL_MAP[head]
        return "Glob"
    return _T3_ITEM_TOOL.get(item_type, "")


def _item_path(payload: dict) -> str:
    fp = _first_str(payload.get("fileName"), payload.get("file_path"),
                    payload.get("filePath"), payload.get("path"))
    if fp:
        return fp
    inp = payload.get("input")
    if isinstance(inp, dict):
        for k in ("file_path", "filePath", "path", "Path", "notebook_path"):
            v = inp.get(k)
            if isinstance(v, str) and v:
                return v
    return ""


def aggregate_usage(db_path: Path, thread_id: str) -> TokenUsage:
    """Usage of a root thread with every descendant folded exactly once."""
    usages: list[TokenUsage] = []
    seen = {thread_id}

    def collect(tid: str, *, root: bool) -> None:
        try:
            from tcer.core import file_cache
            usages.append(file_cache.get_or_compute(
                db_path,
                ("t3_direct_usage", tid, root,
                 file_cache.sqlite_wal_signature(db_path)),
                lambda: _aggregate_single(
                    db_path, tid, legacy_user_messages=root)))
        except FileNotFoundError:
            return
        for child in subagent_ids(db_path, tid):
            if child in seen:
                continue
            seen.add(child)
            collect(child, root=False)

    collect(thread_id, root=True)
    return TokenUsage.merge_many(usages)


def _turn_model(usage: dict | None, turn_payload: dict, default: str) -> str:
    """Best per-turn model id; empty when attribution would be fabricated."""
    models = usage.get("models") if isinstance(usage, dict) else None
    raw = None
    if isinstance(models, list) and len(models) == 1:
        raw = models[0]
    elif not models:
        raw = _first_str(turn_payload.get("model"), default)
    # len(models) > 1 cannot be allocated exactly across models.
    return pricing.normalize(raw) if raw else ""


def _aggregate_single(db_path: Path, thread_id: str, *,
                      legacy_user_messages: bool = True) -> TokenUsage:
    u = TokenUsage()
    with _connect(db_path) as con:
        trow = con.execute(
            f"select title, created_at, updated_at, payload_json "
            f"from {_T3_THREADS} where thread_id = ?", (thread_id,),
        ).fetchone()
        if trow is None:
            raise FileNotFoundError(f"T3 thread '{thread_id}' not found")
        ptrows = con.execute(
            f"select provider_turn_id, ordinal, status, started_at, "
            f"completed_at, payload_json from {_T3_PTURNS} "
            "where thread_id = ? order by ordinal",
            (thread_id,),
        ).fetchall() if _has_table_cached(db_path, con, _T3_PTURNS) else []
        items = con.execute(
            f"select type, status, provider_turn_id, cast(payload_json as blob) as payload_json "
            f"from {_T3_ITEMS} where thread_id = ? order by ordinal",
            (thread_id,),
        ).fetchall() if _has_table_cached(db_path, con, _T3_ITEMS) else []
        srow = con.execute(
            f"select model, payload_json from {_T3_PSESSIONS} "
            "where thread_id = ? order by updated_at limit 1",
            (thread_id,),
        ).fetchone() if _has_table_cached(db_path, con, _T3_PSESSIONS) else None

    payload = _json_obj(trow["payload_json"])
    sel = payload.get("modelSelection") if isinstance(payload.get("modelSelection"), dict) else {}
    spayload = _json_obj(srow["payload_json"]) if srow else {}
    model = _first_str(sel.get("model"), srow["model"] if srow else None,
                       spayload.get("model") if isinstance(spayload, dict) else None)
    model = pricing.normalize(model) if model else ""
    if model:
        u.models.add(model)
    u.started_at = _ts(trow["created_at"])
    u.ended_at = _ts(trow["updated_at"])
    if u.started_at and u.ended_at:
        u.session_duration_ms = max(0, u.ended_at - u.started_at)

    # ── provider turns: usage (有则计) + turn index mapping ──
    # 生成耗时估算：provider_turn 的 completed−started 是整轮墙钟（含工具执行，
    # 与 Claude turn_duration 同类，不能当补全耗时）；改用回合内
    # assistant_message+reasoning 项自身的 startedAt→completedAt 之和。
    gen_ms_of: dict[str, int] = {}
    for r in items:
        if str(r["type"] or "") not in ("assistant_message", "reasoning"):
            continue
        o = _json_obj(r["payload_json"])
        s, e = _ts(o.get("startedAt")), _ts(o.get("completedAt"))
        pid = str(r["provider_turn_id"] or o.get("providerTurnId") or "")
        if pid and s and e and e > s:
            gen_ms_of[pid] = gen_ms_of.get(pid, 0) + (e - s)
    turn_of: dict[str, int] = {}
    turn_no = -1
    for r in ptrows:
        p = _json_obj(r["payload_json"])
        usage = p.get("turnTokenUsage") if isinstance(p.get("turnTokenUsage"), dict) else None
        pid = str(r["provider_turn_id"])
        turn_no += 1
        turn_of[pid] = turn_no
        turn_model = _turn_model(usage, p, model)
        if turn_model:
            u.models.add(turn_model)
        if isinstance(usage, dict):
            other = usage.get("otherUsage")
            if isinstance(other, dict):
                # 上游账本确认存在、但缺缓存/模型拆分的原生子代理或压缩用量；
                # 单列保留真实性，绝不并入 per_model 精确定价。
                u.unattributed_input_tokens += _as_int(other.get("inputTokens"))
                u.unattributed_output_tokens += _as_int(other.get("outputTokens"))
        ustatus = str(usage.get("usageStatus") or "") if isinstance(usage, dict) else ""
        if ustatus not in ("complete", "partial"):
            # usageStatus unavailable → 真实成本存在但本地无计量（显示不适用）
            u.empty_usage_skipped += 1
            continue
        if ustatus == "partial":
            u.partial_usage_turns += 1
        i = _as_int(usage.get("inputTokens"))
        cr = _as_int(usage.get("cachedInputTokens"))
        cw = _as_int(usage.get("cacheCreationTokens"))
        o = _as_int(usage.get("outputTokens"))
        rsn = _as_int(usage.get("reasoningTokens"))
        # T3/anthropic convention: cachedInput/cacheCreation are subsets of
        # inputTokens (same as Claude); reasoning rides inside output.
        net_i = max(0, i - cr - cw)
        if i + o + cr + cw + rsn <= 0:
            u.empty_usage_skipped += 1
            continue
        turn = turn_no
        u.input_tokens += net_i
        u.output_tokens += o
        u.cache_read_input_tokens += cr
        u.cache_creation_input_tokens += cw
        u.reasoning_output_tokens += rsn
        u.assistant_msgs += 1
        u.bucket(turn_model).add(net_i, cw, cr, o)
        ctx = i + cw  # inputTokens 可能已含 cache_write；峰值取大者
        u.peak_input_tokens = max(u.peak_input_tokens, ctx)
        start = _ts(r["started_at"])
        end = _ts(r["completed_at"])
        dur = (end - start) if (start and end and end > start) else None
        u.add_est_gen_sample(o, gen_ms_of.get(pid))
        u.turn_stats.append(TurnStat(
            turn=turn, ts=start, input_tokens=net_i, cache_write=cw,
            cache_read=cr, output_tokens=o, duration_ms=dur,
            model=turn_model,
        ))

    # ── turn items: prompts / tools / thinking / errors / timeline ──
    for r in items:
        itype = str(r["type"] or "")
        if itype in _SKIP_ITEM_TYPES:
            continue
        o = _json_obj(r["payload_json"])
        status = str(r["status"] or o.get("status") or "").lower()
        pturn = str(r["provider_turn_id"] or o.get("providerTurnId") or "")
        turn = turn_of.get(pturn, 0)
        if itype == "user_message":
            text = o.get("text") if isinstance(o.get("text"), str) else ""
            if text.strip() and _is_real_user_message(
                    o, legacy_allow=legacy_user_messages):
                u.user_msgs += 1
                u.user_message_texts.append(truncate_summary(text.strip(), 500))
                if not u.first_prompt_chars:
                    u.first_prompt_chars = len(text.strip())
                if text.strip().startswith("/"):
                    u.slash_command_count += 1
            continue
        if itype == "reasoning":
            u.thinking_count += 1
            continue
        if itype in ("assistant_message", "plan"):
            continue
        tool = _canonical_tool(str(o.get("toolName") or ""), itype, o)
        if not tool:
            continue
        u.tool_calls[tool] = u.tool_calls.get(tool, 0) + 1
        u.tool_ops.append(ToolOp(turn, tool, _item_path(o)))
        failed = status in ("failed", "error")
        if itype == "command_execution":
            ec = o.get("exitCode")
            if ec is not None and _as_int(ec) != 0:
                failed = True
        if failed:
            u.tool_errors += 1
            u.tool_errors_by_tool[tool] = u.tool_errors_by_tool.get(tool, 0) + 1
        if tool == "WebSearch":
            u.web_search_count += 1
            if status == "completed":
                u.web_search_end_count += 1
    return u


# --------------------------------------------------------------------------- #
# LOC replay (file_change.diffStr, completed only)
# --------------------------------------------------------------------------- #

_HUNK_RE = re.compile(r"^@@\s+-(\d+)(?:,(\d+))?\s+\+(\d+)(?:,(\d+))?\s+@@")


def _unified_diff_counts(diff: str) -> tuple[int, int]:
    """Count added/deleted payload lines in a unified diff.

    Hunk membership must be parsed explicitly: inside a hunk ``--foo`` is a
    deleted source line whose content starts with ``-``, not a ``---`` file
    header; likewise ``++foo`` is an added line.  The naive global prefix test
    drops exactly those lines and systematically undercounts markdown bullets
    and diff-like source content.  Hunk old/new counts are authoritative; a
    truncated/malformed tail stops the hunk rather than inventing content.
    """
    lines = diff.splitlines()
    adds = dels = 0
    i = 0
    while i < len(lines):
        m = _HUNK_RE.match(lines[i])
        if not m:
            i += 1
            continue
        old_left = int(m.group(2) or "1")
        new_left = int(m.group(4) or "1")
        i += 1
        while i < len(lines) and (old_left > 0 or new_left > 0):
            line = lines[i]
            if line.startswith("\\"):
                i += 1
                continue
            prefix = line[:1]
            if prefix == " ":
                old_left -= 1
                new_left -= 1
            elif prefix == "-":
                dels += 1
                old_left -= 1
            elif prefix == "+":
                adds += 1
                new_left -= 1
            else:
                break
            i += 1
    return adds, dels


def _loc_scan(db_path: Path, thread_id: str, meta: SessionMeta):
    """``(SessionLoc, has_signal)`` with descendants folded exactly once."""
    from tcer.core.loc import _LocAccumulator, merge_session_locs
    seen: set[str] = set()
    slocs = []
    sig = False

    def fold(tid: str) -> None:
        nonlocal sig
        if tid in seen:
            return
        seen.add(tid)
        try:
            sl, saw = _loc_scan_single(db_path, tid)
        except FileNotFoundError:
            return
        slocs.append(sl)
        sig = sig or saw
        for child in subagent_ids(db_path, tid):
            fold(child)

    fold(thread_id)
    if not slocs:
        return _LocAccumulator().finish(), False
    return merge_session_locs(slocs), sig


def _loc_scan_single(db_path: Path, thread_id: str):
    from tcer.core.loc import _LocAccumulator
    acc = _LocAccumulator()
    saw = False
    try:
        with _connect(db_path) as con:
            if not _has_table_cached(db_path, con, _T3_ITEMS):
                return acc.finish(), False
            rows = con.execute(
                f"select status, cast(payload_json as blob) as payload_json from {_T3_ITEMS} "
                "where thread_id = ? and type = 'file_change' order by ordinal",
                (thread_id,),
            ).fetchall()
    except sqlite3.Error:
        return acc.finish(), False
    for r in rows:
        if str(r["status"] or "").lower() != "completed":
            continue                                  # 结果裁决：失败不回放
        o = _json_obj(r["payload_json"])
        diff = o.get("diffStr")
        fp = _item_path(o)
        if not isinstance(diff, str) or not diff.strip() or not fp:
            continue
        adds, dels = _unified_diff_counts(diff)
        if not adds and not dels:
            continue
        saw = True
        acc.on_tool_use("Edit", {"file_path": fp,
                                 "old_string": "x\n" * dels,
                                 "new_string": "x\n" * adds})
    return acc.finish(), saw


def session_loc_full(db_path: Path, thread_id: str):
    meta = read_session_meta(db_path, thread_id)
    return _loc_scan(db_path, thread_id, meta)[0]


def has_loc_signal(db_path: Path, thread_id: str) -> bool:
    meta = read_session_meta(db_path, thread_id)
    return _loc_scan(db_path, thread_id, meta)[1]


# --------------------------------------------------------------------------- #
# User messages (user_input SSOT 口径)
# --------------------------------------------------------------------------- #

def read_user_messages(db_path: Path, thread_id: str) -> list[str]:
    return [t for t, _ in read_user_messages_timed(db_path, thread_id)]


def read_user_messages_timed(db_path: Path, thread_id: str) -> list[tuple[str, int | None]]:
    return _db_cached(db_path, ("t3_user_msgs", thread_id),
                      lambda: _read_user_messages_timed_uncached(db_path, thread_id))


def _read_user_messages_timed_uncached(db_path: Path, thread_id: str) -> list[tuple[str, int | None]]:
    out: list[tuple[str, int | None]] = []
    legacy_allow = not thread_is_child(db_path, thread_id)
    with _connect(db_path) as con:
        if not _has_table_cached(db_path, con, _T3_ITEMS):
            return []
        rows = con.execute(
            f"select cast(payload_json as blob) as payload_json from {_T3_ITEMS} where thread_id = ? "
            "and type = 'user_message' order by ordinal",
            (thread_id,),
        ).fetchall()
    for r in rows:
        o = _json_obj(r["payload_json"])
        text = o.get("text") if isinstance(o.get("text"), str) else ""
        if not text.strip() or not _is_real_user_message(o, legacy_allow=legacy_allow):
            continue
        out.append((truncate_summary(text.strip(), 500),
                    _ts(o.get("startedAt"))))
    return out


# --------------------------------------------------------------------------- #
# Conversation view
# --------------------------------------------------------------------------- #

def read_conversation(db_path: Path, thread_id: str) -> list[dict]:
    """Ordered conversation: text / thinking / tool_use / tool_result."""
    convo: list[dict] = []
    with _connect(db_path) as con:
        if not _has_table_cached(db_path, con, _T3_ITEMS):
            return []
        rows = con.execute(
            f"select type, status, payload_json from {_T3_ITEMS} "
            "where thread_id = ? order by ordinal", (thread_id,),
        ).fetchall()
    for r in rows:
        o = _json_obj(r["payload_json"])
        itype = str(r["type"] or "")
        ts = _ts(o.get("startedAt"))
        if itype in _SKIP_ITEM_TYPES:
            continue
        if itype == "user_message":
            text = o.get("text")
            if isinstance(text, str) and text.strip():
                convo.append({"role": "user", "type": "text",
                              "text": text.strip(), "ts": ts})
        elif itype == "assistant_message":
            text = o.get("text")
            if isinstance(text, str) and text.strip():
                convo.append({"role": "assistant", "type": "text",
                              "text": text.strip(), "ts": ts})
        elif itype == "reasoning":
            text = o.get("text")
            if isinstance(text, str) and text.strip():
                convo.append({"role": "assistant", "type": "thinking",
                              "text": text.strip(), "ts": ts})
        elif itype == "todo_list":
            continue
        else:
            tool = _canonical_tool(str(o.get("toolName") or ""), itype, o)
            if not tool:
                continue
            cid = _first_str(o.get("id"),
                             (o.get("nativeItemRef") or {}).get("nativeId")
                             if isinstance(o.get("nativeItemRef"), dict) else None)
            convo.append({
                "role": "assistant", "type": "tool_use", "name": tool,
                "id": cid,
                "input": o.get("input") if isinstance(o.get("input"), dict)
                else {"command": o.get("input")} if o.get("input") else {},
                "ts": ts,
            })
            out = o.get("output")
            status = str(r["status"] or o.get("status") or "").lower()
            if itype == "file_change" and not out:
                out = o.get("diffStr")
            convo.append({
                "role": "tool", "type": "tool_result", "tool_use_id": cid,
                "is_error": status in ("failed", "error")
                or (itype == "command_execution" and _as_int(o.get("exitCode")) != 0
                    and o.get("exitCode") is not None),
                "text": out if isinstance(out, str)
                else json.dumps(out, ensure_ascii=False, default=str)
                if out is not None else "",
                "ts": _ts(o.get("completedAt")),
            })
    return convo
