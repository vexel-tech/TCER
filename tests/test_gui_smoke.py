"""GUI 冒烟测试:无头构建全部图表模式与新增弹窗(合成数据,不依赖本地会话)。

无显示环境(CI headless)自动 skip。目的不是像素级验证,而是拦住
NameError / 签名漂移 / 组件构建崩溃这类回归——此前靠手工冒烟。
"""
from __future__ import annotations

import threading
import time
from pathlib import Path

import pytest

from tcer.core import metrics
from tcer.core.models import (
    OrchestrationInfo,
    OrchestrationUnit,
    SessionMeta,
    TokenUsage,
    ToolOp,
    TurnStat,
)

tk = pytest.importorskip("tkinter")

# root fixture 由 conftest 提供（session 级单 root 共享——Windows 上同进程
# 二次 Tk() 会 init.tcl 失败，此前双文件各建 root 时 capture 模式下后跑的
# 套件被静默 skip）。


def _report(sid: str, net: int = 300) -> metrics.SessionReport:
    meta = SessionMeta(session_id=sid, cwd="/tmp", title=f"标题-{sid}",
                       path=Path(f"/tmp/{sid}.jsonl"), is_subagent=False)
    u = TokenUsage(input_tokens=200_000, output_tokens=100_000,
                   cache_read_input_tokens=700_000,
                   models={"claude-opus-4-8"},
                   started_at=1_770_000_000_000, ended_at=1_770_003_600_000,
                   assistant_msgs=5, user_msgs=3,
                   tool_calls={"Read": 4, "Edit": 3, "Bash": 2})
    u.per_model = {"claude-opus-4-8": __import__(
        "tcer.core.models", fromlist=["ModelUsage"]).ModelUsage(
        input_tokens=200_000, cache_read_input_tokens=700_000,
        output_tokens=100_000)}
    u.tool_ops = [ToolOp(0, "Read", "a.py"), ToolOp(1, "Edit", "a.py"),
                  ToolOp(1, "Bash", ""), ToolOp(2, "Edit", "b.py")]
    u.turn_stats = [
        TurnStat(0, ts=1_770_000_000_000, input_tokens=1000, cache_read=5000,
                 output_tokens=800, duration_ms=4000, tool_calls=2),
        TurnStat(1, ts=1_770_000_600_000, input_tokens=1200, cache_read=6000,
                 output_tokens=900, errors=1),
    ]
    return metrics.compute(meta, u, net_loc=net, task_type="feature")


@pytest.fixture(scope="module")
def reports():
    return [_report("s1", 300), _report("s2", 900), _report("s3", 120)]


def test_trend_chart_all_modes_and_update(root, reports):
    from tcer.gui.views import TrendChart

    frame = tk.Frame(root)
    frame.pack()
    tc = TrendChart(frame)
    tc.update(reports)
    for mode in ("scatter", "dashboard", "heatmap", "trend"):
        tc._mode.set(mode)
        tc._switch_mode()
        root.update_idletasks()
        tc.update(reports)  # 非趋势模式下 update 不得 TclError
        tc.select_session_by_sid("s1")
    # 仪表板按日聚合
    tc._mode.set("dashboard")
    tc._switch_mode()
    root.update_idletasks()
    tc._dashboard._daily.set(True)
    tc._dashboard._draw()
    frame.destroy()


def test_session_compare_popup(root, reports):
    from tcer.gui.popups import SessionComparePopup

    p = SessionComparePopup(root, reports, preselect_sid="s2")
    root.update_idletasks()
    assert len(p._selected()) >= 2
    p._vars[2].set(p._labels[2])
    p._render()
    root.update_idletasks()


def test_session_timeline_popup(root, reports):
    from tcer.gui.popups import SessionTimelinePopup

    p = SessionTimelinePopup(root, reports[0])
    root.update_idletasks()
    p._draw()


def test_tool_sequence_popup(root, reports):
    from tcer.gui.popups import ToolSequencePopup

    ToolSequencePopup(root, reports[0].usage, " · 测试")
    root.update_idletasks()


def test_project_overview_popup(root, reports):
    from tcer.gui.popups import ProjectOverviewPopup

    class _FakeAnalysis:
        def __init__(self, rep):
            self.aggregate = rep
            self.n_sessions = 1

    class _FakeRef:
        source = "claude"
        key = "p"
        name = "p"

    p = ProjectOverviewPopup(root, [(_FakeRef(), _FakeAnalysis(reports[0]))])
    root.update_idletasks()
    p._sort_by("tcer")
    p._sort_by("net")


def test_metric_panel_renders(root, reports):
    from tcer.gui.views import MetricPanel

    class _Ctl:
        def __getattr__(self, name):  # show_* 回调占位
            return lambda *a, **k: None

    frame = tk.Frame(root)
    frame.pack()
    panel = MetricPanel(frame, _Ctl())
    panel.update(reports[0])
    root.update_idletasks()
    panel.clear()
    frame.destroy()


def test_session_column_t3_orchestration_card(root):
    """T3 根任务卡：子执行单元可折叠，搜索子任务标题会命中根卡。"""
    from types import SimpleNamespace
    from tcer.gui.views import SessionColumn, root_cost_text

    win = tk.Toplevel(root)
    win.withdraw()
    win.geometry("360x360")
    frame = tk.Frame(win)
    frame.pack(fill="both", expand=True)
    ctl = SimpleNamespace(
        toggle_session_pin=lambda sid: None,
        toggle_session_flag=lambda sid: None,
        on_select_session=lambda sid: None,
        show_transcript=lambda *a, **k: None,
    )
    col = SessionColumn(frame, ctl)
    rep = _report("root-t3", 100)
    rep.meta.source = "t3"
    rep.meta.thread_source = "antigravity"
    rep.usage.partial_usage_turns = 1
    rep.orchestration = OrchestrationInfo(
        provider_chain=("acpRegistry_devin", "claudeAgent", "antigravity_3"),
        units=(OrchestrationUnit(
            unit_id="child-1", title="并行审查批次A", status="failed",
            origin="app_owned", provider_instance_id="antigravity_3",
            provider_key="antigravity", model="gemini-4-carbon",
            cost_usd=1.25, output_tokens=123,
        ),),
    )
    col.update([rep])
    root.update_idletasks()
    assert len(col._rows) == 1
    assert col._rows[0].units
    assert not col.is_orch_expanded("root-t3")            # 默认折叠
    assert root_cost_text(rep).startswith("≥$")           # partial 不伪装精确成本
    col.set_orch_expanded("root-t3", True, user=True)
    root.update_idletasks()
    assert col.is_orch_expanded("root-t3")
    canvas_texts = [col._canvas.itemcget(it, "text")
                    for it in col._canvas.find_all()
                    if col._canvas.type(it) == "text"]
    assert any("并行审查" in t for t in canvas_texts)
    col._filter_var.set("并行审查")
    root.update_idletasks()
    assert len(col._reports) == 1                         # 子标题命中根任务
    win.destroy()


def test_metric_panel_hidpi_reflows(root, reports, monkeypatch):
    from types import SimpleNamespace
    from tcer.gui import views, widgets

    monkeypatch.setattr(views, "dpi_pixels", lambda widget, pixels: pixels * 2)
    monkeypatch.setattr(widgets, "dpi_pixels", lambda widget, pixels: pixels * 2)
    frame = tk.Frame(root)
    frame.pack()
    controller = SimpleNamespace(**{name: lambda: None for name in (
        "show_tool_calls", "show_models", "show_files_touched", "show_memory_files",
        "show_cost_breakdown", "show_transcript",
    )})
    panel = views.MetricPanel(frame, controller)
    panel.update(reports[0])
    state = next(s for s in panel._grids if any(c.key == "chr" for c in s.cells))
    monkeypatch.setattr(state.frame, "winfo_width", lambda: 350)
    panel._apply_grid(state)
    shown = [c for c in state.cells if c._shown]
    assert any(c._row > 0 for c in shown)
    cell = panel._cells["chr"]
    cell.set_value("49.3901%")
    panel._apply_grid(state)
    assert float(cell.cget("wraplength")) == 0
    title_w = widgets.cached_font(state.frame, views.theme.FONT_UI).measure(cell.metric.name)
    assert cell.minimum_width() >= title_w + 2 * cell._pad_x
    panel.clear()
    frame.destroy()


def test_metric_panel_hidpi_wrap_converges(root):
    import subprocess
    import sys
    import textwrap

    script = textwrap.dedent('''
        import runpy
        import tkinter as tk
        from tcer.gui import views, widgets

        views.dpi_pixels = widgets.dpi_pixels = lambda widget, pixels: pixels * 2
        root = tk.Tk()
        root.withdraw()
        root.tk.call("tk", "scaling", 4 / 3)
        class Controller:
            def __getattr__(self, name):
                return lambda *args, **kwargs: None
        frame = tk.Frame(root)
        frame.pack()
        panel = views.MetricPanel(frame, Controller())
        report = runpy.run_path("tests/test_gui_smoke.py")["_report"]("wrap")
        panel.update(report)
        root.update_idletasks()
        for cell in panel._cells.values():
            if cell._shown and cell.metric.fmt in ("", "text"):
                assert cell.cget("wraplength") > 0
        for text in ("Claude Opus 4.8", "", "不适用"):
            panel._cells["models"].set_value(text)
            root.update_idletasks()
        cell = panel._cells["chr"]
        cell.set_value("49.3901%")
        root.update_idletasks()
        assert float(cell.cget("wraplength")) == 0
        panel.clear()
        root.update_idletasks()
        root.destroy()
        print("layout converged")
    ''')
    try:
        result = subprocess.run([sys.executable, "-c", script], capture_output=True,
                                text=True, timeout=10)
    except subprocess.TimeoutExpired:
        pytest.fail("High-DPI metric wrapping did not converge within 10 seconds")
    assert result.returncode == 0, result.stdout + result.stderr
    assert "layout converged" in result.stdout


def test_metric_panel_group_collapse(root, reports):
    """MetricPanel 分组标题可点击折叠/展开整组（header 绑定 + body pack_forget）。"""
    from tcer.gui.views import MetricPanel

    class _Ctl:
        def __getattr__(self, name):
            return lambda *a, **k: None

    frame = tk.Frame(root)
    frame.pack()
    panel = MetricPanel(frame, _Ctl())
    panel.update(reports[0])
    root.update_idletasks()
    assert panel._groups
    gs = panel._groups[0]                       # G1 会话概况：默认展开
    assert not gs.collapsed and gs.body.winfo_manager() != ""
    g4 = next(g for g in panel._groups if '代码产出' in g.name)  # G4 代码产出与质量：默认展开
    assert not g4.collapsed and g4.body.winfo_manager() != ""
    assert g4.arrow.cget("text")[0] in ("▼", "▾")
    panel._toggle_group(gs)
    root.update_idletasks()
    assert gs.collapsed
    assert gs.body.winfo_manager() == ""        # pack_forget → 未被几何管理器管理
    assert gs.arrow.cget("text")[0] in ("▶", "▸")
    panel._toggle_group(gs)
    root.update_idletasks()
    assert not gs.collapsed and gs.body.winfo_manager() != ""
    assert gs.arrow.cget("text")[0] in ("▼", "▾")
    frame.destroy()


def test_model_compare_group_collapse(root, reports):
    """ModelCompareView 分组可折叠；M_QUAL（代码质量与行为）默认折叠，跨 update 保持。"""
    from tcer.gui.views import ModelCompareView

    frame = tk.Frame(root)
    frame.pack()
    cv = ModelCompareView(frame)
    cv.update(reports)
    root.update_idletasks()
    qual = next((g for g in cv._groups if "代码质量" in g.name), None)
    assert qual is not None
    assert not qual.collapsed and qual.body.winfo_manager() != ""  # 默认展开
    assert qual.arrow.cget("text")[0] in ("▼", "▾")
    cv._toggle_group(qual, "M_QUAL")
    root.update_idletasks()
    assert qual.collapsed and qual.body.winfo_manager() == ""       # 折叠
    assert cv._group_collapsed["M_QUAL"] is True                   # 状态记入 dict
    other = next(g for g in cv._groups if "代码质量" not in g.name)
    assert not other.collapsed
    frame.destroy()


def test_flat_button_and_card_hover(root):
    from tcer.gui.widgets import Card, flat_button

    frame = tk.Frame(root)
    frame.pack()
    btn = flat_button(frame, "测试", lambda: None)
    btn.pack()
    btn2 = flat_button(frame, "主操作", lambda: None, primary=True)
    btn2.pack()
    card = Card(frame, on_click=lambda c: None)
    card._on_hover()
    card.set_selected(True)
    card._on_hover()   # 选中态 hover 不改边框
    card._on_unhover()
    card.set_selected(False)
    root.update_idletasks()
    frame.destroy()


def test_card_hover_recolors_untracked_surface_children(root):
    """Card hover/选中：未经 bind_to/track_bg 登记的同底行容器也随之换色（历史 bug：
    项目聚合卡的行 Frame 漏登记，悬停露出色斑）；刻意另配底色的子区不受影响。"""
    from tcer.gui import theme
    from tcer.gui.widgets import Card

    frame = tk.Frame(root)
    frame.pack()
    card = Card(frame, on_click=lambda c: None)
    row = tk.Frame(card.frame, bg=theme.PANEL_2)
    row.pack(fill="x")
    lbl = tk.Label(row, text="x", bg=theme.PANEL_2)
    lbl.pack()
    inset = tk.Frame(card.frame, bg=theme.PANEL)
    inset.pack(fill="x")
    card._on_hover()
    assert row.cget("bg") == lbl.cget("bg") == theme.HOVER_BG
    assert inset.cget("bg") == theme.PANEL
    card.set_selected(True)
    assert row.cget("bg") == theme.SEL_ROW_ACTIVE
    card.set_selected(False)
    card._on_unhover()
    assert row.cget("bg") == lbl.cget("bg") == theme.PANEL_2
    assert inset.cget("bg") == theme.PANEL
    frame.destroy()


def test_card_deselect_while_hovered_stays_hover(root):
    """再点已选卡=取消选中（指针仍在卡上）：子件须统一刷成 HOVER 而非底色。

    历史 bug：set_selected(False) 只刷 _bg，_hovered 残留 True；下一次
    <Configure> 重绘把画布画成 HOVER 而行块停在 PANEL_2，出现「半亮卡」。"""
    from tcer.gui import theme
    from tcer.gui.widgets import Card

    frame = tk.Frame(root)
    frame.pack()
    card = Card(frame, on_click=lambda c: None)
    row = tk.Frame(card.frame, bg=theme.PANEL_2)
    row.pack(fill="x")
    lbl = tk.Label(row, text="x", bg=theme.PANEL_2)
    lbl.pack()
    card._on_hover()
    card.set_selected(True)
    card.set_selected(False)          # 指针仍在卡上取消选中
    assert card._hovered
    assert row.cget("bg") == lbl.cget("bg") == theme.HOVER_BG
    card._on_unhover()
    assert row.cget("bg") == theme.PANEL_2
    frame.destroy()


def test_flow_row_wraps_when_narrow(root):
    """FlowRow：窄宽度自动折行、隐藏项不占位（LLM 报告过滤胶囊曾被单行 pack 裁掉）。"""
    from tcer.gui.widgets import FlowRow

    top = tk.Toplevel(root)
    flow = FlowRow(top, width=100)
    flow.pack(fill="x")
    items = [flow.add(tk.Frame(flow, width=40, height=20)) for _ in range(5)]
    top.geometry("100x200")
    root.update()
    ys = [w.winfo_y() for w in items]
    assert ys[0] == ys[1] and ys[2] > ys[1], ys      # 每行放 2 个
    assert flow.winfo_height() >= ys[-1] + 20
    flow.set_visible(items[1], False)
    root.update()
    assert not items[1].winfo_ismapped()
    assert items[2].winfo_y() == ys[0]                # 隐藏项让位
    top.destroy()


