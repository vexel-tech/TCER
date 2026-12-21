"""会话/项目删除 SSOT：官方命令优先；没有官方命令的才由 TCER 直接删除；删不了的如实说明。

删除模式（2026-12-21 裁决，取代 2026-11 的「尽量物理删除」）。各工具自己维护
索引与镜像，绕过它直接删文件会留下不一致——Antigravity 桌面 App 启动时用 proto
镜像重建会话目录库（删掉的行复活成孤儿行）、``~/.claude.json`` 的项目条目残留、
Codex 的 state 库线程行悬空——所以**能用官方命令的一律用官方命令**：

| 源 | 模式 | 官方命令 / 说明 |
|---|---|---|
| claude 项目级 | official | ``claude purge -y <项目路径>``（2.1.126 起）。实测 2.1.353 的范围：``projects/<hash>/`` 整个目录（对话记录 + 自动记忆 ``memory/``）、每会话的 ``tasks/``、``debug/<sid>.txt``、``file-history/<sid>/``、配置文件里的项目条目、``history.jsonl`` 中该项目的输入行；**不动** ``session-env/``、``shell-snapshots/``、``backups/`` |
| claude 单会话 | physical | 没有官方的单会话删除命令（``claude rm`` 只移出后台列表）；官方文档允许直接删 application-data 路径。范围取官方 purge 对单个会话的部分：对话记录 + 子会话目录、``file-history/<sid>/``、``tasks/<sid>/``、``debug/<sid>.txt`` |
| codex | official | ``codex delete <线程 uuid> --force``（0.140 起）：连带 side chat、派生子线程与 state 库线程行 |
| antigravity CLI 根 | official | ``agy conversations clean --yes <id…>``（CLI 1.5.19 起）；该命令只管理 ``~/.gemini/antigravity-cli``，按官方规则保留会话产物 ``brain/<id>/`` |
| antigravity 其余根 | unsupported | 桌面 App / IDE / T3 托管 / cc-switch 隔离根没有官方删除途径，App 启动时又会重建目录库——不删、不隐藏，如实告知 |
| omp / pi | physical | 官方删除入口只在 TUI（``omp -r`` 选择器、``/session delete``）；按官方删除的同一范围直接删（会话文件、产物目录、``history.db`` 行） |
| opencode | physical | SQLite 行族 + 事件溯源表（防复活），后代子会话级联 |
| devin 本地 | physical | sessions.db 行族 + 镜像转录文件与索引键 |
| devin 云端 / t3 | hidden | 2026-11 已裁决的 TCER 级隐藏，仅保留于这两处，不再扩大到其它源 |

设计要点：

- 删除身份 :class:`SessionIdentity` 统一承载单会话删除（GUI 右键）与项目批量
  删除（枚举）两条路径；身份尽量取自磁盘路径/库行，与读取侧同一口径。
- 官方命令**不存在**（未安装 / 版本过旧无此子命令）时回退到 TCER 直接删除，
  结果里 ``backend="manual"`` 如实标注；官方命令**执行失败**时不回退（可能已
  部分删除，状态以官方输出为准），原样抛出。批量执行时每一批的结局分别带回，
  后一批失败不会让前面已删成功的从汇报里消失。
- 官方 CLI 是 npm 的 ``.cmd`` 垫片时，参数经 cmd.exe 再解析：含 ``&`` 等元字符
  的路径必须加引号（:func:`_cmd_shim_command_line`），含 ``%`` / 引号的没法安全
  传过去就不执行（:func:`_official_unpassable`），改走直接删除并写明原因。
- ``claude purge`` 子进程的 ``CLAUDE_CONFIG_DIR`` 见 :func:`_claude_purge_env`：
  默认根 ``~/.claude`` **不能带**，自定义根必须带——判定默认根不看 TCER 自己的
  环境变量。
- 直接删除失败抛 ``OSError``/``sqlite3.Error``，由 GUI 层提示；部分残留清理
  （索引清扫、空目录移除）失败只记 ``warnings``，不让主删除失败。
- SQLite 源统一可写连接 + busy_timeout（应用运行中也能安全事务写入，但确认
  弹窗会建议先关闭对应应用）。
"""
from __future__ import annotations

import os
import re
import shutil
import sqlite3
import subprocess
from dataclasses import dataclass, field
from pathlib import Path
from typing import NamedTuple

from tcer.core import hidden_store

# 删除模式
OFFICIAL = "official"          # 调用工具自己的官方命令
PHYSICAL = "physical"          # TCER 直接删除文件 / 库行
HIDDEN = "hidden"              # TCER 级隐藏（仅 t3 / devin 云端）
UNSUPPORTED = "unsupported"    # 没有官方删除途径：不删、不隐藏，如实说明


@dataclass
class SessionIdentity:
    """一个会话的删除身份（跨源统一）。

    ``key`` 是删除定位键：claude/omp/pi 为文件 stem，codex 为线程 id，
    opencode/t3 为行 id，antigravity 为 conversation uuid，
    devin 为 sessions.db 行 id 或转录 hash。
    """

    source: str
    key: str
    path: Path | None = None      # 主文件或所属库
    kind: str = ""                # devin: "db" / "acp"
    cloud: bool = False           # devin 云端转录
    ms_key: str = ""              # devin 转录索引键（可空，删除时反查）
    title: str = ""
    project: str = ""             # 项目 key（隐藏记录用）
    config_root: Path | None = None  # claude 所属配置根


@dataclass
class DeleteResult:
    """一次删除的结果汇报。"""

    source: str
    mode: str                              # official / physical / hidden / unsupported
    key: str = ""
    removed: list[Path] = field(default_factory=list)   # 实际移除的文件/目录
    rows: int = 0                          # 删除的数据库行数（official：官方口径的会话数）
    warnings: list[str] = field(default_factory=list)   # 非致命残留清理失败
    children: int = 0                      # 一并删除的子代理/后代会话数
    backend: str = ""                      # "official"：官方命令执行；"manual"：TCER 直接删除
    command: str = ""                      # official 模式实际执行的命令（供界面如实展示）
    reason: str = ""                       # unsupported 模式：原因与指引


# --------------------------------------------------------------------------- #
# 官方命令
# --------------------------------------------------------------------------- #

# 官方 CLI 对「没有这个子命令」的措辞：commander（claude）/ clap（codex）/ cobra（agy）。
_UNKNOWN_SUBCOMMAND = re.compile(
    r"unknown command|unknown subcommand|unrecognized subcommand|invalid subcommand"
    r"|unrecognized command|unknown option|unknown shorthand",
    re.I,
)
_UUID = re.compile(
    r"^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$")


def _which(name: str) -> str | None:
    """官方 CLI 的可执行文件路径（测试可替换）。"""
    return shutil.which(name)


def _same_dir(a: Path | str | None, b: Path | str | None) -> bool:
    if a is None or b is None:
        return False
    return os.path.normcase(os.path.normpath(str(a))) == os.path.normcase(os.path.normpath(str(b)))


def _cmd_name(exe: str) -> str:
    """命令行里用户习惯敲的名字：``claude.EXE``→``claude``、``codex.CMD``→``codex``。"""
    return os.path.splitext(os.path.basename(exe))[0]


def _display_command(argv: list[str]) -> str:
    """给用户看的命令：可执行文件只显示命令名，参数原样（含空格的加引号）。"""
    parts = [_cmd_name(argv[0])] if argv else []
    for a in argv[1:]:
        parts.append(f'"{a}"' if " " in a else a)
    return " ".join(parts)


# npm 垫片（claude.cmd / codex.CMD）由 cmd.exe 再解析一遍命令行。
_CMD_META = re.compile(r"[&|<>^()]")         # cmd.exe 的元字符：必须靠引号保护
_CMD_UNPASSABLE = re.compile(r'[%"\r\n]')    # 引号也挡不住（%变量%）或路径里不该有的


def _is_cmd_shim(exe: str) -> bool:
    """官方 CLI 是否是 npm 的 ``.cmd`` / ``.bat`` 垫片。"""
    return exe.lower().endswith((".cmd", ".bat"))


