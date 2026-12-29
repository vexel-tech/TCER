![Fable 5 Verified](img/Fable-5_Verified.png)

<p align="center">
  <img src="img/tcer_logo.png" width="200" alt="TCER">
</p>

# TCER v3.1.0

> **Token-to-Code Efficiency Ratio** — 基于本地真实会话回放的 AI 编程效率精密观测台

TCER 从本地 AI 编程助手的会话记录中回放工具调用，统计 Token 用量、估算成本、净增行数和返工情况。核心指标 **TCER** 表示每百万 Token 对应的净增行数。分析在本机完成，无需 Git 历史。

## v3.1.0 更新

- **Quiet Obsidian 客户端界面重构**：采用无边框一体化窗口、深色高对比排版、自定义界面/等宽字体与字号设置，以及全局深色两行悬浮提示。移除网页式彩色左边框、文本箭头与中点拼接。
- **侧栏默认「今天」与多项目瞬切**：默认按「今天」展示并支持跨自然日自动滚转；支持同时展开多个项目并在后台预解析，通过桌面端工作区缓存实现已解析项目零等待切换；通用路径消歧准确区分同名工作区。
- **视图聚焦与文档归档**：「工作周报」升级新增「AI 文档库」承接本地保存的 AI 生成文档，「会话产物」专注外部会话文件；重构「工具」统计视图并精简「对话」工具栏；移除 `···` 菜单，改为独立圆形更新入口与统一「设置」弹窗。

详见[本版发布说明](RELEASE_NOTES.md)。

## 双平面数据源架构（Two-Plane Architecture）

- **平面一：原生执行平面（6 大直接执行器）**
  - **Claude Code**（`~/.claude` · 含自定义根与 1h 缓存 TTL 溢价分档）
  - **Codex**（`~/.codex` · 线程族折叠与 `.jsonl.zst` 原生流式解压）
  - **OpenCode**（`opencode.db` · SQLite 部件流回放）
  - **Oh My Pi / omp**（`~/.omp` · 子代理折叠与快照回退）
  - **Pi**（`~/.pi` · 原生推理与自报吞吐率）
  - **Antigravity**（`~/.gemini/antigravity*` · 多根只读 SQLite + Protobuf 解码 + `brain/` 产物索引）
- **平面二：编排流平面（Orchestration Flows，独立一级类别）**
  - **T3 Code**（`~/.t3/userdata/statev2.sqlite` · 跨执行器委派任务树 DAG、计量完整度徽标、`otherUsage` 未归因账本、与本地原生执行会话双向对账及一键跳转）

## 快速开始

### 方式一：下载预编译桌面版

从 [Releases](https://github.com/vexel-tech/TCER/releases) 下载对应平台产物：

- **Windows x64**：`TCER-windows-x64-v3.1.0.exe`，单文件便携版，配置优先保存在程序所在目录。
- **macOS（Apple Silicon）**：`TCER-macos-arm64-v3.1.0.zip`，解压后打开 `TCER.app`。
- **Linux x64**：`TCER-linux-x64-v3.1.0`，使用 `chmod +x` 添加执行权限后运行。

首次启动后，在「工作台」选择项目查看汇总，单击会话查看指标，双击阅读对话。按 `Ctrl+K` 搜索工作区、会话或文件。使用 T3 Code 时，进入「编排流」查看委派任务，进入「聚合」查看扣除重叠后的项目总计。

**如何读数**：无用量记录时，成本和总 Token 显示「不适用」。带「≥」的数值表示已知下限。未归因 Token 单独列出，无法确认执行成功的动态补丁不推算行数。一个 Antigravity 会话可从多个工作区打开，项目聚合和周报只统计一次。

### 方式二：从源码构建与开发

构建环境采用 Rust stable（Edition 2024）、Node.js 24、pnpm 12.21.0 和对应平台的 Tauri v2 构建依赖。项目构建和审计无需 Python 环境。请先完成前端构建，再启动 Rust 测试。

```bash
pnpm install --frozen-lockfile
node --test web/apps/desktop/tests/*.test.mjs
pnpm -r typecheck && pnpm -r build
cargo test --workspace --locked
cargo run -p tcer-audit -- verify-golden
cargo run -p tcer-desktop          # 启动桌面端
cargo run -p tcer-server           # 启动 Axum 团队服务端 (http://127.0.0.1:8890)
```

### 工作区清理

`cargo clean` 清理 Rust 构建结果。前端生成目录为 `web/apps/desktop/dist/` 和 `web/apps/server/dist/`，Tauri 生成目录为 `crates/tcer-desktop/gen/`。清理前端资源后需重新执行 `pnpm -r build`。

仓库根目录的 `dist/` 可能包含本地便携包、配置和报告，请单独保留。审计使用的历史黄金快照随源码提交，不能当作缓存删除。

### 用本机会话验证

```bash
cargo run -p tcer-audit -- --list
cargo run -p tcer-audit -- --coverage --source all -q
cargo run -p tcer-audit -- --all-projects --top 0 --strict-pricing -q
```

覆盖普查会区分「通过」「无样本」和「失败」。最后一条命令逐项目核对所有会话、代码行数与计价，耗时取决于数据量。比对两次结果时建议使用同一份静态输入，避免运行中的会话在两次读取之间继续增长。

## 核心特性

- **6 组 89 项指标唯一真理源（SSOT）**：Rust 内核统一格式化，白色字体代表实测真值、琥珀色代表含基准参考值；对不支持的数据源严格显示「不适用」。
- **编排流专属工作台**：完整呈现多执行器调度链路（如 `Claude Code → Antigravity → Codex`）、层级委派节点耗时/成本，以及跨平面对账抽屉。
- **双平面项目聚合**：按规范化真实工作区目录合并同一工程在所有工具下的活动，并列展示「原生平面总计」、「编排流重叠扣除」与「去重后真实总计」（比率恒按 `Σ分子 ÷ Σ分母` 重算）。
- **会话转录与代码审阅**：长列表按可见范围渲染。可按异常、压缩或文件变更定位回合，复制代码时不带行号，并可导出 Markdown。
- **纯离线洞察 + 显式 Opt-in 相空间动力学**：内置零幻觉规则诊断与可复制 `CLAUDE.md` 约束建议；可选接入 OpenAI 兼容 LLM 或 TypeSafe Jev 渲染 2D Waddington 势能地形图（每次外发均经不可跳过的明文载荷确认门禁）。
- **Axum 团队服务端与概念对齐（红线 R1–R5）**：`tcer-server` 单二进制提供团队 ROI 看板、分层 Bootstrap 决策实验室与满足 R1–R5 隐私红线的团队概念对齐中心。

## 文档索引

- [项目规格与关键不变量](AGENTS.md)
- [构建、发版与便携配置](doc/release-ops.md)
- [工作区架构与模块设计](doc/architecture.md)
- [各源数据格式与对账规则](doc/data-format.md)
- [指标公式与计价算例](doc/metrics.md)
- [Workbench 3.0 视觉规范](doc/style.md) · [前端交互说明](doc/gui-notes.md)
- [LLM 解读、相空间动力学与术语库](doc/llm-layer.md)
- [团队服务端手册](server/README.md) · [概念对齐设计](doc/concept-alignment-server.md)

## 许可

MIT
