# 架构与工程规范

## 可选加速依赖（msgspec）

`tcer/core/json_fast.py` 是唯一集成点：bytes 输入走 msgspec C 解码（免 str 物化），str 走 stdlib；msgspec 未安装或解码失败均回退 stdlib json，**正确性语义不变**。devin 读取路径用 `cast(x as blob)` 直接从 SQLite 取 bytes（省 40% fetch 物化），88MB 真实会话扫描 0.34s → 0.22s（1.5×）。`_json_obj`/`_json_role_fast` 均 bytes/str 双模。CI 打包经 requirements.txt pin 版本带入；源码运行可选 `pip install -r requirements.txt` 提速。

## 源码模块

| 模块 | 职责 |
|------|------|
| `tcer/core/reader.py` | Claude JSONL 发现/解析、isMeta 过滤、head/tail 取样、时间戳归一化、message.usage 聚合 |
| `tcer/core/codex_reader.py` | Codex JSONL 发现/解析、cwd 项目分组、token_count 聚合、工具调用/运行环境/上下文/限流/补丁事件统计、apply_patch LOC |
| `tcer/core/opencode_reader.py` | OpenCode SQLite（仅 `opencode.db`）发现、project/session/message/part 读取、Token/工具/summary diff 聚合 |
| `tcer/core/omp_reader.py` | omp（Oh My Pi）`~/.omp/agent/sessions` JSONL 发现/解析、header cwd 分组、`message.usage` 单响应聚合、子代理 `<stem>/` 折叠、edit/write LOC |
| `tcer/core/pi_reader.py` | Pi（earendil-works/pi）`~/.pi/agent/sessions` 薄壳，复用 omp 解析层（`durationMs`、`provider`+`modelId`、`cacheWrite1h`/`reasoning`） |
| `tcer/core/antigravity_reader.py` | Antigravity（CLI / 桌面 App / IDE）`~/.gemini/antigravity-cli` + `antigravity` + `antigravity-ide` 会话发现/解析、新旧两套工具参数名 LOC |
| `tcer/core/paths.py` | 定位 `~/.claude`（含 `.zclaude` 等自定义 `CLAUDE_CONFIG_DIR` 兄弟目录自动识别）/ `~/.codex` / `~/.local/share/opencode` / `~/.omp` / `~/.pi` / `~/.gemini/antigravity-cli` + `antigravity` + `antigravity-ide` 根、项目哈希编解码、统一项目引用 |
| `tcer/core/loc.py` | git-free 代码量统计：session_loc（会话内工具调用回放，含 originalFile F1 修正；不读磁盘） |
| `tcer/core/metrics.py` | 全部公式：TCER/CHR/CPE/CAF/TTAF/NTCER/churn + 综合效率分 v2（`score_axes`/`efficiency_score`）+ 评级 + 逐模型成本 |
| `tcer/core/pricing.py` | 逐模型计价：从 `tcer/config/model_pricing.json`（当前 414 条，以文件 `_meta.model_count` 为准）解析 $/MTok |
| `tcer/core/models.py` | 数据类：TokenUsage / ModelUsage / TurnStat / ToolOp / SessionMeta / SessionReport |
| `tcer/core/analyze.py` | 编排层：Claude 独立路径（子代理折叠）+ 非 Claude 各源共享骨架 `_analyze_source_project` + `_SourceAdapter` 钩子（见下） |
| `tcer/core/parse_util.py` | 跨 reader 共享解析小工具（as_int / first_str） |
| `tcer/core/file_cache.py` | 进程级 mtime/size LRU 缓存（scan/usage/loc） |
| `tcer/core/format.py` | 纯值格式化器（千分位/百分比/时间戳/模型名） |
| `tcer/core/export.py` | JSON/CSV/Markdown 序列化 + 综合效率分排名数据 + 文本条形图（`_CSV_FIELDS`/`_CSV_EXCLUDED` 有漂移护栏测试） |
| `tcer/core/audit.py` | 闭环审计：`analyze` 结果对照原始会话文件重算（`python -m tcer.audit`） |
| `tcer/core/artifacts.py` | 全局产物索引：各源会话侧产物文件枚举（Antigravity `brain/<cid>`/`scratch/teamwork`、Claude `plans`/`file-history`），分类标注、子代理归根会话；纯展示不进指标 |
| `tcer/core/delete.py` | 会话/项目删除统一入口：官方命令优先（`claude purge` / `codex delete` / `agy conversations clean`），没有官方命令的才由 TCER 直接删除，没有官方途径的不删不隐藏、如实说明；仅 T3 / Devin 云端走 TCER 级隐藏（详见「会话删除」节） |
| `tcer/core/hidden_store.py` | TCER 级隐藏存储（prefs 目录落盘）：隐藏键集合/恢复/枚举，供 analyze 排除与全隐藏项目过滤 |
| `tcer/core/upload_client.py` / `upload_prefs.py` | 显式 opt-in 的上传（纯离线原则的例外之一，另有负责人） |
| `tcer/core/llm_client.py` / `llm_prefs.py` / `llm_prompts.py` | 显式 opt-in 的 LLM 语义解读（纯 urllib 调 OpenAI-compatible 端点；数据出境范围多选 metrics/dialog/tools；结果仅展示不参与指标计算；未配置零联网零入口） |
| `tcer/gui/` | Tkinter 图形界面（MVC 架构） |

### 非 Claude 源的 SourceAdapter

Codex / OpenCode / omp / Pi / Antigravity 共享 `analyze._analyze_source_project` 一条「逐会话 → 聚合」流水线；源差异收敛为 `_SourceAdapter` 的六个钩子：`resolve`（项目解析）、`sessions`（会话句柄枚举——Codex/omp/Pi 等为文件 Path，OpenCode 为 session id）、`read_meta`、`usage_of`、`loc_of`、`session_key`（可选 `subagents_of` 统计折叠子代理数，omp 用之）。file_cache 的失效 key 在钩子内构造（如 Codex / omp 必须并入子代理文件签名，否则子代理追写后折叠结果不失效）。**新增数据源 = 实现一个 adapter**。Claude 因子代理折叠与 cwd-keyed 扫描保持独立路径，但复用 `_mk_report` / `_MetricCtx` / LOC 聚合等共享件。

<a id="delete"></a>
### 会话删除（`core/delete.py`，2026-11；2026-12-21 改为官方命令优先）

**设计裁决（2026-12-21，取代 2026-11 的「尽量物理删除」）：官方命令优先；没有官方命令的才由 TCER 直接删除；删不了的如实说明——不隐藏、不过滤。** 各工具自己维护索引与镜像，绕过它直接删文件会留下不一致（实测：Antigravity 桌面 App 启动时用 proto 镜像重建会话目录库，删掉的行复活成孤儿行；`~/.claude.json` 的项目条目残留；Codex 的 state 库线程行悬空）。「项目」只是按工作目录分组的虚拟概念——删除项目 = 清空该项目全部会话记录，工作目录的代码文件绝不动。

