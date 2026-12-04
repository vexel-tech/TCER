"""Cross-source native execution identity links.

T3 records strong references to the native harness sessions it drives
(``nativeThreadRef`` / ``nativeTaskRef``).  This module resolves those references
against local source stores and reconciles their metering/LOC projections.
It never mutates or hides either source.  Aggregate views may consume the
explicit adjustment ledger only after the same-execution proof encoded here;
implicit title/time/path matching remains forbidden.
"""
from __future__ import annotations

import os
import sqlite3
import time
from dataclasses import dataclass, replace
from pathlib import Path

from tcer.core.models import NativeExecutionRef
from tcer.core.t3_reader import _turn_model, provider_key

_CACHE_TTL_SEC = 5.0
_INDEX_CACHE: dict[str, tuple[float, dict[str, Path]]] = {}


@dataclass(frozen=True)
class NativeLink:
    """Resolution result for one T3 native execution reference."""

    ref: NativeExecutionRef
    source: str
    exists: bool
    path: Path | None = None
    note: str = ""

    @property
    def strong(self) -> bool:
        return self.ref.strength.lower() == "strong"


def _put(source: str, index: dict[str, Path]) -> dict[str, Path]:
    _INDEX_CACHE[source] = (time.monotonic(), index)
    return index


def _cached(source: str) -> dict[str, Path] | None:
    hit = _INDEX_CACHE.get(source)
    if hit is None or time.monotonic() - hit[0] > _CACHE_TTL_SEC:
        return None
    return hit[1]


def clear_cache() -> None:
    """Drop identity indexes (tests / explicit refresh)."""
    _INDEX_CACHE.clear()


def _devin_index() -> dict[str, Path]:
    cached = _cached("devin")
    if cached is not None:
        return cached
    from tcer.core import devin_reader

    out: dict[str, Path] = {}
    for db in devin_reader.discover_databases():
        try:
            uri = db.resolve().as_uri() + "?mode=ro"
            con = sqlite3.connect(uri, uri=True, timeout=2.0)
            try:
                rows = con.execute("select id from sessions").fetchall()
            finally:
                con.close()
        except (sqlite3.Error, OSError):
            continue
        for (sid,) in rows:
            out.setdefault(str(sid), db)
    return _put("devin", out)


def _claude_index() -> dict[str, Path]:
    cached = _cached("claude")
    if cached is not None:
        return cached
    from tcer.core import paths

    out: dict[str, Path] = {}
    for root in paths.claude_config_dirs():
        proots = root / "projects"
        try:
            project_dirs = [d for d in proots.iterdir() if d.is_dir()]
        except OSError:
            continue
        for pd in project_dirs:
            try:
                files = list(pd.glob("*.jsonl"))
            except OSError:
                continue
            for f in files:
                out.setdefault(f.stem, f)
    return _put("claude", out)


def _antigravity_index() -> dict[str, Path]:
    cached = _cached("antigravity")
    if cached is not None:
        return cached
    from tcer.core.paths import antigravity_roots

    out: dict[str, Path] = {}
    for root in antigravity_roots():
        conv = root / "conversations"
        try:
            names = os.listdir(conv)
        except OSError:
            continue
        for name in names:
            if name.endswith(".db"):
                out.setdefault(name[:-3], conv / name)
    return _put("antigravity", out)


def _index_for(source: str) -> dict[str, Path]:
    if source == "devin":
        return _devin_index()
    if source == "claude":
        return _claude_index()
    if source == "antigravity":
        return _antigravity_index()
    return {}


def resolve_native_ref(ref: NativeExecutionRef | None) -> NativeLink | None:
    """Resolve one upstream reference against the matching local native store.

    ``kind='task'`` references are harness-internal task ids, not independently
    metered sessions; they are reported as non-resolvable by design.  Weak
    references are returned but callers must not use them for automatic stitching.
    """
    if ref is None:
        return None
    source = provider_key(ref.provider_instance_id or ref.driver)
    if ref.kind != "thread":
        return NativeLink(ref, source, False, None, "harness 内部任务引用")
    index = _index_for(source)
    path = index.get(ref.native_id)
    note = "" if path else "未在本地对应源找到"
    if ref.strength.lower() != "strong":
        note = (note + "；" if note else "") + "弱引用，不用于自动缝合"
    return NativeLink(ref, source, path is not None, path, note)


