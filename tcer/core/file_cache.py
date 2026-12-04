"""Process-level + disk mtime/size keyed cache for expensive per-file session scans.

Used by Claude ``scan_session`` (and optionally other readers) so reanalyze /
date-filter changes do not re-walk unchanged JSONL files. Entries invalidate
when the file's ``(mtime_ns, size)`` changes.

Not thread-safe for concurrent writers of the same key; analysis workers are
cooperative (one logical analysis at a time with cancel). Cache hits return the
**same** object reference — callers must not mutate cached payloads in place
(``TokenUsage.merge`` already returns a new instance).

Cancellation-safe by construction: cooperative cancel raises inside the
factory, so a partial scan never reaches ``_CACHE`` — callers may pass
cancellable factories and still get caching for completed scans.

Disk tier (2026-12): memory tier is process-lifetime, so every GUI restart used
to re-scan every session file cold (multi-GB SQLite / large JSONL). The disk
tier persists the same ``(path sig, extra)`` → value mapping across restarts.
Correctness guards, in order of importance:

1. Keys embed the exact same invalidation inputs as the memory tier, plus a
   **code fingerprint** (sha256 of all ``tcer/core/*.py`` + ``tcer/config/*.json``)
   — scan results are a function of file content *and reader code*; any core
   edit cold-invalidates the whole disk cache rather than serving stale values.
2. Writes are atomic (temp + os.replace); reads validate the embedded version
   and tolerate any corruption as a plain miss (entry best-effort deleted).
3. ``set_disk_enabled(False)`` bypasses the tier without destroying it —
   ``tcer.audit`` uses this so verification never reads cached values.
"""
from __future__ import annotations

import hashlib
import os
import pickle
import tempfile
from pathlib import Path
from typing import Any, Callable, Hashable, TypeVar

T = TypeVar("T")

_DISK_FORMAT_VERSION = 1
_DISK_MAX_BYTES = 1_500_000_000  # ~1.5GB cap; LRU-by-mtime eviction
_DISK_ENABLED = [True]
_CODE_FPRINT: list[str | None] = [None]
_DISK_DIR: list[Path | None] = [None]
_WRITES_SINCE_PRUNE = [0]


def set_disk_enabled(enabled: bool) -> None:
    """Bypass the disk tier (audit / tests) without deleting the user's cache."""
    _DISK_ENABLED[0] = enabled


def _disk_dir() -> Path | None:
    if _DISK_DIR[0] is not None:
        return _DISK_DIR[0]
    env = os.environ.get("TCER_CACHE_DIR")
    if env:
        d = Path(env)
    elif os.environ.get("APPDATA"):
        d = Path(os.environ["APPDATA"]) / "tcer" / "scan-cache"
    else:
        d = Path.home() / ".cache" / "tcer" / "scan-cache"
    try:
        d.mkdir(parents=True, exist_ok=True)
    except OSError:
        return None
    _DISK_DIR[0] = d
    return d


def _code_fingerprint() -> str:
    """sha256 over scanner-relevant source/config content (once per process)."""
    if _CODE_FPRINT[0] is not None:
        return _CODE_FPRINT[0]
    h = hashlib.sha256()
    try:
        core = Path(__file__).parent
        for f in sorted(core.glob("*.py")):
            h.update(f.name.encode())
            h.update(f.read_bytes())
        cfg = core.parent / "config"
        if cfg.is_dir():
            for f in sorted(cfg.glob("*.json")):
                h.update(f.name.encode())
                h.update(f.read_bytes())
    except OSError:
        pass
    _CODE_FPRINT[0] = h.hexdigest()
    return _CODE_FPRINT[0]


def _disk_key(sig: tuple, extra: Hashable) -> str:
    raw = repr((_DISK_FORMAT_VERSION, _code_fingerprint(), sig, extra)).encode()
    return hashlib.sha256(raw).hexdigest()


def _disk_read(d: Path, key: str):
    f = d / (key + ".pkl")
    try:
        with f.open("rb") as fh:
            version, value = pickle.load(fh)
    except Exception:  # noqa: BLE001 — corrupt/missing/incompatible → plain miss
        try:
            f.unlink(missing_ok=True)
        except OSError:
            pass
        return None, False
    if version != _DISK_FORMAT_VERSION:
        return None, False
    return value, True


