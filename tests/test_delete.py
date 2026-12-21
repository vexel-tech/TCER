"""删除功能测试：core/delete.py + core/hidden_store.py。

各源 fixture 全部走 env 重定向隔离（同既有 reader 测试口径），绝不触碰真实数据。
官方命令一律打桩：``_which`` 默认返回 ``None``——**任何用例都不会真的调用本机的
claude / codex / agy**；需要走官方路径的用例用 ``cli`` fixture 换成假可执行文件 +
假输出（``cli.replies``），并记录每条命令以断言。
"""
from __future__ import annotations

import json
import os
import shutil
import sqlite3
import subprocess
import sys
from pathlib import Path

import pytest

from tcer.core import delete, hidden_store, paths
from tcer.core.delete import SessionIdentity, delete_session_identity, session_identities


# --------------------------------------------------------------------------- #
# 隔离 fixture
# --------------------------------------------------------------------------- #

@pytest.fixture(autouse=True)
def _no_real_cli(tmp_path, monkeypatch):
    """官方命令全隔离：没有假 CLI 的用例一律视为「本机没装」，走回退路径。"""
    fake_root = tmp_path / "agy-cli"
    monkeypatch.setattr(delete, "_which", lambda name: None)
    monkeypatch.setattr(delete, "_agy_cli_root", lambda: fake_root)
    monkeypatch.setattr(paths, "antigravity_dir", lambda: fake_root)
    return fake_root


@pytest.fixture
def cli(monkeypatch):
    """假的官方 CLI：``replies`` 里登记了哪个命令，哪个命令才算「已安装」。"""
    return _install_fake_cli(monkeypatch)


class _FakeCli:
    def __init__(self) -> None:
        self.calls: list[list[str]] = []
        self.envs: list[dict | None] = []
        self.replies: dict[str, object] = {}    # 命令名 → (退出码, 输出) 或 callable(argv, env)

    def which(self, name: str) -> str | None:
        return f"C:/fake-bin/{name}.exe" if name in self.replies else None

    def run(self, argv, *, env=None, timeout=0.0):
        self.calls.append(list(argv))
        self.envs.append(env)
        reply = self.replies[Path(argv[0]).stem]
        return reply(argv, env) if callable(reply) else reply


def _install_fake_cli(monkeypatch) -> _FakeCli:
    fake = _FakeCli()
    monkeypatch.setattr(delete, "_which", fake.which)
    monkeypatch.setattr(delete, "_run_official", fake.run)
    return fake


@pytest.fixture
def _hidden_tmp(tmp_path, monkeypatch):
    store = tmp_path / "tcer_hidden.json"
    monkeypatch.setattr(hidden_store, "_store_path", lambda: store)
    return store


def _cid(n: int) -> str:
    """合法的 conversation uuid（第 n 号）。"""
    return f"{n:08d}-0000-0000-0000-000000000000"


# --------------------------------------------------------------------------- #
# hidden_store
# --------------------------------------------------------------------------- #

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
# claude —— 单会话：JSONL + 子代理目录 + file-history + 旁路目录 + 空项目目录
# --------------------------------------------------------------------------- #

def _make_claude_session(root: Path, proj_hash: str, sid: str, *,
                         with_subagent: bool = True, with_history: bool = True,
                         cwd: str = "c:/proj") -> Path:
    proj = root / "projects" / proj_hash
    proj.mkdir(parents=True, exist_ok=True)
    main = proj / f"{sid}.jsonl"
    main.write_text(json.dumps({"type": "user", "cwd": cwd, "message": {"role": "user"}}) + "\n",
                    encoding="utf-8")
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


def _claude_ref(root: Path, proj_hash: str):
    from tcer.core.models import ProjectRef
    return ProjectRef(source="claude", key=proj_hash, display_name=proj_hash, cwd=None,
                      path=root / "projects" / proj_hash, config_root=root)


def test_delete_claude_session_full(tmp_path):
    root = tmp_path / ".claude"
    main = _make_claude_session(root, "c--proj", "sid-1")
    res = delete_session_identity(SessionIdentity(source="claude", key="sid-1", path=main))
    assert res.mode == "physical" and res.backend == "manual"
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


def test_delete_claude_session_scope_matches_official_purge(tmp_path):
    """单会话直接删除的范围 = 官方 purge 对单个会话的实测范围：file-history/<sid>、
    tasks/<sid>、debug/<sid>.txt 一并删；官方 purge 不动的 session-env/<sid> 与项目
    自动记忆 memory/ 也不动。"""
    root = tmp_path / ".claude"
    main = _make_claude_session(root, "c--proj", "sid-1")
    _make_claude_session(root, "c--proj", "sid-2")
    for rel in ("session-env/sid-1", "tasks/sid-1", "tasks/sid-2", "memory", "shell-snapshots/sid-1"):
        (root / rel).mkdir(parents=True)
    (root / "debug").mkdir()
    (root / "debug" / "sid-1.txt").write_text("log", encoding="utf-8")
    (root / "debug" / "sid-2.txt").write_text("log", encoding="utf-8")
    (root / "memory" / "MEMORY.md").write_text("记忆", encoding="utf-8")

    res = delete_session_identity(SessionIdentity(source="claude", key="sid-1", path=main))

    assert not (root / "file-history" / "sid-1").exists()
    assert not (root / "tasks" / "sid-1").exists()
    assert not (root / "debug" / "sid-1.txt").exists()
    assert (root / "tasks" / "sid-2").is_dir()          # 别的会话的不动
    assert (root / "debug" / "sid-2.txt").is_file()
    assert (root / "session-env" / "sid-1").is_dir()    # 官方 purge 不动 → 不动
    assert (root / "shell-snapshots" / "sid-1").is_dir()
    assert (root / "memory" / "MEMORY.md").is_file()    # 项目记忆属于项目，不属于某个会话
    assert not res.warnings


# --------------------------------------------------------------------------- #
# claude —— 项目级：官方 `claude purge`
# --------------------------------------------------------------------------- #

def _purge_deleting(proj_dir: Path):
    """假的 ``claude purge``：整个项目 hash 目录一起删（模拟官方效果）。"""
    def reply(argv, env):
        if proj_dir.is_dir():                 # 同一项目的第二条命令：目录已删
            shutil.rmtree(proj_dir)
        return 0, "Purge complete.\n"
    return reply


def test_delete_claude_project_uses_official_purge(tmp_path, monkeypatch, cli):
    """项目删除走一条 `claude purge -y <工作目录>`；TCER 自己的 CLAUDE_CONFIG_DIR 正好
    指向会话所在根时原样继承（与那边的 Claude Code 同一环境）。"""
    root = tmp_path / ".claude"
    monkeypatch.setenv("CLAUDE_CONFIG_DIR", str(root))      # TCER 与该根的 Claude Code 同一环境
    _make_claude_session(root, "c--proj", "sid-1", cwd="c:/proj")
    _make_claude_session(root, "c--proj", "sid-2", cwd="c:/proj")
    cli.replies["claude"] = _purge_deleting(root / "projects" / "c--proj")
    ref = _claude_ref(root, "c--proj")

    results, errors = delete.delete_project_sessions(ref)

    assert not errors
    assert len(cli.calls) == 1
    assert cli.calls[0][1:] == ["purge", "-y", "c:/proj"]
    assert cli.envs[0] is None                           # 继承 TCER 自己的环境
    assert len(results) == 1
    assert results[0].mode == "official" and results[0].backend == "official"
    assert results[0].rows == 2                      # 一条命令对应 2 个会话
    assert results[0].command == "claude purge -y c:/proj"
    assert not (root / "projects" / "c--proj" / "sid-1.jsonl").exists()


