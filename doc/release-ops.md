# 构建、发版与便携配置

## 发布前

1. 在 `main` 上同步根 `Cargo.toml` 的工作区版本、`Cargo.lock` 中四个内部包、桌面端 `tauri.conf.json` 和根目录及三个前端包的 `package.json`。确认版本与待发布标签去掉前缀 `v` 后一致。
2. 手写中文发布说明，覆盖根目录和 `doc/` 下的两份 `RELEASE_NOTES.md`。两份内容须相同且只含本版本。用 `git diff --no-index RELEASE_NOTES.md doc/RELEASE_NOTES.md` 检查。
3. 按 [README](../README.md) 的顺序安装依赖、运行前端测试和类型检查、构建前端、运行 Rust 工作区测试和黄金快照校验。核心计量变更还需执行 [本地审计](../AGENTS.md)。
4. 检查暂存差异，排除配置、原始会话、私人审计报告和构建产物。提交后让附注标签与发布提交指向同一版本，再推送分支和标签。已发布标签保持不变。

## 云端打包

[Build Release](../.github/workflows/build-release.yml) 使用 Node 24、pnpm 与 Rust stable。日常推送 `v*` 标签默认仅构建 Windows x64 桌面便携版（`TCER-windows-x64-vX.Y.Z.exe`），从标签写入 Cargo 和 Tauri 版本，并以 [本版发布说明](RELEASE_NOTES.md) 发布 Release。需要 macOS / Linux 桌面端或团队服务端二进制时，通过 `workflow_dispatch` 选择 `scope=all`（可填 `release_tag` 附加到既有 Release）按需构建。确认发布任务成功并核对附件后再宣布下载可用。

<a id="update-config"></a>
## 更新与本地配置

- [updater.rs](../crates/tcer-core/src/updater.rs) 负责检查版本、选择平台附件、下载与替换。修改附件名时同步核对工作流、更新器和 README 的下载说明。
- [app_dirs.rs](../crates/tcer-core/src/app_dirs.rs) 优先读取非空的 `TCER_PREFS_DIR`。发布版会尝试写入可执行文件所在目录，默认避开 Cargo 构建目录、macOS 应用包内部和系统目录，回退位置为 `~/.tcer/`。
- 首次迁移（非 `TCER_PREFS_DIR` 覆盖时）只在目标文件不存在时复制原件并保留源文件：便携目录与 `~/.tcer/` 不同时优先补迁 `~/.tcer/` 下的 `tcer_*.json`（含 LLM 配置与 AI 文档库），再回退补迁旧目录 `~/.claude/` 下的 `tcer_ui.json` 与 `tcer_upload.json`。验证迁移时使用隔离目录。
