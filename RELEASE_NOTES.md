# TCER v2.2.3 更新说明

## 会话 / 项目删除：改为官方命令优先

- **有官方删除命令的一律交给官方命令执行**，确认框写明将执行的命令与数量：Claude Code 项目级 `claude purge -y <工作目录>`、Codex `codex delete --force <线程 id>`、Antigravity CLI `agy conversations clean --yes <会话 id…>`。直接删文件会在各工具自己的索引里留下悬空条目（`~/.claude.json` 项目残留、Codex 线程行、Antigravity 会话目录库），官方命令会一并同步。
- **官方没有命令但允许直接删的，仍由 TCER 直接删，范围对齐官方**：Claude 单会话（现在连同后台任务与调试日志一并清理）、omp / Pi、OpenCode、Devin 本地。本机没装官方命令或版本过旧时回退为直接删除，结果里写明原因。
- **没有官方删除途径的不再代删**：Antigravity CLI 根以外的会话（桌面 App / IDE / T3 托管 / cc-switch 隔离根），右键显示「无法删除…（没有官方删除途径）」，说明框写明原因与可去的入口，会话照常显示。此前直接删库文件，应用重建目录库时会把它复活成孤儿条目。Antigravity CLI 会话的产物目录（`brain/<会话 id>/` 下的计划、总结）按官方规则保留。
- **官方命令执行失败不回退为直接删除**，结果以官方输出为准；Antigravity 批量删除分批执行，后一批失败不影响前面已删除成功的汇报。
- **界面**：确认框的数量按实际会走的路径统计；单会话的官方命令删除在后台线程执行，命令行卡住时窗口不会「未响应」；删除结果改用非模态气泡呈现。

## 修复

- **复制后的「已复制」提示不显示**：状态栏接口不匹配，提示在回调里静默报错。现已修复，导出完成、打开会话记录、删除结果等提示走同一通道。
- **删除会话后紧跟弹出「分析出错」**（Codex / omp / Pi）：界面拿扫描时的旧文件列表重新分析，打开了已删除的文件。现已过滤。
- **Antigravity 会话库被 TCER 占用**：读取后没有关闭数据库连接，官方 `agy` 删除会因此时好时坏地失败。现已读完即关。

## 模型价格表（387 → 414 条）

- **新增 27 条**：
  - Anthropic `claude-opus-5-6` / `claude-sonnet-5-6`；Google `gemini-helium`（含 Antigravity 写法 `gemini-4-helium`）；OpenAI `gpt-6-rosalind`
  - Mistral Small 4（`mistral-small-4-0-26-03` / `mistral-small-2603`）、Mistral 5 Flash、Mistral 5 Nano；MiniMax `minimax-m4-highspeed`；`doubao-seed-2-2-turbo`
  - Meta Muse 全系（`muse-wonder-1.0`、`muse-spark-1.1` ~ `1.3` 及 Contributor 档、`muse-ember-1.0` / `1.1`）；Amazon `ergo-1.0`（含两个别名）；Thinking Machines `inkling-2-small` / `inkling-2-mini`；`subq-savant-1.4`；百度 `ernie-5.5-flash-preview`
- **按厂商官方页校准 13 条**：
  - `gemini-3.5-flash`（官方已弃用并路由到 3.6 Flash）、`step-3.7-flash`、`mistral-small-4`、`inkling`（补缓存读价）
  - Qwen 六条：`qwen3.6-plus` / `qwen3.6-flash` / `qwen3.5-plus` / `qwen3-coder-flash` 由 OpenRouter 折扣价改为阿里云国际站挂牌价，`qwen3.7-max` / `qwen3.7-plus` 补齐缓存读写价。兼有隐式与显式缓存时，缓存读取隐式命中价、缓存写取显式创建价
  - `hy4` / `hunyuan-hy4`（腾讯现行五折价，2027-01-01 恢复原价）、`longcat-2.0`（美团现行限时优惠价）
- 促销价的恢复日期与多轨价写在条目注解里，价表悬浮可见。

## 数据源适配（2026-12-21 基线，八源覆盖审计未知项清零）

- **Claude Code 2.1.353**：新增的 `call-started` 标记记录与一批元数据键不携带用量，读取器已登记忽略，计量不变。
- **T3 Code（schema migration 168）**：外部 MCP 集成工具按 `toolSource` 归一为 `mcp__<server>__<tool>`，与 Claude / Antigravity 口径一致；新增的元数据表已登记。
- **omp 19.6.0 → 19.7.0**：识别 `ThinkingLevel.Persistent` 推理档与 `/precise` 互斥模式（不计入计划模式次数）；19.7.0 新增的 shell 命令改动记录等元数据不影响计量。
- **Antigravity CLI / ACP 1.6.1 · 桌面 App 2.42.0**：全库复核通过，只有嵌套元数据字段新增，读取路径不变。
- **Codex**：会话数据仍为 0.174.0 格式；0.175 及以上版本写出的会话尚无样本，未实测。

## 指标说明

- **「工具错误率」悬浮提示补充各源口径**：Codex / Antigravity / T3 / Devin 把命令非零退出计为出错（测试没跑过也算）；Claude / omp / Pi / OpenCode 只认工具自己标记的错误，命令非零退出不计。跨源比较时须知。

## 内部

- GUI 冒烟测试改在不可见桌面上运行：不再弹窗、抢焦点或覆盖剪贴板；修复两处偶发的测试卡顿与失败。
- 覆盖审计登记表补齐 Claude / T3 的新增类型；审计范围维持只盯指标相关维度，版本前进后另做新旧结构对比。

## 一句话总结

会话 / 项目删除改为官方命令优先并修复三处反馈与占用问题，价表同步至 12 月下旬（387 → 414 条），并适配 Claude Code、T3 Code、omp 的最新记录格式。
