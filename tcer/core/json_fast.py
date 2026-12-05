"""Optional msgspec acceleration for JSON decoding.

bytes 输入走 msgspec（C 实现直读 UTF-8 bytes，免去 str 物化），str 输入走
stdlib（msgspec 对 str 会先重编码无收益）。msgspec 未安装时整体回退 stdlib —
纯加速层，缺失不影响正确性。任何 msgspec 解码失败回退 stdlib 再试一次
（stdlib 是接受度权威），仍失败由调用方按原语义处理。

实测（devin 88MB 真实负载，2026-12）：stdlib str 路径 240ms → blob+msgspec
162ms（1.5×），其中省 str 物化 40ms、解析提速 38ms。
"""
from __future__ import annotations

import json

try:
    from msgspec.json import decode as _ms_decode
except ImportError:  # pragma: no cover - 取决于环境
    _ms_decode = None


def loads_bytes(data: bytes):
    """Decode JSON bytes. Raises if invalid (caller handles fallback)."""
    if _ms_decode is not None:
        try:
            return _ms_decode(data)
        except Exception:
            pass
    return json.loads(data)


def loads(value):
    """json.loads drop-in: accepts str/bytes/dict/list passthrough semantics
    are NOT provided here — callers keep their own guards."""
    if isinstance(value, bytes):
        return loads_bytes(value)
    return json.loads(value)
