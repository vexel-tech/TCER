"""删除/隐藏功能测试：core/delete.py + core/hidden_store.py。

各源 fixture 全部走 env 重定向隔离（同既有 reader 测试口径），绝不触碰真实数据。
"""
from __future__ import annotations

import json
import sqlite3
from pathlib import Path

import pytest

from tcer.core import delete, hidden_store
from tcer.core.delete import SessionIdentity, delete_session_identity, session_identities


# --------------------------------------------------------------------------- #
# hidden_store
# --------------------------------------------------------------------------- #

@pytest.fixture
def _hidden_tmp(tmp_path, monkeypatch):
    """重定向 hidden_store 落盘目录（prefs_dir 走 TCER_PREFS_DIR? 否——直接打猴子补丁）。"""
    store = tmp_path / "tcer_hidden.json"
    monkeypatch.setattr(hidden_store, "_store_path", lambda: store)
    return store


def test_hidden_store_roundtrip(_hidden_tmp):
    assert hidden_store.hidden_keys("t3") == frozenset()
    hidden_store.hide_session("t3", "thread-1", project="p1", title="测试")
    hidden_store.hide_session("devin", "hash-2", project="p2", title="云端")
    assert hidden_store.hidden_keys("t3") == frozenset({"thread-1"})
    assert hidden_store.hidden_keys("devin") == frozenset({"hash-2"})
    assert hidden_store.is_hidden("t3", "thread-1")
    assert not hidden_store.is_hidden("t3", "nope")
    assert hidden_store.sources_with_hidden() == {"t3", "devin"}
    entries = hidden_store.all_entries()
    assert len(entries) == 2
    # 幂等：重复隐藏不重复记录
    hidden_store.hide_session("t3", "thread-1", project="p1", title="测试")
    assert len(hidden_store.all_entries()) == 2
    # unhide
    assert hidden_store.unhide_session("t3", "thread-1") is True
    assert not hidden_store.is_hidden("t3", "thread-1")
    assert hidden_store.unhide_session("t3", "thread-1") is False


def test_hidden_store_corrupt_file(_hidden_tmp):
    _hidden_tmp.write_text("not json", encoding="utf-8")
    assert hidden_store.hidden_keys("t3") == frozenset()
    assert hidden_store.all_entries() == []


# --------------------------------------------------------------------------- #
# claude —— JSONL + 子代理目录 + file-history + 空项目目录
# --------------------------------------------------------------------------- #

def _make_claude_session(root: Path, proj_hash: str, sid: str, *,
                         with_subagent: bool = True, with_history: bool = True) -> Path:
    proj = root / "projects" / proj_hash
    proj.mkdir(parents=True, exist_ok=True)
    main = proj / f"{sid}.jsonl"
    main.write_text('{"type":"user","message":{"role":"user"}}\n', encoding="utf-8")
    if with_subagent:
        sub = proj / sid / "subagents"
        sub.mkdir(parents=True)
        (sub / "agent-x.jsonl").write_text("{}\n", encoding="utf-8")
        (sub / "agent-x.meta.json").write_text("{}", encoding="utf-8")
    if with_history:
        fh = root / "file-history" / sid
        fh.mkdir(parents=True, exist_ok=True)
        (fh / "abc@v1").write_text("x", encoding="utf-8")
    return main


def test_delete_claude_session_full(tmp_path):
    root = tmp_path / ".claude"
    main = _make_claude_session(root, "c--proj", "sid-1")
    ident = SessionIdentity(source="claude", key="sid-1", path=main)
    res = delete_session_identity(ident)
    assert res.mode == "physical"
    assert not main.exists()
    assert not (root / "projects" / "c--proj" / "sid-1").exists()
    assert not (root / "file-history" / "sid-1").exists()
    # 项目 hash 目录掏空后一并移除
    assert not (root / "projects" / "c--proj").exists()


def test_delete_claude_keeps_nonempty_project_dir(tmp_path):
    root = tmp_path / ".claude"
    main = _make_claude_session(root, "c--proj", "sid-1")
    other = _make_claude_session(root, "c--proj", "sid-2")
    delete_session_identity(SessionIdentity(source="claude", key="sid-1", path=main))
    assert not main.exists()
    assert other.exists()                       # 兄弟会话不受影响
    assert (root / "projects" / "c--proj").is_dir()   # 非空目录保留


def test_delete_claude_via_subagent_path(tmp_path):
    """传入子代理文件路径时归一到主会话删除。"""
    root = tmp_path / ".claude"
    main = _make_claude_session(root, "c--proj", "sid-1")
    sub = root / "projects" / "c--proj" / "sid-1" / "subagents" / "agent-x.jsonl"
    res = delete_session_identity(SessionIdentity(source="claude", key="sid-1", path=sub))
    assert res.key == "sid-1"
    assert not main.exists()
    assert not (root / "projects" / "c--proj" / "sid-1").exists()


