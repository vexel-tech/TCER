# 架构与工程规范（TCER v3.0 — Rust + Tauri v2 + React 19 + Axum）

> **v3.0 架构迁移说明（2026-12）**：全仓库已由 Python + Tkinter 重构为 Cargo 工作区（`tcer-core` / `tcer-desktop` / `tcer-server` / `tcer-audit`）+ `pnpm` 工作区（`@tcer/ui` / `@tcer/desktop` / `@tcer/server-web`）；客户端本地移除 Devin 数据源，并将 T3 Code 升格为独立一级类别「编排流」（`SourcePlane::OrchestrationFlow`）。下文保留全部核心数据不变量与历史设计教训。

## 工作区模块职责

| Crate / 包 | 职责 |
|------|------|
| `crates/tcer-core/src/readers/` | 六大原生执行源（`claude.rs` / `codex.rs` / `opencode.rs` / `omp.rs` / `pi.rs` / `antigravity.rs`）与 T3 编排流（`t3.rs`）解析器 |
| `crates/tcer-core/src/cross_source.rs` | 编排流与本地原生执行会话（Claude / Antigravity / Codex）的强引用身份、Token/成本与 LOC 事件对账引擎 |
| `crates/tcer-core/src/paths.rs` | 本地七源目录发现、自定义 Claude 兄弟配置根扫描、项目卡片非空与最新活动时间戳探测 |
| `crates/tcer-core/src/loc.rs` | 零 git 依赖代码量回放（含 `originalFile` F1 回溯修正与高返工文件合并） |
| `crates/tcer-core/src/metrics.rs` / `pricing.rs` | 全部指标公式、`model_pricing.json`四级匹配计价、1h 缓存写溢价、Waddington 相空间模型 |
| `crates/tcer-core/src/metric_defs.rs` | **唯一真理源（SSOT）**：6 组 89 项指标定义、`MODEL_GROUPS`、源能力支持矩阵（`"不适用"`）与格式化器 |
| `crates/tcer-core/src/analyze.rs` | `rayon` 多核并行分析、`AtomicBool` 毫秒级取消、以及输出双平面账本（`native_totals` / `orchestration` / `totals`）的 `real_projects_scan` |
| `crates/tcer-core/src/transcript.rs` / `transcript_sources.rs` | 跨源会话转录 AST、回合构建、虚拟行扁平化、懒加载 `ContentRef`、Unified Diff 解析与 Markdown 导出 |
| `crates/tcer-core/src/delete.rs` / `hidden_store.rs` | 官方命令优先删除（`claude purge` / `codex delete` / `agy conversations clean`）与 T3 事件溯源本地隐藏 |
| `crates/tcer-core/src/audit.rs` / `coverage.rs` | 闭环重算审计与七源原始数据逐值覆盖守恒普查 |
| `crates/tcer-core/src/{insights,termbase,weekly,artifacts,html_report,export,prefs,app_dirs}.rs` | 离线洞察引擎、术语库匹配引擎、跨源周报、项目外产物索引、自包含 HTML 报告与绿色便携配置 |
| `crates/tcer-core/src/{llm_client,llm_prompts,typesafe_client,upload_client,updater}.rs` | 显式 Opt-in 的 LLM / TypeSafe Jev 双引擎、团队上传与 GitHub Release 自更新 |
| `crates/tcer-desktop` + `web/apps/desktop` | Tauri v2 桌面宿主（预计算 SSOT `display_values` + 强制 `confirmed==true` 外发门禁）与 Workbench 3.0 四区前端 |
| `crates/tcer-server` + `web/apps/server` | Rust `axum` + `rusqlite` 单二进制团队服务端（100% 兼容 `tcer_server.db` 与 `/api/*`）及团队观测台 SPA |
| `crates/tcer-audit` | CLI 审计与冻结黄金快照零差异验证（`tcer-audit verify-golden` / `--coverage` / `--ci`） |

## 从会话文件到工作台

1. `paths.rs` 发现项目，`readers/mod.rs` 分派到相应来源。共用 SQLite 文件的会话还需要独立的会话标识。
2. `analyze.rs` 组织回放、子代理折叠和项目聚合。原生执行总计、编排流覆盖与去重结果分别保留。只有强引用且对账口径一致时才能扣减重叠。
3. `crates/tcer-desktop/src/commands.rs` 提供桌面命令。前端从 `web/apps/desktop/src/App.tsx` 进入，交互与布局见 [桌面交互](gui-notes.md) 和 [共享样式](style.md)。
4. 团队服务端由 `crates/tcer-server` 独立启动，运行配置见 [服务端手册](../server/README.md)。本地分析无需启动服务端。

