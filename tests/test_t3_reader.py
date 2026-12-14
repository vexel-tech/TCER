from __future__ import annotations

import json
import sqlite3
from pathlib import Path

import pytest

from tcer.core import t3_reader as t3r

T = t3r._T3_THREADS
P = t3r._T3_PTURNS
I = t3r._T3_ITEMS
S = t3r._T3_PSESSIONS
A = t3r._T3_SUBAGENTS
J = t3r._T3_PROJECTS


def _j(obj) -> str:
    return json.dumps(obj, ensure_ascii=False)


@pytest.fixture()
def db(tmp_path, monkeypatch):
    p = tmp_path / "statev2.sqlite"
    con = sqlite3.connect(p)
    con.executescript(f"""
        create table {J}(project_id text primary key, workspace_root text,
                         title text, deleted_at text, archived_at text);
        create table {T}(thread_id text primary key, project_id text,
                         title text, created_at text, updated_at text,
                         deleted_at text, default_provider text,
                         provider_instance_id text, payload_json text);
        create table {P}(provider_turn_id text primary key, thread_id text,
                         ordinal integer, status text, started_at text,
                         completed_at text, payload_json text);
        create table {I}(item_id text primary key, thread_id text,
                         provider_turn_id text, ordinal integer, type text,
                         status text, payload_json text);
        create table {S}(provider_session_id text, thread_id text,
                         model text, updated_at text, payload_json text);
        create table {A}(subagent_id text, thread_id text, run_id text,
                         parent_node_id text, provider text, provider_thread_id text,
                         child_thread_id text, origin text, status text,
                         started_at text, completed_at text, updated_at text,
                         payload_json text, driver text, provider_instance_id text,
                         completion_delivery_state text);
        create table orchestration_v2_projection_provider_threads(
            provider_thread_id text, thread_id text, provider text,
            provider_instance_id text, first_run_ordinal integer,
            last_run_ordinal integer, payload_json text);
    """)
    con.close()
    monkeypatch.setattr(t3r, "t3_state_db", lambda: p)
    return p


def _thread(db: Path, tid: str, pid: str = "p1", model: str = "swe-2-high",
            title: str | None = None) -> None:
    con = sqlite3.connect(db)
    con.execute(
        f"insert into {T} values(?,?,?,?,?,?,?,?,?)",
        (tid, pid, title or f"t-{tid}", "2026-01-01T10:00:00Z",
         "2026-01-01T11:00:00Z", None, "acpRegistry_devin",
         "acpRegistry_devin",
         _j({"modelSelection": {"model": model},
             "providerInstanceId": "acpRegistry_devin"})))
    con.commit(); con.close()


def _project(db: Path, pid: str, root: str) -> None:
    con = sqlite3.connect(db)
    con.execute(f"insert into {J} values(?,?,?,null,null)", (pid, root, pid))
    con.commit(); con.close()


def _pturn(db: Path, pid: str, tid: str, ordinal: int, usage: dict | None,
           status: str = "completed") -> None:
    payload = {}
    if usage is not None:
        payload["turnTokenUsage"] = usage
    con = sqlite3.connect(db)
    con.execute(
        f"insert into {P} values(?,?,?,?,?,?,?)",
        (pid, tid, ordinal, status, "2026-01-01T10:00:00Z",
         "2026-01-01T10:00:05Z", _j(payload)))
    con.commit(); con.close()


def _complete(i=1000, o=200, cr=500, cw=100, rsn=30):
    return {"usageStatus": "complete", "inputTokens": i, "outputTokens": o,
            "cachedInputTokens": cr, "cacheCreationTokens": cw,
            "reasoningTokens": rsn}


def _item(db: Path, iid: str, tid: str, itype: str, payload: dict,
          status: str = "completed", pid: str = "pt1", ordinal: int = 0) -> None:
    con = sqlite3.connect(db)
    con.execute(
        f"insert into {I} values(?,?,?,?,?,?,?)",
        (iid, tid, pid, ordinal, itype, status, _j(payload)))
    con.commit(); con.close()


