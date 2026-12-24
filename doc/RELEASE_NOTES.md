# TCER v3.0.0 更新说明

## 全栈 Rust + Tauri v2 + React 19（Workbench 3.0）架构升级

- **桌面端重构为 Tauri v2 + React 19 + TypeScript**：彻底告别旧版 Python + Tkinter 的渲染与线程限制，升级为「Workbench 3.0 — 精密暗色观测台」四区工作台。Windows 继续提供单文件绿色便携 `.exe`（配置优先存于 `.exe` 同目录，100% 兼容既有 `tcer_ui.json` / `tcer_upload.json` / `tcer_llm.json` / `tcer_llm_reports.json` / `tcer_hidden.json` / `termbase.json`），macOS 提供 `.app.zip`，Linux 提供原生二进制。
- **纯 Rust 遥测内核（`tcer-core`）多核并行回放**：采用 `rayon` 文件级并行扫描、`AtomicBool` 毫秒级协作取消、原生 `zstd` 流式解压（支持 Codex `.jsonl.zst` 归档）与零依赖手写 Protobuf 解码（Antigravity 多根 SQLite），并通过黄金快照对账验证 **89 项 SSOT 指标、438 项模型计价探针、17 项提问清洗规则、21 项 LOC 分类与全部数据源回放零数值偏差**。
- **团队服务端升级为 Rust `axum` + `rusqlite` 单二进制（`tcer-server`）**：与桌面端直接共享 `tcer-core` 核心库与术语匹配引擎，搭配全新 React 19 观测台前端，100% 兼容既有 `tcer_server.db` SQLite 表结构、自动迁移、账号密码/飞书 OAuth 登录、分层 Bootstrap 决策实验室与 R1–R5 团队概念对齐红线，支持原地挂载旧数据库平滑升级。

## 双平面架构：T3 Code 升格为独立一级类别「编排流」

- **确立「原生执行」与「编排流」双平面（Two-Plane Architecture）**：
  - **平面一「原生执行」**：聚焦 Claude Code、Codex、OpenCode、Oh My Pi（omp）、Pi、Antigravity 六大直接执行器。
  - **平面二「编排流」**：将 T3 Code 从普通数据源列表分离，升格为左侧活动栏的一级独立入口。专属提供多执行器委派任务树（Multi-Provider Handoff DAG）、计量完整度徽标（`精确计量` / `≥$x 下限` / `计量未知`）、`otherUsage` 未归因 Token 单列账本，以及跨平面原生执行对账抽屉（支持一键跳转至关联的本地 Claude Code / Antigravity / Codex 原生会话与转录）。
- **双平面项目聚合账本**：项目聚合页并列展示「原生平面物理总计」、「编排流控制覆盖与重叠扣除」及「去重后真实项目总计」，比率一律按 `Σ分子 ÷ Σ分母` 重算，`divergent` 分歧项绝不自动盲扣。

## 数据源收敛：移除 Devin 客户端数据源

- 移除客户端本地 Devin 数据源（保留 `model_pricing.json` 中的 `swe-*` 模型单价；团队服务端继续兼容展示历史已上传记录）。
- `tcer-audit --coverage --source all` 同步收敛为七源（六大原生执行源 + T3 编排流）原始数据逐值覆盖与守恒普查。

## 交互与可视化体验跃升

- **虚拟化取证级会话转录器 2.0**：基于 `@tanstack/react-virtual` 实现万级回合 60fps 流畅滚动，配备左侧异常/变更标记导航轨、按需加载超大原始片段、非可选行号（`user-select: none`）的补丁 Diff 阅读器（复制代码绝不混入行号）与续聊命令一键复制。
- **高分辨率数据可视化与 2D Waddington 相图**：内置逐回合 Token 四色堆叠与异常时间线、会话趋势中位数对照图、可点击下钻散点的 Pearson 相关性热力矩阵，以及 HTML5 Canvas 实时渲染的 Waddington 相空间势能地形图。
- **不可跳过的外发隐私门禁**：所有显式 Opt-in 的 LLM / TypeSafe Jev 网络请求均需先打开本地明文载荷与 Token 估算审查弹窗，并由 Rust 宿主强制校验 `confirmed == true`。

## 一句话总结

TCER 全面迈入 Rust + Tauri v2 + React 19 与 Axum 单二进制时代，确立「六大原生执行器 + T3 编排流」双平面架构并移除 Devin，在保持 100% 计量真值零偏差与纯离线隐私边界的同时实现性能与交互体验的跨代升级。