# --------------------------------------------------------------------------- #
# omp/pi —— JSONL + 同名子目录
# --------------------------------------------------------------------------- #

def _make_omp_session(base: Path, stem: str, *, with_sub: bool = True) -> Path:
    base.mkdir(parents=True, exist_ok=True)
    main = base / f"{stem}.jsonl"
    main.write_text('{"type":"session","id":"x"}\n', encoding="utf-8")
    if with_sub:
        sub = base / stem
        sub.mkdir()
        (sub / "SubAgent.jsonl").write_text("{}\n", encoding="utf-8")
    return main


def test_delete_omp_session(tmp_path):
    base = tmp_path / "sessions" / "--C--proj--"
    stem = "2026-01-01T00-00-00-000Z_abc123"
    main = _make_omp_session(base, stem)
    res = delete_session_identity(SessionIdentity(source="omp", key=stem, path=main))
    assert res.mode == "physical"
    assert not main.exists()
    assert not (base / stem).exists()
    # 编码目录掏空后移除
    assert not base.exists()


def test_delete_omp_keeps_changes_journal(tmp_path):
    """changes.jsonl journal 不是会话数据——目录不空则保留目录。"""
    base = tmp_path / "sessions" / "--C--proj--"
    stem = "2026-01-01T00-00-00-000Z_abc123"
    main = _make_omp_session(base, stem, with_sub=False)
    (base / "changes.jsonl").write_text("{}\n", encoding="utf-8")
    delete_session_identity(SessionIdentity(source="omp", key=stem, path=main))
    assert not main.exists()
    assert base.is_dir()                        # journal 在 → 目录保留
    assert (base / "changes.jsonl").exists()


# --------------------------------------------------------------------------- #
# codex —— 线程族快照 + 子线程 + session_index 清扫
# --------------------------------------------------------------------------- #

def _make_codex_rollout(base: Path, ts: str, tid: str, *, parent: str | None = None,
                        cwd: str = "/x") -> Path:
    day = base / "2026" / "01" / "01"
    day.mkdir(parents=True, exist_ok=True)
    f = day / f"rollout-{ts}-{tid}.jsonl"
    payload = {"id": tid, "cwd": cwd}
    if parent:
        payload["parent_thread_id"] = parent
    head = {"type": "session_meta", "payload": payload}
    f.write_text(json.dumps(head) + "\n", encoding="utf-8")
    return f


def test_delete_codex_thread_family(tmp_path, monkeypatch):
    monkeypatch.setenv("CODEX_HOME", str(tmp_path))
    base = tmp_path / "sessions"
    # 主线程两个累积快照（resume 产物）+ 一个子代理线程
    f1 = _make_codex_rollout(base, "t1", "tid-main")
    f2 = _make_codex_rollout(base, "t2", "tid-main")
    f3 = _make_codex_rollout(base, "t3", "tid-child", parent="tid-main")
    other = _make_codex_rollout(base, "t4", "tid-other")
    # session_index 含全部线程
    idx = tmp_path / "session_index.jsonl"
    idx.write_text(
        "\n".join(json.dumps({"id": t, "thread_name": t})
                  for t in ("tid-main", "tid-child", "tid-other")) + "\n",
        encoding="utf-8")

    res = delete_session_identity(SessionIdentity(source="codex", key="tid-main", path=f2))
    assert res.mode == "physical"
    assert res.children == 1
    for f in (f1, f2, f3):
        assert not f.exists(), f
    assert other.exists()                       # 无关线程保留
    # 索引残行清扫：主/子线程移除，其他保留
    remaining = idx.read_text(encoding="utf-8")
    assert "tid-main" not in remaining
    assert "tid-child" not in remaining
    assert "tid-other" in remaining


def test_delete_codex_missing_thread(tmp_path, monkeypatch):
    monkeypatch.setenv("CODEX_HOME", str(tmp_path))
    base = tmp_path / "sessions"
    f = _make_codex_rollout(base, "t1", "tid-x")
    with pytest.raises(FileNotFoundError):
        delete_session_identity(SessionIdentity(source="codex", key="tid-gone", path=f))


# --------------------------------------------------------------------------- #
# opencode —— SQLite 行族 + 事件溯源 + 后代级联
# --------------------------------------------------------------------------- #