def _edge(db: Path, parent: str, child: str, *, title: str = "子任务",
          status: str = "completed", provider: str = "acpRegistry_devin",
          model: str = "swe-2-1-medium", origin: str = "app_owned") -> None:
    payload = {"title": title, "origin": origin, "providerInstanceId": provider,
               "model": model, "modelSelection": {"instanceId": provider, "model": model}}
    con = sqlite3.connect(db)
    con.execute(
        f"insert into {A}(subagent_id, thread_id, parent_node_id, provider, "
        f"child_thread_id, origin, status, started_at, completed_at, updated_at, "
        f"payload_json, driver, provider_instance_id) "
        "values(?,?,?,?,?,?,?,?,?,?,?,?,?)",
        (f"node:{child}", parent, "node:parent", provider, child, origin, status,
         "2026-01-01T10:00:00Z", "2026-01-01T10:30:00Z",
         "2026-01-01T10:30:00Z", _j(payload), provider, provider))
    con.commit(); con.close()


def _provider_thread(db: Path, tid: str, instance: str, ordinal: int,
                     native_id: str | None = None) -> None:
    payload = {"providerInstanceId": instance}
    if native_id:
        payload["driver"] = instance.split("_", 1)[0]
        payload["nativeThreadRef"] = {
            "driver": payload["driver"], "nativeId": native_id, "strength": "strong"}
    con = sqlite3.connect(db)
    con.execute(
        "insert into orchestration_v2_projection_provider_threads values(?,?,?,?,?,?,?)",
        (f"pt:{tid}:{ordinal}", tid, instance, instance, ordinal, ordinal,
         _j(payload)))
    con.commit(); con.close()


# --------------------------------------------------------------------------- #

def test_import_threads_skipped(db):
    _project(db, "p1", "c:/repo/a")
    _thread(db, "t1", model="gemini-4-neon")
    _thread(db, "import:claudeAgent:abc", model="claude-fable-5-2")
    refs = t3r.list_project_refs()
    ref = next(r for r in refs if r.key.endswith("p1") or "repo" in (r.key or ""))
    tids = t3r.sessions_for_project(ref)
    assert "t1" in tids
    assert not any(t.startswith("import:") for t in tids)


def test_provider_thread_source(db):
    """编排器驱动来源：providerInstanceId 归一成 provider key 进 thread_source。"""
    _thread(db, "t1")
    meta = t3r.read_session_meta(db, "t1")
    assert meta.thread_source == "devin"
    assert t3r.provider_key("acpRegistry_devin") == "devin"
    assert t3r.provider_key("claudeAgent") == "claude"
    assert t3r.provider_key("antigravity") == "antigravity"
    assert t3r.provider_key(None) == ""
    assert t3r.provider_key("futureProvider") == "futureprovider"  # 未知原样


def test_usage_complete_counted(db):
    _thread(db, "t1")
    _pturn(db, "pt1", "t1", 0, _complete())
    _pturn(db, "pt2", "t1", 1, _complete(i=2000, o=100, cr=0, cw=0, rsn=0))
    u = t3r.aggregate_usage(db, "t1")
    # inputTokens 含缓存子集 → 净输入 = input - cached - creation
    assert u.input_tokens == (1000 - 500 - 100) + 2000
    assert u.output_tokens == 300
    assert u.cache_read_input_tokens == 500
    assert u.cache_creation_input_tokens == 100
    assert u.reasoning_output_tokens == 30
    assert u.assistant_msgs == 2


def test_usage_unavailable_is_not_zero(db):
    _thread(db, "t1")
    _pturn(db, "pt1", "t1", 0, {"usageStatus": "unavailable"})
    _pturn(db, "pt2", "t1", 1, _complete())
    u = t3r.aggregate_usage(db, "t1")
    assert u.input_tokens == 400 and u.output_tokens == 200
    assert u.assistant_msgs == 1
    assert u.empty_usage_skipped >= 1     # 不适用，绝不编数


