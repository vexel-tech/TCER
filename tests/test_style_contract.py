"""样式契约测试（doc/style.md 的可执行版）。

防回退：§1 禁 magic hex、§3 禁手写 tk.Button、§4 禁 tk.Menu、§16 禁 Checkbutton。
magic hex 用棘轮策略：冻结现存允许集，只许减少不许新增——新颜色必须进 theme.py。
"""
import pathlib
import re

GUI = pathlib.Path(__file__).resolve().parent.parent / "tcer" / "gui"
# theme.py 是色值 SSOT；html_report.py 是 HTML/CSS 字符串，暂豁免（待收编）。
HEX_EXEMPT = {"theme.py", "html_report.py"}

# 棘轮允许集：历史残留 hex 已全部清零，禁止新增——新颜色一律定义在 theme.py。
ALLOWED_RESIDUAL_HEX: set[str] = set()

def _gui_sources():
    for f in sorted(GUI.glob("*.py")):
        yield f, f.read_text(encoding="utf-8")


def test_no_new_magic_hex():
    violations = []
    for f, src in _gui_sources():
        if f.name in HEX_EXEMPT:
            continue
        for i, line in enumerate(src.splitlines(), 1):
            for h in re.findall(r'"(#[0-9a-fA-F]{3,8})"', line):
                if h not in ALLOWED_RESIDUAL_HEX:
                    violations.append(f"{f.name}:{i}: {h}")
    assert not violations, (
        "新增 magic hex，请改为 theme.py 常量 (style.md §1):\n" + "\n".join(violations))


def test_no_tk_menu():
    bad = [f.name for f, src in _gui_sources() if re.search(r"\btk\.Menu\(", src)]
    assert not bad, f"禁用 tk.Menu，用 widgets.FlatMenu (style.md §4): {bad}"


def test_no_checkbutton():
    bad = []
    for f, src in _gui_sources():
        for i, line in enumerate(src.splitlines(), 1):
            if re.search(r"\b(tk|ttk)\.Checkbutton\(", line) and "style-exempt" not in line:
                bad.append(f"{f.name}:{i}")
    assert not bad, f"禁用 Checkbutton，用 widgets.CheckRow (style.md §16): {bad}"


def test_no_handwritten_tk_button():
    bad = []
    for f, src in _gui_sources():
        for i, line in enumerate(src.splitlines(), 1):
            if re.search(r"\btk\.Button\(", line) and "style-exempt" not in line:
                bad.append(f"{f.name}:{i}")
    assert not bad, f"禁止手写 tk.Button，用 widgets.flat_button (style.md §3): {bad}"


def test_format_plot_no_scientific_notation():
    """style.md §8：图表 tooltip 数值禁科学计数法（:g 对 |v|<1e-4 会漏）。"""
    from tcer.gui.metric_defs import format_plot
    for v in (0.000012, 1.5e-05, -3e-06, 0.5, 999.9, 1234.5, 1.2e7, 0.0):
        out = format_plot("cost", v, None)
        assert "e" not in out.lower(), f"{v} -> {out}"


def test_card_no_border_state():
    """Card 体系边框退出状态表达（style.md §Card）：widgets/views 不得再出现
    highlightbackground 状态/装饰边框——hover/selected 全靠 bg + 左 rail，
    容器靠明度阶。"""
    import ast

    EXEMPT_CLASSES: set[str] = set()

    def _bad_lines(src: str) -> list[int]:
        tree = ast.parse(src)
        exempt_ranges = []
        for node in ast.walk(tree):
            if isinstance(node, ast.ClassDef) and node.name in EXEMPT_CLASSES:
                exempt_ranges.append((node.lineno, node.end_lineno))
        hits = []
        for i, line in enumerate(src.splitlines(), 1):
            if "highlightbackground" not in line:
                continue
            if any(a <= i <= b for a, b in exempt_ranges):
                continue
            hits.append(i)
        return hits

    for name in ("widgets.py", "views.py"):
        src = (GUI / name).read_text(encoding="utf-8")
        hits = _bad_lines(src)
        assert not hits, (
            f"{name} 禁用 highlightbackground 状态边框（hover/selected 用 bg + rail, "
            "容器用明度阶, style.md §Card）: 行 {hits}")