def resolve_orchestration(info) -> dict[str, NativeLink]:
    """Resolve all visible units plus root handoff thread references.

    Keys are ``unit:<unit_id>`` for execution units and ``root:<native_id>`` for
    root provider-thread handoff segments.  Duplicate native ids collapse in the
    root namespace, which is correct for identity purposes.
    """
    out: dict[str, NativeLink] = {}
    for unit in getattr(info, "units", ()) or ():
        link = resolve_native_ref(getattr(unit, "native_ref", None))
        if link is not None:
            out[f"unit:{unit.unit_id}"] = link
    for ref in getattr(info, "native_refs", ()) or ():
        link = resolve_native_ref(ref)
        if link is not None:
            out[f"root:{ref.native_id}"] = link
    return out


def orchestration_link_summary(info) -> tuple[int, int, int]:
    """(strong thread refs, locally resolved, harness-internal task refs)."""
    strong = found = internal = 0
    refs = list(getattr(info, "native_refs", ()) or ())
    refs.extend(u.native_ref for u in getattr(info, "units", ()) or () if u.native_ref)
    for ref in refs:
        if ref is None:
            continue
        if ref.kind != "thread":
            internal += 1
            continue
        if ref.strength.lower() != "strong":
            continue
        strong += 1
        link = resolve_native_ref(ref)
        if link is not None and link.exists:
            found += 1
    return strong, found, internal


@dataclass(frozen=True)
class ExecutionReconciliation:
    """Metering comparison for one linked execution; never mutates either side."""

    key: str
    native_id: str
    source: str
    status: str                 # native_authoritative / consistent / native_detailed / native_covering / divergent / native_missing / unavailable
    t3_usage: object | None = None
    native_usage: object | None = None
    note: str = ""
    t3_loc_added: int = 0
    t3_loc_deleted: int = 0
    native_loc_added: int = 0
    native_loc_deleted: int = 0
    loc_status: str = "unknown"  # consistent / divergent / unknown
    loc_overlap_added: int = 0
    loc_overlap_deleted: int = 0
    loc_matched_events: int = 0
    t3_user_msgs: int = 0
    native_user_msgs: int = 0
    user_msg_overlap: int = 0


def _t3_segment_usage(db_path: Path, provider_thread_id: str, default_model: str = ""):
    """Aggregate one T3 provider-thread segment using turnTokenUsage billing semantics."""
    import json
    from tcer.core.models import TokenUsage

    u = TokenUsage()
    try:
        uri = db_path.resolve().as_uri() + "?mode=ro"
        con = sqlite3.connect(uri, uri=True, timeout=2.0)
        try:
            rows = con.execute(
                "select payload_json from orchestration_v2_projection_provider_turns "
                "where provider_thread_id = ?", (provider_thread_id,)).fetchall()
        finally:
            con.close()
    except (sqlite3.Error, OSError):
        return u
    for (payload,) in rows:
        try:
            turn_payload = json.loads(payload or "{}")
            tu = (turn_payload.get("turnTokenUsage") or {})
        except (TypeError, ValueError):
            continue
        status = str(tu.get("usageStatus") or "")
        if status == "unavailable":
            u.empty_usage_skipped += 1
            continue
        if status not in ("complete", "partial"):
            continue
        if status == "partial":
            u.partial_usage_turns += 1
        gross = int(tu.get("inputTokens") or 0)
        cw = int(tu.get("cacheCreationTokens") or 0)
        cr = int(tu.get("cachedInputTokens") or tu.get("cacheReadTokens") or 0)
        # T3 inputTokens is gross input; cache creation/read are subsets.
        u.input_tokens += max(gross - cw - cr, 0)
        u.cache_creation_input_tokens += cw
        u.cache_read_input_tokens += cr
        u.output_tokens += int(tu.get("outputTokens") or 0)
        u.reasoning_output_tokens += int(tu.get("reasoningTokens") or 0)
        u.assistant_msgs += 1
        turn_model = _turn_model(tu, turn_payload, default_model)
        if turn_model:
            u.models.add(turn_model)
        u.bucket(turn_model).add(max(gross - cw - cr, 0), cw, cr,
                                 int(tu.get("outputTokens") or 0))
        other = tu.get("otherUsage") or {}
        u.unattributed_input_tokens += int(other.get("inputTokens") or 0)
        u.unattributed_output_tokens += int(other.get("outputTokens") or 0)
    return u