def test_tool_items_and_errors(db):
    _thread(db, "t1")
    _item(db, "i1", "t1", "command_execution",
          {"command": "ls", "exitCode": 0})
    _item(db, "i2", "t1", "command_execution",
          {"command": "false", "exitCode": 1})
    _item(db, "i3", "t1", "dynamic_tool", {"toolName": "read"})
    _item(db, "i4", "t1", "file_change",
          {"fileName": "a.py", "diffStr": "@@\n+x\n"}, status="completed")
    _item(db, "i5", "t1", "checkpoint", {})
    u = t3r.aggregate_usage(db, "t1")
    assert u.tool_calls["Bash"] == 2
    assert u.tool_calls["Read"] == 1
    assert u.tool_calls["Edit"] == 1
    assert "checkpoint" not in str(u.tool_calls)
    assert u.tool_errors == 1


def test_file_change_loc_replay(db):
    _thread(db, "t1")
    diff = "--- a/a.py\n+++ b/a.py\n@@ -1,2 +1,3 @@\n keep\n-gone\n+new1\n+new2\n"
    _item(db, "i1", "t1", "file_change",
          {"fileName": "a.py", "diffStr": diff}, status="completed")
    _item(db, "i2", "t1", "file_change",
          {"fileName": "b.py", "diffStr": "@@\n+lost\n"}, status="failed")
    sloc = t3r.session_loc_full(db, "t1")
    assert sloc.added == 1 and sloc.deleted == 0    # +2/-1 → 净 +1（Edit 净行差口径）
    assert sloc.file_edit_counts == {"a.py": 1}     # failed b.py 不回放


def test_user_messages_and_subagent_fold(db):
    _thread(db, "t1")
    _item(db, "i1", "t1", "user_message", {"text": "first ask"})
    _item(db, "i2", "t1", "user_message", {"text": "/slash"})
    _item(db, "i3", "t1", "user_message", {"text": ""})
    _thread(db, "sub1")
    _item(db, "s1", "sub1", "user_message", {"text": "child"})
    _pturn(db, "psub", "sub1", 0, _complete(o=10))
    _edge(db, "t1", "sub1")
    u = t3r.aggregate_usage(db, "t1")
    # 子线程的派发 prompt 不是用户提问；fixture 未标 createdBy 时仅根线程按旧格式兼容计数。
    assert u.user_msgs == 2
    assert u.slash_command_count == 1
    assert u.output_tokens == 10 and u.input_tokens == 400   # 子代理用量并入父
    assert t3r.subagents_of(db, "t1") == 1


def test_child_threads_excluded_and_nested_fold_once(db):
    _project(db, "p1", "c:/repo/a")
    _thread(db, "root")
    _thread(db, "child")
    _thread(db, "grandchild")
    _pturn(db, "pr", "root", 0, _complete(o=1))
    _pturn(db, "pc", "child", 0, _complete(o=2))
    _pturn(db, "pg", "grandchild", 0, _complete(o=3))
    _edge(db, "root", "child")
    _edge(db, "child", "grandchild")
    ref = t3r.list_project_refs()[0]
    assert t3r.sessions_for_project(ref) == ["root"]
    u = t3r.aggregate_usage(db, "root")
    assert u.output_tokens == 6  # 嵌套后代递归折叠；每层只计一次
    assert t3r.subagents_of(db, "root") == 2  # 计数包含全部后代执行单元


def test_turn_models_partial_and_other_usage(db):
    _thread(db, "t1", model="gemini-4-carbon")
    u1 = _complete(o=10)
    u1["models"] = ["claude-fable-5-2"]
    u1["otherUsage"] = {"inputTokens": 100, "outputTokens": 7}
    u2 = _complete(i=500, o=20, cr=0, cw=0, rsn=0)
    u2["usageStatus"] = "partial"
    u2["models"] = ["gemini-4-carbon-high"]
    _pturn(db, "p1", "t1", 0, u1)
    _pturn(db, "p2", "t1", 1, u2)
    u = t3r.aggregate_usage(db, "t1")
    assert u.assistant_msgs == 2
    assert u.partial_usage_turns == 1
    assert u.unattributed_input_tokens == 100
    assert u.unattributed_output_tokens == 7
    assert u.per_model["claude-fable-5-2"].output_tokens == 10
    assert u.per_model["gemini-4-carbon"].output_tokens == 20  # high 归一到同族价键
    assert u.turn_stats[0].model == "claude-fable-5-2"