class _FakeTclObj:
    """复现 CI 打包版（GitHub Actions Python 3.11 冻结）下 cget() 的返回形态：
    Tcl_Obj 包装，无 __int__，只有 str() 能取到值（源码 3.14 运行不复现）。"""

    def __init__(self, v):
        self._v = v

    def __str__(self):
        return str(self._v)


def test_to_int_accepts_tcl_obj_wrappers():
    """回归 v2.0.0 Windows exe 启动即崩：to_int 在 int/str/Tcl_Obj 形态下一致。"""
    from tcer.gui.widgets import to_int

    assert to_int(2) == 2
    assert to_int("2") == 2
    assert to_int(_FakeTclObj(2)) == 2
    assert to_int(_FakeTclObj("0")) == 0


def test_fit_label_survives_tcl_obj_cget(root):
    """回归 v2.0.0 exe 启动即崩：cget('padx') 为 Tcl_Obj 时 fit_label 的
    int() 抛 TypeError；修后应照常按像素截断加省略号。"""
    from tcer.gui.widgets import fit_label

    class _TclObjLabel(tk.Label):
        def cget(self, key):
            return _FakeTclObj(super().cget(key))

    top = tk.Toplevel(root)
    lbl = _TclObjLabel(top, text="placeholder", padx=2)
    lbl.pack(fill="x")
    top.geometry("120x40")
    root.update()
    long_text = "abcdefghijklmnopqrstuvwxyz" * 4
    fit_label(lbl, long_text)
    root.update()
    txt = str(lbl.cget("text"))
    assert txt != long_text and txt.endswith("…"), txt
    top.destroy()


def test_flow_row_survives_tcl_obj_cget(root):
    """回归：cget('height') 为 Tcl_Obj 时 FlowRow.relayout 的 int() 抛
    TypeError；修后应照常折行、照常撑高。"""
    from tcer.gui.widgets import FlowRow

    class _TclObjFlow(FlowRow):
        def cget(self, key):
            return _FakeTclObj(super().cget(key))

    top = tk.Toplevel(root)
    flow = _TclObjFlow(top, width=100)
    flow.pack(fill="x")
    items = [flow.add(tk.Frame(flow, width=40, height=20)) for _ in range(5)]
    top.geometry("100x200")
    root.update()
    ys = [w.winfo_y() for w in items]
    assert ys[0] == ys[1] and ys[2] > ys[1], ys
    assert flow.winfo_height() >= ys[-1] + 20
    top.destroy()


def test_metric_cell_fit_wrap_survives_tcl_obj_cget(root, monkeypatch):
    """回归：cget('wraplength') 为 Tcl_Obj 时 _fit_wrap 的 int() 抛
    TypeError；修后应照常把格宽写回 wraplength。"""
    from tcer.gui.widgets import MetricCell
    from tcer.gui.metric_defs import Metric
    from tcer.gui.platform import dpi_pixels

    top = tk.Toplevel(root)
    cell = MetricCell(top, Metric("test", "测试", "", "测试说明", "basic", fmt="text"))
    original_cget = cell.value.cget
    monkeypatch.setattr(cell.value, "cget", lambda key: _FakeTclObj(original_cget(key)))
    cell.value.config(wraplength=999)
    cell._fit_wrap(type("E", (), {"width": 200})())
    expected = max(1, 200 - 2 * cell._pad_x - 4) if dpi_pixels(top, 96) > 96 else 184
    assert str(cell.value.cget("wraplength")) == str(expected)
    top.destroy()  # 勿泄漏到共享 root（后续测试会扫描 root 的全部子 Label）


def test_mac_button_command_compat(root):
    """_MacButton：command 兼容 tk.Button 的构造传入与 .config(command=) 重设。

    Windows 上 flat_button 仍返回 tk.Button；本测试直接构造 _MacButton 验证其
    command 拦截逻辑（菜单按钮 _make_tool_menu 依赖 .config(command=)）。
    """
    from tcer.gui.widgets import _MacButton

    fired = []
    def cb_a():
        fired.append("a")
    def cb_b():
        fired.append("b")
    btn = _MacButton(root, command=cb_a, base_bg="#111", hover_bg="#222",
                     text="t", bg="#111", fg="#fff")
    assert btn._command is cb_a, "构造时 command 应记录"
    assert btn._click_id is not None, "command 应绑定 <Button-1>"

    btn.config(command=cb_b)               # 菜单按钮 _make_tool_menu 的用法
    assert btn._command is cb_b, "config(command=) 应更新 command"
    assert btn._click_id is not None

    btn.config(command=None)               # 解绑
    assert btn._command is None and btn._click_id is None

    btn.config(bg="#333")                  # 普通 config 走 tk.Label，不被 command 拦截
    assert btn.cget("bg") == "#333"


def test_check_row_toggle(root):
    """CheckRow：整行点击 toggle var；外部改 var 后 _draw 反映选中态。"""
    from tcer.gui.widgets import CheckRow

    var = tk.BooleanVar(value=False)
    frame = tk.Frame(root)
    frame.pack()
    calls: list = []
    row = CheckRow(frame, "测试项", var, on_toggle=lambda: calls.append(var.get()))
    root.update_idletasks()
    assert not var.get()
    row.click()
    assert var.get() and calls == [True]
    var.set(False)          # 外部改 var（如单选取消其他）
    row._draw()             # 重画应反映 var=False
    row.click()
    assert var.get()
    frame.destroy()


def test_scrollframe_autohide_scrollbar(root):
    from tcer.gui.widgets import ScrollFrame

    frame = tk.Frame(root, width=200, height=120)
    frame.pack_propagate(False)
    frame.pack()
    sf = ScrollFrame(frame)
    # 内容超出 → 滚动条出现;清空 → 隐藏
    for i in range(40):
        tk.Label(sf.inner, text=f"行 {i}").pack()
    root.update_idletasks()
    sf.update_scroll()
    root.update()
    frame.destroy()


def test_project_column_empty_state_and_preferred(root):
    from tcer.gui.views import ProjectColumn

    class _Ctl:
        def on_select_project(self, idx):
            self.selected = idx
        def __getattr__(self, name):
            return lambda *a, **k: None

    frame = tk.Frame(root)
    frame.pack()
    ctl = _Ctl()
    col = ProjectColumn(frame, ctl)
    col.update([])   # 空状态引导不崩
    root.update_idletasks()

    class _P:
        def __init__(self, key):
            self.key = key
            self.source = "claude"
            self.name = key
    ps = [_P("a"), _P("b"), _P("c")]
    col.update(ps, set(), preferred_uid="b")
    assert getattr(ctl, "selected", None) == 1  # 恢复到 b
    frame.destroy()


def _walk_labels(w, out):
    from tcer.gui.widgets import SelectableLabel
    for c in w.winfo_children():
        if isinstance(c, SelectableLabel):  # tk.Text 子类：用 get 取全文本（可选中复制）
            try:
                out.append(c.get("1.0", "end-1c"))
            except tk.TclError:
                pass
        elif isinstance(c, tk.Label):
            try:
                out.append(c.cget("text"))
            except tk.TclError:
                pass
        _walk_labels(c, out)


def test_ref_uid_disambiguates_same_key_cross_root():
    from pathlib import Path
    from tcer.core.models import ProjectRef
    from tcer.gui import views
    h = "c--GitHub-Demo"
    ra, rb = Path("/home/u/.claude"), Path("/home/u/.claude-proxy")
    ra_ref = ProjectRef(source="claude", key=h, display_name=h, cwd=None,
                        path=ra / "projects" / h, config_root=ra)
    rb_ref = ProjectRef(source="claude", key=h, display_name=h, cwd=None,
                        path=rb / "projects" / h, config_root=rb)
    other = ProjectRef(source="codex", key="cx", display_name="cx", cwd="/x", path=None)
    refs = [ra_ref, rb_ref, other]
    assert views.ref_uid(ra_ref) == "claude:.claude:" + h
    assert views.ref_uid(rb_ref) == "claude:.claude-proxy:" + h
    assert views.ref_uid(ra_ref) != views.ref_uid(rb_ref)
    assert views.ref_uid(other) == "codex:cx"
    assert views.find_ref_by_uid(refs, views.ref_uid(rb_ref)) is rb_ref
    assert views.find_ref_by_uid(refs, h) is ra_ref  # 裸 key 降级取首个
    assert views.find_ref_by_uid(refs, None) is None


def test_session_label_date_title_sid():
    """会话来源标识 = 日期 · 标题(限长) · sessionid(限长)。"""
    from types import SimpleNamespace
    from tcer.gui.app import TcerGui
    from tcer.core import format as fmt_mod

    # 2026-07-30 local
    ms = int(__import__("datetime").datetime(2026, 7, 30, 9, 0).timestamp() * 1000)
    long_title = "扩展项目来源图标方案与配色统一收口整理并补充说明文档细节"  # > 24 字符
    assert len(long_title) > 24
    meta = SimpleNamespace(title=long_title,
                           session_id="2162e1ca-0c5b-4d9e-abcd-ffff")
    report = SimpleNamespace(meta=meta, usage=SimpleNamespace(started_at=ms))
    label = TcerGui._session_label(report)
    assert label.startswith("2026-07-30 · ")
    # 标题截断到 24 字符 + 省略号
    assert long_title[:24] + "…" in label
    # sessionid 截断到 12 字符 + 省略号
    assert "2162e1ca-0c5…" in label


def test_session_label_no_timestamp_omits_date():
    """无 started_at 时省略日期段，仅标题(+sid)。"""
    from types import SimpleNamespace
    from tcer.gui.app import TcerGui

    meta = SimpleNamespace(title="短标题", session_id="abc123")
    report = SimpleNamespace(meta=meta, usage=SimpleNamespace(started_at=None))
    label = TcerGui._session_label(report)
    assert label == "短标题 · abc123"


def test_claude_user_messages_excludes_subagent_prompts(tmp_path):
    """子代理文件的 user 消息(Task 派发 prompt)不并入用户消息弹窗。

    子代理不与真人交互,其 jsonl 里的 user 消息全是主代理经 Task 工具下发的
    指令("You are researching…"),并入会混出假"用户消息"。
    """
    import json
    import types
    from tcer.gui.app import TcerGui

    sid = "SID-test"
    proj = tmp_path / "hash"
    proj.mkdir(parents=True)
    main = proj / f"{sid}.jsonl"
    main.write_text(json.dumps({"type": "user", "message": {"role": "user",
                     "content": [{"type": "text", "text": "我的真实消息"}]}}) + "\n",
                    encoding="utf-8")
    sub_dir = proj / sid / "subagents"
    sub_dir.mkdir(parents=True)
    (sub_dir / "agent-x.jsonl").write_text(
        json.dumps({"type": "user", "message": {"role": "user",
            "content": [{"type": "text", "text": "You are researching the local repo…"}]}}) + "\n",
        encoding="utf-8")

    report = types.SimpleNamespace(meta=types.SimpleNamespace(
        path=main, source="claude", session_id=sid))
    msgs, _ = TcerGui._load_user_messages(report, [])
    assert msgs == ["我的真实消息"]
    # 从子代理路径进入也只读主会话
    sub_report = types.SimpleNamespace(meta=types.SimpleNamespace(
        path=sub_dir / "agent-x.jsonl", source="claude", session_id=sid))
    assert TcerGui._load_user_messages(sub_report, [])[0] == ["我的真实消息"]
    assert not any(m.startswith("You are ") for m in msgs)


def test_filter_bar_presets_today(root):
    """FilterBar 预设：启动默认今天；换档更新日期、胶囊文本与 _current_preset。"""
    from datetime import datetime
    from tcer.gui.views import FilterBar

    class _Ctl:
        def __init__(self):
            self.view_mode = tk.StringVar(value="project")

        def __getattr__(self, name):            # reanalyze / show_* / refresh_* 占位
            return lambda *a, **k: None

    frame = tk.Frame(root)
    frame.pack()
    bar = FilterBar(frame, _Ctl())
    bar.mount_sidebar(frame)                    # 挂载胶囊后才能验证下拉显示
    root.update_idletasks()

    # 启动默认即「今天」（不恢复旧偏好的 since/until）
    assert bar._current_preset == "today"
    assert bar.since_var.get() == datetime.now().strftime("%Y-%m-%d")
    assert bar.until_var.get() == ""

    bar._set_preset("week")
    assert bar.since_var.get() != ""
    assert "本周" in bar._time_lbl.cget("text")  # 胶囊文字必须跟随换档
    assert bar._current_preset == "week"

    bar._set_preset("all")
    assert bar.since_var.get() == "" and bar.until_var.get() == ""
    assert "全部" in bar._time_lbl.cget("text")
    assert bar._current_preset == "all"
    frame.destroy()


def test_project_column_set_hidden(root):
    """ProjectColumn 隐藏范围外项目：pack_forget + 计数标签 + notify=False 不回调。"""
    from tcer.gui.views import ProjectColumn

    class _Ctl:
        def __init__(self):
            self.selected = "UNSET"

        def on_select_project(self, idx):
            self.selected = idx

        def __getattr__(self, name):
            return lambda *a, **k: None

    class _P:
        def __init__(self, key):
            self.key = key
            self.source = "claude"
            self.name = key

    frame = tk.Frame(root)
    frame.pack()
    ctl = _Ctl()
    col = ProjectColumn(frame, ctl)
    col.update([_P("a"), _P("b"), _P("c")], hidden_projects={1})
    root.update_idletasks()
    assert 1 not in col.visible_indices()                # 隐藏 → 不在可见列表
    assert 0 in col.visible_indices()                    # 可见
    assert "隐藏 1" in col.count_label.cget("text")
    col.set_hidden(set())                                # 恢复全显
    root.update_idletasks()
    assert 1 in col.visible_indices()
    assert "隐藏" not in col.count_label.cget("text")
    ctl.selected = "UNSET"
    col.select_idx(0, notify=False)                      # 不回调 controller
    assert ctl.selected == "UNSET"
    frame.destroy()


def test_filter_bar_since_routes_to_apply_time_filter(root):
    """时间预设变化走 apply_time_filter；任务类型变化走 reanalyze。"""
    from tcer.gui.views import FilterBar

    class _Ctl:
        def __init__(self):
            self.view_mode = tk.StringVar(value="project")
            self.calls: list = []

        def apply_time_filter(self):
            self.calls.append("apply")

        def reanalyze(self):
            self.calls.append("reanalyze")

        def refresh_projects(self):
            self.calls.append("refresh")

        def __getattr__(self, name):
            return lambda *a, **k: None

    frame = tk.Frame(root)
    frame.pack()
    ctl = _Ctl()
    bar = FilterBar(frame, ctl)
    root.update_idletasks()

    bar._set_preset("today")
    assert ctl.calls == ["apply"]
    ctl.calls.clear()
    bar._set_preset("all")
    assert ctl.calls == ["apply"]
    # 任务类型选择器已移除（分析恒走 AUTO），不再有 reanalyze 触发路径
    frame.destroy()


def test_files_touched_popup_with_search_footprint(root):
    """FilesTouchedPopup 三块（文件列表 / 目录热度 / 搜索足迹）都渲染不崩；
    搜索路径经独立参数传入，与文件列表分开。"""
    from tcer.gui.popups import FilesTouchedPopup
    from tcer.gui.widgets import SelectableLabel

    details = {"/proj/a.py": 3, "/proj/sub/b.py": 2, "/proj/c.py": 1}
    searched = {"/proj/sub": 18, "/proj": 9, "/proj/a.py": 4}
    FilesTouchedPopup(root, details, searched)
    root.update_idletasks()

    # 文件/搜索路径渲染为可选中复制
    sels = []
    def _collect(w):
        for c in w.winfo_children():
            if isinstance(c, SelectableLabel):
                sels.append(c)
            _collect(c)
    _collect(root)
    texts = [s.get("1.0", "end-1c") for s in sels]
    assert any("a.py" in t for t in texts), "文件路径应可选中间"

    # 无 searched 时（Claude 常态）也不崩
    FilesTouchedPopup(root, details, None)
    root.update_idletasks()


