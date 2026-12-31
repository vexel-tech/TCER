# TCER v3.1.6 — Token-to-Code Efficiency Ratio

## 项目目标

基于真实 AI 编程助手本地会话数据，构建多维 AI 编程效率精密计量体系（TCER 为核心）。自 **v3.0** 起全栈重构为 **Rust + Tauri v2 + React 19 + TypeScript（Workbench 3.0 精密暗色观测台）** 与 **Axum + SQLite 团队服务端**，并确立**双平面（Two-Plane）架构**：

1. **平面一：原生执行平面（Native Harnesses，`SourcePlane::NativeHarness`，共 6 源）**
   - Claude Code（`~/.claude`）
   - Codex（`~/.codex`）
   - OpenCode（`~/.local/share/opencode/opencode.db`）
   - Oh My Pi / omp（`~/.omp`）
   - Pi / earendil-works/pi（`~/.pi`）
   - Antigravity（`~/.gemini/antigravity-cli` + `antigravity` + `antigravity-ide` 等多根）
2. **平面二：编排流平面（Orchestration Flows，`SourcePlane::OrchestrationFlow`，独立一级类别）**
   - T3 Code（`~/.t3/userdata/statev2.sqlite` 元编排投影：多执行器委派任务树、计量完整度徽标、未归因 Token 单列账本、与本地原生执行会话双向对账与一键跳转）

**已移除**：桌面端术语库工作台（2026-12 v3.1.3，`tcer_core::termbase` 底层词典引擎保留供服务端团队概念对齐使用）、Devin 客户端数据源（2026-12 v3.0，`swe-*` 模型价格保留，服务端兼容展示历史上传）、WorkBuddy / CodeBuddy 数据源（2026-11，服务端兼容展示历史上传）、OpenCode 旧版磁盘 JSON 存储兼容（2026-10）、Grok 数据源（xAI 模型价格保留）。

- **原生桌面工作台**：Tauri v2（`crates/tcer-desktop`）+ React 19（`web/apps/desktop`），Windows 单文件绿色便携 `.exe`、macOS `.app`、Linux 原生二进制
- **纯离线真值优先**：不依赖 git、启动与分析零后台联网，数据全部来自本地 JSONL / SQLite / Protobuf / `.zst` 回放
- **核心引擎共享**：桌面端、审计 CLI（`tcer-audit`）与团队服务端（`tcer-server`）直接共享同一个纯 Rust 核心 crate `crates/tcer-core`

**优先级：第一是数据的真实与完整性，第二是性能。** 任何缓存、并行扫描、虚拟滚动优化都不得改变数值结果；拿不准的数宁可显示「不适用」/「-」，绝不编造数字。

## 快速开始

```bash
pnpm install --frozen-lockfile        # 使用 Node.js 24 和根 package.json 固定的 pnpm 版本
node --test web/apps/desktop/tests/*.test.mjs  # 会话定位、缺失值与大序列绘图回归
pnpm -r typecheck && pnpm -r build    # 类型检查并构建桌面端与服务端前端静态资源
cargo test --workspace                # 运行全栈 Rust 单元/集成测试与黄金快照零差异校验
cargo run -p tcer-desktop             # 启动 Tauri v2 桌面观测台（开发态可配 cargo tauri dev）
cargo run -p tcer-server              # 启动 Axum 团队服务端（默认 http://127.0.0.1:8890）
```

### 闭环审计与覆盖守恒普查（开发必用）

改 `readers` / `analyze` / `loc` / `pricing` / `metric_defs` 后，必须跑 `tcer-audit` 验证：

```bash
cargo run -p tcer-audit -- verify-golden                     # 89 项 SSOT 指标 + 438 计价探针 + 7 源黄金快照零差异校验
cargo run -p tcer-audit -- --list                            # 列出本机全部数据源项目
cargo run -p tcer-audit -- --source claude --project TCER --top 5 -v
cargo run -p tcer-audit -- --source all --project TCER --json audit-out.json
cargo run -p tcer-audit -- --ci --summary-json audit-summary.json
cargo run -p tcer-audit -- --all-projects --top 0 --strict-pricing -q  # 逐项目检查全部会话及 LOC
cargo run -p tcer-audit -- --coverage --source all           # 七源原始数据逐值普查 vs 登记表（未知项必须为 0）
```