def test_orchestration_info_units_and_provider_chain(db):
    _thread(db, "root")
    _thread(db, "child")
    _pturn(db, "pc", "child", 0, _complete(o=12))
    _edge(db, "root", "child", title="并行审查", provider="antigravity_3",
          model="gemini-4-carbon", status="failed")
    _provider_thread(db, "root", "acpRegistry_devin", 1, native_id="native-devin")
    _provider_thread(db, "root", "claudeAgent", 2, native_id="native-claude")
    _provider_thread(db, "root", "antigravity_3", 3, native_id="native-agy")
    _provider_thread(db, "child", "antigravity_3", 1, native_id="native-child")
    info = t3r.orchestration_info(db, "root")
    assert info.provider_chain == ("acpRegistry_devin", "claudeAgent", "antigravity_3")
    assert [r.native_id for r in info.native_refs] == [
        "native-devin", "native-claude", "native-agy"]
    assert all(r.strength == "strong" and r.kind == "thread" for r in info.native_refs)
    assert len(info.units) == 1
    unit = info.units[0]
    assert unit.title == "并行审查"
    assert unit.status == "failed"
    assert unit.provider_key == "antigravity"      # 账号实例后缀不冒充新 harness
    assert unit.provider_instance_id == "antigravity_3"
    assert unit.model == "gemini-4-carbon"
    assert unit.output_tokens == 12
    assert unit.cost_usd is not None
    assert unit.native_ref is not None
    assert unit.native_ref.native_id == "native-child"
    assert unit.native_ref.kind == "thread"


def test_project_grouping(db):
    _project(db, "p1", "c:/repo/a")
    _project(db, "p2", "c:/repo/b")
    _thread(db, "t1", pid="p1")
    _thread(db, "t2", pid="p2")
    refs = t3r.list_project_refs()
    assert len(refs) == 2
    got = {t for r in refs for t in t3r.sessions_for_project(r)}
    assert got == {"t1", "t2"}


def test_cross_source_native_ref_resolution(db, tmp_path, monkeypatch):
    """strong nativeThreadRef 可解析到本地 Devin sessions.db；task/weak 不自动缝合。"""
    from tcer.core import cross_source, devin_reader
    from tcer.core.models import NativeExecutionRef

    devin_db = tmp_path / "sessions.db"
    con = sqlite3.connect(devin_db)
    con.execute("create table sessions(id text)")
    con.execute("insert into sessions values('granite-tilapia')")
    con.commit(); con.close()
    monkeypatch.setattr(devin_reader, "discover_databases", lambda: [devin_db])
    cross_source.clear_cache()

    ref = NativeExecutionRef("granite-tilapia", driver="acpRegistry",
                             strength="strong", kind="thread",
                             provider_instance_id="acpRegistry_devin")
    link = cross_source.resolve_native_ref(ref)
    assert link is not None and link.exists and link.source == "devin"
    assert link.path == devin_db

    task = NativeExecutionRef("abc", driver="claudeAgent", strength="strong",
                              kind="task", provider_instance_id="claudeAgent")
    task_link = cross_source.resolve_native_ref(task)
    assert task_link is not None and not task_link.exists
    assert "内部任务" in task_link.note

    weak = NativeExecutionRef("missing", driver="acpRegistry", strength="weak",
                              kind="thread", provider_instance_id="acpRegistry_devin")
    weak_link = cross_source.resolve_native_ref(weak)
    assert weak_link is not None and not weak_link.exists
    assert "弱引用" in weak_link.note