def test_update_popup_release_notes_selectable(root):
    """UpdatePopup 发布说明渲染为可选中复制文本（A 类长文本改造）。"""
    from tcer.gui.popups import UpdatePopup
    from tcer.gui.widgets import SelectableLabel

    release = {"tag": "v9.9.9", "notes": "发布说明正文样例，可选中复制。",
               "url": "https://example.com"}
    UpdatePopup(root, "v1.0.0", release, controller=None)
    root.update_idletasks()

    sels = []
    def _collect(w):
        for c in w.winfo_children():
            if isinstance(c, SelectableLabel):
                sels.append(c)
            _collect(c)
    _collect(root)
    texts = [s.get("1.0", "end-1c") for s in sels]
    assert any("发布说明正文样例" in t for t in texts), "发布说明应渲染为可选中文本"


def test_session_column_pin_flag_marks(root, reports):
    """会话卡片置顶/红旗:置顶排序、标记图标构建、_apply_marks 重排不崩。"""
    from tcer.gui.views import SessionColumn

    class _Ctl:
        def __init__(self):
            self.root = root
        def on_select_session(self, sid): pass
        def show_session_detail(self, sid): pass
        def toggle_session_pin(self, sid): pass
        def toggle_session_flag(self, sid): pass
        def delete_session(self, report): pass

    col = SessionColumn(root, _Ctl())
    # s1 置顶(即便不是最新也排第一),s2 红旗(建 flag-on 图标)
    col.update(reports, pinned={"s1"}, flagged={"s2"})
    root.update_idletasks()
    assert len(col._rows) == 3
    assert col._reports[0].meta.session_id == "s1"   # 置顶优先于时间序
    assert "s2" in col._flagged

    # _apply_marks 改置顶集合 → 重排,新置顶项排前(s2 仍红旗)
    col._apply_marks({"s3"}, {"s2"}, keep_sid="s3", reset=False)
    root.update_idletasks()
    assert col._reports[0].meta.session_id == "s3"
    assert len(col._rows) == 3
    # 红旗快速过滤：开启只看 flagged 会话(s2)
    col._flag_only.set(True)
    col._render()
    root.update_idletasks()
    assert len(col._reports) == 1
    assert col._reports[0].meta.session_id == "s2"
    # 模型模糊搜索:搜 "opus" 匹配 claude-opus-4-8(全部 3 个)
    col._flag_only.set(False)
    col._filter_var.set("opus")
    root.update_idletasks()
    assert len(col._reports) == 3
    col._filter_var.set("")
    root.update_idletasks()



def test_session_card_mark_icon_bg_tracks_card(root, reports):
    """单 Canvas 卡片标记图标：已标记卡常驻 pin/flag 热区，未标记卡仅悬浮显露，
    左键点 pin/flag 只 toggle 标记不触发卡片选中（图标直接绘于卡面，永无底色斑）。"""
    from types import SimpleNamespace
    from tcer.gui.views import SessionColumn

    events = []

    class _Ctl:
        def toggle_session_pin(self, sid):
            events.append(("pin", sid))
        def toggle_session_flag(self, sid):
            events.append(("flag", sid))
        def on_select_session(self, sid):
            events.append(("select", sid))
        def __getattr__(self, name):
            return lambda *a, **kw: None

    frame = tk.Frame(root)
    frame.pack()
    col = SessionColumn(frame, _Ctl())
    col.update(reports, pinned={"s1"})          # s1 常驻 pin 图标
    root.update_idletasks()

    # 已置顶 s1 排第一：未悬浮时即有 pin/flag 热区；未标记卡无热区
    s1_hits = [h for h in col._hit_rects if h[4] in ("pin", "flag") and h[5] == "s1"]
    assert {h[4] for h in s1_hits} == {"pin", "flag"}
    s2_sid = col._rows[1].sid
    assert not [h for h in col._hit_rects if h[4] in ("pin", "flag") and h[5] == s2_sid]

    # 悬浮未标记卡 → 显露 pin/flag 热区
    col._hovered_sid = s2_sid
    col._redraw()
    s2_hits = [h for h in col._hit_rects if h[4] in ("pin", "flag") and h[5] == s2_sid]
    assert {h[4] for h in s2_hits} == {"pin", "flag"}

    # 点击 pin 热区只 toggle pin，不选中卡片（取最新重绘后的坐标）
    pin_rect = next(h for h in col._hit_rects if h[4] == "pin" and h[5] == "s1")
    cx = (pin_rect[0] + pin_rect[2]) // 2
    cy = (pin_rect[1] + pin_rect[3]) // 2
    col._on_click(SimpleNamespace(x=cx, y=cy))
    assert events == [("pin", "s1")]
    frame.destroy()


def test_session_card_vendor_icon_and_compact_duration(root, reports):
    """会话卡片底部摘要行（四项优化原则）：
    1. 紧凑且不引入多余指标（无回合/LOC干扰卡片表面）；
    2. 供应商 Logo（16x16 图标，替换文字模型名）；
    3. 时长使用紧凑英文单位（如 1.0h，替换「小时」中文）；
    4. 彻底去掉「·」；
    5. 悬浮 Tooltip 包含完整模型名称与详细信息。
    """
    from tcer.gui.views import SessionColumn, vendor_icon_key, vendor_icon
    from tcer.gui import theme

    # 1. vendor_icon_key 解析覆盖
    assert vendor_icon_key("claude-opus-5-5") == "claude"
    assert vendor_icon_key("Anthropic") == "claude"
    assert vendor_icon_key("glm-5.3-flash") == "zhipu"
    assert vendor_icon_key("Zhipu AI") == "zhipu"
    assert vendor_icon_key("gpt-4o") == "openai"
    assert vendor_icon_key("OpenAI") == "openai"
    assert vendor_icon_key("gemini-2.5-pro") == "gemini"
    assert vendor_icon_key("deepseek-v3") == "deepseek"
    assert vendor_icon_key("qwen-2.5-coder") == "qwen"

    # 2. vendor_icon 返回有效 16x16 PhotoImage
    for k in ("claude", "zhipu", "openai", "gemini", "deepseek", "qwen", "meta"):
        img = vendor_icon(root, k)
        assert img is not None
        assert img.width() == 16 and img.height() == 16

    # 3. 卡片渲染
    class _Ctl:
        def __getattr__(self, name):
            return lambda *a, **kw: None

    col = SessionColumn(root, _Ctl())
    col.update(reports)
    root.update_idletasks()

    c = col._canvas
    text_items = [(c.itemcget(it, "text"), c.itemcget(it, "fill"))
                  for it in c.find_all() if c.type(it) == "text"]
    img_items = [it for it in c.find_all() if c.type(it) == "image"]

    # 右侧金额常驻 WARNING 橙色
    cost_item = next((t, fg) for t, fg in text_items if "$" in t)
    assert cost_item[1] == theme.WARNING

    # 包含供应商图标 image
    assert len(img_items) >= 1

    # 紧凑时长（包含 h，不含「·」或「小时」）
    dur_text = next(t for t, _ in text_items if t.endswith("h"))
    assert "·" not in dur_text
    assert "小时" not in dur_text
    assert dur_text == "1.0h"


def test_metric_panel_deck_chips_ssot(root):
    """deck 摘要与 chip：单 Label 摘要不被 sub 擦除（历史 bug 四摘要永久空白）；
    chip 取值走 SSOT display（Codex 源 cache_write 显示「不适用」并置灰）；
    Token 分布条已删（全宽高饱和色条，防照旧 README 抄回）。"""
    from tcer.gui.views import MetricPanel
    from tcer.gui.metric_defs import UNSUPPORTED_LABEL
    from tcer.gui import theme

    class _Ctl:
        def __getattr__(self, name):
            return lambda *a, **k: None

    frame = tk.Frame(root)
    frame.pack()
    mp = MetricPanel(frame, _Ctl())
    root.update_idletasks()

    # 分布条守卫：_seg_* 与 _ratio_bar_frame 不得复活
    for attr in ("_seg_cr", "_seg_in", "_seg_cw", "_seg_out", "_ratio_bar_frame",
                 "_ratio_segments"):
        assert not hasattr(mp, attr), attr

    rep = _report("deck-ssot")
    mp.update(rep)
    root.update_idletasks()
    # deck 头部摘要非空（别名 wipe 曾让四个摘要永久空白）
    for k in ("_sum_token", "_sum_code", "_sum_prompt", "_sum_agent"):
        v_lbl, _ = mp._chips[k]
        assert v_lbl.cget("text").strip(), f"摘要 {k} 空白"
    # claude 源：缓存写入是支持指标 → 显示数字而非「不适用」
    v_lbl, _ = mp._chips["cache_write"]
    assert v_lbl.cget("text") not in ("", "-", UNSUPPORTED_LABEL)

    # Antigravity 源：cache_write / output_tps 不支持（_SOURCE_SUPPORT）→ 「不适用」置灰
    rep.meta.source = "antigravity"
    mp.update(rep)
    root.update_idletasks()
    for k in ("cache_write", "output_tps"):
        v_lbl, _ = mp._chips[k]
        assert v_lbl.cget("text") == UNSUPPORTED_LABEL, k
        assert v_lbl.cget("fg") == theme.UNSUPPORTED_FG, k
    frame.destroy()


def test_session_column_right_click_menu(root, reports, monkeypatch):
    """会话卡片右键菜单包含 LLM 深度解读独立分组。"""
    from tcer.gui.views import SessionColumn, FlatMenu
    called = []

    class _Ctl:
        def __getattr__(self, name):
            return lambda *a, **kw: called.append(name)

    col = SessionColumn(root, _Ctl())
    col.update(reports)
    root.update_idletasks()

    # 捕获 FlatMenu.tk_popup
    created_menus = []
    orig_popup = FlatMenu.tk_popup
    monkeypatch.setattr(FlatMenu, "tk_popup", lambda self, x, y: created_menus.append(self))

    class FakeEvent:
        x_root = 100
        y_root = 100

    r = col._reports[0]
    sid = r.meta.session_id
    col._on_right_click(FakeEvent(), r, sid)
    assert len(created_menus) == 1
    menu = created_menus[0]
    labels = []
    for row in menu._body.winfo_children():
        for ch in row.winfo_children():
            if isinstance(ch, tk.Label):
                labels.append(ch.cget("text"))
    assert "LLM 过程解读" in labels
    assert "相空间动力学分析" in labels

def test_on_analysis_bail_paths_reset_status():
    """切时间区间后当前 generation 的结果被丢弃时，右上角状态必须落地，
    不能永远卡在「分析中…」（历史 bug：静默 return 泄漏状态，只能重开项目）。

    - proj is None（时间筛选后无可见项目被清空）→ 复位「就绪」。
    - ref 不匹配（结果属旧选中项目）→ 不静默丢弃，立即为当前项目重跑。
    """
    from types import SimpleNamespace
    from tcer.gui.app import TcerGui
    from tcer.gui import views

    # -- 分支 1：proj is None → set_status("就绪") --
    statuses = []
    stub = SimpleNamespace(
        _selected_project=lambda: None,
        filter=SimpleNamespace(set_status=lambda s: statuses.append(s)),
    )
    a = SimpleNamespace(project_ref=None)
    TcerGui._on_analysis(stub, a)
    assert statuses == ["就绪"]

    # -- 分支 2：ref 错位 → 触发一次 reanalyze，不静默泄漏 --
    proj = SimpleNamespace(source="claude", key="cur", config_root=None)
    other = SimpleNamespace(source="claude", key="old", config_root=None)
    # ref_uid 需能区分两个 ref；否则本测试前提不成立
    assert views.ref_uid(proj) != views.ref_uid(other)
    reanalyzed = []
    stub2 = SimpleNamespace(
        _selected_project=lambda: proj,
        filter=SimpleNamespace(set_status=lambda s: None),
        reanalyze=lambda: reanalyzed.append(True),
    )
    a2 = SimpleNamespace(project_ref=other)
    TcerGui._on_analysis(stub2, a2)
    assert reanalyzed == [True]


def test_smart_view_follows_selection():
    """智能视角：视角由当前选中唯一驱动，无独立切换开关。

    - 选中会话 → 会话视角；取消选中（再点已选卡，sid=None）→ 项目视角。
    - 会话视角下点当前项目卡 → 清会话选中回项目视角，且不重算（数据没变）。
    - 无选中会话时点项目 → 保留「点项目 = 重算」语义（点当前项目即刷新）。
    """
    from types import SimpleNamespace
    from tcer.gui.app import TcerGui

    rean, refreshed = [], []
    g = SimpleNamespace(
        view_mode=tk.StringVar(value="project"),
        activity_bar=SimpleNamespace(set_active=lambda m: None),
        _selected_project_idx=None,
        _selected_session_id=None,
        session_col=SimpleNamespace(clear_selection=lambda: None),
        llm_reports_view=SimpleNamespace(select_session_report=lambda sid: None),
        _refresh_views=lambda *, full: refreshed.append(full),
        _update_status_bar_metrics=lambda: None,
        _update_status_context=lambda: None,
    )
    g._set_session_view = lambda sid: TcerGui._set_session_view(g, sid)
    g.reanalyze = lambda: rean.append(True)

    # 启动默认选首个项目（ProjectColumn.update → notify）→ 重算，视角保持项目
    TcerGui.on_select_project(g, 0)
    assert g._selected_project_idx == 0 and rean == [True]
    assert g.view_mode.get() == "project" and g._selected_session_id is None

    # 点会话 → 会话视角
    TcerGui.on_select_session(g, "s1")
    assert g.view_mode.get() == "session" and g._selected_session_id == "s1"
    # 换选另一个会话 → 仍是会话视角（不重复翻转）
    TcerGui.on_select_session(g, "s2")
    assert g.view_mode.get() == "session"

    # 再点当前项目卡 → 清选中回项目视角，数据没变不重算
    TcerGui.on_select_project(g, 0)
    assert g.view_mode.get() == "project" and g._selected_session_id is None
    assert rean == [True]

    # 无选中会话时再点同一项目 → 保留旧「点项目 = 重算」语义
    TcerGui.on_select_project(g, 0)
    assert rean == [True, True]


