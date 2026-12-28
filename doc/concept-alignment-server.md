# TCER Server · 团队概念对齐（Concept Alignment）落地方案

> 历史设计与调研资料，保留当时的文件路径和技术选型。当前实现见 [服务端约定](server.md) 和 [概念模块](../crates/tcer-server/src/concepts/)。

> **版本** v0.3（P0 + P1 + P1.5 零模型闭环加固已落地）｜**日期** 2026-12-07
> **前身**：CBAS v1.0《组织概念基线与沟通偏差纠正系统》（下称「原方案」）
> **一句话**：用团队成员上传的 AI 会话作为主要证据，在 tcer-server 上维护一份**可审计的团队概念基线**，测量「人↔人、人↔AI、AI↔AI」三条沟通通道上的概念损耗，验证上下文治理前后的实际降损效果，并按个人 / 团队 / 管理三种视角输出。

---

## 0. 结论先行

| # | 决策 | 与原方案的差异 |
|---|---|---|
| D1 | **客户端铁律不变**：零三方依赖，只负责本地采集 + opt-in 上传；语义分析全部放在 server | 一致 |
| D2 | **server 核心仍是纯标准库 + SQLite**；模型能力（jev / LLM / embedding）走可插拔 HTTP 端点，未配置时降级为纯统计模式 | 原方案要求 GPU、Qwen3、BGE-M3、jieba、DuckDB、R。按团队规模这是过度设计，而且和现有 server 的形态冲突 |
| D3 | **分析单元从「会话簇」改为「术语用法（usage）」**：以团队术语库为骨架，逐条记录术语出现在谁的哪条消息里、用的是哪个义项 | 原方案的 k-means 数千簇配合 ≥5 人/≥20 会话的隐私门槛，在几十人规模下大部分簇都会被丢掉（见 §2.3） |
| D4 | **NNO 换成「义项分布差异」**：每条用法做义项判定（候选义项直接来自术语库的 `definition`/`renderings`/`misconceptions`），再比较各职能的义项分布 | 小语料下训练词向量算近邻不稳定（见 §2.2） |
| D5 | **新增人↔AI 通道**：术语出现之后紧跟用户纠正，就是 AI 误解团队黑话的行为证据，成本几乎为零，还能直接换算成 Token/$ 损耗 | 原方案没有覆盖这条通道 |
| D6 | **CCT 和 Pathfinder 在 server 上用纯 Python 实现**（经典 CCT 特征值法 + bootstrap 区间，PFNET 用 minimax Floyd），问卷通过 web 下发 | 原方案依赖 R 的 CCTpack 做 MCMC |
| D7 | 概念模块的数据**永不与效率指标（TCER/CPE/评分/返工率等）关联**，也不进入现有「诊断」页里的人员排名 | 把原方案的伦理红线 R1 落到工程约束上 |
| D8 | **零模型治理闭环实证**：四级精度误解成本核算与会话总成本守恒校准、上下文文件三态覆盖探测，以及按会话聚类的 Bootstrap 前后误解率对照 | 在不引入外部模型前即可实证检验「导出术语段入上下文 → 误解率下降」 |

---

## 1. 目标与输入输出

### 1.1 目标

降低团队中三类沟通的信息损耗：

| 通道 | 典型损耗 | 在 AI 会话数据中的可观测形态 |
|---|---|---|
| **人↔人** | 同一个词，策划和程序理解不同；同一个概念有多种叫法 | 不同成员的 user 消息中，同一术语的义项分布不同 |
| **人↔AI** | AI 按通用含义理解团队黑话，或自作主张换了术语 | 术语出现 → AI 行动 → 用户纠正；AI 回复里换了同义词 |
| **AI↔AI** | 主代理派发给子代理的 prompt 里术语失真；项目上下文文件（CLAUDE.md/AGENTS.md）缺术语表 | `Task`/`Agent` 工具入参里的 prompt 文本，以及子代理的产出 |

这和客户端术语库（AGENTS.md #40）的初衷一致：客户端解决「一个人查词、测歧义、考古」，server 解决「团队层面谁跟谁不一致、代价多大、基线怎么治理」。

### 1.2 输入

| 优先级 | 来源 | 获取方式 | 现状 |
|---|---|---|---|
| **主** | 成员上传的 AI 会话（多源 `conversation` 块 + 可选 `turn_stats`） | 现有 `/api/upload`，`detail=true` 且勾选 `semantic_consent` 时带 | ✅ 已落地（服务端单边兼容历史块与子代理隔离） |
| 主 | 客户端术语库 `termbase.json` | `/api/concepts/termbase/import`（含 `dry_run` 预检）与 `/export` | ✅ Web 已落地 |
| 主 | 人员 → 职能 / 小组映射 | Web 端 CSV 导入 + 成员自报 + 管理员统一设置页 | ✅ 已落地 |
| 预留 | 权威文档（Wiki / 术语表 / 策划案 / PRD / onboarding） | Web 端上传 Markdown / TXT / CSV（`source_document`） | ✅ 基础入库已落地 |
| 预留 | 协作 IM 记录（飞书群导出） | Web 端上传导出文件；P4 解析发言人映射职能 | ⏳ 预留（当前按文档段落入库，尚未拆发言人） |
| 预留 | 概念问卷作答 | Web 端问卷页 | ⏳ P2 |

### 1.3 输出（三种视角）

| 视角 | 谁能看 | 看什么 |
|---|---|---|
| **个人** | 仅本人（可主动授权给他人） | 我的术语用法与基线的差异、AI 最常误解我的哪些词、只有我在用的私有黑话（可提名入库）、我的问卷结果（含区间）、「我认为基线有问题」入口 |
| **团队 / 组织全貌** | 全体成员 | 概念地图、基线定义库（定义 + 各职能表述 + 边界 + 版本史）、多套并行理解的概念、术语翻译网络、候选词队列、趋势 |
| **管理诊断** | 管理员（聚合 ≥5 人） | 2×2 诊断象限、跨职能同词异义高风险清单、人↔AI 误解热点及 Token/$ 代价、基线治理健康度、数据覆盖率 |

---

## 2. 对原方案四个问题的深入调研

### 2.1 2×2 象限自相矛盾：必须先定义「准确」的参照物

**问题**：原方案铁律 4 和 §11.5 的文字都说危险区在「右上角（高一致 + 低准确）」，但图中横轴是 Accuracy 低→高、纵轴是 Similarity，按图画出来危险区在**左上角**。

**更深的问题**不在方位，在于 Accuracy 的参照物。原方案给了两种参照：专家结构，或者 CCT 按能力加权后的共识。可是 CCT 的共识本身就是从同一批人的作答里估计出来的，拿它当 Accuracy 参照，和 Similarity 高度共线，象限会退化成一条对角线。

**落地定义**（写入代码 SSOT，杜绝图文不一致）：

```
X 轴 = 一致度 Similarity：成员之间对该概念的义项分布有多集中
        （1 − 归一化熵，或问卷中成员两两一致率）
Y 轴 = 对标度 Accuracy：成员用法与「已批准基线」（术语库中 status=active 且经过评审的 definition）的吻合率
        —— 参照物是治理产物，不是统计产物，两轴才独立

              一致度 低 ─────────────→ 高
对标度 高 │ 🟡 传播问题（有人对，未扩散）│ ✅ 理想区                    │
对标度 低 │ ⚪ 无共识（先建定义）        │ 🔴 集体性误解（最高优先级）  │
```

危险区统一放在**右下角**（高一致、低对标），图例和文字共用同一组常量，不再分别手写。
没有已批准基线的概念，Y 轴不可计算，直接归入「⚪ 待定义」，不做假象限。

### 2.2 NNO 在团队规模下不成立，换成「义项分布差异」

**原方案的做法**：按职能分别训练（或微调）词向量，比较目标词在两个空间里的 k 近邻重叠度，要求每个职能里该词至少出现 50 次。

