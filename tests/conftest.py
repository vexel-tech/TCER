"""Shared fixtures for TCER tests.

Provides common factory functions and fixtures to avoid duplication across
test files. All test files can import from here instead of defining their
own helper functions.

Usage:
    from conftest import _usage, _assistant

    def test_something(make_session):
        p = make_session([_assistant(_usage(10, 0, 0, 5))])
        result = reader.aggregate_usage(p)
"""
from __future__ import annotations

import json
import os
import sys
from pathlib import Path

import pytest


# --------------------------------------------------------------------------- #
# Windows：GUI 测试在不可见的桌面上运行
# --------------------------------------------------------------------------- #
# 冒烟测试要拿真实的窗口尺寸和映射状态，窗口必须真的映射；而映射出来的窗口会一个
# 接一个弹到屏幕上、抢走焦点。不能靠 withdraw 把窗口藏起来——Windows 上撤回的窗口
# 拿不到布局（首次布局按窗口当时的 1x1 把子控件全裁成 1 像素，之后也不重排），测试
# 就失去了意义。做法是把 pytest 整个进程放到一张不可见的桌面上：窗口照常创建、
# 布局、映射，Tk 看到的和真屏幕一样（实测 winfo_* 、viewable、屏幕尺寸、进程内焦点
# 都正常），但这张桌面上没有前台窗口（GetForegroundWindow 恒为 0，抢不到焦点），
# 任务栏上也不显示。这是 Xvfb 在 Windows 上的等价物，只在进程启动时指定一次，
# 各测试文件不用改。
#
#   TCER_TESTS_VISIBLE=1   关闭本机制，窗口显示在桌面上（逐个调试界面时用）
#
# 隐藏桌面与用户桌面同属一个窗口站、共用系统剪贴板，所以另把剪贴板换成进程内的
# 假实现（见 _clipboard_isolated）——复制类测试此前每跑一遍都会覆盖用户的剪贴板。
_HIDDEN_DESKTOP_PREFIX = "TCER_pytest"
# 这些模块在场，说明是 IDE / 调试器在进程内驱动 pytest（靠进程内的插件回报结果），
# 换成子进程它们就拿不到结果——保持原样运行。
_IDE_MODULES = ("debugpy", "pydevd", "pydevd_plugins", "ptvsd", "vscode_pytest")


def _thread_desktop_name() -> str:
    """当前线程所在桌面的名字（取不到返回空串）。"""
    import ctypes
    from ctypes import wintypes

    user32 = ctypes.windll.user32
    kernel32 = ctypes.windll.kernel32
    user32.GetThreadDesktop.restype = wintypes.HANDLE
    user32.GetUserObjectInformationW.argtypes = [
        wintypes.HANDLE, ctypes.c_int, wintypes.LPVOID, wintypes.DWORD, ctypes.POINTER(wintypes.DWORD)]
    handle = user32.GetThreadDesktop(kernel32.GetCurrentThreadId())
    buf = ctypes.create_unicode_buffer(256)
    got = wintypes.DWORD()
    if not user32.GetUserObjectInformationW(handle, 2, buf, ctypes.sizeof(buf), ctypes.byref(got)):
        return ""
    return buf.value


def _hidden_desktop_opt_out() -> str:
    """隐藏桌面机制被有意关掉的原因；空串表示没有理由不生效。"""
    if sys.platform != "win32":
        return "非 Windows"
    if os.environ.get("TCER_TESTS_VISIBLE") == "1":
        return "TCER_TESTS_VISIBLE=1 主动关闭"
    if any(name == mod or name.startswith(mod + ".") for name in sys.modules for mod in _IDE_MODULES):
        return "IDE / 调试器在进程内驱动 pytest"
    return ""