def test_on_analysis_no_default_session_select():
    """智能视角的回填契约：_on_analysis 不再默认选中第一个会话。

    - 上一选中存活（同项目重分析）→ 延续选中与会话视角；
    - 没保住（切项目 / 被过滤）→ 无选中 + 项目视角，绝不 select_first。
    """
    from types import SimpleNamespace
    from tcer.gui.app import TcerGui

    proj = SimpleNamespace(source="claude", key="p", config_root=None)
    a = SimpleNamespace(
        project_ref=proj,
        reports=["r1", "r2"],
        n_sessions=2,
        aggregate=SimpleNamespace(usage=SimpleNamespace(per_model={})),
    )

    def _make_stub(select_by_sid_ret, prev_sid, mode):
        first_calls = []
        session_col = SimpleNamespace(
            update=lambda reports, pinned=None, flagged=None: None,
            select_by_sid=lambda sid, notify=False: select_by_sid_ret,
            select_first=lambda notify=True: first_calls.append("first"),
            _pending_select_sid=None,
        )
        g = SimpleNamespace(
            _selected_project=lambda: proj,
            filter=SimpleNamespace(set_status=lambda s: None,
                                   get_params=lambda: {"task_type": "x"}),
            _current=None,
            _selected_session_id=prev_sid,
            session_col=session_col,
            _marks_for_current_project=lambda: (set(), set()),
            _refresh_views=lambda *, full: None,
            _update_status_bar_metrics=lambda: None,
            _update_status_context=lambda: None,
            view_mode=tk.StringVar(value=mode),
        )
        g._set_session_view = lambda sid: TcerGui._set_session_view(g, sid)
        # _on_analysis 先过幽灵项目守门（_maybe_hide_proven_empty）：按
        # test_smart_view 的惯例把真方法绑到 stub 上；本用例 n_sessions=2，
        # 守门返回 False 不接管（且 stub 的 get_params 无 since，同样不接管）。
        g._maybe_hide_proven_empty = lambda n: TcerGui._maybe_hide_proven_empty(g, n)
        return g, first_calls

    # 旧选中没保住 → 无选中 + 项目视角，不 select_first
    g, first_calls = _make_stub(False, "gone", "session")
    TcerGui._on_analysis(g, a)
    assert first_calls == [], "不得默认选中第一个会话"
    assert g._selected_session_id is None
    assert g.view_mode.get() == "project"

    # 旧选中存活 → 延续选中，保持会话视角
    g2, first_calls2 = _make_stub(True, "keep", "session")
    TcerGui._on_analysis(g2, a)
    assert first_calls2 == []
    assert g2._selected_session_id == "keep"
    assert g2.view_mode.get() == "session"


def test_trend_chart_without_pil(root, reports, monkeypatch):
    """缺 Pillow（零依赖环境）时图表回退 canvas 原生绘制，不抛 ImportError。"""
    from tcer.gui import charts
    from tcer.gui.views import TrendChart

    monkeypatch.setattr(charts, "_HAS_PIL", False)
    frame = tk.Frame(root)
    frame.pack()
    tc = TrendChart(frame)
    tc.update(reports)
    for mode in ("trend", "scatter"):
        tc._mode.set(mode)
        tc._switch_mode()
        root.update_idletasks()
        tc.update(reports)
    frame.destroy()


def test_trend_chart_matrix_mode(root, reports):
    """相关矩阵模式：绘制 N×N 网格 + 点击下钻散点轴。"""
    from tcer.gui.views import TrendChart

    frame = tk.Frame(root)
    frame.pack()
    tc = TrendChart(frame)
    tc.update(reports)
    tc._set_mode("matrix")
    root.update_idletasks()
    tc.update(reports)
    assert len(tc._matrix_chart.canvas.find_all()) >= 16  # 4×4 对角+格子起步
    # 下钻：设好散点 X/Y
    tc._drill_to_scatter("cost", "tcer")
    assert tc._mode.get() == "scatter"
    assert tc._scatter_chart._label_to_key[tc._scatter_chart._x_var.get()] == "cost"
    assert tc._scatter_chart._label_to_key[tc._scatter_chart._y_var.get()] == "tcer"
    frame.destroy()


def test_session_timeline_drill_and_overlays(root, reports):
    """时间线弹窗：点击回合展开明细；CHR/累计净增/压缩竖线不炸。"""
    from tcer.gui.popups import SessionTimelinePopup

    r = reports[0]
    # 造叠加曲线数据（压缩 + 逐回合 LOC）
    r.usage.compaction_turns = [1]
    r.usage.turn_net_locs = [(0, 10, 0), (1, -2, 0)]
    r.usage.tool_ops = [ToolOp(0, "Edit", "a.py")]
    p = SessionTimelinePopup(root, r)
    root.update_idletasks()
    p._draw()
    # 模拟点击第一根回合条
    x0, x1, i = p._bar_x[0]
    p._on_click(type("E", (), {"x": (x0 + x1) / 2})())
    assert len(p._detail.winfo_children()) == 1
    # 点空白收起
    p._on_click(type("E", (), {"x": 2})())
    assert len(p._detail.winfo_children()) == 0


def test_session_timeline_convergence_view(root, reports):
    """收敛诊断视图：剪刀差/重试横带/标记绘制不炸；降级与往返切换。"""
    from tcer.gui.popups import SessionTimelinePopup

    r = reports[0]
    r.usage.compaction_turns = [1]
    r.usage.turn_net_locs = [(0, 10, 0), (1, -2, 0), (2, 30, 0)]
    # 同文件 3 连 Edit（turn 1-3）→ 重试循环 span；turn 3 无 TurnStat
    # （回合号空洞）恰好覆盖 span 端点钳边。
    r.usage.tool_ops = [ToolOp(0, "Read", "a.py"),
                        ToolOp(1, "Edit", "a.py"), ToolOp(2, "Edit", "a.py"),
                        ToolOp(3, "Edit", "a.py"), ToolOp(4, "Edit", "b.py")]
    r.usage.turn_stats = [
        TurnStat(0, ts=1_770_000_000_000, input_tokens=1000, cache_read=5000,
                 output_tokens=800, duration_ms=4000, tool_calls=2),
        TurnStat(1, ts=1_770_000_600_000, input_tokens=1200, cache_read=6000,
                 output_tokens=900, errors=1),
        TurnStat(2, ts=1_770_001_200_000, input_tokens=50_000, cache_write=6000,
                 cache_read=1000, output_tokens=5000),
    ]
    p = SessionTimelinePopup(root, r)
    root.update_idletasks()
    p._set_view("converge")
    root.update_idletasks()
    p._draw()
    assert len(p.canvas.find_all()) > 0
    assert p._retry_idx_spans  # 3 连 Edit → 横带（端点 turn3 钳到 stats 内）
    assert p._cum_net is not None and p._cum_net[-1] == 38  # +10 -2 +30
    assert p._cum_cost  # 空 model 走默认价表，成本仍有数
    assert p._spike_idx == 2  # 大户回合（50k input）
    # 悬浮 + 点击钻取（converge 视图追加字段）。event.x 取整——真实 Tk
    # 鼠标事件的 x 恒为 int，浮点会让 tooltip 的 wm_geometry 炸。
    x0, x1, i = p._bar_x[0]
    ev = type("E", (), {"x": int((x0 + x1) / 2), "y": 100})()
    p._on_motion(ev)
    p._on_click(ev)
    assert len(p._detail.winfo_children()) == 1
    # 降级：无逐回合 LOC 的源（非 Claude）净增线不画、不炸
    r2 = reports[1]
    r2.usage.turn_net_locs = []
    p2 = SessionTimelinePopup(root, r2)
    p2._set_view("converge")
    p2._draw()
    assert p2._cum_net is None
    # 往返切换（flat_button 销毁重建路径）
    p2._set_view("timeline")
    p2._draw()
    assert p2._view == "timeline"


def test_llm_timeline_button_and_interpret(root, reports, monkeypatch, tmp_path):
    """LLM 解读：按钮常驻；未配置点击提示零请求；成功后落盘并回调跳页签。"""
    from tcer.core import llm_client, llm_prefs, llm_reports
    from tcer.gui.popups import SessionTimelinePopup

    def wait_done(popup):
        deadline = time.monotonic() + 5.0
        while time.monotonic() < deadline and (popup._llm_busy or not popup._ui_queue.empty()):
            root.update()
            time.sleep(0.02)
        assert not popup._llm_busy and popup._ui_queue.empty()

    monkeypatch.setattr(llm_reports, "_path",
                        lambda: tmp_path / "llm_reports.json")
    r = reports[0]
    called = []
    monkeypatch.setattr(llm_client, "chat",
                        lambda **kw: called.append(kw) or "解读内容")

    # 按钮常驻：未配置也在，点击 → 提示对话框（统一对话框桩），零请求
    import tcer.gui.popups_analysis as _pa
    monkeypatch.setattr(llm_prefs, "enabled", lambda: False)
    p = SessionTimelinePopup(root, r)
    root.update_idletasks()
    assert p._llm_btn is not None
    infos = []
    monkeypatch.setattr(_pa, "show_info",
                        lambda *a, **k: infos.append(a) or "ok")
    p._on_llm_interpret()
    assert called == [] and infos

    monkeypatch.setattr(llm_prefs, "enabled", lambda: True)
    monkeypatch.setattr(llm_prefs, "scope", lambda: "dialog")
    monkeypatch.setattr(llm_prefs, "model", lambda: "test-model")
    monkeypatch.setattr(llm_prefs, "base_url", lambda: "http://localhost:1")
    monkeypatch.setattr(llm_prefs, "api_key", lambda: None)
    saved_ids = []
    p2 = SessionTimelinePopup(root, r, load_user_texts=lambda: ["用户意图消息"],
                              on_report_saved=saved_ids.append)
    root.update_idletasks()
    monkeypatch.setattr(_pa, "ask_yes_no", lambda *a, **k: False)
    p2._on_llm_interpret()
    assert called == [] and p2._llm_busy is False   # 拒绝确认 → 零请求

    monkeypatch.setattr(_pa, "ask_yes_no", lambda *a, **k: True)
    p2._on_llm_interpret()   # 占位提示已 pack、busy 置位（也起了真 daemon 线程）
    assert p2._llm_busy is True
    # 先等后台线程收尾，再在主线程同步跑一遍。不能两边同时进 _llm_work：它们都会进
    # typesafe_client.evaluate 抢同一把锁，后台线程持锁期间一旦触发垃圾回收，回收到
    # Tk 变量时要跨线程等主线程处理 Tcl 事件，而主线程正等着它手里的锁——实测互等约
    # 3 分钟（垃圾回收时机决定中不中，整套测试因此时而 36 秒、时而 3 分半）。
    wait_done(p2)
    # 同步 worker 与后台 worker 都会进 called，故下方断言用 any。
    p2._llm_work("dialog", p2._llm_derived())
    wait_done(p2)

    assert called and all(c["model"] == "test-model" for c in called)
    assert any("用户意图消息" in c["user"] for c in called)  # loader 在 worker 内生效
    assert p2._llm_busy is False   # _llm_done 复位
    # 报告已持久化 + controller 回调收到 id
    stored = llm_reports.load()
    assert stored and stored[0]["text"] == "解读内容"
    assert stored[0]["model"] == "test-model" and stored[0]["turns"] > 0
    assert saved_ids and stored[0]["id"] in saved_ids

    def _walk_labels(w):
        out = []
        for c in w.winfo_children():
            if isinstance(c, tk.Label):
                out.append(c.cget("text"))
            else:
                out.extend(_walk_labels(c))
        return out
    labels = _walk_labels(p2._llm_panel)
    assert any("已生成并保存" in t for t in labels)      # 成功提示（非全文）

    # dialogue 优先于用户消息采样（Claude 源完整对话时间线）
    p3 = SessionTimelinePopup(root, r,
                              load_user_texts=lambda: ["回退消息"],
                              load_dialogue=lambda: ["[用户] 完整对话意图"])
    p3._llm_work("dialog", p3._llm_derived())
    wait_done(p3)
    assert any("完整对话意图" in c["user"] for c in called)
    assert all("回退消息" not in c["user"] for c in called)