def _t3_segment_for_native(db_path: Path, root_thread_id: str, native_id: str) -> tuple[str | None, object]:
    """Find the provider-thread segment carrying native_id and aggregate its T3 usage."""
    import json
    try:
        uri = db_path.resolve().as_uri() + "?mode=ro"
        con = sqlite3.connect(uri, uri=True, timeout=2.0)
        try:
            rows = con.execute(
                "select provider_thread_id,thread_id,payload_json from orchestration_v2_projection_provider_threads "
                "where thread_id = ?", (root_thread_id,)).fetchall()
        finally:
            con.close()
    except (sqlite3.Error, OSError):
        return None, None
    for ptid, thread_id, payload in rows:
        try:
            ref = ((json.loads(payload or "{}").get("nativeThreadRef") or {}))
        except (TypeError, ValueError):
            ref = {}
        if str(ref.get("nativeId") or "") != native_id:
            continue
        default_model = ""
        try:
            uri = db_path.resolve().as_uri() + "?mode=ro"
            con = sqlite3.connect(uri, uri=True, timeout=2.0)
            try:
                trow = con.execute(
                    "select payload_json from orchestration_v2_projection_threads where thread_id = ?",
                    (thread_id,)).fetchone()
            finally:
                con.close()
            if trow:
                sel = json.loads(trow[0] or "{}").get("modelSelection") or {}
                if isinstance(sel.get("model"), str):
                    default_model = sel["model"]
        except (sqlite3.Error, OSError, TypeError, ValueError):
            default_model = ""
        return ptid, _t3_segment_usage(db_path, ptid, default_model)
    return None, None


def _loc_pair(sl) -> tuple[int, int]:
    if sl is None:
        return 0, 0
    return int(getattr(sl, "added", 0) or 0), int(getattr(sl, "deleted", 0) or 0)


def _scan_t3_diff_rows(rows):
    """Replay completed T3 file_change rows exactly like t3_reader."""
    import json
    from tcer.core import t3_reader
    from tcer.core.loc import _LocAccumulator

    acc = _LocAccumulator()
    for status, payload in rows:
        if str(status or "").lower() != "completed":
            continue
        try:
            o = json.loads(payload or "{}")
        except (TypeError, ValueError):
            continue
        diff = o.get("diffStr")
        fp = t3_reader._item_path(o)
        if not isinstance(diff, str) or not diff.strip() or not fp:
            continue
        adds, dels = t3_reader._unified_diff_counts(diff)
        if adds or dels:
            acc.on_tool_use("Edit", {"file_path": fp,
                                     "old_string": "x\n" * dels,
                                     "new_string": "x\n" * adds})
    return acc.finish()


def _t3_db_cached(db_path: Path, key, factory):
    from tcer.core import file_cache
    return file_cache.get_or_compute(
        db_path, (key, file_cache.sqlite_wal_signature(db_path)), factory)


def _t3_segment_file_change_rows(db_path: Path, provider_thread_id: str):
    """Raw ``(status, payload_json)`` file_change rows for one provider segment."""
    return _t3_db_cached(
        db_path, ("t3_segment_file_rows", provider_thread_id),
        lambda: _t3_segment_file_change_rows_uncached(db_path, provider_thread_id))


def _t3_segment_file_change_rows_uncached(db_path: Path, provider_thread_id: str):
    try:
        uri = db_path.resolve().as_uri() + "?mode=ro"
        con = sqlite3.connect(uri, uri=True, timeout=2.0)
        try:
            return con.execute(
                "select i.status,i.payload_json "
                "from orchestration_v2_projection_turn_items i "
                "join orchestration_v2_projection_provider_turns pt "
                "on i.provider_turn_id = pt.provider_turn_id "
                "where pt.provider_thread_id = ? and i.type = 'file_change' "
                "order by i.ordinal", (provider_thread_id,)).fetchall()
        finally:
            con.close()
    except (sqlite3.Error, OSError):
        return None


def _t3_thread_file_change_rows(db_path: Path, thread_id: str):
    """Raw ``(status, payload_json)`` direct file_change rows for one T3 thread."""
    return _t3_db_cached(
        db_path, ("t3_thread_file_rows", thread_id),
        lambda: _t3_thread_file_change_rows_uncached(db_path, thread_id))


def _t3_thread_file_change_rows_uncached(db_path: Path, thread_id: str):
    try:
        uri = db_path.resolve().as_uri() + "?mode=ro"
        con = sqlite3.connect(uri, uri=True, timeout=2.0)
        try:
            return con.execute(
                "select status,payload_json from orchestration_v2_projection_turn_items "
                "where thread_id = ? and type = 'file_change' order by ordinal",
                (thread_id,)).fetchall()
        finally:
            con.close()
    except (sqlite3.Error, OSError):
        return None