def test_cross_source_reconciliation_classification():
    """对账分类：T3 未计量→原生权威；缓存读拆分缺失但总量一致→原生更精确；不一致→冲突。"""
    from tcer.core.cross_source import reconcile_execution
    from tcer.core.models import TokenUsage

    native = TokenUsage(input_tokens=258, cache_creation_input_tokens=1000,
                        cache_read_input_tokens=9000, output_tokens=100,
                        assistant_msgs=10)
    t3_empty = TokenUsage(empty_usage_skipped=4)
    r = reconcile_execution("k", "nid", "devin", t3_empty, native)
    assert r.status == "native_authoritative"

    # T3 把 cache-read 并入净输入（cacheReadTokens=0），总量仍守恒但成本拆分较差。
    t3_flat = TokenUsage(input_tokens=9258, cache_creation_input_tokens=1000,
                         cache_read_input_tokens=0, output_tokens=100,
                         assistant_msgs=2)
    r = reconcile_execution("k", "nid", "claude", t3_flat, native)
    assert r.status == "native_detailed"

    # 原生会话在 T3 段之外继续消耗：逐字段覆盖时，T3 已计量部分仍是重复子集。
    t3_subset = TokenUsage(input_tokens=200, cache_creation_input_tokens=500,
                           cache_read_input_tokens=1000, output_tokens=50,
                           assistant_msgs=2)
    r = reconcile_execution("k", "nid", "antigravity", t3_subset, native)
    assert r.status == "native_covering"

    t3_bad = TokenUsage(input_tokens=1, cache_creation_input_tokens=5000,
                        cache_read_input_tokens=1, output_tokens=1,
                        assistant_msgs=1)
    r = reconcile_execution("k", "nid", "claude", t3_bad, native)
    assert r.status == "divergent"


def test_cross_source_dedupe_adjustment_and_subtract():
    """只有 consistent/native_detailed 且原生会话实际参与同一汇总时，才生成首阶扣减。"""
    from tcer.core.cross_source import (dedupe_adjustments, reconcile_execution,
                                        subtract_usage)
    from tcer.core.models import TokenUsage

    native = TokenUsage(input_tokens=10, cache_creation_input_tokens=2,
                        cache_read_input_tokens=20, output_tokens=5,
                        assistant_msgs=1)
    native.models.add("claude-fable-5-2")
    native.bucket("claude-fable-5-2").add(10, 2, 20, 5)
    t3u = TokenUsage(input_tokens=10, cache_creation_input_tokens=2,
                     cache_read_input_tokens=20, output_tokens=5,
                     assistant_msgs=1)
    t3u.models.add("claude-fable-5-2")
    t3u.bucket("claude-fable-5-2").add(10, 2, 20, 5)
    row = reconcile_execution("unit:x", "nid", "claude", t3u, native)
    assert row.status == "consistent"

    absent = dedupe_adjustments([row], set())
    assert absent["usage"].total == 0 and absent["keys"] == []
    present = dedupe_adjustments([row], {("claude", "nid")})
    assert present["usage"].total == 37
    base = TokenUsage(input_tokens=20, cache_creation_input_tokens=4,
                      cache_read_input_tokens=40, output_tokens=10,
                      assistant_msgs=3)
    base.bucket("claude-fable-5-2").add(20, 4, 40, 10)
    out = subtract_usage(base, present["usage"])
    assert (out.input_tokens, out.cache_creation_input_tokens,
            out.cache_read_input_tokens, out.output_tokens) == (10, 2, 20, 5)
    assert out.assistant_msgs == 2

    # native_covering 与 consistent 一样扣 T3 已计量部分；ledger 同时保留原生额外部分。
    covering_t3 = TokenUsage(input_tokens=5, cache_read_input_tokens=10,
                             output_tokens=2, assistant_msgs=1)
    covering_t3.bucket("claude-fable-5-2").add(5, 0, 10, 2)
    covering_native = TokenUsage(input_tokens=10, cache_read_input_tokens=20,
                                 output_tokens=5, assistant_msgs=4)
    covering = reconcile_execution("unit:c", "nid2", "claude", covering_t3, covering_native)
    assert covering.status == "native_covering"
    adj = dedupe_adjustments([covering], {("claude", "nid2")})
    assert adj["usage"].total == 17 and adj["keys"] == ["unit:c"]
    from tcer.core.cross_source import reconciliation_ledger
    led = reconciliation_ledger([covering])
    assert led["duplicate_t3"] == 17 and led["native_only"] == 18