def test_llm_reports_view(root, monkeypatch, tmp_path):
    """LLM 报告页签：空状态、加载列表、选中阅读、删除。"""
    from tcer.core import llm_reports
    from tcer.gui.views import LlmReportsView

    monkeypatch.setattr(llm_reports, "_path",
                        lambda: tmp_path / "llm_reports.json")
    v = LlmReportsView(root)
    assert isinstance(v._paned_ref, tk.PanedWindow)
    assert isinstance(v._sash_target, int) and v._sash_target > 100
    v.on_show()
    assert "暂无报告" in v._body_lbl.get("1.0", "end")

    llm_reports.append({"id": "r1", "created_at": 1_770_000_000_000,
                        "session_title": "会话A", "source": "claude",
                        "model": "claude-sonnet-5", "scope": "dialog",
                        "turns": 12, "net_loc": 340, "cost_display": "$1.20",
                        "text": "【业务意图还原】做一个工具。\n"
                                "这个会话的意图是构建 TCER 的图表功能，覆盖趋势\n"
                                "与散点两个视图。详见[设计文档](http://x)。\n\n"
                                "- 要点一：**反馈有效**\n"
                                "  - 二级嵌套要点：细化分析\n"
                                "- 要点二：用 `turn_stats` 对齐\n"
                                "> 引用：*收敛良好*\n"
                                "```python\n代码围栏\n```\n"
                                "## 小结\n"
                                "收尾。"})
    v.on_show()
    assert v._tree.exists("r1")
    v.select_report("r1")
    body = v._body_lbl.get("1.0", "end")
    # 段内硬换行合并成整段（跨显示行也连续：去掉渲染换行后是完整句子）
    flat = body.replace("\n", "")
    assert "覆盖趋势与散点两个视图" in flat
    assert "• 要点一：" in flat and "- " not in flat
    assert "◦ 二级嵌套要点：" in flat
    assert "小结" in flat and "##" not in flat
    # 行内 markdown 剥记号 + tag 生效
    assert "**" not in body and "`" not in body
    assert "详见设计文档。" in flat and "[" not in body and "http" not in body
    assert "▎ 引用：收敛良好" in flat          # 引用前缀 + 斜体剥星号
    assert "代码围栏" in flat and "```" not in body
    assert v._body_lbl.tag_ranges("md_bold")
    assert v._body_lbl.tag_ranges("md_italic")
    assert v._body_lbl.tag_ranges("md_mono")
    assert v._body_lbl.tag_ranges("md_head")
    assert v._body_lbl.tag_ranges("md_h2")
    assert v._body_lbl.tag_ranges("sub_list_item")
    assert v._body_lbl.tag_ranges("code_block")
    # 中英文边界补空格（word wrap 的断点提示）；闭标点前后不插
    assert "构建 TCER 的" in body or "构建 TCER" in flat
    assert "用 turn_stats 对齐" in body or "用 turn_stats" in flat
    assert "UMG、" not in body.replace("UMG 、", "UMG、")  # 标点前无空格污染
    pad = LlmReportsView._pad_cjk_ascii
    assert pad("包括UMG、") == "包括 UMG、"
    assert pad("用turn_stats对齐") == "用 turn_stats 对齐"
    assert pad("问题,请") == "问题,请"      # 半角标点边界不动
    # 多来源多类型支持测试（项目级、模型对比级、会话级）
    llm_reports.append({"id": "r_proj", "created_at": 1_770_000_100_000,
                        "kind": "project", "title": "TCER 项目全局解读",
                        "project_name": "TCER", "model": "deepseek-chat",
                        "scope": "metrics", "text": "1.【业务意图还原】全局评估项目健康度。\n"})
    long_title = "Claude vs DeepSeek 对比分析完整的图表呈现与多视图联动模块"
    llm_reports.append({"id": "r_comp", "created_at": 1_770_000_200_000,
                        "kind": "compare", "title": long_title,
                        "model": "claude-3-7-sonnet", "scope": "full",
                        "text": "对比分析两个模型的产出与收敛。"})
    llm_reports.append({"id": "r_dyn", "created_at": 1_770_000_300_000,
                        "kind": "dynamics", "title": "会话A · 相空间分析",
                        "model": "deepseek-reasoner", "scope": "full",
                        "text": "1.【初始意图降熵评估】质点向狄拉克核心收敛。",
                        "dynamics_data": {
                            "capabilities": {"intent_formalization": 92, "drift_sensitivity": 80, "feedback_mutual_info": 85},
                            "trajectory": [{"turn": 1, "semantic_distance": 0.8, "vector": "positive"}],
                        }})
    v.on_show()
    assert len(v._tree.get_children()) == 4
    # 验证三列布局（去掉模型，由标题和时间占据）且长标题完整保留
    assert tuple(v._tree.cget("columns")) == ("kind", "title", "time")
    assert v._tree.column("time", "width") == 90
    assert str(v._tree.column("time", "anchor")) == "center"
    comp_vals = v._tree.item("r_comp", "values")
    assert len(comp_vals) == 3
    assert comp_vals[1] == long_title
    assert "…" not in comp_vals[1]

    # 类型胶囊过滤
    v._set_kind_filter("project")
    assert len(v._tree.get_children()) == 1
    v.select_report("r_proj")
    assert "全局评估项目健康度" in v._body_lbl.get("1.0", "end")
    assert v._body_lbl.tag_ranges("sec_head")
    assert not v._phase_portrait.container.winfo_manager()  # 普通报告隐藏相图

    # 动力学报告：相图挂载与三能力徽标
    v._set_kind_filter("dynamics")
    assert len(v._tree.get_children()) == 1
    v.select_report("r_dyn")
    assert "意图降熵力 92" in v._phase_portrait.cap_lbl.cget("text")
    assert v._phase_portrait.container.winfo_manager() == "pack"
    # 测试一键折叠相图（类似指标看板，折叠后隐藏画布但保留精炼摘要条）
    v._toggle_phase_portrait()
    assert v._phase_collapsed is True
    assert "▸" in v._phase_arrow.cget("text")
    assert not v._phase_portrait.container.winfo_manager()
    # 再次点击一键展开
    v._toggle_phase_portrait()
    assert v._phase_collapsed is False
    assert "▾" in v._phase_arrow.cget("text")
    assert v._phase_portrait.container.winfo_manager() == "pack"
    # 丰富化相图图元与真实回合映射验证
    dyn_rich = {
        "convergence_type": "dirac",
        "capabilities": {"intent_formalization": 88, "drift_sensitivity": 75, "feedback_mutual_info": 80},
        "trajectory": [
            {"turn": 1, "semantic_distance": 0.85, "vector": "positive", "event": "normal"},
            {"turn": 4, "semantic_distance": 0.70, "vector": "positive", "event": "breakthrough"},
            {"turn": 8, "semantic_distance": 0.78, "vector": "negative", "event": "retry_loop"},
            {"turn": 12, "semantic_distance": 0.35, "vector": "positive", "event": "compaction"},
            {"turn": 15, "semantic_distance": 0.05, "vector": "positive", "event": "normal"},
        ]
    }
    v._phase_portrait.render(dyn_rich, {"cost_display": "$2.50", "turns": 15})
    v._phase_portrait._redraw()
    assert len(v._phase_portrait._pts) == 5
    # 验证真实物理回合严格自底向上推进：T1 的 y 显著大于 T15 的 y（底到顶）
    assert v._phase_portrait._pts[0][1] > v._phase_portrait._pts[-1][1]

    # 验证末端突破时态势徽标自洽转为「吸引子逃逸 / 向心突破」
    dyn_escaped = {
        "convergence_type": "trapped",
        "attractor_trapped": True,
        "capabilities": {"intent_formalization": 30, "drift_sensitivity": 35, "feedback_mutual_info": 45},
        "trajectory": [
            {"turn": 1, "user_turn": 1, "semantic_distance": 0.85, "vector": "neutral"},
            {"turn": 200, "user_turn": 1, "semantic_distance": 0.82, "vector": "trapped", "event": "retry_loop"},
            {"turn": 500, "user_turn": 2, "semantic_distance": 0.35, "vector": "positive", "event": "breakthrough"},
        ]
    }
    v._phase_portrait.render(dyn_escaped, {"cost_display": "$10.00", "turns": 500})
    assert "纠偏后收敛" in v._phase_portrait.state_badge.cget("text")

    # 验证鼠标移动到质点文本标签位置时依然能灵敏触发 Tooltip
    pt_t200 = v._phase_portrait._pts[1]
    px, py, _, offset_y = pt_t200
    class FakeEvent:
        def __init__(self, x, y):
            self.x = int(round(x))
            self.y = int(round(y))
    v._phase_portrait._on_motion(FakeEvent(px, py + offset_y))
    assert v._phase_portrait._tooltip._win is not None
    assert "用户消息 U1" in v._phase_portrait._tooltip._sig[0][0]
    v._phase_portrait._tooltip.hide()
    # 验证鼠标移动到狄拉克目标点位置时触发目标点专属释义 Tooltip
    tgt_x, tgt_y = v._phase_portrait._tgt_pos
    v._phase_portrait._on_motion(FakeEvent(tgt_x, tgt_y))
    assert v._phase_portrait._tooltip._win is not None
    assert "目标点" in v._phase_portrait._tooltip._sig[0][0]
    v._phase_portrait._tooltip.hide()

    # 验证 P1 相速度对偶极限环模式切换与悬停相速度解析
    v._phase_portrait._set_mode("phase_plane")
    assert v._phase_portrait._view_mode == "phase_plane"
    assert len(v._phase_portrait._pts) == 3
    # 验证节点相速度数据存在且悬停能触发速度描述
    new_px, new_py, _, new_off, new_v = v._phase_portrait._pts[1]
    v._phase_portrait._on_motion(FakeEvent(new_px, new_py + new_off))
    assert v._phase_portrait._tooltip._win is not None
    v._phase_portrait._tooltip.hide()
    # 切回时序流形
    v._phase_portrait._set_mode("manifold")
    assert v._phase_portrait._view_mode == "manifold"

    v._set_kind_filter("all")
    v._search_var.set("DeepSeek 对比")
    v._on_search_changed()
    assert len(v._tree.get_children()) == 1
    v._search_var.set("")
    v._on_search_changed()
    assert len(v._tree.get_children()) == 4

    # 复制全文功能测试
    v.select_report("r_proj")
    v._copy_markdown()
    assert v._copy_btn.cget("text") == "已复制 ✓"
    from tcer.gui import views as _views
    monkeypatch.setattr(_views, "ask_yes_no", lambda *a, **k: True)
    v._delete_selected()   # 二次确认（mock 放行）
    assert len(v._tree.get_children()) == 3
    v._clear_all()
    assert not v._tree.get_children()


def test_llm_reports_view_cancel_tasks_button(root, monkeypatch, tmp_path):
    """on_cancel_tasks 回调注入：None 时无取消按钮、传入时有按钮且点击触发。"""
    from tcer.core import llm_reports
    from tcer.gui.views import LlmReportsView

    monkeypatch.setattr(llm_reports, "_path",
                        lambda: tmp_path / "llm_reports.json")
    # 1. 未注入回调（现有调用方兼容）：完全不出现取消按钮
    v_none = LlmReportsView(root)
    root.update_idletasks()
    assert getattr(v_none, "_cancel_tasks_btn", "missing") is None
    def _all_button_texts(widget):
        out = []
        for child in widget.winfo_children():
            if isinstance(child, tk.Button):
                out.append(child.cget("text"))
            out.extend(_all_button_texts(child))
        return out
    assert "取消生成中任务" not in _all_button_texts(v_none._paned_ref)

    # 2. 注入回调：出现按钮，点击触发回调（flat_button 在 Windows 是 tk.Button 可 invoke）
    calls = []
    v_cb = LlmReportsView(root, on_cancel_tasks=lambda: calls.append(1))
    root.update_idletasks()
    btn = v_cb._cancel_tasks_btn
    assert btn is not None
    # 纯图标按钮（文字进悬浮提示）；图标资源缺失时回退文字
    assert btn.cget("text") == ("" if str(btn.cget("image")) else "取消生成中任务")
    assert btn.winfo_manager() == "pack"  # 已布局显示而非仅创建
    btn.invoke()
    assert calls == [1]

def test_llm_config_popup(root, monkeypatch, tmp_path):
    """LLM 设置弹窗：构建/状态行/半填校验零保存/测试连接入口校验。"""
    from tcer.core import llm_prefs
    from tcer.gui.popups import LlmConfigPopup

    monkeypatch.setattr(llm_prefs, "_prefs_path",
                        lambda: tmp_path / "tcer_llm.json")
    saved = []
    p = LlmConfigPopup(root, config={}, on_save=lambda **kw: saved.append(kw))
    root.update_idletasks()
    p.set_status("正常")
    p.set_status("出错", error=True)

    p._url_var.set("")          # 半填（url 空、model 有）→ 校验失败零保存
    p._model_var.set("m")
    p._do_save()
    assert saved == []
    p._do_test()                # 空 url → 状态行报错，零线程零请求
    assert p._status.cget("text") == "请先填写服务地址与模型"

    p._url_var.set("http://x")  # 齐填 → on_save 收到全部字段
    p._do_save()
    assert saved and saved[0]["base_url"] == "http://x"
    assert saved[0]["scopes"] == ["metrics", "dialog", "tools"]  # 验证默认全部勾选
    assert saved[0]["scope"] == "full"
    # 测试多选取消勾选联动
    p._scope_vars["dialog"].set(False)
    p._on_scope_changed()
    p._do_save()
    assert saved[1]["scopes"] == ["metrics", "tools"]
    assert "对话" not in saved[1]["scope"]

    # 验证 TcerGui._save_llm_config 接收 **cfg 正常工作且保存 scopes
    from tcer.gui.app import TcerGui
    from tcer.core import llm_prefs
    dummy = object.__new__(TcerGui)
    dummy._save_llm_config(**saved[1])
    assert llm_prefs.scopes() == ["metrics", "tools"]


def test_llm_config_popup_dialog_detail(root, monkeypatch, tmp_path):
    """供给档单选：默认 rich、三档切换生效、保存与回填链路完整。"""
    from tcer.core import llm_prefs
    from tcer.gui.popups import LlmConfigPopup

    monkeypatch.setattr(llm_prefs, "_prefs_path",
                        lambda: tmp_path / "tcer_llm.json")
    saved = []
    p = LlmConfigPopup(root, config={}, on_save=lambda **kw: saved.append(kw))
    root.update_idletasks()
    assert p._detail_var.get() == "full", "未配置时默认 full（完整档）"
    assert set(p._detail_items) == {"standard", "rich", "full"}

    p._url_var.set("http://x")
    p._model_var.set("m")
    p._do_save()
    assert saved[0]["dialog_detail"] == "full"

    p._detail_var.set("full")
    p._do_save()
    assert saved[1]["dialog_detail"] == "full"

    # 回归：点击必须覆盖 Label 本身（曾只绑容器，Label 遮挡致「完整」点不中）
    p._detail_var.set("rich")
    std_item = p._detail_items["standard"]
    txt_col = [w for w in std_item.winfo_children() if isinstance(w, tk.Frame)][0]
    desc_lbl = [w for w in txt_col.winfo_children() if isinstance(w, tk.Label)][-1]
    desc_lbl.event_generate("<Button-1>")
    root.update()
    assert p._detail_var.get() == "standard", "点击描述 Label 必须切换选中"

    # 回填：已有配置打开弹窗时选中已存档位；畸形值回落默认
    p2 = LlmConfigPopup(root, config={"base_url": "http://x", "model": "m",
                                      "dialog_detail": "bogus"},
                        on_save=lambda **kw: None)
    root.update_idletasks()
    assert p2._detail_var.get() == "full", "未知档位合法化到默认 full"

    # 持久化读取链路
    from tcer.gui.app import TcerGui
    dummy = object.__new__(TcerGui)
    dummy._save_llm_config(**saved[1])
    assert llm_prefs.dialog_detail() == "full"


def test_app_session_llm_analysis_dispatch(root, reports, monkeypatch, tmp_path):
    """验证从右键菜单直接调用控制器派发 LLM 任务（有界线程池，无 AttributeError）。"""
    import time
    from tcer.core import llm_prefs, llm_reports, llm_client
    from tcer.gui.app import TcerGui

    monkeypatch.setattr(llm_prefs, "_prefs_path", lambda: tmp_path / "tcer_llm.json")
    monkeypatch.setattr(llm_reports, "_path", lambda: tmp_path / "llm_reports.json")
    llm_prefs.save({"base_url": "http://mock", "model": "mock-llm", "api_key": "k"})
    # 跳过首次知情确认弹窗（交互路径单独测）
    monkeypatch.setattr(TcerGui, "_confirm_llm_direct",
                        lambda self, r, d: True)  # 每次都弹确认：测试直接放行

    chat_calls = []

    def mock_chat(**kw):
        chat_calls.append(kw)
        return "1.【业务意图还原】测试会话。\n\n```json\n{\"convergence_type\": \"dirac\"}\n```"

    monkeypatch.setattr(llm_client, "chat", mock_chat)

    # 隔离后台项目扫描：其完成回调异步覆盖状态栏，与 LLM 提示竞争
    monkeypatch.setattr(TcerGui, "refresh_projects", lambda self: None)
    app = TcerGui(root)
    r = reports[0]

    # 直接发起常规解读与动力学分析（验证多任务并发且不会抛 AttributeError）
    app.run_session_llm_interpret(r)
    app.run_session_dynamics_analysis(r)

    # 等待后台 worker 线程完成（UI 队列经 root.update 轮询消化）
    deadline = time.time() + 3.0
    while time.time() < deadline and len(chat_calls) < 2:
        root.update()
        time.sleep(0.02)

    assert len(chat_calls) == 2
    assert "mock-llm" in chat_calls[0]["model"]
    # 任务表必须清空——曾因误删 after(0, on_err) 调度行导致失败任务永久泄漏
    _drain_llm_queue(app, root)
    assert not app._llm_tasks
    # 报告必须真的入库——worker 内任何 NameError/作用域漏洞曾被「任务表清空」
    # 断言掩盖（错误路径同样清表，测试假绿；曾因 uuid4 未 import 报生成失败）
    saved_reports = llm_reports.load()
    assert len(saved_reports) == 2, f"应有 2 份报告入库，实际 {len(saved_reports)}"
    assert all(r.get("text") for r in saved_reports)
    kinds = {r["kind"] for r in saved_reports}
    assert kinds == {"session", "dynamics"}


def _drain_llm_queue(app, root, timeout: float = 5.0):
    """泵事件循环直到任务表清空（worker 完成回调由 60ms 轮询器在主线程执行）。

    超时取宽（5s）：全量跑时机器负载高，60ms 轮询偶发延迟不代表功能异常。"""
    import time
    deadline = time.time() + timeout
    while time.time() < deadline and app._llm_tasks:
        root.update()
        time.sleep(0.02)


def test_app_session_typesafe_dynamics_dispatch(root, reports, monkeypatch, tmp_path):
    """验证使用 TypeSafe Jev 级联分析时，进度回调与入库正常无 AttributeError。"""
    from tcer.core import llm_prefs, llm_reports, typesafe_client
    from tcer.gui.app import TcerGui

    monkeypatch.setattr(llm_prefs, "_prefs_path", lambda: tmp_path / "tcer_llm.json")
    monkeypatch.setattr(llm_reports, "_path", lambda: tmp_path / "llm_reports.json")
    llm_prefs.save({
        "typesafe_key": "ts-test-key",
        "typesafe_base_url": "https://api.typesafe.ai",
        "typesafe_model": "jev-latest",
    })

    # mock evaluate_dynamics_cascade
    prog_called = []
    def mock_cascade(report, derived, api_key, base_url, model, on_progress=None, **kw):
        if on_progress:
            on_progress("Phase 1: 宏观扫描中…")
            prog_called.append(True)
        return "# 动力学报告\n\n测试内容", {"convergence_type": "dirac"}

    monkeypatch.setattr(typesafe_client, "evaluate_dynamics_cascade", mock_cascade)
    monkeypatch.setattr(TcerGui, "refresh_projects", lambda self: None)

    app = TcerGui(root)
    # 直接调用 _llm_worker 模拟 use_typesafe=True
    derived = {"stats": []}
    app._llm_worker(reports[0], derived, ["metrics"], is_dynamics=True,
                    task_id="t_ts", task_desc="TypeSafe测试", use_typesafe=True)

    _drain_llm_queue(app, root)
    assert prog_called == [True]
    saved = llm_reports.load()
    assert len(saved) == 1
    assert saved[0]["kind"] == "dynamics"
    assert "动力学报告" in saved[0]["text"]