<a id="metric-defs-ssot"></a>
## 指标和展示

[metric_defs.rs](../crates/tcer-core/src/metric_defs.rs) 定义指标分组、来源支持范围、逐模型指标和格式化规则。桌面端使用 Rust 生成的 `display_values` 展示、`raw_values` 排序，HTML 报告复用同一格式化入口。来源不支持时显示「不适用」，支持但缺少样本时显示「-」。公式和算例见 [指标体系](metrics.md)。

<a id="single-scan"></a>
## 回放与独立审计

分析快路径按文件并行执行，同一文件尽量一次读取用量和编辑结果。长任务要检查取消标志，取消或过期的请求不能覆盖新结果。审计路径保留独立的 `aggregate_usage` 和 `session_loc_full` 重算，避免把同一缓存结果当作交叉验证。

<a id="file-cache"></a>
### 缓存失效

[cache.rs](../crates/tcer-core/src/cache.rs) 管理内存和磁盘缓存。验证缓存时要覆盖文件路径、修改时间、大小、子代理变化及配置变化。SQLite 数据还要考虑预写日志。修改解析口径时检查旧缓存能否继续使用，不能复用时同步更新缓存版本。

### 常驻与后台资源

- 工作台按上一次检查完成的时间安排下一次检查。前台活跃时每 2.5 秒检查当前项目，连续无变化后逐步放宽至 5 秒、10 秒。窗口可见但失焦时每 15 秒检查一次。目录另行检查，前台空闲时约每 30 秒一次，失焦时约每 60 秒一次。检测到当前项目变化时也会更新目录，两个结果合并到一次分析。
- 最小化或页面隐藏时暂停新一轮检查、预加载和侧栏搜索。持续隐藏 60 秒后尝试回收一次内存，释放文件回放、转录和全局搜索缓存，将工作区缓存从最多 32 项缩至最近的 12 项。当前阅读器、导出目标、周报和磁盘缓存保留。恢复后重新检查时间、目录和会话文件。关闭自动同步时保持暂停。
- Windows 主窗口最小化时向 WebView2 请求低内存模式，恢复时切回正常模式。缺少该接口的旧运行时仍使用默认策略。测试时按主窗口所属进程树统计独占物理内存（USS）和私有提交量，分别记录两项。系统可将暂时不用的页移出工作集，私有提交量可能保持不变。
- 项目分析、导出和工作区缓存共享只读快照。前端目录签名改变后移除已失效的旧报告，搜索期间只重建发生变化的项目索引。Claude Code 按配置根发现项目，T3 Code 与 OpenCode 按数据库批量统计根会话数和活动时间。批量结果只在当次扫描内使用。
- 验收时固定样本和时间范围，分别测量空闲、失焦、持续隐藏、恢复后有新增会话、连续刷新和缓存切换。记录进程 CPU 时间、文件元数据检查次数、私有内存和垃圾回收后的前端堆大小。比较总量与逐项目读取结果，区分无样本和通过。

<a id="perf-acceptance"></a>
### 桌面大数据量回归（2026-12-28）

- Codex 项目扫描在本次分析内复用线程索引。每个物理文件在一次回放中收集用量与编辑结果，按文件签名独立缓存。父会话用当前后代清单折叠，子会话追加时可以复用未变的主文件。审计按项目重新获取线程索引，分别执行不经过结果缓存的用量和代码行数回放。
- 编排流按顺序读取回合项，只保留汇总需要的字段及时间信息。全局搜索用同一套计量函数，省去搜索不消费的对账明细，每个工作线程在项目分析完毕后立即生成索引条目。搜索结果按原排序规则截取后才复制会话和文件数据。
- 转录阅读、预览与上下文分析共享核心层的只读正文缓存。正文按来源、路径、会话编号、文件和预写日志签名区分。带用量的视图重新计算折叠后的用量头。项目刷新不能清除正在搜索或导出的阅读器快照，已取消的请求不能覆盖新选择。
- 密集图表按颜色合并绘图路径，保留回合编号和每条记录。坐标轴可减少刻度文字。不能对原始数据抽样后计算极值、分位数或框选结果。
- 在 Node 24 上安装工作区依赖后运行 `node --test web/apps/desktop/tests/*.test.mjs`，检查长序列渲染、选择定位和缺失值。Rust 侧执行 `cargo test --workspace` 和 `cargo run -p tcer-audit -- verify-golden`。真实数据比较使用同一份静态输入和独立的 `TCER_CACHE_DIR`，核对项目返回值、搜索结果以及去掉耗时字段后的逐项审计结果。内存测量应区分 Rust 进程工作集与 WebView2 的渲染开销。

