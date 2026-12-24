# TCER Server (`tcer-server`) — Rust 团队效能与概念对齐服务端

`tcer-server` 是基于 **Rust `axum` + `rusqlite`** 构建的高性能单二进制团队服务端，直接与桌面端共享 `crates/tcer-core` 核心计量与术语匹配引擎，并托管 `web/apps/server`（React 19 精密暗色观测台 SPA）。

**100% 兼容升级**：完整保留既有 `tcer_server.db` SQLite 表结构、幂等自动迁移（含毫秒时间戳归一与孤儿聚合行自愈）、PBKDF2-SHA256 密码哈希、HMAC 登录令牌、长期 `tcer_...` Auth Token 以及全部 `/api/*` 与 `/api/concepts/*` 接口协议，可直接原地挂载旧版数据库无缝升级。

## 构建与启动

```bash
# 1. 构建前端静态资源（产物位于 web/apps/server/dist，服务端自动探测托管）
pnpm --filter @tcer/server-web build

# 2. 启动团队服务端（默认监听 http://127.0.0.1:8890，首次启动若无账号自动初始化 admin / admin）
cargo run --release -p tcer-server
```

### 账号与角色管理 CLI

```bash
cargo run --release -p tcer-server -- manage adduser <用户名> <密码>
cargo run --release -p tcer-server -- manage passwd <用户名> <新密码>
cargo run --release -p tcer-server -- manage listusers
cargo run --release -p tcer-server -- manage setroles <用户名> reviewer manager admin
```

## 环境变量配置（兼容 `server/.env` 或仓库根 `.env`）

参考 [`server/.env.example`](.env.example)：

- `TCER_SERVER_HOST`：监听地址（默认 `127.0.0.1`）
- `TCER_SERVER_PORT`：监听端口（默认 `8890`）
- `TCER_SERVER_DB`：SQLite 数据库路径（默认自动沿用已存在的 `server/backend/tcer_server.db`，否则使用 `./tcer_server.db`）
- `TCER_SERVER_SECRET`：HMAC 无状态登录令牌签名密钥（生产环境请固定设置）
- `TCER_SERVER_FRONTEND_DIR`：可选，自定义前端静态资源目录（默认优先加载 `web/apps/server/dist`）
- **飞书企业登录（Opt-in，未配置时完全休眠、零外部请求）**：
  - `TCER_LOGIN_MODE`：`password`（默认）| `feishu` | `both`
  - `TCER_FEISHU_APP_ID` / `TCER_FEISHU_APP_SECRET`
  - `TCER_FEISHU_REDIRECT_URI`（生产环境请显式填写完整回调 URL）

## 功能模块

1. **项目总览（`/api/projects`）**：团队 AI 渗透率、估算工时节省 ROI 气泡散点图与 `|z| ≥ 1.5σ` 异常项目自动识别。
2. **投入产出（`/api/exec`）**：成本、净增代码行、CPE、TCER 环比看板、缓存杠杆节省金额与每日投入产出趋势。
3. **工程效能（`/api/engineering`）**：成员/模型实战效能矩阵、自返工率与工具错误率薄弱点定位。
4. **六域问题诊断与分层决策实验室（`/api/diagnosis` · `/api/compare` · `/api/insights`）**：控制「任务类型 × 会话规模 S/M/L」混杂因素的 1000 次固定种子 Bootstrap 置信区间对比与证据分级。
5. **会话明细与可见性控制（`/api/sessions` · `/api/visibility`）**：默认私有保护，上传者本人可单条或按项目切换公开/私有；兼容展示历史上传数据源记录。
6. **团队概念对齐中心（`/api/concepts/*`，严格执行 R1–R5 红线）**：
   - **R1 授权与脱钩**：仅摄取 `semantic_consent=1` 的实名会话，本人一键撤回即级联擦除全部衍生观测；概念表绝不关联任何个人效率评分。
   - **R2 个人隐私**：个人视图（`我的概念`）仅本人或本人显式授权的同伴可见，管理员亦不可越权。
   - **R3 聚合披露门禁**：管理诊断（`概念诊断`）所有维度强制 `≥ 5` 名成员门槛，新词候选池强制 `≥ 3` 人使用才公开。
   - **R4 审计透明**：同伴查看个人视图与管理者打开诊断视图均记录透明审计日志。
   - **R5 脱敏与子代理隔离**：11 条 PII 脱敏规则与双路径子代理派发指令硬隔离，辅以项目 `CLAUDE.md` / `AGENTS.md` 上下文术语包生成及介入前后聚类 Bootstrap 效果评估。