@pytest.mark.parametrize("current, root, expect", [
    (None, "default", None),          # 没带变量 + 默认根：原样继承
    (None, "proxy", "proxy"),         # 没带变量 + 自定义根：把变量指到该根
    ("proxy", "default", "stripped"),  # TCER 自己的变量指向别处 + 真正的默认根：去掉变量
    ("default", "default", None),     # 变量正好指向该根：原样继承
    ("proxy", "proxy", None),         # 同上（自定义根）
    ("default", "proxy", "proxy"),    # 变量指向默认根 + 自定义根：把变量指到自定义根
    (None, None, None),               # 定位不到根：原样继承
])
def test_claude_purge_env(tmp_path, monkeypatch, current, root, expect):
    """purge 子进程的 CLAUDE_CONFIG_DIR 必须和「产生这些会话的 Claude Code」一致：
    默认根 ~/.claude 的会话是不带变量启动时写的（配置在 ~/.claude.json），自定义根
    的会话是带变量启动时写的（配置在 <根>/.claude.json）。"""
    roots = {"default": tmp_path / "home" / ".claude", "proxy": tmp_path / ".claude-proxy"}
    monkeypatch.setattr(delete, "_claude_default_root", lambda: roots["default"])
    if current is None:
        monkeypatch.delenv("CLAUDE_CONFIG_DIR", raising=False)
    else:
        monkeypatch.setenv("CLAUDE_CONFIG_DIR", str(roots[current]))

    env = delete._claude_purge_env(roots[root] if root else None)

    if expect is None:
        assert env is None
    elif expect == "stripped":
        assert isinstance(env, dict) and "CLAUDE_CONFIG_DIR" not in env
        assert env.get("PATH") == os.environ.get("PATH")       # 其余环境原样带过去
    else:
        assert env["CLAUDE_CONFIG_DIR"] == str(roots[expect])


def test_delete_claude_project_default_root_strips_tcers_own_config_dir(tmp_path, monkeypatch, cli):
    """回归：TCER 自己带着 CLAUDE_CONFIG_DIR 启动（cc-switch 隔离终端 / 用户级环境变量）
    时删除 ~/.claude 里的项目。旧判定拿 paths._claude_dir() 当「默认根」，它跟着 TCER
    的环境走，于是 ~/.claude 被当成自定义根而被设上变量——purge 改写
    ~/.claude/.claude.json，真正的 ~/.claude.json 条目删不掉。"""
    default_root = tmp_path / "home" / ".claude"
    monkeypatch.setattr(delete, "_claude_default_root", lambda: default_root)
    monkeypatch.setenv("CLAUDE_CONFIG_DIR", str(tmp_path / ".claude-proxy"))
    _make_claude_session(default_root, "c--proj", "sid-1", cwd="c:/proj")
    cli.replies["claude"] = _purge_deleting(default_root / "projects" / "c--proj")
    ref = _claude_ref(default_root, "c--proj")

    results, errors = delete.delete_project_sessions(ref)

    assert not errors and results[0].mode == "official"
    assert isinstance(cli.envs[0], dict) and "CLAUDE_CONFIG_DIR" not in cli.envs[0]
    assert os.environ["CLAUDE_CONFIG_DIR"] == str(tmp_path / ".claude-proxy")   # 只改子进程环境


def test_delete_claude_project_purge_miss_wins_over_zero_exit(tmp_path, cli):
    """官方命令报「没有该项目数据」时不看退出码：没命中就不算「已删除」。
    （2.1.353 未命中时退出码是 1；这里防的是将来版本改成 0。）"""
    root = tmp_path / ".claude"
    _make_claude_session(root, "c--proj", "sid-1", cwd="c:/moved-away")
    cli.replies["claude"] = (0, "No Claude Code project data found for c:\\moved-away "
                               "under C:\\Users\\x\\.claude.\n")

    results, errors = delete.delete_project_sessions(_claude_ref(root, "c--proj"))

    assert not errors
    assert results[0].mode == "physical" and "没有找到该路径的项目数据" in results[0].reason
    assert not (root / "projects" / "c--proj").exists()


def test_delete_claude_project_unpassable_path_with_cmd_shim(tmp_path, monkeypatch, cli):
    """claude 是 npm 的 .cmd 垫片、项目路径含 %：引号挡不住 %变量% 展开，没法安全传给
    cmd.exe → 不执行官方命令，直接删并写明原因；确认框也不把它算成官方命令。"""
    exe = tmp_path / "npm" / "claude.cmd"
    exe.parent.mkdir()
    exe.write_text("@echo off\r\n", encoding="ascii")
    monkeypatch.setattr(delete, "_which", lambda n: str(exe) if n == "claude" else None)
    root = tmp_path / ".claude"
    main = _make_claude_session(root, "c--proj", "sid-1", cwd="c:/100%/done")
    ref = _claude_ref(root, "c--proj")
    idents = session_identities(ref)

    assert delete.project_official_commands(ref, idents) == []
    assert delete.effective_modes(idents, ref) == ["physical"]
    results, errors = delete.delete_project_sessions(ref)

    assert not errors and not cli.calls
    assert results[0].mode == "physical" and results[0].backend == "manual"
    assert "%" in results[0].reason and "已由 TCER 直接删除" in results[0].reason
    assert not main.exists()


@pytest.mark.skipif(sys.platform != "win32", reason="cmd.exe 垫片只在 Windows 上")
def test_run_official_quotes_args_for_cmd_shims(tmp_path):
    """npm 垫片由 cmd.exe 再解析一遍：参数含 & | < > ^ ( ) 时整体加引号后经 cmd /s /c
    传入，否则 D:\\R&D\\tool 会被切成 D:\\R 和另一条命令。垫片放在带空格和括号的
    路径下；用 python 回显它实际收到的 argv（与垫片后面的 node 同一套解析规则）。"""
    shim = tmp_path / "Program Files (x86)" / "npm" / "claude.cmd"
    shim.parent.mkdir(parents=True)
    shim.write_text('@ECHO off\r\n"%s" -c "import sys,json;print(json.dumps(sys.argv[1:]))" %%*\r\n'
                    % sys.executable, encoding="ascii")
    for args in (["purge", "-y", r"D:\R&D\tool"],
                 ["purge", "-y", r"C:\work\a b\tool (x)\y"],
                 ["purge", "-y", r"D:\proj \\"],
                 ["delete", "--force", "87654321-4321-4321-4321-cba987654321"]):
        code, out = delete._run_official([str(shim), *args])
        assert code == 0 and json.loads(out.strip()) == args, args

    # 原生可执行文件不走垫片那条路：参数原样送达，% 也不受限
    code, out = delete._run_official(
        [sys.executable, "-c", "import sys,json;print(json.dumps(sys.argv[1:]))", "c:/100%/x"])
    assert code == 0 and json.loads(out.strip()) == ["c:/100%/x"]


@pytest.mark.skipif(sys.platform != "win32", reason="cmd.exe 垫片只在 Windows 上")
def test_run_official_refuses_what_cmd_shims_cannot_carry(tmp_path):
    """垫片 + 参数里的 % / 引号 / 换行：引号挡不住，干脆不执行（抛错），由调用方回退。"""
    shim = tmp_path / "npm" / "claude.cmd"
    shim.parent.mkdir()
    shim.write_text('@ECHO off\r\necho RAN\r\n', encoding="ascii")
    for bad in ("c:/100%/done", 'c:/a"b', "c:/a\nb"):
        with pytest.raises(RuntimeError, match="没法安全传给 cmd.exe"):
            delete._run_official([str(shim), "purge", "-y", bad])