def _t3_segment_loc(db_path: Path, provider_thread_id: str):
    """LOC for one provider-thread segment via turn_items.provider_turn_id attribution."""
    rows = _t3_segment_file_change_rows(db_path, provider_thread_id)
    return None if rows is None else _scan_t3_diff_rows(rows)


def _t3_thread_direct_loc(db_path: Path, thread_id: str):
    """Direct LOC for one T3 thread; descendants remain separate visible units."""
    rows = _t3_thread_file_change_rows(db_path, thread_id)
    return None if rows is None else _scan_t3_diff_rows(rows)


def _norm_file_identity(path: str) -> str:
    """Slash/case-insensitive path identity for T3/native file-change evidence."""
    p = str(path or "").strip().replace("/", "\\")
    if len(p) >= 4 and p[0] == "\\" and p[1].isalpha() and p[2] == ":":
        p = p[1:]
    return p.casefold().rstrip("\\")


def _t3_write_event_overlap(rows, native_events) -> tuple[int, int, int]:
    """LOC duplicated by T3 file_change rows with strong native Write call ids.

    T3 sometimes projects a file_change row but leaves ``diffStr`` empty for a large
    write.  Those rows contribute no T3 LOC and explain scalar divergence without
    creating overlap.  Only non-empty T3 diffs whose path and added/deleted counts
    exactly match the successful native Write event are deductible; anything else
    remains double-counted rather than guessed.
    """
    import json
    from tcer.core import t3_reader

    used: set[str] = set()
    added = deleted = matched = 0
    for status, payload in rows or ():
        if str(status or "").lower() != "completed":
            continue
        try:
            o = json.loads(payload or "{}")
        except (TypeError, ValueError):
            continue
        diff = o.get("diffStr")
        fp = t3_reader._item_path(o)
        if not isinstance(diff, str) or not diff.strip() or not fp:
            continue
        ta, td = t3_reader._unified_diff_counts(diff)
        if not (ta or td):
            continue
        ref = o.get("nativeItemRef")
        if not isinstance(ref, dict) or str(ref.get("strength") or "").lower() != "strong":
            continue
        cid = str(ref.get("nativeId") or "")
        if not cid or cid in used or cid not in native_events:
            continue
        nfp, na, nd = native_events[cid]
        if (ta, td) != (na, nd) or _norm_file_identity(fp) != _norm_file_identity(nfp):
            continue
        used.add(cid)
        added += ta
        deleted += td
        matched += 1
    return added, deleted, matched


def _with_antigravity_loc_event_overlap(row: ExecutionReconciliation, link, rows):
    """Attach exact per-write LOC overlap evidence to an Antigravity row."""
    if row.source != "antigravity" or row.loc_status == "consistent":
        return row
    if link is None or not link.exists or link.path is None or rows is None:
        return row
    from tcer.core import antigravity_reader, file_cache
    events = file_cache.get_or_compute(
        link.path,
        ("antigravity_write_events", file_cache.sqlite_wal_signature(link.path)),
        lambda: antigravity_reader.successful_write_events(link.path))
    added, deleted, matched = _t3_write_event_overlap(rows, events)
    if not matched:
        return row
    return replace(row, loc_overlap_added=added,
                   loc_overlap_deleted=deleted, loc_matched_events=matched)


def _norm_user_msg(text: str) -> str:
    return " ".join((text or "").split())


def _user_msg_overlap(a, b) -> int:
    """Greedy exact-text + close-timestamp overlap; repeated prompts stay distinct."""
    remaining = [(_norm_user_msg(t), ts) for t, ts in b]
    n = 0
    for text, ts in sorted(((_norm_user_msg(t), ts) for t, ts in a), key=lambda x: x[1] or 0):
        best = None
        for i, (nt, nts) in enumerate(remaining):
            if nt != text or not text:
                continue
            if ts is not None and nts is not None and abs(ts - nts) > 2000:
                continue
            if best is None or abs((nts or 0) - (ts or 0)) < abs((remaining[best][1] or 0) - (ts or 0)):
                best = i
        if best is not None:
            remaining.pop(best)
            n += 1
    return n


def _t3_segment_user_msgs(db_path: Path, provider_thread_id: str):
    """Human user_message rows attributed to one provider-thread segment."""
    return _t3_db_cached(
        db_path, ("t3_segment_user_msgs", provider_thread_id),
        lambda: _t3_segment_user_msgs_uncached(db_path, provider_thread_id))