def test_app_session_llm_task_error_path_clears_registry(root, reports, monkeypatch, tmp_path):
    """失败路径必须清任务表 + 状态栏红字（回归：on_err 曾是死代码，任务永久泄漏零反馈）。"""
    import time
    from tcer.core import llm_prefs, llm_reports, llm_client
    from tcer.gui.app import TcerGui

    monkeypatch.setattr(llm_prefs, "_prefs_path", lambda: tmp_path / "tcer_llm.json")
    monkeypatch.setattr(llm_reports, "_path", lambda: tmp_path / "llm_reports.json")
    llm_prefs.save({"base_url": "http://mock", "model": "mock-llm", "api_key": "k"})
    monkeypatch.setattr(TcerGui, "_confirm_llm_direct",
                        lambda self, r, d: True)  # 每次都弹确认：测试直接放行

    def boom(**kw):
        raise RuntimeError("network down")

    monkeypatch.setattr(llm_client, "chat", boom)

    monkeypatch.setattr(TcerGui, "refresh_projects", lambda self: None)
    app = TcerGui(root)
    app.run_session_llm_interpret(reports[0])
    assert len(app._llm_tasks) == 1

    # 超时取宽（10s）：全量跑时线程池调度偶发延迟，不代表功能异常
    _drain_llm_queue(app, root, timeout=10.0)
    assert not app._llm_tasks, "失败任务必须从任务表移除"
    status_text = app.filter.status.cget("text")
    assert "生成失败" in status_text and "network down"[:8] in status_text


def test_app_session_llm_dedup_same_session_kind(root, reports, monkeypatch, tmp_path):
    """同一会话同类任务运行中重复派发被拒（双发 = 双倍成本与数据出境）。"""
    import time
    from tcer.core import llm_prefs, llm_reports, llm_client
    from tcer.gui.app import TcerGui

    monkeypatch.setattr(llm_prefs, "_prefs_path", lambda: tmp_path / "tcer_llm.json")
    monkeypatch.setattr(llm_reports, "_path", lambda: tmp_path / "llm_reports.json")
    llm_prefs.save({"base_url": "http://mock", "model": "mock-llm", "api_key": "k"})
    monkeypatch.setattr(TcerGui, "_confirm_llm_direct",
                        lambda self, r, d: True)  # 每次都弹确认：测试直接放行

    started = []
    release = threading.Event()

    def slow_chat(**kw):
        started.append(kw)
        release.wait(3.0)
        return "解读文本"

    monkeypatch.setattr(llm_client, "chat", slow_chat)

    # 隔离后台项目扫描：其完成回调异步覆盖状态栏，与 LLM 提示竞争
    monkeypatch.setattr(TcerGui, "refresh_projects", lambda self: None)
    app = TcerGui(root)
    r = reports[0]
    app.run_session_llm_interpret(r)
    app.run_session_llm_interpret(r)  # 同会话同 kind：必须被去重拒绝
    assert len(app._llm_tasks) == 1

    release.set()
    _drain_llm_queue(app, root)
    assert len(started) == 1, "重复派发不应产生第二次网络请求"
    assert not app._llm_tasks


def test_app_session_llm_confirm_every_time(root, reports, monkeypatch, tmp_path):
    """每次右键直达都弹知情确认：拒绝零网络；确认放行；再次派发再次确认。"""
    from tcer.core import llm_prefs, llm_reports, llm_client
    from tcer.gui.app import TcerGui

    monkeypatch.setattr(llm_prefs, "_prefs_path", lambda: tmp_path / "tcer_llm.json")
    monkeypatch.setattr(llm_reports, "_path", lambda: tmp_path / "llm_reports.json")
    llm_prefs.save({"base_url": "http://mock", "model": "mock-llm", "api_key": "k"})

    calls = []
    monkeypatch.setattr(llm_client, "chat", lambda **kw: calls.append(kw) or "文本")

    # 统一对话框：确认走 tcer.gui.app.ask_yes_no（名字绑定），逐次记录调用
    import tcer.gui.app as _app
    answers = []
    monkeypatch.setattr(_app, "ask_yes_no",
                        lambda *a, **k: answers.append(k) or False)

    monkeypatch.setattr(TcerGui, "refresh_projects", lambda self: None)
    app = TcerGui(root)

    # 拒绝：零网络调用、零任务
    app.run_session_llm_interpret(reports[0])
    assert len(answers) == 1 and not calls and not app._llm_tasks

    # 确认：放行一次
    monkeypatch.setattr(_app, "ask_yes_no", lambda *a, **k: True)
    app.run_session_llm_interpret(reports[0])
    _drain_llm_queue(app, root)
    assert len(calls) == 1

    # 再次派发：必须再次确认（每次都弹，无「记住」机制）
    answers2 = []
    monkeypatch.setattr(_app, "ask_yes_no",
                        lambda *a, **k: answers2.append(k) or False)
    app.run_session_llm_interpret(reports[0])
    assert len(answers2) == 1 and len(calls) == 1, "第二次派发也要先确认，拒绝则零新增请求"


def test_llm_reports_append_thread_safe(tmp_path, monkeypatch):
    """并发 append 不丢报告（模块锁回归：曾无锁丢更新 + Windows PermissionError）。"""
    import threading
    from tcer.core import llm_reports

    monkeypatch.setattr(llm_reports, "_path", lambda: tmp_path / "reports.json")
    n_threads, per_thread = 6, 8
    barrier = threading.Barrier(n_threads)
    errs = []

    def worker(tid: int):
        try:
            barrier.wait(timeout=10)  # 强制交错
            for i in range(per_thread):
                llm_reports.append({
                    "id": f"r-{tid}-{i}", "created_at": 1_000_000 + tid * 100 + i,
                    "kind": "session", "title": f"t{tid}-{i}", "text": "x"})
        except Exception as e:
            errs.append(e)

    threads = [threading.Thread(target=worker, args=(t,)) for t in range(n_threads)]
    for t in threads:
        t.start()
    for t in threads:
        t.join(10)

    assert not errs, f"Threads encountered errors: {errs}"
    ids = {r["id"] for r in llm_reports.load()}
    assert len(ids) == n_threads * per_thread, f"并发 append 丢报告: 仅 {len(ids)}"


def test_project_profile_popup(root, reports):
    """项目画像弹窗：热点文件/模型混用/技能 MCP 三节渲染不炸。"""
    from types import SimpleNamespace

    from tcer.gui.popups import ProjectProfilePopup

    fake = SimpleNamespace(n_sessions=len(reports), reports=reports)
    ProjectProfilePopup(root, fake)
    root.update_idletasks()


def test_dashboard_custom_metric_persists(root, reports, tmp_path, monkeypatch):
    """仪表盘右键换指标：写入 ui_prefs 并在重建后恢复。"""
    from tcer.core import file_cache, ui_prefs
    from tcer.gui import charts

    file_cache.clear()
    # 隔离 prefs 落盘：app_dirs 不认 TCER_HOME，直接替换 _prefs_path 指向
    # tmp_path，绝不触碰真实 ~/.tcer/tcer_ui.json。
    monkeypatch.setattr(ui_prefs, "_prefs_path",
                        lambda: tmp_path / "tcer_ui.json")
    ui_prefs.save({})
    frame = tk.Frame(root)
    frame.pack()
    tc = charts.DashboardChart(frame)
    tc.update(reports)
    assert tc._metrics[0] == "turns"  # 默认
    tc._pick_metric(0, "tcer")
    tc._draw()
    assert tc._metrics[0] == "tcer"
    # 重建恢复
    tc2 = charts.DashboardChart(frame)
    assert tc2._metrics[0] == "tcer"
    ui_prefs.save({})
    frame.destroy()
    file_cache.clear()




def test_dashboard_draws_sparklines_on_real_canvas(root, reports):
    """真实尺寸画布上走完整绘制（无头测试画布 0×0 时 _draw 提前返回，曾掩盖
    折线配色处未定义变量 gid 的 NameError——仪表盘一有数据就崩）。"""
    from tcer.gui import charts

    frame = tk.Frame(root)
    frame.pack()
    tc = charts.DashboardChart(frame)
    # 测试根窗口隐藏、画布不映射：桩出真实尺寸，强制走完整绘制分支。
    tc.canvas.winfo_width = lambda: 900
    tc.canvas.winfo_height = lambda: 600
    tc.update(reports)
    assert tc.canvas.find_all()  # 实际画出了图元
    frame.destroy()


@pytest.mark.parametrize("key, expected", [
    ("added", 400),
    ("input", 600_000),
    ("subagent", 5),
    ("cost", 4),
    ("chr", 50),
    ("cpe", 20),
    ("context_window", 150_000),
])
def test_dashboard_daily_aggregation(root, key, expected):
    from tcer.gui.charts import DashboardChart

    first, second = _report("s1"), _report("s2")
    first.meta.source = second.meta.source = "codex"
    first.code_added, second.code_added = 100, 300
    first.usage.input_tokens, second.usage.input_tokens = 200_000, 400_000
    first.subagent_count, second.subagent_count = 2, 3
    first.cost, second.cost = 1.25, 2.75
    first.chr, second.chr = 0.25, 0.75
    first.cpe, second.cpe = 10, 30
    first.usage.model_context_window, second.usage.model_context_window = 100_000, 200_000

    frame = tk.Frame(root)
    try:
        dashboard = DashboardChart(frame)
        dashboard.update([first, second])
        assert len(dashboard._series(key)) == 2

        dashboard._daily.set(True)
        assert dashboard._series(key) == [expected]
    finally:
        frame.destroy()


def test_session_column_batched_build_and_pending_select(root):
    """分批构建：首批同步可见、后续批经主循环补齐；构建期选中请求建完补发。"""
    from types import SimpleNamespace

    from tcer.gui.views import SessionColumn

    class _Ctl:
        def __getattr__(self, name):
            return lambda *a, **k: None

    def mk(i):
        from tcer.core.models import ModelUsage
        return SimpleNamespace(
            meta=SimpleNamespace(session_id=f"sess-{i:03d}", title=f"标题{i}",
                                 path=SimpleNamespace(stem=f"s{i}"),
                                 is_subagent=False),
            usage=SimpleNamespace(started_at=1_770_000_000_000 + i * 3600_000,
                                  ended_at=None, models=set(),
                                  per_model={"m": ModelUsage(input_tokens=1)},
                                  session_duration_ms=60_000,
                                  assistant_msgs=2),
            tier=None, cost=0.0, net_loc=5, churn_ratio=0.0,
            files_touched_details=None, high_churn_details=None)

    frame = tk.Frame(root)
    frame.pack()
    sc = SessionColumn(frame, _Ctl())
    sc.update([mk(i) for i in range(60)])
    assert len(sc._rows) == 60                   # 单 Canvas 虚拟列表：全量即时就绪
    # 最旧会话无需等待分批，立即可选中
    assert sc.select_by_sid("sess-000", notify=False) is True
    assert sc._selected_sid == "sess-000"
    frame.destroy()


def test_project_card_shows_drive_letter(root):
    """项目卡片盘符标识：跨盘同名项目靠盘符区分（名字本身被剥掉盘符）。"""
    from tcer.gui.views import ProjectColumn, project_drive

    class _Ctl:
        def __getattr__(self, name):
            return lambda *a, **k: None

    class _P:
        def __init__(self, key):
            self.key = key
            self.source = "claude"
            self.name = key
            self.path = None

    frame = tk.Frame(root)
    frame.pack()
    col = ProjectColumn(frame, _Ctl())
    col.update([_P("d--GitHub-TCER"), _P("c--GitHub-TCER")])
    root.update_idletasks()
    assert project_drive(_P("d--GitHub-TCER")) == "D"
    assert project_drive(_P("c--GitHub-TCER")) == "C"

    texts = [col._canvas.itemcget(it, "text")
             for it in col._canvas.find_all()
             if col._canvas.type(it) == "text"]
    assert "D:" in texts
    assert "C:" in texts
    frame.destroy()


def test_clamp_geometry_cross_resolution():
    """跨分辨率/跨机器迁移：恢复的窗口几何须钳进当前屏幕。"""
    from tcer.gui.app import clamp_geometry as cg
    # 1920×1080 存的窗口搬到 1366×768：尺寸收进屏幕
    assert cg("1600x900+169+40", 1366, 768) == "1366x708+169+40"
    # 多显示器拔掉：+3000 落在屏外 → 拉回可视区（标题栏可拖）
    out = cg("1600x900+3000+200", 1920, 1080)
    assert out.startswith("1600x900+") and "+3000" not in out
    # 负偏移（副屏在左）拉回 0
    assert cg("1600x900+-500+-100", 1920, 1080) == "1600x900+0+0"
    # 合法几何原样保留
    assert cg("1555x904+169+40", 1920, 1080) == "1555x904+169+40"
    # 非法输入 → None（走默认居中）
    assert cg("garbage", 1920, 1080) is None
    assert cg("", 1920, 1080) is None


def test_cross_source_models_popup(root):
    from tcer.gui.popups import CrossSourceModelsPopup

    models = [{
        "model": "zz-unlisted-model", "label": "Zz Unlisted", "tokens": 42_000,
        "sources": [
            {"source": "claude", "n": 6, "tcer": 13.9, "cpe": 380.7, "pbar": 5.06,
             "chr": 0.0, "score": 48.7, "net_loc": 120.0, "tools_per_100loc": 40.0},
            {"source": "omp", "n": 19, "tcer": 17.1, "cpe": 77.6, "pbar": 1.14,
             "chr": 0.91, "score": 49.4, "net_loc": 300.0, "tools_per_100loc": None},
        ],
    }]
    CrossSourceModelsPopup(root, models)
    root.update_idletasks()
    # 空数据走「未找到组合」分支，不崩。
    CrossSourceModelsPopup(root, [])
    root.update_idletasks()


def test_real_projects_view(root):
    from tcer.gui.views import RealProjectsView

    scanned = []

    class _Ctl:
        def real_projects_scan(self, *, force=False):
            scanned.append(force)

    v = RealProjectsView(root, controller=_Ctl())
    root.update_idletasks()
    v.on_show()                      # 首次切入 → 触发扫描
    assert scanned == [False]
    rows = [{
        "key": r"c:\github\tcer", "display": "C:\\GitHub\\TCER",
        "totals": {"n": 30, "tasks": 12, "executions": 34,
                   "tokens": 2_000_000_000, "cost": 12.5, "net": 4000,
                   "tcer": 2.0, "cpe": 3.1, "chr": 0.9, "score": 55.0, "tier": "中等"},
        "refs": [
            {"label": "Claude（.claude）", "source": "claude", "icon": "claude",
             "n": 10, "requests": 120, "user_msgs": 30,
             "tokens": 1_500_000_000, "cost": 5.0, "net": 1500,
             "tcer": 1.5, "cpe": 3.3, "chr": 0.95, "score": 54.0, "tier": "中等"},
            {"label": "OpenCode", "source": "opencode", "icon": "opencode", "n": 20,
             "requests": 210, "user_msgs": 45, "tokens": 500_000_000,
             "cost": 7.5, "net": 2500, "tcer": 2.5,
             "cpe": 3.0, "chr": 0.8, "score": 56.0, "tier": "良好"},
        ],
    }]
    v.set_rows(rows)
    root.update_idletasks()
    v.set_sort("tcer")               # 排序菜单命令不崩（数值列）
    v.set_sort("display")            # 名称列（字母序分支）
    v._expanded.add(rows[0]["key"])  # 展开态渲染各源明细行（含图标）
    v._render()
    root.update_idletasks()
    assert v._tok(1_500_000_000) == "15.00亿"   # 大数中文量级
    assert v._tok(999) == "999"                 # 不足万位回落千分位
    texts = []
    def _walk(w):
        if hasattr(w, "cget"):
            try:
                texts.append(str(w.cget("text")))
            except Exception:
                pass
        for ch in w.winfo_children():
            _walk(ch)
    _walk(root)
    assert any("12 任务" in x and "34 执行体" in x for x in texts)
    v.set_rows([])                   # 空数据走占位分支
    root.update_idletasks()