def test_delete_claude_project_custom_root_points_cli_at_that_root(tmp_path, monkeypatch, cli):
    """会话在自定义配置根（cc-switch 的 .claude-proxy 等）：用 CLAUDE_CONFIG_DIR 把
    官方命令指到该根——那正是该根下 Claude Code 自己的启动方式。"""
    monkeypatch.delenv("CLAUDE_CONFIG_DIR", raising=False)
    root = tmp_path / ".claude-proxy"
    _make_claude_session(root, "c--proj", "sid-1", cwd="c:/proj")
    cli.replies["claude"] = _purge_deleting(root / "projects" / "c--proj")

    results, errors = delete.delete_project_sessions(_claude_ref(root, "c--proj"))

    assert not errors and len(cli.calls) == 1
    assert cli.envs[0]["CLAUDE_CONFIG_DIR"] == str(root)
    assert os.environ.get("CLAUDE_CONFIG_DIR") is None    # 只改子进程环境
    assert results[0].mode == "official"


def test_delete_claude_project_purge_runs_per_recorded_cwd(tmp_path, cli):
    """一个项目卡下会话记录的工作目录不同 → 每个工作目录各一条 purge；
    ``C:\\X`` 与 ``c:\\x`` 是两个 hash 目录，不能按大小写合并成一条。"""
    root = tmp_path / ".claude"
    _make_claude_session(root, "c--proj", "sid-1", cwd="C:\\Proj")
    _make_claude_session(root, "c--proj", "sid-2", cwd="c:\\proj")
    _make_claude_session(root, "c--proj", "sid-3", cwd="C:\\Proj")
    cli.replies["claude"] = _purge_deleting(root / "projects" / "c--proj")

    results, errors = delete.delete_project_sessions(_claude_ref(root, "c--proj"))

    assert not errors
    assert [c[3] for c in cli.calls] == ["C:\\Proj", "c:\\proj"]
    assert sorted(r.rows for r in results) == [1, 2]


def test_delete_claude_project_without_cli_falls_back_to_manual(tmp_path):
    """本机没有 claude：逐会话直接删除，结果如实标注 backend="manual"。"""
    root = tmp_path / ".claude"
    _make_claude_session(root, "c--proj", "sid-1")
    _make_claude_session(root, "c--proj", "sid-2")

    results, errors = delete.delete_project_sessions(_claude_ref(root, "c--proj"))

    assert not errors
    assert [r.mode for r in results] == ["physical", "physical"]
    assert all(r.backend == "manual" for r in results)
    assert not (root / "projects" / "c--proj").exists()


def test_delete_claude_project_purge_miss_falls_back_to_manual(tmp_path, cli):
    """官方命令报「没有该项目数据」（路径与 hash 目录对不上）→ 这组会话直接删并注明。"""
    root = tmp_path / ".claude"
    _make_claude_session(root, "c--proj", "sid-1", cwd="c:/moved-away")
    cli.replies["claude"] = (1, "No Claude Code project data found for c:\\moved-away "
                               "under C:\\Users\\x\\.claude.\n")

    results, errors = delete.delete_project_sessions(_claude_ref(root, "c--proj"))

    assert not errors
    assert len(results) == 1
    assert results[0].mode == "physical" and results[0].backend == "manual"
    assert "直接删除" in results[0].reason
    assert not (root / "projects" / "c--proj").exists()


def test_delete_claude_project_purge_unknown_subcommand_falls_back(tmp_path, cli):
    """版本过旧没有 purge 子命令：整体回退逐会话直接删除。"""
    root = tmp_path / ".claude"
    _make_claude_session(root, "c--proj", "sid-1", cwd="c:/a")
    _make_claude_session(root, "c--proj", "sid-2", cwd="c:/b")
    cli.replies["claude"] = (1, "error: unknown command 'purge'\n")

    results, errors = delete.delete_project_sessions(_claude_ref(root, "c--proj"))

    assert not errors
    assert len(cli.calls) == 1                   # 第一条就暴露，后续不再尝试
    assert [r.mode for r in results] == ["physical", "physical"]
    assert all(r.backend == "manual" for r in results)
    assert not (root / "projects" / "c--proj").exists()


def test_delete_claude_project_purge_failure_is_not_retried(tmp_path, cli):
    """官方命令执行失败：不回退（可能已部分删除），如实报错，剩下的会话原样保留。"""
    root = tmp_path / ".claude"
    _make_claude_session(root, "c--proj", "sid-1", cwd="c:/a")
    _make_claude_session(root, "c--proj", "sid-2", cwd="c:/b")
    cli.replies["claude"] = (1, "Error: EBUSY: resource busy\n")

    results, errors = delete.delete_project_sessions(_claude_ref(root, "c--proj"))

    assert results == []
    assert len(errors) == 2 and all(cwd == "c:/a" or cwd == "c:/b" for cwd, _ in errors)
    assert all(isinstance(e, RuntimeError) and "claude purge 失败" in str(e) for _, e in errors)
    assert (root / "projects" / "c--proj" / "sid-1.jsonl").exists()
    assert (root / "projects" / "c--proj" / "sid-2.jsonl").exists()


def test_delete_claude_project_without_recorded_cwd_falls_back(tmp_path, cli):
    """会话读不出工作目录 → 官方命令无从定位，这些会话直接删。"""
    root = tmp_path / ".claude"
    main = _make_claude_session(root, "c--proj", "sid-1")
    main.write_text('{"type":"user","message":{"role":"user"}}\n', encoding="utf-8")
    cli.replies["claude"] = _purge_deleting(root / "projects" / "c--proj")

    results, errors = delete.delete_project_sessions(_claude_ref(root, "c--proj"))

    assert not errors and not cli.calls
    assert [r.mode for r in results] == ["physical"]
    assert not main.exists()


def test_project_official_commands(tmp_path, cli):
    """确认框用的命令清单只做静态判断：不运行命令；读不出工作目录的会话不出命令。"""
    root = tmp_path / ".claude"
    _make_claude_session(root, "c--proj", "sid-1", cwd="c:/proj")
    _make_claude_session(root, "c--proj", "sid-2", cwd="c:/proj")
    main3 = _make_claude_session(root, "c--proj", "sid-3", cwd="d:/other")
    main3.write_text('{"type":"user","message":{"role":"user"}}\n', encoding="utf-8")
    ref = _claude_ref(root, "c--proj")
    idents = session_identities(ref)

    assert delete.project_official_commands(ref, idents) == []        # 本机没有 claude
    cli.replies["claude"] = (0, "")
    assert delete.project_official_commands(ref, idents) == ["claude purge -y c:/proj"]
    from tcer.core.models import ProjectRef
    codex_ref = ProjectRef(source="codex", key="k", display_name="k", cwd="c:/proj")
    assert delete.project_official_commands(codex_ref, idents) == []  # 其它源没有项目级命令
    assert not cli.calls


# --------------------------------------------------------------------------- #
# omp/pi —— JSONL + 同名子目录 + history.db 行
# --------------------------------------------------------------------------- #

def _make_omp_session(base: Path, stem: str, *, with_sub: bool = True,
                      session_id: str | None = None) -> Path:
    base.mkdir(parents=True, exist_ok=True)
    main = base / f"{stem}.jsonl"
    main.write_text(json.dumps({"type": "session", "id": session_id or "x"}) + "\n",
                    encoding="utf-8")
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
    assert res.mode == "physical" and res.backend == "manual"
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


