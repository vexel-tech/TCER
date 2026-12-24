# 发版与运维（release-ops）

> 发版必须同步手写仓库根 `RELEASE_NOTES.md` 与 `doc/RELEASE_NOTES.md` 详细中文说明，不能只丢提交记录。
> **发版必须先把 `Cargo.toml`（`[workspace.package].version`）与 `crates/tcer-desktop/tauri.conf.json` 的 `version` bump 到与 tag 一致再打 tag**。CI 打包时的 stamp 是同一值的冗余保险。
> **硬规则：每次发版 `RELEASE_NOTES.md` 与 `doc/RELEASE_NOTES.md` 仅保留当前本版本内容，严禁附带或累加历史版本说明**（CI `.github/workflows/build-release.yml` 直接以 `doc/RELEASE_NOTES.md` 全文作为 GitHub Release 正文）。

> 本节自 CLAUDE.md 迁移而来（2026-10 瘦身）：CLAUDE.md 只保留一行硬规则，完整细节、实测数据与历史缘由在此。条目前缀「原 #N」= 瘦身前 CLAUDE.md 的「关键注意事项」编号，可据此追溯。

<a id="update-config"></a>
### 原 #30 检查更新 / 直接更新 / 配置存储

- （opt-in 联网 + 绿色便携）：
  - ①**配置存储** `core/app_dirs.prefs_dir()` 统一 TCER 自有配置（`tcer_ui.json` / `tcer_upload.json`），发布版（`sys.frozen`）优先 **exe 同目录**（便携，删 exe 即净）、不可写回退 `~/.tcer/`、源码运行用 `~/.tcer/`，**不再用 `~/.claude/`**（那是 Claude Code 的目录），旧位置 `~/.claude/tcer_*.json` 首次启动自动迁移；
  - ②**检查更新** `core/update_check` 纯标准库查 GitHub Release latest（失败静默返回 `None`）+ `render_notes` 清理 markdown 供 Tk 展示（去 `##`/反引号/粗体，列表转 `•`），opt-in 联网仅查公开 Release、**不发送用户数据**（区别于上传 #3），启动检查默认值随运行形态（发布版 `frozen` 默认开、源码默认关），用户在「工具」菜单切（存 `ui_prefs['check_update_on_start']`）；
  - ③**直接更新** `core/updater`（仅发布版 `frozen`）：`asset_for_current_platform` 选包 + `download` 流式下载（进度回调）+ `apply_and_restart` 平台替换（Windows 生成 `updater.bat` 轮询删旧 exe→move 新→重启→自删，`mbcs` 编码兼容中文路径、绕过运行中 exe 锁；mac 覆盖二进制 + `xattr` 清 quarantine + 重启），**调用后须立即 `SystemExit`**；`UpdatePopup` 发布版且有平台包时显示「立即更新」（`controller.start_self_update` 后台下载，进度经 `root.after` 回主线程），否则回退「前往下载」。

## 历史与教训（发版）

- **Release Notes 只留当前版本**：`RELEASE_NOTES.md` 与 `doc/RELEASE_NOTES.md` 每次发版必须覆写为仅含本版本说明，不得保留历史版本段落（否则 GitHub Release 与客户端更新弹窗会把历史版本一并展示）。
- **配置不再放 `~/.claude/`**：那是 Claude Code 的目录；发布版配置放 exe 同目录（便携），不可写回退 `~/.tcer/`；旧位置首次启动自动迁移。
- **opt-in 联网只查公开 Release、不发用户数据**，与上传（#3 例外）严格区分；启动检查默认值随运行形态。
- **自更新调用后必须立即 `SystemExit`**；Windows 用 `updater.bat` 绕过运行中 exe 锁，`mbcs` 编码兼容中文路径。
- **只保留 `main` 一条分支**（2026-12-22 用户裁决）：不开发功能分支，改动直接提交到 `main`；发版即「发版说明 + 版本串 bump」提交到 `main` 后打 tag 推送（当时的 `feat/official-delete` 已快进并入 `main` 并删除，本地与远端都只剩 `main`）。
- **改工作流文件需要 `workflow` 权限**（2026-12-22 实测）：本机 git 对 GitHub 的凭据早已配置为走 `gh`（`~/.gitconfig` 的 `credential.https://github.com.helper` = `gh auth git-credential`），而 `gh` 登录时的范围里没有 `workflow`，推送含 `.github/workflows/` 改动的提交会被拒（`refusing to allow an OAuth App to create or update workflow … without workflow scope`）。一次性补上：`gh auth refresh -h github.com -s workflow`（需本人交互授权），之后普通 `git push` 即可。`gh auth status` 的 Token scopes 含 `repo` 与 `workflow` 就够这个仓库的日常操作（推送、打 tag、发版、触发与查看构建、读 Release）；其余范围（删库、组织管理、包、通知等）用不到，不必加。排查凭据来源时看全局配置，别只看系统级的 `credential.helper`。
- **构建工作流的 Actions 用 Node 24 版本**（2026-12-22 升级，`workflow_dispatch` 实测通过）：`actions/checkout@v7` / `setup-python@v7` / `upload-artifact@v7` / `download-artifact@v8` / `softprops/action-gh-release@v3`。落后的大版本会让每次构建报「Node.js 20 is deprecated」警告。跨大版本升级前逐个读 release notes，并按新版 `action.yml` 核对本工作流用到的参数仍在；推到 `main` 后用 `gh workflow run build-release.yml --ref main` 验证（只出构建产物、不发 Release），再看各作业的 annotations 里是否还有 warning。