def _pytest_is_main_program() -> bool:
    """pytest 是不是这个进程的主程序（python -m pytest / pytest.exe）。

    嵌在别的程序里跑时（脚本调 pytest.main()、python -c 里转调 runpy）换成子进程会打断
    调用方，这里不换——窗口会显示在桌面上，由 test_harness 报错提醒，不静默放过。
    """
    main = sys.modules.get("__main__")
    entry = os.path.basename(str(getattr(main, "__file__", "") or "")).lower()
    return entry in ("__main__.py", "pytest.py") or "pytest" in entry


def _hidden_desktop_applies() -> bool:
    """本次运行是否落在隐藏桌面上：pytest 是主程序、不是 IDE / 调试器驱动、没有主动关闭。"""
    return not _hidden_desktop_opt_out() and _pytest_is_main_program()


# 子进程优先级：默认不变；后台跑长测试时可设 TCER_TEST_PRIORITY=below / idle，把 CPU 让给
# 手头的活（测试变慢，人不卡）。
_PRIORITY_CLASSES = {"below": 0x00004000, "idle": 0x00000040}       # BELOW_NORMAL / IDLE_PRIORITY_CLASS


def _reexec_on_hidden_desktop(config) -> None:
    """pytest 作为主程序启动时，在隐藏桌面上再起一个自己并转发退出码；本进程随即退出。

    必须在 ``pytest_configure`` 里做：pytest 是**先启动全局输出捕获、再加载
    conftest** 的，此时本进程的标准句柄指向它的临时捕获文件。直接把它们交给子进程，
    子进程的输出会全部写进那个文件，而本进程随即退出，没人把它吐出来——退出码对了，
    屏幕上却什么都没有。所以先挂起捕获，取回真正的标准句柄。
    """
    if not _hidden_desktop_applies():
        return
    capture = None
    try:
        import ctypes
        import subprocess
        from ctypes import wintypes

        if _thread_desktop_name().startswith(_HIDDEN_DESKTOP_PREFIX):
            return                                  # 已经在隐藏桌面上（子进程 / 测试自己再起的 pytest）
        capture = config.pluginmanager.get_plugin("capturemanager")
        if capture is not None:
            capture.suspend_global_capture()        # 标准句柄换回真正的 stdout / stderr
        user32, kernel32 = ctypes.windll.user32, ctypes.windll.kernel32

        class _STARTUPINFOW(ctypes.Structure):
            _fields_ = [
                ("cb", wintypes.DWORD), ("lpReserved", wintypes.LPWSTR), ("lpDesktop", wintypes.LPWSTR),
                ("lpTitle", wintypes.LPWSTR), ("dwX", wintypes.DWORD), ("dwY", wintypes.DWORD),
                ("dwXSize", wintypes.DWORD), ("dwYSize", wintypes.DWORD),
                ("dwXCountChars", wintypes.DWORD), ("dwYCountChars", wintypes.DWORD),
                ("dwFillAttribute", wintypes.DWORD), ("dwFlags", wintypes.DWORD),
                ("wShowWindow", wintypes.WORD), ("cbReserved2", wintypes.WORD),
                ("lpReserved2", ctypes.c_void_p), ("hStdInput", wintypes.HANDLE),
                ("hStdOutput", wintypes.HANDLE), ("hStdError", wintypes.HANDLE)]

        class _PROCESS_INFORMATION(ctypes.Structure):
            _fields_ = [("hProcess", wintypes.HANDLE), ("hThread", wintypes.HANDLE),
                        ("dwProcessId", wintypes.DWORD), ("dwThreadId", wintypes.DWORD)]

        user32.CreateDesktopW.argtypes = [wintypes.LPCWSTR, wintypes.LPCWSTR, ctypes.c_void_p,
                                          wintypes.DWORD, wintypes.DWORD, ctypes.c_void_p]
        user32.CreateDesktopW.restype = wintypes.HANDLE
        user32.CloseDesktop.argtypes = [wintypes.HANDLE]
        kernel32.CreateProcessW.argtypes = [
            wintypes.LPCWSTR, wintypes.LPWSTR, ctypes.c_void_p, ctypes.c_void_p, wintypes.BOOL,
            wintypes.DWORD, ctypes.c_void_p, wintypes.LPCWSTR,
            ctypes.POINTER(_STARTUPINFOW), ctypes.POINTER(_PROCESS_INFORMATION)]
        kernel32.CreateProcessW.restype = wintypes.BOOL
        kernel32.WaitForSingleObject.argtypes = [wintypes.HANDLE, wintypes.DWORD]
        kernel32.GetExitCodeProcess.argtypes = [wintypes.HANDLE, ctypes.POINTER(wintypes.DWORD)]
        kernel32.CloseHandle.argtypes = [wintypes.HANDLE]

        desktop = f"{_HIDDEN_DESKTOP_PREFIX}_{os.getpid()}"     # 每次运行一张，最后一个句柄关闭时系统回收
        hdesk = user32.CreateDesktopW(desktop, None, None, 0, 0x01FF, None)   # DESKTOP_GENERIC_ALL
        if not hdesk:
            raise OSError(ctypes.GetLastError(), "CreateDesktop")

        si = _STARTUPINFOW()
        si.cb = ctypes.sizeof(si)
        si.lpDesktop = f"winsta0\\{desktop}"
        # 继承本进程的标准句柄：子进程的 pytest 输出、退出码与直接运行时无异。
        # 取 CRT 的 fd 0/1/2 对应的句柄（捕获已挂起，它们就是真正的标准流）；
        # 取不到（pythonw 下没有控制台）就不传，子进程照常运行，只是没有输出。
        import msvcrt
        try:
            handles = [msvcrt.get_osfhandle(fd) for fd in (0, 1, 2)]
        except OSError:
            handles = []
        if handles:
            si.dwFlags = 0x00000100                                           # STARTF_USESTDHANDLES
            si.hStdInput, si.hStdOutput, si.hStdError = handles
            for hnd in handles:
                kernel32.SetHandleInformation(wintypes.HANDLE(hnd), 1, 1)     # HANDLE_FLAG_INHERIT

        pi = _PROCESS_INFORMATION()
        # sys.orig_argv 是解释器收到的原始命令行（含 -m pytest / 解释器选项 / pytest 参数），
        # 只把解释器换成绝对路径，其余原样再来一遍。
        argv = [sys.executable, *getattr(sys, "orig_argv", [sys.executable, "-m", "pytest", *sys.argv[1:]])[1:]]
        cmdline = ctypes.create_unicode_buffer(subprocess.list2cmdline(argv))
        flags = _PRIORITY_CLASSES.get(os.environ.get("TCER_TEST_PRIORITY", "").strip().lower(), 0)
        if not kernel32.CreateProcessW(None, cmdline, None, None, True, flags, None, None,
                                       ctypes.byref(si), ctypes.byref(pi)):
            user32.CloseDesktop(hdesk)
            raise OSError(ctypes.GetLastError(), "CreateProcess")
        _kill_child_with_parent(kernel32, wintypes, ctypes, pi.hProcess)      # 尽力而为，见函数说明
    except Exception as e:  # noqa: BLE001 — 机制本身失效时退回普通运行，不让测试因此跑不起来
        if capture is not None:
            capture.resume_global_capture()
        print(f"tcer: 无法在隐藏桌面上运行 GUI 测试（{type(e).__name__}: {e}），窗口会显示在桌面上",
              file=sys.stderr, flush=True)
        return

    code = wintypes.DWORD()
    try:
        # 分片等待：Ctrl+C 能在两次调用之间被本进程处理（子进程共用同一个控制台，同样会收到）
        while kernel32.WaitForSingleObject(pi.hProcess, 200) == 0x102:       # WAIT_TIMEOUT
            pass
    except KeyboardInterrupt:
        kernel32.WaitForSingleObject(pi.hProcess, 0xFFFFFFFF)
    kernel32.GetExitCodeProcess(pi.hProcess, ctypes.byref(code))
    kernel32.CloseHandle(wintypes.HANDLE(pi.hThread))
    kernel32.CloseHandle(wintypes.HANDLE(pi.hProcess))
    # 桌面句柄必须一直持到子进程退出：实测 CreateProcess 之后立刻关闭，子进程一启动
    # 就会在加载 DLL 时报「动态链接库初始化例程失败」（第一个撞上的是 pytest 自动加载
    # anyio 插件时的 import ssl）。本进程若被强杀，句柄随进程关闭，桌面在子进程退出后回收。
    user32.CloseDesktop(hdesk)
    sys.stdout.flush()
    sys.stderr.flush()
    os._exit(code.value)                     # 收尾全部交给子进程：这里直接按它的退出码退出