def _cmd_shim_command_line(argv: list[str]) -> str:
    """经 cmd.exe 调 ``.cmd`` / ``.bat`` 垫片的命令行，参数整体加引号。

    ``subprocess`` 的列表转义只在参数含空格时加引号，而 cmd.exe 把 ``& | < > ^ ( )``
    当元字符——``D:\\R&D\\tool`` 会被切成 ``D:\\R`` 和另一条命令，purge 删错项目。
    引号内它们是普通字符。外层再包一对引号并加 ``/s``：cmd 只剥掉最外层这一对，
    里面的原样保留（否则含空格或括号的垫片路径会被它的引号剥离规则撕坏）。
    结尾的反斜杠要加倍——垫片用 ``%*`` 把参数原样转给 node，node 把 ``\\"`` 当成
    转义的引号。实测（cmd.exe + 真实 codex.CMD）：六种边界路径全部原样送达。
    """
    def q(a: str) -> str:
        return '"' + a + "\\" * (len(a) - len(a.rstrip("\\"))) + '"'
    return f'{os.environ.get("COMSPEC") or "cmd.exe"} /d /s /c "{" ".join(q(a) for a in argv)}"'


def _official_unpassable(argv: list[str]) -> str:
    """官方命令行没法安全执行时返回原因；空串 = 可以。

    只可能是 npm 垫片 + 参数里的 ``%``（引号挡不住 ``%变量%`` 展开）、引号或换行。
    codex / agy 的参数是校验过的 UUID，碰不到；Claude 的项目路径来自会话记录。
    """
    if not _is_cmd_shim(argv[0]):
        return ""
    for a in argv[1:]:
        if _CMD_UNPASSABLE.search(a):
            return (f"{_cmd_name(argv[0])} 是 npm 的 .cmd 垫片，参数里的 % 或引号"
                    "没法安全传给 cmd.exe")
    return ""


