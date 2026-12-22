"""测试基础设施自身的护栏：GUI 测试不弹窗、不碰系统剪贴板。

这两条的失败方式都是「悄悄退回旧行为」——窗口重新弹到开发者屏幕上、剪贴板被测试
数据覆盖——跑测试的人不会从结果里看出来，所以单独盯住。
"""
from __future__ import annotations

import pytest

from conftest import _HIDDEN_DESKTOP_PREFIX, _hidden_desktop_opt_out, _pytest_is_main_program, _thread_desktop_name


def test_gui_tests_run_on_hidden_desktop():
    """GUI 测试必须跑在隐藏桌面上（仅 Windows）。

    冒烟测试的窗口要真的映射才拿得到尺寸，映射出来就会弹到屏幕上并抢焦点；
    conftest 在启动时把整个进程转到一张不可见桌面。这条失败 = 机制没生效
    （Win32 调用出错时会静默退回普通运行），窗口又会弹出来。

    只有「有意关掉」才跳过（主动关闭 / IDE 驱动 / 非 Windows）。pytest 嵌在别的程序里
    运行时机制换不了进程，窗口一定显示在桌面上——这种情况**报错**而不是跳过：
    2026-12-21 用 python -c 转调 runpy 跑全量，守卫用例静默跳过，三次全量的窗口都
    弹在了用户桌面上，事后才从 skip 原因里看出来。
    """
    reason = _hidden_desktop_opt_out()
    if reason:
        pytest.skip(f"本次运行本就不走隐藏桌面（{reason}）")
    assert _pytest_is_main_program(), (
        "pytest 嵌在别的程序里运行，换不了进程，GUI 窗口会显示在桌面上并抢焦点："
        "请改用 python -m pytest，或显式设置 TCER_TESTS_VISIBLE=1")
    name = _thread_desktop_name()
    assert name, "取不到当前桌面名"
    assert name.startswith(_HIDDEN_DESKTOP_PREFIX), (
        f"GUI 测试运行在桌面 {name!r} 上，窗口会显示在屏幕上")


def test_clipboard_is_in_memory():
    """复制类用例走的是被测代码的真实复制路径，剪贴板必须是进程内的假实现。"""
    tk = pytest.importorskip("tkinter")

    class _NoTk(tk.Misc):
        def __init__(self):
            pass

    w = _NoTk()
    w.clipboard_clear()
    with pytest.raises(tk.TclError):
        w.clipboard_get()                       # 未写入时与真实剪贴板同样抛 TclError
    w.clipboard_append("claude ")
    w.clipboard_append("--resume x")
    assert w.clipboard_get() == "claude --resume x"
    w.clipboard_clear()
    with pytest.raises(tk.TclError):
        w.clipboard_get()