def _t3_segment_user_msgs_uncached(db_path: Path, provider_thread_id: str):
    import json
    from tcer.core.reader import parse_timestamp_ms
    try:
        uri = db_path.resolve().as_uri() + "?mode=ro"
        con = sqlite3.connect(uri, uri=True, timeout=2.0)
        try:
            rows = con.execute(
                "select payload_json from orchestration_v2_projection_turn_items "
                "where thread_id in (select thread_id from orchestration_v2_projection_turn_items) "
                "and type = 'user_message' order by ordinal").fetchall()
        finally:
            con.close()
    except (sqlite3.Error, OSError):
        return []
    out = []
    for (payload,) in rows:
        try:
            o = json.loads(payload or "{}")
        except (TypeError, ValueError):
            continue
        if o.get("providerThreadId") != provider_thread_id or o.get("createdBy") != "user":
            continue
        text = o.get("text")
        if isinstance(text, str) and text.strip():
            out.append((text.strip(), parse_timestamp_ms(o.get("startedAt") or o.get("createdAt"))))
    return out


def load_native_user_messages(link: NativeLink):
    if not link.exists or link.path is None:
        return []
    try:
        from tcer.core import file_cache, user_input
        if link.source == "devin":
            from tcer.core import devin_reader
            return file_cache.get_or_compute(
                link.path,
                ("devin_scan_db", link.ref.native_id,
                 file_cache.sqlite_wal_signature(link.path)),
                lambda: devin_reader.scan_db_session(link.path, link.ref.native_id),
            )[2]
        if link.source == "antigravity":
            from tcer.core import antigravity_reader
            parts = []
            for sub in antigravity_reader.subagent_dbs(link.path):
                try:
                    st = sub.stat()
                    parts.append((sub.name, int(st.st_mtime_ns), int(st.st_size)))
                except OSError:
                    parts.append((sub.name, 0, 0))
            return file_cache.get_or_compute(
                link.path, ("antigravity_scan", tuple(parts)),
                lambda: antigravity_reader.scan_usage_loc(link.path),
            )[2]
        sig = file_cache.sqlite_wal_signature(link.path) if link.path.suffix == ".db" else None
        return file_cache.get_or_compute(
            link.path,
            ("native_user_msgs", link.source, link.ref.native_id, sig),
            lambda: user_input.read_user_messages_timed(
                link.source, link.path, link.ref.native_id),
        )
    except Exception:
        return []


def load_native_usage_and_loc(link: NativeLink):
    """Load native usage and LOC for a resolved link, when supported.

    These are the same immutable scans already used by per-source project analysis.
    Reusing ``file_cache`` keys is essential: otherwise project aggregation scans
    every linked Devin/Antigravity execution once for the native card and then
    repeatedly scans it again for T3 reconciliation.
    """
    if not link.exists or link.path is None:
        return None, None
    try:
        from tcer.core import file_cache
        if link.source == "devin":
            from tcer.core import devin_reader
            h = devin_reader.DevinSession("db", link.path, link.ref.native_id)
            scan = file_cache.get_or_compute(
                h.db_path, ("devin_scan_db", h.key,
                            file_cache.sqlite_wal_signature(h.db_path)),
                lambda: devin_reader.scan_db_session(h.db_path, h.key))
            return scan[0], scan[1][0]
        if link.source == "claude":
            from tcer.core import reader
            u, sl = reader.scan_session(
                link.path, with_loc=True, include_user_texts=False)
            return u, sl
        if link.source == "antigravity":
            from tcer.core import antigravity_reader
            parts = []
            for sub in antigravity_reader.subagent_dbs(link.path):
                try:
                    st = sub.stat()
                    parts.append((sub.name, int(st.st_mtime_ns), int(st.st_size)))
                except OSError:
                    parts.append((sub.name, 0, 0))
            sub_sig = tuple(parts)
            scan = file_cache.get_or_compute(
                link.path, ("antigravity_scan", sub_sig),
                lambda: antigravity_reader.scan_usage_loc(link.path))
            return scan[0], scan[1][0]
    except Exception:
        return None, None
    return None, None


def load_native_usage(link: NativeLink):
    """Load authoritative native usage for a resolved link, when local support exists."""
    return load_native_usage_and_loc(link)[0]


