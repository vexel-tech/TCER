<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="img/tcer_hero_dark.png">
    <source media="(prefers-color-scheme: light)" srcset="img/tcer_hero_light.png">
    <img src="img/tcer_hero_dark.png" width="100%" alt="TCER — Token-to-Code Efficiency Ratio">
  </picture>
</p>

<p align="center">
  <sub>
    <a href="https://github.com/vexel-tech/TCER/releases">下载</a>
    &nbsp;&nbsp;&middot;&nbsp;&nbsp;
    <a href="RELEASE_NOTES.md">更新日志</a>
    &nbsp;&nbsp;&middot;&nbsp;&nbsp;
    <a href="doc/metrics.md">指标口径</a>
    &nbsp;&nbsp;&middot;&nbsp;&nbsp;
    <a href="server/README.md">团队服务端</a>
  </sub>
</p>

<br>

**TCER** 是一款纯离线 AI 编程效率计量观测台。它直接回放本机原始会话日志——零依赖 Git、零后台联网——精确还原逐模型账单、缓存净省、净增代码行与自返工率。核心指标 **TCER** 计量每百万计费 Token 产出的净增代码行数；数据缺失时标示「不适用」或下限 `≥`，绝不编造数字。

<br>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="img/tcer_architecture_dark.png">
    <source media="(prefers-color-scheme: light)" srcset="img/tcer_architecture_light.png">
    <img src="img/tcer_architecture_dark.png" width="100%" alt="TCER 双平面纯离线回放架构">
  </picture>
</p>

<br>

### 安装

前往 [Releases](https://github.com/vexel-tech/TCER/releases) 下载对应平台的原生二进制（Windows 为单文件绿色便携版）：

- **Windows x64** — `TCER-windows-x64-v3.1.4.exe`
- **macOS Apple Silicon** — `TCER-macos-arm64-v3.1.4.zip`
- **Linux x64** — `TCER-linux-x64-v3.1.4`

或从源码运行（需 Rust stable · Node.js 24 · pnpm 12.21.0 · Tauri v2 依赖）：

```bash
pnpm install --frozen-lockfile
pnpm -r typecheck && pnpm -r build
cargo run -p tcer-desktop
```

### 文档

[架构设计](doc/architecture.md) · [数据格式与对账](doc/data-format.md) · [指标与计价](doc/metrics.md) · [视觉与交互](doc/style.md) · [语义解读与术语库](doc/llm-layer.md) · [团队服务端](server/README.md) · [概念对齐红线](doc/concept-alignment-server.md) · [开发与审计指南](AGENTS.md)

<br>

<p align="center">
  <sub>MIT</sub>
</p>