先完成前端构建，再运行 Rust 测试，避免 Tauri 嵌入资源期间重写 `dist`。黄金快照以 UTC 复核，桌面保留本地时间。`--ci` 默认抽查且跳过 LOC，完整走查使用 `--all-projects --top 0 --strict-pricing`。普查中区分「无样本」与「通过」，核对 `has_samples`、`recovered_json` 与 `bad_json`。比较前后结果时固定输入，活跃 SQLite 库使用一致备份，另设 `TCER_CACHE_DIR` 隔离缓存。原始会话、私有路径、凭据及本机审计报告不得提交。

库入口：`tcer_core::audit::{audit_project, audit_ref, audit_many, summarize}` 与 `tcer_core::coverage::run_source_coverage`。检查项含：会话 Token 与原始文件独立重算一致、子代理折叠、LOC/`unseen_writes`、聚合 Token 求和、聚合综合效率分重算一致（`aggregate_score_recompute`；core 评分计算保留供 CSV/上传/服务端，GUI 不展示人为拟合评分）、`cost_usd` 逐模型加总、`abort_reasons` 求和 == `aborted_task_count`、`turn_stats_match_total`、`all_models_priced`。`paths::project_has_sessions` 统一判断空项目。

## 仓库结构

当前构建只使用 Cargo 和 pnpm 工作区。历史 Python 对照快照 `crates/tcer-audit/fixtures/python_parity_golden.json` 由审计程序编译时嵌入，须保留。清理时区分前端生成目录和根目录 `dist/` 中的本地包与报告。旧版界面截图和 Tkinter 实现说明可在 `v3.0.1` 标签查阅。

```
TCER/
├── Cargo.toml                 Rust 工作区根配置
├── crates/
│   ├── tcer-core/             核心遥测引擎（models / pricing / loc / metrics / metric_defs / readers / cross_source / analyze / transcript / insights / delete / termbase / weekly / html_report / audit / coverage / llm_* / typesafe_client / upload_client / updater）
│   │   └── config/            内置配置（model_pricing.json / composite_baselines.json）
│   ├── tcer-desktop/          Tauri v2 桌面宿主与类型化 IPC 命令桥接（生成二进制 `tcer`）
│   ├── tcer-server/           Axum + rusqlite 团队服务端、分层 Bootstrap 决策实验室与概念对齐（R1–R5）
│   └── tcer-audit/            闭环审计、七源覆盖守恒普查与黄金快照对账 CLI
├── web/
│   ├── packages/ui/           `@tcer/ui` 精密暗色观测台共享设计系统、6 组指标网格、SVG 图表与 Waddington 相图
│   └── apps/
│       ├── desktop/           `@tcer/desktop` 四区工作台（原生执行 / 编排流 / 项目聚合 / 取证转录 / 产物 / 周报）
│       └── server/            `@tcer/server-web` 团队效能看板、决策实验室与概念对齐 SPA
├── server/                    团队服务端配置示例（`.env.example`）与运维说明
└── doc/                       详细规格与历史经验文档（见下表）
```

| 文档 | 内容 |
|------|------|
| [doc/architecture.md](doc/architecture.md) | Rust + Tauri v2 + Axum 工作区架构、双平面模型、模块职责、缓存、官方命令删除 |
| [doc/data-format.md](doc/data-format.md) | 六大原生源 + T3 编排流 JSONL/SQLite/Protobuf 格式、去重、LOC 回放、子代理、版本基线 |
| [doc/metrics.md](doc/metrics.md) | 指标公式、逐模型计价、任务类型、算例 |
| [doc/style.md](doc/style.md) / [doc/gui-notes.md](doc/gui-notes.md) | Workbench 3.0 精密暗色观测台视觉规范 / 前端交互与实现约定 |
| [doc/llm-layer.md](doc/llm-layer.md) | LLM 解读、Waddington 相空间动力学、TypeSafe Jev 双引擎、术语库 |
| [doc/server.md](doc/server.md) / [doc/concept-alignment-server.md](doc/concept-alignment-server.md) | `tcer-server` 聚合口径 / 团队概念对齐红线 R1–R5 设计 |
| [doc/release-ops.md](doc/release-ops.md) | 发版说明铁律、检查更新、自更新、绿色便携配置存储 |