def test_t3_segment_usage_cached_input_key(tmp_path):
    """跨源分段对账必须使用 cachedInputTokens（回归：误读 cacheReadTokens 会错判 native_detailed）。"""
    import json
    from tcer.core.cross_source import _t3_segment_usage

    db = tmp_path / "statev2.sqlite"
    con = sqlite3.connect(db)
    con.execute("create table orchestration_v2_projection_provider_turns("
                "provider_thread_id text, payload_json text)")
    usage = {"usageStatus": "complete", "inputTokens": 100,
             "cachedInputTokens": 60, "cacheCreationTokens": 10,
             "outputTokens": 5, "models": ["claude-fable-5-2"]}
    con.execute("insert into orchestration_v2_projection_provider_turns values(?,?)",
                ("pt", json.dumps({"turnTokenUsage": usage})))
    con.commit(); con.close()
    u = _t3_segment_usage(db, "pt")
    assert (u.input_tokens, u.cache_read_input_tokens,
            u.cache_creation_input_tokens, u.output_tokens) == (30, 60, 10, 5)
    mu = u.per_model["claude-fable-5-2"]
    assert (mu.input_tokens, mu.cache_read_input_tokens) == (30, 60)

    # provider_turn 自身没有 model 时，线程默认模型必须兜底；否则 cross-source
    # 扣减会把该段放进空模型桶并按 default 价高估成本。
    usage_no_model = dict(usage)
    usage_no_model.pop("models", None)
    con = sqlite3.connect(db)
    con.execute("insert into orchestration_v2_projection_provider_turns values(?,?)",
                ("pt2", json.dumps({"turnTokenUsage": usage_no_model})))
    con.commit(); con.close()
    u2 = _t3_segment_usage(db, "pt2", "gemini-4-neon")
    assert "gemini-4-neon" in u2.per_model and "" not in u2.per_model


def test_cross_source_loc_exact_dedupe_independent_of_tokens():
    """LOC 独立于 token：T3 usage unavailable 但两侧增删行一致时，也可安全扣重复净增行。"""
    from tcer.core.cross_source import dedupe_adjustments, reconcile_execution
    from tcer.core.loc import SessionLoc
    from tcer.core.models import TokenUsage

    native = TokenUsage(input_tokens=10, output_tokens=2, assistant_msgs=1)
    t3_empty = TokenUsage(empty_usage_skipped=1)
    loc = SessionLoc(added=10, deleted=2)
    row = reconcile_execution("unit:x", "nid", "devin", t3_empty, native, loc, loc)
    assert row.status == "native_authoritative"
    assert row.loc_status == "consistent"

    adj = dedupe_adjustments([row], {("devin", "nid")})
    assert adj["usage"].total == 0
    assert (adj["loc_added"], adj["loc_deleted"], adj["loc_net"]) == (10, 2, 8)
    assert adj["loc_keys"] == ["unit:x"]

    mismatch = reconcile_execution("unit:y", "nid2", "devin", t3_empty, native,
                                   SessionLoc(added=10, deleted=0),
                                   SessionLoc(added=9, deleted=1))
    adj2 = dedupe_adjustments([mismatch], {("devin", "nid2")})
    assert mismatch.loc_status == "divergent"
    assert adj2["loc_net"] == 0 and adj2["loc_keys"] == []


def test_cross_source_t3_loc_attribution(tmp_path):
    """file_change 可经 provider_turn_id 归因到 provider segment；失败/其他段不回放。"""
    import json, sqlite3
    from tcer.core.cross_source import _t3_segment_loc, _t3_thread_direct_loc

    db = tmp_path / "statev2.sqlite"
    con = sqlite3.connect(db)
    con.execute("create table orchestration_v2_projection_provider_turns "
                "(provider_turn_id text, provider_thread_id text)")
    con.execute("create table orchestration_v2_projection_turn_items "
                "(thread_id text, provider_turn_id text, type text, status text, ordinal integer, payload_json text)")
    diff3 = json.dumps({"fileName": "a.py", "diffStr": "@@ -0,0 +1,3 @@\n+x\n+y\n+z\n"})
    diff_bad = json.dumps({"fileName": "bad.py", "diffStr": "@@ -0,0 +1,1 @@\n+bad\n"})
    con.execute("insert into orchestration_v2_projection_provider_turns values ('pt1','native-A')")
    con.execute("insert into orchestration_v2_projection_provider_turns values ('pt2','native-B')")
    rows = [
        ("root", "pt1", "file_change", "completed", 1, diff3),
        ("root", "pt1", "file_change", "failed", 2, diff_bad),
        ("root", "pt2", "file_change", "completed", 3, diff_bad),
    ]
    con.executemany("insert into orchestration_v2_projection_turn_items values (?,?,?,?,?,?)", rows)
    con.commit(); con.close()

    seg = _t3_segment_loc(db, "native-A")
    assert (seg.added, seg.deleted) == (3, 0)
    direct = _t3_thread_direct_loc(db, "root")
    # direct thread 归因不按 provider segment 过滤，但同样遵循结果裁决。
    assert (direct.added, direct.deleted) == (4, 0)