def _same_metered_usage(a, b) -> bool:
    if a is None or b is None:
        return False
    keys = ("input_tokens", "cache_creation_input_tokens",
            "cache_read_input_tokens", "output_tokens")
    return all(int(getattr(a, k, 0) or 0) == int(getattr(b, k, 0) or 0) for k in keys)


def _native_covers_t3(t3, native) -> bool:
    """Native usage is a fieldwise strict superset of the T3 metered segment.

    This occurs when a native conversation continued outside the T3-driven segment.
    The strong nativeThreadRef proves the T3 segment belongs to that conversation;
    fieldwise domination is therefore sufficient to treat the T3 metered portion as
    duplicated while leaving the native-only remainder untouched.  If any billing
    field decreases, the measurement surfaces conflict and we must not deduct.
    """
    if t3 is None or native is None:
        return False
    keys = ("input_tokens", "cache_creation_input_tokens",
            "cache_read_input_tokens", "output_tokens")
    vals = [(int(getattr(t3, k, 0) or 0), int(getattr(native, k, 0) or 0)) for k in keys]
    return all(n >= t for t, n in vals) and any(n > t for t, n in vals)


def reconcile_execution(key: str, native_id: str, source: str,
                        t3_usage, native_usage, t3_loc=None, native_loc=None,
                        t3_msgs=None, native_msgs=None) -> ExecutionReconciliation:
    """Classify token and LOC overlap without silently dropping either side."""
    ta, td = _loc_pair(t3_loc)
    na, nd = _loc_pair(native_loc)
    if t3_loc is None or native_loc is None:
        loc_status = "unknown"
    elif (ta, td) == (na, nd):
        loc_status = "consistent"
    else:
        loc_status = "divergent"

    def _row(status: str, note: str) -> ExecutionReconciliation:
        exact_loc = loc_status == "consistent"
        return ExecutionReconciliation(
            key, native_id, source, status, t3_usage, native_usage, note,
            t3_loc_added=ta, t3_loc_deleted=td,
            native_loc_added=na, native_loc_deleted=nd,
            loc_status=loc_status,
            loc_overlap_added=ta if exact_loc else 0,
            loc_overlap_deleted=td if exact_loc else 0,
            t3_user_msgs=len(t3_msgs or ()), native_user_msgs=len(native_msgs or ()),
            user_msg_overlap=_user_msg_overlap(t3_msgs or (), native_msgs or ()))

    if native_usage is None:
        return _row("native_missing", "T3 有 strong 引用，但本地原生计量不可用")
    t3_metered = bool(t3_usage is not None and getattr(t3_usage, "assistant_msgs", 0))
    if not t3_metered:
        return _row("native_authoritative", "T3 该执行段未计量；原生源是唯一精确计量")
    if _same_metered_usage(t3_usage, native_usage):
        return _row("consistent", "两侧计费 Token 完全一致；原生源可作为权威明细")
    # T3 的 Claude/Antigravity 投影有时把 cache-read 并入 inputTokens，而不填
    # cacheReadTokens。若净输入+缓存读合计、缓存写与输出完全一致，则总量一致，
    # 但缓存价格拆分缺失；原生源在成本计价上更精确，T3 直接计价会系统性偏高。
    if (int(getattr(t3_usage, "input_tokens", 0) or 0)
            + int(getattr(t3_usage, "cache_read_input_tokens", 0) or 0)
            == int(getattr(native_usage, "input_tokens", 0) or 0)
            + int(getattr(native_usage, "cache_read_input_tokens", 0) or 0)
            and int(getattr(t3_usage, "cache_creation_input_tokens", 0) or 0)
            == int(getattr(native_usage, "cache_creation_input_tokens", 0) or 0)
            and int(getattr(t3_usage, "output_tokens", 0) or 0)
            == int(getattr(native_usage, "output_tokens", 0) or 0)):
        return _row("native_detailed", "总量一致但 T3 缺缓存读拆分；原生源成本/缓存结构更精确")
    if _native_covers_t3(t3_usage, native_usage):
        return _row("native_covering", "原生用量逐字段覆盖 T3；T3 已计量部分是原生总账子集，原生额外部分保留")
    return _row("divergent", "两侧均有计量但数值不一致；禁止自动扣减")