| 源 | 模式 | 命令 / 范围 |
|----|------|-------------|
| claude 项目级 | `official` | `claude purge -y <工作目录>`（2.1.126 起；按会话记录里的 cwd 定位，每个工作目录一条）。**实测 2.1.353** 删：`projects/<hash>/` 整个目录（对话记录 + 自动记忆 `memory/` + 子会话目录）、`tasks/<sid>/`、`debug/<sid>.txt`、`file-history/<sid>/`、配置文件里的项目条目、`history.jsonl` 中该项目的输入行；**不动** `session-env/<sid>/`、`shell-snapshots/`、`backups/`；另写入 `state/deleted-transcripts/` 墓碑 |
| claude 单会话 | `physical` | 没有官方的单会话删除命令（`claude rm` 只移出后台列表）；官方文档允许直接删 application-data 路径。范围 = 官方 purge 对单个会话的部分：主 `<sid>.jsonl` + `<sid>/` 子会话目录 + `file-history/<sid>/` + `tasks/<sid>/` + `debug/<sid>.txt`；`memory/` 属于项目而非某个会话，不动 |
| codex | `official` | `codex delete <线程 uuid> --force`（0.140 起）：Codex 自己连带删 side chat / 派生子线程，并同步 state 库线程行、`session_index.jsonl` 与归档目录 |
| antigravity CLI 根 | `official` | `agy conversations clean --yes <id…>`（CLI 1.5.19 起；同一批量合并成一条命令）。该命令只管 `%USERPROFILE%\.gemini\antigravity-cli`——TCER 用 `ANTIGRAVITY_DIR` 等环境变量把根改到别处时，会话不算它管得到的。按官方规则**保留会话产物**（`brain/<id>/` 下的计划、总结）；其它数据根下的同名副本不代删，结果里如实提示 |
| antigravity 其余根 | `unsupported` | 桌面 App / IDE / T3 托管 / cc-switch 隔离根：没有官方删除途径（`language_server` 的 `DeleteConversation` 只能由 App 界面触发；T3 删线程不清理 provider 原生会话），直接删又会被应用重建目录库。**不删、不隐藏**：返回原因与可去的入口，会话照常显示 |
| omp / pi | `physical` | 官方删除入口只在 TUI（`omp -r` 选择器 / `/session delete`）；按同一范围直接删：主文件 + `<stem>/` 子代理目录 + `history.db` 的 `history` / `session_titles` / `session_recaps` 行（`history_fts` 由触发器同步） |
| opencode | `physical` | 没有命令行删除入口（`opencode uninstall` 明说不动会话数据）。单库行族：`session` 按 parent 链递归后代，`message`/`part`/`event`（`aggregate_id`）/`event_sequence`/`session_message`/`session_input`/`todo`/`session_share`/`session_context_epoch` 随 session_id 级联 |
| devin 本地 | `physical` | `sessions.db` 行族（sessions/message_nodes/tool_call_state/subagent_heads/live_row_times 等）+ **镜像转录副本联动删除**（`User/acp-messages/<hash>.db` + state.vscdb 索引键）——否则转录层去重失效，会话复活成「转录」卡 |
| devin 云端 | `hidden` | 数据在服务器，本地只是缓存（删了重新同步复活） |
| t3 | `hidden` | 事件溯源投影，物理删除会被事件流重建复活；`import:*` 副本本就不枚举 |

**官方命令的调用约定**（`_run_official`）：`subprocess.run` + 空 stdin + `CREATE_NO_WINDOW`（GUI 是 pythonw 进程，否则闪黑窗），输出按 UTF-8 解码、失败替换。可执行文件是 npm 的 `.cmd` / `.bat` 垫片时，命令行还会被 cmd.exe 再解析一遍（`& | < > ^ ( )` 是元字符，而 `subprocess` 只在参数含空格时加引号）：参数含元字符就改走 `_cmd_shim_command_line`（`cmd /d /s /c` + 逐参数加引号——实测路径里的 `&` 会把 `claude purge` 的项目路径截断，变成删另一个不存在的项目）；参数含 `%` / 引号 / 换行时引号也挡不住，**不执行**官方命令、回退直接删除并写明原因（`_official_unpassable`）。四种结局：

- **不存在**（未安装，或版本过旧没有该子命令——输出匹配 `_UNKNOWN_SUBCOMMAND`）→ 回退到 TCER 直接删除，结果 `backend="manual"`、`reason` 写明原因；Codex 线程 id 不是 UUID（`--force` 只接受 UUID）同样算没有可用的官方命令，措辞与「本机没装」分开（`official_unavailable_reason`）；
- **未命中**（agy 报 `conversation "…" not found`）→ 该身份回退直接删除；批量里只要有一个未找到 agy 就拒绝整条命令，所以剔除后对剩余身份重试一轮；
- **执行失败** → **不回退**（可能已部分删除，状态以官方输出为准），原样抛 `RuntimeError`；
- **命令本身抛异常**（起不来 / 卡到超时 / 命令行没法安全传给垫片）→ 同样不回退，如实记为失败。

**批量不丢结果**（Antigravity，`_delete_antigravity_official`）：按 `_AGY_BATCH`（200）分批，每批的结局（结果 / 回退 / 失败）分别带回——后一批失败只标那一批，前面已经删成功的不会从汇报里消失；同一个身份陪别人「未找到」重排最多 `_AGY_RETRIES`（3）次；官方命令起不来或超时，则把这一批和没跑到的一并记为失败并停下（同一个可执行文件，后面的批不会有别的结局）。失败标签超过 3 个时压缩成「前三个…等 N 个」。

**Codex 的失败分不开**（实测 0.179.0）：线程不在它的索引里、快照首行不是它认得的 `session_meta`、别的失败，回的都是同一句 `Error: failed to delete session`（退出码 1，什么都没删）。所以执行失败一律不回退，报错里写明「如果这个线程在 Codex 自己的会话列表里已经不存在，官方命令处理不了它；TCER 不会绕过 Codex 直接删它的文件」。

**`claude purge` 的三个坑**（都是端到端验收抓到的，单元测试发现不了）：

1. 它按「会话记录的 cwd → 编码成目录名」定位记录。目录名与 cwd 对不上时只删配置条目和输入历史，对话记录原样保留——所以 TCER 传的是会话 jsonl 里的 `cwd`，而不是从 hash 目录名反推。「没有该项目数据」的判定看输出（`_CLAUDE_PURGE_MISS`），不看退出码；未命中不算「已删除」，这组会话改为直接删除并写明原因。
2. **规范根不能设 `CLAUDE_CONFIG_DIR`**。设了之后 Claude Code 把配置文件当成 `<根>/.claude.json`：真正的 `~/.claude.json` 项目条目删不掉，还凭空多出一份配置。只有会话在自定义配置根（`.claude-proxy` 等）时才设——那正是该根下 Claude Code 自己的启动方式。
3. **「规范根」不能拿 `paths._claude_dir()` 判定**（2026-12-21 code review 抓到）：它跟着 TCER 自己的环境走——TCER 从 cc-switch 隔离终端启动（或变量是用户级的）时它是别的目录，`~/.claude` 被当成「自定义根」而被设上变量，正好踩坑 2。`_claude_purge_env` 改为与 `~/.claude` 比较：默认根的子进程**去掉**这个变量，自定义根**指向该根**，TCER 自己的变量正好指向该根时原样继承。

**两处读取层的配套约束**（都是端到端验收抓到的，细节见 [data-format.md](data-format.md)）：① Antigravity 只读连接出块即关——否则 TCER 自己占着会话库，官方 `agy conversations clean` 时好时坏地失败；② Codex / omp / Pi 的 `sessions_for_project` 过滤扫描后已被删掉的文件——否则界面删完会话、拿旧项目引用重新分析时弹「分析出错」。