def test_delete_omp_purges_history_rows(tmp_path):
    """与 omp 官方删除同一范围：history.db 里该会话（含子代理）的输入历史、标题、摘要。"""
    base = tmp_path / "sessions" / "--C--proj--"
    main_sid, sub_sid, other_sid = _cid(1), _cid(2), _cid(3)
    stem = f"2026-01-01T00-00-00-000Z_{main_sid}"
    main = _make_omp_session(base, stem)
    (base / stem / f"2026-01-01T00-00-01-000Z_{sub_sid}.jsonl").write_text("{}\n", encoding="utf-8")
    other_stem = f"2026-01-02T00-00-00-000Z_{other_sid}"
    _make_omp_session(base, other_stem, with_sub=False)
    db = tmp_path / "history.db"               # agent 目录 = sessions/<enc> 的上两级
    con = sqlite3.connect(db)
    con.executescript(
        """
        create table history (id integer primary key, prompt text, session_id text);
        create table session_titles (session_id text primary key, title text);
        create table session_recaps (id integer primary key, session_id text, recap text);
        """
    )
    for sid in (main_sid, sub_sid, other_sid):
        con.execute("insert into history (prompt, session_id) values (?,?)", (f"p-{sid}", sid))
        con.execute("insert into session_titles values (?,?)", (sid, f"t-{sid}"))
        con.execute("insert into session_recaps (session_id, recap) values (?,?)", (sid, "r"))
    con.commit()
    con.close()

    res = delete_session_identity(SessionIdentity(source="omp", key=main_sid, path=main))

    con = sqlite3.connect(db)
    remaining = {r[0] for r in con.execute("select session_id from history")}
    assert remaining == {other_sid}
    assert {r[0] for r in con.execute("select session_id from session_titles")} == {other_sid}
    assert {r[0] for r in con.execute("select session_id from session_recaps")} == {other_sid}
    con.close()
    assert res.rows == 6 and not res.warnings


def test_delete_omp_without_history_db_is_fine(tmp_path):
    base = tmp_path / "sessions" / "--C--proj--"
    stem = "2026-01-01T00-00-00-000Z_abc123"
    main = _make_omp_session(base, stem, with_sub=False)
    res = delete_session_identity(SessionIdentity(source="omp", key=stem, path=main))
    assert res.rows == 0 and not res.warnings


# --------------------------------------------------------------------------- #
# codex —— 官方 `codex delete`（回退：线程族快照 + 子线程 + session_index 清扫）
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


def _codex_home(tmp_path, monkeypatch) -> Path:
    monkeypatch.setenv("CODEX_HOME", str(tmp_path))
    return tmp_path / "sessions"


def test_delete_codex_thread_family_fallback_without_cli(tmp_path, monkeypatch):
    """本机没有 codex：直接删线程族（全部累积快照 + 后代子线程）并清扫 session_index。"""
    base = _codex_home(tmp_path, monkeypatch)
    f1 = _make_codex_rollout(base, "t1", "tid-main")
    f2 = _make_codex_rollout(base, "t2", "tid-main")
    f3 = _make_codex_rollout(base, "t3", "tid-child", parent="tid-main")
    other = _make_codex_rollout(base, "t4", "tid-other")
    idx = tmp_path / "session_index.jsonl"
    idx.write_text(
        "\n".join(json.dumps({"id": t, "thread_name": t})
                  for t in ("tid-main", "tid-child", "tid-other")) + "\n",
        encoding="utf-8")

    res = delete_session_identity(SessionIdentity(source="codex", key="tid-main", path=f2))

    assert res.mode == "physical" and res.backend == "manual"
    assert res.children == 1
    for f in (f1, f2, f3):
        assert not f.exists(), f
    assert other.exists()                       # 无关线程保留
    remaining = idx.read_text(encoding="utf-8")
    assert "tid-main" not in remaining
    assert "tid-child" not in remaining
    assert "tid-other" in remaining


def test_delete_codex_missing_thread(tmp_path, monkeypatch):
    _codex_home(tmp_path, monkeypatch)
    f = _make_codex_rollout(tmp_path / "sessions", "t1", "tid-x")
    with pytest.raises(FileNotFoundError):
        delete_session_identity(SessionIdentity(source="codex", key="tid-gone", path=f))


def test_delete_codex_uses_official_delete(tmp_path, monkeypatch, cli):
    """有 codex：走官方 `codex delete --force <uuid>`，不自己动 rollout 文件。"""
    base = _codex_home(tmp_path, monkeypatch)
    tid = _cid(7)
    f1 = _make_codex_rollout(base, "t1", tid)
    f2 = _make_codex_rollout(base, "t2", tid)
    cli.replies["codex"] = (0, "Session deleted.\n")

    res = delete_session_identity(SessionIdentity(source="codex", key=tid, path=f2))

    assert cli.calls == [["C:/fake-bin/codex.exe", "delete", "--force", tid]]
    assert res.mode == "official" and res.backend == "official"
    assert res.command == f"codex delete --force {tid}"
    # 官方命令是假桩：TCER 不得再自行删除任何文件
    assert f1.exists() and f2.exists()


def test_delete_codex_official_resolves_uuid_from_rollout_head(tmp_path, monkeypatch, cli):
    """身份 key 不是 UUID 时从 rollout 头行取线程 id。"""
    base = _codex_home(tmp_path, monkeypatch)
    tid = _cid(8)
    f = _make_codex_rollout(base, "t1", tid)
    cli.replies["codex"] = (0, "")

    res = delete_session_identity(SessionIdentity(source="codex", key="", path=f))

    assert cli.calls[0][-1] == tid and res.key == tid and res.mode == "official"


def test_delete_codex_official_unknown_subcommand_falls_back(tmp_path, monkeypatch, cli):
    """版本过旧没有 delete 子命令：回退直接删除。"""
    base = _codex_home(tmp_path, monkeypatch)
    tid = _cid(9)
    f = _make_codex_rollout(base, "t1", tid)
    cli.replies["codex"] = (1, "error: unrecognized subcommand 'delete'\n")

    res = delete_session_identity(SessionIdentity(source="codex", key=tid, path=f))

    assert not f.exists()
    assert res.mode == "physical" and res.backend == "manual"
    assert "没有 delete 子命令" in res.reason and "已由 TCER 直接删除" in res.reason


def test_delete_codex_official_failure_explains_why_no_fallback(tmp_path, monkeypatch, cli):
    """官方命令失败：错误里说清 Codex 回了什么、以及 TCER 为什么不直接删文件。"""
    base = _codex_home(tmp_path, monkeypatch)
    tid = _cid(14)
    f = _make_codex_rollout(base, "t1", tid)
    cli.replies["codex"] = (1, "Error: failed to delete session\n")

    with pytest.raises(RuntimeError, match="failed to delete session") as e:
        delete_session_identity(SessionIdentity(source="codex", key=tid, path=f))
    assert "不会绕过 Codex 直接删" in str(e.value)
    assert f.exists()


