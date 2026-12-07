"""S3 信号层：零模型的人↔AI / AI↔AI 沟通损耗与治理前后对照信号（文档 §5.4 / §5.7）。

全部是纯函数，输入一个会话的 ``ingest.Item`` 序列 + 每条的术语命中 slug 集合，
输出事件字典；落库在 ``pipeline``。

判定口径（精确率优先，宁缺毋滥）：

- **误解事件**：用户在第 t 轮用了术语 X，之后 1–3 个用户轮次内出现纠正消息 v
  （``parse_util.is_correction``，与客户端 SSOT 同一张正则），且满足其一：
  ① v 里再次提到 X（rementioned，强证据）；
  ② v 紧接下一轮（t+1）且中间 AI 改过文件（edited，弱证据，单独标注）。
  一条纠正只归因到它之前最近一次提到该术语的用法，不重复计。
  代价优先按逐回合 ``turn_stats`` 精算并与会话总成本做守恒校准（``exact_turn`` /
  ``exact_ts``），缺失时回退按 AI 块分摊（``block_share_est``），无计量源置
  ``unavailable`` 绝不填 0。
- **AI 换词**：用户在第 t 轮用 X，本轮 AI 回复全文**一次也没沿用** X 的任何叫法，
  却提到了本轮用户没说过的另一术语 Y。
- **AI↔AI 保真**：子代理派发 prompt 与前两轮用户消息的术语交集。
"""
from __future__ import annotations

import random

from tcer.core import pricing
from tcer.core.parse_util import is_correction

MISREAD_WINDOW = 3
BOOTSTRAP_SEED = 20260729
BOOTSTRAP_ITERS = 1000
MIN_PRE_POST_USAGES = 8


def _first_user_items(items: list, hits: dict[int, set[str]]) -> dict[int, list[int]]:
    """user_turn → 该轮 user item 下标列表。"""
    out: dict[int, list[int]] = {}
    for i, it in enumerate(items):
        if it.kind == "user":
            out.setdefault(it.user_turn, []).append(i)
    return out


def _norm_ts_ms(v) -> int | None:
    try:
        x = int(v)
    except (TypeError, ValueError):
        return None
    return x if x > 10_000_000_000 else x * 1000


def _price_turn_stats(turn_stats: list | None, session_cost: float | None) -> list[dict]:
    """计算逐回合成本，并在 ``session_cost`` 已知时乘守恒因子消除 1h 缓存写分档残差。"""
    if not isinstance(turn_stats, list) or not turn_stats:
        return []
    rate_cache: dict[str, dict[str, float]] = {}
    priced: list[dict] = []
    for raw in turn_stats:
        if not isinstance(raw, dict):
            continue
        inp = int(raw.get("in") if "in" in raw else (raw.get("input_tokens") or 0))
        cw = int(raw.get("cw") if "cw" in raw else (raw.get("cache_write") or 0))
        cr = int(raw.get("cr") if "cr" in raw else (raw.get("cache_read") or 0))
        out = int(raw.get("out") if "out" in raw else (raw.get("output_tokens") or 0))
        tok = inp + cw + cr + out
        model = str(raw.get("m") if "m" in raw else (raw.get("model") or ""))
        r = rate_cache.get(model)
        if r is None:
            r = pricing.resolve(model) if model else pricing.default_pricing()
            rate_cache[model] = r
        cost = (
            inp * r["input"]
            + cw * r["cache_write"]
            + cr * r["cache_read"]
            + out * r["output"]
        ) / 1_000_000.0
        ut_raw = raw.get("ut") if "ut" in raw else raw.get("user_turn")
        ut = int(ut_raw) if isinstance(ut_raw, int) and not isinstance(ut_raw, bool) else None
        priced.append({
            "ut": ut,
            "ts_ms": _norm_ts_ms(raw.get("ts")),
            "cost": cost,
            "tokens": tok,
        })
    total_raw = sum(p["cost"] for p in priced)
    if session_cost is not None and session_cost > 0 and total_raw > 0:
        alpha = session_cost / total_raw
        for p in priced:
            p["cost"] *= alpha
    return priced