def reconcile_orchestration(db_path: Path, root_thread_id: str, info) -> list[ExecutionReconciliation]:
    """Reconcile visible root handoff segments against local native usage.

    Root handoff segments use provider_thread_id-scoped aggregation; delegated
    child units use direct per-thread counters.  Nested descendants stay separate
    visible units so their LOC/usage is not subtracted twice.
    """
    out: list[ExecutionReconciliation] = []
    for ref in getattr(info, "native_refs", ()) or ():
        if ref.kind != "thread" or ref.strength.lower() != "strong":
            continue
        link = resolve_native_ref(ref)
        source = provider_key(ref.provider_instance_id or ref.driver)
        _ptid, t3u = _t3_segment_for_native(db_path, root_thread_id, ref.native_id)
        nu, nl = load_native_usage_and_loc(link) if link is not None else (None, None)
        fc_rows = _t3_segment_file_change_rows(db_path, _ptid) if _ptid else None
        t3l = None if fc_rows is None else _scan_t3_diff_rows(fc_rows)
        tm = _t3_segment_user_msgs(db_path, _ptid) if _ptid else []
        nm = load_native_user_messages(link) if link is not None else []
        row = reconcile_execution(f"root:{ref.native_id}", ref.native_id,
                                  source, t3u, nu, t3l, nl, tm, nm)
        out.append(_with_antigravity_loc_event_overlap(row, link, fc_rows))

    # Delegated child units already carry direct T3 usage counters.  Resolve their
    # strong thread refs too; native sources are authoritative whenever the T3
    # projection is unavailable/partial.
    from tcer.core.models import TokenUsage
    for unit in getattr(info, "units", ()) or ():
        ref = getattr(unit, "native_ref", None)
        if ref is None or ref.kind != "thread" or ref.strength.lower() != "strong":
            continue
        link = resolve_native_ref(ref)
        source = provider_key(ref.provider_instance_id or ref.driver)
        # Cost deduction must use the same per-turn model attribution as the T3
        # aggregate.  ``unit.model`` is only the thread/default model and can be
        # wrong for mixed-model handoffs; rebuilding direct usage avoids silently
        # pricing the whole child execution at one model.
        from tcer.core import t3_reader
        try:
            from tcer.core import file_cache
            t3u = file_cache.get_or_compute(
                db_path,
                ("t3_direct_usage", unit.unit_id, False,
                 file_cache.sqlite_wal_signature(db_path)),
                lambda: t3_reader._aggregate_single(
                    db_path, unit.unit_id, legacy_user_messages=False))
        except Exception:
            t3u = TokenUsage(
                input_tokens=unit.input_tokens,
                cache_creation_input_tokens=unit.cache_creation_input_tokens,
                cache_read_input_tokens=unit.cache_read_input_tokens,
                output_tokens=unit.output_tokens,
                assistant_msgs=unit.assistant_turns,
                empty_usage_skipped=unit.empty_usage_skipped,
                partial_usage_turns=unit.partial_usage_turns,
                unattributed_input_tokens=unit.unattributed_input_tokens,
                unattributed_output_tokens=unit.unattributed_output_tokens,
            )
            if unit.model:
                t3u.models.add(unit.model)
                t3u.bucket(unit.model).add(unit.input_tokens, unit.cache_creation_input_tokens,
                                           unit.cache_read_input_tokens, unit.output_tokens)
        nu, nl = load_native_usage_and_loc(link) if link is not None else (None, None)
        fc_rows = _t3_thread_file_change_rows(db_path, unit.unit_id)
        t3l = None if fc_rows is None else _scan_t3_diff_rows(fc_rows)
        tm = t3_reader.read_user_messages_timed(db_path, unit.unit_id)
        nm = load_native_user_messages(link) if link is not None else []
        row = reconcile_execution(f"unit:{unit.unit_id}", ref.native_id,
                                  source, t3u, nu, t3l, nl, tm, nm)
        out.append(_with_antigravity_loc_event_overlap(row, link, fc_rows))
    return out


def reconciliation_ledger(rows) -> dict[str, int]:
    """Token ledger for reconciliation rows.

    ``duplicate_t3`` is the portion already represented by a native authoritative
    session and therefore duplicated if a cross-source view naively sums T3 and
    native sources.  ``native_only`` / ``t3_only`` are non-duplicated portions;
    ``conflict`` must never be auto-deduped.  Unattributed T3 otherUsage is kept
    out of these billable-token buckets.
    """
    def total(u) -> int:
        if u is None:
            return 0
        return int(getattr(u, "input_tokens", 0) or 0) + int(getattr(u, "cache_creation_input_tokens", 0) or 0) + int(getattr(u, "cache_read_input_tokens", 0) or 0) + int(getattr(u, "output_tokens", 0) or 0)

    out = {"duplicate_t3": 0, "native_only": 0, "t3_only": 0, "conflict": 0}
    for r in rows:
        if r.status in ("consistent", "native_detailed"):
            out["duplicate_t3"] += total(r.t3_usage)
        elif r.status == "native_covering":
            out["duplicate_t3"] += total(r.t3_usage)
            out["native_only"] += max(0, total(r.native_usage) - total(r.t3_usage))
        elif r.status == "native_authoritative":
            out["native_only"] += total(r.native_usage)
        elif r.status == "native_missing":
            out["t3_only"] += total(r.t3_usage)
        elif r.status == "divergent":
            out["conflict"] += total(r.t3_usage)
    return out