def test_official_unavailable_reason_distinguishes_missing_cli_from_non_uuid(tmp_path, monkeypatch, cli):
    """回退原因要如实：装了 codex 但线程 id 不是 UUID 时，不能说成「本机没有 codex」。"""
    S = SessionIdentity
    legacy = S(source="codex", key="tid-legacy", path=None)
    assert delete.official_unavailable_reason(legacy) == "本机没有可用的 codex delete 命令（未安装或版本过旧）"
    cli.replies["codex"] = (0, "")
    assert "不是 UUID" in delete.official_unavailable_reason(legacy)
    assert delete.official_unavailable_reason(S(source="codex", key=_cid(1))) == ""    # 有官方命令
    assert delete.official_unavailable_reason(S(source="claude", key="x")) == ""       # 本就不走官方命令
    assert delete.official_unavailable_reason(S(source="antigravity", key="x")) == ""  # 不支持：另有说明
    cli_db = delete._agy_cli_root() / "conversations" / "x.db"
    assert delete.official_unavailable_reason(S(source="antigravity", key="x", path=cli_db)) \
        == "本机没有可用的 agy 命令"

    base = _codex_home(tmp_path, monkeypatch)
    f = _make_codex_rollout(base, "t1", "tid-legacy")
    res = delete_session_identity(S(source="codex", key="tid-legacy", path=f))
    assert res.mode == "physical"
    assert "不是 UUID" in res.reason and "没有可用的 codex delete" not in res.reason


def test_delete_codex_official_failure_is_not_retried(tmp_path, monkeypatch, cli):
    """官方命令失败：不回退、不自己删文件，原样抛错。"""
    base = _codex_home(tmp_path, monkeypatch)
    tid = _cid(10)
    f = _make_codex_rollout(base, "t1", tid)
    cli.replies["codex"] = (1, "Error: failed to delete session\n")

    with pytest.raises(RuntimeError, match="codex delete 失败"):
        delete_session_identity(SessionIdentity(source="codex", key=tid, path=f))
    assert f.exists()


def test_delete_codex_non_uuid_thread_without_cli(tmp_path, monkeypatch):
    """非 UUID 线程 id：官方 `--force` 不接受，本机就算装了 codex 也只能直接删。"""
    base = _codex_home(tmp_path, monkeypatch)
    f = _make_codex_rollout(base, "t1", "tid-legacy")

    res = delete_session_identity(SessionIdentity(source="codex", key="tid-legacy", path=f))

    assert not f.exists() and res.mode == "physical"


def test_official_command_is_static(tmp_path, monkeypatch, cli):
    """official_command 只做静态判断：没有对应 CLI / 线程 id 不是 UUID → 空串。"""
    ident = SessionIdentity(source="codex", key=_cid(11), path=Path("x.jsonl"))
    assert delete.official_command(ident) == ""            # cli 里没登记 codex
    cli.replies["codex"] = (0, "")
    assert delete.official_command(ident) == f"codex delete --force {_cid(11)}"
    assert delete.official_command(SessionIdentity(source="codex", key="not-a-uuid")) == ""
    for src in ("claude", "omp", "pi", "opencode", "devin", "t3"):
        assert delete.official_command(SessionIdentity(source=src, key="x")) == ""
    assert not cli.calls


def test_effective_modes_follow_available_cli(tmp_path, monkeypatch, cli):
    """确认框的去向统计必须与实际执行一致：名义 official 但本机没有命令的算直接
    删除；Claude 项目里能由 purge 处理的会话，传了项目 ref 才算官方命令。"""
    S = SessionIdentity
    root = tmp_path / ".claude"
    _make_claude_session(root, "c--proj", "sid-1", cwd="c:/proj")
    rollout = _make_codex_rollout(_codex_home(tmp_path, monkeypatch), "t1", _cid(30))
    app_db = _make_agy_conversation(tmp_path / ".gemini" / "antigravity", _cid(31))
    ref = _claude_ref(root, "c--proj")
    batch = [
        S(source="claude", key="sid-1", path=root / "projects" / "c--proj" / "sid-1.jsonl"),
        S(source="codex", key=_cid(30), path=rollout),
        S(source="antigravity", key=_cid(31), path=app_db),     # 桌面 App 根
        S(source="t3", key="th"),
    ]

    def modes(**kw):
        return delete.effective_modes(batch, **kw)

    assert modes() == ["physical", "physical", "unsupported", "hidden"]
    cli.replies["codex"] = (0, "")
    assert modes() == ["physical", "official", "unsupported", "hidden"]
    cli.replies["claude"] = (0, "")
    assert modes() == ["physical", "official", "unsupported", "hidden"]
    assert modes(ref=ref) == ["official", "official", "unsupported", "hidden"]
    assert not cli.calls                       # 只做静态判断，不运行命令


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
    assert res.mode == "physical" and res.backend == "manual"
    assert res.children == 2                    # child + grand
    con = sqlite3.connect(db)
    for tbl in ("session", "message", "part", "event", "event_sequence", "todo", "session_share"):
        n = con.execute(f"select count(*) from {tbl}").fetchone()[0]
        assert n == 1, f"{tbl} 应只剩 ses-other 的行，实际 {n}"
    # 明确核验：删的是族内三会话，留下的是 other
    remaining = {r[0] for r in con.execute("select id from session")}
    assert remaining == {"ses-other"}
    ev = {r[0] for r in con.execute("select aggregate_id from event")}
    assert ev == {"ses-other"}
    con.close()


# --------------------------------------------------------------------------- #
# antigravity —— CLI 根：官方 `agy conversations clean`；其余根：不支持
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


def _agy_removed(root: Path, cid: str) -> bool:
    return not (root / "conversations" / f"{cid}.db").exists()


def test_delete_antigravity_cli_root_uses_official_clean(tmp_path, monkeypatch, cli):
    """CLI 根的两个会话合并成一条官方命令；官方规则保留会话产物（brain/）。"""
    cli_root = delete._agy_cli_root()
    a, b = _cid(1), _cid(2)
    db_a = _make_agy_conversation(cli_root, a)
    db_b = _make_agy_conversation(cli_root, b)
    cli.replies["agy"] = _clean_deleting(cli_root)
    monkeypatch.setattr(paths, "antigravity_roots", lambda: [cli_root])

    results, errors = delete.delete_sessions([
        SessionIdentity(source="antigravity", key=a, path=db_a),
        SessionIdentity(source="antigravity", key=b, path=db_b),
    ])

    assert not errors
    assert len(cli.calls) == 1
    assert cli.calls[0][1:] == ["conversations", "clean", "--yes", a, b]
    assert [r.mode for r in results] == ["official", "official"]
    assert all(r.backend == "official" for r in results)
    assert results[0].command == f"agy conversations clean --yes {a} {b}"
    assert _agy_removed(cli_root, a) and _agy_removed(cli_root, b)
    assert (cli_root / "brain" / a / "plan.md").is_file()     # 官方保留产物


def _clean_deleting(cli_root: Path):
    """假的 ``agy conversations clean``：只删命令行里列出的会话库。"""
    def reply(argv, env):
        for cid in argv[4:]:
            (cli_root / "conversations" / f"{cid}.db").unlink()
        return 0, f"Deleted {len(argv) - 4} conversation(s), reclaimed 1.0 MB.\n"
    return reply


