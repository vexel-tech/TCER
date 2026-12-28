# 数据格式与获取方式（双平面架构：六大原生执行源 + T3 编排流）

> **v3.0 数据源边界（2026-12）**：客户端数据源划分为**原生执行平面**（`claude` / `codex` / `opencode` / `omp` / `pi` / `antigravity`，由 `crates/tcer-core/src/readers/` 解析）与**编排流平面**（`t3`，控制平面多执行器投影 + `cross_source.rs` 双向对账）。**Devin 客户端数据源已移除**（历史笔记保留备查，`swe-*` 计价与服务端历史上传展示保留）。

## 本地文件路径

Claude Code 将所有会话数据存储在 `~/.claude/` 目录下（Windows: `%USERPROFILE%\.claude\`）：

```
~/.claude/
├── sessions/<pid>.json              # 进程级 session 元数据
├── projects/<project-hash>/<sessionId>.jsonl   # ★ 核心：完整对话数据
├── projects/<project-hash>/<sessionId>/         # session 子目录
│   └── subagents/                   # subagent 对话数据
├── history.jsonl                    # 全局 prompt 历史
├── settings.json                    # 用户设置
├── plans/<slug>.md                  # 计划文档（产物索引；归属经 jsonl attachment.planFilePath 反查）
└── file-history/<sessionId>/<hash>@vN   # 文件变更历史（产物索引标「历史备份」）
```

**project-hash** 格式：将项目路径中的 `\`、`/`、`.`、`:` 替换为 `-`，例如 `c:\GitHub\TCER` → `c--GitHub-TCER`。

### 自定义配置目录（`.zclaude` 等）

启动 Claude Code 时传 `CLAUDE_CONFIG_DIR=%USERPROFILE%\.zclaude` 会让它改用 `.zclaude`（结构同 `.claude`）存数据，常用于不污染 `.claude`。该环境变量只在 Claude 进程内，TCER 读不到，因此 TCER 用**结构指纹**自动发现：以规范目录（`CLAUDE_CONFIG_DIR` 或 `~/.claude`）为锚，扫描其父目录下所有含 `projects/<hash>/*.jsonl` 的兄弟目录，全部当作 Claude 根。`list_projects()` 跨所有根查找，**同一项目 hash 在多个配置目录里各成一条**（`discover_jsonl(hash, roots=[根])` 按根分会话，不再跨根归并；`roots=None` 默认跨根 union 兼容 CLI）；只存在于自定义目录的项目也会出现。无需任何手动配置。

## Session 元数据（`sessions/<pid>.json`）

```json
{
  "pid": 3452,
  "sessionId": "199bfa09-b516-499e-b25f-6c52729bdc83",
  "cwd": "c:\\GitHub\\TCER",
  "startedAt": 1781779083553,
  "version": "2.1.181",
  "kind": "interactive",
  "entrypoint": "claude-vscode"
}
```

## 对话数据格式（`projects/<hash>/<sessionId>.jsonl`）

JSONL 格式，每行一个 JSON 对象。实测（cc 2.1.x）顶层 `type` 全景：

| type | 说明 | TCER 解析 |
|------|------|----------|
| `user` | 用户消息 / 工具结果行 | ✅ 消息计数、`is_error`、行级 `toolUseResult`（见下） |
| `assistant` | 助手回复（★含 token 用量） | ✅ usage 按 `message.id` 去重、tool_use/thinking 块、逐回合 `turn_stats` |
| `system` | 8 种子类型（见下表） | ✅ 部分子类型 |
| `ai-title` | 自动生成的 session 标题 | ✅ 取最新（tail 优先） |
| `last-prompt` / `mode` / `permission-mode` | 输入回显 / 模式切换 | ❌ |
| `attachment` | 17 种子类型（todo_reminder / plan_mode / edited_text_file…） | ❌ |
| `queue-operation` | 用户在 AI 运行时排队输入 | ❌（`iter_messages` 跳过） |
| `file-history-delta` / `file-history-snapshot` | Claude 自带文件版本历史 | ❌ |

### `type:"system"` 子类型（TCER 解析 3 种）

| subtype | 载荷 | TCER 用途 |
|---|---|---|
| `turn_duration` | `durationMs`, `messageCount` | ✅ **真实回合耗时**（不含用户暂停）→ 回填 `turn_stats`（稀疏，非每回合都有） |
| `api_error` | `error.status`(429=限流), `retryAttempt` | ✅ 429 → 限流命中 |
| `compact_boundary` | `compactMetadata.{trigger,preTokens}` | ✅ 压缩次数 |
| cost-state 行 | `totalCostUSD`（自报会话累计成本，含子代理；取会话内最大值，勿取末条、勿求和；`hasUnknownModelCost=true` 或 0 时留空） | ✅ → `reported_cost_usd` / `cost_vs_reported` |
| `stop_hook_summary` / `model_refusal_fallback` / `away_summary` / `local_command` / `informational` | hook 耗时/模型降级/… | ❌ 未解析 |

### 工具结果行的 `toolUseResult`（user 行的顶层兄弟字段）

| 字段 | TCER 用途 |
|---|---|
| `originalFile` | ✅ Write 前的真实原文 → **F1 修正**（`note_write_original` 回溯重算覆写增删） |
| `userModified` | ✅ AI 写完后被人手动改过 → 「人工修正」采纳信号 |
| `structuredPatch` | ✅ Claude 自算 diff 的 +/- 行 → `patch_diff_added/deleted`，回放 LOC 的独立交叉校验 |
| `filePath` / `stdout` / `stderr` / `interrupted` / `oldTodos` / `newTodos` 等 | 部分未解析 |

## Token 用量字段

每条 `assistant` 消息的 `message.usage` 字段：

```json
{
  "input_tokens": 2,
  "cache_creation_input_tokens": 43447,
  "cache_read_input_tokens": 0,
  "output_tokens": 1021,
  "cache_creation": {"ephemeral_5m_input_tokens": 0, "ephemeral_1h_input_tokens": 43447},
  "server_tool_use": {"web_search_requests": 0, "web_fetch_requests": 0}
}
```

- `input_tokens` — 非缓存输入 token（$3.00/MTok）
- `cache_creation_input_tokens` — 写入缓存（5m 档 $3.75/MTok）
- `cache_creation.ephemeral_1h_input_tokens` — ★1h TTL 子集，单价 2×input（=5m 的 1.6 倍），TCER 按 `CACHE_1H_PREMIUM` 加溢价计价——实测大部分缓存写走 1h 档，漏掉会系统性低估成本
- `cache_read_input_tokens` — 从缓存读取（$0.30/MTok）
- `output_tokens` — 输出（$15.00/MTok）
- `server_tool_use` — Claude 侧网页搜索/抓取次数（TCER 计入网页搜索指标）

行级元数据（每条 user/assistant 行都携带）：`version`（CLI 版本）、`gitBranch`、`effort`（推理强度）、`permissionMode` → TCER 填入 SessionMeta 对应字段。

## LOC 不依赖 git

净增代码来自会话内文件改写工具调用（Write/Edit/MultiEdit/NotebookEdit），逐条回放统计增删。

- **零外部依赖**：不需要 git，任何文件夹都能算
- **按会话精确归因**：不再有「提交落在时间窗间隙」的误差
- **忠实反映生成量**：计入多次重写/实验，通常大于最终进 git 的净增

代码库累计行数由 `tree_loc` 扫描工作目录得到（跳过 .git/node_modules/__pycache__ 等）。

### F1 风险（Write 覆写已有文件）与 originalFile 修正

`session_loc` 对每个会话从空的 `file_lines={}` 开始。Write 首次遇到某文件时先假设原大小为 0（并记入 `pending_f1`）；随后若工具结果行带 `toolUseResult.originalFile`（Write 前真实原文），`note_write_original` 回溯修正：覆写 → 按 `new−orig` 重算增删并撤销 `unseen_writes`；确认新文件 → 只撤销计数。**只有 originalFile 缺失的 Write 才残留 F1 暴露**，`unseen_writes` 是残留暴露面的上界。Edit 只看 delta，不受影响。

## 子代理处理

子代理（subagent）会话并入其父会话：Token 与 LOC 计入父会话（保留真实成本），不单独计为一个 session。文件位于 `<sessionId>/subagents/agent-*.jsonl`。

## 时间戳格式

JSONL 中时间戳可能是三种格式：
- 毫秒整数（>1e12）
- 秒整数
- RFC3339 字符串

`reader.parse_timestamp_ms` 自动归一化为毫秒。

## 工具调用统计

`reader.aggregate_usage` 从 assistant 消息的 `content` 中提取 `tool_use` 块，按 `message.id` 去重后统计每种工具的调用次数。`server_tool_use`（Claude 服务端工具）同口径计数；rewind 重发按 `(块类型, tool id)` 去重——第三方代理曾把同一 `call_*` id 同时用于 `server_tool_use` 与畸形 `tool_use`，跨块类型不能互相吞掉。2.1.318+ 的第三方代理数据还出现 Anthropic MCP 原生块：`mcp_tool_use` 是真实工具调用，规范化为 `mcp__<server_name>__<name>`；`mcp_tool_result` 写在 assistant 行内，显式 `is_error:true` 计入工具错误。同渠道另有无 `is_error` 键的 assistant 内 `tool_result`，因缺少可靠失败裁决仍只用于守恒配对、不猜错误。

---

## Codex 数据格式（OpenAI Codex CLI / Desktop）

Codex 把会话持久化在 `~/.codex/sessions/`（`CODEX_HOME` 可覆盖），按日期递归分目录，文件名 `rollout-<ISO时间>-<sessionId>.jsonl`：

```
~/.codex/sessions/<YYYY>/<MM>/<DD>/rollout-<ts>-<sessionId>.jsonl   # ★权威会话日志
~/.codex/sessions/session_index.jsonl                              # 会话 id→标题索引（实测常 stale，仅取标题）
```

每行一个事件 `{"timestamp", "type", "payload"}`。顶层 `type`：`session_meta`（头）/ `turn_context`（模型/窗口/审批策略）/ `response_item`（模型输出项：message / reasoning / function_call / custom_tool_call / *_output）/ `event_msg`（运行时事件：user_message / task_started / task_complete / turn_aborted / token_count / patch_apply_end / …）。

### resume 去重

Codex `resume` 复用同一 `session_id` 写**新 rollout 文件并重放整段历史**（`rollout-<新ts>-<同uuid>.jsonl`）——一个逻辑会话 = 多个累积快照，最新为超集。`list_project_refs` 按 `session_id` 折叠，每组只留 `mtime+size` 最大者（`_dedupe_by_session_id`）。**去重键用 `payload.id`（线程 id）而非 `session_id`**：新版 `session_id` 是根线程 id，子代理线程与父共享它；新版文件名为 `rollout-<ts>-<thread>_<rollout>.jsonl`，仅取线程段。7 天以上的冷 rollout 会被原地压成 `*.jsonl.zst`，reader 同时发现并经标准库 `compression.zstd` 读取（该模块 Python 3.14+ 才有，3.11–3.13 静默跳过压缩会话）。**子代理折叠**：子代理线程是独立 rollout，`session_meta` 带 `parent_thread_id` 或 `source={"subagent":{...}}`，父文件存在时折叠进最顶层父会话（子代理 user_msgs/图片清零），父文件缺失的孤儿仍独立。**只去重不求和**（累积快照求和会重复计 token）。项目列表只读第 1 行 `session_meta` 头取 `cwd`/`session_id`（`_session_head_meta`，不扫全文件）。

### Token 用量（`event_msg` / `token_count`）

`payload.info` 内含 `last_token_usage` 与 `total_token_usage`（`input_tokens`/`cached_input_tokens`/`output_tokens`/`reasoning_output_tokens`）。Codex 会**重复投递相同的 `last_token_usage`**（实测虚增 1.5–2.5%），故对单调递增的 `total_token_usage` **做差分**累加，`last` 仅作无 total 时回退；差分为负（total 重置）时退 `last` 并重新基准。新版另有 `cache_write_input_tokens`，与 `cached_input_tokens` 一样是 `input_tokens` 的**子集**，故非缓存输入 = `input_tokens − cached_input_tokens − cache_write_input_tokens`（旧数据无该字段读 0）。`rate_limits.{primary,secondary}.used_percent` → 配额峰值；`task_complete.{duration_ms,time_to_first_token_ms}` → 会话时长 / TTFT。

### 工具映射与错误归因

`function_call` / `custom_tool_call` 的 `name` 经 `_CODEX_NAME_MAP` 映射：`apply_patch`→Edit、`shell_command`/`write_stdin`→Bash、`update_plan`→TodoWrite、`view_image`→Read。`shell_command`/`exec_command` 再按命令首 token 细分 Grep/Glob/Read/Bash（`rg`/`grep`/`select-string`→Grep，`find`/`ls`/`rg --files`→Glob，`cat`/`get-content`/`sed`→Read）。工具错误：`*_output.output` 内 `Process exited with code N` / `Exit code: N` 权威判错；无退出码时只认显式失败前缀（`execution error` / `error:` / `failed:` / traceback），禁止全文 `error` 子串匹配（误报）。

### LOC

从 `apply_patch` 的 `*** Begin Patch` 补丁体回放（`_patch_file_deltas`），经与 Claude 相同的自返工口径累加（本会话先写后删的行计 `rework_deleted`）。`apply_patch` 无 `file_path` 参数——路径取自补丁体的 `*** Update/Add/Delete File:` 头。

### ★ Codex Desktop cli 0.146+ 格式变更（v1.0.19 适配）

新版 Codex Desktop（实测 `cli_version: 0.146.0-alpha`，`originator: "Codex Desktop"`）改了两处结构，旧解析会导致该来源会话「代码产出与质量」指标**全为 0**（Token 侧不受影响）：

1. **文件编辑挪位**：不再记为 `response_item` 的 `apply_patch` 调用，改为**只出现在** `event_msg` / `patch_apply_end.changes`：

   ```json
   {"type":"event_msg","payload":{"type":"patch_apply_end","success":true,
     "changes":{
       "D:\\...\\test.gd": {"type":"update","unified_diff":"@@ -321,3 +321,3 @@\n-old\n+new\n"},
       "D:\\...\\new.gd":  {"type":"add","content":"line1\nline2\n"},
       "D:\\...\\old.gd":  {"type":"delete","content":"x\ny\n"}}}}
   ```

   TCER `_loc_scan` 改**双来源**：`update`→`unified_diff` 的 +/- 行、`add`/`delete`→`content` 全行（`_patch_apply_end_deltas`）。旧 rollout 同时带 `apply_patch` response_item 与 `patch_apply_end` 结果事件，**优先 response_item，仅当无可解析 apply_patch 时才回退 `patch_apply_end`**，避免双计；`success:false` 的 patch 跳过。

2. **工具调用套 JS 壳**：所有工具改走 `custom_tool_call name="exec"`，真实命令埋在 `input` 的 JS 源里：

   ```
   const r = await tools.shell_command({command:"rg -n \\"性格|标签\" .\\project"}); text(r)
   ```

   `_classify_tool` 识别 `exec` 后用正则（`_EXEC_SHELL_RE`，容忍 `command` 键无引号）抽出内层命令，再走共享的 `_classify_shell_command`（Grep/Glob/Read/Edit/Bash）。提取只做常规反转义（`\"`/`\\`/`\n`），**不用 `unicode_escape`**——否则中文命令体会 mojibake。

> alpha 版格式可能未定稿；双格式兼容 + 回退对当前过渡是稳的，若 Codex 后续再改结构仍需重新适配。

---

## OpenCode 数据格式

OpenCode 把会话持久化在 `~/.local/share/opencode/opencode.db`（SQLite，TCER 以只读 URI 打开），读 `project` / `session` / `message` / `part` 表；**仅支持 SQLite**。2026-11 本机库新增 `event`/`event_sequence`（事件溯源底账，投影已计量，不能再双计）、账号/凭据/权限/分享/迁移表、以及 `project_directory`/`workspace`/`todo`/`session_input` 等元数据表；均不含独立 token/LOC 权威字段，登记为已知忽略。新 part `step-start` 只带快照 hash，无 token/工具参数，忽略；计量仍以 `step-finish`/session 列为准。

- **子会话折叠**：task 工具派生的子会话带 `session.parent_id`，`sessions_for_project` 只返回顶层，`aggregate_usage`/`_loc_scan` 递归折叠子会话（真实成本保留，不单独计 session），`subagent_ids` 供 `n_subagents`。
- **Token**：按逐 assistant 消息 `modelID` 的 `tokens` 分桶，余量记会话主模型；`tokens_reasoning` 折入输出。峰值输入只取 `step-finish` 快照，多回合无快照时留 0。
- **LOC**：只回放 `state.status == "completed"` 的工具（无 `state` 的旧形状放行）。`edit` 优先用 `state.metadata.filediff.{additions,deletions}`（消除 replaceAll 少计）；`apply_patch` 读 `metadata.files[{filePath,type,additions,deletions}]`，缺失时回退解析 `patchText`（`type=add` 视为确认新文件）；`write` 的 `metadata.exists === false` 撤销 `unseen_writes`。

## Antigravity 数据格式（CLI / 桌面 App / IDE）

会话存于 `~/.gemini/antigravity-cli`（CLI）、`~/.gemini/antigravity`（桌面 App 2.0）、`~/.gemini/antigravity-ide`（IDE），三者同一 SQLite+protobuf 结构；另认 `~/.config/antigravity`（ccusage 对齐，未实测）与 T3 embedded ACP 根 `~/.t3/userdata/providers/antigravity/<hash>/antigravity-acp`（T3 驱动 Antigravity 的原生权威计量；2026-12 实测 strong nativeThreadRef 全部落在此处）。`~/.gemini/antigravity-backup/` 不扫（备份副本会重复计数）。Remote Agents / AI Studio 网页版云端无本地文件、明确不支持。发现 = summaries 库 + 直接 glob `conversations/*.db` 取并集按 conversation_id 去重（summaries 不可靠：CLI 与 GUI 混用时关 GUI 的 Language Server 会把子集刷回库、抹掉 CLI 行）。工具参数名新旧两套都认：新版 `write_file{Path,Content}` / `edit_file{Path,Target,Replacement}` / `read_file{Path}`，旧版 `TargetFile` / `CodeContent`（只认旧名会让 LOC 全丢）；`call_mcp_tool{ServerName,ToolName}` 记为 `mcp__<server>__<tool>`。回合键（turn_stats / tool_ops / turn_net_locs）与其余各源一致从 0 起。

**会话产物目录**（产物索引 `core/artifacts.py` 收录，纯展示不进指标）：`<root>/brain/<conversation_id>/` 按会话归档 agent 写出的计划/调研报告/文档（子代理写**父会话**的 brain 目录），`.user_uploaded/` 为用户上传、`.system_generated/` 为内部运行数据（转录 chunks/step 载荷/截图素材，索引按二级目录聚合成单行标 internal/media）、`scratch/` 为子代理工作稿；`<root>/scratch/teamwork/<conversation_id>/` 是 Swarm 派发材料（BRIEFING/DISPATCH/handoff 等）。产物均经会话内 `write_file` 落盘——已计入 LOC，索引只列文件不解析内容。

### 子代理折叠（2026-11 启用）

`invoke_subagent {Prompt}` 一次派发多个子代理（各落一个独立 `conversations/<uuid>.db`：无 step 14 用户输入、标题/预览空），`manage_subagents {Action,ConversationIds}`（list/kill）与 `schedule {TimerCondition:<子会话id>}` 参数可交叉印证；`manage_subagents`/`schedule` 照 `manage_task` 先例保持原名透传、`invoke_subagent` 映射 Task。父子关系取 summaries 库的 `parent_conversation_id`（2026-10 基线时本机全空、2026-11 起桌面 App 根已有数据：`agent_name` ∈ `self`（并行子代理）/`research`（研究子代理）/具名 worker（Swarm 编排，如 `parser`/`verifier`/`monitor`），`nesting_depth`=1；CLI 根仍全空）。折叠语义同原 #5：列表只出父会话、`aggregate_usage`/`session_loc_full` 把 `subagent_dbs` 返回的全部后代（含嵌套）逐个折叠进父、每个只计一次（Token/LOC 保留真实成本，user 信号在解析层按 is_sub 跳过——实测子会话 step 14 为空，防御上游日后写入派发 prompt）、`n_subagents` 开放；父 db 缺失的孤儿仍独立成卡。父指针 = summaries `parent_conversation_id` ∪ summaries `conversation_parents` 表 ∪ 子会话 db 自带指针（`trajectory_metadata_blob` 字段 5 直父 → 字段 6 根会话 → `parent_references` 行字段 6，首个非自身者胜；2026-11-17 普查列与字段 5 逐条一致 120/120）。**2026-11-24 漂移实测**：`research` 子代理 127 例中 118 例 summaries 行 par 列与 `nesting_depth` 全空挂，blob 亦无字段 5、只靠字段 6 指根会话（同一父会话分步派发的 research 群）；另有 2 例（7920d6a9/c5ec8dc9）blob 字段 6 误写自身、真父只落在 `parent_references`/`conversation_parents`（后者行可不存在于 `conversation_summaries`）；`status.132=1` 为结果未决瞬态（活跃会话先 1 后转 3，并入 `_BACKGROUND_STATUS` 不计错误不回放）、step 15 `status=6` 为异步派发瞬态（载荷含子会话派发记录）；`finish`（research 回执）/`update_focus`/`update_steps`/`run_workflow` 新工具均非写文件类、原名透传。summaries 快照（`_SUMMARIES_INFO`：父指针/worker 名/killed 集/标题/depth>0 集一次读出）按库 + `-wal` 的 `(mtime_ns,size)` 签名失效，全根父指针索引 `_parent_index_full`（含父→子映射）按 summaries 签名 + `conversations` 目录 mtime 失效、blob 兜底读两类行（summaries 无该行、或有行但 par 空且带 worker 信号 agent_name/killed/depth>0——主会话无信号不读），`subagent_dbs` 子树按索引版本记忆（性能见 architecture.md#perf-acceptance）——2026-11-17 前为进程级快照，TCER 运行期间派生的 Swarm worker 全部独立成「(无标题)」卡（用户截图），已修。会话标题取 summaries `title`（客户端显示的 LLM 生成会话名；本机 App 顶层 15/15 有值、CLI 3/41、子会话全空），空则回退首条提问。工作区盘符统一大写并按 normcase 分组（App 写 `file:///c%3A/`、CLI 写 `file:///C:/`，曾拆成两个同名项目）；file_cache key 并入子 db `(mtime_ns,size)` 签名（父 mtime 不随子会话写入变化）。

**killed worker 与具名 worker（2026-11）**：summaries 的 `killed=1` 表示协调者移除了该子代理（官方 Swarm 语义：移除永久、产出丢弃）——其已消耗的 Token 是纯浪费，`killed_subagent_count` 折叠子树求和后随父会话卡展示（实测 13 worker 的 Swarm 会话 5 个被 kill）；`agent_name` 非空的具名 worker 收进 `subagent_names`（「子代理」指标括号内列出，≤5 全列）。列按 PRAGMA 实际存在降级（老 schema 无这两列照常折叠）。summaries 其余本机全空的列（`battle_id`/`winning_conversation_id`/`group_id`/`not_fully_idle`）暂不采集，语义未明不动。斜杠命令无 chip 盲区：`/swarm <prompt>` 等命令以 `/<cmd> <prompt>` 纯文本落在 step 14 的 field 19.2，`is_slash_command` 行首判定直接覆盖；`</GRILL_ME>` 类 XML 注入块是系统指令不是用户命令（原 #15 剥除口径）。官方模型矩阵另见价表 `_note`：Antigravity 内部实验桶（`gemini-4-argon-trial/-s/-e`、`gemini-3.8-flash-control/exp-a`）由四级匹配的归一化/前缀规则落到主 SKU，Boost 三层的 DeepCoder/DeepInvestigator/Sentinel 是代理角色名不是计费名（不出现在 gen_metadata 的 model 字段），无需收录。

## omp 数据格式（Oh My Pi / omp）

omp（[oh-my-pi](https://omp.sh)）把会话持久化在 `~/.omp/agent/sessions/`（`PI_CODING_AGENT_DIR` 重定位 agent 基目录、`PI_CONFIG_DIR` 重定位 `~/.omp` 根），按**目录编码的工作目录**分目录：

```
~/.omp/agent/sessions/<dir-encoded>/<ts>_<sessionId>.jsonl   # ★权威会话日志
~/.omp/agent/sessions/<dir-encoded>/<ts>_<sessionId>/        # 子代理会话（同 stem 子目录）
  *.jsonl
~/.omp/agent/blobs/<sha256>      # 大字符串/图片外部化（未解析）
~/.omp/agent/sessions/<dir-encoded>/<ts>/changes.jsonl   # 文件变更 journal（change/call/commit），不是会话转录，发现与覆盖审计均排除
```

`<dir-encoded>`：cwd 在 home 内 → `-<相对>`；在 temp 内 → `-tmp-<相对>`；其他 → `--<绝对>--`（`/ \ :` 替换为 `-`）。

### 会话 JSONL

每行一个 `SessionEntry`（首行是定宽 `type:"title"` 标题槽，解析时跳过）：

| type | 说明 | 关键字段 |
|---|---|---|
| `session` | 头（每文件一个） | `id` / `cwd` / `title` / `timestamp`(ISO-8601 字符串) / `version` |
| `model_change` | 活动模型 | `model`（`"provider/modelId"`，计价剥前缀） |
| `thinking_level_change` | 推理强度 | `thinkingLevel`（如 `high`）→ `reasoning_effort`；末个非空值胜出 |
| `message` | 回合流 | `message.role` ∈ `user`/`assistant`/`toolResult` |
| `compaction` | 上下文压缩 | → `compaction_count` / `compaction_turns` |
| `mode_change` | 模式切换 | `plan` → 计划模式；18.x 后实测 `mode` 可位于顶层（`data` 只带 `planFilePath`），顶层优先、兼容 `data.mode` |
| `custom` / `custom_message` 等 | 忽略 | — |

### Token 用量（`message.usage`，仅 assistant）

每条 assistant 消息携带**一个** `usage`（一次 API 响应一个，无 Claude 多行重复），直接累加：

```json
"usage": { "input": 100, "output": 20, "cacheRead": 40, "cacheWrite": 10,
           "totalTokens": 170, "cost": { "total": 0.01 } }
"contextSnapshot": { "promptTokens": 1500 }   // 单回合全量输入 → peak_input
"duration": 900, "ttft": 200                   // 回填 turn_stats.duration_ms / time_to_first_token_ms(+ttft_ms_samples)
```

- 语义同 Anthropic：`input` 不含缓存，`cacheRead`/`cacheWrite` 分列上报；无独立 reasoning token（并入输出）。
- 全零 usage 的 assistant 计入 `empty_usage_skipped`，不虚增回合数。
- `cost.total` 累加为 `reported_cost_usd`。
- `stopReason == "error"` 且 `errorMessage` 含 429 / too many requests → 限流命中。
- `stopReason == "aborted"`（用户中断 / 运行中止）计入 `aborted_task_count`，`errorMessage`（如「Interrupted by user」）作 `abort_reasons` 键——语义同 Codex 的 `turn_aborted`。

### 内容块与工具结果

assistant `content`：`thinking`（`thinking`/`thinkingSignature`）/ `text`（`text`）/ `toolCall`（`{id,name,arguments}`）。
user `content` 里的 `{type:"image", mimeType, data}`（内联 base64 图片）计入 `image_count`（图片输入指标，同 Codex/OpenCode 口径）。
`toolResult` 消息：`{toolCallId,toolName,content,details,isError,timestamp}`；`isError=true` → `tool_errors` + `tool_errors_by_tool`。

### 工具映射

| omp 工具 | TCER 分类 |
|---|---|
| `read` / `write` / `edit`·`ast_edit` | Read / Write / Edit |
| `grep`·`search` / `glob`·`find` / `bash`·`eval`·`ssh` | Grep / Glob / Bash |
| `todo` / `task` / `web_search` / `ask` | TodoWrite / Task / WebSearch / AskUserQuestion |

19.x 部分会话内嵌 Claude 风格工具名（`Read`/`Write`/`Edit`/`Bash`/`Agent`/`AskUserQuestion`/`EnterPlanMode` 等），参数也用 Claude schema；这些原名即规范名。`advise`/`hub`/`yield`/`wait`/`browser`/`editor_query` 是 omp advisor、后台 job 或编排控制面工具，非写文件类，原名计入工具画像。`toolCallId` 不再可假设全局唯一：实测同一 id 会在不同父消息下复用于不同调用，覆盖审计按出现次数（而非 id 集合）核对调用/结果配平。

### LOC

`write` 取 `arguments.content` + `details.resolvedPath`（首写 `unseen_writes++`）；`edit`/`ast_edit` 优先取 `details.{oldText,newText,path}`，缺失时依次回退 `arguments.edits[{oldText,newText}]`、`perFileResults[*].diff`、`details.diff`（`+N|text` / `-N|text` 行号前缀 diff）重建新旧文本，经同一 `_LocAccumulator`（净增行差 + 自返工）。Claude 风格大写 `Write`/`Edit` 没有 details 快照：`Write` 取 `file_path/content`，`Edit` 取 `file_path/old_string/new_string`；仍只在 toolResult 非 `isError` 时回放，`replace_all` 少计沿用已知边界。`details.snapshotsPruned`（无 oldText/newText）的 edit 跳过。无编辑工具的会话 `net_loc=0`。

### 子代理折叠

omp 子代理会话存于主文件同名的 `<stem>/` 子目录，`_is_subagent_file` 识别后由 `aggregate_usage`/`_loc_scan` 合并入父（真实成本保留，不单独计 session）；子代理派发 prompt 不计入 `user_msgs`，`read_user_messages` 只读主会话。


## Pi 数据格式（earendil-works/pi 上游）

Pi（[earendil-works/pi](https://github.com/earendil-works/pi) 的 `pi-coding-agent`，bin 名 `pi`）是 omp 的**上游原生**（omp 是其 fork）。会话格式与 omp 同族，TCER 的 `pi_reader` 直接复用 `omp_reader` 的全部解析逻辑，仅以下差异：

- **目录**：`~/.pi/agent/sessions/`（仅 `PI_CODING_AGENT_DIR` 重定位 agent 基目录；**无 `PI_CONFIG_DIR`**，默认根固定 `~/.pi`）。
- `model_change` 用 `provider` + `modelId` 两个字段（omp 为单个 `model`），reader 两种都读。
- **无定宽 `type:"title"` 标题槽** —— 首行直接是 `type:"session"` 头。
- assistant 消息**无** omp-fork 加的 `contextSnapshot` / `ttft` → `peak_input` 留 0、TTFT 不可用；逐响应耗时字段为 `durationMs`（omp 为 `duration`），因此 Pi 支持 latency / `output_tps` / `est_output_tps`。
- usage 多两个字段：

```json
"usage": { "input": 100, "output": 20, "cacheRead": 40, "cacheWrite": 10,
           "cacheWrite1h": 4, "reasoning": 8,
           "totalTokens": 170, "cost": { "total": 0.01 } }
```

  `cacheWrite1h`（1h 缓存写子集，按 `CACHE_1H_PREMIUM` 溢价计价）+ `reasoning`（推理 token，填 `reasoning_output_tokens`）。按上游 `types.ts`，`output` 已含 `reasoning`，reader 只填比率字段、不再加进 `output_tokens`（已闭环）。

`SessionEntry` 行类型、工具映射、LOC 回放、子代理折叠均与 omp 一致（同 schema），详见上节。能力映射（`metric_defs._SOURCE_SUPPORT`）：pi 支持 reasoning / cache / web_search，**不支持** ttft / ttft_p95（数据无此字段）。

## Devin 数据格式（CLI + 桌面，本地 + 云端）

Devin 三层存储，全部只读打开：

- **计量层 `%APPDATA%/devin/cli/sessions.db`**（`DEVIN_SESSIONS_DIR` 排他重定位；Unix 回退 `~/.local/share/devin`、`~/.config/devin`、legacy `cognition`）：`sessions`（`working_directory`→项目分组、`created_at` **unix 秒**、`hidden=1` 剔除）、`message_nodes`（消息森林，`chat_message` JSON）、`tool_call_state`（ACP ToolCall+Update）、`subagent_heads`（子代理链头折叠进父）。
- **索引层 `User/globalStorage/state.vscdb`**：`ItemTable` 的 `windsurf.acp.messageStore.session.acp/` 前缀 key → `{"uuid": <acp库hash>}`。`devin-cli/<名>` 是本地转录，`devin-cloud/...` 是云端会话。
- **转录层 `User/acp-messages/<hash>.db`**：`messages(kind,payload)` + `meta`。**无 token 计量**——转录会话用量一律「不适用」。

要点：

- **去重**：同一响应拆成多个 assistant node、metrics 按 `request_id` 重复携带 → 按 request_id 逐字段取 max 合并（流式快照取最新，同 Claude `message.id` 铁律）。工具按 `toolCallId` / `tool_call_state` 行去重。
- **Token**：`metadata.metrics` 六字段 `input/output/cache_read/cache_creation/context_input_tokens`（context_input→peak）+ `ttft_ms`/`total_time_ms`/`tokens_per_sec`/`tpot_ms`（逐响应耗时 → output_tps/est/逐回合时间线）；`generation_model` → per_model。
- **提问**：`metadata.is_user_input=true` 且 `telemetry.source=="user"`（排除 `subagent_task` 派发）。
- **工具**：`inferenceToolName` → `_DEVIN_TOOL_MAP` 规范名；`sidekick` 是子代理交接，归 `Task`；update `status` ≠ completed → 工具错误。
- **LOC**：本地 update `content[].diff` 带**全文件** `oldText/newText`→Write+`note_write_original` / Edit；云端 `_meta["cognition.ai/fileUpdates"]` 给 `lines_added/lines_removed`→合成 Edit。只回放成功调用。
- **转录项目身份**：本地取 `call._meta["cognition.ai/cwd"]` 多数票；云端取 `cognition.ai/repoName` 或 `info.configOptions` 仓库值（容器 cwd `/home/ubuntu` **不是**项目身份）；无 repo 的云端会话归「Devin 云端会话」桶。
- **云端标记**：`devin-cloud` 前缀 → 会话标题前缀「云端」、`thread_source="cloud"`。
- **噪声过滤**：`sourceEventType` ∈ acu/context_growth/rules_injected/permission 等进度事件跳过；2026-11 新增 `pr_comment`/`git_comment_on_pr`/`pr_merge_conflict`/测试模式与录屏生命周期事件同属状态展示，非工具调用。`multi_edit_result`/`mcp_tool_call`/`computer_use`/`git_commit`/`git_push` 等映射为工具。
- **子代理**：`subagent_heads` 链头在同一 message_nodes 森林内，天然折叠进父会话。

## T3 Code 数据格式（`~/.t3/userdata/statev2.sqlite`）

T3 Code 是元编排器（驱动 `acpRegistry_devin`/`antigravity`/`claudeAgent`/`codex` 等 provider），数据是事件溯源投影（`T3_STATE_DB` 重定位）。表：`projection_projects`（`workspace_root`→项目）→ `orchestration_v2_projection_threads`（`modelSelection.model`、`providerInstanceId`、`deleted_at` 剔除）→ `provider_turns`（回合）+ `turn_items`（回合项）+ `provider_sessions` + `subagents`（`child_thread_id` 折叠）。

要点：

- **编排任务 vs 执行单元**（2026-12-04 复核）：`delegate_task` 子线程会作为独立 `thread` 行落库，但它们不是顶层会话。`sessions_for_project` 只返回根线程；判定边取 `orchestration_v2_projection_subagents.child_thread_id` ∪ 子线程 `payload_json.lineage.relationshipToParent=="subagent"`（`fork` 不算子代理）。Token/LOC 从根线程**递归**折叠全部后代，带环保护且每个 child 只计一次；`subagents_of` 统计后代执行单元数。旧实现的扁平枚举会让父折叠一次、子又独立成卡一次，项目 Token/LOC 双计。
- **Token「有则计、无则不适用」**：`provider_turns.payload_json.turnTokenUsage` 带显式 `usageStatus`——`complete` 正常累计；`partial` 的已含计数有效但完整回合未知，累计并记 `partial_usage_turns`（展示层必须暴露“不完整”）；`unavailable` 记 `empty_usage_skipped`，绝不编数。`inputTokens` **含** `cachedInputTokens`/`cacheCreationTokens` 子集 → 净输入=总量−两缓存；`reasoningTokens`→reasoning_output_tokens。
- **逐回合模型归因**：`turnTokenUsage.models` 单元素是该回合真实模型；缺失才回退 provider_turn/线程模型，多元素无法精确分摊时记空模型桶。线程当前 `modelSelection` 不能代表 handoff 前的历史回合。
- **`otherUsage`**：真实存在但缺缓存/模型拆分的 provider 进程额外用量（原生子代理/压缩等），计入 `unattributed_input_tokens/output_tokens` 单列；不并入 `per_model`、不编造精确成本。`tokenUsage` 是上下文窗口快照（used/max/TTL/compaction 阈值），**不是累计 usage，绝不求和**。
- **`import:*` 线程跳过**：`import:claudeAgent:<uuid>` 等是外部会话导入副本，计入会双计原始源。T3 实时驱动的原生会话仍可能与 Devin/Claude/Antigravity 源重叠；T3 负责编排拓扑，跨源 stitching 只能使用 strong native ref，禁止按标题/时间/cwd 隐式猜测。项目聚合只在显式对账证明同一执行体后做有界扣减。
- **用户提问**：`user_message.createdBy=="user"` 才是真人提问；`agent`/`server` 是委派 prompt 或自动续接。旧格式无 `createdBy` 时仅根线程兼容计数，子线程不计（派发 prompt 不是用户提问）。
- **工具/编排事件**：`dynamic_tool.toolName`/`command_execution`/`file_change`/`file_search`/`todo_list` → `_T3_TOOL_MAP` 规范名；`delegate_task`/`task_status`/`task_cancel`/`t3_thread_read`/`orchestrator_capabilities` 统一归 `Task` 编排维度；`Run manage_task`、`Read shell`、`Kill shell`、`ToolSearch`、`SendMessage`、`TaskStop` 等是非写文件控制面，登记后计入工具画像但不回放 LOC；`command_execution.exitCode≠0` 或 status failed/error → 工具错误。`subagent` 是子代理生命周期/交付事件，`handoff` 是 provider 交接事件，`error/run_interrupt_request/user_input_request` 是编排状态事件，均不按普通写文件工具处理；`checkpoint`/`notification` 非会话事件跳过。
- **工作流表**：2026-11 新增 `workflow_runs/steps/signals/waits/hooks/mail/marks/store/triggers/run_references`、`agent_feedback`、`issue_tracker_accounts`、`task_folders` 等应用自动化/元数据表（本机实测为空）；provider token 仍在 `turnTokenUsage`、会话事件仍在 `turn_items`，这些表登记为忽略以避免双计。
- **LOC**：`file_change.diffStr`（标准 unified diff），必须按 hunk 边界计数：hunk 内 `--x`/`++x` 是内容行，不是文件头；计数后合成 Edit 净行差，`status=="completed"` 才回放。无有效 hunk 的说明性文本不编数。
- **时长**：provider_turn 的 completed−started 是整轮墙钟（含工具执行，同 Claude turn_duration）→ **不支持** latency/output_tps；est_output_tps 用回合内 assistant_message+reasoning 项自身 startedAt→completedAt 之和。
- **排除**：`usage-scan-cache-v*.json`（本机已为 v18；T3 自扫 `~/.claude` 等的二手缓存，计入会双计）、`server-owner.sqlite`、`logs/`。
- **跨源重叠**：T3 驱动的 Devin/Antigravity 会话在各源分卡仍保留各自视角；「项目聚合」页签则按 strong nativeThreadRef 做显式对账，token/cost 仅在 `consistent`/`native_detailed`/`native_covering` 且原生侧实际参与同一汇总时扣 T3 重复部分。`native_covering` 表示原生会话逐字段覆盖 T3 段（通常是该原生会话在 T3 段之外继续消耗），T3 已计量部分是重复子集、原生额外部分保留。LOC 扣整行 added/deleted 一致部分，或 strong `nativeItemRef` Write call id、路径与行数三者精确匹配的部分；其余 `divergent` 永不自动扣。

## 实现不变量详述（自 CLAUDE.md 迁移）

> 本节自 CLAUDE.md 迁移而来（2026-10 瘦身）：CLAUDE.md 只保留一行硬规则，完整细节、实测数据与历史缘由在此。条目前缀「原 #N」= 瘦身前 CLAUDE.md 的「关键注意事项」编号，可据此追溯。

<a id="dedup"></a>
### 原 #1 按 message.id 去重

- 一次 API 响应被拆成多行写入 JSONL，每行重复携带 usage。必须按 id 只计一次（实测 55.9% 重复计数）。
  - **tool_use id 去重（2.1.227+）**：rewind/重连后 Claude Code 会把历史（同 message.id + 同 tool_use id 的行及其 tool_result）重发进同一 jsonl——token 有 message.id 保护，但 tool_calls/tool_ops/LOC 回放按 tool_use id 去重（`seen_tool_uses`），否则双计。
  - **MCP 归因键在行顶层**（2.1.207+，行内无 toolUseResult）：`attributionMcpServer/Tool` 的读取必须在 toolUseResult 分支之外。
  - **边界**：空字符串 `""` 视为无 id，逐条计数。
  - **ccswitch 兼容**：mimo 消息第一行是 thinking 桩（usage=0），第二行才有真实 usage；零 usage 行会释放 id 锁（`seen.discard`），允许后续行贡献真实 token。
  - **Codex 差异**：`token_count` 事件会重复投递相同的 `last_token_usage`（实测虚增 1.5–2.5%），必须对单调递增的 `total_token_usage` 做差分，`last` 仅作无 total 时的回退。新版 `cache_write_input_tokens` 与 `cached_input_tokens` 一样是 `input_tokens` 的**子集**（非缓存输入 = input − cached − cache_write，旧数据无该字段读 0）。
  - **`usage.estimated`（Claude 2.1.3xx）**：流中断时客户端本地估算的占位 usage（`estimated:true`，无 stop_reason，常紧随 `<synthetic>` api_error）不是计费返回——reader 清零后走 `empty_usage_skipped`，不计回合、不进 per_model。
  - **OpenCode peak**：session 聚合计数是多步总和，仅单回合会话可作 peak_input 近似；多回合且无 `step-finish` 快照时 peak 留 0（ratio 显示 None，勿用总和虚增窗口占用）。详见 [doc/data-format.md](data-format.md)。

<a id="synthetic"></a>
### 原 #4 过滤 `<synthetic>`

- ccswitch 在 429 限流或系统占位时注入伪 assistant 消息，`model` 字段为 `<synthetic>`，usage 全为零。reader 层直接过滤，不计入 `models` 和 `per_model`。

<a id="subagents"></a>
### 原 #5 子代理并入父会话

- Token 与 LOC 保留真实成本，不单独计为 session。
  - **Codex 子代理**（新版多 agent）：子代理线程是独立 rollout，`session_meta` 带 `parent_thread_id` 或 `source={"subagent":{...}}`；父线程文件存在时 `list_project_refs` 过滤、`aggregate_usage`/`_loc_scan`（主文件）递归折叠到最顶层父会话（子代理 user_msgs/图片清零——派发 prompt），`_codex_*_of` 的 file_cache key 并入子代理文件签名；父文件缺失的孤儿与无 parent 的 review/compact 子代理仍独立。
  - **OpenCode 子代理**：task 工具派生的子会话（`session.parent_id`）由 `sessions_for_project` 只返回顶层、`aggregate_usage`/`_loc_scan` 递归折叠，`subagent_ids` 供 `n_subagents`；子会话与父同库，db 级缓存 key 已覆盖。

<a id="claude-roots"></a>
### 原 #10 自定义 Claude 配置目录自动识别

- 用户常以 `CLAUDE_CONFIG_DIR=%USERPROFILE%\.zclaude`（或其他自定义名）启动 Claude Code 以隔离 `.claude`。该环境变量只在 Claude 进程内、TCER 读不到；故 `paths.claude_config_dirs()` 以规范目录（`CLAUDE_CONFIG_DIR` 或 `~/.claude`）为锚，扫描其**父目录**里所有结构匹配 Claude 的兄弟目录（`projects/<hash>/*.jsonl` 指纹），全部视为 Claude 根。`list_projects()` 跨所有根查找，**同 hash 跨根各成一条**（每根独立成卡，`ProjectRef.config_root` 标所属根；`discover_jsonl(hash, roots=[根])` 按根分会话，`roots=None` 默认仍跨根 union 兼容 CLI）；结果按 `(home, CLAUDE_CONFIG_DIR)` 进程级缓存——会话期间新建的自定义配置目录需重启 TCER 才会出现。
  - **Windows**：盘符大小写导致同一根内 `C--GitHub-X` 与 `c--GitHub-X` 两文件夹时，`project_hash_key` 折叠为一项（根内 casefold 并集保留），但跨根不再合并。自定义根（如 `.claude-proxy`）的项目用 ccswitch 图标（`views.project_icon_key` 按 `paths.is_custom_claude_root` 判定）。

<a id="user-msgs-lazy"></a>
### 原 #15 用户消息懒加载

- 分析只计 `user_msgs` 数量；正文在弹窗/周报/上传/LLM 回退时懒读。
- **带时间版本**（2026-11-15）：`user_input.read_user_messages_timed(source, path, sid)` → `[(正文, epoch ms | None)]`，时间取自该条消息**自身**的记录（Claude/Codex/omp/pi 行 `timestamp`、OpenCode `message.time_created`、Antigravity step 元数据），不是回合推算。各源 `read_user_messages` 一律由其 `read_user_messages_timed` 派生（正文与条数逐条一致，本机 4102 条普查 0 差异、全部带时间）；两个 SSOT 入口共用 `_dispatch` 的源分发与主会话边界。周报按它把提问逐条切进区间。
- **「用户提问」口径 SSOT：`core/user_input.py`**（2026-10 统一，规则移植自 cc-switch `push_user_texts`）。提问 = 真人发出、非注入、剥除注入片段后仍有可见文字（或内联图片）的 user 消息。Claude 首个非空文字块定类别：`[Request interrupted by user` → 中断事件；`<command-…>` 含 `<command-name>` → 斜杠命令事件（计 `slash_command_count`，不计提问）；`<bash-input>` → 用户 `!cmd`；`<bash-stdout/stderr>` → 命令输出；`<local-command-*>`/`<task-notification>` → 注入；其余剥除 `<system-reminder>` 与 IDE 上下文块（`<ide_opened_file>`/`<ide_selection>` 等）后剩余文字即提问，文字原样保留（用户粘贴的 HTML 不剥标签）；`isSidechain`/`isCompactSummary` 行与旧版「This session is being continued…」续接摘要不是提问。
  - 指标（`user_msgs`/`first_prompt_chars`/斜杠/纠正）、弹窗、标题回退、`read_dialogue`、`read_conversation` 的用户文字、会话记录阅读器全部经 `classify_claude_record`；跨源读正文统一走 `user_input.read_user_messages(source, path, sid)`。
  - **只读主会话**：子代理文件的 user 消息是派发 prompt（AI 写给 AI），Claude `subagents/`、omp/pi `<stem>/`、Codex/OpenCode 子会话一律不并入（上传的 `user_messages` 同样只含主会话；`conversation` 里子代理过程照常上传，但其派发 prompt 不再标成 user）。
  - 口径修正实测（本机 Claude）：旧版按前缀整条丢弃，VS Code 插件首块为 IDE 上下文的真人提问漏计 179 条；`api-request-blob` 存档副本虚增 175 条（见下）。
- **`api-request-blob` 不是会话事件**：新版 Claude Code 按 hash 存档发往 API 的请求消息副本（system/assistant/user 皆有，无 usage/id）。`reader.iter_messages` 与元数据头读统一跳过（`_NON_EVENT_TYPES`），否则提问/图片/思考计数被历史消息重算。

<a id="loc"></a>
### 原 #2 LOC 不依赖 git、不读真实仓库

- 净增代码只来自会话内工具调用回放。首次 Write 假定 old=0 并 `unseen_writes++`（F1 暴露）；Claude 的 `toolUseResult.originalFile` 到达后按会话数据回溯修正真实原行数（`note_write_original`，scan 与 session_loc_full 两路一致）。
  - **产品边界：磁盘先验（disk_prior）、tree_loc 全树扫描、git 校准均已按「纯离线仅析会话数据」定位移除**；会话日志里记录的 git 分支/提交等元数据属会话数据，保留。
  - **产出文件分类**（`loc.py`）：闸门 `_is_code` = 代码(`CODE_SUFFIXES` 纯源码) ∪ 文本(`TEXT_SUFFIXES`=.md/.txt/.rtf/.rst/.org/.adoc/.tex/.csv，**策划文档也算产出**) ∪ 配置(`CONFIG_SUFFIXES`=.json/.yaml/.toml)，三类都计入 net_loc/TCER；`_is_doc_file` 把散文类文本(.md/.txt/.rst/…，**不含 .csv** 数据)单列记入「文档行」。
  - **Office 二进制(.docx/.xlsx/.pptx)刻意排除**——AI 的 Write/Edit 是文本行模型，无法对二进制产生行增量（策划通常 .md/.txt 起草后自行转 Office）。Codex `_loc_scan` 用共享 `_is_test_file`/`_is_doc_file`（曾硬编码 .md，致 .txt 漏归文档行）。

<a id="f1"></a>
### 原 #19 F1 修正（originalFile）

- Claude 工具结果行 `toolUseResult.originalFile` 携带 Write 前真实原文。`_LocAccumulator.pending_f1` 记录按 old=0 记账的首个 Write，`note_write_original` 回溯修正（覆写→按 new−orig 重算并撤销 unseen；确认新文件→只撤销 unseen）。`scan_session` 与 `session_loc_full` 两条路径都做同一修正（审计交叉验证要求逐字节一致）。`toolUseResult.userModified` → 人工修正计数（采纳信号）；OpenCode `session.revert` → `revert_events`（Grok `hasReverted` 随 Grok 源 2026-10 移除）。

<a id="loc-outcome"></a>
### 原 #32 LOC 按结果裁决（is_error 不回放）

- （已知边界：Edit 的 replace_all 多处替换只按一次匹配计行差，LOC 系统性少计——无文件内容无法数出现次数，由「LOC 可信度」指标暴露偏差）：编辑类 tool_use（Write/Edit/MultiEdit/NotebookEdit）在 `scan_session`/`session_loc_full` 中先按 `tool_use_id` 缓冲（`pending_edits`），等对应 tool_result 到达且**非 `is_error`** 才回放——失败/被用户拒绝的调用不产生行增量、不污染 `file_lines` 基线、不计 `unseen_writes`。结果未到的（截断/进行中会话）在文件末尾按成功回放（宁可多计不可漏计）。连带顺序约束：`toolUseResult.originalFile` 的 F1 修正必须**延迟一行**处理（Write 记账现在发生在结果行，先记账再修正，否则 `pending_f1` 未建立修正丢失）。`on_tool_use(name, inp, turn=None)` 可选回合号 → 逐回合 LOC 流水 `TokenUsage.turn_net_locs`（分段 TCER 用；session_loc_full 无回合概念不产出，SessionLoc 两条路径仍逐字节一致）。

<a id="signals"></a>
### 原 #17 深度信号解析

- Claude `type:"system"` 子类型：`turn_duration.durationMs`（**整轮墙钟**耗时→回填 `turn_stats`；含该轮多次 API 补全 + 工具执行 + 用户等待，`messageCount` 可达 400+，**非单次生成耗时**，故不用于 `output_tps` 输出吞吐——Claude 该指标显示「不适用」）、`api_error`（429→限流命中）、`compact_boundary`（压缩）；`usage.server_tool_use`（网页搜索/抓取）；行级 `version/gitBranch/effort/permissionMode` → SessionMeta。
  - **cost-state 行（2.1.3xx）**：`totalCostUSD` 是 Claude 自报的会话**累计**成本（含子代理开销）——取会话内最大值（实测有非单调样本，勿取末条、勿求和），只读主会话文件，最后一条 `hasUnknownModelCost=true` 或值为 0 时留 None → `reported_cost_usd` → `cost_vs_reported`（本机实测价表÷自报中位 1.00）。新顶层 type（`api-request*`/`atis-latch`/`last-prompt`/`permission-mode`/`ai-title`/`agent-name`/`file-history-*`/`fork-context-ref`）与 system 子类型（`away_summary`/`scheduled_task_fire`/`local_command`/`informational`/`model_refusal_fallback`）当前忽略。改支持范围后同步 `metric_defs._SOURCE_SUPPORT`。

<a id="turn-stats"></a>
### 原 #18 逐回合时间线

- `TokenUsage.turn_stats: list[TurnStat]`（turn/ts/4 token/duration_ms/tool_calls/errors），各源填充：Claude 逐响应、Codex 逐 token_count 差分步（task_complete 回填耗时）、omp/pi 逐响应、OpenCode 逐 step-finish。merge 时 rebase turn（聚合对象时间线是串接非并发）。GUI「会话时间线」弹窗与会话级 HTML 报告消费。
  - **输出吞吐 `output_tps`**（G2，token/秒）= Σ output ÷ Σ 单次补全 `duration_ms`（秒），仅 `{omp,pi}` 支持（逐响应自报 duration，含首字等待；omp 字段 `duration`、Pi 字段 `durationMs`）；Claude 只有轮级墙钟、Codex 的 `task_complete.duration_ms` 是任务级墙钟、OpenCode 无逐补全耗时，均显示「不适用」（`_SOURCE_SUPPORT`，compute 同判定置 None）。跨源可比的估算速度见 `est_output_tps`（[metrics.md#est-speed](metrics.md#est-speed)；Claude/Codex/OpenCode/omp/pi，耗时含首字等待）。

<a id="codex-errors"></a>
### 原 #20 Codex 工具错误识别

- exit code 有两种实测格式（`Process exited with code N` / `Exit code: N`），exit code 权威；无码时只认显式失败前缀（`execution error`/`error:`/`failed:`/traceback），禁止全文 `error` 子串匹配（误报）。

<a id="codex-discovery"></a>
### 原 #27 Codex 会话发现（resume 去重 + 头部快读）

- Codex `resume` 会**复用同一线程 `id` 写新 rollout 文件并重放整段历史**（旧名 `rollout-<新时间戳>-<同一uuid>.jsonl`，新名 `rollout-<ts>-<thread>_<rollout>.jsonl`——`_session_id_from_filename` 只取线程段），一个逻辑会话 = 多个累积快照文件（最新为超集）。
  - **去重键用 `payload.id`（线程 id）而非 `session_id`**：新版 `session_id` 是根线程 id，子代理线程与父共享它，按它去重会把子代理误并进父会话（旧数据二者相等，兼容）。`codex_reader.list_project_refs` 必须按线程 id 折叠：`_dedupe_by_session_id` 每组只留 `mtime+size` 最大的文件（最完整快照）。
  - **只去重不合并求和**——累积快照求和会重复计 token（违背 #1 铁律）；`session_index.jsonl` 实测 stale（7 条 vs 磁盘 15 唯一 id），不可作去重依据。
  - **性能**：项目列表只需 `cwd`+`session_id`（都在第 1 行 `session_meta` 头），`_session_head_meta` 只读头不扫整文件（实测 24×：整文件 `read_session_meta` 5.7ms/文件 → 头读 0.2ms/文件），重 Codex 用户启动从扫全部字节降到 O(文件数)。头读不进 file_cache（已够快且避免挤占共享 LRU）。全路径（GUI/CLI/audit/upload）经 `session_paths` 单点生效。
  - **`ProjectRef.session_paths` 是项目扫描当时的快照**（2026-12-21）：之后被删掉的快照（官方 `codex delete`、TCER 自己删、用户在 Codex 里删）不再返回——`sessions_for_project` 按 `is_file()` 过滤（omp / Pi 同；Antigravity 的 `discover_sessions` 本就如此）。界面删完一个会话、项目里还有别的会话时，会拿手里的旧引用重新分析；不过滤它就会去打开已经不存在的文件，弹「TCER 分析出错：FileNotFoundError」，被删的会话也留在视图里。回归测试 `test_stale_ref_skips_rollouts_deleted_after_scan`。
  - **冷 rollout 压缩**：上游 `rollout/src/compression.rs` 把 7 天以上的 rollout 原地压成 `*.jsonl.zst`——`discover_sessions` 同时发现 `.jsonl.zst`（同名明文仍在时跳过压缩件），`_open_text` 经标准库 `compression.zstd` 读；
  - **该模块 Python 3.14+ 才有**，3.11–3.13 下 `zstd_supported()` 为 False、压缩会话静默跳过（零依赖约束下的已知边界）。其余新形态：`function_call_output.output` 可为 `input_text` 内容项数组（`_output_text` 拼接后再取 exit code）、`local_shell_call` 响应项按 Bash 计、`turn_started/turn_complete` 作 `task_*` 别名。`archived_sessions/` 未纳入。

<a id="tool-variants"></a>
### 原 #28 `tool_variants` 补录技能身份

- `tool_calls` 按工具名计数，但 `Skill`/`Task`/`Agent` 三者的工具名不含被调用的技能/子代理，`reader.record_tool_variant` 从入参补录 `"Skill:dataviz"` / `"Agent:Explore"` → 次数（`_VARIANT_KEYS` 表驱动）。
  - **仅 Claude 源**（其余 CLI 未以已解析的形状暴露该身份）；MCP 服务器不需要它——`mcp__<server>__<tool>` 键本身就带服务器名，五源通用。server 端据此构建 Skill / 子代理 / MCP 三个对比维度。

<a id="omp"></a>
### 原 #26 omp（Oh My Pi）数据格式

- 会话存于 `~/.omp/agent/sessions/<dir-encoded>/<ts>_<sessionId>.jsonl`（`PI_CODING_AGENT_DIR` 重定位 agent 基目录、`PI_CONFIG_DIR` 重定位 `~/.omp` 根；`omp_sessions_dir` 解析同 omp `dirs.ts`，未复刻 Linux XDG 重定向）。JSONL 每行一个 `SessionEntry`：首行 `type:"title"`（定宽标题槽，跳过）、`type:"session"` 头（`id`/`cwd`/`title`/`timestamp` 为 **ISO-8601 字符串**，`parse_timestamp_ms` 兼容）、`type:"model_change"`（`model` 为 `"provider/modelId"`，`pricing.normalize` 经 `rsplit("/")` 剥供应商前缀）、`type:"thinking_level_change"`（`thinkingLevel` 如 `high` → `reasoning_effort`，末个非空值胜出，pi 同源继承）；assistant 的 `stopReason=="aborted"`（用户中断/运行中止）计入 `aborted_task_count`、`errorMessage` 作 `abort_reasons` 键（语义同 Codex `turn_aborted`，pi 共享同一 `_aggregate_single`），`aborted_tasks` 指标 `_SOURCE_SUPPORT` 含 `{codex,omp,pi}`、`type:"message"`（`message.role` ∈ `user`/`assistant`/`toolResult`）。assistant 携带**每响应一个** `usage={input,output,cacheRead,cacheWrite,totalTokens,cost:{total}}`（无 Claude 多行重复，直接累加）+ `contextSnapshot.promptTokens`（peak_input）+ `duration`/`ttft`（回填 turn_stats / time_to_first_token_ms + `ttft_ms_samples`）；content 块 `thinking`/`text`/`toolCall={id,name,arguments}`；user content 的 `{type:"image",mimeType,data}` 内联图片计入 `image_count`（图片输入，`_SOURCE_SUPPORT` 含 `{codex,opencode,omp,pi}`）；`toolResult={toolCallId,toolName,content,details,isError}`。LOC：`write` 取 `arguments.content`+`details.resolvedPath`（首写 unseen_writes++）；`edit`/`ast_edit` 经 `omp_reader._edit_changes` 按序取 `details.{oldText,newText,path}` → Pi 的 `arguments.edits[{oldText,newText}]` → `perFileResults[*].diff` → `details.diff`（`+N|text`/`-N|text`，Pi 为 `+ 12 text`）重建新旧文本，经同一 `_LocAccumulator`（净增行差 + 自返工）。
  - **`snapshotsPruned` 的 edit 不能跳过**——实测 omp 一半以上成功 edit 只剩 diff（旧版跳过致 LOC 少计过半）。`compaction` 条目（`tokensBefore`/`tokensAfter`）→ `compaction_count`/`compaction_turns`/压缩代价；限流命中认 `errorStatus==429` 或错误文本含 429/too many requests。
  - **未并入的辅助用量**：omp `model_usage`（如 jev-latest）、Pi `usage`/`compaction.usage`/`branch_summary.usage`/`toolResult.usage` 是主对话外的真实用量，当前不计（并入会破 audit `turn_stats_match_total`/`all_models_priced`，需先加辅助用量字段）。`custom`/`custom_message` 等非 message 行忽略。
  - **子代理折叠**：omp 子代理会话存于主文件同名的 `<stem>/` 子目录（`..._<uuid>.jsonl` → `..._<uuid>/SubAgent.jsonl`），`_is_subagent_file` 按「父目录名 == 某 main 文件 stem」识别，`sessions_for_project`/`session_paths` 只返回 main，`aggregate_usage`/`_loc_scan`/`read_user_messages` 把子代理合并入父（真实成本保留，不单独计 session），`_SourceAdapter.subagents_of` 钩子统计折叠数（`n_subagents`），file_cache key 并入子代理文件签名。env 优先级：`PI_CODING_AGENT_DIR` > `PI_CONFIG_DIR` > `OMP_HOME`（legacy）> 默认 `~/.omp`。能力映射见 `metric_defs._SOURCE_SUPPORT`（omp 与 Claude 同为 Anthropic 语义：cache 读写分列、无独立 reasoning；另支持 ttft/ttft_p95/web_searches，不支持 context_window/compactions/rate_limit）。`read_session_meta` 走 file_cache（要全文件扫 title 变更/首条用户消息，30 会话项目重复分析曾花 150ms，缓存后近零）。 **prompt 行为信号**（斜杠命令 `slash_command_count`、纠正措辞 `correction_msg_count`、首条消息长度 `first_prompt_chars`）与 Claude 同构（user 文本消息），在 `_aggregate_single` 的 user 分支采集；判定逻辑（`is_slash_command`/`is_correction`/`CORRECTION_RE`）移至 `parse_util` 作跨源 SSOT（Claude/omp/pi 共用一张正则避免漂移）；子代理的 user 消息是 Task 派发 prompt，`_aggregate_single(is_subagent=True)` 跳过这三个信号（同 Claude 的 `is_sub` 守卫），成本计数仍保留。`_SOURCE_SUPPORT` 三键含 `{claude,omp,pi}`。

<a id="pi"></a>
### 原 #31 Pi 数据格式（earendil-works/pi 上游）

- Pi 是 omp（#26）的**上游原生**（omp 是其 fork，同族 JSONL 但有实质差异；`model_change` 用 `provider`+`modelId`（omp 用 `model`），两者都读）。会话存于 `~/.pi/agent/sessions/<dir-encoded>/<ts>_<sessionId>.jsonl`（**仅** `PI_CODING_AGENT_DIR` 重定位 agent 基目录；
  - **无 `PI_CONFIG_DIR`**，默认根固定 `~/.pi`，`paths.pi_sessions_dir`）。与 omp 的差异：
  - ①**无定宽 `type:"title"` 标题槽**，首行直接是 `type:"session"` 头（`_session_line` 照常定位）；
  - ②assistant **无** omp-fork 加的 `contextSnapshot`/`ttft` → `peak_input` 留 0、TTFT 不可用；逐响应耗时字段名为 `durationMs`（omp 为 `duration`），故 Pi 支持 latency/output_tps/est_output_tps；
  - ③usage 多两字段 `cacheWrite1h`（1h 缓存写子集）+ `reasoning`（推理 token）。实现：`pi_reader` 是**薄壳**，逐函数复用 `omp_reader` 解析层（同 schema），仅 override `discover_sessions`/`list_project_refs`/`resolve_project`/`sessions_for_project`/`read_session_meta`（source/entrypoint="pi"）。两增强字段由共享的 `omp_reader._add_turn_usage` 读取（**向后兼容**：omp 数据无此二字段读 0，行为不变；故 omp 测试不回归）：`cacheWrite1h` → `cache_write_1h_tokens` + bucket 第 5 参（1h 溢价计价见 #16）、`reasoning` → `reasoning_output_tokens`。
  - **reasoning/output 归并（已闭环）**：上游 `packages/ai/src/types.ts` 明示 reasoning 是 `output` 的子集（docs/message-types.md：「already included in output; do not add it again」），omp 本机 32757 条响应 `input+output+cacheRead+cacheWrite == totalTokens` 全成立——reader 只填比率字段、**不**加进 output。工具映射 `_PI_TOOL_MAP = _OMP_TOOL_MAP`（同源子集，未知名 pass-through）；子代理折叠复用 `_is_subagent_file`（布局相同则折叠，否则当主会话不崩）。能力映射（`metric_defs._SOURCE_SUPPORT`）：pi 支持 reasoning/reasoning_ratio/web_searches/cache_write/cache_write_ratio/cache_efficiency，**不支持** ttft/ttft_p95（无 ttft 字段）及 context_window/rate_limit 等。GUI 显示名「Pi」，与 omp 并存（不同目录/用户群）。

<a id="version-baseline"></a>
### 原 #33 数据源版本漂移基线（2026-12-28 复核）

当前 Rust 工作区使用 `cargo run -p tcer-audit -- --coverage --source all` 普查原始记录，使用 `cargo run -p tcer-audit -- --all-projects --top 0 --strict-pricing` 逐项目检查全部会话、代码行数和计价。两次扫描应使用相同的静态数据。活跃 SQLite 数据库要通过在线备份接口生成一致副本，逐文件拷贝主库可能漏掉尚在 WAL 的写入。项目审计中的会话数按项目入口计数，跨项目物理用量以去重汇总为准。

以下结论来自本地样本，字段假设未经上游核实。未发现样本的来源会单列「无样本」，JSON 中可检查 `has_samples`。原始文本中孤立的 UTF-16 代理码元按替换字符读取，`recovered_json` 记录修复行数。仍无法解析的记录记入 `bad_json` 并使普查失败。

- **Codex 0.180.0** 的子线程可能复制父线程头和历史记录。保留第 0 条子线程头，只有存在父指针和 `subagent_history_start_ordinal` 时才跳过两者之间的继承记录。普查仍检查原始类型。无调用编号的 `agent.goal_objective` 是目标上下文。直接补丁和 `exec` 内可静态识别的字面量补丁按调用编号核对结果。仅识别直接调用和明确的透传函数，外层脚本须完成且逐个补丁有返回记录。动态生成、插值或结果不明的补丁不推算产出。
- **T3 Code 迁移 190** 新增的 `launch_notices`、`provider_auto_update_releases` 属于元数据。独立的 `web_search` 项计入搜索。压缩次数仅计已完成的 `compaction` 项，前后用量用于计算压缩丢弃量。多文件 `file_change` 按文件头和 hunk 分段，删除文件取旧路径。恢复执行后，一个原生线程可能对应多个执行段。每个根线程按来源和原生线程编号合并强引用后只对账一次，弱引用不参与扣减。
- **Antigravity** 的 `summarystore_meta` 是摘要库元数据。一个会话可以在多个工作区中浏览，项目聚合与周报只计一次。归属优先采用 `workspace_uris` 在所选范围内列出的第一个工作区，缺少可用顺序时按规范路径排序。跳转按会话数据库文件匹配。

下列内容保留历次复核时的版本和环境记录。

- 各源按此基线核对，下次升级先比对再改。
- **复核办法（2026-12-21 定型）**：`--coverage` 的登记表只盯与指标相关的维度，报「未知 0」**不等于**格式没变——当日 Claude / Antigravity / T3 三个源都有登记表维度之外的新增而审计全 PASS（逐条核实后均不影响计量）。所以某源版本前进后分两步：①重跑 `python -m tcer.audit --coverage --source all`，把新类型 / 取值登记入表并提升普查版本；②做一次**新旧分桶的结构对比**，脚本一次性、不进仓库——按版本给每条记录分桶，对比两桶的键路径 / 值类型 / 低基数字符串取值，列出仅新桶出现的项，再逐条确认 reader 消费的路径形态没变、新结构不带计量。分桶取法：Claude 用行上的 `version`（`call-started` 等少数行不带，归入它所在文件的版本）；omp 用行上的 `runtime.version`（会话头没有；无 `runtime` 的更早行算旧）；Antigravity 没有逐记录版本，用各根日志里「Language server version」的启动时间线给步骤分桶（CLI 日志保留完整；桌面 App 的语言服务器日志每次启动覆盖，只补得到安装时间，按 `bin/` 目录更新时间切）；T3 按行时间切、以迁移号为锚。最后对 reader 的每个入口做「保留 vs 剔除新记录」的同刻快照对比（正在写入的会话必须同一时刻取两份，否则差异全是它自己长出来的）。
  - ①**Claude Code 2.1.353**（本机安装 CLI **2.1.353**，2026-12-21 复核；此前 2026-12-12 复核至 2.1.341 / CLI 2.1.346、2026-11-25 复核至 2.1.330、2026-10-27 首次覆盖审计）：所有行类型 / system 子类型 / attachment 子类型 / 内容块 / usage 键均已登记为「已处理」或「已知忽略（附理由）」，无未知项；计价相关取值 `speed`/`service_tier` 全为 standard、`inference_geo` 仅 ""/global/not_available（白名单外即报）；`api-request`（2.1.300+）只记主线程/子代理/sdk 请求，**标题生成、离开摘要等附带 LLM 调用的用量不落盘，本地无法计入**。2.1.307 记录：见 #1 `usage.estimated`、#17 cost-state；工具名 `Agent` 取代 `Task`（`_VARIANT_KEYS` 已覆盖二者）；`server_tool_use` 块名含 `analyze_image`/`webReader`。2.1.330 复核：第三方代理 `mcp_tool_use` 按 `mcp__server__tool` 计数、`mcp_tool_result` 的显式 `is_error` 计工具错误、tool id 按 `(块类型,id)` 分命名空间去重。**2026-12-12 复核（2.1.341 / 安装 2.1.346）**：新增顶层 `type:"api-request-route"`（`provider`/`credential`/`sessionId`，路由元数据、无用量），已纳入 `_NON_EVENT_TYPES` 与 `CLAUDE_REGISTRY` 已知忽略；2.1.346 二进制另含潜在新类型 `api-request-resumed`/`continued-in`（本机尚无样本，待实测后裁决）。**2026-12-21 复核（数据 2.1.353 / CLI 2.1.353）**：新增顶层 `type:"call-started"`——扁平标记行（`toolUseId`/`name`/`input`/`promptUuid`/`lastRowUuid`/`sessionId`/`timestamp`，**无 `message`、`uuid`、`version`**），写在 `api-request(-route)` 之后、assistant 之前，`toolUseId`/`name`/`input` 与随后 assistant 消息里的 tool_use 块逐字段相同（实测 491/491），不带 usage；对 `scan_session`/`session_loc_full`/提问 SSOT/阅读器转录均零影响（同刻快照保留与剔除逐字段一致），登记为已知忽略，工具调用仍以 assistant 消息为唯一来源。同版新增的键都是元数据、不进指标：`toolLimits{tools[]}`（各行请求的工具范围：`["*"]` 或子代理工具白名单）、`toolResultScreened`、`toolResultParts[{kind,length}]`（结果分节 hits/empty/wording/question/answer/limit）、`toolResultWriteKind`（`create`/`update`，与既有 `toolUseResult.type` 同值，LOC 回放口径不变）、`toolResultFileRefusal{reason:"text_not_found"}` / `toolInputInvalid` / `toolResultRemedy`（均 `is_error=true`，回放跳过）、`wireIngestContext`（服务端工具调用 id → cwd）、`sentAtMs`、子代理首行 `brief:"asked"`、`attributionAgent` 新取值 `claude-code-guide`、`compact_boundary` 的 `logicalParentUuid`、`toolUseResult` 的 `nearbyLines`（Edit 结果附上下文行）/`backgroundOutputPath`/`hiddenRunFailure`。**两处口径已裁决、均不改（2026-12-22）**：①`toolUseResult.hiddenRunFailure`（`tests`/`other`）是客户端对「管道吞掉失败」的启发式提示（本会话实测 17 例全是 `pytest … | tail` 这类带管道的命令，退出码取管道末段的 0，`is_error` 仍为 false），**不计工具错误**：工具错误的定义就是 `tool_result.is_error`；本机全部版本（2.1.220–2.1.353，约 3 万条 Bash 结果）里非零退出码从不落 `is_error`，不带管道的失败测试运行同样算成功，若只计这个标记，捞到的是「带管道且被启发式认出」的有偏子集（同一会话另有 6 次带管道的失败运行未被标记）；且测试失败是被执行命令的结果，不是工具调用失败，故不进指标。注意源间口径差：Codex 以非零退出码判工具错误（#20），Claude 不，跨源比较工具错误率时须知。②`toolResultWriteKind="update"` 且 `originalFile=null`（文件状态已在上下文）仍按首写 old=0 记账并计 `unseen_writes`（2.1.289 起即有同形态）——保持：没有 `originalFile` 就没有可靠的旧行数，不猜；由「LOC 可信度」如实暴露。
  - ②**Codex 0.174.0**（本机安装 CLI **0.179.0**，2026-12-21 复核无新版本样本；此前 2026-12-14 复核 CLI 0.177.4；基线 rust-v0.163.0）：见 #1 cache_write、#5 子代理、#27 线程 id 去重与 `.jsonl.zst`。**2026-12-12 实测 0.174.0 漂移**：新增顶层 `world_state`（环境/AGENTS.md 快照）、`response_item/additional_tools`（developer 工具 schema 声明）、`event_msg/item_completed`（结构化项完成镜像，防双计忽略）、`event_msg/thread_settings_applied`（模型/推理强度/权限生效，已接入 `codex_reader` 补充 `turn_context`）；`token_count.info` 新增 `last_usage_includes_reasoning:true` 印证 reasoning 为 output 子集；同时修复 `codex_reader._user_message` 补接入 `is_machine_orchestration_text` 过滤 T3 注入 prompt。0.177.4（2026-12-14 复核，相对 0.177.3 仅修复 composer prediction 权限继承，无 rollout 格式变更）二进制另含 `retained_context`/`security_risk_score`/`realtime_item`/`tool_search_call` 等潜在枚举（本机尚无样本）。**2026-12-21**：本机 CLI 已 0.179.0，但 `~/.codex/sessions` 仍只有 12-05 的两条 0.174.0 会话，**0.175+ 写的 rollout 一条都没有，新版本格式未实测**——下次本机出现新会话先跑 `--coverage --source codex`。另核实 `~/.codex/thread_history_1.sqlite` 不是新存储：它是 rollout 的投影（`thread_history_projection_state.next_rollout_byte_offset` 等于对应 JSONL 的字节数），JSONL 仍是数据源，未接入也不需要接入；`state_5.sqlite` 自 12-02 起无新迁移（`threads` 表含 `history_mode="paginated"`）。
  - ③**OpenCode v1.19.4**（本机 db 1.19.2；2026-12-21：本机已卸载、无本地库，未复核）：仅 SQLite（`session`/`message`/`part`）。LOC：只回放 `state.status=='completed'` 的工具（同 #32 口径，无 state 的旧形状放行）；edit 优先 `state.metadata.filediff.{additions,deletions}`（消除 replaceAll 少计）、`apply_patch` 读 `metadata.files[{filePath,type,additions,deletions}]`（缺失回退解析 `patchText`，`type=add` 视为确认新文件）、write 的 `metadata.exists===false` 撤销 unseen；2026-11 本机库新增事件溯源/账号/工作区/工作流元数据表与 `step-start` part，均无独立计量权威字段（详 OpenCode 节）；混合模型按逐 assistant 消息 `modelID` 的 `tokens` 分桶、余量记会话主模型。上游 dev 分支的 v2 存储（`session_v2`/`session_message`、`opencode-next.db`）**未发布未实现**。
  - ④**omp 19.7.0 / Pi**（2026-12-21 复核；此前 19.6.0 / 19.5.1 / 19.0.0；Pi 本机无数据）：见 #26（diff 回退、compaction、429）、#31（`durationMs`、`provider+modelId`、reasoning 已闭环）。**2026-12-12 复核（19.5.1）**：新增顶层 `type:"credential_pin"`（19.4+ 供应商凭据哈希绑定，无用量），已登记为已知忽略。**2026-12-14 复核（19.6.0）**：实测 19.6.0 会话 0 未知项、守恒全通过；新增 `ThinkingLevel.Persistent`（`thinking_level_change` 透传 `reasoning_effort="persistent"`）与 `/precise` 互斥模式（非 plan 不计入 `plan_mode_count`）；二进制另含潜在条目 `sampling_change`/`interaction` 及潜在 `mode_change` 模式 `precise`/`vibe`/`goal`（本机尚无样本）。**2026-12-21 复核（19.7.0，中间还有 19.6.1）**：按行 `runtime.version` 分桶做键路径结构对比（118 文件 7.7 万行，新版本行 4519），0 未知项、守恒全通过；新版本里成功的 edit 141/141、write 36/36 仍照常解析，失败的全部 `isError=true` 被跳过，reader 不用改。新增结构都是元数据：①bash / eval 的 toolResult `details.changes[]`（`tool` write/edit、`mode:"execute"`、`exitCode`、`args`、`inner{diff,diffOmitted,path,firstChangedLine}`）与 `details.changesOmitted`——19.7.0 起记录 shell 命令 / 脚本改了哪些文件（实测多为构建产物），**不回放**：LOC 只认显式编辑工具，与 Claude 的 `bashEditDiff` 同口径；②edit 结果的 `details.rejected` / `perFileResults[].rejected`（操作未命中或有歧义，`isError=true`，回放跳过；`details.diff` 里是被拒的拟改内容）；③`custom` 新增 `committed-head`（提示缓存快照：modelKey / parameterHashes / systemPrompt / wire 工具 schema，无用量），后台任务终态 `job_result` 的 `details` 同样带 `changes`；④`model_usage.purpose` 新取值 `task-label`、`session_init.context`、`message.richText[].type="paste"`、后台作业进度 `details.proc.jobs[]` / `proc.job` / `proc.cancelled[]`。
  - ⑤**Antigravity**（`~/.gemini/antigravity-cli` + `antigravity` + `antigravity-ide`，本机 26 会话）：新版工具参数 `write_file{Path,Content}`/`edit_file{Path,Target,Replacement}`/`read_file{Path}` 与旧 `TargetFile`/`CodeContent` 两套都认（旧版只认旧名，LOC 全丢）；`call_mcp_tool{ServerName,ToolName}` 记为 `mcp__<server>__<tool>`（#28）。摘要库子代理字段漂移：2026-10 全空 → 2026-11 桌面 App 根已有 10 行 `parent_conversation_id`/`nesting_depth`/`agent_name`，子代理折叠已启用（见「子代理折叠」节；CLI 根仍全空）；2026-11-13 官方文档核实 + 本机普查（65 会话库）：`agent_name` 出现具名 worker（Swarm 编排，13 个名字）、`killed=1` 6 行（已采集，见「killed worker」节）；`battle_id`/`winning_conversation_id`/`group_id`/`not_fully_idle` 仍全空不采集；gen_metadata 模型名含内部实验桶后缀（`-trial/-s/-e/-control/exp-a`，四级匹配落主 SKU）；`~/.gemini/config/sidecars/` 与 `sidecar_data/` 本机为空（自动化 sidecar 启用前无数据，启用后其 agentapi 会话会落 summaries+conversations，届时评估「自动化会话」识别）。
    - **2026-11-15 基线：CLI 1.5.9 / 桌面 App 2.32.0**（language server 版本，取自 `<root>/log/*.log`；CLI 另见 `~/.gemini/bin/agy.version.json`）。首次覆盖审计 `python -m tcer.audit --coverage --source antigravity`（登记表 `coverage.ANTIGRAVITY_REGISTRY`，105 会话库 / 4.7 万步，4 秒），逐项结论：
      - **提问提取（已修）**：字段 19 存在即权威——为空（长度 0）或只有技能 chip + 空白正文（无参数技能调用）时返回空串，多个 19.3 副本逐个找正文；兜底扫描（仅无字段 19 的旧格式）跳过字段 5 元数据并拒绝纯 UUID。修前 369 条提问中 10 条是 5.12 step id（UUID），其中 4 条在后一个 19.3 副本里找回真实提问、6 条确无正文；`user_msgs` 按 step 14 计数，不受影响（黄金快照逐字段一致）。
      - **MCP 命名（已修）**：App 2.32 起直接以 `mcp_<server>_<tool>` 调用（server 内 `-` 多数写作 `_`；T3 ACP 桥实测保留 `t3-code` 原拼写，两种线格式都接受；旧 `call_mcp_tool` 网关新会话 0 次、CLI 仍用）。单下划线分不出边界，按**已知 server 名**最长前缀拆成 `mcp__<server>__<tool>`：内置 `_MCP_KNOWN_SERVERS`（`chrome_devtools` 由权限条目证实；`t3-code` 由 T3 ACP 会话工具名证实）∪ 本会话 `gen_metadata` 权限条目 `mcp(<server>/<tool>)`；拆不开保持原名（覆盖审计报未知）。**不读** `~/.gemini/config/mcp_config.json`（外部配置随时间变，同一会话会算出不同结果，file_cache key 也覆盖不到）。
      - **Swarm（已修）**：`swarm` 的 `action=add`（派生 worker）是子代理派发 → `Task`；`status`/`kill`/`title` 与 `swarm_wait`/`read_board`/`post_message` 是编排管理，原名透传。`subagent_density` 按折叠子会话数计，不受影响。
      - **step 类型**：新增 90（浏览器快照文件引用）、17（API 报错 / agent 执行终止消息），均无用量、登记为已知忽略（17 暂不计入 api_error）；101 = 后台任务结果系统消息。
      - **step 132 状态**：4 = 失败（Invalid argument）→ 工具错误；**6（41 次）/ 2（1 次）实测为 `run_command` 转后台任务（`task-N`，真正结果稍后经 step 101 回传）/ 常驻进程（`IsDaemon`），并非失败**——v2.1.5 起 `_result_failed` 将其排除在工具错误外（有非零退出码仍算错），会话记录显示「运行中」，LOC 回放仍只认 0/3/5；覆盖审计登记为已处理。非 132 步骤的 status 8 是生成中瞬态（实测活跃会话 step 15 先 8 后转 3），status 7 是生成/API 失败（T3 ACP 实测 503 UNAVAILABLE，error_details 保留、无成功调用/usage），reader 不按其取舍，登记为已知忽略；step 132 status 9 是交互提问未决/随会话中断（末尾 ask_question，无 error_details），不计工具错误、不回放 LOC。
      - **usage 块**：新增字段 6（恒为 24）/ 8（会话 ID 结构）/ 11（trace id）/ 12（响应 id 副本，实测与 7/11 逐条一致），1 = 模型枚举号，10 = 回复 Token；输出 = 9 思考 + 10 回复在 16874 条中全部成立（守恒检查）。
      - **摘要库**新增 `conversation_parents(conversation_id, parent_id)`（本机为空，父指针仍取 `conversation_summaries`）与 `conversations_fts*` 全文索引表。
      - **压缩**：3 次 step 23 无 5.28 用量（status 3），该次压缩调用的用量本地不可得，如实列为 info。
      - 旧工具名 `view_file`/`replace_file_content`/`write_to_file`/`read_url_content` 新会话不再出现（`read_file`/`edit_file`/`write_file` 已支持）；新模型名 `gemini-3.8-flash-tiered` 四级匹配落 `gemini-3.8-flash`。
      - **未验证**：11-13 之后 CLI 根无新会话，1.5.8/1.5.9 的新格式只在 App 2.32.0 上实测；字段 6/8/11、step 90/17 语义按样本推断，无上游 schema。
    - **2026-12-21 复检（App 2.42.0 / ACP·CLI 1.6.1，556 库 / 13.9 万步）**：全库覆盖审计 PASS（0 未知项、0 守恒失败）。登记表不普查步骤载荷的嵌套字段，另按版本时间线分桶对全部 blob 递归做了字段号路径对比（CLI：1.5.27 → 1.5.29 → 1.5.30 → 1.5.31 → 1.6.1；ACP：… → 1.5.30 → 1.5.32 → 1.6.1；App 日志只留得到 11-14 的 2.32.0，2.42.0 按安装时间 12-19 切；新版本共约 1300 步）：无新 step 类型 / 状态值 / `step_format` / 工具名，只有嵌套字段新增——step 101 的 `5.40{1,2}`；step 132 的 `5.29{1,2,3,7}`（`call_mcp_tool` 的调用信息副本，`5.4` 仍在）、`5.34.3.1.*`、`140.2.4` 的字段 `9`（文件名）/ `25`（file URI，`generate_image`/`read_file` 的图片产物）；step 14 的 `19.12.1.13.10.15`。reader 消费的路径（14 的 19.2 / 19.3.1、15 的 20.7、132 的 5.4 与 140.2.1、23 的 5.28.2）在新旧数据里形态一致，不用改。摘要库各根同构（ACP 根没有 `conversation_parents` 表）；`source` 列出现 `CORTEX_TRAJECTORY_SOURCE_CLI`（桌面根 70 行，reader 不读该列）。
    - **2026-12-14 复检（App 2.40.0 / ACP 1.5.30 / CLI 1.5.30，588 库 / 13.9 万步）**：CLI 与 T3 embedded ACP 均升至 1.5.30，全库覆盖审计 PASS（0 未知项、0 守恒失败），同步更新 `ANTIGRAVITY_CENSUS_VERSIONS`。
    - **2026-12-12 复检（App 2.40.0 / ACP 1.5.29 / CLI 1.5.29，575 库 / 13.3 万步）**：全库覆盖审计 PASS（0 未知项、0 守恒失败）；桌面 App 2.40.0 将语言服务器日志由 `~/.gemini/antigravity/log/*.log` 迁至 `%APPDATA%/Antigravity/logs/language_server.log`，`coverage._agy_log_version` 已同步支持。`call_mcp_tool` 在 `status=5`（payload 裁剪）步骤回显无参数而保留原名属正常裁剪边界。
    - **2026-12-05 T3 ACP 复检（CLI/ACP 1.5.24 / App 2.32.0，493 库 / 12.1 万步）**：`paths.antigravity_roots()` 新增 `~/.t3/userdata/providers/antigravity/<hash>/antigravity-acp`，否则 T3 strong nativeThreadRef 全部误报 native_missing；实测 wiki 8/8 命中。`t3-code` MCP server 连字符在 wire 名中保留；usage field 12 是响应 id 副本；step 15 status 7 为 503 生成失败；step 132 status 9 为交互提问未决/中断，不计工具错误；`<t3_code_instructions>`/`Delegated task node:` 等注入 user-role 机器消息不计用户提问。
    - **2026-11-24 复检（CLI 1.5.16 / App 2.32.0，413 库 / 9.8 万步）**：①`conversation_parents` 表与单库 `parent_references`（普查时为空）已有数据——父指针四通道：summaries `parent_conversation_id` ∪ `conversation_parents` ∪ blob 字段 5（直父）/字段 6（根会话）→ `parent_references` 字段 6；`research` 子代理 118/127 例 par 列与 depth 全空挂、blob 仅字段 6 指根，2 例 blob 字段 6 误写自身靠 `parent_references`/`conversation_parents` 兜底；索引对「summaries 有行但 par 空且带 worker 信号」的行也读 db 指针。②`status.132=1` 结果未决瞬态并入 `_BACKGROUND_STATUS`（原会误计工具错误）；step 15 `status=6` 异步派发瞬态登记。③新工具 `finish`/`update_focus`/`update_steps`/`run_workflow` 均非写文件类，透传。
  - ⑥**T3 Code**（2026-12-21 复核，schema 至 migration #168；`desktop-last-started-version` 仍为 0.1.16-nightly.20261212.6106——此前 2026-12-14 复核 #137、0.1.16-nightly.20261212.6093 / #135）：新增元数据表 `pending_settle_scripts`（worktree 结算队列）/ `workflow_run_result_previews`（工作流结果预览缓存），新增信号项 `run_interrupt_result` / `system_notice`（均非工具调用，纳入 `_SKIP_ITEM_TYPES`），新增子代理空闲态 `item.status="idle"`（非错），新增动态工具 `invoke_subagent`（映射 `Task`）、`send_message`/`Run send_message`、`t3-code.tool_search`、`t3-code.html_preview`/`html_render`（均为非写文件控制/展示面）；**2026-12-14 实测漂移**：migration #136/#137 仅增删索引无表结构变化；外部 MCP 集成 `dynamic_tool` 新增结构化 `toolSource: {"key": "mcp:<server>", "kind": "integration"}` 并以 `<server>.<tool>` 命名（实测 `firecrawl.firecrawl_scrape`），`t3_reader._canonical_tool` 已按 `toolSource` 归一为 `mcp__<server>__<tool>`（与 Claude/Antigravity #28 对齐，内置 `t3-code.*` 保持控制面映射不变），`t3_coverage` 同步按 `toolSource` 登记外部 MCP 工具（无 `toolSource` 的未知工具仍报未知）；跨源 strong nativeThreadRef 对账全数命中无 `divergent`。未闭环：`otherUsage` 无缓存/模型拆分只能单列未归因 token。**2026-12-21 复核**：`desktop-last-started-version` 只在桌面端启动时改写（文件时间停在 12-12），不能当版本锚点——`effect_sql_migrations` 已到 #168，12-16 起的 31 条迁移是经 CLI/ACP 使用时装入的；覆盖审计改以迁移号为锚（`_T3_CENSUS_MIGRATION`，超过即提示重做结构对比，因为表名普查看不到新列与新 JSON 键）。新增 7 张非计量表，登记为已知忽略：`home_widgets`（#148，首页小组件）、`orchestration_v2_message_cjk_search` 及其 4 张影子表（#163，FTS5 CJK 全文索引，由 messages / threads 上的触发器维护）、`orchestration_v2_projection_turn_item_ordinal_buckets`（#168，回合项按 bucket 的条目计数缓存，触发器维护；两个层级各合计 10508，等于 `turn_items` 行数）。12-15 之后写入的 1 个新线程（4 个回合项 / 1 个 provider 回合）按行时间分桶做结构对比：计量表无新类型 / 状态 / 取值，只多了 `runs.workspacePreparation.worktreePath` 与 effect_outbox 的 `provider-session.detach` 等非计量内容。
  - ⑦**Devin 3.17.16（CLI 3000.17.16，schema v21 `window_tools`）**（2026-12-14 复核；2026-12-21：本机已卸载、无本地库，未复核）：覆盖审计 PASS（146,811 行、0 未知项、守恒全通过，schema 仍为 v21 `window_tools`）；2026-12-12 已修复 Fusion 会话 `sessions.model`（如 `fusion-claude-fable-5-2-medium-sidekick-swe-2-high`）无条件写入 `u.models` 导致的伪未计价模型污染——改为仅在无计量回合时回退 `sessions.model`，真实逐回合费用仍按每条消息 `generation_model` 精确分桶。

## 补充：旧 AGENTS.md 独有的数据源条目

> 以下条目来自旧 AGENTS.md（CLAUDE.md 的较早分叉，2026-10 已改为短索引文件）。其中 CLAUDE.md 原本没有的内容迁入此处；与 CLAUDE.md 重复的条目以后者为准，不再重复收录。

<a id="antigravity"></a>
### 原 AGENTS #33 Antigravity 数据格式（Google Antigravity CLI / 桌面 App / IDE）

- 会话存于 `~/.gemini/antigravity-cli`（CLI）/`antigravity`（桌面 App 2.0）/`antigravity-ide`（IDE）三根 + `~/.config/antigravity`（ccusage 对齐，未实测），同一 SQLite+protobuf 结构；每根会话索引在 `conversation_summaries.db`（表 `conversation_summaries` 含 `workspace_uris`、`last_modified_time` 等），会话详情在 `conversations/<uuid>.db`（`ANTIGRAVITY_DIR` / `ANTIGRAVITY_CLI_DIR` / `GEMINI_CLI_DIR` 重定位 CLI 基目录，`paths.antigravity_dir`）。发现 = summaries 库 + 直接 glob `conversations/*.db` 取并集按 conversation_id 去重（summaries 不可靠：CLI 与 GUI 混用时关 GUI 的 Language Server 会把子集刷回库、抹掉 CLI 行）；`~/.gemini/antigravity-backup/` 不扫。**cc-switch 隔离终端**（「以此供应商打开终端（环境隔离）」，2026-10-27 实测）把 agy 数据放在 `~/.cc-switch/agy/<provider_id>/antigravity-cli`，目录结构与默认根完全一致；`paths.antigravity_roots()` = 四个规范根 + cc-switch 全部 profile + T3 embedded ACP 根（设了上述环境变量则只认环境变量、不扫多根），`antigravity_reader._workspace_sessions` 跨根按规范化工作区合并成一张项目卡，同一会话 id 出现在多个根时只计一次（取 mtime 最新的文件）。Claude/Codex 等其他 app 的隔离目录布局尚无实测数据，未接入。

**2026-10-27 全量核对（34 个会话）**：①**并行工具调用**：step 15 字段 20 下可重复多个字段 7，`_extract_tool_calls` 逐个计（只取首个曾漏 490 次调用，含 185 次编辑/写入）；②**step 132 字段 5.4 回显原调用**（call_id/名/参数，与 step 15 逐字节一致、按调用顺序到达）——LOC 改为按结果裁决（#32）：结果成功（status 0/3/5）才回放，status 7 失败编辑（`Could not successfully apply`）不计；③**step status**：3=完成、5=完成但 payload 被裁剪（step 15 调用体清空、step 14 只剩 19.3.1 提问副本，实测仅 703d5cd2 前 178 步）、7=失败；status 5 不算工具错误，调用由结果回显补回，提问取 19.3.1；提问兜底扫描严格解码并拒控制字符，不再把 protobuf 片段当正文；④**上下文压缩 step 23** 是一次真实 LLM 调用，usage 只在步骤元数据 5.28.2、不进 `gen_metadata`（实测 82 次全漏，计入后成本 +2.7%）：按响应 id 与 gen 去重后计入，记录不带模型 → 按前一次生成的模型计价（推断），同时填 `compaction_count/compaction_turns`；⑤`manage_task` 是后台命令（`run_command` 异步，任务号 `<会话id>/task-N`，结果以 step 101 系统消息回传）的查看/停止，**不是子代理**，不再映射为 `Task`；⑥`/resume` 续写同一会话 id 的同一个 .db（无 idx 断档、无重复响应 id），按文件计会话正确；子代理表 `parent_references` 与摘要库子代理字段本机全空；⑦辅助 LLM 调用（安全监控 `sir_flash_lite`/`severe_internal_risks_agy`、会话标题生成）不写会话库，经代理供应商时实测全部失败，无隐藏成本。纯 Python 零依赖轻量 Protobuf wire format 解码器（`_parse_proto_fields`）解析 SQLite 中的二进制 blob：`gen_metadata` 存储权威逐生成 usage（`uncached_input`、`cached_input`、`total_output`、`reasoning`，每响应一条；字段 2 = 未命中缓存输入、5 = 缓存命中、3 = 输出（= 9 思考 + 10 回复）。**口径**：`input_tokens` 只记未命中部分、缓存命中单列 `cache_read_input_tokens`（`total_input` 才是二者之和）——2026-10-23 前曾把二者之和记进 `input_tokens`，缓存被计两遍且按全价计费，实测单会话 Token ×2、成本 ×7.7，修正后与 cc-switch 逐位一致；`peak_input_tokens` 仍取逐生成全量输入），`steps` 表存储事件流（`step_type==14` 用户消息/斜杠命令/纠错检测；`step_type==15` 工具调用，映射 `view_file`→Read, `write_to_file`→Write, `replace_file_content`→Edit, `run_command`→Bash 等；`step_type==132` 工具结果输出与 exit code 检测）。LOC 回放：Write 与 Edit 经同一 `_LocAccumulator` 计算真实净增代码行与自返工率。能力映射：支持 reasoning/reasoning_ratio/slash_commands/web_searches，Gemini 无独立缓存写计费因此 cache_write 标注不适用。只读模式（`mode=ro`）连接 SQLite 避免干扰正在运行的 CLI 进程。**只读连接出块即关**（2026-12-21）：`_connect_ro` 用 `contextlib.closing` 包一层——`sqlite3.Connection` 自己的 `with` 只管事务、不关连接，而连接处在引用循环里，只能等循环垃圾回收顺手清掉；在那之前库文件一直被 TCER 占着，官方 `agy conversations clean` 删它会报「文件正被另一个进程占用」，时好时坏（取决于垃圾回收跑没跑）。对照实验：占用方用改前代码读过库 → agy 删失败，做过 `gc.collect()` 或改用改后代码 → 立刻删成功。同样的「`with _connect(...) as con:` 不关」写法在 `devin_reader` / `opencode_reader` / `t3_reader` 里仍在——没有官方命令会删它们的库文件，暂未改，动这三个读取器时一并处理。⑧**ccusage #2026/#2027 三倍计数不适用**：同一 turn 的 usage 在库内有三份拷贝（`gen_metadata` field 4 + 同行 `retry_infos[0]` 镜像 + `steps` metadata field 9 `model_usage`），Gemini 经 ACP/localharness 时 usage 无 `response_id` 等 id 字段，ccusage 因同时读三处、去重失效而计 3x；TCER 只读 field 4（不解析 `retry_infos`；`steps` 只读 stype 23 压缩用量），按 issue 实际行形态合成复现（`tests/test_antigravity_reader.py::test_ccusage_2026_unkeyed_mirror_copies_count_once`）计 1x，无需行间去重；若将来读 `steps` 的 `model_usage` 或 `retry_infos`，必须先补去重。

- **omp 模型归属补充**（旧 AGENTS #26）：模型仅在产生真实 Token 的助手回合计入 `u.models`，避免初始切换或 400 报错的 0-token 模型变成看板「隐身模型」；全空会话回退当前模型。

## 历史与教训（数据源与 LOC）

- **重复计数是头号风险**：Claude 同一 API 响应被拆成多行重复携带 usage（实测 55.9%），Codex `token_count` 重复投递 `last_token_usage`（虚增 1.5–2.5%），rewind/重连会重发整段历史。凡新增数据源，先查「同一事件会不会被写多次」，再决定按 id 去重还是对累计量做差分。
- **只去重、不对累积快照求和**：Codex resume 的多个 rollout 是累积超集，取最完整一份，求和必然重复计 token。`session_index.jsonl` 等索引文件实测会 stale，不能当去重依据。
- **LOC 一律按「结果」裁决**：失败/被拒绝的 Edit 不得进入行增量（原 #32）；`originalFile` 的 F1 修正必须延迟一行处理，否则顺序错位导致修正丢失。replace_all 少计是已知边界，用「LOC 可信度」指标暴露，而不是偷偷补偿。
- **辅助用量别硬并**：omp `model_usage`、Pi 的 `compaction.usage` 等主对话外用量，并入会破坏 audit 的 `turn_stats_match_total`/`all_models_priced`，需先加辅助用量字段再谈。
- **别为了「数字好看」换口径**：Claude `turn_duration` 是整轮墙钟，不能用来算输出吞吐（`output_tps` 对 Claude 显示「不适用」）；`totalCostUSD` 取会话内最大值而非末条/求和（实测有非单调样本）。「不适用」比一个误导性的数字诚实。
- **脆弱的反解不要用**：Claude 项目目录编码把 `.`/空格折叠成 `-` 有损，不能从 key 反解 cwd，必须读会话 meta；读不到就不合并（宁可不合并，不错合并）。
- **格式漂移要有基线**：各源版本基线记在 `#version-baseline`，升级时先对照再改；无官方 schema 的源必须在文档里声明「字段假设未经上游核实」。
- **大小写/路径折叠**：Windows 盘符大小写会让同一项目出现两个目录，`project_hash_key` 在根内 casefold 折叠，跨根不合并。

跨源身份：provider_threads 的 `payload_json.nativeThreadRef` 与 subagents 的 `nativeTaskRef` 记录 T3 驱动的原生执行体。`kind=thread` 且 `strength=strong` 的引用才可自动缝合；`nativeTaskRef` 是 harness 内部任务 id，不是独立计量会话。`core/cross_source.py` 负责解析、验证本地命中（Devin sessions id、Claude JSONL stem、Antigravity conversation id）、逐执行体计量/LOC 对账，并向项目聚合提供显式扣减账本；它不隐藏或删除任一侧原始会话，绝不静默丢弃数据。
T3 机器编排消息：`<t3_code_instructions>`、`Delegated task node:delegated-task:`、`Context handoff (full_thread_summary):`、`[T3 Code: the agent ... not the user]` 是编排器注入 native harness 的 machine/user-role 消息，不是真人提问，user_input SSOT 与各源 reader 必须排除。跨源用户消息去重只在 exact text 且时间差 ≤2s 的回声上扣减，重复文案按 multiset 逐条匹配。
计量对账语义：T3 `inputTokens` 是 gross input，cache creation/read 是子集；部分 provider 投影会把 cache-read 并入 input 而不填 `cachedInputTokens`。因此若「净输入+缓存读」合计、缓存写与输出与原生源完全一致，应分类为 `native_detailed`（总量一致、原生源缓存/成本拆分更精确），不是 divergent。若原生四项计费 Token 逐字段不小于 T3 且至少一项更大，分类为 `native_covering`：strong ref 已证明 T3 段属于同一原生会话，T3 已计量部分可扣，原生额外消耗保留。除此之外四项不一致才标 `divergent` 并禁止自动扣减。分段成本归因还必须带线程默认 modelSelection 兜底；否则空模型桶会按 default 价高估扣减成本。
计数语义：T3 root 是「编排任务」，native session 是「执行体」，两者不是同一计数单位，不能相互加减冒充会话数。项目聚合中任务数 = T3 根任务 + 未链接进 T3 的可见原生会话；执行体数 = 可见原生会话 ∪ T3 strong nativeThreadRef 证明存在的执行体（`core/cross_source.task_execution_counts`）。该口径是当前过滤范围内的显式账本：T3 根被过滤/隐藏时，可见 native 侧不会假装仍知道完整编排拓扑。
LOC 跨源对账：`turn_items.provider_turn_id` 可把 `file_change` 精确归因到 provider thread/nativeThreadRef；child thread 的 direct file_change 则归属该执行单元。T3 diffStr 与原生工具回放是同一执行体的两种投影，但行数可能因 diff 表示/截断/子代理折叠而不一致；已实测 Claude memory 写入还会因 harness 事后 stamping metadata 行而本质不同。Antigravity 大文件写入还常出现 T3 `file_change` 有 strong `nativeItemRef` 但 `diffStr` 为空：这些行贡献 0 行 T3 LOC，只解释 scalar divergence，不产生重复。因此跨源去重分两级：整行 added/deleted 完全一致可全扣；否则只扣 T3 非空 diff 与原生成功 Write 事件在 strong call id、路径、added/deleted 三者上精确一致的部分。其余不扣、不按比例摊、不用时间或文件名猜测。