def _kill_child_with_parent(kernel32, wintypes, ctypes, h_process) -> None:
    """把子进程放进一个「随本进程一起销毁」的 Job：本进程被强杀（超时、关终端）时，
    隐藏桌面上的测试不会变成没人管的孤儿继续占 CPU。任何一步失败都不影响运行。"""
    try:
        class _BASIC_LIMIT(ctypes.Structure):
            _fields_ = [("per_process_time", ctypes.c_longlong), ("per_job_time", ctypes.c_longlong),
                        ("limit_flags", wintypes.DWORD), ("min_ws", ctypes.c_size_t),
                        ("max_ws", ctypes.c_size_t), ("active_limit", wintypes.DWORD),
                        ("affinity", ctypes.c_size_t), ("priority", wintypes.DWORD),
                        ("scheduling", wintypes.DWORD)]

        class _EXTENDED_LIMIT(ctypes.Structure):
            _fields_ = [("basic", _BASIC_LIMIT), ("io", ctypes.c_ulonglong * 6),
                        ("proc_mem", ctypes.c_size_t), ("job_mem", ctypes.c_size_t),
                        ("peak_proc", ctypes.c_size_t), ("peak_job", ctypes.c_size_t)]

        kernel32.CreateJobObjectW.argtypes = [ctypes.c_void_p, wintypes.LPCWSTR]
        kernel32.CreateJobObjectW.restype = wintypes.HANDLE
        kernel32.SetInformationJobObject.argtypes = [wintypes.HANDLE, ctypes.c_int, ctypes.c_void_p, wintypes.DWORD]
        kernel32.AssignProcessToJobObject.argtypes = [wintypes.HANDLE, wintypes.HANDLE]
        job = kernel32.CreateJobObjectW(None, None)
        if not job:
            return
        info = _EXTENDED_LIMIT()
        info.basic.limit_flags = 0x2000                  # JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        if kernel32.SetInformationJobObject(job, 9, ctypes.byref(info), ctypes.sizeof(info)):
            kernel32.AssignProcessToJobObject(job, wintypes.HANDLE(h_process))
    except Exception:  # noqa: BLE001
        pass