def dedupe_adjustments(rows, present_native: set[tuple[str, str]]) -> dict:
    """Exact token/cost plus exact-matching LOC adjustment for present native rows.

    Token/cost subtraction is limited to ``consistent``/``native_detailed``/``native_covering`` rows.
    LOC is independent: T3 often has file-change evidence even when token usage is
    unavailable, so any row whose T3/native added+deleted pairs match exactly may
    have its signed net LOC subtracted.  Divergent or unknown LOC is never touched.
    """
    from tcer.core import metrics
    from tcer.core.models import TokenUsage

    dup = TokenUsage()
    cost = 0.0
    keys: list[str] = []
    loc_keys: list[str] = []
    loc_added = 0
    loc_deleted = 0
    skipped: list[str] = []
    loc_skipped: list[str] = []
    user_overlap = 0
    for r in rows:
        present = (r.source, r.native_id) in present_native
        if r.status in ("consistent", "native_detailed", "native_covering"):
            if present:
                dup = dup.merge(r.t3_usage) if r.t3_usage is not None else dup
                cost += metrics.cost_usd(r.t3_usage) if r.t3_usage is not None else 0.0
                keys.append(r.key)
            else:
                skipped.append(r.key)
        if r.loc_overlap_added or r.loc_overlap_deleted:
            if present:
                loc_added += r.loc_overlap_added
                loc_deleted += r.loc_overlap_deleted
                loc_keys.append(r.key)
            else:
                loc_skipped.append(r.key)
        if present:
            user_overlap += r.user_msg_overlap
    return {"usage": dup, "cost_usd": cost, "keys": keys,
            "loc_added": loc_added, "loc_deleted": loc_deleted,
            "loc_net": loc_added - loc_deleted, "loc_keys": loc_keys,
            "user_msg_overlap": user_overlap,
            "skipped_absent_native": skipped,
            "loc_skipped_absent_native": loc_skipped}


def task_execution_counts(t3_task_count: int, visible_native_keys,
                          linked_native_keys) -> tuple[int, int]:
    """Return ``(task_count, execution_count)`` for one real-project group.

    A T3 root is an orchestration task.  A visible native session linked into T3
    is an execution body of that task, not an independent user task.  Execution
    count is the union of visible native sessions and strong-linked native
    execution refs, so T3-only/missing native executions still count exactly once.
    Keys must already be ``(source, native_id)`` tuples; never mix bare ids with
    tuple keys (that type mismatch silently defeats the set subtraction).
    """
    visible = set(visible_native_keys)
    linked = set(linked_native_keys)
    tasks = int(t3_task_count) + len(visible - linked)
    executions = len(visible | linked)
    return tasks, executions


def subtract_usage(base, sub):
    """Return base - sub for token/cost billing fields, clamped at zero.

    Used only after a same-execution proof; not a general arithmetic operation.
    Per-model buckets are subtracted too so cost recomputation remains exact.
    """
    import copy
    out = copy.deepcopy(base)
    for key in ("input_tokens", "cache_creation_input_tokens",
                "cache_read_input_tokens", "output_tokens",
                "cache_write_1h_tokens", "assistant_msgs"):
        setattr(out, key, max(0, int(getattr(out, key, 0) or 0)
                              - int(getattr(sub, key, 0) or 0)))
    for model, mu in getattr(sub, "per_model", {}).items():
        if model not in out.per_model:
            continue
        bm = out.per_model[model]
        for key in ("input_tokens", "cache_creation_input_tokens",
                    "cache_read_input_tokens", "output_tokens",
                    "cache_write_1h_tokens"):
            setattr(bm, key, max(0, int(getattr(bm, key, 0) or 0)
                                 - int(getattr(mu, key, 0) or 0)))
    return out
