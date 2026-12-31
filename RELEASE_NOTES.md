# TCER v3.1.8 更新说明

本版为从旧版本一路升级上来的老用户增加一次性后台自动清理，在严格校验 `tcer.db` 迁移完整性后，自动清除历史残留的旧版解析缓存与散落配置文件。

## 老用户历史残留自动瘦身

- **先校验后清理，零数据风险**：发布版启动后在独立后台线程（不阻塞界面）执行一次性迁移复核与 `PRAGMA quick_check` 完整性检查，仅在确认当前 `tcer.db` 完好且全部历史数据已安全落盘后，才按严格白名单清理旧文件。
- **自动清除旧版缓存与冗余配置**：
  - 清理旧版 `AppData\Roaming\tcer\scan-cache`、`scan-cache-rs`（及 macOS/Linux 的 `~/.cache/tcer/scan-cache*`），父目录为空时一并移除；
  - 清理 `.exe` 同级目录已迁完的 7 个旧 `tcer_*.json` 以及 `~/.claude/tcer_ui.json`、`tcer_upload.json`；
  - 便携模式下清理 `~/.tcer/` 中 TCER 自身旧文件，仅在该目录彻底为空时才移除目录，不触碰任何非 TCER 文件。
- **一次性幂等执行**：完成后在 `tcer.db` 记录标记，后续启动不再重复清理。
