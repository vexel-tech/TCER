# TCER v3.1.6 更新说明

本版将桌面端全部本地配置、AI 文档库与缓存收敛为单文件 SQLite `~/.tcer/tcer.db`，彻底消除绿色单文件运行时的目录文件污染，并将日常发版流水线提速为默认仅打 Windows 桌面便携版。

## 单文件状态存储（`~/.tcer/tcer.db`）

- **7 个散落 JSON 合为 1 个 SQLite 文件**：界面偏好、团队上传配置、模型接口配置、AI 文档库、隐藏会话与 TypeSafe 缓存统一收纳到 `~/.tcer/tcer.db`（`DELETE` 日志模式，无 `-wal`/`-shm` 伴生文件），单条周报写入或窗口尺寸更新均不再整份重写大文件。
- **单文件 `.exe` 零污染**：默认统一使用 `~/.tcer/tcer.db`，把 `.exe` 直接放在桌面或下载目录也不会在旁边生成任何文件；仅在显式设置 `TCER_PORTABLE=1` 或 `.exe` 同目录放置 `.tcer-portable` 标记文件时才写入 `.exe` 同目录。
- **自动无损合并迁移**：首次启动时在单事务内自动导入 `~/.tcer/tcer_*.json`、`.exe` 同级目录遗留的 `tcer_*.json` 以及旧版 `~/.claude/tcer_*.json`，保留全部历史配置与周报；升级完成后可放心删除桌面遗留的旧 `tcer_*.json`。

## 发版流程提速

- **日常标签默认仅构建 Windows 桌面版**：推送 `v*` 标签默认只跑 `windows-latest` 并产出 `TCER-windows-x64-vX.Y.Z.exe`；需要 macOS / Linux 桌面端或团队服务端时，可通过 GitHub Actions `workflow_dispatch` 选择 `scope=all` 按需补打。
