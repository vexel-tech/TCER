# TCER v3.0.0 更新说明

## 全栈 Rust + Tauri v2 + React 19（Workbench 3.0）架构升级

- **桌面端重构为 Tauri v2 + React 19 + TypeScript**：彻底告别旧版 Python + Tkinter 的渲染与线程限制，升级为「Workbench 3.0 — 精密暗色观测台」四区工作台。全局采用内嵌离线 Google Sans / Google Sans Code 等宽数字排版（`tabular-nums`）、黑曜石微胶囊筛选条（`.pill-strip`）与无边框细线分割条带设计，二级视图按需拆包极速冷启动。Windows 继续提供单文件绿色便携 `.exe`（配置优先存于 `.exe` 同目录，100% 兼容既有 `tcer_ui.json` / `tcer_upload.json` / `tcer_llm.json` / `tcer_llm_reports.json` / `tcer_hidden.json` / `termbase.json`），macOS 提供 `.app.zip`，Linux 提供原生二进制。
- **纯 Rust 遥测内核（`tcer-core`）多核并行回放与真值加固**：采用 `rayon` 文件级并行扫描、`AtomicBool` 毫秒级协作取消、原生 `zstd` 流式解压（支持 Codex `.jsonl.zst` 归档）、零依赖手写 Protobuf 解码（Antigravity 多根 SQLite + `-wal` 实时缓存签名）、OpenCode 混合工作目录对称聚合、F1 `originalFile` 自返工分母回溯校准、父子会话顺序确定性折叠与全量多字节 UTF-8 字符边界安全切片；通过黄金快照对账验证 **89 项 SSOT 指标、438 项模型计价探针、17 项提问清洗规则、21 项 LOC 分类与全部七源回放零数值偏差**。
- **团队服务端升级为 Rust `axum` + `rusqlite` 单二进制（`tcer-server`）**：与桌面端直接共享 `tcer-core` 核心库与编译期缓存的 Unicode 词界术语匹配引擎，搭配全新 React 19 观测台前端，100% 兼容既有 `tcer_server.db` SQLite 表结构、自动迁移、可信反向代理登录限流与飞书 OAuth `state` Cookie 绑定、无 `raw_json` 膨胀投影查询、有效子集无辛普森悖论 `Σ分子 ÷ Σ分母` 重算、分层 Bootstrap 决策实验室与 R1–R5 团队概念对齐红线（含代码块展开前双通道密钥/PII 脱敏、实名账号强绑定防伪造、`≥5 人` 排序前严格剥离与撤回授权同事务物理抹除对话），支持原地挂载旧数据库平滑升级。

## 双平面架构：T3 Code 升格为独立一级类别「编排流」

- **确立「原生执行」与「编排流」双平面（Two-Plane Architecture）**：
  - **平面一「原生执行」**：聚焦 Claude Code、Codex、OpenCode、Oh My Pi（omp）、Pi、Antigravity 六大直接执行器，在「全部」模式下自动按物理工作区目录聚合多工具会话，支持侧栏时间范围（全部 / 今天 / 7天 / 30天）同步过滤项目与会话、工作区置顶、会话规模/最近活跃排序、`Ctrl+B` 全宽画布折叠与实时文件指纹无闪烁热同步。
  - **平面二「编排流」**：将 T3 Code 从普通数据源列表分离，升格为左侧活动栏的一级独立入口。专属提供多执行器委派任务树（Multi-Provider Handoff DAG）、计量完整度徽标（`精确计量` / `≥$x 下限` / `计量未知`）、`otherUsage` 未归因 Token 单列账本，以及跨平面原生执行双向对账（含 Claude 子代理完整折叠与 `provider_sessions.model` 精确计价对齐）与一键跳转。
- **双平面项目聚合账本**：项目聚合页并列展示「原生平面物理总计」、「编排流控制覆盖与重叠扣除」及「去重后真实项目总计」，比率一律按 `Σ分子 ÷ Σ分母` 重算，`divergent` 分歧项绝不自动盲扣。

