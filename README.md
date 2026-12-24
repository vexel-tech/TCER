![Fable 5 Verified](img/Fable-5_Verified.png)

<p align="center">
  <img src="img/tcer_logo.png" width="200" alt="TCER">
</p>

# TCER v3.0

> **Token-to-Code Efficiency Ratio** — 基于本地真实会话回放的 AI 编程效率精密观测台

基于 **Rust 遥测内核（`tcer-core`）+ Tauri v2 + React 19（Workbench 3.0 精密暗色观测台）** 构建，纯离线运行、零 git 依赖，多维度量化「每消耗多少 Token 与成本、产出多少有效代码与返工」。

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

### 方式一：下载预编译桌面版（零环境依赖）

从 [Releases](https://github.com/vexel-tech/TCER/releases) 下载对应平台产物：

- **Windows**：`TCER-windows-x64-v3.0.0.exe`（绿色单文件便携版，双击即用，配置优先存于同目录）
- **macOS（Apple Silicon）**：`TCER-macos-arm64-v3.0.0.zip`（解压得 `TCER.app`；首次打开可在 Finder 右键 → 打开，或执行 `xattr -dr com.apple.quarantine /路径/TCER.app`）
- **Linux**：`TCER-linux-x64-v3.0.0`（`chmod +x` 后运行）

### 方式二：从源码构建与开发

环境要求：Rust stable（Edition 2024）、Node.js ≥ 22、`pnpm`。

```bash
pnpm install
pnpm -r typecheck && pnpm -r build
cargo test --workspace
cargo run -p tcer-desktop          # 启动桌面端
cargo run -p tcer-server           # 启动 Axum 团队服务端 (http://127.0.0.1:8890)
cargo run -p tcer-audit -- --ci    # 运行本地会话闭环审计
```

## 核心特性

- **6 组 89 项指标唯一真理源（SSOT）**：Rust 内核统一格式化，白色字体代表实测真值、琥珀色代表含基准参考值；对不支持的数据源严格显示「不适用」。
- **编排流专属工作台**：完整呈现多执行器调度链路（如 `Claude Code → Antigravity → Codex`）、层级委派节点耗时/成本，以及跨平面对账抽屉。
- **双平面项目聚合**：按规范化真实工作区目录合并同一工程在所有工具下的活动，并列展示「原生平面总计」、「编排流重叠扣除」与「去重后真实总计」（比率恒按 `Σ分子 ÷ Σ分母` 重算）。
- **虚拟化取证级会话转录器 2.0**：万级回合 60fps 流畅滚动、左侧异常/变更标记轨、非可选行号的代码 Diff 阅读器、续聊 CLI 一键复制与 Markdown 导出。
- **纯离线洞察 + 显式 Opt-in 相空间动力学**：内置零幻觉规则诊断与可复制 `CLAUDE.md` 约束建议；可选接入 OpenAI 兼容 LLM 或 TypeSafe Jev 渲染 2D Waddington 势能地形图（每次外发均经不可跳过的明文载荷确认门禁）。
- **Axum 团队服务端与概念对齐（红线 R1–R5）**：`tcer-server` 单二进制提供团队 ROI 看板、分层 Bootstrap 决策实验室与满足 R1–R5 隐私红线的团队概念对齐中心。

## 文档索引

- [项目规格与关键不变量](AGENTS.md)
- [工作区架构与模块设计](doc/architecture.md)
- [各源数据格式与对账规则](doc/data-format.md)
- [指标公式与计价算例](doc/metrics.md)
- [Workbench 3.0 视觉规范](doc/style.md) · [前端交互说明](doc/gui-notes.md)
- [LLM 解读、相空间动力学与术语库](doc/llm-layer.md)
- [团队服务端手册](server/README.md) · [概念对齐设计](doc/concept-alignment-server.md)

## 许可

MIT
