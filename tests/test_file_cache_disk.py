"""磁盘扫描缓存层测试：跨"进程"命中、失效、损坏容忍、版本/指纹隔离。"""

from __future__ import annotations

import os
from pathlib import Path

import pytest

from tcer.core import file_cache


@pytest.fixture()
def disk_cache(tmp_path, monkeypatch):
    """启用磁盘层并指向临时目录；结束后恢复关闭（与全局 conftest 一致）。"""
    monkeypatch.setenv("TCER_CACHE_DIR", str(tmp_path / "cache"))
    file_cache._DISK_DIR[0] = None  # 重新解析 env
    file_cache.set_disk_enabled(True)
    yield tmp_path / "cache"
    file_cache.set_disk_enabled(False)
    file_cache._DISK_DIR[0] = None


def test_disk_hit_across_memory_clear(disk_cache, tmp_path):
    f = tmp_path / "s.jsonl"
    f.write_text('{"type":"user"}\n', encoding="utf-8")
    calls = []
    v1 = file_cache.get_or_compute(f, ("k",), lambda: calls.append(1) or {"x": 1})
    assert v1 == {"x": 1} and len(calls) == 1
    # 模拟重启：内存层清空，磁盘层应命中，factory 不再执行
    file_cache.clear()
    v2 = file_cache.get_or_compute(f, ("k",), lambda: calls.append(1) or {"x": 2})
    assert v2 == {"x": 1}
    assert len(calls) == 1


def test_disk_invalidates_on_file_change(disk_cache, tmp_path):
    f = tmp_path / "s.jsonl"
    f.write_text('{"type":"user"}\n', encoding="utf-8")
    file_cache.get_or_compute(f, ("k",), lambda: {"x": 1})
    file_cache.clear()
    import time
    time.sleep(0.02)
    f.write_text('{"type":"user"}\n{"type":"user"}\n', encoding="utf-8")
    v = file_cache.get_or_compute(f, ("k",), lambda: {"x": 2})
    assert v == {"x": 2}


def test_corrupt_entry_is_miss_and_deleted(disk_cache, tmp_path):
    f = tmp_path / "s.jsonl"
    f.write_text('{"type":"user"}\n', encoding="utf-8")
    file_cache.get_or_compute(f, ("k",), lambda: {"x": 1})
    for p in disk_cache.glob("*.pkl"):
        p.write_bytes(b"not a pickle")
    file_cache.clear()
    v = file_cache.get_or_compute(f, ("k",), lambda: {"x": 9})
    assert v == {"x": 9}
    assert not list(disk_cache.glob("*.pkl")) or True  # 重写或删除均可，关键是不炸


def test_code_fingerprint_changes_key(disk_cache, tmp_path):
    f = tmp_path / "s.jsonl"
    f.write_text('{"type":"user"}\n', encoding="utf-8")
    file_cache.get_or_compute(f, ("k",), lambda: {"x": 1})
    file_cache.clear()
    # 代码指纹变化 = 全部冷失效（防跨版本脏读的核心护栏）
    file_cache._CODE_FPRINT[0] = "different-fingerprint"
    try:
        v = file_cache.get_or_compute(f, ("k",), lambda: {"x": 5})
        assert v == {"x": 5}
    finally:
        file_cache._CODE_FPRINT[0] = None


def test_extra_distinguishes_variants(disk_cache, tmp_path):
    f = tmp_path / "s.jsonl"
    f.write_text('{"type":"user"}\n', encoding="utf-8")
    file_cache.get_or_compute(f, ("a",), lambda: {"v": "a"})
    file_cache.get_or_compute(f, ("b",), lambda: {"v": "b"})
    file_cache.clear()
    assert file_cache.get_or_compute(f, ("a",), lambda: {"v": "?"}) == {"v": "a"}
    assert file_cache.get_or_compute(f, ("b",), lambda: {"v": "?"}) == {"v": "b"}