def pytest_configure(config):
    _reexec_on_hidden_desktop(config)


# 磁盘扫描缓存层默认在测试中关闭：缓存行为测试依赖 clear() 后必定重算，
# 且测试夹具不应污染用户真实缓存目录。磁盘层自身的测试在模块内用
# TCER_CACHE_DIR 指向临时目录并显式重新启用。
from tcer.core import file_cache as _file_cache

_file_cache.set_disk_enabled(False)


def _usage(i=0, cw=0, cr=0, o=0) -> dict:
    """Create a token usage dict for testing.

    Args:
        i: input_tokens
        cw: cache_creation_input_tokens
        cr: cache_read_input_tokens
        o: output_tokens

    Returns:
        Dict with four token fields
    """
    return {
        "input_tokens": i,
        "cache_creation_input_tokens": cw,
        "cache_read_input_tokens": cr,
        "output_tokens": o,
    }


def _assistant(usage, model="claude-opus-4-8", ts="2026-03-06T10:00:00Z", msg_id=None) -> dict:
    """Create an assistant message dict for testing.

    Args:
        usage: Token usage dict (from _usage())
        model: Model identifier string
        ts: ISO 8601 timestamp string
        msg_id: Message ID for deduplication
            - None: omit the "id" field entirely (no dedup)
            - "": empty string (edge case, should be treated as no id)
            - "msg_123": real message id (should dedup)

    Returns:
        Dict representing one JSONL line
    """
    msg = {
        "role": "assistant",
        "model": model,
        "content": [{"type": "text", "text": "x"}],
        "usage": usage,
    }
    if msg_id is not None:
        msg["id"] = msg_id
    return {
        "type": "assistant",
        "timestamp": ts,
        "message": msg,
    }