def test_font_value_discipline():
    """数值字体纪律：FONT_VALUE（Consolas 12 bold）指标看板关键数值清晰有力；
    Title/正文字号 10pt regular。"""
    from tcer.gui import theme
    assert theme.FONT_VALUE[1] == 12, (
        f"FONT_VALUE={theme.FONT_VALUE} 期望 12pt bold")
    assert theme.FONT_VALUE[2] == "bold"
    assert theme.FONT_UI[1] == 10
    assert len(theme.FONT_UI) == 2  # 正文 regular（无 weight 项）



def test_no_hardcoded_radius():
    """圆角走 theme.RADIUS_*（借鉴 cc-switch 分档 token），禁写死 radius=数字。"""
    bad = []
    for f, src in _gui_sources():
        if f.name == "theme.py":
            continue
        for i, line in enumerate(src.splitlines(), 1):
            if re.search(r"\bradius=\d", line):
                bad.append(f"{f.name}:{i}")
    assert not bad, "圆角请用 theme.RADIUS_S/RADIUS_M：\n" + "\n".join(bad)


def test_no_text_or_canvas_missing_highlightthickness_zero():
    """style.md §6：tk.Text / tk.Canvas 必须显式传 highlightthickness=0，消除系统聚焦白框。"""
    import ast

    bad = []
    for f, src in _gui_sources():
        if f.name in ("theme.py", "html_report.py"):
            continue
        tree = ast.parse(src)
        for node in ast.walk(tree):
            if isinstance(node, ast.Call) and isinstance(node.func, ast.Attribute):
                if (isinstance(node.func.value, ast.Name) and node.func.value.id == "tk"
                        and node.func.attr in ("Canvas", "Text")):
                    kws = {k.arg: k.value for k in node.keywords if k.arg}
                    hl = kws.get("highlightthickness")
                    if not (isinstance(hl, ast.Constant) and hl.value == 0):
                        bad.append(f"{f.name}:{node.lineno}: tk.{node.func.attr}")
    assert not bad, "tk.Canvas / tk.Text 必须传 highlightthickness=0：\n" + "\n".join(bad)


def test_no_platform_hardcoded_font_or_sub9pt_mono():
    """style.md §2：禁止硬编码平台字体名（如 Segoe UI）及 ≤8pt 的散落字号元组。"""
    bad = []
    for f, src in _gui_sources():
        if f.name in ("theme.py", "platform.py", "html_report.py"):
            continue
        for i, line in enumerate(src.splitlines(), 1):
            if line.lstrip().startswith("#"):
                continue
            if re.search(r'font\s*=\s*\(\s*["\']Segoe UI["\']', line):
                bad.append(f"{f.name}:{i}: hardcoded Segoe UI")
            m = re.search(r'font\s*=\s*\(\s*(?:theme\.)?FONT_(?:CJK|MONO_NAME)\s*,\s*(\d+)', line)
            if m and int(m.group(1)) <= 8:
                bad.append(f"{f.name}:{i}: sub-9pt font ({m.group(1)}pt)")
    assert not bad, "字体必须走 theme.FONT_* 且遵守 ≥9pt 底线 (style.md §2)：\n" + "\n".join(bad)


def test_no_leaked_internal_probe_codes():
    """gui-notes：界面文案不得暴露内部探针/字段代号（如 D3 探针、词条 slug）。"""
    bad = []
    for f, src in _gui_sources():
        if f.name in ("theme.py", "html_report.py"):
            continue
        for i, line in enumerate(src.splitlines(), 1):
            if line.lstrip().startswith("#"):
                continue
            if re.search(r'["\'][^"\']*(?:D3\s*探针|词条\s*slug)[^"\']*["\']', line):
                bad.append(f"{f.name}:{i}: {line.strip()[:80]}")
    assert not bad, "界面文案暴露了内部代号：\n" + "\n".join(bad)