def test_delete_antigravity_official_not_found_falls_back(tmp_path, monkeypatch, cli):
    """agy 索引里没有的会话（孤儿会话库文件）：官方命令拒绝整批执行 →
    剔除后重试一轮，未找到的由 TCER 直接删。"""
    cli_root = delete._agy_cli_root()
    a, b = _cid(3), _cid(4)
    db_a = _make_agy_conversation(cli_root, a)
    db_b = _make_agy_conversation(cli_root, b)
    clean = _clean_deleting(cli_root)

    def reply(argv, env):
        if b in argv:
            return 1, f'Error: conversation "{b}" not found\n'
        return clean(argv, env)
    cli.replies["agy"] = reply
    monkeypatch.setattr(paths, "antigravity_roots", lambda: [cli_root])

    results, errors = delete.delete_sessions([
        SessionIdentity(source="antigravity", key=a, path=db_a),
        SessionIdentity(source="antigravity", key=b, path=db_b),
    ])

    assert not errors
    assert [c[4:] for c in cli.calls] == [[a, b], [a]]
    by_key = {r.key: r for r in results}
    assert by_key[a].mode == "official"
    assert by_key[b].mode == "physical" and by_key[b].backend == "manual"
    assert "索引里没有" in by_key[b].reason                # 回退原因如实写明
    assert _agy_removed(cli_root, a) and _agy_removed(cli_root, b)


def test_delete_antigravity_official_batches_and_never_drops(tmp_path, monkeypatch, cli):
    """会话很多时分批执行；多批里各自出现「未找到」时每个身份都有归宿——既不丢、
    也不重复（旧实现循环只跑两轮，第二轮再遇到未找到就会把剩余身份静默漏掉）。"""
    cli_root = delete._agy_cli_root()
    n = delete._AGY_BATCH + 5
    idents = [SessionIdentity(source="antigravity", key=_cid(i),
                              path=cli_root / "conversations" / f"{_cid(i)}.db")
              for i in range(1, n + 1)]
    # 第 1、202 个：agy 索引里没有（官方命令报未找到）→ 回退直接删除；其余走官方命令
    orphans = {_cid(1), _cid(n - 3)}
    for cid in orphans:                      # 回退路径要有库文件可删
        _make_agy_conversation(cli_root, cid)
    calls: list[list[str]] = []

    def reply(argv, env):
        ids = argv[4:]
        calls.append(list(ids))
        bad = [x for x in ids if x in orphans]
        if bad:
            return 1, "".join(f'Error: conversation "{x}" not found\n' for x in bad)
        for cid in ids:
            (cli_root / "conversations" / f"{cid}.db").unlink(missing_ok=True)
        return 0, f"Deleted {len(ids)} conversation(s), reclaimed 1 MB.\n"
    cli.replies["agy"] = reply
    monkeypatch.setattr(paths, "antigravity_roots", lambda: [cli_root])

    results, errors = delete.delete_sessions(idents)

    assert not errors
    assert len(results) == n and len({r.key for r in results}) == n      # 不丢、不重
    # 第 1 批（200 个）被未找到拦下 → 摘掉 1 个、从队列补 1 个重排成满批 200 个；
    # 最后 4 个（含另一个未找到）同样摘掉后重排 3 个
    assert [len(c) for c in calls] == [200, 200, 4, 3]
    # 成功的两条命令恰好覆盖除两个孤儿之外的全部身份
    assert sum(len(c) for c in calls if not (set(c) & orphans)) == n - 2
    by_key = {r.key: r for r in results}
    assert by_key[_cid(1)].mode == "physical" and by_key[_cid(n - 3)].mode == "physical"
    assert all(_agy_removed(cli_root, c) for c in orphans)
    assert sum(1 for r in results if r.mode == "official") == n - 2


def test_delete_antigravity_official_requeue_is_bounded(tmp_path, monkeypatch, cli):
    """agy 每轮只报一个新的「未找到」（索引持续变化）：被报的逐个回退直接删；一直
    陪着别人重排的那个到上限后如实报错、文件保留，不会无休止重试。"""
    cli_root = delete._agy_cli_root()
    keys = [_cid(i) for i in range(40, 45)]                  # a b c d e
    dbs = {x: _make_agy_conversation(cli_root, x) for x in keys}
    gone = keys[:-1]                                        # a b c d 依次被报未找到

    def reply(argv, env):
        ids = argv[4:]
        nxt = [x for x in gone if x in ids][0]
        return 1, f'Error: conversation "{nxt}" not found\n'
    cli.replies["agy"] = reply
    monkeypatch.setattr(paths, "antigravity_roots", lambda: [cli_root])

    results, errors = delete.delete_sessions(
        [SessionIdentity(source="antigravity", key=x, path=dbs[x]) for x in keys])

    assert [c[4:] for c in cli.calls] == [keys, keys[1:], keys[2:], keys[3:]]
    by_key = {r.key: r for r in results}
    assert all(by_key[x].mode == "physical" for x in gone)   # 被报未找到的：直接删
    assert len(errors) == 1 and errors[0][0] == keys[-1][:8]  # e 陪重排到上限：报错
    assert dbs[keys[-1]].exists() and all(not dbs[x].exists() for x in gone)


def test_delete_antigravity_official_foreign_missing_ids_do_not_loop(tmp_path, monkeypatch, cli):
    """agy 报的未找到一个都不在本批（输出对不上号）：重排不会有进展，直接报错。"""
    cli_root = delete._agy_cli_root()
    dbs = {x: _make_agy_conversation(cli_root, x) for x in (_cid(46), _cid(47))}
    cli.replies["agy"] = (1, f'Error: conversation "{_cid(99)}" not found\n')
    monkeypatch.setattr(paths, "antigravity_roots", lambda: [cli_root])

    results, errors = delete.delete_sessions(
        [SessionIdentity(source="antigravity", key=x, path=dbs[x]) for x in dbs])

    assert len(cli.calls) == 1 and not results and len(errors) == 1
    assert all(p.exists() for p in dbs.values())


def test_delete_antigravity_official_later_batch_failure_keeps_earlier_results(tmp_path, monkeypatch, cli):
    """第 2 批失败：第 1 批已删的仍在汇报里，失败只标第 2 批，第 3 批照常执行。
    （旧实现把整批结果丢掉、错误标签带上全部会话，界面显示「0 个 · 1 个失败」。）"""
    cli_root = delete._agy_cli_root()
    monkeypatch.setattr(delete, "_AGY_BATCH", 2)
    keys = [_cid(i) for i in range(50, 55)]                  # 批 1: 50 51 / 批 2: 52 53 / 批 3: 54
    dbs = {x: _make_agy_conversation(cli_root, x) for x in keys}

    def reply(argv, env):
        ids = argv[4:]
        if argv[4] == keys[2]:
            return 1, "Error: device busy\n"
        for x in ids:
            dbs[x].unlink()
        return 0, f"Deleted {len(ids)} conversation(s), reclaimed 1 MB.\n"
    cli.replies["agy"] = reply
    monkeypatch.setattr(paths, "antigravity_roots", lambda: [cli_root])

    results, errors = delete.delete_sessions(
        [SessionIdentity(source="antigravity", key=x, path=dbs[x]) for x in keys])

    assert [c[4:] for c in cli.calls] == [keys[:2], keys[2:4], keys[4:]]
    assert [r.key for r in results] == [keys[0], keys[1], keys[4]]
    assert all(r.mode == "official" for r in results)
    assert len(errors) == 1 and errors[0][0] == "、".join(x[:8] for x in keys[2:4])
    assert isinstance(errors[0][1], RuntimeError)
    assert all(dbs[x].exists() for x in keys[2:4])          # 失败的那批不回退：文件原样保留