@pytest.fixture
def make_session(tmp_path):
    """Factory fixture to create test JSONL session files.

    Creates a temporary JSONL file with the given lines, one JSON object per line.
    File names are auto-incremented to avoid collisions.

    Args:
        tmp_path: pytest's temporary directory fixture

    Returns:
        Callable that takes a list of dicts and returns a Path to the created file

    Example:
        def test_reader(make_session):
            p = make_session([
                _assistant(_usage(10, 0, 0, 5)),
                _assistant(_usage(20, 0, 0, 10)),
            ])
            result = reader.aggregate_usage(p)
            assert result.input_tokens == 30
    """
    def _make(lines):
        # Auto-increment file name to avoid collisions
        existing = list(tmp_path.glob("session-*.jsonl"))
        p = tmp_path / f"session-{len(existing)}.jsonl"

        with p.open("w", encoding="utf-8") as fh:
            for obj in lines:
                fh.write(json.dumps(obj, ensure_ascii=False) + "\n")
        return p
    return _make


@pytest.fixture
def sample_jsonl():
    """Path to the sample.jsonl fixture.

    Returns:
        Path to tests/fixtures/sample.jsonl

    Example:
        def test_fixture(sample_jsonl):
            result = reader.aggregate_usage(sample_jsonl)
            assert result.assistant_msgs == 3
    """
    return Path(__file__).parent / "fixtures" / "sample.jsonl"


@pytest.fixture
def write_session():
    """Helper to write a session JSONL file (for backward compatibility).

    This is an alternative to make_session that takes a Path directly.
    Useful when you need to specify the exact file name.

    Example:
        def test_something(tmp_path, write_session):
            p = tmp_path / "my-session.jsonl"
            write_session(p, [_assistant(_usage(10, 0, 0, 5))])
            result = reader.aggregate_usage(p)
    """
    def _write(path, lines):
        with path.open("w", encoding="utf-8") as fh:
            for obj in lines:
                fh.write(json.dumps(obj, ensure_ascii=False) + "\n")
        return path
    return _write


@pytest.fixture(autouse=True)
def _isolate_llm_reports(tmp_path, monkeypatch):
    """全局兜底:LLM 报告库在本测试期间一律指向 tmp。

    根因(2026-09-22 抓的现行):GUI 测试 dispatch 的 daemon worker 线程
    生命周期可跨越测试 monkeypatch teardown——晚到的 ``llm_reports.append``
    在 patch 已恢复后执行,写入用户真实 ``~/.tcer/tcer_llm_reports.json``
    (实测每轮 pytest 后真实文件多出一份「标题-s1」假报告,进程内插桩因
    解释器退出阶段 stdout 已关而抓不到)。本 fixture 把默认 ``_path`` 钉到
    tmp:各测试自己的更窄 patch 照常生效(后设置者覆盖),忘 patch 或晚到
    的写入全部落 tmp,真实文件零污染。
    """
    from tcer.core import llm_reports
    monkeypatch.setattr(llm_reports, "_path", lambda: tmp_path / "tcer_llm_reports_isolated.json")