## 指标分类（6 组 · 以 `tcer_core::metric_defs::GROUPS` 为准）

扁平 6 组：G1 会话概况 · G2 Token 用量 · G3 缓存效率 · G4 代码产出与质量 · G5 成本分析 · G6 效率基准（TCER · 效率衰减比 · 基准参数）。**字体颜色语义**：白色（`#F3F4F6`）= 实测基准真值/纯数据（`basic`）；琥珀黄（`#EAB308`）= 含基准或拟合参数，仅作参考（`compound`）。公式与算例：[doc/metrics.md](doc/metrics.md)。

## 指标唯一真理源（SSOT）

`crates/tcer-core/src/metric_defs.rs` 是**所有指标定义、源能力支持矩阵与数值格式化的唯一真理源**，前端与 HTML 报告直接消费 Rust 预计算的 `display_values` / `raw_values` 与 `schema_bundle()`，严禁前端 JS 自行拼凑格式化逻辑：

- **会话/项目级**：`raw_value` / `format_value` / `display` / `report_values`；每个 `Metric` 带 `fmt`（`int`/`pct`/`float:N`/`money`/`text`）。
- **逐模型**：`MODEL_GROUPS` + `model_raw` / `model_display` / `model_tip`；模型对比大数用 K/M 紧凑显示。
- **源能力感知**：`is_supported` 标注「数据源根本不产生该字段」→ `display()` 返回「不适用」、`raw_value()` 返回 `None`；部分支持**不**标注，仍显示 `"-"`。
- **HTML 报告**：`crates/tcer-core/src/html_report.rs` 数值全走 `metric_defs::display`，与桌面网格逐字节一致。

## 工程规范

1. **禁止中间产物**：用完即删，不提交；保持 Cargo 工作区 0 warning、TypeScript 0 error。
2. **界面全中文**：桌面端与服务端前端完整自然中文，仅 `TCER` 保留英文缩写。
3. **纯离线与外发门禁**：桌面端默认零联网。两处 opt-in 例外：①团队上传（`upload_client`）；②LLM / TypeSafe Jev 语义解读（`llm_client` / `typesafe_client`），**每次外发必须经不可跳过的明文载荷确认框且由 Rust 校验 `confirmed == true`**。
4. **核心层改动必跑审计**：修改 `crates/tcer-core` 后必须通过 `cargo test --workspace` 与 `cargo run -p tcer-audit -- verify-golden`。
5. **单文件状态存储**：桌面端全部本地配置、隐藏会话、AI 文档库与 TypeSafe 缓存统一收纳于单文件 SQLite `~/.tcer/tcer.db`（`tcer_core::state_db`，`DELETE` 日志模式无 `-wal`/`-shm` 伴生文件），单文件 `.exe` 放桌面或任意目录均零文件污染；仅当显式设置 `TCER_PORTABLE=1` 或 `.exe` 同目录存在 `.tcer-portable` 标记文件时才写入 `.exe` 同目录，首次打开自动事务迁移历史 `tcer_*.json`。
6. **单一 `main` 分支**：发版前同步工作区 `Cargo.toml`、`Cargo.lock` 中四个 TCER 包、Tauri 配置、根目录及三个前端包的版本，更新本文件与 README。两份 `RELEASE_NOTES.md`（根目录和 `doc/`）保持相同且仅含本版。将 `vX.Y.Z` 标签指向已验证的发布提交，推送标签默认仅触发 Windows 桌面便携版构建并发布 Release（需要全平台或服务端时手动触发 `workflow_dispatch` 选择 `all`）。

## 关键不变量

编号沿用历史编号（`doc/` 各节标题「原 #N」可追溯）：

### 数据真实与完整性（第一优先）