def test_delete_antigravity_official_unpassable_batch_does_not_abort_the_rest(tmp_path, monkeypatch, cli):
    """某一批的命令行没法安全执行（``_run_official`` 抛 RuntimeError）：只标这一批失败，
    后面的批照常执行——已删成功的不能因为异常就从汇报里消失。"""
    cli_root = delete._agy_cli_root()
    monkeypatch.setattr(delete, "_AGY_BATCH", 1)
    keys = [_cid(i) for i in range(70, 73)]
    dbs = {x: _make_agy_conversation(cli_root, x) for x in keys}

    def reply(argv, env):
        if argv[4] == keys[1]:
            raise RuntimeError("无法执行官方命令：agy 是 npm 的 .cmd 垫片，参数里的 % 或引号没法安全传给 cmd.exe")
        dbs[argv[4]].unlink()
        return 0, "Deleted 1 conversation(s), reclaimed 1 MB.\n"
    cli.replies["agy"] = reply
    monkeypatch.setattr(paths, "antigravity_roots", lambda: [cli_root])

    results, errors = delete.delete_sessions(
        [SessionIdentity(source="antigravity", key=x, path=dbs[x]) for x in keys])

    assert [r.key for r in results] == [keys[0], keys[2]]
    assert all(r.mode == "official" for r in results)
    assert len(errors) == 1 and errors[0][0] == keys[1][:8] and isinstance(errors[0][1], RuntimeError)
    assert dbs[keys[1]].exists() and not dbs[keys[0]].exists() and not dbs[keys[2]].exists()


@pytest.mark.parametrize("exc", [subprocess.TimeoutExpired(["agy"], 300), OSError("[WinError 2] 系统找不到指定的文件")],
                         ids=["卡到超时", "起不来"])
def test_delete_antigravity_official_spawn_failure_reports_the_rest(tmp_path, monkeypatch, cli, exc):
    """官方命令起不来 / 卡到超时：同一个可执行文件，后面的批不会有别的结局——这一批和
    没跑到的都如实记为失败并停下（标签压缩成「前三个…等 N 个」），已删成功的批次照常带回。
    （旧实现整轮异常退出：已删的从汇报里消失，没跑到的连失败都不算。）"""
    cli_root = delete._agy_cli_root()
    monkeypatch.setattr(delete, "_AGY_BATCH", 2)
    keys = [_cid(i) for i in range(80, 86)]                  # 批 1: 80 81 / 批 2: 82 83 / 批 3: 84 85
    dbs = {x: _make_agy_conversation(cli_root, x) for x in keys}

    def reply(argv, env):
        if keys[2] in argv:
            raise exc
        for x in argv[4:]:
            dbs[x].unlink()
        return 0, "Deleted 2 conversation(s), reclaimed 1 MB.\n"
    cli.replies["agy"] = reply
    monkeypatch.setattr(paths, "antigravity_roots", lambda: [cli_root])

    results, errors = delete.delete_sessions(
        [SessionIdentity(source="antigravity", key=x, path=dbs[x]) for x in keys])

    assert [c[4:] for c in cli.calls] == [keys[:2], keys[2:4]]       # 第 3 批没有再跑
    assert [r.key for r in results] == keys[:2] and all(r.mode == "official" for r in results)
    assert len(errors) == 1 and errors[0][1] is exc
    assert errors[0][0] == f"{keys[2][:8]}、{keys[3][:8]}、{keys[4][:8]} 等 4 个"
    assert all(dbs[x].exists() for x in keys[2:])                    # 没删的就是没删：文件原样保留
    assert all(not dbs[x].exists() for x in keys[:2])


def test_delete_antigravity_official_unknown_subcommand_after_success(tmp_path, monkeypatch, cli):
    """理论上到不了（同一个可执行文件）：第 2 批才说没有这个子命令——已删成功的
    保留，后面的报错，不把已删的会话再送去直接删除。"""
    cli_root = delete._agy_cli_root()
    monkeypatch.setattr(delete, "_AGY_BATCH", 1)
    keys = [_cid(i) for i in range(60, 63)]
    dbs = {x: _make_agy_conversation(cli_root, x) for x in keys}
    cli.replies["agy"] = (lambda argv, env: (0, "Deleted 1 conversation(s), reclaimed 1 MB.\n")
                          if argv[4] == keys[0] else (1, 'Error: unknown command "conversations"\n'))
    monkeypatch.setattr(paths, "antigravity_roots", lambda: [cli_root])

    results, errors = delete.delete_sessions(
        [SessionIdentity(source="antigravity", key=x, path=dbs[x]) for x in keys])

    assert [r.key for r in results] == keys[:1] and results[0].mode == "official"
    assert len(errors) == 1 and errors[0][0] == keys[1][:8]


def test_delete_antigravity_official_all_not_found(tmp_path, monkeypatch, cli):
    cli_root = delete._agy_cli_root()
    cid = _cid(5)
    db = _make_agy_conversation(cli_root, cid)
    cli.replies["agy"] = (1, f'Error: conversation "{cid}" not found\n')
    monkeypatch.setattr(paths, "antigravity_roots", lambda: [cli_root])

    res = delete_session_identity(SessionIdentity(source="antigravity", key=cid, path=db))

    assert len(cli.calls) == 1 and res.mode == "physical"
    assert _agy_removed(cli_root, cid)
    assert not (cli_root / "brain" / cid).exists()        # 回退路径按全量删


def test_delete_antigravity_official_unknown_subcommand_falls_back(tmp_path, monkeypatch, cli):
    cli_root = delete._agy_cli_root()
    cid = _cid(6)
    db = _make_agy_conversation(cli_root, cid)
    cli.replies["agy"] = (1, 'Error: unknown command "conversations" for "agy"\n')
    monkeypatch.setattr(paths, "antigravity_roots", lambda: [cli_root])

    res = delete_session_identity(SessionIdentity(source="antigravity", key=cid, path=db))

    assert res.mode == "physical" and res.backend == "manual"
    assert _agy_removed(cli_root, cid)


def test_delete_antigravity_official_failure_is_not_retried(tmp_path, monkeypatch, cli):
    cli_root = delete._agy_cli_root()
    cid = _cid(21)
    db = _make_agy_conversation(cli_root, cid)
    cli.replies["agy"] = (1, "Error: clean failed: device busy\n")
    monkeypatch.setattr(paths, "antigravity_roots", lambda: [cli_root])

    with pytest.raises(RuntimeError, match="agy conversations clean 失败"):
        delete_session_identity(SessionIdentity(source="antigravity", key=cid, path=db))
    assert db.exists()


def test_delete_antigravity_official_reports_fewer_deleted(tmp_path, monkeypatch, cli):
    cli_root = delete._agy_cli_root()
    a, b = _cid(22), _cid(23)
    db_a = _make_agy_conversation(cli_root, a)
    db_b = _make_agy_conversation(cli_root, b)
    cli.replies["agy"] = (0, "Deleted 1 conversation(s), reclaimed 1 MB.\n")
    monkeypatch.setattr(paths, "antigravity_roots", lambda: [cli_root])

    results, _ = delete.delete_sessions([
        SessionIdentity(source="antigravity", key=a, path=db_a),
        SessionIdentity(source="antigravity", key=b, path=db_b),
    ])

    assert all("少于传入的 2 个" in w for r in results for w in r.warnings)


def test_delete_antigravity_official_reports_foreign_copy(tmp_path, monkeypatch, cli):
    """桌面 App 根下的同名副本：官方命令管不到、TCER 也不代删，但要如实提示。"""
    cli_root = delete._agy_cli_root()
    app_root = tmp_path / "antigravity"
    cid = _cid(24)
    db_cli = _make_agy_conversation(cli_root, cid)
    db_app = _make_agy_conversation(app_root, cid)
    cli.replies["agy"] = _clean_deleting(cli_root)
    monkeypatch.setattr(paths, "antigravity_roots", lambda: [cli_root, app_root])

    res = delete_session_identity(SessionIdentity(source="antigravity", key=cid, path=db_cli))

    assert res.mode == "official"
    assert _agy_removed(cli_root, cid) and db_app.exists()
    assert any("副本" in w and "未删除" in w for w in res.warnings)