@pytest.fixture(scope="session", autouse=True)
def _clipboard_isolated():
    """测试不碰系统剪贴板：``clipboard_clear / append / get`` 换成进程内的实现。

    复制类用例（会话记录阅读器等）走的是被测代码的真实复制路径，此前每跑一遍
    测试都会把用户剪贴板里的内容覆盖成测试数据。假实现保留语义：未写入时
    ``clipboard_get`` 同样抛 ``TclError``，用例里的断言不用改。
    """
    try:
        import tkinter as tk
    except ImportError:
        return
    store: dict[str, str] = {}
    original = (tk.Misc.clipboard_clear, tk.Misc.clipboard_append, tk.Misc.clipboard_get)

    def clear(self, **kw):
        store.pop("text", None)

    def append(self, string, **kw):
        store["text"] = store.get("text", "") + string

    def get(self, **kw):
        if "text" not in store:
            raise tk.TclError('CLIPBOARD selection doesn\'t exist or form "STRING" not defined')
        return store["text"]

    tk.Misc.clipboard_clear, tk.Misc.clipboard_append, tk.Misc.clipboard_get = clear, append, get
    yield
    tk.Misc.clipboard_clear, tk.Misc.clipboard_append, tk.Misc.clipboard_get = original


@pytest.fixture(scope="session", autouse=True)
def _tk_objects_stay_alive():
    """测试期间不析构 Tk 的 Variable / Image（含 PIL 的 ImageTk）。

    这四类的 ``__del__`` 都要调用 Tcl，只能在主线程做。它们一旦成了循环垃圾，就由
    **碰巧触发垃圾回收的那个线程**负责析构——GUI 的后台线程（LLM 解读、分析
    worker）触发时，就得跨线程等主线程处理事件：轻则留一条「main thread is not in
    main loop」的不可回收异常告警（此前全量测试里时有时无的那条），重则和主线程
    互等——后台线程持着 ``typesafe_client`` 的锁等主线程，主线程等着那把锁。
    这里给它们保留强引用到整个测试会话结束，测试里 Tk 对象的析构只会发生在进程
    退出时，上面两种情况都不会出现。数量很小，内存可以忽略。
    """
    classes = []
    try:
        import tkinter as tk
        classes += [tk.Variable, tk.Image]
    except ImportError:
        pass
    try:
        from PIL import ImageTk
        classes += [ImageTk.PhotoImage, ImageTk.BitmapImage]
    except ImportError:
        pass
    keep: list = []
    originals = []
    for cls in classes:
        original = cls.__init__
        originals.append((cls, original))

        def __init__(self, *args, _original=original, **kwargs):
            keep.append(self)
            _original(self, *args, **kwargs)

        cls.__init__ = __init__
    yield
    for cls, original in originals:
        cls.__init__ = original


@pytest.fixture(scope="session")
def root():
    """全测试会话共享的单个 Tk root。

    Windows 上同进程「先建后销 root 再建新 root」会抛
    couldn't read init.tcl —— 此前 smoke 与 dynamics 两文件各自建销 root，
    pytest capture 模式下后建者整体 skip（覆盖被静默吞掉，-s 才恢复）。
    单 root 全程复用后消除顺序耦合；无显示环境（CI headless）照旧整体 skip。
    需要真实窗口尺寸的测试（heatmap）用 root_session 别名包装本 fixture
    并自行 deiconify/withdraw。
    """
    tk = pytest.importorskip("tkinter")
    try:
        r = tk.Tk()
    except tk.TclError:
        pytest.skip("无显示环境,跳过 GUI 冒烟")
    r.withdraw()
    yield r
    r.destroy()


@pytest.fixture(scope="session")
def root_session(root):
    """别名 fixture：供需要包装（deiconify/几何设定）而非遮蔽共享 root 的文件。"""
    return root