**确认框与结果**：`deletion_mode` 给名义模式；`effective_modes`（项目批量时传 ref）给**实际会走**的路径——名义 `official` 但本机没有可用命令的算 `physical`，Claude 项目里能由 purge 处理的算 `official`。确认框里的数量必须与实际执行一致，并写明将执行的命令（`official_command` / `project_official_commands`：只做静态判断，不运行命令）。结果经非模态气泡呈现（`TcerGui._notify_deleted`）：状态栏消息会被紧随其后的项目扫描 / 分析回调覆盖成「发现 N 个项目」，靠它反馈删除结果用户看不到。`unsupported` 不进删除流程——单会话右键弹说明，项目的会话全部没有官方途径时同样只弹说明。

**复活防护仍是直接删除的正确性核心**：只删主存储而漏掉派生副本 / 事件表，会话会以另一形态重新出现。SQLite 删除统一走 `_connect_rw`（busy_timeout=10s 容忍应用占用）；残留清理失败进 `warnings` 呈现而非静默。隐藏侧（仅 T3 / Devin 云端）：`hidden_store` 落盘 prefs 目录，analyze 各路径经 `exclude_keys` 剔除隐藏会话（聚合 / 跨源对照 / 项目总览 / 上传全接线）；项目全部会话被隐藏时项目卡整卡隐藏（`_fully_hidden_projects`）；「已隐藏会话管理」可逐个恢复。枚举口径与读取侧一致（`session_identities` 复用各 reader 的 `sessions_for_project` / `discover_sessions`：子代理 / 快照不独立成条，随主会话级联）；项目批量删除把确认框当时枚举的身份原样交给执行，期间新增的会话不会被误删。

**验收口径**：`tests/test_delete.py` 的官方 CLI 全部打桩（`_which` 默认返回 `None`，任何用例都不会真的调用本机的 claude / codex / agy）。改动删除路径后，还要用完整 `TcerGui` + 隔离数据目录（改 `USERPROFILE` / `APPDATA`）+ **真实官方命令**做一次端到端验收，并前后比对真实数据指纹。验收脚本的要点（2026-12-21，每一条都踩过）：

- **每条官方命令执行前断言目标在隔离目录内**（purge 的项目路径、`CODEX_HOME`、agy 根、子进程的 `USERPROFILE`）。只改 `USERPROFILE` 不够——漏设 `CODEX_HOME` 时 `codex delete` 会直接打到真实的 `~/.codex` 上。
- 隔离目录别放系统 Temp（Codex 拒绝），`CODEX_HOME` 目录要**预先存在**（否则报 `failed to find Codex home`，看起来像「删除失败」）。
- Codex 的成功分支要用它认得的快照：首行是完整的 `session_meta`（字段形态照真实快照造）。线程 id / 路径 / 标题全部换成合成值——真实 id 即使在隔离库里也不该出现在命令行上。
- 本机 `claude` 是原生程序时，用一个把 `%*` 原样转发给它的自制 `.cmd` 垫片代替，才能覆盖「垫片 + 路径含 `&`（空格、括号）」；并做一个机制对照：同一项目用修复前的调用方式经垫片执行应当失败。
- 界面的启动扫描和删除后的重新分析都会读会话库，验收要在这之后删——连接占用和「旧项目引用」两个缺陷都是这样才暴露的。
- 对话框全部替换成记录（否则模态框把脚本挂住），看门狗线程要设 daemon 并在退出前取消。


## omp 支持