def _run_official(argv: list[str], *, env: dict | None = None,
                  timeout: float = 300.0) -> tuple[int, str]:
    """运行工具的官方 CLI，返回 ``(退出码, 合并输出)``。

    stdin 接空：``claude purge`` 等在非终端下会因读不到键盘而拒绝交互，必须走
    免确认参数。编码按 UTF-8 解码、失败替换——各 CLI 的输出语言不受 TCER 控制。
    Windows 下带 ``CREATE_NO_WINDOW``：GUI 是无控制台进程（pythonw），不带的话
    每跑一次官方 CLI 都会闪出一个黑色控制台窗口。

    可执行文件是 npm 垫片且参数含 cmd 元字符时，改用 :func:`_cmd_shim_command_line`
    （参数加引号）；其余情况照常按列表传参。
    """
    why = _official_unpassable(argv)
    if why:
        raise RuntimeError(f"无法执行官方命令：{why}")
    if _is_cmd_shim(argv[0]) and any(_CMD_META.search(a) for a in argv[1:]):
        command: list[str] | str = _cmd_shim_command_line(argv)
    else:
        command = argv
    proc = subprocess.run(command, input=b"", capture_output=True, timeout=timeout, env=env,
                          creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    out = (proc.stdout or b"") + (proc.stderr or b"")
    return proc.returncode, out.decode("utf-8", "replace")


def _brief(text: str, limit: int = 300) -> str:
    lines = [ln.strip() for ln in text.splitlines() if ln.strip()]
    return " / ".join(lines)[-limit:]


# --------------------------------------------------------------------------- #
# 模式判定
# --------------------------------------------------------------------------- #

def _agy_cli_root() -> Path:
    """agy 官方 ``conversations`` 子命令管理的根：``%USERPROFILE%\\.gemini\\antigravity-cli``。

    实测（CLI 1.5.30）：该子命令只认这一个目录，``ANTIGRAVITY_*DIR`` 等环境变量
    对它无效——TCER 自己的 ``ANTIGRAVITY_DIR`` 覆盖指向的根，官方命令管不到。
    """
    return Path.home() / ".gemini" / "antigravity-cli"


def _as_path(p) -> Path | None:
    """``SessionIdentity.path`` 的容错转换：None 或非路径对象（测试替身）按无路径处理。"""
    if p is None:
        return None
    try:
        return Path(p)
    except TypeError:
        return None


def _is_agy_cli_session(path: Path | None) -> bool:
    """会话 db 是否位于 agy 官方清理命令能管理的根（且 TCER 没有用环境变量改根）。"""
    path = _as_path(path)
    if path is None:
        return False
    try:
        from tcer.core import paths
        if not _same_dir(paths.antigravity_dir(), _agy_cli_root()):
            return False
    except Exception:  # noqa: BLE001 — 路径解析失败按「官方管不到」处理
        return False
    return _same_dir(path.parent, _agy_cli_root() / "conversations")


def _agy_root_kind(path: Path | None) -> str:
    """antigravity 会话所在数据根的类型（unsupported 说明用）。"""
    path = _as_path(path)
    if path is None:
        return "其它数据根"
    parts = [p.lower() for p in path.parts]
    if "antigravity-acp" in parts and ".t3" in parts:
        return "T3 Code 托管的 Antigravity 实例"
    if "antigravity-ide" in parts:
        return "Antigravity IDE"
    if ".cc-switch" in parts:
        return "cc-switch 隔离终端的 Antigravity"
    if "antigravity" in parts:
        return "Antigravity 桌面应用"
    return "其它数据根"


def unsupported_reason(identity: SessionIdentity) -> str:
    """``unsupported`` 模式的原因与指引（如实说明，不给「已删除」的假象）。"""
    src = identity.source or "claude"
    if src == "antigravity":
        kind = _agy_root_kind(identity.path)
        if kind.startswith("T3 Code"):
            return (
                "该会话由 T3 Code 托管的 Antigravity 实例产生，数据在 T3 的 provider 目录下。\n"
                "Antigravity CLI 的清理命令只管理它自己的会话目录，T3 删除线程时也不会清理"
                "这类会话——目前没有官方删除途径。\n"
                "TCER 不会绕过它们直接删文件（删了只会在 Antigravity 的目录库里留下失效条目），"
                "会话照常显示。")
        if kind == "Antigravity 桌面应用":
            return (
                "该会话属于 Antigravity 桌面应用的数据。\n"
                "Antigravity 没有为桌面应用的会话提供命令行删除途径；桌面应用启动时会用内部"
                "镜像重建会话目录库，直接删文件只会留下失效的目录条目。\n"
                "需要删除时，请在 Antigravity 桌面应用的会话列表中操作，TCER 会随之不再显示。")
        return (
            f"该会话位于{kind}的数据目录。\n"
            "Antigravity CLI 的清理命令只管理 CLI 自己的会话目录"
            "（~/.gemini/antigravity-cli），覆盖不到这里，没有官方删除途径。\n"
            "TCER 不会绕过它直接删文件，会话照常显示。")
    return "该会话没有官方删除途径，TCER 不会直接删除它的数据。"


def deletion_mode(identity: SessionIdentity) -> str:
    """``official`` / ``physical`` / ``hidden`` / ``unsupported``——该身份走哪种删除。"""
    src = identity.source or "claude"
    if src == "t3":
        return HIDDEN
    if src == "devin":
        return HIDDEN if identity.cloud else PHYSICAL
    if src == "codex":
        return OFFICIAL
    if src == "antigravity":
        return OFFICIAL if _is_agy_cli_session(identity.path) else UNSUPPORTED
    return PHYSICAL


def _official_argv(identity: SessionIdentity,
                   cache: dict[str, str | None] | None = None) -> list[str] | None:
    """该身份将执行的官方命令行；``None`` = 没有可用的官方命令。

    只做静态判断、不运行任何命令：``deletion_mode`` 为 ``official`` 但本机没有
    对应 CLI（或 codex 线程 id 不是 UUID）时为 ``None``——实际执行会回退到直接
    删除。``cache`` 供批量时复用 CLI 查找结果（每个命令只查一次）。
    """
    def which(name: str) -> str | None:
        if cache is None:
            return _which(name)
        if name not in cache:
            cache[name] = _which(name)
        return cache[name]

    src = identity.source or "claude"
    if src == "codex":
        target = _codex_uuid(identity)
        exe = which("codex") if target else None
        return [exe, "delete", "--force", target] if exe else None
    if src == "antigravity":
        key = identity.key or ""
        exe = which("agy") if key and _is_agy_cli_session(identity.path) else None
        return [exe, "conversations", "clean", "--yes", key] if exe else None
    return None


def official_command(identity: SessionIdentity) -> str:
    """该身份将执行的官方命令（确认框如实展示）；空串 = 没有可用的官方命令。"""
    argv = _official_argv(identity)
    return _display_command(argv) if argv else ""


def official_unavailable_reason(identity: SessionIdentity) -> str:
    """名义上该走官方命令、实际没有可用官方命令的原因（确认框与结果如实措辞）。

    有可用的官方命令，或该身份本就不走官方命令（直接删除 / 隐藏 / 不支持）时，
    返回空串。
    """
    src = identity.source or "claude"
    if deletion_mode(identity) != OFFICIAL or _official_argv(identity) is not None:
        return ""
    if src == "codex":
        if not _which("codex"):
            return "本机没有可用的 codex delete 命令（未安装或版本过旧）"
        return "该线程的 id 不是 UUID，Codex 的免确认删除（codex delete --force）只接受 UUID"
    if src == "antigravity":
        return "本机没有可用的 agy 命令"
    return "本机没有可用的官方命令"


def effective_modes(identities: list[SessionIdentity], ref=None) -> list[str]:
    """每个身份**实际会走**的路径（与 ``identities`` 等长、同序）。

    与 :func:`deletion_mode` 的两点差别，都是为了让确认框里的数量与实际执行一致：

    - 名义上是 ``official``、但本机没有可用官方命令的身份按 ``physical`` 计；
    - 传入 ``ref``（项目批量）时，Claude 项目里能由 ``claude purge`` 处理的会话
      按 ``official`` 计——项目级官方命令在 :func:`delete_project_sessions` 里才分流，
      单看身份是 ``physical``。
    """
    cache: dict[str, str | None] = {}
    purge_cwds: set[str] = set()
    if ref is not None and (getattr(ref, "source", None) or "claude") == "claude":
        purge_cwds = {cwd for cwd, _ in _group_claude_by_cwd(list(identities))
                      if _claude_purge_argv(cwd) is not None}
    out: list[str] = []
    for ident in identities:
        mode = deletion_mode(ident)
        if ident.source == "claude" and purge_cwds:
            if _claude_session_cwd(ident.path) in purge_cwds:
                mode = OFFICIAL
        elif mode == OFFICIAL and _official_argv(ident, cache) is None:
            mode = PHYSICAL
        out.append(mode)
    return out


def identity_from_meta(meta, *, project: str = "") -> SessionIdentity:
    """从 GUI 的 ``report.meta`` 构造删除身份。"""
    source = meta.source or "claude"
    key = meta.session_id or (meta.path.stem if meta.path else "")
    kind = ""
    cloud = False
    if source == "devin":
        if meta.path is not None and meta.path.name == "sessions.db":
            kind = "db"
        else:
            kind = "acp"
            cloud = (meta.thread_source == "cloud") or (meta.entrypoint == "devin-cloud")
    return SessionIdentity(
        source=source, key=key, path=meta.path,
        kind=kind, cloud=cloud,
        title=meta.title or "", project=project,
    )


# --------------------------------------------------------------------------- #
# 工具
# --------------------------------------------------------------------------- #

def _connect_rw(path: Path) -> sqlite3.Connection:
    """可写 SQLite 连接（busy_timeout 容忍应用占用；调用方负责事务/关闭）。"""
    resolved = path.resolve()
    con = sqlite3.connect(str(resolved), timeout=10.0)
    con.row_factory = sqlite3.Row
    try:
        con.execute("PRAGMA busy_timeout=10000")
    except sqlite3.Error:
        pass
    return con


def _has_table(con: sqlite3.Connection, name: str) -> bool:
    return con.execute(
        "select 1 from sqlite_master where type='table' and name=?", (name,),
    ).fetchone() is not None


def _rmdir_if_empty(p: Path, removed: list[Path]) -> None:
    """目录为空则移除（残留清扫）。``os.rmdir`` 非空即失败，天然防止误删未知内容。"""
    try:
        if p.is_dir():
            p.rmdir()   # rmdir 只删空目录——非空抛 OSError，安全
            removed.append(p)
    except OSError:
        pass  # 非空或不可删：本来就该留着


def _delete_rows(con: sqlite3.Connection, table: str, where: str,
                 params: tuple, warnings: list[str]) -> int:
    """删表行（表不存在则跳过——schema 漂移容忍）。返回行数。"""
    if not _has_table(con, table):
        return 0
    try:
        cur = con.execute(f'DELETE FROM "{table}" WHERE {where}', params)
        return cur.rowcount if cur.rowcount and cur.rowcount > 0 else 0
    except sqlite3.Error as e:
        warnings.append(f"{table}: {e}")
        return 0


# --------------------------------------------------------------------------- #
# claude / omp / pi —— JSONL 文件族（结构同族：主文件 + 同名子目录）
# --------------------------------------------------------------------------- #

_OMP_SID = re.compile(
    r"_([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})\.jsonl$")


def _omp_session_ids(main: Path, session_dir: Path) -> set[str]:
    """omp/pi 会话树里的会话 id（主文件 + 子代理文件的 ``<ts>_<uuid>.jsonl``）。

    必须在删文件之前收集——``history.db`` 的行要按这些 id 清。
    """
    ids = set()
    names = [main.name] + [f.name for f in session_dir.rglob("*.jsonl")] if session_dir.is_dir() else [main.name]
    for name in names:
        m = _OMP_SID.search(name)
        if m:
            ids.add(m.group(1))
    return ids


def _purge_omp_history(agent_dir: Path, session_ids: set[str], warnings: list[str]) -> int:
    """清 ``history.db`` 中这些会话的行——与 omp 官方删除同一范围。

    omp 的官方删除（``/session delete``、``/resume`` 选择器，18.18.6 起）会清
    ``history`` / ``session_titles`` / ``session_recaps`` 三张表；``history_fts``
    是 external-content FTS，由 ``history`` 表上的触发器同步。库或表不存在即
    跳过（schema 漂移容忍）；被 omp 占用时记警告，不让主删除失败。
    """
    if not session_ids:
        return 0
    db = agent_dir / "history.db"
    if not db.is_file():
        return 0
    try:
        con = _connect_rw(db)
    except sqlite3.Error as e:
        warnings.append(f"history.db: {e}")
        return 0
    try:
        with con:
            marks = ",".join("?" * len(session_ids))
            params = tuple(sorted(session_ids))
            return sum(_delete_rows(con, tbl, f"session_id in ({marks})", params, warnings)
                       for tbl in ("session_recaps", "session_titles", "history"))
    finally:
        con.close()


def _rm_tree_quiet(p: Path, removed: list[Path], warnings: list[str]) -> None:
    """目录存在则整棵删除；失败只记警告（残留清扫不该让主删除失败）。"""
    try:
        if p.is_dir():
            shutil.rmtree(p)
            removed.append(p)
    except OSError as e:
        warnings.append(f"{p.name} 清理失败: {e}")


def _delete_jsonl_family(identity: SessionIdentity) -> DeleteResult:
    """删除主 jsonl + 同名 stem 子目录（子代理），随后做空目录残留清扫。

    claude/omp/pi 三源同构：``<dir>/<stem>.jsonl`` + ``<dir>/<stem>/``。这三处
    都没有官方的命令行单会话删除命令（Claude Code 官方文档允许直接删
    application-data 路径；omp 的删除入口只在 TUI），由 TCER 直接删除，范围向
    各自的官方删除对齐——claude 另清 ``file-history/<sid>/``、``tasks/<sid>/``、
    ``debug/<sid>.txt``（即官方 ``claude purge`` 对单个会话的实测范围）；
    omp/pi 另清 ``history.db`` 中这些会话的输入历史、标题与摘要。项目 hash 目录
    （claude）或编码目录（omp/pi）掏空后一并移除。
    """
    res = DeleteResult(source=identity.source, mode=PHYSICAL, key=identity.key, backend="manual")
    path = identity.path
    if path is None:
        raise FileNotFoundError(f"no path for session {identity.key}")

    # 磁盘身份以路径为准（同 claude session_artifacts 口径）：主文件 stem 即
    # 会话身份，子代理文件传入时归一到主会话。
    if identity.source == "claude":
        from tcer.core import reader as claude_reader
        sid, main, session_dir = claude_reader.session_artifacts(path)
    else:
        if path.suffix != ".jsonl":
            raise FileNotFoundError(f"not a session jsonl: {path}")
        parent = path.parent
        # omp/pi 子代理文件位于 <stem>/ 子目录内（判定同 omp_reader._is_subagent_file）
        # ——传入子代理路径时归一到主会话（主文件 + 同名子目录一并删除）。
        if (parent.parent / (parent.name + ".jsonl")).is_file():
            sid = parent.name
            main = parent.parent / (parent.name + ".jsonl")
            session_dir = parent
        else:
            sid = path.stem
            main = path
            session_dir = parent / path.stem
    res.key = sid

    removed = res.removed
    omp_ids = set() if identity.source == "claude" else _omp_session_ids(main, session_dir)
    if main.is_file():
        main.unlink()
        removed.append(main)
    if session_dir.is_dir():
        shutil.rmtree(session_dir)
        removed.append(session_dir)
        res.children = 1   # 目录存在即视为含子代理/附属数据（粗粒度）

    if identity.source == "claude":
        proj_dir = main.parent                       # <root>/projects/<hash>
        root = proj_dir.parent.parent                # <root>
        # 清理范围 = 官方 `claude purge` 对单个会话的实测范围（2.1.353）：
        # file-history/<sid>/、tasks/<sid>/、debug/<sid>.txt。
        # session-env/<sid>/ 官方 purge 不动（按 cleanupPeriodDays 自动清理），
        # 这里也不动；项目的自动记忆 memory/ 属于项目而非某个会话，同样不动。
        _rm_tree_quiet(root / "file-history" / sid, removed, res.warnings)
        _rm_tree_quiet(root / "tasks" / sid, removed, res.warnings)
        try:
            dbg = root / "debug" / f"{sid}.txt"
            if dbg.is_file():
                dbg.unlink()
                removed.append(dbg)
        except OSError as e:
            res.warnings.append(f"debug 清理失败: {e}")
        # 掏空的项目 hash 目录一并移除（非空则自动保留——rmdir 语义保证）。
        _rmdir_if_empty(proj_dir, removed)
    else:
        # history.db 行清理（对齐 omp 官方删除）：库在 <agent>/history.db，
        # 即 <agent>/sessions/<enc>/<stem>.jsonl 的上三级。文件不在标准三层结构里
        # （ depth 不够）就无从定位 agent 目录，跳过。
        if len(main.parents) > 2:
            res.rows += _purge_omp_history(main.parents[2], omp_ids, res.warnings)
        # 掏空的编码目录移除；changes.jsonl journal 非会话数据，存在即不空。
        _rmdir_if_empty(main.parent, removed)

    return res


# --------------------------------------------------------------------------- #
# codex —— 官方 `codex delete`（回退：线程族快照删除）
# --------------------------------------------------------------------------- #

def _codex_thread_id_from_head(path) -> str:
    """rollout 头行里的线程 id；文件读不了（不存在 / 被占用）返回空串。"""
    try:
        from tcer.core import codex_reader
        p = Path(path)
        if not p.is_file():
            return ""
        pl = codex_reader._head_payload(p)
        return codex_reader._first_str(pl.get("id"), pl.get("session_id")) if pl else ""
    except (OSError, TypeError, ValueError):
        return ""


def _codex_uuid(identity: SessionIdentity) -> str:
    """线程 id（UUID）。``codex delete --force`` 只接受 UUID；取不到返回空串。"""
    target = identity.key or ""
    if not _UUID.match(target) and identity.path is not None:
        target = _codex_thread_id_from_head(identity.path)
    return target if _UUID.match(target or "") else ""


def _delete_codex_official(identity: SessionIdentity) -> DeleteResult | None:
    """官方 ``codex delete <线程 uuid> --force``（0.140 起）。

    Codex 自己会连带删除 side chat、派生子线程，并同步更新 ``state_*.sqlite`` 的
    线程行、``session_index.jsonl`` 与归档目录——这些索引 TCER 的直接删除覆盖不全。
    ``--force`` 要求参数是 UUID：线程 id 解析不出 UUID、本机没有 codex、或版本过旧
    （没有 delete 子命令）时返回 ``None``，由调用方回退到直接删除。
    """
    target = _codex_uuid(identity)
    exe = _which("codex") if target else None
    if not exe:
        return None
    argv = [exe, "delete", "--force", target]
    code, out = _run_official(argv)
    if code == 0:
        return DeleteResult(source="codex", mode=OFFICIAL, key=target, backend="official",
                            command=_display_command(argv), rows=1)
    if _UNKNOWN_SUBCOMMAND.search(out):
        return None
    # 不回退：Codex 对「线程不在它的索引里」和别的失败回的是同一句，分不开；贸然
    # 直接删文件可能在它的状态库里留下悬空的线程行。如实说明为什么没删。
    raise RuntimeError(
        f"codex delete 失败（退出码 {code}）：{_brief(out)}\n"
        "如果这个线程在 Codex 自己的会话列表里已经不存在，官方命令处理不了它；"
        "TCER 不会绕过 Codex 直接删它的文件。")


def _delete_codex(identity: SessionIdentity) -> DeleteResult:
    """【回退】直接删除线程全部累积快照 + 后代子代理线程快照，并清扫 session_index 残行。

    仅在本机没有可用的 ``codex delete`` 时走这里。resume 每写一个新 rollout 文件
    都重放全量历史（同一线程 id 多个快照），子代理线程又是独立 rollout——必须按
    线程族（而非单文件）删除才不残留。
    """
    import json as _json

    from tcer.core import codex_reader
    from tcer.core.paths import codex_sessions_dir

    res = DeleteResult(source="codex", mode=PHYSICAL, key=identity.key, backend="manual")
    base = codex_sessions_dir()
    target = identity.key
    if not target and identity.path is not None:
        pl = codex_reader._head_payload(identity.path)
        target = codex_reader._first_str(pl.get("id"), pl.get("session_id")) if pl else ""
    if not target:
        raise FileNotFoundError("cannot resolve codex thread id for deletion")
    res.key = target

    # 全量扫描（不去重——旧快照也是磁盘残留），建立 线程id→文件 与 父指针。
    tid_files: dict[str, list[Path]] = {}
    parent_of: dict[str, str] = {}
    for p in codex_reader.discover_sessions():
        pl = codex_reader._head_payload(p)
        tid = codex_reader._first_str(pl.get("id"), pl.get("session_id")) if pl else None
        if not tid:
            continue
        tid_files.setdefault(tid, []).append(p)
        par = codex_reader._parent_thread_id(pl)
        if par and par != tid:
            parent_of.setdefault(tid, par)

    if target not in tid_files:
        raise FileNotFoundError(f"codex thread '{target}' not found on disk")

    # 族 = 目标线程 + 全部后代线程。
    family: set[str] = {target}
    queue = [target]
    while queue:
        cur = queue.pop(0)
        for tid, par in parent_of.items():
            if par == cur and tid not in family:
                family.add(tid)
                queue.append(tid)
    res.children = len(family) - 1

    removed = res.removed
    for tid in sorted(family):
        for p in tid_files.get(tid, []):
            # 压缩/明文伴生件一并删除：发现逻辑在明文存在时跳过 .zst（过渡期
            # 双文件），只删被发现的会让伴生件残留并在下次扫描复活会话。
            companions = [p]
            if p.name.endswith(".jsonl"):
                companions.append(p.with_name(p.name + ".zst"))
            elif p.name.endswith(".jsonl.zst"):
                companions.append(p.with_name(p.name[:-4]))
            for f in companions:
                if f.is_file() and f not in removed:
                    f.unlink()      # 占用失败抛给上层
                    removed.append(f)

    # 掏空的日期目录残留清扫（<base>/<YYYY>/<MM>/<DD> 三层，逐层向上试）。
    for p in list(removed):
        d = p.parent
        for _ in range(3):
            if d == base or not d.is_dir():
                break
            try:
                d.rmdir()
                removed.append(d)
            except OSError:
                break
            d = d.parent

    # session_index.jsonl 残行清扫（原子重写；失败仅警告——索引本就 stale，
    # 功能无影响，只是残留标题）。Codex 运行中可能追加，确认弹窗已建议关闭。
    idx = base.parent / "session_index.jsonl"
    if idx.is_file():
        try:
            kept: list[str] = []
            for line in idx.read_text(encoding="utf-8", errors="replace").splitlines(keepends=True):
                s = line.strip()
                if not s:
                    continue
                try:
                    obj = _json.loads(s)
                except _json.JSONDecodeError:
                    kept.append(line)
                    continue
                if isinstance(obj, dict) and obj.get("id") in family:
                    continue
                kept.append(line)
            tmp = idx.with_name(idx.name + ".tcer-tmp")
            tmp.write_text("".join(kept), encoding="utf-8")
            os.replace(tmp, idx)
        except OSError as e:
            res.warnings.append(f"session_index 清扫失败: {e}")

    return res


# --------------------------------------------------------------------------- #
# opencode —— SQLite 行删除（含事件溯源表，防复活）
# --------------------------------------------------------------------------- #

def _delete_opencode(identity: SessionIdentity) -> DeleteResult:
    """删除 session 行族 + 后代子会话 + 事件溯源残留。

    OpenCode 的 ``event``/``event_sequence`` 按 ``aggregate_id == session id``
    归档会话事件——不删事件，投影重建时已删会话会复活。全部删除在一个事务内。
    OpenCode 没有命令行的会话删除入口（``opencode uninstall`` 明确不动会话数据），
    由 TCER 直接删除。
    """
    res = DeleteResult(source="opencode", mode=PHYSICAL, key=identity.key, backend="manual")
    db_path = identity.path
    if db_path is None or not db_path.is_file():
        raise FileNotFoundError(f"opencode db not found for session {identity.key}")

    con = _connect_rw(db_path)
    try:
        # 后代子会话（task 工具派生）递归收集——与读取侧 _descendant_ids 同口径。
        ids = [identity.key]
        queue = [identity.key]
        while queue:
            cur_id = queue.pop(0)
            try:
                rows = con.execute(
                    "select id from session where parent_id = ?", (cur_id,)).fetchall()
            except sqlite3.Error:
                rows = []
            for r in rows:
                cid = str(r["id"])
                if cid not in ids:
                    ids.append(cid)
                    queue.append(cid)
        res.children = len(ids) - 1

        marks = ",".join("?" * len(ids))
        tids = tuple(ids)
        with con:
            n = 0
            # 事件溯源底账先删（投影复活源）。
            n += _delete_rows(con, "event", f"aggregate_id in ({marks})", tids, res.warnings)
            n += _delete_rows(con, "event_sequence", f"aggregate_id in ({marks})", tids, res.warnings)
            # 零件表（part 同时挂 session_id；message 走 session_id 级联）。
            n += _delete_rows(con, "part", f"session_id in ({marks})", tids, res.warnings)
            n += _delete_rows(con, "message", f"session_id in ({marks})", tids, res.warnings)
            # 会话级附属表（schema 漂移容忍：不存在即跳过）。
            for aux in ("todo", "session_share", "session_input",
                        "session_context_epoch", "session_message"):
                n += _delete_rows(con, aux, f"session_id in ({marks})", tids, res.warnings)
            # 会话主行最后删。
            n += _delete_rows(con, "session", f"id in ({marks})", tids, res.warnings)
            res.rows = n
    finally:
        con.close()
    return res


# --------------------------------------------------------------------------- #
# antigravity —— CLI 根：官方 `agy conversations clean`；其余根：不支持
# 回退（本机没有 agy / agy 索引里没有该会话）：只删身份所在根的磁盘足迹
# --------------------------------------------------------------------------- #

_AGY_DELETED = re.compile(r"Deleted\s+(\d+)\s+conversation", re.I)
_AGY_NOT_FOUND = re.compile(r'conversation\s+"([^"]+)"\s+not\s+found', re.I)


def _agy_foreign_roots() -> list[Path]:
    """官方命令管不到的数据根：除 CLI 根以外的全部 Antigravity 数据根。

    读取侧「同会话 id 跨根只计一次」——桌面 App / IDE / T3 托管根下的同名副本没有
    官方删除途径，TCER 也不代删，但要如实告诉用户它会继续显示。
    """
    try:
        from tcer.core import paths
        return [r for r in paths.antigravity_roots() if not _same_dir(r, _agy_cli_root())]
    except Exception:  # noqa: BLE001 — 根枚举失败不该让已成功的官方删除报错
        return []


def _agy_foreign_copies(cid: str, roots: list[Path]) -> list[str]:
    return [f"数据根 {root} 下仍有该会话的副本：没有官方删除途径，未删除"
            for root in roots if (root / "conversations" / f"{cid}.db").is_file()]


class _AgyOfficial(NamedTuple):
    """一轮 ``agy conversations clean`` 的全部结局；每批的结果、回退与失败都保留。"""
    results: list[DeleteResult]
    fallback: list[tuple[SessionIdentity, str]]
    errors: list[tuple[str, BaseException]]


_AGY_BATCH = 200      # 一条命令最多带多少个会话 id（命令行长度上限，防超大项目）
_AGY_RETRIES = 3      # 同一个会话因别人「未找到」被重排的次数上限（索引持续不一致时不无休止重试）


def _delete_antigravity_official(identities: list[SessionIdentity]) -> _AgyOfficial | None:
    """官方 ``agy conversations clean --yes <id…>``（同一条命令批量，CLI 1.5.19 起）。

    返回每一批的 ``(结果, 需回退的身份及原因, 失败)``；返回 ``None`` = 本机没有 agy
    或版本过旧没有该子命令（一条都没删成），调用方整体回退到直接删除。

    - 成功：每个身份一条 ``official`` 结果。官方命令按官方规则**保留会话产物**
      （``brain/<id>`` 下的计划、总结等文件），与旧的全量物理删除不同。
    - 官方命令明确报「未找到」的身份（agy 自己的索引里没有，官方命令什么都没
      做）：一条命令里只要有一个未找到 agy 就拒绝整条，所以把它们摘出去、对同批
      其余身份重排；未找到的连同原因交回调用方直接删除。同一个身份最多陪别人
      重排 :data:`_AGY_RETRIES` 次，超过就如实报错（索引在持续变化，不再纠缠）。
    - 其它失败记入 ``errors``，**只标失败的那一批**；后面还没跑的批照常执行——
      前面已经删成功的不能因为后一批失败就从汇报里消失。
    - 按 :data:`_AGY_BATCH` 分批，每批独立走上面的流程。
    """
    exe = _which("agy")
    if not exe:
        return None
    results: list[DeleteResult] = []
    fallback: list[tuple[SessionIdentity, str]] = []
    errors: list[tuple[str, BaseException]] = []
    foreign_roots = _agy_foreign_roots()

    def keys_label(items) -> str:
        items = list(items)
        shown = "、".join(i.key[:8] for i in items[:3])
        return shown if len(items) <= 3 else f"{shown} 等 {len(items)} 个"

    # (身份, 已因别人「未找到」被重排过的次数)
    queue = [(ident, 0) for ident in identities]
    while queue:
        batch, queue = queue[:_AGY_BATCH], queue[_AGY_BATCH:]
        argv = [exe, "conversations", "clean", "--yes", *[i.key for i, _ in batch]]
        try:
            code, out = _run_official(argv)
        except RuntimeError as e:
            # 这条命令行没法安全执行（npm 垫片 + 参数里的 % 等）：只影响这一批
            errors.append((keys_label(i for i, _ in batch), e))
            continue
        except (OSError, subprocess.TimeoutExpired) as e:
            # 官方命令起不来 / 卡到超时：同一个可执行文件，后面的批不会有别的结局。
            # 这一批和没跑到的如实记为失败并停下，已经删成功的批次照常带回。
            errors.append((keys_label([i for i, _ in batch] + [i for i, _ in queue]), e))
            break
        if code == 0:
            shown = _display_command(argv)
            m = _AGY_DELETED.search(out)
            reported = int(m.group(1)) if m else None
            for ident, _ in batch:
                res = DeleteResult(source="antigravity", mode=OFFICIAL, key=ident.key,
                                   backend="official", command=shown, rows=1)
                if reported is not None and reported < len(batch):
                    res.warnings.append(
                        f"官方命令报告删除 {reported} 个会话，少于传入的 {len(batch)} 个")
                res.warnings.extend(_agy_foreign_copies(ident.key, foreign_roots))
                results.append(res)
            continue
        failed = f"agy conversations clean 失败（退出码 {code}）：{_brief(out)}"
        if _UNKNOWN_SUBCOMMAND.search(out):
            if not results:
                return None                   # 一条都没删成：整体回退到直接删除
            errors.append((keys_label(i for i, _ in batch), RuntimeError(failed)))
            break                             # 同一个可执行文件：后面的批也不会有
        # 只认本批里的 id：报的未找到一个都不在本批 = 这条输出对不上号，重排也不会有进展
        missing = set(_AGY_NOT_FOUND.findall(out)) & {i.key for i, _ in batch}
        if not missing:
            errors.append((keys_label(i for i, _ in batch), RuntimeError(failed)))
            continue
        requeue: list[tuple[SessionIdentity, int]] = []
        stuck: list[SessionIdentity] = []
        for ident, tries in batch:
            if ident.key in missing:
                fallback.append((ident, "agy 的会话索引里没有这个会话，已由 TCER 直接删除"))
            elif tries >= _AGY_RETRIES:
                stuck.append(ident)
            else:
                requeue.append((ident, tries + 1))
        if stuck:
            errors.append((keys_label(stuck), RuntimeError(failed)))
        queue = requeue + queue
    return _AgyOfficial(results, fallback, errors)


def _delete_antigravity(identity: SessionIdentity) -> DeleteResult:
    """【回退】直接删除 conversation 在**所在数据根**的全部磁盘足迹，子会话级联。

    只在本机没有可用的 ``agy conversations clean``、或 agy 索引里没有该会话
    （孤儿会话库文件）时走这里。同会话 id 可在多个根各有副本，但其它根是否有
    副本是各自的删除裁决（桌面 App 根会被应用重建，不代删）——这里只清身份
    所在的根。后代子会话（``subagent_dbs`` 折叠口径）级联删除。
    """
    from tcer.core import antigravity_reader as agy

    res = DeleteResult(source="antigravity", mode=PHYSICAL, key=identity.key,
                       backend="manual")
    cid = identity.key
    if not cid and identity.path is not None:
        cid = identity.path.stem
    if not cid:
        raise FileNotFoundError("cannot resolve antigravity conversation id")
    res.key = cid

    # 族 = 目标 + 全部后代（折叠口径同读取侧）。
    family: set[str] = {cid}
    if identity.path is not None and identity.path.is_file():
        try:
            for sub in agy.subagent_dbs(identity.path):
                family.add(sub.stem)
        except Exception:  # noqa: BLE001 — 父索引瞬时失败不阻断主删除
            res.warnings.append("子代理索引读取失败，仅删除主会话")
    res.children = len(family) - 1

    path = _as_path(identity.path)
    if path is not None:
        roots = [path.parent.parent]          # <root>/conversations/<cid>.db → <root>
    else:
        roots = agy.antigravity_roots()
    removed = res.removed
    found_any = False
    for member in sorted(family):
        for root in roots:
            conv = root / "conversations" / f"{member}.db"
            base_files = [conv,
                          conv.with_name(conv.name + "-wal"),
                          conv.with_name(conv.name + "-shm")]
            hit = False
            for f in base_files:
                if f.is_file():
                    f.unlink()      # 占用中（Language Server）→ OSError 抛给上层
                    removed.append(f)
                    hit = True
            if hit:
                found_any = True
            # 产物目录/文件（缺失即跳过；失败记警告不阻断）。
            for artifact in (root / "brain" / member,
                             root / "scratch" / "teamwork" / member):
                try:
                    if artifact.is_dir():
                        shutil.rmtree(artifact)
                        removed.append(artifact)
                except OSError as e:
                    res.warnings.append(f"{artifact.name}: {e}")
            for artifact in (root / "annotations" / f"{member}.pbtxt",
                             root / "implicit" / f"{member}.pb",
                             root / "presence" / f"{member}.lock"):
                try:
                    if artifact.is_file():
                        artifact.unlink()
                        removed.append(artifact)
                except OSError as e:
                    res.warnings.append(f"{artifact.name}: {e}")
            # summaries 行族（summaries 库按根独立）。
            res.rows += _delete_antigravity_summaries(root, member, res.warnings)

    if not found_any and res.rows == 0 and not removed:
        raise FileNotFoundError(f"antigravity conversation '{cid}' not found on disk")
    return res


def _delete_antigravity_summaries(root: Path, cid: str, warnings: list[str]) -> int:
    """清 summaries 库中该会话的行（summaries/parents/FTS）。失败仅警告。"""
    db = root / "conversation_summaries.db"
    if not db.is_file():
        return 0
    n = 0
    try:
        con = _connect_rw(db)
    except sqlite3.Error as e:
        warnings.append(f"summaries 打开失败: {e}")
        return 0
    try:
        with con:
            n += _delete_rows(con, "conversation_summaries",
                              "conversation_id = ?", (cid,), warnings)
            n += _delete_rows(con, "conversation_parents",
                              "conversation_id = ? or parent_id = ?", (cid, cid), warnings)
            # FTS5 虚拟表支持 DELETE（外部内容表由触发器同步）。
            if _has_table(con, "conversations_fts"):
                try:
                    cur = con.execute(
                        "delete from conversations_fts where conversation_id = ?", (cid,))
                    n += cur.rowcount if cur.rowcount and cur.rowcount > 0 else 0
                except sqlite3.Error as e:
                    warnings.append(f"conversations_fts: {e}")
    except sqlite3.Error as e:
        warnings.append(f"summaries: {e}")
    finally:
        con.close()
    return n


# --------------------------------------------------------------------------- #
# devin —— 本地物理删除 / 云端隐藏
# --------------------------------------------------------------------------- #

def _delete_devin(identity: SessionIdentity) -> DeleteResult:
    """devin 本地会话物理删除；云端会话走隐藏（本地无权删云端数据）。

    本地计量会话（sessions.db 行）必须连镜像转录一起删——否则行消失后转录
    不再被「sessions.db 权威」去重规则跳过，会在 TCER 复活成转录会话卡。
    转录索引键（state.vscdb）删除失败仅警告：文件没了索引自然悬空，读取侧
    本来就跳过缺文件的索引条目。
    """
    if identity.cloud:
        hidden_store.hide_session("devin", identity.key,
                                  project=identity.project, title=identity.title)
        return DeleteResult(source="devin", mode=HIDDEN, key=identity.key)

    res = DeleteResult(source="devin", mode=PHYSICAL, key=identity.key, backend="manual")

    if identity.kind == "db":
        db_path = identity.path
        if db_path is None or not db_path.is_file():
            raise FileNotFoundError(f"devin sessions.db not found for {identity.key}")
        con = _connect_rw(db_path)
        try:
            with con:
                n = 0
                for tbl in ("message_nodes", "tool_call_state", "subagent_heads",
                            "session_window_tools", "live_row_times",
                            "rendered_commits", "prompt_history"):
                    n += _delete_rows(con, tbl, "session_id = ?", (identity.key,), res.warnings)
                n += _delete_rows(con, "sessions", "id = ?", (identity.key,), res.warnings)
                res.rows = n
        finally:
            con.close()
        # 镜像转录：devin-cli/<session id> 索引键（桌面端 fork 视图的镜像）。
        _delete_devin_transcript(identity.key, res)
        return res

    # 本地转录会话（acp）：删文件 + 索引键。
    if identity.path is not None and identity.path.is_file():
        identity.path.unlink()
        res.removed.append(identity.path)
    elif identity.path is not None:
        raise FileNotFoundError(f"devin transcript not found: {identity.path}")
    _delete_devin_ms_key(identity.key, res, ms_key=identity.ms_key)
    return res


def _delete_devin_transcript(session_id: str, res: DeleteResult) -> None:
    """删除 db 会话的镜像转录（devin-cli/<sid> 索引 + 文件）。缺失即跳过。"""
    from tcer.core import devin_reader
    ms_key = f"devin-cli/{session_id}"
    try:
        store = devin_reader._message_store()
    except Exception:  # noqa: BLE001
        return
    val = store.get(ms_key)
    if not val:
        return
    acp = devin_reader._acp_db_for(str(val.get("uuid") or ""))
    if acp is not None and acp.is_file():
        try:
            acp.unlink()
            res.removed.append(acp)
        except OSError as e:
            res.warnings.append(f"镜像转录删除失败: {e}")
    _delete_devin_ms_key(session_id, res, ms_key=ms_key)


def _delete_devin_ms_key(key: str, res: DeleteResult, *, ms_key: str = "") -> None:
    """从 state.vscdb 删除转录索引键（best-effort；桌面端占用时跳过）。"""
    from tcer.core import devin_reader
    if not ms_key:
        # 按 uuid 反查 acp 索引键（转录会话 key 即 uuid hash）。
        try:
            for k, v in devin_reader._message_store().items():
                if str(v.get("uuid") or "") == key:
                    ms_key = k
                    break
        except Exception:  # noqa: BLE001
            return
    if not ms_key:
        return
    full_key = devin_reader._MS_STORE_PREFIX + ms_key
    for db_path in devin_reader._global_state_dbs():
        if not db_path.is_file():
            continue
        try:
            con = _connect_rw(db_path)
            try:
                with con:
                    con.execute("delete from ItemTable where key = ?", (full_key,))
            finally:
                con.close()
        except sqlite3.Error as e:
            res.warnings.append(f"转录索引清理失败: {e}")


# --------------------------------------------------------------------------- #
# t3 —— 隐藏
# --------------------------------------------------------------------------- #

def _delete_t3(identity: SessionIdentity) -> DeleteResult:
    hidden_store.hide_session("t3", identity.key,
                              project=identity.project, title=identity.title)
    return DeleteResult(source="t3", mode=HIDDEN, key=identity.key)


# --------------------------------------------------------------------------- #
# claude —— 项目级官方 `claude purge`（单会话没有官方命令：直接删除）
# --------------------------------------------------------------------------- #

_CLAUDE_PURGE_MISS = re.compile(r"No Claude Code project data found", re.I)


def _claude_session_cwd(path: Path | None) -> str:
    """会话记录的工作目录——``claude purge`` 以它定位项目数据；读不出返回空串。"""
    if path is None:
        return ""
    try:
        from tcer.core import reader as claude_reader
        return claude_reader.read_session_meta(path).cwd or ""
    except Exception:  # noqa: BLE001 — 读不出 cwd 的会话归不到任何 purge 目标
        return ""


def _group_claude_by_cwd(idents: list[SessionIdentity]) -> list[tuple[str, list[SessionIdentity]]]:
    """按会话记录的工作目录分组（保持首次出现顺序）。

    键用原始字符串、不做大小写归一：``C:\\X`` 与 ``c:\\x`` 是两个不同的项目
    hash 目录（Windows 上 TCER 把它们并成一张卡），``claude purge`` 各删各的。
    """
    groups: dict[str, list[SessionIdentity]] = {}
    for ident in idents:
        groups.setdefault(_claude_session_cwd(ident.path), []).append(ident)
    return list(groups.items())


def _claude_default_root() -> Path:
    """不带 ``CLAUDE_CONFIG_DIR`` 启动时 Claude Code 用的配置目录（``~/.claude``）。"""
    return Path.home() / ".claude"


def _claude_purge_argv(cwd: str) -> list[str] | None:
    """可执行的 ``claude purge -y <项目路径>``。

    没有 claude、读不出工作目录、或路径没法安全传给它（npm 垫片 + ``%`` 等）时
    返回 ``None``——官方命令管不到这组会话。
    """
    exe = _which("claude") if cwd else None
    if not exe:
        return None
    argv = [exe, "purge", "-y", cwd]
    return None if _official_unpassable(argv) else argv


def _claude_purge_env(root: Path | None) -> dict[str, str] | None:
    """``claude purge`` 子进程的环境变量；``None`` = 原样继承 TCER 自己的。

    Claude Code 不带 ``CLAUDE_CONFIG_DIR`` 启动时配置文件是 ``~/.claude.json``，
    带了则变成 ``<根>/.claude.json``（实测 2.1.353）。purge 改写的是它自己认定的
    那份配置，所以子进程的环境必须和**产生这些会话的 Claude Code** 一致：

    - 会话在真正的默认根 ``~/.claude``：那里的会话是不带变量启动的 Claude Code
      写的，子进程环境里必须**去掉**这个变量。不能拿 ``paths._claude_dir()`` 当
      「默认根」——它跟着 TCER 自己的环境走：TCER 从 cc-switch 隔离终端启动（或
      变量是用户级的）时它是别的目录，于是 ``~/.claude`` 被当成「自定义根」而被设上
      变量，真正的 ``~/.claude.json`` 条目删不掉，还凭空多出一份
      ``~/.claude/.claude.json``。
    - 会话在自定义配置根（``.claude-proxy`` 等）：把变量指到该根。
    - TCER 自己的变量正好指向该根：原样继承（与那边的 Claude Code 同一环境）。
    """
    if root is None:
        return None
    cur = os.environ.get("CLAUDE_CONFIG_DIR")
    if cur and _same_dir(cur, root):
        return None
    if not _same_dir(root, _claude_default_root()):
        return {**os.environ, "CLAUDE_CONFIG_DIR": str(root)}
    if not cur:
        return None
    env = dict(os.environ)
    env.pop("CLAUDE_CONFIG_DIR", None)
    return env


def _delete_claude_manually(members: list[SessionIdentity], why: str,
                            results: list[DeleteResult],
                            errors: list[tuple[str, BaseException]]) -> None:
    """官方命令管不到的一组会话改为直接删除，结果里写明原因。"""
    for ident in members:
        try:
            res = _delete_jsonl_family(ident)
        except Exception as e:  # noqa: BLE001 — 单个失败不阻断其余
            errors.append((ident.key, e))
            continue
        res.reason = why
        results.append(res)


def project_official_commands(ref, idents) -> list[str]:
    """项目批量删除将执行的官方命令（确认框如实展示）；空列表 = 没有项目级官方命令。

    只做静态判断、不运行任何命令。目前只有 Claude 项目有项目级官方命令：每个
    会话记录过的工作目录一条 ``claude purge``。
    """
    if (getattr(ref, "source", None) or "claude") != "claude":
        return []
    out: list[str] = []
    for cwd, _ in _group_claude_by_cwd(list(idents)):
        argv = _claude_purge_argv(cwd)
        if argv is not None:
            out.append(_display_command(argv))
    return out


def _delete_claude_project(ref, idents: list[SessionIdentity], results: list[DeleteResult],
                           errors: list[tuple[str, BaseException]]) -> list[SessionIdentity]:
    """Claude 项目整体走官方 ``claude purge -y <项目路径>``，返回需调用方直接删除的身份。

    ``claude purge``（2.1.126 起）按项目路径删除该项目的全部数据——对话记录
    （含自动记忆 ``memory/``）、每会话的 ``tasks/``、``debug/``、``file-history/``、
    配置文件里的项目条目、输入历史中该项目的行——并由 Claude Code 自己同步索引。
    ``-y`` 免确认：TCER 的确认框已经问过，且子进程没有终端可读。

    - 子进程的 ``CLAUDE_CONFIG_DIR`` 见 :func:`_claude_purge_env`：**默认根绝不能
      带这个变量**，自定义根必须带。
    - 官方 purge 不动 ``session-env/`` 与 ``shell-snapshots/``，TCER 也不代删。
    - 「没有该项目数据」（路径与 hash 目录对不上等）→ 这一组的会话改为直接删除；
      版本过旧没有 ``purge`` 子命令 → 这一组及之后的全部交回调用方；
      其它失败不回退（可能已部分删除），记入 ``errors``。
    """
    from tcer.core.paths import ref_root

    if not _which("claude"):
        return list(idents)
    env = _claude_purge_env(ref_root(ref))
    leftover: list[SessionIdentity] = []
    groups = _group_claude_by_cwd(idents)
    for n, (cwd, members) in enumerate(groups):
        argv = _claude_purge_argv(cwd)
        if argv is None:
            if not cwd:
                leftover.extend(members)     # 读不出工作目录：官方命令无从定位
                continue
            # 有 claude，但这个路径没法安全传给它（npm 垫片 + % 等）
            why = _official_unpassable([_which("claude") or "", "purge", "-y", cwd])
            _delete_claude_manually(members, f"{why}，已由 TCER 直接删除", results, errors)
            continue
        code, out = _run_official(argv, env=env)
        if _UNKNOWN_SUBCOMMAND.search(out):
            # 只会在第一条命令出现（同一个可执行文件）；已成功的组不重复处理。
            leftover.extend(members)
            leftover.extend(i for _, later in groups[n + 1:] for i in later)
            break
        if _CLAUDE_PURGE_MISS.search(out):
            # 不看退出码：没命中就不算「已删除」（2.1.353 未命中时退出码是 1）。
            _delete_claude_manually(
                members, "claude purge 没有找到该路径的项目数据，已由 TCER 直接删除",
                results, errors)
            continue
        if code == 0:
            results.append(DeleteResult(source="claude", mode=OFFICIAL, key=cwd,
                                        backend="official", command=_display_command(argv),
                                        rows=len(members)))
            continue
        errors.append((cwd, RuntimeError(
            f"claude purge 失败（退出码 {code}）：{_brief(out)}")))
    return leftover


# --------------------------------------------------------------------------- #
# 统一入口
# --------------------------------------------------------------------------- #

def _unsupported_result(identity: SessionIdentity) -> DeleteResult:
    return DeleteResult(source=identity.source or "claude", mode=UNSUPPORTED,
                        key=identity.key, reason=unsupported_reason(identity))


def _official_fallback_reason(identity: SessionIdentity) -> str:
    """回退到直接删除的原因，接成「…，已由 TCER 直接删除」。

    先看静态原因（没装、线程 id 不是 UUID）；静态上应该有官方命令却没执行成，
    只可能是版本过旧、没有这个子命令。
    """
    legacy = {"codex": "本机的 codex 没有 delete 子命令（版本过旧）",
              "antigravity": "本机的 agy 没有 conversations clean 子命令（版本过旧）"}
    why = official_unavailable_reason(identity) or legacy.get(
        identity.source or "claude", "本机没有可用的官方命令")
    return f"{why}，已由 TCER 直接删除"


def _delete_one(identity: SessionIdentity) -> DeleteResult:
    """单个会话的删除（``unsupported`` 与 antigravity 的批量官方路径由调用方先行分流）。"""
    src = identity.source or "claude"
    if src in ("claude", "omp", "pi"):
        return _delete_jsonl_family(identity)
    if src == "codex":
        res = _delete_codex_official(identity)
        if res is not None:
            return res
        res = _delete_codex(identity)
        res.reason = _official_fallback_reason(identity)
        return res
    if src == "opencode":
        return _delete_opencode(identity)
    if src == "antigravity":
        return _delete_antigravity(identity)
    if src == "devin":
        return _delete_devin(identity)
    if src == "t3":
        return _delete_t3(identity)
    raise ValueError(f"unknown source for deletion: {src}")


def delete_sessions(identities: list[SessionIdentity],
                    ) -> tuple[list[DeleteResult], list[tuple[str, BaseException]]]:
    """批量删除会话，单个失败不阻断其余。返回 ``(结果, 失败列表)``。

    失败项是 ``(标签, 异常)``，标签为会话定位键，供界面如实呈现。
    ``unsupported`` 的身份不抛错，返回带 ``reason`` 的结果。Antigravity CLI 根的
    身份合并成一条官方命令执行。
    """
    results: list[DeleteResult] = []
    errors: list[tuple[str, BaseException]] = []
    single: list[SessionIdentity] = []
    agy_batch: list[SessionIdentity] = []
    for ident in identities:
        mode = deletion_mode(ident)
        if mode == UNSUPPORTED:
            results.append(_unsupported_result(ident))
        elif ident.source == "antigravity":
            agy_batch.append(ident)
        else:
            single.append(ident)
    for ident in single:
        try:
            results.append(_delete_one(ident))
        except Exception as e:  # noqa: BLE001 — 单个失败不阻断其余删除
            errors.append((ident.key, e))
    if agy_batch:
        # 每一批的结局都保留：前面删成功的不能因为后一批失败就从汇报里消失。
        handled = _delete_antigravity_official(agy_batch)
        if handled is None:
            fallback = [(i, _official_fallback_reason(i)) for i in agy_batch]
        else:
            results.extend(handled.results)
            errors.extend(handled.errors)
            fallback = handled.fallback
        for ident, why in fallback:
            try:
                res = _delete_antigravity(ident)
            except Exception as e:  # noqa: BLE001
                errors.append((ident.key, e))
                continue
            res.reason = why
            results.append(res)
    return results, errors


def delete_session_identity(identity: SessionIdentity) -> DeleteResult:
    """删除一个会话（模式见 :func:`deletion_mode`）。失败抛异常，由调用方呈现。"""
    results, errors = delete_sessions([identity])
    if errors:
        raise errors[0][1]
    return results[0]


def delete_project_sessions(ref, idents: list[SessionIdentity] | None = None,
                            ) -> tuple[list[DeleteResult], list[tuple[str, BaseException]]]:
    """删除项目的全部会话（GUI「删除项目全部会话」）。

    Claude 项目整体走官方 ``claude purge``；其余源逐会话裁决（见
    :func:`delete_sessions`）。``idents`` 应传入确认框当时枚举的身份——确认与
    执行用同一份清单，期间新增的会话不会被误删。
    """
    if idents is None:
        idents = session_identities(ref)
    results: list[DeleteResult] = []
    errors: list[tuple[str, BaseException]] = []
    todo: list[SessionIdentity] = []
    for ident in idents:
        if deletion_mode(ident) == UNSUPPORTED:
            results.append(_unsupported_result(ident))
        else:
            todo.append(ident)
    if todo and (getattr(ref, "source", None) or "claude") == "claude":
        todo = _delete_claude_project(ref, todo, results, errors)
    more_results, more_errors = delete_sessions(todo)
    return results + more_results, errors + more_errors


def visible_session_count(ref) -> int:
    """项目当前**可见**会话数：物理存在的会话减去 TCER 级隐藏。

    GUI 两处理消费：①删除后判断项目是否已空（决定重算还是刷新列表）；
    ②项目列表过滤「会话全隐藏」的项目卡。枚举失败按 0 处理（等同空项目）。
    """
    try:
        idents = session_identities(ref)
    except Exception:  # noqa: BLE001 — 读不了的库视为无会话（同 project_has_sessions 口径）
        return 0
    if not idents:
        return 0
    hidden = hidden_store.hidden_keys(ref.source or "claude")
    if not hidden:
        return len(idents)
    return sum(1 for i in idents if i.key not in hidden)


def session_identities(ref) -> list[SessionIdentity]:
    """枚举项目全部可删除会话身份（项目级批量删除用）。

    与读取侧同一枚举口径（子代理/快照不独立成条——随主会话级联删除）。
    """
    source = ref.source or "claude"
    if source == "claude":
        from tcer.core import reader as claude_reader
        from tcer.core.paths import ref_root
        root = ref_root(ref)
        files = claude_reader.discover_jsonl(ref.key, roots=[root] if root is not None else None)
        out = []
        for f in files:
            if claude_reader.is_subagent(f) or f.name == "journal.jsonl":
                continue
            out.append(SessionIdentity(
                source="claude", key=f.stem, path=f, project=ref.key,
                config_root=ref.config_root))
        return out
    if source == "codex":
        from tcer.core import codex_reader
        out = []
        for f in codex_reader.sessions_for_project(ref):
            key = ""
            try:
                meta = codex_reader.read_session_meta(f)
                key = meta.session_id or ""
            except Exception:  # noqa: BLE001
                pass
            if not key:
                pl = codex_reader._head_payload(f)
                key = codex_reader._first_str(pl.get("id"), pl.get("session_id")) if pl else ""
            if key:
                out.append(SessionIdentity(source="codex", key=key, path=f, project=ref.key))
        return out
    if source in ("omp", "pi"):
        from tcer.core import omp_reader, pi_reader
        mod = omp_reader if source == "omp" else pi_reader
        # key 口径与 adapter session_key / identity_from_meta 一致（session_id
        # 优先、stem 兜底）——hidden_store 键必须落在 analyze 过滤的同一命名
        # 空间，否则隐藏会话在统计中复活。stem 形如 `<ts>_<uuid>`，与内容
        # session_id（`<uuid>`）不同，禁止直接用 stem。
        out = []
        for f in mod.sessions_for_project(ref):
            key = ""
            try:
                key = mod.read_session_meta(f).session_id or ""
            except Exception:  # noqa: BLE001 — 头读失败退化 stem（同 adapter 兜底）
                pass
            out.append(SessionIdentity(source=source, key=key or f.stem, path=f,
                                       project=ref.key))
        return out
    if source == "opencode":
        from tcer.core import opencode_reader
        return [SessionIdentity(source="opencode", key=sid, path=ref.path, project=ref.key)
                for sid in opencode_reader.sessions_for_project(ref)]
    if source == "antigravity":
        from tcer.core import antigravity_reader
        return [SessionIdentity(source="antigravity", key=p.stem, path=p, project=ref.key)
                for p in antigravity_reader.discover_sessions(ref)]
    if source == "devin":
        from tcer.core import devin_reader
        return [SessionIdentity(
            source="devin", key=h.key, path=h.db_path, kind=h.kind,
            cloud=h.cloud, ms_key=h.ms_key, project=ref.key)
            for h in devin_reader.sessions_for_project(ref)]
    if source == "t3":
        from tcer.core import t3_reader
        return [SessionIdentity(source="t3", key=tid, path=ref.path, project=ref.key)
                for tid in t3_reader.sessions_for_project(ref)]
    return []
