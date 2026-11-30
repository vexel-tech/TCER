"""会话/项目删除 SSOT：物理删除优先，无法安全物理删除的走 TCER 级隐藏。

各源删除语义（2026-11 裁决，用户显式选择「尽量物理删除」）：

| 源 | 方式 | 删除内容 |
|---|---|---|
| claude | 物理 | ``<sid>.jsonl`` + ``<sid>/`` 子代理目录 + ``file-history/<sid>/``；空项目 hash 目录一并移除 |
| codex | 物理 | 线程全部累积快照（``.jsonl``/``.jsonl.zst``）+ 后代子代理线程快照；``session_index.jsonl`` 残行清扫 |
| omp/pi | 物理 | ``<ts>_<sid>.jsonl`` + 同名子代理子目录；空的项目编码目录一并移除 |
| opencode | 物理 | SQLite 行：session/message/part/todo/share/input/epoch + 事件溯源表 event/event_sequence（防复活），后代子会话级联 |
| antigravity | 物理 | ``conversations/<uuid>.db*`` + brain/annotations/implicit/scratch 产物 + summaries 行 + FTS，跨根副本一并清理，子会话级联 |
| devin 本地 | 物理 | sessions.db 行族（sessions/message_nodes/tool_call_state/subagent_heads/session_window_tools）+ 镜像转录文件与索引键 |
| devin 云端 | 隐藏 | 云端数据本地无权删除（删除会重新同步复活）→ hidden_store |
| t3 | 隐藏 | 事件溯源投影：删投影行会被事件流重建复活 → hidden_store |

设计要点：

- 删除身份 :class:`SessionIdentity` 统一承载单会话删除（GUI 右键）与项目批量
  删除（枚举）两条路径；身份尽量取自磁盘路径/库行，与读取侧同一口径。
- 物理删除失败抛 ``OSError``/``sqlite3.Error``，由 GUI 层提示；部分残留清理
  （索引清扫、空目录移除）失败只记 ``warnings``，不让主删除失败。
- SQLite 源统一可写连接 + busy_timeout（应用运行中也能安全事务写入，但确认
  弹窗会建议先关闭对应应用）。
"""
from __future__ import annotations

import os
import shutil
import sqlite3
from dataclasses import dataclass, field
from pathlib import Path

from tcer.core import hidden_store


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
    mode: str                              # "physical" / "hidden"
    key: str = ""
    removed: list[Path] = field(default_factory=list)   # 实际移除的文件/目录
    rows: int = 0                          # 删除的数据库行数
    warnings: list[str] = field(default_factory=list)   # 非致命残留清理失败
    children: int = 0                      # 一并删除的子代理/后代会话数


# --------------------------------------------------------------------------- #
# 模式判定
# --------------------------------------------------------------------------- #

def deletion_mode(identity: SessionIdentity) -> str:
    """``physical`` 或 ``hidden``——该身份走哪种删除。"""
    if identity.source == "t3":
        return "hidden"
    if identity.source == "devin":
        return "hidden" if identity.cloud else "physical"
    return "physical"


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

def _delete_jsonl_family(identity: SessionIdentity) -> DeleteResult:
    """删除主 jsonl + 同名 stem 子目录（子代理），随后做空目录残留清扫。

    claude/omp/pi 三源同构：``<dir>/<stem>.jsonl`` + ``<dir>/<stem>/``。
    claude 额外清理 ``<root>/file-history/<sid>/``；项目 hash 目录（claude）
    或编码目录（omp/pi）掏空后一并移除。
    """
    res = DeleteResult(source=identity.source, mode="physical", key=identity.key)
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
    if main.is_file():
        main.unlink()
        removed.append(main)
    if session_dir.is_dir():
        shutil.rmtree(session_dir)
        removed.append(session_dir)
        res.children = 1   # 目录存在即视为含子代理/附属数据（粗粒度）

    if identity.source == "claude":
        # file-history/<sid>/ 是会话的文件变更备份（路径含 session id，可安全归因）。
        proj_dir = main.parent                       # <root>/projects/<hash>
        root = proj_dir.parent.parent                # <root>
        fh = root / "file-history" / sid
        try:
            if fh.is_dir():
                shutil.rmtree(fh)
                removed.append(fh)
        except OSError as e:
            res.warnings.append(f"file-history 清理失败: {e}")
        # 掏空的项目 hash 目录一并移除（非空则自动保留——rmdir 语义保证）。
        _rmdir_if_empty(proj_dir, removed)
    else:
        # omp/pi：掏空的编码目录移除；changes.jsonl journal 非会话数据，存在即不空。
        _rmdir_if_empty(main.parent, removed)

    return res


# --------------------------------------------------------------------------- #
# codex —— 线程族快照删除
# --------------------------------------------------------------------------- #

def _delete_codex(identity: SessionIdentity) -> DeleteResult:
    """删除线程全部累积快照 + 后代子代理线程快照，并清扫 session_index 残行。

    resume 每写一个新 rollout 文件都重放全量历史（同一线程 id 多个快照），
    子代理线程又是独立 rollout——必须按线程族（而非单文件）删除才不残留。
    """
    import json as _json

    from tcer.core import codex_reader
    from tcer.core.paths import codex_sessions_dir

    res = DeleteResult(source="codex", mode="physical", key=identity.key)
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
    """
    res = DeleteResult(source="opencode", mode="physical", key=identity.key)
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
# antigravity —— 会话 db 文件 + summaries 行 + 产物目录（跨根）
# --------------------------------------------------------------------------- #

def _delete_antigravity(identity: SessionIdentity) -> DeleteResult:
    """删除 conversation 全部磁盘足迹，跨根副本一并清理，子会话级联。

    同会话 id 可在多个根（CLI/桌面 App/IDE）各有副本（读取侧「同会话 id 跨根
    只计一次」）——只删一个根会让另一根的副本在 TCER 复活，故跨根清扫。
    后代子会话（``subagent_dbs`` 折叠口径）级联删除。
    """
    from tcer.core import antigravity_reader as agy

    res = DeleteResult(source="antigravity", mode="physical", key=identity.key)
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
        return DeleteResult(source="devin", mode="hidden", key=identity.key)

    res = DeleteResult(source="devin", mode="physical", key=identity.key)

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
    return DeleteResult(source="t3", mode="hidden", key=identity.key)


# --------------------------------------------------------------------------- #
# 统一入口
# --------------------------------------------------------------------------- #

def delete_session_identity(identity: SessionIdentity) -> DeleteResult:
    """删除一个会话（物理或隐藏，按源裁决）。失败抛异常，由调用方呈现。"""
    src = identity.source or "claude"
    if src in ("claude", "omp", "pi"):
        return _delete_jsonl_family(identity)
    if src == "codex":
        return _delete_codex(identity)
    if src == "opencode":
        return _delete_opencode(identity)
    if src == "antigravity":
        return _delete_antigravity(identity)
    if src == "devin":
        return _delete_devin(identity)
    if src == "t3":
        return _delete_t3(identity)
    raise ValueError(f"unknown source for deletion: {src}")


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
