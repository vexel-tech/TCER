# TCER v2.2.2 更新说明

## 模型价格表与数据源漂移同步

- **上游模型新增与调价**（`model_pricing.json` 376 → 387 条）：新增 `gpt-6.3-astra`、`gpt-6-cyber`、`glm-5.4`、`minimax-m4`、`qwen4-35b-a3b`、`step-5`、`longcat-2.5`、`hy4` / `hy4-flash`（含 `hunyuan-hy4` 别名）；按厂商现行价校准 `gpt-5.6` 系列、`gemini-4-argon` / `gemini-4-carbon`、`gemini-2.5-pro`、`step-5-preview` 等 14 条价目。
- **六源最新格式适配**（2026-12-12 基线，覆盖审计未知项清零）：
  - **Claude**（2.1.341 / CLI 2.1.346）：跳过新增 `api-request-route` 路由元数据记录
  - **Codex**（0.174.0 / CLI 0.177.3）：过滤机器编排注入消息，采集 `thread_settings_applied` 配置与模型信息
  - **Devin**（3.17.16 / CLI 3000.17.16）：`sessions.model` 仅在无计量回合回退，避免 Fusion 包装名污染模型统计
  - **T3 Code**（0.1.16-nightly.20261212）：跳过 `run_interrupt_result` / `system_notice`，将 `invoke_subagent` 归入 `Task`
  - **omp**（19.5.1）与 **Antigravity**（2.40.0 / CLI 1.5.29）：同步覆盖审计登记表

## 桌面端性能与界面修复

- **大幅压减 Win32 控件与重绘卡顿**：启动期不再预建隐藏页签改为按需懒加载；重构 `MetricPanel` / `SessionColumn` 减少子 HWND 创建；窗口切换与列表刷新接入 Windows `WM_SETREDRAW` 挂起重绘，消除整屏黑块与闪烁。
- **修复侧栏扫描态与空态裁切**：后台扫描期间独立显示「正在扫描项目…」，不再先闪「未发现会话」；空态说明改由 Canvas 按栏宽自动折行，不再左右截断。
- **样式规范收口与文案精简**：修补深色下拉框/滚动条外观、移除违规「关闭」按钮并补全 `test_style_contract.py` 护栏；清理界面、洞察与 LLM 提示词里的套话与夸饰表达。

## 服务端（概念对齐）

- 团队概念对齐闭环加固：多源语料归一化与子代理硬隔离、四级精度误解代价守恒校准、上下文覆盖三态与 Bootstrap 前后对比、术语导出与导入预检增强。

## 一句话总结

同步 12 月模型价目与六源最新格式，重构桌面端渲染压减卡顿闪烁，并收口样式与文案。