def _disk_write(d: Path, key: str, value) -> None:
    f = d / (key + ".pkl")
    try:
        data = pickle.dumps((_DISK_FORMAT_VERSION, value), protocol=pickle.HIGHEST_PROTOCOL)
    except Exception:  # noqa: BLE001 — unpicklable payload: memory tier still serves it
        return
    try:
        fd, tmp = tempfile.mkstemp(dir=d, suffix=".tmp")
        try:
            with os.fdopen(fd, "wb") as fh:
                fh.write(data)
            os.replace(tmp, f)
        finally:
            try:
                os.unlink(tmp)
            except OSError:
                pass
    except OSError:
        return
    _WRITES_SINCE_PRUNE[0] += 1
    if _WRITES_SINCE_PRUNE[0] >= 256:
        _WRITES_SINCE_PRUNE[0] = 0
        _prune_disk(d)


def _prune_disk(d: Path) -> None:
    """Evict oldest entries when the cache dir exceeds the size cap."""
    try:
        entries = []
        total = 0
        with os.scandir(d) as it:
            for e in it:
                if not e.name.endswith(".pkl"):
                    continue
                try:
                    st = e.stat()
                except OSError:
                    continue
                entries.append((st.st_mtime_ns, st.st_size, e.path))
                total += st.st_size
        if total <= _DISK_MAX_BYTES:
            return
        entries.sort()
        for _mt, size, path in entries:
            if total <= _DISK_MAX_BYTES * 0.8:
                break
            try:
                os.unlink(path)
                total -= size
            except OSError:
                pass
    except OSError:
        pass

# (resolved_path, mtime_ns, size, *extra_key) → value
_CACHE: dict[tuple, Any] = {}
# 上限须容下「全部项目总览」的工作集：44 项目 × 数百会话文件 × 每文件
# usage/loc/meta 多变体 ≈ 2000 条。512 时全项目热态总览发生 LRU 轮换
# （实测 4.3s ≈ 冷态，单项目热态被挤回 464ms），2048 覆盖后回到毫秒级。
# 2026-10 体检：53 项目 / 934 会话文件工作集已达 1779 条（87%），平均 ≈27KB/条；
# 顺序全扫是 LRU 最坏情形，一旦超限几乎全 miss（总览退回冷态 10s+）。升到 4096
#（最坏 ≈110MB）给重度用户留出余量。
_MAX_ENTRIES = 4096


def clear() -> None:
    """Drop all cached scan results (tests / forced refresh)."""
    _CACHE.clear()


def stats() -> dict[str, int]:
    return {"entries": len(_CACHE), "max_entries": _MAX_ENTRIES}


def stat_signature(path: Path) -> tuple[int, int] | None:
    try:
        st = path.stat()
    except OSError:
        return None
    return int(st.st_mtime_ns), int(st.st_size)


def sqlite_wal_signature(path: Path) -> tuple[int, int] | None:
    """Track writes SQLite has committed but not yet checkpointed."""
    return stat_signature(path.with_name(path.name + "-wal"))


def _sig(path: Path) -> tuple[str, int, int] | None:
    sig = stat_signature(path)
    if sig is None:
        return None
    # 键只需「同一文件 → 同一字符串」：abspath+normcase（纯字符串运算，Windows 下
    # 折叠盘符/大小写与斜杠）。原先的 Path.resolve() 在 Windows 上每次要开句柄
    # （nt._getfinalpathname，5000 次 ≈ 0.14s/轮）；符号链接别名最多多缓存一份，
    # 不影响正确性（mtime/size 仍在键内）。
    resolved = os.path.normcase(os.path.abspath(path))
    return resolved, *sig


def get_or_compute(
    path: Path,
    extra: Hashable,
    factory: Callable[[], T],
) -> T:
    """Return cached value for ``(path signature, extra)`` or compute and store.

    ``extra`` distinguishes variants of the same file (e.g. with_loc flag).
    If the file is unreadable, ``factory`` is called without caching.
    """
    sig = _sig(path)
    if sig is None:
        return factory()
    key = (*sig, extra)
    hit = _CACHE.get(key)
    if hit is not None:
        # LRU: refresh insertion order so hot entries survive eviction.
        _CACHE[key] = _CACHE.pop(key)
        return hit  # type: ignore[return-value]
    dkey = None
    d = None
    if _DISK_ENABLED[0]:
        d = _disk_dir()
        if d is not None:
            try:
                dkey = _disk_key(key, extra=None)  # sig already inside key
                value, ok = _disk_read(d, dkey)
            except Exception:  # noqa: BLE001 — disk tier must never break scans
                dkey = None
            else:
                if ok:
                    _CACHE[key] = value
                    return value
    value = factory()
    if len(_CACHE) >= _MAX_ENTRIES:
        # Drop the least-recently-used entry (CPython 3.7+ dict order).
        try:
            del _CACHE[next(iter(_CACHE))]
        except (StopIteration, KeyError):
            pass
    _CACHE[key] = value
    if d is not None and dkey is not None:
        try:
            _disk_write(d, dkey, value)
        except Exception:  # noqa: BLE001 — persistence is best-effort
            pass
    return value
