# Workbench 3.0 共享样式

桌面端与团队服务端共享 [样式变量](../web/packages/ui/src/styles.css)、[离线字体](../web/packages/ui/src/fonts.css) 和 [组件库](../web/packages/ui/src/)。调整配色时先检查共享变量及两端的使用位置。

## 层级与颜色

| 用途 | CSS 变量 | 当前值 |
|---|---|---|
| 背景层级 | `--bg-0` 至 `--bg-4` | #0a0c10、#0f1218、#151922、#1b212d、#242c3c |
| 原生执行 | `--accent-native` | #3b82f6 |
| 编排流 | `--accent-orch` | #06b6d4 |
| 实测值 | `--metric-basic` | #f3f4f6 |
| 含基准或拟合参数的参考值 | `--metric-compound` | #eab308 |

## 布局和可读性

- 桌面工作台分为活动栏、资源侧栏、主内容区和状态栏。选中态使用背景亮度和侧边标记。切换来源时保留清晰的文字标识。
- 指标层级、支持范围和显示值由 [核心指标定义](../crates/tcer-core/src/metric_defs.rs) 提供。缺失、部分计量与零值应能区分。
- 数字用 `font-variant-numeric: tabular-nums` 对齐。代码及差异行号使用 `user-select: none`，复制结果只包含正文。图标使用 `lucide-react`。
- 在最窄窗口和默认窗口验证长项目名、长金额、多位数、图表提示和筛选空态。具体操作见 [桌面交互检查](gui-notes.md)。