def test_delete_antigravity_fallback_without_cli_only_touches_own_root(tmp_path, monkeypatch):
    """本机没有 agy：回退只删身份所在的根，另一根的同名副本各走各的裁决。"""
    cli_root = delete._agy_cli_root()
    app_root = tmp_path / "antigravity"
    cid = _cid(25)
    db_cli = _make_agy_conversation(cli_root, cid)
    db_app = _make_agy_conversation(app_root, cid)
    monkeypatch.setattr(paths, "antigravity_roots", lambda: [cli_root, app_root])

    res = delete_session_identity(SessionIdentity(source="antigravity", key=cid, path=db_cli))

    assert res.mode == "physical" and res.backend == "manual"
    assert _agy_removed(cli_root, cid)
    assert not (cli_root / "brain" / cid).exists()
    assert not (cli_root / "annotations" / f"{cid}.pbtxt").exists()
    assert not (cli_root / "presence" / f"{cid}.lock").exists()
    con = sqlite3.connect(cli_root / "conversation_summaries.db")
    n = con.execute("select count(*) from conversation_summaries where conversation_id=?",
                    (cid,)).fetchone()[0]
    con.close()
    assert n == 0
    assert db_app.exists()                      # 其它根的副本不动


@pytest.mark.parametrize("rel, kind", [
    (".gemini/antigravity", "桌面应用"),
    (".gemini/antigravity-ide", "IDE"),
    (".cc-switch/agy/p1/antigravity-cli", "cc-switch"),
    (".t3/userdata/providers/antigravity/h1/antigravity-acp", "T3 Code"),
])
def test_delete_antigravity_non_cli_root_is_unsupported(tmp_path, _hidden_tmp, rel, kind):
    """官方清理命令管不到的数据根：不删、不隐藏，如实说明原因。"""
    root = tmp_path / rel
    cid = _cid(26)
    db = _make_agy_conversation(root, cid)
    ident = SessionIdentity(source="antigravity", key=cid, path=db, title="t", project="p")

    assert delete.deletion_mode(ident) == "unsupported"
    res = delete_session_identity(ident)

    assert res.mode == "unsupported" and kind in res.reason
    assert db.exists()
    assert (root / "brain" / cid).exists()
    assert not hidden_store.all_entries()


def test_unsupported_agy_reason_tells_where_to_delete(tmp_path):
    """桌面 App 根：指引去 App 界面删；T3 托管根：明说没有官方途径、会话照常显示。"""
    app = delete.unsupported_reason(SessionIdentity(
        source="antigravity", key="x",
        path=tmp_path / ".gemini" / "antigravity" / "conversations" / "x.db"))
    assert "Antigravity 桌面应用的会话列表" in app
    t3 = delete.unsupported_reason(SessionIdentity(
        source="antigravity", key="x",
        path=tmp_path / ".t3" / "userdata" / "providers" / "antigravity" / "h" /
              "antigravity-acp" / "conversations" / "x.db"))
    assert "T3 Code" in t3 and "会话照常显示" in t3


def test_agy_cli_root_detection_respects_env_override(tmp_path, monkeypatch):
    """TCER 用环境变量把 Antigravity 根改到了别处：官方命令只认它自己的目录，
    这时的会话不是「agy 管得到的」，按不支持处理。"""
    cli_root = delete._agy_cli_root()
    db = _make_agy_conversation(cli_root, _cid(27))
    assert delete.deletion_mode(
        SessionIdentity(source="antigravity", key=_cid(27), path=db)) == "official"
    monkeypatch.setattr(paths, "antigravity_dir", lambda: tmp_path / "elsewhere")
    assert delete.deletion_mode(
        SessionIdentity(source="antigravity", key=_cid(27), path=db)) == "unsupported"
    # 身份没有路径（读不出库位置）同样不能断言官方管得到
    assert delete.deletion_mode(SessionIdentity(source="antigravity", key="x")) == "unsupported"


def test_official_command_antigravity(tmp_path, cli):
    cli_root = delete._agy_cli_root()
    ident = SessionIdentity(source="antigravity", key=_cid(28), path=cli_root / "conversations" / "x.db")
    assert delete.official_command(ident) == ""            # 没登记 agy
    cli.replies["agy"] = (0, "")
    assert delete.official_command(ident) == f"agy conversations clean --yes {_cid(28)}"
    app = SessionIdentity(source="antigravity", key="x",
                          path=tmp_path / ".gemini" / "antigravity" / "conversations" / "x.db")
    assert delete.official_command(app) == ""
    assert not cli.calls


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
    assert res.mode == "physical" and res.backend == "manual"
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


def test_deletion_mode_by_source(tmp_path):
    S = SessionIdentity
    assert delete.deletion_mode(S(source="t3", key="x")) == "hidden"
    for src in ("claude", "omp", "pi"):
        assert delete.deletion_mode(S(source=src, key="x")) == "physical"
    assert delete.deletion_mode(S(source="opencode", key="x")) == "physical"
    assert delete.deletion_mode(S(source="devin", key="x")) == "physical"
    assert delete.deletion_mode(S(source="codex", key="x")) == "official"
    # antigravity：只有「agy 官方命令管得到的根」才是 official
    cli_db = delete._agy_cli_root() / "conversations" / "x.db"
    assert delete.deletion_mode(S(source="antigravity", key="x", path=cli_db)) == "official"
    assert delete.deletion_mode(S(source="antigravity", key="x")) == "unsupported"


def test_delete_sessions_mixed_batch_reports_every_outcome(tmp_path, monkeypatch, cli, _hidden_tmp):
    """一个批量里四种去向都有：各自如实汇报，unsupported 不抛错也不记隐藏。"""
    root = tmp_path / ".claude"
    main = _make_claude_session(root, "c--proj", "sid-1")
    base = _codex_home(tmp_path, monkeypatch)
    tid = _cid(12)
    rollout = _make_codex_rollout(base, "t1", tid)
    app_db = _make_agy_conversation(tmp_path / ".gemini" / "antigravity", _cid(13))
    cli.replies["codex"] = (0, "")

    results, errors = delete.delete_sessions([
        SessionIdentity(source="claude", key="sid-1", path=main),
        SessionIdentity(source="codex", key=tid, path=rollout),
        SessionIdentity(source="antigravity", key=_cid(13), path=app_db),
        SessionIdentity(source="t3", key="th", title="t", project="p"),
    ])

    assert not errors
    assert sorted(r.mode for r in results) == ["hidden", "official", "physical", "unsupported"]
    assert not main.exists() and rollout.exists() and app_db.exists()
    assert hidden_store.hidden_keys("t3") == frozenset({"th"})      # 只有 T3 那条进了隐藏表


def test_session_identities_claude_skips_subagents(tmp_path, monkeypatch):
    """枚举只出主会话（子代理随主会话级联删除，不独立成条）。"""
    monkeypatch.setenv("CLAUDE_CONFIG_DIR", str(tmp_path / ".claude"))
    paths.reset_claude_roots_cache()
    root = tmp_path / ".claude"
    main = _make_claude_session(root, "c--proj", "sid-1")
    idents = session_identities(_claude_ref(root, "c--proj"))
    assert len(idents) == 1
    assert idents[0].key == "sid-1"
    assert idents[0].path == main