## 数据源收敛：移除 Devin 客户端数据源

- 移除客户端本地 Devin 数据源（保留 `model_pricing.json` 中的 `swe-*` 模型单价；团队服务端继续兼容展示历史已上传记录）。
- `tcer-audit --coverage --source all` 同步收敛为七源（六大原生执行源 + T3 编排流）原始数据逐值覆盖与守恒普查。

## 五大工程级交互范式与全栈安全体验打磨

- **多轨泳道执行火焰图（Multi-Track Execution Swimlane Flamechart）**：对话阅读器内置水平多轨执行泳道图——第 0 轨展示父会话主干原子步骤（读取检索 / 编辑写入 / 终端命令 / 子代理委派 / 推理思考），第 1..N 轨按真实时间与提问归因精确配对全部折叠子代理（含 Antigravity `killed=1` 虚线玫瑰红已终止工作代理），底部同步展示逐轮上下文水位与自动压缩锚点；支持 `成本权重 | 时序耗时` 双轴切换、`1×..5×` 滚轮缩放、逻辑时间跨度精准框选统计，以及切换子代理时无卸载常驻保留父拓扑与缩放框选状态。
- **同屏分屏取证检视窗（Master-Detail Docked Split Trace Inspector）**：无需离开概览图表即可在右侧停靠并拖拽调宽分屏取证窗——自动完成 API 请求轮次到用户提问轮次 `U#` 的精确坐标映射，即刻同屏审阅对应 `U#` 提问、4 项回合遥测、工具调用入参输出与行内 `<DiffViewer />` 补丁，并支持 `J / K` 步进回合与左图同步高亮。
- **按文件树代码审阅与返工版本步进条（File-Tree Diff Review & Revision Scrubber）**：「仅代码变更」模式升级为左侧文件树（支持 `按返工 | 按目录` 排序与 `返工 N` 徽标）加右侧返工版本步进条（`全部合集 | 第 1 改 (U#) → 第 2 改 (U#) ...` 及 `[` / `]` 键盘步进），并支持从全局 `Ctrl+K` 跨工作区直接定位选中目标文件树节点。
- **双栏实时预览 `Ctrl+K` Spotlight 与全局黑曜石右键菜单**：`Ctrl+K` 采用 `singleflight` 内存 TTL 索引与编辑轮次优先定位，升级为 900px 左右双栏实时预览台（右侧无状态瞬时渲染 4 项遥测 KPI、对应修改轮提问原文、触达文件胶囊与着色微缩代码 Diff 预览）；全工作台支持黑曜石玻璃右键快捷菜单。
- **图表二维框选根因归因对比（Brush-to-Diff Root-Cause Attribution）**：在概览主图支持二维矩形拖拽框选（或脉冲条区间框选），按逐模型精确 Token 桶与空值守恒口径计算「框选子集 vs 其余基线会话」的成本倍率、聚合 TCER 偏移与显著驱动因子，支持一键同屏检视代表会话或抽样进入 A/B 对比。
- **统一 LIFO 浮层键盘栈、单组件路径安全防误删与双重外发门禁**：全局建立后进先出 `OverlayStack`（弹窗、抽屉、`Ctrl+K` 与右键菜单逐层响应 `Esc` 并阻断底层快捷键穿透）；严格启用 Tauri WebView CSP、产物目录边界限流读取、会话清理单路径组件防穿越校验与自更新二进制魔数/哈希校验；所有 Opt-in 团队上传与 LLM / TypeSafe Jev 双阶段请求均强制经过明文载荷确认弹窗与 Rust `confirmed == true` + `SHA-256` 载荷指纹绑定双重门禁。

## 一句话总结

TCER 全面迈入 Rust + Tauri v2 + React 19 与 Axum 单二进制时代，确立「六大原生执行器 + T3 编排流」双平面架构并落地五大旗舰工程交互范式，在通过全栈 P0–P3 深度代码审查闭环加固数据真值、R1–R5 隐私红线与全平台安全性的同时，将离线 AI 编程效能观测体验推向极致。