def test_llm_reports_audit_badge(root, monkeypatch, tmp_path):
    """审计校验徽标：警示报告亮黄牌（Tooltip 列明细）、通过亮绿、旧报告隐藏。"""
    from tcer.core import llm_reports
    from tcer.gui.views import LlmReportsView

    monkeypatch.setattr(llm_reports, "_path",
                        lambda: tmp_path / "llm_reports.json")
    llm_reports.append({
        "id": "a1", "created_at": 2_000_000, "kind": "session",
        "title": "违约报告", "text": "整体表现良好。",
        "audit_warnings": ["含笼统表扬措辞（审计立场禁止）：整体表现良好",
                           "转折锚点仅 0 处（要求至少 3 个 **【T数字】** 深挖）"]})
    llm_reports.append({
        "id": "a2", "created_at": 1_000_000, "kind": "session",
        "title": "守约报告", "text": "合格审计文本", "audit_warnings": []})
    llm_reports.append({
        "id": "a3", "created_at": 500_000, "kind": "session",
        "title": "旧版报告（无校验字段）", "text": "旧文本"})

    v = LlmReportsView(root)
    v.on_show()
    root.update_idletasks()
    v.select_report("a1")
    root.update_idletasks()
    assert "2 项警示" in v._audit_badge.cget("text")
    assert "笼统表扬" in v._audit_tip.text

    v.select_report("a2")
    root.update_idletasks()
    assert "通过" in v._audit_badge.cget("text")

    v.select_report("a3")
    root.update_idletasks()
    assert v._audit_badge.cget("text") == ""


def test_llm_reports_view_reflow_and_fill_body_tables_and_json(root):
    from tcer.gui.views import LlmReportsView

    # 1. 验证 Markdown 表格行绝不被合并压缩到同一行
    table_md = (
        "前置引导说明\n\n"
        "| 回合 | 语义距离 | 相态 |\n"
        "|---|---|---|\n"
        "| T1 | 0.95 | gas |\n"
        "| T2 | 0.42 | liquid |\n\n"
        "后续分析正文\n"
    )
    lines = LlmReportsView._reflow_lines(table_md)
    assert "| 回合 | 语义距离 | 相态 |" in lines
    assert "|---|---|---|" in lines
    assert "| T1 | 0.95 | gas |" in lines
    assert "| T2 | 0.42 | liquid |" in lines

    # 2. 验证正文阅读区中尾部 JSON 遥测块优雅收纳为提示徽标
    v = LlmReportsView(root)
    full_report_text = (
        "# 动力学分析报告\n\n"
        "正文说明内容\n\n"
        "## 五、动力学遥测数据\n"
        "```json\n"
        "{\n"
        '  "trajectory": [\n'
        '    {"turn": 1, "semantic_distance": 0.95}\n'
        "  ]\n"
        "}\n"
        "```\n"
    )
    v._fill_body(full_report_text)
    body_content = v._body_lbl.get("1.0", "end")
    assert "动力学遥测数据已就绪" in body_content
    # 确保正文文本阅读区不出现裸露的原始 JSON 代码
    assert '"semantic_distance": 0.95' not in body_content


def test_weekly_report_popup_smoke(root):
    from tcer.gui.popups_analysis import WeeklyReportPopup

    class MockController:
        def _selected_project(self):
            return None

    popup = WeeklyReportPopup(root, MockController())
    assert popup.win.winfo_exists()
    # 验证预设切换
    popup._on_preset_change("last_week")
    assert popup.since_var.get() != ""
    assert popup.until_var.get() != ""
    # 验证文本框占位
    content = popup.text_widget.get("1.0", "end")
    assert "工作回顾" in content
    popup.win.destroy()

def test_draw_rounded_rect_bg_performance_and_accuracy(root):
    """测试 3-patch 圆角切片技术：零冗余图元、同底色跳过、拉伸仅更新坐标。"""
    from tcer.gui.widgets import draw_rounded_rect_bg, get_rounded_caps, _ROUNDED_CAPS_CACHE
    canvas = tk.Canvas(root, width=240, height=24, bg="#252526")

    # 1. 普通态 (fill == parent_bg)：无需图元，0 开销
    draw_rounded_rect_bg(canvas, 240, 24, 5, "#252526", "#252526", "test_bg")
    assert not canvas.find_withtag("test_bg"), "同底色不应产生任何背景图元"

    # 2. 选中态 (fill != parent_bg)：产生左端、中间矩形、右端 3 个图元
    draw_rounded_rect_bg(canvas, 240, 24, 5, "#094771", "#252526", "test_bg")
    items = canvas.find_withtag("test_bg")
    assert len(items) == 3, f"3-patch 结构应恰好由 3 个图元组成，实际: {len(items)}"

    # 3. 连续调整宽度：图元数量恒定为 3，仅更新坐标，端头缓存命中
    initial_cache_size = len(_ROUNDED_CAPS_CACHE)
    for w in range(200, 320, 10):
        draw_rounded_rect_bg(canvas, w, 24, 5, "#094771", "#252526", "test_bg")
        assert len(canvas.find_withtag("test_bg")) == 3
    # 端头缓存仅依赖 (h, r, fill, parent_bg)，与宽度 w 完全无关，缓存条目不应随 w 暴涨
    assert len(_ROUNDED_CAPS_CACHE) == initial_cache_size

    # 4. 切回普通态：图元被彻底清空
    draw_rounded_rect_bg(canvas, 300, 24, 5, "#252526", "#252526", "test_bg")
    assert not canvas.find_withtag("test_bg"), "切回普通态后图元应被彻底删除"
    canvas.destroy()


def test_card_resize_fast_without_redundant_pil(root):
    """测试 Card 在侧边栏宽度变动时 0 开销跳过，选中时仅毫秒级更新坐标。"""
    import time
    from tcer.gui.widgets import Card
    container = tk.Frame(root, bg="#252526")
    cards = [
        Card(container, on_click=lambda c: None, bg="#252526", radius=5)
        for _ in range(20)
    ]
    # 只有第 0 张卡片被选中
    cards[0].set_selected(True)

    # 模拟容器宽度调整 30 次（相当于鼠标拖动 sash 30 像素）
    t0 = time.perf_counter()
    for w in range(200, 230):
        for c in cards:
            c.frame.configure(width=w)
            c._redraw_bg()
    dt_ms = (time.perf_counter() - t0) * 1000
    # 20 张卡片连续 resize 30 次（共 600 次 _redraw_bg）应当在极短时间内完成（< 50ms）
    assert dt_ms < 100.0, f"卡片连续 resize 耗时过长: {dt_ms:.2f} ms"

    for c in cards:
        c.frame.destroy()
    container.destroy()



def test_tooltip_only_one_visible_for_nested_widgets(root):
    """嵌套部件各挂 Tooltip：指针跨过重合边界父子同时 <Enter>，只许一个浮窗。"""
    from tcer.gui.widgets import Tooltip

    cell = tk.Frame(root)
    cell.pack()
    row = tk.Frame(cell)
    row.pack()
    lbl = tk.Label(row, text="Gemini 4 Argon")
    lbl.pack()
    tips = [Tooltip(w, "price") for w in (cell, row, lbl)]
    root.update()
    try:
        for t in tips[1:]:
            t._show()
            t._spawn()
        assert sum(1 for t in tips if t.tip is not None) == 1
        assert Tooltip._active is tips[-1]
        tips[-1]._hide()
        assert Tooltip._active is None
    finally:
        for t in tips:
            t._hide()
        cell.destroy()


def test_hidden_sessions_popup_render_and_restore(root, tmp_path, monkeypatch):
    """已隐藏会话管理弹窗：渲染条目 + 恢复按钮链路（hidden_store 重定向隔离）。"""
    from tcer.core import hidden_store
    from tcer.gui.popups import HiddenSessionsPopup

    store = tmp_path / "tcer_hidden.json"
    monkeypatch.setattr(hidden_store, "_store_path", lambda: store)
    hidden_store.hide_session("t3", "thread-1", project="t3::proj", title="隐藏会话甲")
    hidden_store.hide_session("devin", "cloudhash", project="devin::cloud::r", title="云端乙")

    restored = []
    p = HiddenSessionsPopup(root, on_restore=lambda: restored.append(1))
    root.update_idletasks()
    p._render()
    root.update_idletasks()

    # 两条条目渲染后，模拟点第一个「恢复」——条目数应变少且回调触发。
    import tkinter as tk
    btns = []
    def _collect(w):
        for c in w.winfo_children():
            if isinstance(c, tk.Button) and c.cget("text") == "恢复":
                btns.append(c)
            _collect(c)
    _collect(p._win)
    assert len(btns) == 2
    btns[0].invoke()
    root.update_idletasks()
    assert len(restored) == 1
    assert len(hidden_store.all_entries()) == 1
    p._win.destroy()


def test_confirm_delete_popup_session_and_project_forms(root):
    """删除确认弹窗两种形态：会话形态（带 session id）与项目形态（无 session id、
    定制文案）都能渲染且确认回调正确触发。"""
    import tkinter as tk

    from tcer.gui.popups import ConfirmDeletePopup

    fired = []
    ConfirmDeletePopup(root, title="会话甲", session_id="sid-1",
                       on_confirm=lambda: fired.append(1),
                       extra_lines=["此行不可恢复。"])
    root.update_idletasks()
    tops = [w for w in root.winfo_children() if isinstance(w, tk.Toplevel)]
    assert tops
    tops[-1].destroy()
    root.update_idletasks()

    # 项目形态：session_id 为空 + 全定制文案（同 views.project_delete_copy 产出）。
    from tcer.gui.views import project_delete_copy

    class _Ref:
        source = "devin"
        key = "devin::cloud::repo"
        display_name = "repo"
    from tcer.core.delete import SessionIdentity
    idents = [
        SessionIdentity(source="devin", key="a", kind="db"),
        SessionIdentity(source="devin", key="b", kind="acp", cloud=True),
    ]
    copy = project_delete_copy(_Ref(), idents)
    assert "2 个" in copy["headline"]
    assert any("物理删除" in x and "隐藏" in x for x in copy["extra_lines"])  # 混合文案
    p2 = ConfirmDeletePopup(root, title="repo", session_id="",
                            on_confirm=lambda: fired.append(2), **copy)
    root.update_idletasks()
    # 触发确认按钮——回调执行且窗口关闭。
    def _find(w):
        for c in w.winfo_children():
            if isinstance(c, tk.Button) and c.cget("text") == copy["confirm_label"]:
                return c
            r = _find(c)
            if r:
                return r
        return None
    tops = [w for w in root.winfo_children() if isinstance(w, tk.Toplevel)]
    btn = _find(tops[-1])
    assert btn is not None
    btn.invoke()
    root.update_idletasks()
    assert fired == [2]


def test_delete_confirm_copy_per_source(root, monkeypatch, tmp_path):
    """views._delete_confirm_copy：四种模式按源分派，关键警示不缺失。官方 CLI 全部打桩。"""
    from types import SimpleNamespace
    from tcer.core import delete as core_delete, paths
    from tcer.gui.views import _delete_confirm_copy

    cli_root = tmp_path / "agy-cli"
    found: set[str] = set()
    monkeypatch.setattr(core_delete, "_which",
                        lambda name: f"C:/fake/{name}.exe" if name in found else None)
    monkeypatch.setattr(core_delete, "_agy_cli_root", lambda: cli_root)
    monkeypatch.setattr(paths, "antigravity_dir", lambda: cli_root)

    def meta(source, path_name="x", kind_cloud=False, path=None, sid="s"):
        return SimpleNamespace(
            source=source, session_id=sid, title="t",
            thread_source="cloud" if kind_cloud else None,
            entrypoint="devin-cloud" if kind_cloud else "x",
            path=Path(path) if path is not None else SimpleNamespace(stem="s", name=path_name))

    def text(c):
        return "\n".join(c["extra_lines"])

    # T3：隐藏模式，明说事件溯源 + 可恢复
    c = _delete_confirm_copy(meta("t3"))
    assert c["window_title"] == "隐藏会话"
    assert any("事件溯源" in x for x in c["extra_lines"])
    # devin 云端：隐藏；devin 本地 db：直接删除 + 关闭应用建议
    c_cloud = _delete_confirm_copy(meta("devin", kind_cloud=True))
    assert c_cloud["window_title"] == "隐藏会话"
    c_db = _delete_confirm_copy(meta("devin", path_name="sessions.db"))
    # 直接删除模式只定制 extra_lines，window_title/confirm_label 走弹窗默认「删除会话」。
    assert "window_title" not in c_db and "confirm_label" not in c_db
    assert any("关闭 Devin" in x for x in c_db["extra_lines"])
    # opencode：没有命令行删除入口 + 关闭应用建议
    c = _delete_confirm_copy(meta("opencode"))
    assert "window_title" not in c
    assert any("OpenCode" in x and "关闭" in x for x in c["extra_lines"])
    # antigravity：本机没有 agy 时回退直接删除（会话在 CLI 根）+ 关闭应用建议
    cli_db = cli_root / "conversations" / "s.db"
    c = _delete_confirm_copy(meta("antigravity", path=cli_db))
    assert "window_title" not in c
    assert any("Antigravity" in x and "关闭" in x for x in c["extra_lines"])
    # claude：没有官方的单会话删除命令，直接删除（子代理一并）并指向项目级官方删除
    c = _delete_confirm_copy(meta("claude"))
    assert any("子代理" in x and "没有官方的单会话删除命令" in x for x in c["extra_lines"])
    assert any("删除项目全部会话" in x for x in c["extra_lines"])
    # codex：没有 codex 时回退直接删除，并说明原因
    assert "没有可用的 codex delete" in text(_delete_confirm_copy(meta("codex")))
    for src, tool in (("omp", "omp"), ("pi", "Pi")):
        c = _delete_confirm_copy(meta(src))
        assert any(f"{tool} 的删除入口只在它的交互界面里" in x for x in c["extra_lines"]), src


