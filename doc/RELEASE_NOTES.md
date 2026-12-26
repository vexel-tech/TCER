# TCER v3.0.0 更新说明

## 全栈 Rust + Tauri v2 + React 19（Workbench 3.0）架构升级

- **桌面端重构为 Tauri v2 + React 19 + TypeScript**：彻底告别旧版 Python + Tkinter 的渲染与线程限制，升级为「Workbench 3.0 — 精密暗色观测台」四区工作台。全局采用内嵌离线 Google Sans / Google Sans Code 等宽数字排版（`tabular-nums`）与无边框细线分割条带设计。Windows 继续提供单文件绿色便携 `.exe`（配置优先存于 `.exe` 同目录，100% 兼容既有 `tcer_ui.json` / `tcer_upload.json` / `tcer_llm.json` / `tcer_llm_reports.json` / `tcer_hidden.json` / `termbase.json`），macOS 提供 `.app.zip`，Linux 提供原生二进制。
- **纯 Rust 遥测内核（`tcer-core`）多核并行回放**：采用 `rayon` 文件级并行扫描、`AtomicBool` 毫秒级协作取消、原生 `zstd` 流式解压（支持 Codex `.jsonl.zst` 归档）与零依赖手写 Protobuf 解码（Antigravity 多根 SQLite），并通过黄金快照对账验证 **89 项 SSOT 指标、438 项模型计价探针、17 项提问清洗规则、21 项 LOC 分类与全部数据源回放零数值偏差**。
- **团队服务端升级为 Rust `axum` + `rusqlite` 单二进制（`tcer-server`）**：与桌面端直接共享 `tcer-core` 核心库与术语匹配引擎，搭配全新 React 19 观测台前端，100% 兼容既有 `tcer_server.db` SQLite 表结构、自动迁移、账号密码/飞书 OAuth 登录、分层 Bootstrap 决策实验室与 R1–R5 团队概念对齐红线，支持原地挂载旧数据库平滑升级。

## 双平面架构：T3 Code 升格为独立一级类别「编排流」

- **确立「原生执行」与「编排流」双平面（Two-Plane Architecture）**：
  - **平面一「原生执行」**：聚焦 Claude Code、Codex、OpenCode、Oh My Pi（omp）、Pi、Antigravity 六大直接执行器，在「全部」模式下自动按物理工作区目录聚合多工具会话，支持侧栏工作区置顶、会话规模/最近活跃排序与实时文件指纹无闪烁热同步。
  - **平面二「编排流」**：将 T3 Code 从普通数据源列表分离，升格为左侧活动栏的一级独立入口。专属提供多执行器委派任务树（Multi-Provider Handoff DAG）、计量完整度徽标（`精确计量` / `≥$x 下限` / `计量未知`）、`otherUsage` 未归因 Token 单列账本，以及跨平面原生执行双向对账与一键跳转。
- **双平面项目聚合账本**：项目聚合页并列展示「原生平面物理总计」、「编排流控制覆盖与重叠扣除」及「去重后真实项目总计」，比率一律按 `Σ分子 ÷ Σ分母` 重算，`divergent` 分歧项绝不自动盲扣。

## 数据源收敛：移除 Devin 客户端数据源

- 移除客户端本地 Devin 数据源（保留 `model_pricing.json` 中的 `swe-*` 模型单价；团队服务端继续兼容展示历史已上传记录）。
- `tcer-audit --coverage --source all` 同步收敛为七源（六大原生执行源 + T3 编排流）原始数据逐值覆盖与守恒普查。

## 深度工程观测与取证能力跃升

- **子代理黑盒拆箱（Subagent Execution Topology）**：会话阅读器顶部常驻执行拓扑切换栏，支持在「父会话主干」与全部折叠子代理（含 Claude `Agent`/`Task`、Codex 子线程、OMP/Pi 子目录、OpenCode 子会话、Antigravity 活跃及 `killed=1` 已终止工作代理、T3 委派单元）间一键切换并独立核对子代理 Token、成本与完整对话；委派工具步内联提供 `子代理轨迹 ↗` 直达入口。
- **单会话上下文膨胀归因解剖（Context Bloat Anatomy）**：确定性拆解单会话新注入输入预算在「命令与搜索输出、文件读取内容、代码写入与参数、对话与指令文本」四类载荷中的占比，自动定位 Top 膨胀源头（长终端日志、整文件读取、上下文压缩重建等），附工程改进建议与一键 `定位 ↗` 回合跳转。
- **跨工作区全局 Spotlight 瞬时检索（`Ctrl+K`）**：基于内存指纹缓存并行索引本机全部工作区、会话标题/用户提问与工具触达文件路径（`tool_ops`），支持一键跨工作区、跨工具源直达任意会话乃至修改某个具体文件的精确对话回合（`直达 U#`）。
- **等长周期环比基准与双会话并排 A/B 效能对照台**：选择「今天 / 7天 / 30天」时自动按 Simpson 安全口径计算上一等长周期环比变化（`环比 Δ%`）；会话遥测工作台支持任选两条会话打开 A/B 并排对照弹窗，叠加绘制双会话累计成本与逐轮输入上下文曲线并对比 10 维核心指标。
- **全量虚拟化与 Workbench 3.0 离线单文件 HTML 观测报告**：侧栏长会话列表、会话遥测大表与取证转录流全面接入 `@tanstack/react-virtual`；导出的离线单文件 HTML 报告同步升级为 Workbench 3.0 暗色观测台视觉，内联纯 SVG 累计成本与代码产出收敛曲线及实时指标过滤，且数值与桌面端 `metric_defs::display` 逐字节一致。
- **不可跳过的外发隐私门禁**：所有显式 Opt-in 的 LLM / TypeSafe Jev 网络请求均需先打开本地明文载荷与 Token 估算审查弹窗，并由 Rust 宿主强制校验 `confirmed == true`。

## 一句话总结

TCER 全面迈入 Rust + Tauri v2 + React 19 与 Axum 单二进制时代，确立「六大原生执行器 + T3 编排流」双平面架构并配备子代理拆箱、上下文膨胀解剖、跨工作区 Spotlight 检索与双会话 A/B 对照台，在坚守 100% 计量真值零偏差与纯离线隐私边界的同时实现工程观测深度的跨代升级。