def _interval_cost(
    u,
    v,
    ai_between: int,
    ai_total: int,
    priced_turns: list[dict],
    session_cost: float | None,
    session_tokens: int | None,
) -> tuple[float | None, int | None, str]:
    """按文档 §5.7.2 四级精度规则计算 ``(cost_usd, tokens, cost_precision)``。"""
    if priced_turns:
        if any(p["ut"] is not None for p in priced_turns):
            # Item.user_turn 为 0-based，TurnStat.user_turn 为 1-based。
            lo, hi = u.user_turn + 1, v.user_turn
            matched = [p for p in priced_turns if p["ut"] is not None and lo <= p["ut"] <= hi]
            if matched:
                return (
                    round(sum(p["cost"] for p in matched), 6),
                    int(sum(p["tokens"] for p in matched)),
                    "exact_turn",
                )
        if u.ts is not None and v.ts is not None and u.ts <= v.ts:
            lo_ms, hi_ms = u.ts * 1000, v.ts * 1000 + 999
            matched = [p for p in priced_turns if p["ts_ms"] is not None and lo_ms <= p["ts_ms"] <= hi_ms]
            if matched:
                return (
                    round(sum(p["cost"] for p in matched), 6),
                    int(sum(p["tokens"] for p in matched)),
                    "exact_ts",
                )
    if session_cost is not None:
        share = (ai_between / ai_total) if ai_total else 0.0
        return (
            round(session_cost * share, 6),
            int(session_tokens * share) if session_tokens is not None else None,
            "block_share_est",
        )
    return (None, None, "unavailable")


def misread_events(items: list, hits: dict[int, set[str]], *,
                   session_cost: float | None = None,
                   session_tokens: int | None = None,
                   turn_stats: list | None = None) -> list[dict]:
    """返回 ``[{slug, usage_idx, correction_idx, user_turns_between, ai_blocks_between,
    cost_usd_est, tokens_est, cost_precision, evidence}]``（idx 为 items 下标）。"""
    user_by_turn = _first_user_items(items, hits)
    ai_total = sum(1 for it in items if it.kind in ("assistant", "edit", "subagent_prompt"))
    priced_turns = _price_turn_stats(turn_stats, session_cost)
    events: list[dict] = []
    for vi, v in enumerate(items):
        if v.kind != "user" or not is_correction(v.text):
            continue
        # 每轮只看首条用户消息作为纠正（同轮后续是补充说明）。
        if user_by_turn.get(v.user_turn, [None])[0] != vi:
            continue
        v_slugs = hits.get(vi, set())
        claimed: set[str] = set()
        for back in range(1, MISREAD_WINDOW + 1):
            t = v.user_turn - back
            if t < 0:
                break
            for ui in reversed(user_by_turn.get(t, [])):
                for slug in sorted(hits.get(ui, set())):
                    if slug in claimed:
                        continue
                    between = items[ui + 1:vi]
                    edited = any(it.kind == "edit" for it in between)
                    if slug in v_slugs:
                        evidence = "rementioned"
                    elif back == 1 and edited:
                        evidence = "edited"
                    else:
                        continue
                    claimed.add(slug)
                    ai_between = sum(1 for it in between
                                     if it.kind in ("assistant", "edit", "subagent_prompt"))
                    c_est, t_est, prec = _interval_cost(
                        items[ui], v, ai_between, ai_total,
                        priced_turns, session_cost, session_tokens,
                    )
                    events.append({
                        "slug": slug, "usage_idx": ui, "correction_idx": vi,
                        "user_turns_between": back, "ai_blocks_between": ai_between,
                        "cost_usd_est": c_est,
                        "tokens_est": t_est,
                        "cost_precision": prec,
                        "evidence": evidence,
                    })
    return events


