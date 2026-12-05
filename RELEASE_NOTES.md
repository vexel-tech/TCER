# TCER v2.2.1 更新说明

## 性能：全源扫描解析加速

八个数据源（Claude / Codex / OpenCode / omp / Pi / Antigravity / Devin / T3）的扫描解析层全部重构提速：

- **Claude**：JSONL 二进制直读，解析层提速 2.5 倍（端到端扫描约 1.4 倍）
- **Devin**：SQLite blob 直取跳过字符串物化，大会话扫描提速 1.5 倍
- **Antigravity**：protobuf 线格式解析器 fast-path，204MB 大会话扫描提速 1.4 倍
- **T3**：解析层提速 1.8 倍；omp / Pi / Codex / OpenCode 同模式接入

首次引入可选加速依赖 msgspec（C 实现的 JSON 解码器）：打包版自动携带；源码运行可选 `pip install -r requirements.txt` 提速，未安装时自动回退标准库——**正确性完全不依赖它，只影响速度**。所有路径在解码失败时回退 legacy 语义，数值结果与改造前逐字节一致（全量测试 1438 项 + 各源独立重算审计验证）。

## 修复

- **源码运行不再误报「有新版」更新弹窗**：仓库内版本串是静态的，源码 checkout 领先 Release 时被错误提示「升级」到旧于自己的版本；非打包运行下启动自动检查不再弹窗（手动检查不受影响），发布版用户不受影响
- **Devin role fast-path 非 ASCII 字节正确回退全量解析**（code review 发现）

## 一句话总结

全源扫描提速 1.4–2.5 倍，并修复源码运行被错误提示升级的问题。