def _make_opencode_db(path: Path) -> Path:
    con = sqlite3.connect(path)
    con.executescript(
        """
        create table project (id text primary key, name text, worktree text);
        create table session (id text primary key, parent_id text, project_id text,
                              directory text, title text, time_created integer);
        create table message (id text primary key, session_id text, time_created integer, data text);
        create table part (id text primary key, session_id text, message_id text,
                           time_created integer, data text);
        create table event (id text primary key, aggregate_id text, seq integer, type text, data text);
        create table event_sequence (aggregate_id text, seq integer, owner_id text);
        create table todo (session_id text, content text);
        create table session_share (session_id text, id text);
        """
    )
    # 父会话 + 两层后代 + 无关会话
    for sid, par in (("ses-main", None), ("ses-child", "ses-main"),
                     ("ses-grand", "ses-child"), ("ses-other", None)):
        con.execute("insert into session values (?,?,?,?,?,?)",
                    (sid, par, "proj-1", "/x", sid, 1))
        con.execute("insert into message values (?,?,?,?)", (f"m-{sid}", sid, 1, "{}"))
        con.execute("insert into part values (?,?,?,?,?)", (f"p-{sid}", sid, f"m-{sid}", 1, "{}"))
        con.execute("insert into event values (?,?,?,?,?)", (f"e-{sid}", sid, 1, "session.created.1", "{}"))
        con.execute("insert into event_sequence values (?,?,?)", (sid, 1, "o"))
        con.execute("insert into todo values (?,?)", (sid, "x"))
        con.execute("insert into session_share values (?,?)", (sid, "s"))
    con.commit()
    con.close()
    return path


def test_delete_opencode_cascades_descendants_and_events(tmp_path):
    db = _make_opencode_db(tmp_path / "opencode.db")
    res = delete_session_identity(SessionIdentity(source="opencode", key="ses-main", path=db))
    assert res.mode == "physical"
    assert res.children == 2                    # child + grand
    con = sqlite3.connect(db)
    for tbl in ("session", "message", "part", "event", "event_sequence", "todo", "session_share"):
        n = con.execute(f"select count(*) from {tbl}").fetchone()[0]
        if tbl == "event_sequence":
            assert n == 1                       # 只剩 ses-other
        else:
            assert n == 1, f"{tbl} 应只剩 ses-other 的行，实际 {n}"
    # 明确核验：删的是族内三会话，留下的是 other
    remaining = {r[0] for r in con.execute("select id from session")}
    assert remaining == {"ses-other"}
    ev = {r[0] for r in con.execute("select aggregate_id from event")}
    assert ev == {"ses-other"}
    con.close()


# --------------------------------------------------------------------------- #
# antigravity —— 会话 db + summaries + 产物（跨根）
# --------------------------------------------------------------------------- #

def _make_agy_conversation(root: Path, cid: str) -> Path:
    conv = root / "conversations"
    conv.mkdir(parents=True, exist_ok=True)
    db = conv / f"{cid}.db"
    con = sqlite3.connect(db)
    con.execute("create table steps (idx integer, metadata blob)")
    con.commit()
    con.close()
    # summaries 库行
    sdb = root / "conversation_summaries.db"
    first = not sdb.exists()
    con = sqlite3.connect(sdb)
    if first:
        con.executescript(
            """
            create table conversation_summaries (conversation_id text primary key, title text);
            create table conversation_parents (conversation_id text, parent_id text);
            """
        )
    con.execute("insert or replace into conversation_summaries values (?,?)", (cid, cid))
    con.commit()
    con.close()
    # 产物
    (root / "brain" / cid).mkdir(parents=True, exist_ok=True)
    (root / "brain" / cid / "plan.md").write_text("x", encoding="utf-8")
    (root / "annotations").mkdir(exist_ok=True)
    (root / "annotations" / f"{cid}.pbtxt").write_text("x", encoding="utf-8")
    (root / "presence").mkdir(exist_ok=True)
    (root / "presence" / f"{cid}.lock").write_text("", encoding="utf-8")
    return db


def test_delete_antigravity_crossroot(tmp_path, monkeypatch):
    monkeypatch.setenv("ANTIGRAVITY_DIR", str(tmp_path / "cli-root"))
    cli = tmp_path / "cli-root"
    cid = "11111111-2222-3333-4444-555555555555"
    db1 = _make_agy_conversation(cli, cid)
    res = delete_session_identity(SessionIdentity(source="antigravity", key=cid, path=db1))
    assert res.mode == "physical"
    assert not db1.exists()
    assert not (cli / "brain" / cid).exists()
    assert not (cli / "annotations" / f"{cid}.pbtxt").exists()
    assert not (cli / "presence" / f"{cid}.lock").exists()
    # summaries 行已清
    con = sqlite3.connect(cli / "conversation_summaries.db")
    n = con.execute("select count(*) from conversation_summaries where conversation_id=?",
                    (cid,)).fetchone()[0]
    con.close()
    assert n == 0