def test_t3_unified_diff_counts_lines_starting_with_plus_minus():
    """hunk 内的 ``--``/``++`` 是内容行，不是文件头，不能再误排除。"""
    from tcer.core.t3_reader import _unified_diff_counts

    diff = (
        "--- a.md\n"
        "+++ b.md\n"
        "@@ -1,2 +1,2 @@\n"
        "-- 删除一个本身以减号开头的 bullet\n"
        "++ 新增一个本身以加号开头的 bullet\n"
    )
    assert _unified_diff_counts(diff) == (1, 1)

    multi = (
        "@@ -1,1 +1,1 @@\n"
        "-old\n"
        "+new\n"
        "@@ -5,0 +6,2 @@\n"
        "+x\n"
        "+y\n"
    )
    assert _unified_diff_counts(multi) == (3, 1)


def test_t3_machine_orchestration_messages_are_not_user_questions():
    from tcer.core.user_input import INJECTED, classify_text_blocks

    for text in (
        "<t3_code_instructions>\nmode",
        "Delegated task node:delegated-task:abc in child thread",
        "Context handoff (full_thread_summary):\nsummary",
        "[T3 Code: the agent in T3 thread \"x\" sent this message, not the user]",
    ):
        assert classify_text_blocks([text]).kind == INJECTED


def test_cross_source_user_msg_overlap_exact_text_near_timestamp():
    from tcer.core.cross_source import _user_msg_overlap
    a = [("继续", 1000), ("继续", 5000), ("不同", 9000)]
    b = [("继续", 1200), ("继续", 8000), ("不同", 30000)]
    # 第一条按近时间戳匹配；第二条 3s 偏差不匹配；不同文本 21s 偏差也不匹配。
    assert _user_msg_overlap(a, b) == 1


def test_cross_source_task_execution_counts_semantics():
    from tcer.core.cross_source import task_execution_counts

    visible = {("devin", "a"), ("devin", "b"), ("claude", "c")}
    linked = {("devin", "a"), ("claude", "x")}
    # devin:a 是 T3 执行体而不是独立任务；claude:x 本地缺失但 strong ref 证明存在。
    assert task_execution_counts(2, visible, linked) == (4, 4)
    # 无 T3 时，直接原生会话既是任务也是执行体。
    assert task_execution_counts(0, visible, set()) == (3, 3)