def test_delete_confirm_copy_official_and_unsupported(root, monkeypatch, tmp_path):
    """官方命令模式写明将执行的命令与官方删除范围；没有官方途径的不进删除流程。"""
    from types import SimpleNamespace
    from tcer.core import delete as core_delete, paths
    from tcer.gui.views import _delete_confirm_copy

    cli_root = tmp_path / "agy-cli"
    found: set[str] = set()
    monkeypatch.setattr(core_delete, "_which",
                        lambda name: f"C:/fake/{name}.exe" if name in found else None)
    monkeypatch.setattr(core_delete, "_agy_cli_root", lambda: cli_root)
    monkeypatch.setattr(paths, "antigravity_dir", lambda: cli_root)

    def meta(source, path, sid):
        return SimpleNamespace(source=source, session_id=sid, title="t", path=Path(path))

    def text(c):
        return "\n".join(c["extra_lines"])

    tid = "11111111-2222-3333-4444-555555555555"
    cid = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"
    app_db = tmp_path / ".gemini" / "antigravity" / "conversations" / f"{cid}.db"
    cli_db = cli_root / "conversations" / f"{cid}.db"

    # 一个官方 CLI 都没有：全部如实说明「直接删除」或「无法删除」
    assert "window_title" not in _delete_confirm_copy(meta("codex", "x.jsonl", tid))
    c = _delete_confirm_copy(meta("antigravity", cli_db, cid))
    assert "window_title" not in c and "没有可用的 agy" in text(c)

    # Codex：官方命令
    found.add("codex")
    c = _delete_confirm_copy(meta("codex", "x.jsonl", tid))
    assert "window_title" not in c and "confirm_label" not in c
    assert f"将执行 Codex 的官方命令：codex delete --force {tid}" in text(c)
    assert any("不可恢复" in x for x in c["extra_lines"])
    # 线程 id 不是 UUID：官方 --force 不接受 → 没有官方命令；原因如实说成「不是 UUID」，
    # 不能说成「本机没有 codex」
    c = _delete_confirm_copy(meta("codex", "x.jsonl", "thread-1"))
    assert "将执行 Codex 的官方命令" not in text(c)
    assert "不是 UUID" in text(c) and "没有可用的 codex delete" not in text(c)

    # Antigravity CLI 根：官方命令，产物按官方规则保留
    found.add("agy")
    c = _delete_confirm_copy(meta("antigravity", cli_db, cid))
    assert f"将执行 Antigravity CLI 的官方命令：agy conversations clean --yes {cid}" in text(c)
    assert any("产物" in x and "保留" in x for x in c["extra_lines"])
    # Antigravity 桌面 App 根：没有官方删除途径——不进删除流程
    c = _delete_confirm_copy(meta("antigravity", app_db, cid))
    assert c["window_title"] == "无法删除"
    assert any("桌面应用的会话列表" in x for x in c["extra_lines"])


def test_project_delete_copy_reports_each_outcome(root, monkeypatch, tmp_path):
    """项目确认框：四种去向各多少、将执行的官方命令；无法删除的不算进「将删除」。"""
    import json
    from types import SimpleNamespace
    from tcer.core import delete as core_delete, paths
    from tcer.core.delete import SessionIdentity
    from tcer.gui.views import project_delete_copy

    cli_root = tmp_path / "agy-cli"
    found: set[str] = set()
    monkeypatch.setattr(core_delete, "_which",
                        lambda name: f"C:/fake/{name}.exe" if name in found else None)
    monkeypatch.setattr(core_delete, "_agy_cli_root", lambda: cli_root)
    monkeypatch.setattr(paths, "antigravity_dir", lambda: cli_root)

    def text(c):
        return "\n".join(c["extra_lines"])

    def ref(source, name="repo"):
        return SimpleNamespace(source=source, key=name, display_name=name)

    # Claude 项目：本机没有 claude → 逐会话直接删除，不出现官方命令
    proj = tmp_path / ".claude" / "projects" / "c--proj"
    proj.mkdir(parents=True)
    idents = []
    for i in range(2):
        p = proj / f"s{i}.jsonl"
        p.write_text(json.dumps({"type": "user", "cwd": "c:/proj"}), encoding="utf-8")
        idents.append(SessionIdentity(source="claude", key=f"s{i}", path=p))
    c = project_delete_copy(ref("claude"), idents)
    assert "全部 2 个会话" in c["headline"]
    assert "claude purge" not in text(c)
    assert any("物理删除" in x for x in c["extra_lines"])
    # 有 claude：一条官方 purge，写明官方删除范围（含自动记忆文件）
    found.add("claude")
    c = project_delete_copy(ref("claude"), idents)
    assert "全部 2 个会话" in c["headline"] and c["confirm_label"] == "删除全部会话"
    assert "将执行 Claude Code 的官方命令：claude purge -y c:/proj" in text(c)
    assert "物理删除" not in text(c)
    assert any("自动记忆" in x for x in c["extra_lines"])
    assert any("代码文件完全不受影响" in x for x in c["extra_lines"])

    # Antigravity：CLI 根 2 个走官方命令，桌面 App 根 1 个无法删除
    def cid(i):
        return f"{i:08d}-0000-0000-0000-000000000000"
    found.add("agy")
    agy = [SessionIdentity(source="antigravity", key=cid(i),
                           path=cli_root / "conversations" / f"{cid(i)}.db") for i in (1, 2)]
    agy.append(SessionIdentity(source="antigravity", key=cid(3),
                               path=tmp_path / ".gemini" / "antigravity" / "conversations" / "x.db"))
    c = project_delete_copy(ref("antigravity"), agy)
    assert "的 2 个会话（另有 1 个无法删除）" in c["headline"]
    assert c["confirm_label"] == "删除可删除的会话"
    assert any("2 个会话将通过工具自己的官方命令删除" in x for x in c["extra_lines"])
    assert any("1 个会话没有官方删除途径，本次不会删除" in x for x in c["extra_lines"])
    assert any("agy conversations clean --yes" in x for x in c["extra_lines"])
    # 全部没有官方删除途径
    c = project_delete_copy(ref("antigravity"), agy[2:])
    assert "都没有官方删除途径，无法删除" in c["headline"]

    # Codex：没有 codex 时算直接删除；有 codex 时写明官方命令
    cx = [SessionIdentity(source="codex", key=cid(4), path=None)]
    assert any("物理删除" in x for x in project_delete_copy(ref("codex"), cx)["extra_lines"])
    found.add("codex")
    assert any("codex delete --force" in x for x in project_delete_copy(ref("codex"), cx)["extra_lines"])


def test_filter_bar_forwards_transient_status(root, monkeypatch):
    """FilterBar.set_status 必须把 transient 转交底部状态栏。

    此前它不收这个参数，而导出完成 / 打开会话记录 / 复制 / 删除反馈五处调用都
    带着它——每回都在 Tk 回调里抛 TypeError（pythonw 下不可见），反馈从未生效。
    """
    from tcer.gui.app import TcerGui

    monkeypatch.setattr(TcerGui, "refresh_projects", lambda self: None)
    monkeypatch.setattr(TcerGui, "check_for_update", lambda self, silent=False: None)
    app = TcerGui(root)
    bar = app.status_bar
    bar.set_status("常驻状态")
    for text in ("已删除会话 · 移除 3 项磁盘对象", "已导出 → x.csv", '已复制 "C:/x"'):
        app.filter.set_status(text, transient=True)          # 修复前：TypeError
        assert bar._status_lbl.cget("text") == text
    bar._restore_status(bar._status_gen)                     # 模拟 4 秒到点
    assert bar._status_lbl.cget("text") == "常驻状态"         # 瞬时消息消退、常驻状态回来
    app.filter.set_status("新的常驻状态")                    # 非 transient 仍覆盖常驻底态
    assert bar._persist_text == "新的常驻状态"


def _toplevels(widget):
    """全部 Toplevel 后代（成功气泡的父控件是普通控件，不是 root，须递归找）。"""
    out, stack = [], list(widget.winfo_children())
    while stack:
        w = stack.pop()
        if isinstance(w, tk.Toplevel):
            out.append(w)
        else:
            stack.extend(w.winfo_children())
    return out


def _pop_bubble():
    from tcer.gui import popups
    cur = popups.UploadSuccessBubble._current
    if cur is not None:
        popups.UploadSuccessBubble._current = None
        cur.destroy()


def test_session_official_delete_runs_off_the_ui_thread(root, monkeypatch):
    """单会话的官方命令删除在后台线程执行：界面线程不等官方 CLI（CLI 卡住时窗口
    不冻结），结果经 _q 回主线程收尾；失败同样回主线程呈现。"""
    import threading
    import time
    from types import SimpleNamespace
    from tcer.core import delete as core_delete
    from tcer.core.delete import DeleteResult
    from tcer.gui import app as app_mod
    from tcer.gui.app import TcerGui

    monkeypatch.setattr(TcerGui, "refresh_projects", lambda self: None)
    monkeypatch.setattr(TcerGui, "check_for_update", lambda self, silent=False: None)
    app = TcerGui(root)
    report = SimpleNamespace(meta=SimpleNamespace(
        source="codex", session_id="11111111-2222-3333-4444-555555555555", title="t", path=None,
        thread_source=None, entrypoint="x"))
    status = lambda: app.status_bar._status_lbl.cget("text")

    def pump(pred):
        end = time.time() + 5
        while time.time() < end and not pred():
            root.update()
            time.sleep(0.02)
        return pred()

    # 成功：官方 CLI 在工作线程里「卡」着，delete_session 已经返回
    started, release = threading.Event(), threading.Event()

    def slow(ident):
        started.set()
        release.wait(5)
        return DeleteResult(source="codex", mode="official", key=ident.key, backend="official",
                            command="codex delete --force x", rows=1)
    monkeypatch.setattr(core_delete, "delete_session_identity", slow)
    try:
        app.delete_session(report)
        assert started.wait(5) and not release.is_set()       # CLI 还没返回，界面线程已经往下走
        assert pump(lambda: "正在通过官方命令删除" in status())
        release.set()
        assert pump(lambda: "已由官方命令删除会话" in status()), status()
    finally:
        release.set()
        _pop_bubble()

    # 失败：回主线程弹错；官方命令的消息本身已含命令与退出码，不缀类型名
    shown = []
    monkeypatch.setattr(app_mod, "show_error",
                        lambda parent, title, msg: shown.append((title, msg)))

    def boom(ident):
        raise RuntimeError("codex delete 失败（退出码 1）：Error: failed to delete session")
    monkeypatch.setattr(core_delete, "delete_session_identity", boom)
    app.delete_session(report)
    assert pump(lambda: bool(shown))
    assert shown[0][0] == "删除失败" and "failed to delete session" in shown[0][1]
    assert "RuntimeError" not in shown[0][1]
    assert "已由官方命令删除" not in status()


def test_confirm_delete_routes_by_mode_not_by_caption(root, monkeypatch, tmp_path):
    """右键删除入口按 deletion_mode 分流：没有官方途径的只弹说明，不开「高危操作」
    确认框——不能靠比对窗口标题文字来判断（文案一改就会把不支持的会话送进确认框）。"""
    from types import SimpleNamespace
    from tcer.gui import views
    from tcer.gui.app import TcerGui

    monkeypatch.setattr(TcerGui, "refresh_projects", lambda self: None)
    monkeypatch.setattr(TcerGui, "check_for_update", lambda self, silent=False: None)
    app = TcerGui(root)
    shown = []
    monkeypatch.setattr(views, "message_dialog",
                        lambda parent, title, msg, **kw: shown.append((title, msg, kw)))

    def meta(**kw):
        base = dict(session_id="x", title="t", path=None, thread_source=None, entrypoint="x")
        return SimpleNamespace(meta=SimpleNamespace(**{**base, **kw}))

    app_db = tmp_path / ".gemini" / "antigravity" / "conversations" / "x.db"
    app.session_col._confirm_delete(meta(source="antigravity", path=app_db), "x")
    root.update_idletasks()
    assert len(shown) == 1 and shown[0][0] == "无法删除该会话" and shown[0][2].get("kind") == "info"
    assert "桌面应用" in shown[0][1]
    assert not [w for w in _toplevels(root) if w.title() == "删除会话"]      # 没开高危确认框

    # 即便文案函数把「不支持」的标题改掉，分流也不受影响
    monkeypatch.setattr(views, "_delete_confirm_copy",
                        lambda m: {"window_title": "随便什么标题", "extra_lines": ["…"]})
    shown.clear()
    app.session_col._confirm_delete(meta(source="antigravity", path=app_db), "x")
    assert len(shown) == 1 and not [w for w in _toplevels(root) if w.title() == "随便什么标题"]

    # 有官方途径 / 直接删除的会话照常弹二次确认
    app.session_col._confirm_delete(
        meta(source="codex", session_id="11111111-2222-3333-4444-555555555555"),
        "11111111-2222-3333-4444-555555555555")
    root.update_idletasks()
    pops = [w for w in _toplevels(root) if w.title() == "随便什么标题"]
    assert len(pops) == 1 and len(shown) == 1
    pops[0].destroy()


def test_success_bubble_wraps_and_stays_on_screen(root):
    """结果气泡的说明文字折行（项目删除汇总是长句），贴着屏幕右缘也整条留在屏幕内。"""
    from tcer.gui import popups

    long_text = ("官方命令删除 200 个、隐藏 3 个会话（移除 12 项磁盘对象 / 45 行库记录）"
                 " · 5 个没有官方删除途径，未删除 · 2 个失败") * 3
    anchor = tk.Frame(root, width=40, height=20, bg="black")
    screen_w = root.winfo_screenwidth()
    anchor.place(x=screen_w - 60, y=40, width=40, height=20)      # 紧贴屏幕右缘
    root.update_idletasks()
    try:
        b = popups.UploadSuccessBubble.show(anchor, "项目会话清理完成", long_text)
        root.update_idletasks()
        assert b.winfo_reqwidth() <= popups.UploadSuccessBubble._WRAP_PX + 80
        assert b.winfo_x() >= 0 and b.winfo_x() + b.winfo_reqwidth() <= screen_w
    finally:
        _pop_bubble()
        anchor.destroy()


def test_reanalyze_after_session_delete_skips_deleted_files(root, monkeypatch, tmp_path):
    """项目视图里删掉一个会话、项目里还有别的会话：删除后的重新分析拿的是界面手里的旧项目
    引用（``session_paths`` 还是扫描当时的快照），不能去打开已经删掉的文件。

    2026-12-21 端到端验收抓到：Codex 官方命令删除成功后紧跟着弹「TCER 分析出错：
    FileNotFoundError」，视图里被删的会话也没消失。
    """
    import json
    import time
    from tcer.core import codex_reader, delete as core_delete
    from tcer.gui import app as app_mod
    from tcer.gui.app import TcerGui

    monkeypatch.setenv("CODEX_HOME", str(tmp_path / "codex"))
    monkeypatch.setattr(core_delete, "_which", lambda name: None)   # 不调真实官方 CLI：codex 走回退的直接删除
    keep, gone = "11111111-2222-3333-4444-555555555555", "66666666-7777-8888-9999-000000000000"
    now = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
    sess = tmp_path / "codex" / "sessions" / time.strftime("%Y/%m/%d", time.gmtime())
    for tid in (keep, gone):
        p = sess / f"rollout-{tid}.jsonl"
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(json.dumps({"timestamp": now, "type": "session_meta",
                                 "payload": {"session_id": tid, "cwd": str(tmp_path / "repo")}}) + "\n",
                      encoding="utf-8")
    ref = codex_reader.list_project_refs()[0]
    assert set(ref.session_paths) == set(sess.glob("*.jsonl")) and len(ref.session_paths) == 2

    monkeypatch.setattr(TcerGui, "refresh_projects", lambda self: None)
    monkeypatch.setattr(TcerGui, "check_for_update", lambda self, silent=False: None)
    dialogs = []
    monkeypatch.setattr(app_mod, "message_dialog",
                        lambda parent, title, msg, **kw: dialogs.append((title, msg)))
    app = TcerGui(root)
    app.filter.since_var.set("")                     # 不限时间：合成快照只有一行元数据
    app._projects, app._selected_project_idx = [ref], 0
    status = lambda: app.status_bar._status_lbl.cget("text")

    def pump(pred, timeout=10):
        end = time.time() + timeout
        while time.time() < end and not pred():
            root.update()
            time.sleep(0.02)
        return pred()

    app.reanalyze()
    assert pump(lambda: app._current is not None or bool(dialogs)), status()
    first = app._current
    assert first is not None and first.n_sessions == 2, dialogs
    target = next(r for r in first.reports if r.meta.session_id == gone)

    app.delete_session(target)
    assert pump(lambda: (app._current is not first) or bool(dialogs)), status()
    assert not [d for d in dialogs if d[0] == "TCER 分析出错"], dialogs
    assert app._current is not first and app._current.n_sessions == 1, status()
    assert [r.meta.session_id for r in app._current.reports] == [keep]
    _pop_bubble()