<a id="coverage-audit"></a>
## 回归检查

先按 [源码构建流程](../README.md) 安装依赖并生成前端资源。工作区测试覆盖核心、审计、桌面和服务端。`verify-golden` 读取冻结的 [历史对照快照](../crates/tcer-audit/fixtures/python_parity_golden.json)，无需安装 Python。真实会话的独立重算和字段普查见 [工程规范](../AGENTS.md)，无本地样本的来源应单列。

<a id="delete"></a>
## 会话删除

[delete.rs](../crates/tcer-core/src/delete.rs) 按来源选择处理方式。删除目标限于会话数据，不能删除工作目录中的项目代码。下表中的官方命令仅说明行为，回归测试应使用隔离样本和替身命令。

| 源 | 模式 | 命令 / 范围 |
|----|------|-------------|
| claude 项目级 | `official` | `claude purge -y <工作目录>`（2.1.126 起；按会话记录里的 cwd 定位，每个工作目录一条）。**实测 2.1.353** 删：`projects/<hash>/` 整个目录（对话记录 + 自动记忆 `memory/` + 子会话目录）、`tasks/<sid>/`、`debug/<sid>.txt`、`file-history/<sid>/`、配置文件里的项目条目、`history.jsonl` 中该项目的输入行；**不动** `session-env/<sid>/`、`shell-snapshots/`、`backups/`；另写入 `state/deleted-transcripts/` 墓碑 |
| claude 单会话 | `physical` | 没有官方的单会话删除命令（`claude rm` 只移出后台列表）；官方文档允许直接删 application-data 路径。范围 = 官方 purge 对单个会话的部分：主 `<sid>.jsonl` + `<sid>/` 子会话目录 + `file-history/<sid>/` + `tasks/<sid>/` + `debug/<sid>.txt`；`memory/` 属于项目而非某个会话，不动 |
| codex | `official` | `codex delete --force <线程 uuid>`（0.140 起）：Codex 自己连带删 side chat / 派生子线程，并同步 state 库线程行、`session_index.jsonl` 与归档目录 |
| antigravity CLI 根 | `official` | `agy conversations clean --yes <id…>`（CLI 1.5.19 起；同一批量合并成一条命令）。该命令只管 `%USERPROFILE%\.gemini\antigravity-cli`——TCER 用 `ANTIGRAVITY_DIR` 等环境变量把根改到别处时，会话不算它管得到的。按官方规则**保留会话产物**（`brain/<id>/` 下的计划、总结）；其它数据根下的同名副本不代删，结果里如实提示 |
| antigravity 其余根 | `unsupported` | 桌面 App / IDE / T3 托管 / cc-switch 隔离根：没有官方删除途径（`language_server` 的 `DeleteConversation` 只能由 App 界面触发；T3 删线程不清理 provider 原生会话），直接删又会被应用重建目录库。**不删、不隐藏**：返回原因与可去的入口，会话照常显示 |
| omp / pi | `physical` | 官方删除入口只在 TUI（`omp -r` 选择器 / `/session delete`）；按同一范围直接删：主文件 + `<stem>/` 子代理目录 + `history.db` 的 `history` / `session_titles` / `session_recaps` 行（`history_fts` 由触发器同步） |
| opencode | `physical` | 没有命令行删除入口（`opencode uninstall` 明说不动会话数据）。单库行族：`session` 按 parent 链递归后代，`message`/`part`/`event`（`aggregate_id`）/`event_sequence`/`session_message`/`session_input`/`todo`/`session_share`/`session_context_epoch` 随 session_id 级联 |
| t3 | `hidden` | 事件溯源投影，物理删除会被事件流重建复活；`import:*` 副本本就不枚举 |

官方命令执行失败时保留错误，不能一律改走物理删除。命令不可用、目标未命中与执行失败的分支以各来源实现为准。Claude 规范根需清除继承的 `CLAUDE_CONFIG_DIR`，自定义根按对应目录执行。Windows 命令垫片需验证参数可以安全传递。T3 的隐藏状态单独写入本地配置，不改写事件库。