def test_cross_source_loc_partial_overlap_by_native_write_call_id():
    """大文件 diffStr 缺失只造成 scalar divergence；已投影 diff 仍可按 strong call id 精确扣。"""
    import json
    from dataclasses import replace
    from tcer.core.cross_source import (_t3_write_event_overlap, dedupe_adjustments,
                                        reconcile_execution)
    from tcer.core.loc import SessionLoc
    from tcer.core.models import TokenUsage

    diff3 = "@@ -0,0 +1,3 @@\n+a\n+b\n+c\n"
    rows = [
        ("completed", json.dumps({
            "fileName": "/C:/repo/a.py", "diffStr": diff3,
            "nativeItemRef": {"nativeId": "call-ok", "strength": "strong"},
        })),
        # T3 未投影 diff 的大写入不贡献 T3 LOC，也不应虚构扣减。
        ("completed", json.dumps({
            "fileName": "/C:/repo/big.py", "diffStr": "",
            "nativeItemRef": {"nativeId": "call-big", "strength": "strong"},
        })),
        # 计数不一致不得匹配。
        ("completed", json.dumps({
            "fileName": "/C:/repo/b.py", "diffStr": diff3,
            "nativeItemRef": {"nativeId": "call-mismatch", "strength": "strong"},
        })),
    ]
    events = {
        "call-ok": (r"C:\repo\a.py", 3, 0),
        "call-big": (r"C:\repo\big.py", 500, 0),
        "call-mismatch": (r"C:\repo\b.py", 4, 0),
    }
    assert _t3_write_event_overlap(rows, events) == (3, 0, 1)

    t3u = TokenUsage(empty_usage_skipped=1)
    native = TokenUsage(input_tokens=1, output_tokens=1, assistant_msgs=1)
    row = reconcile_execution("unit:x", "nid", "antigravity", t3u, native,
                              SessionLoc(added=3, deleted=0),
                              SessionLoc(added=500, deleted=0))
    assert row.loc_status == "divergent" and row.loc_overlap_added == 0
    row = replace(row, loc_overlap_added=3, loc_overlap_deleted=0, loc_matched_events=1)
    adj = dedupe_adjustments([row], {("antigravity", "nid")})
    assert (adj["loc_added"], adj["loc_deleted"], adj["loc_net"]) == (3, 0, 3)
    assert adj["loc_keys"] == ["unit:x"]


def test_t3_0_1_16_new_items_and_tools(db):
    """T3 0.1.16 新增项：invoke_subagent→Task；run_interrupt_result/system_notice 跳过；idle 非错。"""
    _project(db, "p1", "c:/repo/a")
    _thread(db, "t1", model="gemini-4-neon")
    _pturn(db, "pt1", "t1", 0, _complete())
    _item(db, "i1", "t1", "dynamic_tool", {"toolName": "invoke_subagent"})
    _item(db, "i2", "t1", "run_interrupt_result", {"title": "Interrupted"}, status="interrupted")
    _item(db, "i3", "t1", "system_notice", {"title": "Server restarted"}, status="completed")
    _item(db, "i4", "t1", "subagent", {"subagentId": "s1"}, status="idle")
    u = t3r.aggregate_usage(db, "t1")
    assert u.tool_calls == {"Task": 1}
    assert u.tool_errors == 0


def test_t3_dynamic_tool_external_mcp_tool_source(db):
    """T3 外部 MCP 集成工具通过 toolSource=mcp:<srv> 归一为 mcp__<srv>__<tool>；内置 t3-code 保持原映射。"""
    _project(db, "p1", "c:/repo/a")
    _thread(db, "t1", model="gemini-4-carbon")
    _pturn(db, "pt1", "t1", 0, _complete())
    _item(db, "i1", "t1", "dynamic_tool", {
        "toolName": "firecrawl.firecrawl_scrape",
        "toolSource": {"key": "mcp:firecrawl", "name": "firecrawl", "kind": "integration"},
    }, status="failed")
    _item(db, "i2", "t1", "dynamic_tool", {
        "toolName": "create_issue",
        "toolSource": {"key": "mcp:github", "name": "github", "kind": "integration"},
    })
    _item(db, "i3", "t1", "dynamic_tool", {
        "toolName": "t3-code.tool_search",
        "toolSource": {"key": "mcp:t3-code", "name": "t3 code", "kind": "integration"},
    })
    _item(db, "i4", "t1", "dynamic_tool", {
        "toolName": "t3-code.delegate_task",
        "toolSource": {"key": "mcp:t3-code", "name": "t3 code", "kind": "integration"},
    })
    u = t3r.aggregate_usage(db, "t1")
    assert u.tool_calls == {
        "mcp__firecrawl__firecrawl_scrape": 1,
        "mcp__github__create_issue": 1,
        "t3-code.tool_search": 1,
        "Task": 1,
    }
    assert u.tool_errors == 1
    assert u.tool_errors_by_tool == {"mcp__firecrawl__firecrawl_scrape": 1}
