# 桌面工作台交互与回归检查

> **v3.0 实现说明（2026-12）**：桌面前端位于 `web/apps/desktop/src/`（Tauri v2 IPC 命令桥接位于 `crates/tcer-desktop/src/commands.rs`），左侧活动栏确立「原生执行（6 源）」与「编排流（T3 Code）」双平面一级入口，会话转录采用 `@tanstack/react-virtual` 虚拟化渲染。

## 桌面交互回归（2026-12-28）

在仓库根目录执行 `node --test web/apps/desktop/tests/*.test.mjs` 可复核会话匹配、计价精度、下限和缺失值。使用 Node 24。桌面端另需检查以下操作。

- 在同一 T3 或 OpenCode 项目中选择非首条会话，刷新、置顶、搜索跳转后仍应定位原会话。多个会话共用一个数据库，不能仅凭数据库路径选中一行。
- 切换来源、工作区或日期时，旧结果不能出现在新项目标题下。暂停实时同步后，状态应显示「已暂停」。筛选使当前会话不可见时回到汇总，清空无匹配的日期范围后优先恢复原项目。
- 未计量会话的用量与成本显示「不适用」。部分计量、未归因用量以及含未计量回合的 T3 汇总需提示下限。缺失成本不得作为零成本样本进入分位数。
- 长转录的大纲高亮取实际可见区域的起始行。切换文件树与对话时，等待新视图的行就绪后再定位。切换主会话或子代理后，前一次请求返回的正文与差异不得串入新会话。
- 分别在窗口默认宽度和最小宽度检查长金额与大数。概览列数随扣除侧栏后的可用宽度变化。

## 维护入口

| 操作 | 桌面端入口 | 回归重点 |
|---|---|---|
| 切换项目与会话 | [App.tsx](../web/apps/desktop/src/App.tsx)、[sessionNavigation.ts](../web/apps/desktop/src/sessionNavigation.ts) | 刷新时保留选择，日期按本地自然日计算 |
| 跨源定位 | [OrchestrationFlowBoard.tsx](../web/apps/desktop/src/components/OrchestrationFlowBoard.tsx)、[RealProjectsView.tsx](../web/apps/desktop/src/components/RealProjectsView.tsx) | 核对跳转前后的项目、来源和线程 |
| 浏览转录 | [TranscriptReader.tsx](../web/apps/desktop/src/components/TranscriptReader.tsx) | 虚拟列表定位、正文懒加载、复制和导出 |
| 查看回合 | [ExecutionSwimlaneChart.tsx](../web/apps/desktop/src/components/ExecutionSwimlaneChart.tsx) | 长序列的极值、首尾回合和框选结果 |

后台刷新时仍应能搜索和导出当前转录。大数据量验收见 [架构说明](architecture.md#perf-acceptance)。会话删除前需核对来源、处理方式和影响范围，具体规则见 [删除边界](architecture.md#delete)。

<a id="phase-portrait"></a>
## 相图与解读

相图展示与解读遵循 [动力学口径](llm-layer.md#dynamics)。没有有效数据时保留空态。生成解读前逐次展示实际外发内容，取消确认后不得发送。解读文本不能改变计量结果。

<a id="termbase-gui"></a>
## 术语库

从工作台进入术语库后，检查新增、修改、重启后读取和删除。匹配复用 Rust 的 `termbase::find_terms_in_text`。本地匹配不触发外发，语义判定仍需确认。涉及配置写入时用独立的 `TCER_PREFS_DIR` 进行测试。