**调研结论**：
- 近邻距离对训练语料的微小扰动非常敏感，**语料越小越明显**；低频词的近邻最不稳定，建议对多个 bootstrap 样本取平均，不要依赖单个模型（[Antoniak & Mimno, TACL 2018](https://direct.mit.edu/tacl/article/doi/10.1162/tacl_a_00008/43418/Evaluating-the-Stability-of-Embedding-based-Word-Similarities)；[Wendlandt et al. 2020](https://arxiv.org/pdf/2007.16006)）。几十人团队中，单个职能的语料往往只有几万到几十万字，在上面训练独立的词向量空间，本身就是噪声源。
- 按职能训练词向量在 server 上需要 numpy/gensim，破坏 D2。
- 更适合的替代是**用 LLM 为每一次用法生成语境化定义，再比较义项分布**（[Giulianelli et al., ACL 2023](https://aclanthology.org/2023.acl-long.176/)；[Fedorova et al., Findings ACL 2024](https://aclanthology.org/2024.findings-acl.339.pdf)）。这种做法可解释，在低资源、嘈杂的场景下，零样本 prompt 的表现优于传统嵌入（[Large Language Models on LSCD](https://arxiv.org/html/2312.06002)）。

**TCER 的优势**：术语库已经是现成的**义项清单**：
- `definition`：基线义项
- `renderings[role]`：各职能的合法表述
- `misconceptions[{role, wrong, actual}]`：已知的错误义项

所以不用开放式聚类，可以把每条用法做成**选择题**：「在这句话里，『X』最接近下列哪个意思？」，选项为基线义项 + 各 misconception.wrong + `other`（逃生口）。这正是 jev 擅长的 Choice 题型（选而不生成）。

**指标**：`sense_jsd(term, f_a, f_b)` = 两个职能义项分布之间的 Jensen–Shannon 散度，按会话做 bootstrap 给 95% 区间。
**最小样本**：每个职能 ≥8 条用法且来自 ≥3 人，否则显示「数据不足」。选 8 而不是 50，是因为这是分类计数，不是训练向量空间。门槛值需要在 §7 的交叉验证里校准。
**`other` 占比 >30%**：说明术语库的义项清单不全，把该词送进「义项补全」队列（LLM 从 `other` 类样本里提议新义项，由人工确认）。

### 2.3 隐私门槛与规模不匹配

**原方案**：k=500–5000 个簇，每个簇至少 5 人、20 个会话才保留。

**调研结论**：Clio 在每一步都强制执行最小唯一账户数门槛，层级结构约为 10/100/1000 个簇（[ZenML 对 Clio 的整理](https://www.zenml.io/llmops-database/privacy-preserving-llm-usage-analysis-system-for-production-ai-safety)；[Anthropic Clio](https://www.anthropic.com/research/clio)），但它面对的是数百万用户。粗略估算：团队有 N 人，每个簇至少覆盖 5 个不同的人，按均匀分布最多能留下 N×(每人涉及话题数)/5 个簇。对 40 人团队来说是几十到一两百个，比 500 少了一个数量级；而且话题分布是长尾的，被丢弃的恰好是小组特有的黑话，也就是最有价值的部分。

**落地方案**：门槛挂在**展示层**，而不是分析层。分析层照常处理所有数据；每个视图在输出前按统一的「披露规则」过滤：

| 披露对象 | 门槛 | 不满足时 |
|---|---|---|
| 候选新术语进入公共队列 | ≥3 人使用 且 ≥2 个项目 | 只在使用者本人的个人视图里显示「只有你在用」 |
| 公共视图中的原文证据片段 | 片段来自 `visibility=public` 的会话，或作者单独授权了该片段 | 只显示计数，不显示原文 |
| 职能级统计（义项分布等） | 该职能 ≥5 人 | 并入「其他职能」，或不出数 |
| 管理视图中的任何数字 | 聚合 ≥5 人 | 不出数，并标注原因 |
| 个人视图 | 只有本人 | —— |

门槛集中在 `concepts/disclosure.py` 一个模块，所有 API 出口都经过它，并用测试钉住（参照现有 `_agg_metrics` 的 SSOT 做法）。
原方案里的「LLM 核验摘要不含可识别信息」保留为可选步骤（隐私核验走 jev Noul 题，未配置则跳过，改为人工抽检）。

### 2.4 facet 表主键设计错误

`facet` 表的主键是 `(session_id, facet_name)`，但 `concepts` 这个 facet 一个会话会有多条，存不下。
此外 `msg_id` 列与这个会话级主键矛盾。

**修正**：把标量 facet 和多值实体分开建表：`session_facet (session_key, name) → value` 存标量，`term_usage` 逐条存用法（§4.2）。

### 2.5 调研中额外发现的问题

| # | 问题 | 影响 | 处理 |
|---|---|---|---|
| E1 | **AI 会话里不存在「跨职能会话」**：每个会话是一个人和 AI 的对话，原方案「跨界协商记录」依赖的 `freq_in_cross_function_sessions` 在这类数据里恒为 0 | never_negotiated 判定全部为真，指标失效 | 改为「同项目跨职能共用度」（两个职能在同一项目、同一时间窗内都使用该词）；真正的人↔人协商证据来自 IM/文档这个预留入口 |
| E2 | **assistant 文本不代表人的理解**：原方案把 user 和 assistant 都计入词频，只用 `author_balanced` 调权重 | 把模型的措辞算到人头上 | 按说话方严格分层：`user` = 人的理解；`assistant` = AI 的转述，只用于人↔AI 通道；`subagent_prompt` = AI↔AI 通道 |
| E3 | **注入块污染**：Claude 的 user 消息里混有 `<system-reminder>`、`<command-*>`、`<local-command-caveat>`、粘贴的日志；Codex 有 `<environment_context>` | 词频头部被系统文本占据 | server 入库时剥离，并复用客户端 `parse_util` 的 SSOT 规则（`is_slash_command` 等） |
| E4 | **jev 中文准确率偏低** | 义项判定质量下降 | 见 §5.3：英文题面 + 保留原文素材 + 按语言分层做 POC |
| E5 | **匿名上传无法关联职能** | 个人视图与职能统计不可用 | 匿名数据只计入组织级统计，不进职能/个人维度 |
| E6 | **仅聚合上传没有文本** | 语义模块没有输入 | 覆盖率面板明确显示「有文本的会话占比 / 人数」，不足时不出结论 |
| E7 | **现有 server 登录后不区分权限** | 管理视图、个人视图的隔离无从谈起 | 本模块的前置条件：最小 RBAC（§8.1） |

---

## 3. 总体架构

```
┌────────────────────────── TCER 客户端（零依赖，零改动）────────────────────────────┐
│ 多源 reader → read_conversation（原始对话块）                                      │
│ 术语库 termbase.json（F1–F4 本地功能不变，可导入导出与服务端同构的 JSON）          │
│ 上传：/api/upload + semantic_consent（可选携带紧凑 turn_stats 供精确算账）         │
└──────────────────────────────────────┬─────────────────────────────────────────┘
                                       │ HTTPS（opt-in）
┌──────────────────────────── tcer-server（纯标准库 + SQLite）───────────────────────┐
│                                                                                   │
│  [S0] 入口层   uploads（现有） · 术语库导入导出 · 文档/IM/问卷/职能/停用词管理        │
│        ↓                                                                          │
│  [S1] 语料层   utterance：按说话方分层（user / assistant / subagent_prompt / doc） │
│               多源工具归一 · 子代理隔离 · 剥离注入块 · PII 脱敏 · 上下文读取探测     │
│        ↓                                                                          │
│  [S2] 词汇层   已知术语匹配（复用 tcer.core.termbase.find_terms_in_text）              │
│               G² 对数似然比 + 邻接字多样性 + 可配停用词新词挖掘                     │
│               → term_usage · term_candidate                                       │
│        ↓                                                                          │
│  [S3] 信号层（零模型，立即可用）                                                     │
│               人↔AI：术语出现后 1–3 轮内被纠正 → 误解事件 + 逐回合精确/回退代价      │
│               AI 换词 · 子代理术语保真 · 上下文覆盖三态探测 · 治理前后误解率对照     │
│               同项目跨职能共用度 · 术语趋势 · 私有黑话                               │
│        ↓                                                                          │
│  [S4] 语义层（可插拔 Classifier：jev / LLM / none）                                  │
│               义项判定（Choice，候选来自术语库） → sense 分布 → JSD + bootstrap         │
│               纠正确认（复用 crosscheck 题面）· 候选词是否术语 · 义项补全提议            │
│        ↓                                                                          │
│  [S5] 测评层   问卷（题目由 misconceptions 生成边界题）→ 经典 CCT + bootstrap          │
│               配对相似度 → Pathfinder → 节点级偏差                                   │
│        ↓                                                                          │
│  [S6] 治理层   团队术语库（版本化，与客户端 TermEntry 同构）                         │
│               提案评审 · 质疑澄清反哺 · 精简/完整上下文导出与生效登记               │
│        ↓                                                                          │
│  [S7] 披露层   disclosure.py：唯一出口，按视角与门槛过滤 · 访问审计                     │
│        ↓                                                                          │
│  web：个人 / 团队全貌 / 管理诊断 / 概念治理 / 成员与权限                             │
└───────────────────────────────────────────────────────────────────────────────────┘
```

**为什么不引入嵌入模型和聚类**：概念清单的主骨架是团队术语库，数量级在几十到几百，不是 Clio 那种数千个未知话题。新词发现用 G² 统计 + 人工确认就够了。嵌入只在 Phase 4 翻译层召回时才有明确收益，作为可选的 OpenAI 兼容 `/v1/embeddings` 端点接入（可以是自托管模型），server 不装模型。

---

## 4. 数据模型（SQLite，由 `concepts/schema.py` 挂入 `db.init_db`）

### 4.1 身份与权限（已落地）

```sql
CREATE TABLE IF NOT EXISTS person_profile (
  person          TEXT PRIMARY KEY,          -- 归一后的 canonical_person
  username        TEXT,                      -- 绑定的登录账号（本人视图鉴权用）
  function        TEXT,                      -- 职能 key（termbase.ROLE_LABELS：art/designer/ux/eng/audio/qa）
  team            TEXT,
  function_source TEXT NOT NULL DEFAULT 'self', -- imported | self | feishu | inferred
  personal_opt_out INTEGER NOT NULL DEFAULT 0,  -- 退出个人统计（公共聚合仍计入）
  updated_at      INTEGER NOT NULL
);
-- 注：逐行语义分析授权位 semantic_consent 直接记在 uploads 表列上（§8.2），撤回时按 uploaded_by 置 0 并清派生表。

CREATE TABLE IF NOT EXISTS user_role (        -- 最小 RBAC（steward 已于 2026-10 合并入 admin）
  username TEXT NOT NULL,
  role     TEXT NOT NULL,                     -- member(默认不入表) | concept_owner | reviewer | manager | admin
  PRIMARY KEY (username, role)
);

CREATE TABLE IF NOT EXISTS person_grant (     -- 本人主动授权他人查看个人视图
  owner      TEXT NOT NULL,
  grantee    TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  PRIMARY KEY (owner, grantee)
);

CREATE TABLE IF NOT EXISTS view_access_log (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  viewer TEXT NOT NULL, subject TEXT, view TEXT NOT NULL, at INTEGER NOT NULL
);
```

`function_source=inferred` 的职能**不得**用于个人视图中的结论性表述，只能参与聚合层的探索性统计（沿用原方案 R5）。

### 4.2 语料与用法（已落地 + P1.5 扩展）

```sql
CREATE TABLE IF NOT EXISTS utterance (
  id           INTEGER PRIMARY KEY AUTOINCREMENT,
  origin       TEXT NOT NULL,     -- upload | doc | im
  origin_ref   TEXT NOT NULL,     -- uploads.id / source_document.id
  block_idx    INTEGER NOT NULL,  -- 在 conversation 中的序号，与 origin_ref 组成幂等键
  session_key  TEXT,              -- source:session_id
  owner        TEXT,              -- uploads.uploaded_by（登录名，个人视图鉴权唯一依据）
  person       TEXT,              -- canonical_person
  project      TEXT,              -- canonical_project
  speaker      TEXT NOT NULL,     -- user | assistant | subagent_prompt | doc | im
  user_turn    INTEGER,           -- 所属主会话用户轮次（0-based）
  ts           INTEGER,           -- epoch 秒
  public       INTEGER NOT NULL DEFAULT 0, -- 源会话 visibility=public
  text         TEXT NOT NULL,     -- 已剥离注入块 + 已脱敏
  UNIQUE (origin, origin_ref, block_idx)
);

CREATE TABLE IF NOT EXISTS term_usage (
  id           INTEGER PRIMARY KEY AUTOINCREMENT,
  utterance_id INTEGER NOT NULL,
  term_slug    TEXT NOT NULL,
  surface      TEXT NOT NULL,     -- 原文命中形式（pref_label / alt_label / term_en）
  char_start   INTEGER NOT NULL,
  char_end     INTEGER NOT NULL,
  sense        TEXT,              -- P3 语义层填充：baseline | misc:<i> | other | NULL(未判)
  sense_prob   REAL,
  sense_by     TEXT,              -- jev | llm | human
  UNIQUE (utterance_id, term_slug, char_start)
);

CREATE TABLE IF NOT EXISTS session_facet (   -- 修正原方案主键问题：标量 facet
  session_key TEXT NOT NULL, origin_ref TEXT NOT NULL, name TEXT NOT NULL, value TEXT,
  PRIMARY KEY (session_key, name)
);

CREATE TABLE IF NOT EXISTS term_candidate (
  surface TEXT PRIMARY KEY, g2 REAL, freq INTEGER NOT NULL,
  n_persons INTEGER NOT NULL, n_projects INTEGER NOT NULL,
  persons_json TEXT NOT NULL,        -- 仅供披露层判断与本人私有黑话视图
  nearest_slug TEXT,                 -- 疑似已有术语的别名
  is_term_prob REAL,                 -- P3 可选：jev Noul「是否团队术语」
  status TEXT NOT NULL DEFAULT 'new',-- new | nominated | rejected
  updated_at INTEGER NOT NULL
);
-- 另有 candidate_decision（保留人工提名/驳回决策）、candidate_ignore（本人忽略私有词）、lexicon_stopword（Web 可配停用词）。
```

> 说明：证据检索在规模 <10 万条时直接关联 `term_usage → utterance` 精确区间切片即可，暂不建冗余 `utterance_fts` 虚拟表；若后续接入百万行级 IM 语料需自由全文检索，再按需挂载 SQLite FTS5 `trigram`（双字中文词回退 `LIKE`）。

### 4.3 信号与测评（已落地 + P1.5 扩展）

```sql
CREATE TABLE IF NOT EXISTS misread_event (    -- 人↔AI 误解事件
  id                 INTEGER PRIMARY KEY AUTOINCREMENT,
  origin_ref         TEXT NOT NULL,
  session_key        TEXT,
  owner              TEXT, person TEXT, project TEXT,
  term_slug          TEXT NOT NULL,
  usage_utt_id       INTEGER NOT NULL,        -- 触发的 user 侧用法所在 utterance
  correction_utt_id  INTEGER NOT NULL,        -- 随后的纠正消息
  user_turns_between INTEGER NOT NULL,
  ai_blocks_between  INTEGER NOT NULL,
  cost_usd_est       REAL,                    -- 误解区间成本（精确回合求和或按块回退）
  tokens_est         INTEGER,                 -- 误解区间总 Token
  cost_precision     TEXT NOT NULL DEFAULT 'block_share_est', -- P1.5 新增：exact_turn | exact_ts | block_share_est | unavailable
  evidence           TEXT NOT NULL,           -- rementioned（强）| edited（弱）
  confirmed_by       TEXT NOT NULL DEFAULT 'regex', -- regex | jev | human
  confirm_prob       REAL
);
-- 另有 substitution_event（AI 换词）、fidelity_event（子代理派发术语保真）。

CREATE TABLE IF NOT EXISTS assessment (...);        -- P2：结构沿用原方案 §12，模型类型固定为 classic_cct
CREATE TABLE IF NOT EXISTS assessment_item (...);   -- P2：concept_slug, kind(boundary|definition|likert), 来源 misconception 索引
CREATE TABLE IF NOT EXISTS assessment_response (...);
CREATE TABLE IF NOT EXISTS cct_result (...);        -- P2：共识答案 / 能力值 D_i 及 bootstrap 区间 / λ1/λ2
```

### 4.4 治理与审计（已落地）

```sql
CREATE TABLE IF NOT EXISTS concept (            -- 团队术语库（server 为权威源）
  slug TEXT PRIMARY KEY,
  entry_json TEXT NOT NULL,                     -- 与客户端 TermEntry.to_dict() 完全同构
  status TEXT NOT NULL,                         -- draft | active | deprecated（评审走 concept_proposal）
  version INTEGER NOT NULL,
  owner TEXT, created_by TEXT, approved_by TEXT, approved_at INTEGER, updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS concept_proposal (   -- 新建 / 修改 / 废弃提案（不能自批）
  id INTEGER PRIMARY KEY AUTOINCREMENT, slug TEXT NOT NULL, action TEXT NOT NULL,
  entry_json TEXT NOT NULL, base_version INTEGER, proposed_by TEXT NOT NULL, reason TEXT,
  status TEXT NOT NULL DEFAULT 'open',          -- open | approved | rejected | superseded
  decided_by TEXT, decision_note TEXT, created_at INTEGER NOT NULL, decided_at INTEGER
);
CREATE TABLE IF NOT EXISTS concept_history (slug TEXT, version INTEGER, entry_json TEXT, status TEXT,
  changed_by TEXT, changed_at INTEGER, reason TEXT, PRIMARY KEY (slug, version));
CREATE TABLE IF NOT EXISTS concept_dispute (    -- 「我认为基线有问题」（驳回必填理由）
  id INTEGER PRIMARY KEY AUTOINCREMENT, slug TEXT, raised_by TEXT, body TEXT,
  status TEXT DEFAULT 'open', reply TEXT, resolved_by TEXT, created_at INTEGER, resolved_at INTEGER
);
CREATE TABLE IF NOT EXISTS source_document (    -- Wiki / 术语表 / PRD / IM 导出
  id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT, title TEXT, uploaded_by TEXT,
  visibility TEXT, text TEXT, uploaded_at INTEGER
);
CREATE TABLE IF NOT EXISTS model_call_log (     -- 铁律 7：全链路可审计
  id INTEGER PRIMARY KEY AUTOINCREMENT, task TEXT, provider TEXT, model TEXT,
  prompt_version TEXT, request_hash TEXT, input_tokens INTEGER, output_tokens INTEGER,
  cost_usd REAL, cached INTEGER, at INTEGER
);
```

### 4.5 P1.5 增量表与词条扩展字段契约（v0.3 新增）

```sql
-- ① 会话级上下文文件观测记录（派生表，随 origin_ref 幂等重建/撤回清除）
CREATE TABLE IF NOT EXISTS session_context_obs (
  origin_ref    TEXT NOT NULL,                -- uploads.id
  session_key   TEXT NOT NULL,
  project       TEXT,
  ts            INTEGER,                      -- 会话观测时间（epoch 秒）
  channel       TEXT NOT NULL,                -- read_tool | edit_tool | injected_header
  file_hint     TEXT NOT NULL,                -- 如 AGENTS.md / CLAUDE.md / .claude/rules/xxx.md
  complete_body INTEGER NOT NULL DEFAULT 1,   -- 1=拿到全文未截断（可证伪未覆盖），0=仅片段/路径命中
  slugs_json    TEXT NOT NULL,                -- 文件正文中实际匹配到的 active 术语 slug 列表
  PRIMARY KEY (origin_ref, channel, file_hint)
);
CREATE INDEX IF NOT EXISTS idx_sco_project ON session_context_obs(project, ts);

-- ② 项目上下文干预台账（非派生表，重建时保留；记录术语段导出与确认合入时间锚点）
CREATE TABLE IF NOT EXISTS context_intervention (
  id           INTEGER PRIMARY KEY AUTOINCREMENT,
  project      TEXT NOT NULL,                 -- canonical_project
  mode         TEXT NOT NULL DEFAULT 'compact', -- compact（精简版）| full（完整版）
  slugs_json   TEXT NOT NULL,                 -- 本次写入项目上下文的概念 slug 列表
  effective_ts INTEGER NOT NULL,              -- 生效时间锚点（epoch 秒，默认当前时间，支持补填提交时间）
  source       TEXT NOT NULL DEFAULT 'manual',-- manual（人工登记已合入）| auto_observed（首次会话实测命中）
  actor        TEXT NOT NULL,                 -- 操作人登录名或 'system'
  note         TEXT,
  created_at   INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_ci_project ON context_intervention(project, effective_ts);
```

**迁移幂等性**：`schema.init` 通过 `PRAGMA table_info` 检查 `misread_event.cost_precision`，缺失时 `ALTER TABLE ... ADD COLUMN` 自动补齐，并递增 `lexicon_version` 触发一次增量重算，对既有库零手工迁移负担。

**术语库 SSOT**：server 的 `concept.entry_json` 与客户端 `tcer.core.termbase.TermEntry.to_dict()` 完全同构，校验与匹配直接复用 `tcer.core.termbase`，两端规则一致无漂移。

---

## 5. 分析模块详细设计

### 5.1 S1 语料层（`concepts/ingest.py`）

- **触发**：上传入库后异步排队（标准库 `threading` + 任务表），也可以由管理员在 web 上触发全量重建。
- **说话方分层**：`conversation` block 中 `role=user,type=text` → `user`；`role=assistant,type=text` → `assistant`；`type=tool_use` 且 `name ∈ {Task, Agent}` 的 `input.prompt` → `subagent_prompt`；`thinking` 与 `tool_result` **不入库**（体积大，也不代表沟通）。
- **剥离**：`<system-reminder>…</system-reminder>`、`<command-*>`、`<local-command-*>`、`<environment_context>`；以 `/` 开头的斜杠命令（`parse_util.is_slash_command`）。
- **脱敏**：邮箱、手机号、身份证号、银行卡号、`sk-…`/`ghp_…` 等 key 形态、内网 IP。先脱敏再落库，原始 `raw_json` 仍按现有 visibility 规则存放，不另外复制。
- **代码**：fenced code block 只保留 camelCase/snake_case 标识符并拆词（例如 `useEffect` → `use effect`）；长粘贴日志（>2000 字符且非自然语言比例高）截断。

### 5.2 S2 词汇层（`concepts/lexicon.py`）

**已知术语命中**：`termbase.find_terms_in_text(text, active_terms)`，拉丁词边界、CJK 子串、短词保护三条规则与客户端完全一致。

**新词挖掘**（纯标准库）：
1. 候选：中文连续片段的 2–6 字 n-gram；拉丁 token 及 2–3 词短语；标识符。
2. 过滤：频次 ≥5、使用人数 ≥2；去掉被更长候选完全包含且频次相同的子串（例如「上下文窗」被「上下文窗口」吸收）。
3. 显著性：用 **G²（对数似然比）** 比较团队语料与背景语料的频率。背景语料 = 同一 server 上所有项目的 assistant 文本（AI 的通用措辞），这样可以把「AI 也常这么说」的通用词压下去。统计上不用裸 PMI，理由同原方案（[Dunning 1993](https://aclanthology.org/J93-1003/)）。
4. 与术语库对齐：2-gram 重叠率配合标签双向包含 → `nearest_slug`，提示「可能是某个已有术语的别名」。这一步复用客户端 F2 的 `align_candidate_with_termbase` 逻辑。
5. 可选：用 jev Noul 判定「是否团队术语」，复用 F3 题面 `is_term`，不另写新题面，保证缓存键一致。

### 5.3 S4 语义层：可插拔判定器（`concepts/classify.py`）

```python
class Classifier(Protocol):
    name: str                                    # jev | llm | none
    def choose(self, task: str, state: dict, options: list[str]) -> Decision: ...
    def yesno(self, task: str, state: dict) -> Decision: ...
```

| 任务 | 题型 | 实现 | 未配置时 |
|---|---|---|---|
| 义项判定 `sense` | Choice（基线 / 各 misconception / other） | jev 优先，LLM 次之 | 不出义项分布，只出频次与人↔AI 信号 |
| 纠正确认 `correction` | Noul ×3（复用 crosscheck 的 corrects/dissatisfied/newreq） | jev | 只用正则 `is_correction` |
| 候选是否术语 `is_term` | Noul（复用 F3 题面） | jev | 只用 G² 排序 |
| 义项补全 `sense_propose` | 生成式 | LLM | 跳过 |
| 翻译说明 `translation_note` | 生成式 | LLM | 跳过 |

**jev 使用纪律**（基于 `doc/jev-research.md` 的实测）：
1. **题面用英文，素材保留原文**：官方说明 jev 以英语为主要训练语言，CJK 准确率会降低；TCER 自己的中英 A/B 实测中，英文题面置信度更高，输入 token 少 20–35%。
2. **每道 Choice 题必须带逃生口**（`other`/`none`），因为 Choice 的概率分布之和恒为 1，没有逃生口时乱码输入也会被迫选一项。
3. **0.40–0.60 为灰色地带**，单列展示，不计入任何结论（与 crosscheck v2 同口径）。
4. **校准是群体性质**，单次判定不保证正确，所以只用于分布统计，不对单条消息下「此人理解错了」的结论（铁律 6）。
5. **内容哈希缓存 + 计费记账**：复用 `typesafe_client` 的缓存与 usage 机制，server 侧另起文件，写入 `model_call_log`。

**POC 门禁**（进入产品前必须通过）：从真实数据中抽 200 条术语用法，由两名成员独立标注义项。报告以下几项：人-人一致率 κ（作为上界基线）；jev 与人工的一致率（**按中文 / 英文 / 中英混合分层**报告）；置信度校准曲线（ECE）；p95 延迟。jev 一致率 ≥ 人-人一致率 × 0.85 才允许进入义项分布统计；否则回退到 LLM，或者只保留人工标注的小样本。

### 5.4 S3 人↔AI 与 AI↔AI 信号（`concepts/signals.py`，零模型）

这是本方案相对原方案最大的增量：**不需要问卷、不需要模型，只要有上传数据就能产出结论，而且直接对应成本**。

**① 术语触发误解事件**
```
对每条 user 侧 term_usage u（会话 s，回合 t）：
  找 s 中 t 之后第一条 user 消息 v，要求在 1–3 个 user 轮次内；
  若 is_correction(v)，且 v 中重新提到该术语或其别名，或者 AI 在 t..v 之间编辑过文件
    → misread_event(u, v)
  代价 = t..v 之间的 Token 与 $。当前上传行不含逐回合 turn_stats，先按
         「会话成本 ÷ assistant_turns × 间隔 AI 回合数」估算并标注「估算」；
         客户端补传 turn_stats 后（§9 可选项）改为精确值
```
- `misread_rate(term)` = 误解事件数 ÷ 该术语在 user 侧的用法数，按人做 bootstrap 给区间。
- 正则只召回有纠正措辞的消息，漏报率高，所以用 jev 纠正题对**所有** 1–3 轮内的后续消息复核（配置了判定器时），并在报告中注明「正则召回 / 模型召回」各自贡献多少。
- **不归责到人**：这个指标描述的是「这个词让 AI 困惑的概率」。对应的行动是把该术语写进项目上下文文件，而不是去纠正人。

**② AI 换词率**：user 用了术语 A（slug 为 X），AI 在后续回复中没有沿用 A 及其 alt_labels，改用了术语库中**另一个**概念 Y 的标签。这说明 AI 把 X 当成了 Y。这条指标只统计术语库内的替换，避免把正常改写也算进去。

**③ AI↔AI 术语保真度**：`subagent_prompt` 中，被派发的任务描述是否保留了同会话 user 消息中出现过的术语，还是换成了通用词。保真度低意味着子代理拿到的是被稀释的需求。

**④ 上下文文件覆盖**：统计 `misread_rate` 高的术语，是否出现在该项目上传的 `CLAUDE.md`/`AGENTS.md` 读取记录中（`tool_use` 为 Read，路径命中）。未覆盖就给出行动建议：「把以下 N 个术语加入项目上下文」，并在 web 上一键导出一段 Markdown 术语表（§6.4）。

**⑤ 同项目跨职能共用度**（替代原方案「跨界协商」，见 E1）：同一项目内，职能 A 和 B 在 30 天窗口内都使用了该术语，记为一次「共用」。若义项分布 JSD 高且共用度高，说明两个职能在同一个项目里对同一个词各说各话，干预优先级最高。

### 5.5 S5 测评层（`concepts/assess.py`、`concepts/cct.py`、`concepts/pathfinder.py`）

**题目生成**（半自动，需人工审核）：
- 每条 `misconceptions[i]` 生成一道**边界判断题**：「以下说法是否符合团队对『X』的定义：{wrong}」。原方案指出边界题比核心题更能暴露偏差，而术语库里的 misconceptions 本身就是经过整理的边界。
- 每个概念再出一道定义匹配单选题，选项为 definition + 各 renderings + 干扰项。
- 概念的选取按以下三项排序：`sense_jsd` 高、`misread_rate` 高、跨职能共用度高，这就是原方案「A → B」的方向。

**作答**：web 问卷页，每人单独作答、限时，不显示他人答案（CCT 要求作答相互独立）。

**CCT（经典形式，纯 Python）**：
1. 计算成员两两一致率矩阵，按猜测率做校正（真假题为 1/2，L 选 1 题为 1/L）。
2. 对角线未知时，用 minimum residual 迭代估计，再做幂迭代取前两个特征值 λ1、λ2，并得到第一因子载荷。载荷即能力值 D_i。
3. 检验：λ1/λ2 ≥ 3，且所有 D_i > 0。不满足时**不输出单一基线**，改为输出「该组概念存在多套并行理解」，并按载荷符号或第二因子把成员分成亚共识组。
4. 共识答案：用能力值加权投票（Romney et al. 1986 的贝叶斯判定）。
5. **区间**：对题目做 bootstrap 重采样（1000 次），得到 D_i 与 λ 比的 95% 区间。这是用经典方法替代层次贝叶斯 MCMC 的做法，精度略低，但不需要 R 或 Stan。

**样本量**：CCT 在熟悉的领域里 4 个信息人就能得到较好结果，所需人数随平均能力下降而增加，原文给出了查表关系（[Romney, Weller & Batchelder 1986](https://www.bebr.ufl.edu/sites/default/files/Culture%20as%20Consensus.pdf)；[Weller 2007](https://journals.sagepub.com/doi/10.1177/1525822X07303502)）。落地规则：全团队 ≥10 人才出组织基线；做职能分组比较时每组 ≥5 人；题目 ≥20 道（个体能力区间需要足够的题量）。

**Pathfinder**：配对相似度评分（≤15 个概念，即 105 对）→ PFNET(r=∞, q=n−1) = 用 minimax 版 Floyd–Warshall 保留满足三角不等式的边 → 个体网络与参照网络（团队均值或专家均值）逐节点求邻居 Jaccard，得到节点级偏差热力图。

### 5.6 S6 治理层（`concepts/governance.py`）

```
新概念 / 候选提名 / 质疑累积 ≥3 次 / 季度复审
  → 概念负责人起草（draft）
  → 评审（每个涉及的职能至少 1 名 reviewer 批准）→ reviewing
  → 批准 active，version+1，写 concept_history
  → 通知：变更公示；受影响成员的个人视图显示「基线已更新」
```

- 质疑工单（`concept_dispute`）必须有回复才能关闭；「驳回」必须附理由。
- 术语库同构导入导出：Web 端可直接导入客户端 `termbase.json`（支持 `dry_run` 差异预检，按 slug 合并，冲突进评审）；Server 导出与客户端同构的 JSON（§5.7.4）。

### 5.7 P1.5 零模型闭环加固详细设计（v0.3 定稿 · 纯服务端内聚）

在**客户端零改动（`tcer/` 代码一行不动）**的硬边界下，对照真实上传载荷与 `server/backend/concepts/` 源码核查后，本节全部在服务端侧完成归一化兼容、精确/回退分级计价、上下文三态观测与治理反哺。

#### 5.7.1 服务端八源对话归一化、子代理硬隔离与工具全集同步

**未改动客户端上传载荷在服务端的真实形态与应对**：
1. **旧版/非标准 Antigravity 块结构**：客户端 `antigravity_reader.read_conversation` 返回键名为 `{role, content, tool_call, tool_args, timestamp}` 而非 `{role, type, text/name/input, ts}`。若不在服务端转译，`ingest.split_conversation` 过滤 `typ == "text"` 时会全部丢空。
2. **Claude 子代理转录拼接污染主会话人类发言（违背 E2 与 #15）**：未改动客户端在上传 Claude 会话时将 `subagents/*.jsonl` 拼接在 `conversation` 末尾；子代理首句 `role="user"` 实为父代理派发的 `Task` prompt，若不隔离会被误判为人类发言并打乱 1–3 轮纠正窗口。
3. **T3 编排器注入机器指令**：`<t3_code_instructions>` 等机器编排提示需在服务端与 `tcer.core.user_input.is_machine_orchestration_text` 同步剥离。

**纯服务端归一化与隔离契约**：

1. **服务端块结构转译垫片（`ingest.normalize_block`）**：
   - 入库切分前，若检测到 Antigravity 非标准块（无 `"type"` 但含 `"content"` 或 `"tool_call"`），在内存中无损映射为标准 `text / tool_use / tool_result` 块并解析 ISO `timestamp` 为毫秒/秒级 `ts`——无需改动客户端即可兼容新旧全部上传会话。
2. **双路径子代理硬隔离（`ingest.split_conversation`）**：
   - **显式标记隔离**：凡 `b.get("subagent") is True` 的块直接跳过。
   - **未打标尾部拼接指纹隔离**：主会话扫描遇到子代理派发工具调用时记录其清洗后 prompt 指纹（前 200 字符，长度 ≥12）；后续遇到无 `subagent` 标记的 `role="user"` 文本若精确命中已派发指纹，判定进入客户端尾部拼接的 `subagents/*.jsonl` 轮次并整轮跳过，不进入 `speaker='user'`、不递增 `user_turn`、不制造伪误解或伪换词事件。
3. **八源工具分类与入参提取 SSOT（`ingest.py`）**：

| 类别 | 匹配规则（工具名转小写；去 `mcp__<srv>__` 或 `mcp_<srv>_` 前缀后再比对） | 关键入参提取优先级 |
|---|---|---|
| **子代理派发 `SUBAGENT_TOOLS`** | `task`, `agent`, `spawn_agent`, `subagent`, `run_subagent`, `sidekick`, `invoke_subagent`, `delegate_task`；以及 `swarm` **仅当 `input.action == "add"`**（`status/kill/title` 属管理动作不计；`t3_thread_launch`/`create_threads` 属顶层新线程不计） | 派发文本：`prompt` → `Prompt`（Antigravity）→ `brief`（`swarm`）→ `task`（T3 `delegate_task`）→ `message` → `description` |
| **文件修改 `EDIT_TOOLS`** | `edit`, `write`, `multiedit`, `notebookedit`, `notebook_edit`, `apply_patch`, `patch`, `ast_edit`, `create`, `create_file`, `edit_file`, `write_file`, `write_to_file`, `replace_file_content`, `multi_replace_file_content`, `search_replace`, `str_replace_editor`, `file_change` | 目标路径：`file_path` → `filePath` → `path` → `Path` → `TargetFile` → `notebook_path` → 从 `apply_patch` 补丁头 `*** Update/Add File:` 提取 |
| **文件读取 `READ_TOOLS`** | `read`, `view`, `read_file`, `view_file`（排除 `read_terminal`；仅生成内存位置标记 `Item.kind="read"` 供上下文覆盖探测，不写 `utterance` 表） | 目标路径提取同上；携带 `call_id` 以关联紧随其后的 `tool_result` |

#### 5.7.2 逐回合精确误解代价与守恒校准

**目标**：消除长会话前后期上下文体积悬殊（如开局 5k vs 后期 180k cache_read）下「按 AI 块数均摊成本」的失真，同时对历史无 `turn_stats` 数据与无计量源诚实分级。

1. **可选输入契约（向后兼容未改动客户端）**：
   - 客户端保持零改动时，上传行不含 `turn_stats`，服务端诚实标注为 `block_share_est`（有计量）或 `unavailable`（无计量）；若未来上传信封或批量导入脚本在 session 行提供可选紧凑列表 `turn_stats`（`[{"t": 0, "ts": 1760000010000, "ut": 1, "m": "claude-sonnet-4-6", "in": 1200, "cw": 15000, "cr": 0, "out": 480}]`），服务端立即自动切换至逐回合精确计价。
2. **服务端单回合计价与会话总成本守恒校准（`signals.py`）**：
   - 复用 `tcer.core.pricing.resolve(m)` 计算第 $k$ 回合的基础成本 $c_k = (in \cdot p_{in} + cw \cdot p_{cw} + cr \cdot p_{cr} + out \cdot p_{out}) / 10^6$ 与总 Token $tok_k = in + cw + cr + out$。
   - **守恒校准**：因 `TurnStat` 不单列 1h 缓存写溢价子集（`cache_write_1h_tokens`），当会话级精确成本 `session_cost` 已知且 $\sum_k c_k > 0$ 时，令校准系数 $\alpha = \text{session\_cost} / \sum_k c_k$，以 $c'_k = \alpha \cdot c_k$ 作为该回合最终成本——既严格保留各回合因上下文膨胀和模型切换产生的真实权重比，又保证全会话回合成本之和与 `session_cost` 精确守恒。
3. **误解区间 `(usage_utt u → correction_utt v)` 的四级精度裁决（写入 `misread_event.cost_precision`）**：

| 精度等级 `cost_precision` | 触发条件 | 计算规则 |
|---|---|---|
| `exact_turn` | `turn_stats` 存在且含非空 `user_turn`（1-based） | 求和满足 `u.user_turn + 1 <= stat.ut <= v.user_turn` 的全部回合 $c'_k$ 与 $tok_k$（注：`Item.user_turn` 为 0-based，`TurnStat.user_turn` 为 1-based，须严格做 `+1` 对齐） |
| `exact_ts` | `turn_stats` 存在但无 `user_turn`（如 Claude），且 `u.ts`、`v.ts` 均有效 | 求和满足 `u.ts_ms <= stat.ts <= v.ts_ms` 的全部回合 $c'_k$ 与 $tok_k$ |
| `block_share_est` | 历史上传无 `turn_stats`（或时间戳缺失），但 `session_cost` / `session_tokens` 非空 | 回退按区间内 AI 块占比 `ai_blocks_between / ai_total` 分摊 |
| `unavailable` | 无计量会话（如 Devin 云端 `acp-messages`、T3 `usageStatus != complete`），`session_cost` 为 `None` | `cost_usd_est = NULL, tokens_est = NULL`，**严禁填 0** |

视图汇总某概念或项目的浪费金额时，同时返回 `exact_ratio`（`exact_turn` + `exact_ts` 事件占比），前端在表头或数值旁明确区分「精确核算」与「含历史估算」。

#### 5.7.3 上下文覆盖三态探测与治理前后 `misread_rate` 对照

**痛点**：部分客户端（如 Claude Code）在会话启动时将根 `CLAUDE.md` 注入系统提示词，剥离注入块后的 JSONL 中未必出现显式的 `Read("CLAUDE.md")` 工具调用。若把「未见 `Read` 调用」直接判为「上下文未覆盖」，会产生系统性假阴性。

**诚实三态覆盖模型**：

1. **会话内实证采集（写入 `session_context_obs`）**：
   - 在 `ingest` 扫描原始 `conversation` 时（剥离注入块之前），拦截以下三类上下文载体（匹配忽略大小写的文件名集合 `CONTEXT_FILES = {"claude.md", "agents.md", "gemini.md", ".cursorrules", ".clinerules", ".windsurfrules", "copilot-instructions.md"}` 或路径含 `/.claude/rules/`、`/.agent/rules/`、`/.cursor/rules/`）：
     - `read_tool`：`READ_TOOLS` 命中上述路径，且紧随其后的非报错 `tool_result.text` 非空 → 对该 `tool_result.text` 单独执行 `lexicon.find_hits`（`tool_result` 本身仍不进 `utterance` 表）；若未出现截断标记则 `complete_body = 1`。
     - `edit_tool`：`EDIT_TOOLS` 修改或新建上述文件 → 对新写入内容执行 `lexicon.find_hits`。
     - `injected_header`：剥离前命中 `# AGENTS.md instructions` 或携带上下文正文的注入块 → 对该块单独执行 `lexicon.find_hits`，`complete_body = 0`（注入块可能为裁剪片段）。
2. **项目×概念覆盖三态判定（`covered | uncovered | unknown`）**：
   - **`covered`（已覆盖）**：该项目最近一次 `session_context_obs` 实测命中该 `slug`，或存在生效时间早于最新会话的人工干预登记 `context_intervention`（且之后未被 `complete_body=1` 的新读取证伪）。
   - **`uncovered`（实证缺失）**：该项目存在近期 `complete_body=1` 的主上下文文件读取记录（确认拿到了当时的 `AGENTS.md`/`CLAUDE.md` 全文），但其中未命中该 `slug`。
   - **`unknown`（未观测到上下文快照）**：既无会话内上下文全文读取记录，也无该项目的人工干预登记。前端标为「未观测到上下文记录（建议核查并导出）」，不武断报「缺失」。
3. **治理前后 `misread_rate` 对照检验（对齐 `analysis.py` 决策实验室统计纪律）**：
   - **干预时间锚点 $T_0$**：优先取 `context_intervention` 中该项目包含 `slug` 的最早 `effective_ts`；若无人工登记，但先有 `uncovered` 会话、后在某次会话首次观测到 `covered`，则以首次 `covered` 的会话时间作为 `auto_observed` 锚点 $T_0$。
   - **前后队列切分**：在同一 `project` 内，比较 `u.ts < T_0`（干预前：$M_{\text{pre}} / N_{\text{pre}}$）与 `u.ts >= T_0`（干预后：$M_{\text{post}} / N_{\text{post}}$）的 user 侧用法误解率。
   - **样本门槛与聚类 Bootstrap**：
     - 门槛：$N_{\text{pre}} \ge 8$ 且 $N_{\text{post}} \ge 8$，且管理视图下该项目前后合计涉及成员数 $\ge 5$（`disclosure.MIN_AGGREGATE_PERSONS`）。不达标返回 `verdict = "insufficient"`，仅展示原始计数，不下结论。
     - 置信区间：以**会话 `session_key` 为聚类重采样单元**（防止单次长会话内反复提及同一词虚增独立样本量），使用固定种子 `BOOTSTRAP_SEED = 20260729` 做 1000 次重采样，求 $\Delta R = R_{\text{post}} - R_{\text{pre}}$ 的 95% 区间 $[L, U]$：
       - $U < 0$：`verdict = "improved"`（显著改善，附每百次用法节省的 Token/$）；
       - $L > 0$：`verdict = "regressed"`（误解率反而上升——提示定义措辞可能产生新歧义，自动提示复审词条定义）；
       - $0 \in [L, U]$：`verdict = "inconclusive"`（区间跨 0，标注「暂未观测到可测差异」）。

#### 5.7.4 服务端术语库差异预检导入与同构导出

1. **导出接口（`GET /api/concepts/termbase/export`）**：
   - 返回与客户端同构的结构 `{"version": 1, "lexicon_version": <int>, "exported_at": <int>, "concept_versions": {<slug>: <ver>}, "terms": [...]}`。
2. **导入接口（`POST /api/concepts/termbase/import`）**：
   - 支持可选参数 `"dry_run": true`——仅校验并返回 `{"proposed": N, "applied": M, "unchanged": K, "diffs": [...], "errors": [...]}` 差异明细而不写库，供导入前预览精确变更单。
3. **质疑澄清沉淀（`POST /api/concepts/dispute/resolve`）**：
   - 评审员或负责人在回复处理 `concept_dispute` 时，可选附带 `append_misconception`，自动预生成修改提案将澄清的误解边界补充进词条 `misconceptions`。

---

## 6. 视图规格

### 6.1 个人视图（`/concepts/me`，仅本人）

| 卡片 | 内容 | 数据来源 | 最低门槛 |
|---|---|---|---|
| 我与基线的差异 | 按 `sense` 分布与基线的差距排序的前 10 个术语；每项展开：基线定义、我的用法分布、3 条我的原文证据、各职能的表述 | term_usage（本人 user 侧） | 该术语本人用法 ≥5 |
| AI 最常误解我的词 | misread_rate 排序 + 代价（Token/$）+ 「加入项目上下文」按钮 | misread_event | 事件 ≥2 |
| 只有我在用的词 | 候选词中仅本人使用的（私有黑话）；可「提名入库」或「标记为无需收录」 | term_candidate | —— |
| 我的问卷结果 | 能力值 D_i 及 95% 区间；逐概念与共识答案的对照 | cct_result | 已作答 |
| 概念丰富度 | 本人使用过的不同义项数（原方案 B11），**明确标注丰富度高是优点** | term_usage | —— |
| 我认为基线有问题 | 每个概念旁都有入口 | concept_dispute | —— |

**措辞纪律**：只说「与基线的差异」，不说「错误」或「理解错了」；不显示任何横向排名；每个结论附原文证据，本人可以质疑。

### 6.2 团队 / 组织全貌（`/concepts`，全员）

| 页面 | 内容 |
|---|---|
| 概念地图 | 按 MDA 层 / 项目 / 职能分组的树表 + 共现网络（共现按 NPMI 排序，最少共现 3 次；社区划分用标签传播，纯标准库）。量值用条形和位置编码，不做词云 |
| 基线定义库 | 每个概念一页：标准定义、各职能表述、边界（misconceptions）、版本史、负责人、频次与使用人数、公开证据片段（≤20 条，经披露层过滤）、问卷共识强度（若已测评） |
| 多套理解 | λ1/λ2 < 3 或义项分布双峰的概念，以及各亚共识组的代表性表述（不显示组员名单） |
| 翻译网络 | 概念 ↔ 各职能表述的二部图；边宽为置信度，虚线为待确认，点边可以确认或否认（需 reviewer 权限） |
| 候选队列 | 满足 ≥3 人、≥2 项目的新词，G² 排序；任何成员都可以认领起草 |
| 趋势 | 术语月度使用量、新义项出现、基线变更时间线 |

### 6.3 管理诊断（`/concepts/diagnosis`，manager，聚合 ≥5 人）

| 模块 | 内容 | 行动建议 |
|---|---|---|
| 2×2 象限 | §2.1 的定义；点 = 概念，大小 = 使用量 | 🔴 右下：组织拉齐会 + 修订基线；🟡 左上：推广基线；⚪：指派负责人起草 |
| 跨职能同词异义 | `sense_jsd` 高 × 同项目共用度高的术语，附两侧的代表性表述 | 进入评审队列 |
| 人↔AI 误解代价 | 按术语、按项目汇总 misread 事件的 Token/$（标注精确回合核算占比）、纠正间隔中位数、当前上下文覆盖状态（`covered / uncovered / unknown`）及干预前后误解率对照（`improved / regressed / inconclusive / insufficient` + 95% 区间） | 一键导出该项目精简版术语段并登记合入；对 `regressed` 词条发起定义复审 |
| AI↔AI 保真度 | 子代理 prompt 中术语丢失率排名前列的项目（覆盖多源子代理派发工具） | 在项目上下文中要求派发时保留标准名 `pref_label` |
| 治理健康度 | 草稿积压、质疑未回复时长、无负责人概念数、缺定义概念数 | 指派负责人并催办 |
| 数据覆盖 | 有文本的会话占比、授权人数、各职能人数（<5 人的职能标灰）、携带 `turn_stats` 的精确计价会话占比 | 覆盖不足时整页显示「数据不足」，不出结论 |

**硬约束**：管理视图的任何 API 都不接受 `person` 参数；按职能或项目聚合时，若人数 <5 则整行不出数。

### 6.4 「降损耗」的直接出口：按项目裁剪的精简版 / 完整版上下文导出与生效登记

对 `AGENTS.md` / `CLAUDE.md` 上下文文件的实证研究（Gloaguen et al., 2026）表明：往根级上下文堆砌冗长说明不仅推高推理开销，还可能稀释注意力；真正有效的是**无法直接从代码推导的业务专有边界与常见误解反例**。据此，`GET /api/concepts/context` 提供项目感知的两档导出：

1. **项目自动裁剪（`?project=<name>`）**：默认筛出该项目历史会话中实际使用过或产生过误解的概念，过滤无关项目的词条。
2. **两档信息密度（`?mode=compact|full`，默认 `compact`）**：
   - **`compact` 精简版（推荐放入仓库根 `AGENTS.md` / `CLAUDE.md`）**：仅输出标准名、一句话定义、同义叫法统一提示与常见误解反例（`不是：wrong；实际是：actual`）。
   - **`full` 完整版（适合团队协作文档或详细速查）**：额外展开各职能 `renderings` 表述。
3. **干预登记闭环（`POST /api/concepts/context/intervene`）**：用户在 Web 端复制某项目的术语段后，可点击「登记已写入该项目上下文」（支持填写合入时间），写入 `context_intervention` 表作为 §5.7.3 前后误解率对照的时间锚点 $T_0$。

---

## 7. 效度验证（上线门槛）

| 检验 | 方法 | 门槛 | 不达标时 |
|---|---|---|---|
| 合成数据重建 | 仿照现有 `seed_mock.py` 的「植入已知效应」：造一批会话，植入「职能 A 把 X 用作义项 2」「术语 Y 触发纠正」「子代理派发丢词」「干预后误解率下降」等效应 | 植入效应全部被检出，且无植入的术语与子代理内部 `role=user` 块零误报 | 修管线；作为 CI 用例 |
| 多源归一化与回合成本守恒 | 构造多源（含 Devin、T3、Antigravity 新旧格式及子代理块）夹具 + `turn_stats` 计价测试 | 多源对话与工具命中一致；逐回合成本与 `session_cost` 守恒误差 $<10^{-6}$；无计量源输出 `unavailable` | 阻断合入 |
| 前后对照统计守恒 | 构造已知 $R_{\text{pre}}=0.40 \to R_{\text{post}}=0.05$（样本达标）与小样本（$<8$）两组合成项目 | 达标组判 `improved` 且区间全负；小样本组判 `insufficient`；单会话重复提及 20 次不虚增独立样本量 | 阻断合入 |
| 义项判定 POC | §5.3 | 与人工一致率 ≥ 人-人一致率 × 0.85（按语言分层） | 回退到 LLM 或人工 |
| 自动 vs 问卷 | 已测评概念上，`sense_jsd` 与 CCT 分歧度（1 − λ1/λ2 归一化，或亚共识数）做 Spearman 相关 | ρ ≥ 0.5 | `sense_jsd` 在管理视图中降级为「探索性」标签 |
| 误解信号 | 随机抽 100 个 misread_event 人工复核 | 精确率 ≥ 0.7 | 收紧匹配窗口 / 要求模型复核 |
| 外部效度 | 与导入的 Wiki / 术语表定义比较 | 高频候选词中已被文档收录者 ≥50% | 检查新词挖掘参数 |

门槛数字属于初值，第一轮真实数据跑完后需要回填调整，调整记录写入本文件。

---

## 8. 隐私、授权与权限

### 8.1 RBAC（已落地，五角色模型）

| 角色 | 权限 |
|---|---|
| member | 个人视图（仅本人）、团队全貌、提名候选、质疑基线、登记上下文干预、作答问卷 |
| concept_owner | 编辑所负责概念的草稿、回复所负责概念的质疑 |
| reviewer | 批准 / 驳回概念变更（**禁止自批**）、处理任意概念质疑、驳回公共候选词 |
| manager | 管理诊断（仅 ≥5 人聚合） |
| admin | 站点管理：成员职能与角色分配、停用词配置、冷启动批量直导、手工触发重建、模型端点配置（原设计中的 `steward` 已于 `schema.init` 自动归并入 `admin`） |

`admin` 与 `manager` **均没有**查看他人个人视图的权限（`rbac.can_view_personal` 硬拦截）。本人可以主动授权给指定账号（如导师），授权可随时撤销，每次受托查看均写入 `view_access_log` 并对本人可见。

### 8.2 授权分层

| 层级 | 客户端上传内容 | 语义模块可用范围 |
|---|---|---|
| 仅聚合 | aggregate 行 | 不参与 |
| 会话指标 | session 行（无文本） | 不参与 |
| 含明细 | + conversation | 只有**另外勾选「允许团队概念分析」**（`semantic_consent`）才进入 S1 |
| 含明细 + 公开 | + visibility=public | 原文片段可在公共视图中作为证据展示 |

`semantic_consent` 与现有 `detail` 分开设置：同意把对话传到 server 供自己回看，不等于同意纳入团队分析。撤回授权后，删除该人的所有 utterance / term_usage / misread_event，聚合结果在下次重建时刷新。

| R1 | 不用于绩效评估 | ①概念模块**绝不读取**任何效率/质量比率与评分列（`tcer` / `ntcer` / `ta_tcer` / `cpe` / `score` / `tier` / `net_loc` / `churn_ratio` / `tool_error_rate` 等），仅允许读取会话级/回合级 `cost_usd`、`total_tokens` 与 `turn_stats` 来核算**术语误解事件对项目造成的客观 Token/$ 损耗**（归因于词条与项目上下文，绝不横向排列人员）；②效率侧的「人员聚合 / 诊断 / 决策实验室」反向零读取 `concepts` 任何表；单测静态扫描钉死 |
| R2 | 个人视图仅本人或受托人可见 | API 层以登录身份决定数据主体（`u.owner == username`），不接受 `person` 参数；受托查看走 `?as=` 且须查验 `person_grant` |
| R3 | 聚合 ≥5 人 | `disclosure.py` 唯一出口 |
| R4 | 访问审计 | `view_access_log`（受托查看个人视图及管理员查看诊断均留痕） |
| R5 | 推断职能不下个人结论 | `function_source=inferred` 在个人视图中不参与职能对比 |

### 8.4 联网姿态

现有 server 的承诺是「运行时零联网」。语义层调用 jev/LLM 是新的外联行为，处理方式与客户端 #3/#38 保持一致：**未配置端点 = 零外联**（S0–S3、P1.5 全部闭环信号以及 S5 问卷测评全部纯本地可用）；配置由 `admin` 在 web 上完成，页面上明确列出会发送的数据范围（术语用法所在的句子窗口，≤400 字符，已脱敏）。推荐使用私有部署的 OpenAI 兼容端点；若使用 jev 等外部服务，需要在授权说明中写明。

---

## 9. 客户端零改动边界（100% 服务端自包含）

| 范围 | 位置 | 状态 | 说明 |
|---|---|---|---|
| 上传信封 `semantic_consent` | `upload_config` + `upload_client.build_payload` | ✅ 既有已落地 | 默认不勾选；仅 `detail=true` 且实名时生效 |
| **P1.5 全部演进能力** | `server/backend/concepts/` + `server/frontend/js/view-concepts.js` | ✅ 纯服务端内聚 | 子代理拼接隔离、历史块转译、四级精度计价与前后对照全部在服务端内聚完成 |
| **客户端代码零改动禁区** | `tcer/core/*` · `tcer/gui/*` | 🔒 硬约束 | **一行不改**，严格保持客户端代码与指标计算 100% 原样不变 |

---

## 10. 路线图

| 阶段 | 周期 | 交付 | 门禁 |
|---|---|---|---|
| **P0 地基**（✅ 已完成） | 1–2 周 | RBAC、person_profile 与职能导入页、semantic_consent、concept 表与术语库导入导出、disclosure.py、访问日志 | 红线测试全部通过 |
| **P1 零模型价值**（✅ 已完成） | 2–3 周 | S1 语料层、S2 已知术语命中与新词挖掘（含邻接字多样性与 Web 停用词管理）、S3 误解/换词/保真信号、基础上下文导出、Web 四页 + 成员与权限页 | 34 项单测与合成重建全绿 |
| **P1.5 零模型闭环加固**（✅ 已完成） | 1–2 周 | ①多源工具全集 + 服务端双路径子代理隔离 + 历史块转译；②四级精度误解代价与守恒校准；③上下文覆盖三态探测 + 干预台账 + 会话聚类 Bootstrap 前后误解率对照；④按项目裁剪的精简版/完整版上下文导出与质疑结论反哺 | 多源夹具、回合成本守恒与前后对照单测全绿；`tcer/` 零改动 |
| **P2 问卷测评** | 2–3 周 | 题目生成与审核、问卷页、经典 CCT + bootstrap、Pathfinder、节点级热力图、多套理解页 | λ 检验逻辑有单测；第一轮作答 ≥10 人 |
| **P3 语义层** | 3–4 周 | Classifier 抽象、jev/LLM 适配、义项判定与 JSD、POC 报告、2×2 象限、跨职能同词异义卡、model_call_log | POC 门禁；ρ ≥ 0.5 才进入管理视图 |
| **P4 深化** | 持续 | IM 聊天导出发言人解析与真「人↔人」跨职能协商分析、可选 embedding 召回的翻译网络、契合度时间序列 | 按需评估 |

演进逻辑：在进入需要题库组织（P2）或外部模型门禁（P3）的阶段前，先把**零模型链路的多源完整性、精确计价与治理前后效果实证闭环（P1.5）**打穿，让团队仅靠日常上传与术语治理就能跑通「发现高损术语 → 导出精简术语段入 `AGENTS.md` → 实证误解率下降」的闭环。

---

## 11. 模块与接口契约索引

### 11.1 代码结构（对齐真实仓库）

```
server/backend/concepts/
├── __init__.py
├── schema.py        建表与幂等列迁移（含 session_context_obs / context_intervention）
├── rbac.py          五角色 RBAC + person_grant 受托查看判定
├── profile.py       成员档案与授权开关
├── ingest.py        S1：多源工具全集、双路径子代理隔离、历史块转译、剥离/脱敏、上下文读取探测
├── lexicon.py       S2：已知术语匹配 + 邻接多样性/停用词/G² 新词挖掘
├── signals.py       S3：四级精度误解代价、AI 换词、AI↔AI 保真、干预前后聚类 Bootstrap 对照
├── governance.py    S6：提案评审、质疑澄清沉淀、精简/完整上下文导出、同构导入导出
├── disclosure.py    S7：唯一出口 + 门槛过滤 + 访问日志
├── pipeline.py      增量哈希重建调度、上下文观测落库、撤回授权级联清除
├── views.py         个人 / 团队全貌 / 管理诊断载荷组装
├── api.py           /api/concepts/* 路由分发
├── classify.py      [P3] Classifier 协议 + jev/llm/none 实现 + 缓存与记账
├── sense.py         [P3] 义项判定调度、分布、JSD、bootstrap
├── assess.py        [P2] 题目生成、问卷作答
├── cct.py           [P2] 经典 CCT（一致率矩阵、MINRES、幂迭代、bootstrap）
└── pathfinder.py    [P2] PFNET(r=∞,q=n-1) + 节点级 Jaccard
server/frontend/js/
└── view-concepts.js SPA 五视图：我的概念 / 团队概念 / 概念诊断 / 概念治理 / 成员与权限
tests/
└── test_server_concepts.py  合成效应重建、多源归一、红线隔离、治理流、前后对照与守恒单测
```

### 11.2 P1.5 新增与升级的 HTTP 接口契约

| 方法 | 路径 | 权限 | 请求 / 参数 | 响应契约 |
|---|---|---|---|---|
| GET | `/api/concepts/context` | member | `?project=<p>&slugs=a,b&mode=compact\|full` | `{"markdown": str, "included_slugs": [...], "mode": "compact"\|"full"}` |
| POST | `/api/concepts/context/intervene` | member | `{"project": str, "slugs": [...], "mode": "compact"\|"full", "effective_ts"?: int, "note"?: str}` | `{"ok": true, "id": int}` |
| GET | `/api/concepts/context/interventions` | member | `?project=<p>` | `{"interventions": [...], "effects": [...]}`（管理聚合字段同样经 `disclosure` 门控） |
| GET | `/api/concepts/termbase/export` | member | `?draft=0\|1` | `{"version": 1, "lexicon_version": int, "exported_at": int, "concept_versions": {slug: int}, "terms": [...]}` |
| POST | `/api/concepts/termbase/import` | member（`apply=true` 需 admin） | `{"termbase": {...}, "apply"?: bool, "dry_run"?: bool, "reason"?: str}` | `{"proposed": int, "applied": int, "unchanged": int, "diffs": [...], "errors": [...]}` |

---

## 12. 风险

| 风险 | 概率 | 影响 | 缓解 |
|---|---|---|---|
| 授权率低，文本覆盖不足 | 中高 | 高 | 先上线只对本人有用的个人视图（AI 误解我的词）作为授权的回报；覆盖不足时如实显示 |
| 员工认为被监视 | 中 | 极高 | 红线公示；管理视图只看聚合；本人可查访问记录；可退出 |
| 被挪用于绩效 | 中 | 极高 | R1 工程隔离 + 使用协议 |
| jev 中文义项判定不达标 | 中 | 中 | POC 门禁；回退 LLM；最坏情况只保留零模型信号 |
| 术语库义项清单不全 | 高 | 中 | `other` 占比告警 + 义项补全队列 |
| 小职能人数 <5 | 高 | 中 | 合并为「其他」，或只在组织级呈现 |
| 误解信号混入非术语原因的纠正 | 中 | 中 | 要求纠正消息与术语有关联（重提术语 / 编辑同一文件）；模型复核；抽检 |

---

## 附录 A · 与客户端现有术语能力的对应

| 客户端（#40） | server 对应 | 关系 |
|---|---|---|
| `termbase.TermEntry` | `concept.entry_json` | 同构，server 为团队权威源 |
| `find_terms_in_text` | S2 已知术语命中 | 直接复用 |
| F2 术语考古（单会话） | S2 新词挖掘（全团队）+ 候选队列 | 同一口径的团队版 |
| F3 反向查询（`is_term`/`which_term`） | 候选是否术语、别名对齐 | 复用题面，缓存键一致 |
| F4 歧义检测（D3 误读探针） | 义项判定（S4）+ 问卷边界题（S5） | misconceptions 同时充当义项清单和题库 |
| crosscheck 纠正交叉验证 | misread_event 复核 | 复用三问题面与灰色地带口径 |
| typesafe 缓存 / 计费记账 | model_call_log | 同一机制的 server 版 |

## 附录 B · 参考

- Romney, Weller & Batchelder (1986). [Culture as Consensus](https://www.bebr.ufl.edu/sites/default/files/Culture%20as%20Consensus.pdf)
- Weller (2007). [Cultural Consensus Theory: Applications and FAQ](https://journals.sagepub.com/doi/10.1177/1525822X07303502)
- Antoniak & Mimno (2018). [Evaluating the Stability of Embedding-based Word Similarities](https://direct.mit.edu/tacl/article/doi/10.1162/tacl_a_00008/43418/Evaluating-the-Stability-of-Embedding-based-Word-Similarities)
- Wendlandt et al. (2020). [Word Embeddings: Stability and Semantic Change](https://arxiv.org/pdf/2007.16006)
- Giulianelli et al. (2023). [Interpretable Word Sense Representations via Definition Generation](https://aclanthology.org/2023.acl-long.176/)
- Fedorova et al. (2024). [Definition generation for lexical semantic change detection](https://aclanthology.org/2024.findings-acl.339.pdf)
- [Large Language Models on Lexical Semantic Change Detection: An Evaluation](https://arxiv.org/html/2312.06002)
- Anthropic. [Clio](https://www.anthropic.com/research/clio)；[ZenML 对 Clio 管线的整理](https://www.zenml.io/llmops-database/privacy-preserving-llm-usage-analysis-system-for-production-ai-safety)
- Dunning (1993). [Accurate Methods for the Statistics of Surprise and Coincidence](https://aclanthology.org/J93-1003/)
- Gloaguen et al., ETH Zurich (2026). *Evaluating AGENTS.md: Repository-Level Context Files on SWE-bench Lite & AGENTbench*
- [SQLite FTS5 trigram 与 CJK 检索](https://zenn.dev/kanseilink/articles/kanseilink-fts5-trigram-cjk-20260507?locale=en)
- 内部参照：`doc/jev-research.md`（jev 语言、校准、逃生口）、AGENTS.md #38/#40/#41


---

## 附录 C · 实施状态与演进记录（更新至 2026-12-07）

| 阶段 | 状态 | 落点 |
|---|---|---|
| P0 地基 | ✅ 已上线 | `concepts/schema.py` · `rbac.py`（五角色，`steward` 已合并入 `admin`；admin 也看不了他人个人视图）· `profile.py` · `disclosure.py`（唯一出口）· `governance.py`（提案 → 评审 → 版本；质疑必须回复；同构导入导出）|
| P1 零模型信号 | ✅ 已上线 | `ingest.py` · `lexicon.py`（含邻接字多样性 + `lexicon_stopword` 停用词管理）· `signals.py` · `pipeline.py` · `views.py` · 前端 `view-concepts.js`（我的概念 / 团队概念 / 概念诊断 / 概念治理 / 成员与权限）· 客户端 `semantic_consent` |
| P1.5 零模型闭环加固 | ✅ 已上线 | `schema.py` · `ingest.py` · `signals.py` · `governance.py` · `pipeline.py` · `views.py` · `api.py` · 前端 `view-concepts.js` |
| P2 问卷测评 | ⏳ 待启动 | CCT / Pathfinder 未开始 |
| P3 语义层 | ⏳ 待启动 | 视图已留 `semantic: {enabled:false}` 占位，不输出假数字 |

**P0+P1 实现中对初版设计的修正（2026-09 ~ 2026-10）**：
1. 误解事件的判定比 §5.4 更保守：纠正必须**重提该术语**（强证据），或紧接下一轮且中间 AI 改过文件（弱证据，单独标注「强证据占比」）；纠正不重提、也没改文件的一律不归因。
2. AI 换词只在「用户本轮只提了一个术语、AI 只引入了一个新术语」时成对，多对多不判。
3. 新词挖掘加了**邻接字多样性**过滤（两侧各 ≥2 种邻接，且至少一侧有 ≥2 种真实邻接字）与可配置停用词表 `lexicon_stopword`，消除跨词碎片与高频通用工程词干扰。
4. 时间窗（趋势 / 跨职能共用）以**数据最新时间**为锚点，而非服务器当前时间。
5. 概念页隐藏顶部时间 / 成员 / 项目筛选；站点级角色与职能管理统一收口至管理员菜单「成员与权限」（`renderConceptsSite`）。

**P1.5 零模型闭环加固补充记录（2026-12）**：
1. 服务端语料层补齐多源工具分类、历史 Antigravity 上传块转译、机器编排消息剥离及双路径子代理转录硬隔离，消除子代理 prompt 混入主会话用户发言导致的轮次漂移。
2. 误解事件计价升级为 `exact_turn / exact_ts / block_share_est / unavailable` 四级精度与会话总成本守恒校准；新增会话级上下文读取观测与按 `session_key` 聚类的 Bootstrap 干预前后误解率对照。

**现有验证基线**：`tests/test_server_concepts.py`（37 例全绿，含植入效应重建、多源子代理隔离、回合成本守恒、前后对照、授权撤回清除、停用词、红线与治理流程）；`seed_concepts.py` 造数脚本。