def compare_before_after(
    pre_sessions: list[tuple[int, int]],
    post_sessions: list[tuple[int, int]],
    *,
    n_persons: int,
    min_usages: int = MIN_PRE_POST_USAGES,
    min_persons: int = 5,
    iters: int = BOOTSTRAP_ITERS,
    seed: int = BOOTSTRAP_SEED,
) -> dict:
    """以 ``session_key`` 为聚类重采样单元的干预前后误解率对照（文档 §5.7.3）。

    ``pre_sessions`` / ``post_sessions``：每个会话的 ``(用法数, 误解事件数)`` 列表。
    """
    u_pre = sum(u for u, _ in pre_sessions)
    m_pre = sum(m for _, m in pre_sessions)
    u_post = sum(u for u, _ in post_sessions)
    m_post = sum(m for _, m in post_sessions)
    r_pre = round(m_pre / u_pre, 4) if u_pre > 0 else None
    r_post = round(m_post / u_post, 4) if u_post > 0 else None
    delta = round(r_post - r_pre, 4) if (r_pre is not None and r_post is not None) else None

    base = {
        "n_persons": n_persons,
        "pre_sessions": len(pre_sessions),
        "post_sessions": len(post_sessions),
        "pre_uses": u_pre,
        "pre_misreads": m_pre,
        "pre_rate": r_pre,
        "post_uses": u_post,
        "post_misreads": m_post,
        "post_rate": r_post,
        "delta": delta,
        "ci_low": None,
        "ci_high": None,
    }
    if (
        n_persons < min_persons
        or u_pre < min_usages
        or u_post < min_usages
        or len(pre_sessions) < 2
        or len(post_sessions) < 2
    ):
        return base | {"verdict": "insufficient"}

    rng = random.Random(seed)
    n1, n2 = len(pre_sessions), len(post_sessions)
    diffs: list[float] = []
    for _ in range(iters):
        s1 = [pre_sessions[rng.randrange(n1)] for _ in range(n1)]
        s2 = [post_sessions[rng.randrange(n2)] for _ in range(n2)]
        u1 = sum(x[0] for x in s1)
        u2 = sum(x[0] for x in s2)
        if u1 > 0 and u2 > 0:
            diffs.append(sum(x[1] for x in s2) / u2 - sum(x[1] for x in s1) / u1)
    if not diffs:
        return base | {"verdict": "insufficient"}
    diffs.sort()
    lo_idx = max(0, int(0.025 * len(diffs)))
    hi_idx = min(len(diffs) - 1, int(0.975 * len(diffs)))
    ci_lo = round(diffs[lo_idx], 4)
    ci_hi = round(diffs[hi_idx], 4)
    if ci_hi < 0:
        verdict = "improved"
    elif ci_lo > 0:
        verdict = "regressed"
    else:
        verdict = "inconclusive"
    return base | {"verdict": verdict, "ci_low": ci_lo, "ci_high": ci_hi}


def substitution_events(items: list, hits: dict[int, set[str]]) -> list[dict]:
    """``[{from_slug, to_slug, user_idx, ai_idx}]``。"""
    turns: dict[int, dict] = {}
    for i, it in enumerate(items):
        if it.user_turn < 0:
            continue
        d = turns.setdefault(it.user_turn, {"user": [], "ai": []})
        if it.kind == "user":
            d["user"].append(i)
        elif it.kind == "assistant":
            d["ai"].append(i)
    out = []
    for t, d in turns.items():
        if not d["user"] or not d["ai"]:
            continue
        user_slugs: set[str] = set()
        for ui in d["user"]:
            user_slugs |= hits.get(ui, set())
        if not user_slugs:
            continue
        ai_slugs: set[str] = set()
        for ai in d["ai"]:
            ai_slugs |= hits.get(ai, set())
        dropped = user_slugs - ai_slugs
        introduced = ai_slugs - user_slugs
        if not dropped or not introduced:
            continue
        # 只在「用户只提了一个术语」时才成对（多对多时无法判断谁替换了谁）。
        if len(dropped) != 1 or len(introduced) != 1:
            continue
        frm, to = next(iter(dropped)), next(iter(introduced))
        ai_idx = next(ai for ai in d["ai"] if to in hits.get(ai, set()))
        out.append({"from_slug": frm, "to_slug": to, "user_idx": d["user"][0], "ai_idx": ai_idx})
    return out


def fidelity_events(items: list, hits: dict[int, set[str]]) -> list[dict]:
    """``[{idx, expected:[slug], kept:[slug]}]``；只记录有期望术语的派发。"""
    out = []
    for i, it in enumerate(items):
        if it.kind != "subagent_prompt":
            continue
        expected: set[str] = set()
        for j in range(0, i):
            u = items[j]
            if u.kind == "user" and it.user_turn - 1 <= u.user_turn <= it.user_turn:
                expected |= hits.get(j, set())
        if not expected:
            continue
        kept = expected & hits.get(i, set())
        out.append({"idx": i, "expected": sorted(expected), "kept": sorted(kept)})
    return out