omp（[oh-my-pi](https://omp.sh)）会话按 `~/.omp/agent/sessions/<dir-encoded>/<ts>_<sessionId>.jsonl` 发现（`PI_CODING_AGENT_DIR` 重定位 agent 基目录、`PI_CONFIG_DIR` 重定位 `~/.omp` 根），按 header `cwd` 聚合为项目。GUI 默认统一展示 Claude/Codex/OpenCode/omp/Pi/Antigravity/Devin/T3 Code 八源混合。

omp 的权威日志是该 JSONL：一个有序 `SessionEntry` 事件流。Token 用量来自每条 assistant 消息的 `usage`（`{input,output,cacheRead,cacheWrite,totalTokens,cost:{total}}`，语义同 Anthropic）——一次 API 响应一个，无 Claude 多行重复，直接累加；`contextSnapshot.promptTokens` 作 peak_input；`duration`/`ttft` 回填逐回合时间线与 TTFT（含 p95 样本）。`model_change.model` 为 `"provider/modelId"`，`pricing.normalize` 经 `rsplit("/")` 剥前缀后按模型分桶。

LOC 只从可解析的 `write`/`edit`/`ast_edit` 计算，经与 Claude 相同的 `_LocAccumulator` 回放：`write` 取 `arguments.content`+`details.resolvedPath`（unseen_writes）；`edit` 取 `details.{oldText,newText,path}`（净增行差 + 自返工）；`snapshotsPruned` 的 edit 跳过。无编辑工具的会话 `net_loc=0`。

子代理折叠：omp 子代理会话存于主文件同名的 `<stem>/` 子目录，`_is_subagent_file` 识别后由 `aggregate_usage`/`_loc_scan`/`read_user_messages` 合并入父（真实成本保留，不单独计 session）；`_SourceAdapter.subagents_of` 钩子统计折叠数，file_cache key 并入子代理文件签名。
## GUI MVC 架构

```
tcer/gui/
├── __init__.py     # main() 入口
├── __main__.py     # python -m tcer.gui 兼容入口
├── app.py          # 控制器：状态/后台线程/事件装配
├── theme.py        # 颜色/字体/Style 常量（无 Tk 依赖）
├── platform.py     # 跨平台字体/文件管理器/滚轮（无 Tk 依赖）
├── metric_defs.py  # 指标元数据 SSOT（标签/单位/说明/格式/好坏方向/源支持,无 Tk 依赖）
├── widgets.py      # 通用组件：Tooltip/ScrollFrame/Card/MetricCell
├── views.py        # 面板：FilterBar/ProjectColumn/SessionColumn(含搜索)/MetricPanel/排名/模型对比
├── charts.py       # 图表：TrendChart(趋势/散点/仪表板/时段热力四模式)/选择器/悬浮提示
├── popups.py       # 弹窗：详情/工具/模型/成本/基准/记忆/雷达/上传等
├── popups_analysis.py  # 分析弹窗：会话对比/时间线/工具序列/项目总览（popups re-export）
├── transcript_view.py  # 会话记录阅读器（文档流 + 目录，自有后台加载）
├── artifacts_view.py   # 全局产物索引窗（core/artifacts 数据源，后台扫描 + 筛选）
└── html_report.py  # 自包含 HTML 报告渲染（项目级/会话级,无 Tk 依赖,可无头测试）
```

### 分层职责

| 层 | 模块 | 职责 |
|----|------|------|
| Model | tcer/core/* | 数据采集、公式、编排 |
| 格式/导出 | core/format.py + core/export.py | 值格式化、JSON/CSV/Markdown |
| 数据定义 | gui/metric_defs.py | 指标元数据（中文标签/单位/说明/分层） |
| 通用件 | gui/widgets.py | 可复用 Tk 组件 |
| 面板 | gui/views.py | 各面板、图表、弹窗 |
| 控制器 | gui/app.py | 状态、后台线程、事件 |

## 工程规范

1. **禁止新增中间产物**：截图、临时脚本、草稿 md 等用完即删，不提交。必要的经验/理解写入 AGENTS.md。
2. **GUI 全中文、代码用缩写**：界面显示完整中文（如「缓存命中率」而非「CHR」），仅 TCER 保留英文缩写。代码标识符可用缩写（chr/cpe/ntcer…）。
3. **运行方式**：`python -m tcer`（从仓库根目录，绿色免安装）。
4. **库层不动**：tcer/core/ 下模块有完整测试覆盖，改动需谨慎。GUI 改动集中在 tcer/gui/。
5. **纯离线**：不依赖任何版本管理工具（git 等）、不做任何联网操作。所有数据来自本地 `~/.claude/`、`~/.codex/`、`~/.local/share/opencode/`、`~/.omp/`、`~/.pi/`、`~/.gemini/antigravity-cli/` + `antigravity/` + `antigravity-ide/` 目录。

## Codex 支持

Codex 会话按 `~/.codex/sessions/YYYY/MM/DD/*.jsonl` 发现，并按 `session_meta.payload.cwd` 聚合为项目。GUI 默认统一展示 Claude / Codex / OpenCode 项目，同时提供来源切换器。

Codex v1 只读分析本地 JSONL，不读取 SQLite 日志库、不删除 Codex 会话。Token 来自 `event_msg.token_count.payload.info.last_token_usage`：`cached_input_tokens` 映射为缓存命中，缓存创建记为 0，`reasoning_output_tokens` 单独展示且为输出子集（不重复计费）。任务时长优先使用 `task_complete.duration_ms`，首字延迟来自 `time_to_first_token_ms`。`task_started` / `task_complete` 是**回合生命周期**事件，只更新 `task_count` / `completed_task_count`（任务完成率），**不得**写入 `tool_calls["Task"]`（那是 Claude 子代理工具）。用户消息默认只统计数量、图片数量，打开弹窗时再按需读取正文。

Codex 深度指标来自官方 Codex 本地 transcript 与 `openai/codex` 协议源码中已持久化的 JSONL 字段：`session_meta` 提供 CLI 版本、来源、模型供应商、git 分支/提交；`turn_context` 提供模型、审批策略、沙箱策略、协作模式、推理强度和上下文窗口；`token_count.rate_limits` 提供限流快照；`response_item` / `event_msg` 提供 Web 搜索、上下文压缩、补丁应用、工具失败、任务完成/中断等事件。所有字段均为可空提取：旧 Codex 记录或 Claude 会话缺失时显示 `-`。

LOC 只从可解析 `apply_patch` 计算（`function_call` 与 live `custom_tool_call.input` 均可）；按文件累计 `+/-` 行，并跟踪会话内自返工（本会话先加后删的行 → `rework_deleted`）。无 `apply_patch` 的会话 `net_loc=0`（已知零，不污染项目聚合 TCER）。`apply_patch` 映射为 Edit 时，`ToolOp.path` 取补丁体中首个 `*** Update/Add/Delete File:` 路径；窗口使用率用**峰值单轮输入** ÷ `model_context_window`。

## OpenCode 支持

OpenCode 当前本地数据目录按官方文档位于 `~/.local/share/opencode/`。TCER 优先以只读 SQLite URI 打开 `opencode*.db`，读取开源仓库 `session/sql.ts` 定义的 `project` / `session` / `message` / `part` 表。仅支持 SQLite。task 工具派生的子会话（`session.parent_id`）折叠进顶层父会话。

OpenCode 会话**优先按 `session.directory` 分组**（`project.worktree` 常为 `/` 的 global 项目会误合并无关目录）；展示路径取有效 cwd。Token 使用 `session.tokens_*` 汇总：OpenCode 把 `tokens_reasoning` 存在输出之外，reader **折入 `output_tokens`**（仍单独记 `reasoning_output_tokens`），使成本按输出价计推理、且 `reasoning_output_ratio` ∈ [0,1]。峰值输入来自 `part` 的 `step-finish.tokens`（input+cache），禁止用会话累计当峰值。模型使用 `session.model` 与 assistant message 中的 provider/model；用户消息正文从 user text part 按需读取。工具行为来自 `part`（live 嵌套 `state.input` + camelCase `filePath`/`oldString`/`newString`），映射到 TCER 通用工具名。

OpenCode LOC：有 `summary_additions/deletions/files` 时用 summary；**live 数据 summary 常为 0** 时回放 edit/write tool part（与 Claude Edit 同构）。仅无 summary 且无编辑工具的会话将 TCER / CPE / 综合效率分 显示为 `-`。会话删除见[「会话删除」](#delete)节：OpenCode 没有命令行删除入口，由 TCER 直接删库行族；Codex 走官方 `codex delete`。

## 关键设计决策

### LOC 的 git-free 设计

净增 LOC 来自会话自身文件改写工具调用，不依赖 git。历史方案曾用 `git log --numstat`，已废弃：git 净增只反映最终提交、受提交习惯影响、且时间窗归因不可靠。

首次 `Write` 假定 old=0 并计入 `unseen_writes`（F1 暴露）；当工具结果行携带 `toolUseResult.originalFile`（Claude）时按**会话数据**回溯修正真实原行数。产品边界：TCER **绝不读取用户的真实仓库/工作目录**——磁盘先验、tree_loc 全树扫描、git 校准均已按产品定位移除，全部计量只来自会话数据。Edit / `search_replace` 始终用 old/new 行差。

### 按 message.id 去重

一次 assistant API 响应常被拆成多行写入 JSONL（thinking / text / 每个 tool_use 各一行），每行重复携带 usage。必须按 message.id 只计一次，否则 token 成倍虚高（实测全局 55.9% 重复计数）。tool_use 块各自唯一，LOC 统计不受影响。

### 逐模型计价

TokenUsage.per_model 按 message.model 分桶，merge 自动合并。cost_usd 对每个分桶用各自价表算成本再相加，混用多模型的会话也精确。

### 自定义 Claude 配置目录的多根发现

`CLAUDE_CONFIG_DIR` 是 Claude Code 的启动期参数（如 `.zclaude`），不在 TCER 进程环境里，故 TCER 无法直接读它。改为**结构指纹发现**：`paths.claude_config_dirs()` 以规范目录为锚，扫描其父目录下所有含 `projects/<hash>/*.jsonl` 的兄弟目录，全部视为 Claude 根。`list_projects()` 跨根**独立成条**（同 hash 每根各一条，`ProjectRef.config_root` 标所属根），`discover_jsonl(hash, roots=[根])` 按根分会话——同项目跨多个配置目录各自独立、不再归并，自定义目录独有的项目也会出现（`roots=None` 默认跨根 union，兼容 CLI 裸 hash）。按 `(home, CLAUDE_CONFIG_DIR)` 进程级缓存避免重复扫描。测试把 `CLAUDE_CONFIG_DIR` 指到 tmp 时父目录即 tmp，天然不污染真实 home。

## 测试覆盖

测试覆盖 reader / codex_reader / opencode_reader / paths / metrics / pricing / loc / export / baselines / metric_defs / audit / analyze / html_report，另有三道护栏：`test_models_merge.py`（反射断言 `TokenUsage.merge` 覆盖全部字段）、`test_gui_smoke.py`（无头构建全部图表模式与弹窗，无显示环境自动 skip）、`test_export.py` 的 CSV 字段漂移断言。Codex fixture 覆盖 cwd 分组、标题读取、token 去重、缓存映射、工具失败、apply_patch（含 custom_tool_call）LOC 与 ToolOp 路径、运行环境、上下文窗口峰值、首字延迟、限流、Web 搜索、图片输入和补丁成功率；OpenCode fixture 覆盖 SQLite 项目发现（含 directory 分组）、session 元数据、Token/缓存/推理折入输出、step-finish 峰值、工具错误、用户消息、图片输入、summary 为空时 tool 回放 LOC 与 analyze 聚合。闭环审计见 `python -m tcer.audit`（`tcer/core/audit.py`）。

## 实现不变量详述（自 CLAUDE.md 迁移）

> 本节自 CLAUDE.md 迁移而来（2026-10 瘦身）：CLAUDE.md 只保留一行硬规则，完整细节、实测数据与历史缘由在此。条目前缀「原 #N」= 瘦身前 CLAUDE.md 的「关键注意事项」编号，可据此追溯。

<a id="single-scan"></a>
### 原 #12 Claude 单次扫描

- `reader.scan_session` 一趟 JSONL 同时产出 TokenUsage + SessionLoc；`analyze` 进程内按 path 缓存，避免 usage 与 LOC 双读。GUI `reanalyze` 用 `cancel_event` 协作取消上一次分析。

<a id="file-cache"></a>
### 原 #14 mtime 缓存

- `tcer.core.file_cache` 按 `(path, mtime_ns, size, variant)` 缓存 scan/usage/meta（LRU，上限 4096——512 时「全部项目总览」工作集（44 项目 ≈675 条）发生轮换，热态总览退化到近冷态 4.3s；2048 后 0.25s；2026-10 体检时 53 项目工作集已达 1779 条（87%），升到 4096。claude `read_session_meta` 与 omp 同样入缓存，返回共享引用勿改）。取消靠 `cancel_check` 在 factory 内抛异常实现，部分扫描天然不入缓存——因此 GUI 的可取消分析**同样走缓存**（勿再用 `cancel_check is None` 做缓存开关）。各源均已接入：Claude `scan_session`、Codex/omp/pi usage+loc、OpenCode usage+loc（SQLite 会话 key 到 db 文件，粗粒度）。Claude 日期过滤复用 cwd-keyed 扫描，同文件不再双扫。测试可用 `file_cache.clear()`。


<a id="perf-acceptance"></a>
### 性能优化记录与验收口径（2026-10）

- **验收口径**：数据真实第一、性能第二。改读取/聚合层前，对 `paths.list_project_refs("all")` 全部有会话项目跑 `analyze_project`，把每个 SessionReport 与 TokenUsage 全字段（含 per_model / turn_stats / tool_ops）递归序列化为黄金快照（浮点按 `repr`），含 LOC 与 no_loc 两种模式；改后逐字段 diff 必须完全一致。正在写入的活跃会话所在项目无法冻结（基线自跑两次也不同），从比对中排除，改用单测与对拍覆盖。
- **omp/pi 单遍解析**：`omp_reader.scan_file` 一次解码出 meta、usage、loc（file_cache key `("omp_scan", is_subagent)`），`scan_folded` 折叠子代理；analyze 的 omp/pi usage 与 loc 钩子共用 `("omp_folded"/"pi_folded", 子代理签名)` 一条缓存。实测 omp 冷态 6.0s → 3.8s。
- **`TokenUsage.merge`**：最大回合号用 `max(map(attrgetter))`；对方无 `tool_ops`/`turn_stats` 时跳过整段重基准。热态 merge 0.655s → 0.259s（cProfile 口径）。
- **`parse_timestamp_ms`**：字符串分支抽为 `lru_cache(131072)` 的 `_parse_ts_str`；含 `:` 的串直接走 RFC3339 路径（`int()`/`float()` 都不接受冒号，输出不变）。新旧实现对本机 386,274 个不同时间戳取值对拍 0 差异（`tests/test_perf_equivalence.py`）。
- **2026-11-05 冷态扫描优化（240 会话 / 25k 行合成语料，独立主机）**：冷态 1.07s → 0.84s（约 −22%），热态 0.17s 不变，黄金快照（#44 口径，全项目 SessionReport + TokenUsage 全字段，浮点按 repr）逐字段 diff 完全一致，`tcer.audit --ci` 对合成语料 6/6 项目 PASS。改动全是等价变换，不改数值：
  - `loc._is_code/_is_test_file/_is_doc_file`：纯函数加 `lru_cache(4096)`（同一文件一会话内反复编辑是常态）+ 正则预编译（`re.search(字符串)` 每次走 `_compile` 分发表；一次全量扫描约 6 万次调用）。`on_tool_use` 0.48s → 0.09s（cProfile 口径）。
  - `reader.iter_messages`：去掉每行 `line.strip()` 整行复制（`json.loads` 本就容忍首尾空白；空行走 `JSONDecodeError` 分支跳过，逐行一致）。
  - `reader._scan_session_uncached`：每行 `obj.get("type")` 只取一次（旧实现各分支重复近 6 次）；行时间戳只解析一次（timings 与时间窗口共用）；模型名只取一次（TurnStat 与 per_model 桶共用）。
  - `reader._add_usage_delta`：快路径先算 6 个增量，全为 0 时零分配返回（流式快照重发行的绝大多数情形），有增量时走同一条记账分支。
  - `reader._read_session_meta_uncached`：tail 行预过滤 `"ai-title"` 字面串才解析；大文件尾部 16 KiB 无 `b"ai-title"` 时跳过解码；头循环早停（全部元数据字段首个非空 wins 齐全且已有标题候选——回退标题或 head ai-title——时；head_title 是最后一个 ai-title wins，故早停后剩余头行仍走 `"ai-title"` 预过滤扫描，不能直接丢弃）；`_classify_user` 只对 user 行调用、已有任一标题时跳过。
  - `pricing.normalize`：早已是 `lru_cache`（与 `resolve`/`label` 同口径），本次只补文档说明，未改行为。
- **刻意不做（本次复核）**：json 解码仍是冷态下限（实测约占冷态 1/3，纯标准库无可替代）；项目级 ProjectAnalysis 缓存仍不做（键覆盖漏项即错数）；`user_input.classify_*` 未动（单文本快路径需复制整条判定树，收益约 0.02s 不值得冒口径漂移风险）。
- **`file_cache._sig`**：`Path.resolve()` → `normcase(abspath())`，省掉 Windows 每次开句柄（≈28µs × 5000 次）；代价是符号链接别名最多多缓存一份，正确性不受影响。
- **`metrics._is_code_search_tool`**：纯函数加 `lru_cache`（≈29 万次调用）。
- **刻意不做**：项目级 ProjectAnalysis 缓存（热态全量仅 0.64s，而键需覆盖全部参数、每个会话及子代理/旁路文件签名、价表与 composite_baselines 配置版本，漏项即错数）；Claude 解码层替换（`scan_once` 仅省 ≈5% 且要重现 Extra data 判定；字节流会改变 `errors="replace"` 语义）。
- **2026-11-17 Antigravity 父指针索引（运行期新 worker 折叠修复的配套性能验收）**：summaries 快照由进程级改为按库签名失效后，首版每次 `_parent_index` 都 `listdir` 全部根（一轮分析 ~570 次），热态 1.41s → 1.96s。改为键 = summaries 签名 + `conversations` 目录 mtime、父→子映射随索引缓存、blob 父指针兜底只读两类行（summaries 无该行、或有行但 par 空且带 worker 信号——research 子代理 par/depth 全空挂的形态，2026-11-24）、`subagent_dbs` 子树按 (索引 key, 父 cid) 记忆（跨根多副本仍逐次比 mtime），Antigravity 冷态 6.49/6.56s → 6.19/6.05s、热态 1.41/1.52s → 1.28/1.13s（old/new 交替各两次）。黄金快照：非 Antigravity 104 个稳定项目×模式逐字段 0 差异（排除 2 个活跃写入 Claude 项目）；Antigravity 按会话 id 展平比对，差异只有预期的 `meta.title`（改取客户端标题）与 `meta.cwd`（盘符大写），按 normcase 工作区汇总的 Token/LOC/成本完全守恒，项目 18 → 16（盘符大小写拆分合并）。
- **实测（53 项目 / 934 会话文件）**：冷态 11.38s → 9.2s，热态 0.79s → 0.64s；Claude 冷态的 json 解码与逐行解析是当前下限。
- **2026-12-05 Devin/Antigravity/T3 单遍扫描与跨源复用**：Devin 新增 `scan_db_session`、Antigravity 新增 `scan_usage_loc`，一次 SQLite/protobuf 解码同时产出 usage、LOC、用户消息；`analyze` 与 T3 cross-source reconciliation 共用同一 `file_cache` key，避免原生卡片扫一遍、T3 对账再扫一遍。`no_loc` 模式仍走 usage-only 快路径/缓存变体，不为被禁用的 LOC 回放买单。公开的 `aggregate_usage` / `session_loc_full` / `_loc_scan` 仍保留独立实现供 audit 对拍，不改成调快路径。Devin 快路径只对序列化前缀精确为 `{"message_id":"…","role":"…"`（或 role-first）的行信任 role；tool/system 大行不再构造 Python JSON 对象，任何空白/键序漂移都回退完整 `json.loads`。T3 的 direct usage、subagent 边、orchestration、segment file/user rows 与 schema probe 按 `(statev2.sqlite stat, WAL stat)` 缓存；返回共享引用禁止原地 mutate。wiki 项目组实测冷态 6.246s → 3.93–3.95s，热态 0.461s → 0.21–0.33s（T3 活跃写入会使 WAL 签名正确失效并回到冷扫描）；Devin 冷态 4.238s → 2.27–2.39s，Antigravity 1.062s → 0.76–0.83s，T3 热态 0.272s → 0.036s。黄金快照（wiki 项目组 devin/antigravity/t3 全 SessionReport + TokenUsage 字段递归序列化）除活跃 T3 root 的 `updated_at/ended_at/session_duration` 自然增长外逐字段 0 差异；Devin/Antigravity/T3 闭环 audit 与覆盖 audit 均 PASS。
- **2026-12-05 启动路径三板斧**（实测双击启动：窗口 11.4s 不可见 + 数据 ~12.5s → 窗口 ~0.3s 可见 / 项目列表 ~1.9s / 首数据 ~2.2s）：
  1. **发现层签名记忆化**：startup 主线程曾在 ``refresh_projects`` 里同步跑 167 refs × 8 源的 has_sessions/activity 两轮判定（11.4s 冻结）。Antigravity ``_workspace_sessions``（全根 summaries + blob 枚举，98 refs 反复重扫同一全局分组，~9.7s）与 Devin ``sessions_for_project``/``latest_activity_ms``（全库 + 逐转录计数/投票，~1.3s）都是磁盘状态的纯函数——现按「库文件(含wal) mtime/size + 目录逐文件清单」签名做进程级记忆化，与 file_cache 同一失效标准；任一 helper 命中瞬时 sqlite 错误时该轮降级结果**不缓存**（线程内单调错误计数，嵌套扫描天然安全）。**幽灵条目不是错误**：summaries 目录库残留行指向已删除 db（本机 316/813）属正常状态，若按失败置脏会让缓存永久失效。发现总耗 11.4s → 首轮 1.7s / 后续 0.4s。
  2. **发现异步化**：``refresh_projects`` 的 IO 三重奏（list_refs/has/activity）进后台线程，generation 门丢弃过期结果，窗口在 mainloop 启动后立即渲染而非等扫描完成。
  3. **扫描结果磁盘缓存层**（``core/file_cache.py``）：内存层是进程寿命，每次重启全冷。磁盘层以同一 ``(path sig, extra)`` 键持久化 pickle 载荷，跨重启命中（实测全新进程：claude TCER 0.94s→0.06s/150 全命中、agy wiki 0.11s、t3 0.27s）。护栏：**代码指纹入键**（全部 ``core/*.py`` + ``config/*.json`` 内容的 sha256——扫描结果是文件内容*与 reader 代码*的函数，任何 core 编辑整体冷失效，绝不跨版本喂旧值）；原子写（temp+os.replace）；损坏即 miss 并删除；audit 与测试经 ``set_disk_enabled(False)`` 旁路（不删除用户缓存），否则缓存键控本身的 bug 会被命中掩盖。**残余盲区**：Devin `sessions.db`/T3 `statev2.sqlite` 是全源共享库，活跃写入期整库签名常变、磁盘层对它们命中率≈0（0 hits 实测）——per-session 精确版本在现行 schema 下不存在（`last_activity_at` 秒级整数 + `tool_call_state` 原地 upsert），只能等上游给出可信版本列。
- **2026-12-05 项目聚合残余热点**：全量真实项目组实测 100 张源项目卡 / 67 个真实项目；冷扫描约 32.5s（Claude 12.4s、Antigravity 8.9s、Devin 5.8s、omp 4.5s），无写入热扫描可降到秒级以下，但 Devin/T3 活跃写入时实测仍约 7.7s。关键不是 GUI widget：Devin `sessions.db` 与 T3 `statev2.sqlite` 都是**全源共享库**，任何一个会话落盘都会改变库/WAL 签名，按正确性要求会让该源全部缓存失效；Devin wiki 37 个会话因此常贡献 2s+。不要把 `sessions.last_activity_at` 当 per-session 缓存版本——它只有秒级整数，且 `tool_call_state` 是状态表；在未拿到上游「每次内容变化必跨秒更新该列」的书面/代码级保证前，用它跳过扫描会产生同秒 stale 风险。后续若要继续降冷态，只能优先做无副作用的批量/单遍解析或证实上游版本字段，不能用时间/标题/长度猜。

<a id="source-adapter"></a>
### 原 #21 SourceAdapter

- 非 Claude 各源（Codex/OpenCode/omp/pi/antigravity）共用 `analyze._analyze_source_project` 骨架 + `_SourceAdapter` 钩子（resolve/sessions/read_meta/usage_of/loc_of/session_key），file_cache key 构造在钩子内（omp/Codex 必须并入子代理文件签名，否则子代理追写后折叠结果不失效）。新增数据源 = 写一个 adapter。共享小工具在 `core/parse_util`（as_int/first_str）。

<a id="coverage-audit"></a>
### 覆盖与守恒审计（`core/coverage.py`，2026-10-27）

闭环审计用同一套解析逻辑重算，只能证明自洽；格式漂移时解析器静默跳过、自洽检查照样全绿（agy 并行调用漏计 490 次即此类）。覆盖审计补这一块：直接 `json.loads` 原始行（不经 reader）普查每个维度的实际取值，逐项对照登记表——**已处理** / **已知忽略（必须写理由）** / **未知**；计价相关字段另有取值白名单（白名单外 = **取值异常**）。守恒检查：结果↔调用、有用量行↔message.id、快照输入只增、`iterations` 单项、子代理↔父会话、reader 工具调用数↔独立计数（warn 失败判 FAIL；进行中会话的未完成调用、请求↔回复差额等如实列为 info）。上游升级出现新类型/新字段 → 报告点名「未知」并给首见文件:行号，处理后登记入表、提升 `CLAUDE_CENSUS_VERSION`。反向测试 `tests/test_coverage.py` 逐类构造破损数据断言被抓到。

**普查范围有限（2026-12-21）**：各源只盯与指标相关的维度（见下），「未知 0」不等于格式没变——Claude 的顶层新键、Antigravity 步骤载荷的嵌套字段、T3 的新列与新 JSON 键都不在普查内（当日实测三源都有这类新增而审计全 PASS，逐条核实后均不影响计量）。所以某源版本前进（`version_within_census` 报提示）后，除重跑 `--coverage` 外另做一次**新旧分桶的结构对比**：按版本给每条记录分桶，对比两桶的键路径 / 值类型 / 低基数取值（protobuf 递归到字段号路径），再逐条确认 reader 消费的路径形态没变。分桶办法与各源结论记在 [data-format.md#version-baseline](data-format.md#version-baseline)。

**不扩大到全部顶层键 / 嵌套字段（2026-12-22 裁决）**：全量结构普查会把每一条纯界面 / 纯遥测的新增键都报成「未知」，上游每次发版都要来一轮登记；这类「未知」十有八九与计量无关，报得多了就会被当成例行公事跳过，真正带计量的新形态反而淹掉。所以分工固定为两步：`--coverage` 常跑，只盯指标相关维度（新类型、usage 键、工具名、状态取值——漏计与双计都从这里来）；版本前进时做一次新旧分桶的结构对比（一次性脚本，不进仓库），逐条确认新结构不带计量后把结论记进版本基线。

- **Antigravity**（2026-11-15，`antigravity_coverage` / `--source antigravity`，`--source all` 八源一起跑）：普查只用 wire 解码器 `_parse_proto_fields` + 固定字段路径，不经 reader 的解释逻辑。维度：会话库表 / 摘要库表 / step 类型 / 状态（132 单列）/ `gen_metadata` 字段号 / usage 字段号 / 原始工具名（映射表 + 已知透传表 + `mcp_*` 拆分规则判定，未登记工具报未知——写文件类新工具会漏计 LOC）。守恒：输出 = 思考 + 回复、提问正文不得是纯 UUID（防元数据误入回归）、reader 工具调用数 ↔ 独立计数（step 15 字段 20.7 ∪ 132 回显 5.4 按 call id）、压缩步骤带用量、有用量的生成带响应 id、子代理父库存在；版本取各根 `log/*.log` 的 language server 版本，对照 `ANTIGRAVITY_CENSUS_VERSIONS`（按端分别登记）。

- **Codex**（`codex_coverage`，2026-11）：普查 rollout JSONL 原始行的 `type` / `event_msg` / `item` / `role` / usage 字段；工具名经 `_codex_tool_status` 登记（映射命中=已处理、`mcp__`/透传=已知忽略、其余报未知——新写文件工具会漏计 LOC）。守恒：`total_token_usage` 单调（回退时走 `last` 兜底）、调用↔结果、reader 工具调用数↔独立计数、reader Token↔独立重放差分（input 净出 cached/cache_write 子集）、`session_meta` 在、子代理父线程在。
- **omp / Pi**（`omp_coverage` / `pi_coverage`，同族 JSONL 共用 `OMP_PI_REGISTRY`）：普查 `type` / `role` / assistant·user 块 / usage 键 / `stopReason` / 工具名（含 `mcp__` 前缀透传）。守恒：上游约定 `input+output+cacheRead+cacheWrite == totalTokens`（warn）、`reasoning ≤ output`（info——已知代理路由口径异常，计价维持 output 原值）、session 头在、子代理↔主文件、reader 工具调用数↔独立计数；辅助用量行（`model_usage` 等）登记为已知忽略（并入会破坏 `turn_stats_match_total` / `all_models_priced`）。
- **OpenCode**（`opencode_coverage`）：普查 `opencode.db` 的表清单 / 消息 `role` / `part.type` / session 与消息级 `tokens` 键；fts 附属表前缀已知忽略。守恒：调用↔结果、reader 工具调用数↔独立计数、**会话 tokens 列 == 消息 tokens 和**（仅当消息带 tokens——旧格式不带不算缺口）。
- **Devin**（`devin_coverage`，2026-11）：普查 `sessions.db` 的表 / `msg.role` / `metadata.metrics` 键 / `tool_call_state` 原始工具名与 status，另普查 `acp-messages` 转录的 `kind`/`sourceEventType`（噪声事件登记表外的新事件报未知）。守恒：**request_id 逐字段 max 去重重算 == reader 用量 + 提问数**（fail）、`tool_call_state` 行数 ↔ reader 工具调用数。
- **T3 Code**（`t3_coverage`，2026-12 复核）：普查 `statev2.sqlite` 表清单（v2 投影外的事件/索引/运行时表登记为已知忽略）/ `turn_items.type`·`status` / `turnTokenUsage.usageStatus` / `threads` provider 驱动与编排控制面工具。守恒：**complete+partial 回合的 turnTokenUsage 独立重算 == 该线程自身 reader 用量**（fail；子树折叠不在此比较，避免把递归聚合误报成不守恒）、工具项独立计数 ↔ reader；`import:*` 线程计入「已知忽略」并点名跳过数（防双计护栏）。版本锚点是 `effect_sql_migrations` 最大 migration_id（`_T3_CENSUS_MIGRATION`）：statev2 无版本列，`desktop-last-started-version` 只在桌面端启动时改写（实测停在 12-12 而迁移号已随 CLI/ACP 使用推进），不可靠；迁移号超过普查即提示重新做结构对比——表名普查看不到新列与新 JSON 键。分析层 `_SourceAdapter.orchestration_of` 额外把 `OrchestrationInfo`（provider handoff chain + 递归扁平化的执行单元 + nativeThreadRef/nativeTaskRef 身份引用）挂到根会话报告，供 GUI 编排树展示；`core/cross_source.py` 将 strong thread 引用对本地 Devin/Claude/Antigravity 存储做命中验证，并对每个 linked execution 做计量对账：`native_authoritative`（T3 未计量、原生唯一精确）、`consistent`（逐字段一致）、`native_detailed`（总量一致但 T3 缺缓存读拆分、原生成本更精确）、`native_covering`（原生逐字段覆盖 T3 段，T3 部分可扣、原生额外保留）、`native_missing`、`divergent`（禁止自动扣减）；`reconciliation_ledger` 汇总 duplicate/native-only/t3-only/conflict Token 账本；`dedupe_adjustments`/`subtract_usage` 只在「同执行体已证明且原生侧实际参与同一汇总」时生成首阶 token/cost 扣减。LOC 走独立精确匹配：`file_change` 经 `provider_turn_id → provider_thread_id → nativeThreadRef` 或直接 child thread 归因，整行 added/deleted 完全一致可扣；否则只扣 strong Write call id+路径+行数精确匹配的 T3 非空 diff，未知/其余不一致一律保留双份并暴露。用户消息只扣 exact-text+近时间戳回声；计数由 `task_execution_counts` 拆成任务数/执行体数，不再用单一会话数混账。

<a id="guard-tests"></a>
### 原 #22 护栏测试

- `tests/test_models_merge.py` 反射断言 `TokenUsage.merge` 覆盖全部字段（新增字段忘改 merge 会当场失败，容器/极值字段进 `_SPECIAL` 表）；`tests/test_gui_smoke.py` 无头构建全部图表模式与弹窗（无显示环境自动 skip）；`tests/test_export.py` 断言 `report_row_dict` 每个键必须归入 `_CSV_FIELDS` 或 `_CSV_EXCLUDED`。

<a id="test-harness"></a>
**GUI 冒烟的无头运行（`tests/conftest.py`，2026-12-21）**

冒烟测试要拿真实的窗口尺寸和映射状态，窗口必须真的映射；而映射出来的窗口会一个接一个弹到开发者屏幕上并抢走焦点，复制类用例还会覆盖系统剪贴板。「无头」在 Windows 上需要专门做：

- **不可见桌面**。不能靠 `withdraw` 藏窗口——Tk 撤回的窗口拿不到布局（首次布局按窗口当时的 1×1 把子控件全裁成 1 像素，之后也不重排）。做法是 pytest 作为主程序启动时（`pytest_configure`）把自己再起一份到一张不可见的桌面上（`CreateDesktopW` + `CreateProcessW(lpDesktop=…)`，Xvfb 在 Windows 上的等价物），继承标准句柄、转发退出码。窗口照常创建、布局、映射，Tk 看到的和真屏幕一样，但这张桌面上没有前台窗口（抢不到焦点），任务栏上也不显示。
- **三条踩坑**：①必须先挂起 pytest 的全局输出捕获再取标准句柄——pytest 是先启动捕获、再加载 conftest 的，否则子进程的输出全写进父进程的临时捕获文件而没人吐出来（退出码对、屏幕上空空如也）；②桌面句柄必须持到子进程退出，`CreateProcess` 之后立刻关闭的话子进程一启动就在加载 DLL 时报「初始化例程失败」；③子进程要放进「随父进程销毁」的 Job，父进程被强杀时不会留下没人管的测试继续占 CPU。
- **开关**：IDE / 调试器在进程内驱动 pytest 时保持原样（它们靠进程内插件回报结果）；`TCER_TESTS_VISIBLE=1` 主动关闭；`TCER_TEST_PRIORITY=below|idle` 让测试以低优先级运行（后台跑长测试时不抢手头工作的 CPU）。pytest **嵌在别的程序里**运行时（脚本调 `pytest.main()`，或 `python -c` 里转调 `runpy.run_module('pytest')`）换不了进程，机制不生效——这种形态下 `sys.modules['__main__']` 是外层程序，conftest 认不出 pytest 是主程序；要降优先级就用 `TCER_TEST_PRIORITY`，别再包一层启动。
- **剪贴板隔离**：`clipboard_clear / append / get` 换成进程内实现，语义不变（未写入时 `clipboard_get` 同样抛 `TclError`）。
- **Tk 对象只在主线程析构**：`Variable` / `Image`（含 PIL 的 ImageTk）的 `__del__` 要调用 Tcl，只能在主线程做。它们成了循环垃圾后由**碰巧触发垃圾回收的那个线程**析构——GUI 的后台线程触发时就得跨线程等主线程，轻则留下「main thread is not in main loop」的不可回收异常告警，重则与主线程互等（后台线程持着 `typesafe_client` 的锁等主线程处理 Tcl 事件，主线程等着那把锁）。测试期间给它们保留强引用到会话结束。写测试时也别让主线程和后台线程同时进同一段会抢锁的代码（`test_llm_timeline_button_and_interpret` 曾因此互等约 3 分钟，整套测试时而 36 秒、时而 3 分半）。
- **护栏**：`tests/test_harness.py` 断言「进程确实在隐藏桌面上」「剪贴板确实是进程内实现」——这两条的失败方式都是悄悄退回旧行为（窗口重新弹出来、剪贴板又被覆盖），跑测试的人从结果里看不出来。守卫用例只在「有意关闭」时跳过（非 Windows / `TCER_TESTS_VISIBLE=1` / IDE 驱动）；pytest 嵌在别的程序里运行时窗口一定显示在桌面上，**直接报错**并提示改用 `python -m pytest`。（教训：2026-12-21 用 `python -c` 转调 runpy 跑全量，守卫用例当时是静默跳过，三次全量的窗口都弹在了用户桌面上，事后才从 skip 原因里看出来。）

## metric_defs SSOT 详述（原 CLAUDE.md「指标唯一真理源」节）

<a id="metric-defs-ssot"></a>

- `tcer/gui/metric_defs.py` 是**所有指标展示的唯一真理源**——名称 / 提示 / 单位 / 格式 / 好坏方向 / 取值，4 个页签（指标分类 / 排名 / 趋势 / 模型对比）与全部 popups（雷达等）都从这里取，禁止各处再自管：
- **会话/项目级**：`raw_value(report, key)`（图表用数值）、`format_value(key, native)`（显示串）、`display(report, key)`、`report_values(report)`。每个 `Metric` 带 `fmt` 规格（`int`/`pct`/`float:N`/`money`/`text`）。
- **逐模型**：`MODEL_GROUPS` + `model_raw` / `model_display` / `model_tip`，同义指标转调 `format_value` 与会话级逐字节一致；
  - **例外**：模型对比是 N 列并排，Token 数等大数量级用 K/M 紧凑显示（布局需要），比率/百分比仍与网格一致。
- **综合效率分构成**：`SCORE_AXES`（三正交轴名称/说明，排名页得分构成面板消费）。
- **评级体系**：`core/metrics.SCORE_TIER_BANDS`（名称+阈值，best→worst，来自 config `score_tiers`）是评级的唯一源；`tier()`、排名分布条、趋势评分带都从它派生。
- **源能力感知**：`metric_defs._SOURCE_SUPPORT` 标注「数据源根本不产生该字段」的指标（如 Claude 无独立推理 token、Codex 无缓存写入、上下文窗口/TTFT/限流为 Codex 独有）。`display()` 返回「不适用」、`raw_value()` 返回 None，网格/图表/HTML 报告自动继承；「不适用」与「-」一样参与空单元格折叠，但颜色置灰。部分支持（如 OpenCode 多回合 peak 留 0）**不**标注，仍显示 "-"。
- **HTML 报告**：`gui/html_report.py`（无 Tk 依赖，可无头测试）渲染项目级/会话级自包含单文件 HTML，数值全部走 `metric_defs.display`，与网格逐字节一致；GUI 导出菜单含项目/会话两组入口。图表组件在 `gui/charts.py`（趋势/散点/仪表板/时段热力图，从 views 拆出，views re-export 保持旧 import 路径）。
- **综合效率分轴分解**（旧 AGENTS）：`SCORE_AXES`（产出效率/成本/质量三正交轴，名称/公式/白话 tip），键与 `export.score_decompose` 对齐。
- **计价匹配示例补充**（旧 AGENTS）：mode 后缀剥离如 `claude-opus-4-6-thinking`→`claude-opus-4-6-20260206`。

## 历史与教训（工程）

- **缓存上限要按工作集定**：file_cache 先后从 512 升到 2048 再到 4096——全部项目总览的工作集（44 项目≈675 条 → 53 项目≈1779 条）超限后 LRU 顺序全扫是最坏情形，几乎全 miss（热态 0.25s 退化到 4.3s）。改动前先实测工作集条数。
- **取消靠异常、缓存要照常走**：`cancel_check` 在 factory 内抛异常，部分扫描天然不入缓存；不要再用 `cancel_check is None` 做缓存开关。
- **file_cache key 必须并入旁路文件签名**：子代理文件等被折叠的文件追写后，父会话结果必须失效。
- **新增字段忘改 merge 会静默丢数**：`TokenUsage.merge` 反射护栏测试、`report_row_dict` ↔ `_CSV_FIELDS/_CSV_EXCLUDED` 护栏、GUI 无头冒烟三道护栏是用事故换来的，别绕过。
- **性能次于数据真实**：任何缓存、头读、降采样优化都不得改变数值结果；用 `python -m tcer.audit` 逐字节对账验证。