# --------------------------------------------------------------------------- #
# devin —— db 行族 / 转录 / 云端隐藏；t3 —— 隐藏
# --------------------------------------------------------------------------- #

def test_delete_devin_cloud_hides(_hidden_tmp):
    ident = SessionIdentity(source="devin", key="cloudhash", kind="acp", cloud=True,
                            title="云端会话", project="devin::cloud::repo")
    res = delete_session_identity(ident)
    assert res.mode == "hidden"
    assert hidden_store.is_hidden("devin", "cloudhash")


def test_delete_t3_hides(_hidden_tmp):
    ident = SessionIdentity(source="t3", key="thread-9", path=Path("x"),
                            title="t", project="t3::p")
    res = delete_session_identity(ident)
    assert res.mode == "hidden"
    assert hidden_store.is_hidden("t3", "thread-9")


def test_delete_devin_db_rows(tmp_path, monkeypatch):
    db = tmp_path / "sessions.db"
    con = sqlite3.connect(db)
    con.executescript(
        """
        create table sessions (id text primary key, working_directory text, hidden integer);
        create table message_nodes (row_id integer, session_id text, chat_message text);
        create table tool_call_state (session_id text, tool_call_id text);
        create table subagent_heads (session_id text, agent_id text);
        """
    )
    con.execute("insert into sessions values ('s1','/x',0)")
    con.execute("insert into message_nodes values (1,'s1','{}')")
    con.execute("insert into tool_call_state values ('s1','t1')")
    con.execute("insert into subagent_heads values ('s1','a1')")
    con.execute("insert into sessions values ('s2','/x',0)")
    con.commit()
    con.close()
    # 转录索引为空（无镜像）——删除不应失败
    monkeypatch.setenv("DEVIN_SESSIONS_DIR", str(tmp_path))
    res = delete_session_identity(
        SessionIdentity(source="devin", key="s1", path=db, kind="db"))
    assert res.mode == "physical"
    con = sqlite3.connect(db)
    assert con.execute("select count(*) from sessions").fetchone()[0] == 1
    assert con.execute("select count(*) from message_nodes").fetchone()[0] == 0
    assert con.execute("select count(*) from tool_call_state").fetchone()[0] == 0
    assert con.execute("select count(*) from subagent_heads").fetchone()[0] == 0
    remaining = {r[0] for r in con.execute("select id from sessions")}
    assert remaining == {"s2"}
    con.close()


# --------------------------------------------------------------------------- #
# 身份构造与枚举
# --------------------------------------------------------------------------- #

def test_identity_from_meta_devin_kinds():
    class _M:
        source = "devin"
        session_id = "x"
        title = "t"
        thread_source = ""
        entrypoint = "devin"
        path = Path("/appdata/devin/cli/sessions.db")
    ident = delete.identity_from_meta(_M())
    assert ident.kind == "db" and not ident.cloud
    assert delete.deletion_mode(ident) == "physical"

    class _C(_M):
        thread_source = "cloud"
        entrypoint = "devin-cloud"
        path = Path("/appdata/devin/User/acp-messages/hash.db")
    ident2 = delete.identity_from_meta(_C())
    assert ident2.kind == "acp" and ident2.cloud
    assert delete.deletion_mode(ident2) == "hidden"


def test_deletion_mode_by_source():
    assert delete.deletion_mode(SessionIdentity(source="t3", key="x")) == "hidden"
    assert delete.deletion_mode(SessionIdentity(source="claude", key="x")) == "physical"
    assert delete.deletion_mode(SessionIdentity(source="antigravity", key="x")) == "physical"
    assert delete.deletion_mode(SessionIdentity(source="opencode", key="x")) == "physical"


def test_session_identities_claude_skips_subagents(tmp_path, monkeypatch):
    """枚举只出主会话（子代理随主会话级联删除，不独立成条）。"""
    monkeypatch.setenv("CLAUDE_CONFIG_DIR", str(tmp_path / ".claude"))
    from tcer.core import paths
    paths.claude_config_dirs.cache_clear() if hasattr(paths.claude_config_dirs, "cache_clear") else None
    root = tmp_path / ".claude"
    main = _make_claude_session(root, "c--proj", "sid-1")
    from tcer.core.models import ProjectRef
    ref = ProjectRef(source="claude", key="c--proj", display_name="proj",
                     cwd="c:/proj", path=root / "projects" / "c--proj",
                     config_root=root)
    idents = session_identities(ref)
    assert len(idents) == 1
    assert idents[0].key == "sid-1"
    assert idents[0].path == main
