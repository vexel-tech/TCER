"""TCER 级会话隐藏存储：实在无法物理删除的会话（Devin 云端 / T3 事件溯源投影），
用户点了「删除」后退而求其次——本地数据不动，但 TCER 全部视图/统计不再出现。

落盘到 ``app_dirs.prefs_dir() / tcer_hidden.json``。读写全程容错（同 ui_prefs
口径）：文件缺失/损坏视为空表，写失败静默——隐藏状态丢了顶多垃圾会话重新
出现，不值得报错打断。

只存「隐藏」这一种状态；物理删除成功的会话不落这里（数据已消失，无需记录）。
"""
from __future__ import annotations

import json
import time

from tcer.core.app_dirs import prefs_dir

_VERSION = 1


def _store_path():
    return prefs_dir() / "tcer_hidden.json"


def _load() -> dict:
    try:
        data = json.loads(_store_path().read_text(encoding="utf-8"))
        return data if isinstance(data, dict) else {}
    except (OSError, json.JSONDecodeError):
        return {}


def _save(data: dict) -> None:
    try:
        p = _store_path()
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(json.dumps(data, ensure_ascii=False, indent=2),
                     encoding="utf-8")
    except OSError:
        pass


def _entries(data: dict) -> list:
    entries = data.get("sessions")
    return entries if isinstance(entries, list) else []


def hide_session(source: str, key: str, *, project: str = "", title: str = "") -> None:
    """记录一条隐藏会话。重复隐藏同一会话是幂等的（更新时间戳）。"""
    if not source or not key:
        return
    data = _load()
    entries = [e for e in _entries(data)
               if not (isinstance(e, dict) and e.get("source") == source and e.get("key") == key)]
    entries.append({
        "source": source,
        "key": key,
        "project": project,
        "title": title,
        "hidden_at": int(time.time() * 1000),
    })
    _save({"version": _VERSION, "sessions": entries})


def unhide_session(source: str, key: str) -> bool:
    """撤销隐藏；返回是否确有该条。"""
    data = _load()
    entries = _entries(data)
    kept = [e for e in entries
            if not (isinstance(e, dict) and e.get("source") == source and e.get("key") == key)]
    if len(kept) == len(entries):
        return False
    _save({"version": _VERSION, "sessions": kept})
    return True


def is_hidden(source: str, key: str) -> bool:
    return key in hidden_keys(source)


def hidden_keys(source: str) -> frozenset[str]:
    """某数据源当前全部隐藏会话 key（供 analyze 排除 / GUI 过滤）。"""
    return frozenset(
        str(e["key"]) for e in _entries(_load())
        if isinstance(e, dict) and e.get("source") == source and isinstance(e.get("key"), str)
    )


def all_entries() -> list[dict]:
    """全部隐藏条目（管理弹窗用），按隐藏时间倒序。"""
    out = [e for e in _entries(_load()) if isinstance(e, dict) and e.get("key")]
    out.sort(key=lambda e: e.get("hidden_at") or 0, reverse=True)
    return out


def sources_with_hidden() -> set[str]:
    return {str(e["source"]) for e in _entries(_load())
            if isinstance(e, dict) and e.get("source")}