**v3.0.1 回归重点**（与下列编号一并适用，详见 [格式基线](doc/data-format.md#version-baseline)）

- Codex 0.180.0 子线程保留首行会话头，仅在父指针和 `subagent_history_start_ordinal` 都存在时跳过继承区。只静态识别可还原的补丁，按调用编号核实执行结果，禁止运行会话中的脚本。
- Antigravity 多工作区入口保留在项目列表。项目聚合和周报对同一物理会话只计一次，优先按 `workspace_uris` 在选定范围内的声明顺序归属。
- T3 迁移 190 的独立搜索项和已完成压缩项分别计数，多文件差异按文件头和 hunk 切分。同一根线程按来源和原生线程编号合并强引用，对恢复执行产生的多个段只对账一次。缺失用量不参与成本分位数，部分计量标出下限。

1. **按 `message.id` 去重**：同一 API 响应拆多行携带 usage 只计一次；`tool_use` id 另行去重防 rewind 双计；`""` 视为无 id；零 usage 行释放 id 锁；`usage.estimated` 占位不计。Codex 对累计 `total_token_usage` 做差分；`cache_write` 是 `input` 的子集。OpenCode 多回合无 `step-finish` 时 peak 留 0。[data-format.md#dedup](doc/data-format.md#dedup)。
2. **LOC 不依赖 git、不读磁盘**：净增只来自会话内工具调用回放；首写假定 `old=0` 并 `unseen_writes++`，`originalFile` 到达回溯修正。产出 = 代码 ∪ 文本 ∪ 配置；Office 二进制排除。[data-format.md#loc](doc/data-format.md#loc)。
3. **逐模型计价**：`TokenUsage.per_model` 按 `message.model` 分桶；价表主价录当前实际生效价，多轨/促销价记 `_note`；四级匹配（精确→归一化→前缀→反向前缀），未匹配走 default 并提示。[metrics.md#pricing](doc/metrics.md#pricing)。
4. **过滤 `<synthetic>`**：伪 assistant 消息在 reader 层丢弃，不进 `models`/`per_model`。[data-format.md#synthetic](doc/data-format.md#synthetic)。
5. **子代理并入父会话**：Token/LOC 保留真实成本，不单独计 session；`cache` 键必须并入子代理文件签名。[data-format.md#subagents](doc/data-format.md#subagents)。
6. **时序分析**：`ToolOp(turn, tool, path)`；搜索后编辑比按 3 回合内就近匹配；`merge` 时 rebase turn。[metrics.md#temporal](doc/metrics.md#temporal)。
7. **任务类型**（core 保留）：3 大类各有 TTAF，`ntcer = TCER / ttaf` 供 CSV/上传/服务端分层对照使用。[metrics.md#task-type](doc/metrics.md#task-type)。
8. **返工率 = 自返工率**：只计本会话先写后又被自己删/替换的行。[metrics.md#rework](doc/metrics.md#rework)。
9. **综合效率分 v2**（core 保留，GUI 不展示）：保留在 `tcer_core::metrics` 供 CSV/上传/`tcer-server` 聚合重算。[metrics.md#score-v2](doc/metrics.md#score-v2)。
10. **自定义 Claude 配置目录**：父目录兄弟扫描识别（`.zclaude` 等），同 hash 跨根各成一卡。[data-format.md#claude-roots](doc/data-format.md#claude-roots)。
11. **任务类型与基准 SSOT**：只来自 `crates/tcer-core/config/composite_baselines.json`。[metrics.md#task-ssot](doc/metrics.md#task-ssot)。
13. **`high_churn` 合并**：子代理折叠/聚合用 `loc::merge_session_locs` 合并后重算。[metrics.md#high-churn](doc/metrics.md#high-churn)。
15. **「用户提问」口径 SSOT `tcer_core::user_input`**：注入/斜杠/中断/`!cmd`/T3 注入机器消息不是提问，`<system-reminder>`/IDE 上下文块剥除后剩余文字才是；只读主会话；带时间戳版本 `read_user_messages_timed` 供周报切区间。[data-format.md#user-msgs-lazy](doc/data-format.md#user-msgs-lazy)。
16. **缓存写 TTL 分档**：1h 缓存写子集按 `CACHE_1H_PREMIUM = 0.6` 加溢价。[metrics.md#cache-ttl](doc/metrics.md#cache-ttl)。
17. **深度信号**：`turn_duration` 是整轮墙钟，**不得**用于 `output_tps`；`totalCostUSD` 取会话内最大值。[data-format.md#signals](doc/data-format.md#signals)。
18. **逐回合时间线**：`TokenUsage.turn_stats`（`merge_many` 线性时间 rebase）；`output_tps` 仅 `{omp,pi}`；`est_output_tps`（门槛 输出≥200/耗时≥1s、Σ/Σ）支持 `{claude,codex,opencode,omp,pi}`。[data-format.md#turn-stats](doc/data-format.md#turn-stats)。
19. **F1 修正**：`toolUseResult.originalFile` 回溯修正首写行数，快路径与独立路径逐字节一致。[data-format.md#f1](doc/data-format.md#f1)。
20. **Codex 工具错误**：exit code 权威；无码只认显式失败前缀，禁止全文 `error` 子串匹配。[data-format.md#codex-errors](doc/data-format.md#codex-errors)。
23. **模型对比归因**：Token/成本/缓存按 `per_model` 精确统计；代码效率与质量/行为仅统计「单模型独立会话」（仅混用时 `mixed_only=true` 显示「不适用」）。[metrics.md#compare-models](doc/metrics.md#compare-models)。
26. **omp 格式**：`~/.omp/agent/sessions`；`snapshotsPruned` 的 edit 用 diff 回退；子代理在主文件同名子目录。[data-format.md#omp](doc/data-format.md#omp)。
27. **Codex 会话发现**：按线程 id 折叠只留最大文件；`.jsonl.zst` 由原生 `zstd` 透明流式解压；`sessions_for_project` 过滤已删文件。[data-format.md#codex-discovery](doc/data-format.md#codex-discovery)。
28. **`tool_variants`**：Skill/Agent 身份补录，仅 Claude 源。[data-format.md#tool-variants](doc/data-format.md#tool-variants)。
31. **Pi 格式**：`readers::pi` 复用 `omp` 解析层；reasoning 是 output 子集，不重复累加。[data-format.md#pi](doc/data-format.md#pi)。
32. **LOC 按结果裁决**：编辑类调用等 `tool_result` 且非 `is_error` 才回放。[data-format.md#loc-outcome](doc/data-format.md#loc-outcome)。
33. **数据源版本漂移基线与七源覆盖审计**：`tcer-audit --coverage --source all` 对七源（6 原生 + T3 编排流）做逐值普查，未知类型/字段立报。[data-format.md#version-baseline](doc/data-format.md#version-baseline)。
42. **Antigravity 数据源**：多根只读 SQLite（连接出块即关）+ 零外部依赖手写 Protobuf wire 解码；summaries 库与 `conversations/*.db` 并集发现；`invoke_subagent` 多指针折叠与 `killed=1` 废弃 worker 采集；`brain/<cid>` 与 `scratch/teamwork/<cid>` 由 `artifacts.rs` 索引。[data-format.md#antigravity](doc/data-format.md#antigravity)。
43. **洞察引擎 `tcer_core::insights`**：纯离线确定性规则产出亮点/拖累/成本预警与可复制 `CLAUDE.md` 规则片段。[metrics.md#insights](doc/metrics.md#insights)。
46. **编排流架构（T3 Code）与跨平面对账**：T3 Code 归属独立类别 `SourcePlane::OrchestrationFlow`；会话枚举仅含根线程，`delegate_task`/provider-native 子线程递归折叠且每后代只计一次；`turnTokenUsage.usageStatus` 严格区分 `complete` / `partial`（暴露下限徽标） / `unavailable`（显示「不适用」）；`otherUsage` 单列未归因 Token、绝不编入精确单价；`import:*` 副本跳过；LOC 按 unified-diff hunk 边界计数；跨源 strong `nativeThreadRef`（`cross_source.rs`）与本地 Claude/Antigravity/Codex 对账，项目聚合（`real_projects_scan`）同时输出原生平面物理总计（`native_totals`）、编排流覆盖与重叠账本（`orchestration`）和去重总计（`totals`），`divergent` 永不盲扣。[data-format.md](doc/data-format.md)。
47. **删除走官方命令（`tcer_core::delete`）**：四种模式（`official` / `physical` / `hidden` / `unsupported`）——Claude 项目级 `claude purge -y`（规范根 `~/.claude` 剥除 `CLAUDE_CONFIG_DIR`）、`codex delete --force <uuid>`、Antigravity CLI 根 `agy conversations clean --yes`；官方执行失败不回退直接删除；Windows `.cmd` 垫片安全引号包裹与不可传参检测；Antigravity 非 CLI 根如实提示无官方删除途径；TCER 级隐藏（`hidden_store.rs`）仅用于 T3 事件溯源库。[architecture.md#delete](doc/architecture.md#delete)。

### 性能、GUI、语义层与服务端

- Codex 每次项目分析复用一次线程索引，单文件缓存按各自签名失效。取消或过期请求不得写入残缺结果或覆盖当前导出状态。项目刷新保留阅读器快照，全局搜索与转录预览不得替换正在阅读的会话。
- T3 与 OpenCode 共用数据库的记录按来源和会话编号定位。时间范围按本地自然日计算并含当天。转录高亮依据可见行，密集图表保留全部数据点和原始编号，避免把长数组展开为函数参数。详见 [交互回归](doc/gui-notes.md) 与 [性能验证](doc/architecture.md#file-cache)。

12. **单次扫描与独立审计路径**：快路径单趟扫描（`rayon` 并行文件级回放 + `AtomicBool` 毫秒级协作取消），公开的 `aggregate_usage` / `session_loc_full` 保持不走缓存的独立实现供 `audit` 交叉验证。[architecture.md#single-scan](doc/architecture.md#single-scan)。
14. **磁盘持久化缓存 `tcer_core::cache`**：按路径、mtime、文件大小、子代理签名与配置 SHA-256 哈希做线程安全 LRU + 原子落盘。[architecture.md#file-cache](doc/architecture.md#file-cache)。
24. **Workbench 3.0 界面规范**：四区工作台（ActivityBar / ExplorerSidebar / MainStage / StatusBar），`tabular-nums` 等宽数字对齐，代码与 Diff 行号 `user-select: none` 复制不带行号，转录流采用 `@tanstack/react-virtual` 虚拟化。[style.md](doc/style.md) · [gui-notes.md](doc/gui-notes.md)。
29. **`tcer-server` 聚合口径**：`db::agg_metrics` 比率恒按「Σ分子 ÷ Σ分母」重算（杜绝 Simpson 悖论），聚合效率分由聚合三轴重算；决策实验室（`analysis.rs`）按「任务类型 × 会话规模 S/M/L」分层做固定种子 Bootstrap（`20260729`，1000 次重采样）。[server.md#aggregation](doc/server.md#aggregation)。
30. **发版、更新与单文件状态库**：`RELEASE_NOTES.md` 与 `doc/RELEASE_NOTES.md` 每次发版只保留本版本内容；`app_dirs::prefs_dir()` 默认指向 `~/.tcer/`（仅 `TCER_PREFS_DIR` / `TCER_PORTABLE=1` / `.tcer-portable` 覆盖），所有配置与 AI 文档库统一存于 `tcer.db`（首次打开自动迁移历史 `tcer_*.json` 与 `~/.claude/tcer_*.json`）。[release-ops.md#update-config](doc/release-ops.md#update-config)。
38. **LLM 与 Jev 语义层**：输出仅进解读层、永不污染指标/CSV；模型接口配置统一收口在全局「设置 → 模型接口」；每次外发必须通过前端 `OutboundConfirmModal` 与 Rust `confirmed == true` 双重门禁；周报总结与收敛分析统一走 SSE 流式（`llm_client::chat_stream_events` + `tcer://llm-progress` 实时推送思考/输出进度，不传人为 `max_tokens` 上限，收到 `[DONE]` 立即结束并容忍 `finish_reason` 后断流）；周报支持三项发送范围与三档内容详略（含并发转录 AI 进展回复与关键命令结果提取、后台预热与非阻塞流水线执行）；服务端术语匹配统一复用 `tcer_core::termbase::find_terms_in_text`。[llm-layer.md](doc/llm-layer.md)。
41. **服务端团队概念对齐（红线 R1–R5）**：仅处理 `semantic_consent=1` 实名会话，撤回即级联清除派生表；概念模块绝不 join 效率评分列（R1）；个人视图仅本人或显式被授权人可见（R2）；管理诊断强制 ≥5 人披露门槛（R3）；所有特权/授权访问写审计日志（R4）；11 条无环视正则 PII 脱敏与子代理转录硬隔离（R5）。[concept-alignment-server.md](doc/concept-alignment-server.md)。
