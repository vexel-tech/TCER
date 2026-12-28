//! Single Source of Truth (SSOT) for the six-group metric system and per-model comparison.
//!
//! Ported 1:1 from `tcer/gui/metric_defs.py` and elevated into `tcer-core` so Desktop
//! (Tauri + React), Self-contained HTML Reports, CSV/Markdown Exports, and Team Server
//! share byte-identical labels, tooltips, source-support gates, raw chart values,
//! and display formatting.

use crate::format as fmt;
use crate::metrics::{self, ModelComparison};
use crate::models::SessionReport;
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

pub const UNSUPPORTED_LABEL: &str = "不适用";

pub const APPROX_KEYS: &[&str] = &["total_tokens"];
pub const FEATURED_KEYS: &[&str] = &["total_tokens", "chr", "net_loc", "cost", "tcer"];

pub const SOURCE_LABELS: &[(&str, &str)] = &[
    ("claude", "ClaudeCode"),
    ("codex", "Codex"),
    ("opencode", "OpenCode"),
    ("omp", "Oh My Pi"),
    ("pi", "Pi"),
    ("antigravity", "Antigravity"),
    ("t3", "T3 Code"),
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Metric {
    pub key: String,
    pub name: String,
    pub unit: String,
    pub tip: String,
    pub level: String,
    pub sentiment: String,
    pub fmt: String,
    pub additive: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subgroup {
    pub name: String,
    pub metrics: Vec<Metric>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    pub id: String,
    pub name: String,
    pub metrics: Vec<Metric>,
    pub subgroups: Option<Vec<Subgroup>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConceptNote {
    pub name: String,
    pub explanation: String,
    pub level: String,
}

/// Complete serializable SSOT metadata bundle for TypeScript / Web UI consumption.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetricSchemaBundle {
    pub groups: Vec<Group>,
    pub model_groups: Vec<Group>,
    pub concept_notes: Vec<ConceptNote>,
    pub featured_keys: Vec<String>,
    pub approx_keys: Vec<String>,
    pub source_labels: BTreeMap<String, String>,
    pub native_sources: Vec<String>,
    pub orchestration_sources: Vec<String>,
    pub unsupported_label: String,
}

#[derive(Debug, Clone, Copy)]
pub enum NativeVal<'a> {
    None,
    Int(i64),
    Float(f64),
    Text(&'a str),
}

fn m(
    key: &str,
    name: &str,
    unit: &str,
    tip: &str,
    level: &str,
    sentiment: &str,
    additive: bool,
) -> Metric {
    Metric {
        key: key.to_string(),
        name: name.to_string(),
        unit: unit.to_string(),
        tip: tip.to_string(),
        level: level.to_string(),
        sentiment: sentiment.to_string(),
        fmt: session_fmt_for(key).to_string(),
        additive,
    }
}

pub fn session_fmt_for(key: &str) -> &'static str {
    match key {
        // G1
        "subagent" | "turns" | "started" | "last_time" | "duration" | "active_duration"
        | "models" | "tools" | "entrypoint" | "cli_version" | "thread_source"
        | "approval_policy" | "sandbox_policy" | "reasoning_effort" | "hook_overhead"
        | "reasoning_time" => "text",
        "killed_subagents" | "latency" | "slash_commands" | "plan_modes" | "memory_files" => "int",
        "user_gap_median" => "float:0.0",
        // G2
        "total_tokens" | "input" | "output" | "cache_write" | "cache_read"
        | "reasoning_tokens" | "partial_usage_turns" | "unattributed_input"
        | "unattributed_output" | "context_window" => "int",
        "context_window_used" => "pct",
        "output_tps" | "est_output_tps" => "float:0.0",
        // G3
        "chr" | "cache_write_ratio" | "non_cached_input_ratio" => "pct",
        "io_ratio" => "float:0.1",
        "caf" | "cache_efficiency" => "float:0.00",
        // G4
        "net_loc" | "code_loc" | "added" | "deleted" | "first_edit_turn" | "test_loc"
        | "doc_loc" | "thinking_count" | "files_touched" | "high_churn_files"
        | "unseen_writes" | "retry_loops" | "retry_loop_max" | "compactions"
        | "compaction_cost" | "web_searches" | "image_inputs" | "aborted_tasks"
        | "rate_limit_hits" | "user_modified" | "revert_events" | "read_truncations" => "int",
        "churn" | "bash_ratio" | "edit_verify_ratio" | "edit_ratio" | "exploration_ratio"
        | "search_edit_ratio" | "read_before_write" | "tool_error_rate" | "first_pass_ratio"
        | "reasoning_ratio" | "loc_confidence" | "task_completion" | "rate_limit_peak"
        | "patch_success" => "pct",
        "read_write_ratio" | "ttft" | "ttft_p95" => "float:0.0",
        "cost_vs_reported" => "float:0.00",
        // G5
        "cost" | "cpe" => "money",
        "cost_per_mt" => "money2",
        "turn_cost_share" => "pct",
        // G6
        "tcer" => "float:0.0",
        "efficiency_decay" | "bl_tcer" | "bl_cpe" => "float:0.00",
        _ => "text",
    }
}

static SOURCE_SUPPORT_MAP: Lazy<HashMap<&'static str, HashSet<&'static str>>> = Lazy::new(|| {
    let set = |items: &[&'static str]| -> HashSet<&'static str> { items.iter().copied().collect() };
    HashMap::from([
        (
            "subagent",
            set(&[
                "claude",
                "codex",
                "opencode",
                "omp",
                "pi",
                "antigravity",
                "t3",
            ]),
        ),
        ("killed_subagents", set(&["antigravity"])),
        ("memory_files", set(&["claude"])),
        (
            "reasoning_tokens",
            set(&[
                "claude",
                "codex",
                "opencode",
                "omp",
                "pi",
                "antigravity",
                "t3",
            ]),
        ),
        (
            "reasoning_ratio",
            set(&[
                "claude",
                "codex",
                "opencode",
                "omp",
                "pi",
                "antigravity",
                "t3",
            ]),
        ),
        ("partial_usage_turns", set(&["t3"])),
        ("unattributed_input", set(&["t3"])),
        ("unattributed_output", set(&["t3"])),
        ("context_window", set(&["codex"])),
        ("context_window_used", set(&["codex"])),
        ("output_tps", set(&["omp", "pi"])),
        (
            "est_output_tps",
            set(&["claude", "codex", "opencode", "omp", "pi", "t3"]),
        ),
        ("latency", set(&["omp", "pi"])),
        ("efficiency_decay", set(&["claude"])),
        ("ttft", set(&["codex", "omp"])),
        ("ttft_p95", set(&["codex", "omp"])),
        ("rate_limit_peak", set(&["codex"])),
        ("patch_success", set(&["codex"])),
        ("aborted_tasks", set(&["codex", "omp", "pi"])),
        ("active_duration", set(&["codex", "omp", "pi"])),
        ("user_modified", set(&["claude"])),
        ("revert_events", set(&["opencode"])),
        ("hook_overhead", set(&["claude"])),
        (
            "slash_commands",
            set(&["claude", "omp", "pi", "antigravity", "t3"]),
        ),
        ("plan_modes", set(&["claude", "omp"])),
        ("compaction_cost", set(&["claude", "omp", "pi"])),
        ("loc_confidence", set(&["claude"])),
        ("cost_vs_reported", set(&["claude", "opencode", "omp", "pi"])),
        ("read_truncations", set(&["claude"])),
        ("reasoning_time", set(&["opencode"])),
        ("rate_limit_hits", set(&["claude", "codex", "omp"])),
        ("task_completion", set(&["codex"])),
        (
            "compactions",
            set(&["claude", "codex", "opencode", "omp", "pi", "antigravity"]),
        ),
        (
            "web_searches",
            set(&["claude", "codex", "omp", "pi", "antigravity", "t3"]),
        ),
        (
            "image_inputs",
            set(&["claude", "codex", "opencode", "omp", "pi"]),
        ),
        (
            "cache_write",
            set(&["claude", "codex", "opencode", "omp", "pi", "t3"]),
        ),
        (
            "cache_write_ratio",
            set(&["claude", "codex", "opencode", "omp", "pi", "t3"]),
        ),
        (
            "cache_efficiency",
            set(&["claude", "codex", "opencode", "omp", "pi", "t3"]),
        ),
    ])
});

static UNMETERED_KEYS: Lazy<HashSet<&'static str>> = Lazy::new(|| {
    [
        "total_tokens",
        "input",
        "output",
        "cache_write",
        "cache_read",
        "reasoning_tokens",
        "context_window_used",
        "est_output_tps",
        "output_tps",
        "chr",
        "io_ratio",
        "caf",
        "cache_efficiency",
        "cache_write_ratio",
        "non_cached_input_ratio",
        "reasoning_ratio",
        "reasoning_time",
        "ttft",
        "ttft_p95",
        "latency",
        "active_duration",
        "cost",
        "cost_per_mt",
        "cpe",
        "turn_cost_share",
        "cost_vs_reported",
        "tcer",
        "efficiency_decay",
    ]
    .into_iter()
    .collect()
});

fn support_note(key: &str) -> Option<String> {
    let allowed = SOURCE_SUPPORT_MAP.get(key)?;
    let names: Vec<&str> = SOURCE_LABELS
        .iter()
        .filter(|(s, _)| allowed.contains(s))
        .map(|(_, label)| *label)
        .collect();
    Some(format!(
        "⚠️ 仅以下数据源提供此字段：{}；其余来源显示「{}」。",
        names.join("、"),
        UNSUPPORTED_LABEL
    ))
}

fn enrich_metric_tip(mut metric: Metric) -> Metric {
    if let Some(note) = support_note(&metric.key) {
        metric.tip = format!("{}\n{}", metric.tip, note);
    }
    metric
}

fn build_subgrouped(id: &str, name: &str, mut subgroups: Vec<Subgroup>) -> Group {
    for sg in &mut subgroups {
        sg.metrics = sg
            .metrics
            .drain(..)
            .map(enrich_metric_tip)
            .collect();
    }
    let flat: Vec<Metric> = subgroups
        .iter()
        .flat_map(|sg| sg.metrics.iter().cloned())
        .collect();
    Group {
        id: id.to_string(),
        name: name.to_string(),
        metrics: flat,
        subgroups: Some(subgroups),
    }
}

fn build_group(id: &str, name: &str, metrics: Vec<Metric>) -> Group {
    Group {
        id: id.to_string(),
        name: name.to_string(),
        metrics: metrics.into_iter().map(enrich_metric_tip).collect(),
        subgroups: None,
    }
}

pub static GROUPS: Lazy<Vec<Group>> = Lazy::new(|| {
    vec![
        build_group(
            "G1",
            "会话概况",
            vec![
                m("turns", "请求数", "", "会话内向模型 API 发起的请求总数（成功返回且带用量的；与 cc-switch 的「请求数」同口径——一次请求对应一条助手响应）。\n括号内为跳过的零 usage 桩（thinking stub / 占位行）。", "basic", "", true),
                m("started", "开始时间", "", "会话首个事件的时间戳（Claude 为首条助手回复；其余源含会话头/首条用户消息）。", "basic", "", false),
                m("last_time", "结束时间", "", "会话最后事件的时间戳（Claude 为末条助手回复；其余源含收尾事件），配合「开始时间」可判断活跃时段。", "basic", "", false),
                m("duration", "持续时长", "小时", "会话从首条事件到末条事件的真实跨度（历经时长），含用户阅读、测试、排错与暂停等待。", "basic", "", false),
                m("active_duration", "计算耗时", "小时", "模型实际生成与运行的累计时间（AI 纯计算耗时），不含用户思考、阅读与等待。\n与「持续时长」对比可直观展现人机协作中 AI 的真实占用时间。\n说明：Codex / Oh My Pi 提供单次补全精确耗时；Claude 仅记录整轮墙钟，显示「不适用」。", "basic", "", false),
                m("models", "模型", "", "该会话使用的 AI 模型（友好名），同一会话可能混用多个。", "basic", "", false),
                m("tools", "工具调用", "", "Claude Code 调用的工具及次数，点击查看详细列表。", "basic", "", true),
                m("latency", "平均延迟", "毫秒", "公式：各次 API 请求耗时的平均值（逐请求 duration 求均值）\n推荐：越低越好（编程模型一次补全含长思考，几十秒属常见）\n说明：与 cc-switch 的「平均延迟」同口径——模型处理一次请求的完整耗时。Codex / Oh My Pi 提供单次补全精确耗时；Claude 只记录整轮墙钟（含工具执行与等待，实测可达十几分钟），无法还原单请求耗时，显示「不适用」。", "basic", "down", false),
                m("user_gap_median", "用户响应间隔", "分", "公式：相邻回合时间戳间隔的中位数（只统计 1–30 分钟的间隔）\n怎么看：你的「出手节奏」——间隔长说明每次回来都带着想清楚的新指令。\n说明：<1 分钟的连发与 >30 分钟的离开不计入。", "basic", "", false),
                m("entrypoint", "启动方式", "", "会话启动入口：claude-vscode（VS Code 扩展）、claude-cli（命令行）等。", "basic", "", false),
                m("memory_files", "项目记忆文件", "", "当前项目 memory/ 目录下的文件数量（项目级指标，项目汇总与会话视图均显示同一计数）。点击查看文件列表并可跳转到目录。", "basic", "", false),
                m("cli_version", "客户端版本", "", "会话记录中的 CLI / 客户端版本（各源行级字段；缺失显示 -）。", "basic", "", false),
                m("thread_source", "线程来源", "", "本地代理线程来源分类：Devin 为 local/cloud；T3 Code 是编排器，显示实际干活的驱动来源（devin / antigravity / claude 等）。", "basic", "", false),
                m("approval_policy", "审批策略", "", "本地代理记录中的审批策略，帮助解释命令是否需要用户批准。", "basic", "", false),
                m("sandbox_policy", "沙箱策略", "", "本地代理记录中的沙箱策略 / permission profile，帮助解释工具可用范围。", "basic", "", false),
                m("reasoning_effort", "推理强度", "", "本地代理记录中的 reasoning effort；不同模型或配置可能为空。", "basic", "", false),
                m("plan_modes", "计划模式", "", "会话中进入计划模式（plan mode）的次数——先规划后动手的工作流信号。", "basic", "", true),
                m("slash_commands", "斜杠命令", "", "以 / 开头或经命令面板发送的用户消息数——工作流自动化程度的信号。", "basic", "", true),
                m("hook_overhead", "钩子开销", "", "stop hook（lint/test 等用户配置的钩子）的累计耗时与失败次数——「你自己装的钩子拖慢了多少」。", "basic", "down", false),
                m("subagent", "子代理", "", "并入该会话的子代理数量。子代理是代理为复杂任务自动拆出的并行助手（Claude Code 的 Task / Antigravity 的 invoke_subagent 等），其 Token 与代码行合并计入父会话。Antigravity 具名 worker 在括号内列出。", "basic", "", true),
                m("killed_subagents", "被移除子代理", "", "协调者主动移除的子代理数（Antigravity Swarm 的 killed worker）——其产出被丢弃、已消耗的 Token 全部浪费，是编排失控/返工的直接信号。", "basic", "down", true),
            ],
        ),
        build_group(
            "G2",
            "Token 用量",
            vec![
                m("total_tokens", "总 Token", "", "公式：输入 + 输出 + 缓存\n推荐：视任务而定\n说明：约 1 英文词≈1.3 Token、1 中文字≈2 Token。", "basic", "", true),
                m("input", "输入", "", "非缓存的输入 Token，按全价计费。单价随模型而定（Anthropic 通用回退价约 $3/百万，mimo/glm 等更低），实际逐模型计价。", "basic", "", true),
                m("output", "输出", "", "AI 生成的输出 Token（代码、文字、思考），单价最高。随模型而定（Anthropic 回退价约 $15/百万），实际逐模型计价。", "basic", "", true),
                m("cache_write", "缓存创建", "", "首次写入缓存的 Token 数。单价随模型而定（Anthropic 回退价约 $3.75/百万，部分路由模型为 0）。", "basic", "", true),
                m("cache_read", "缓存命中", "", "从缓存读取的 Token 数，单价远低于普通输入（Anthropic 回退价约 $0.30/百万，为输入的 1/10），命中越多越省。", "basic", "", true),
                m("reasoning_tokens", "推理输出", "", "本地代理单独暴露的推理输出 Token；它已包含在「输出」中，这里只作为推理占比分析，不重复计费。", "basic", "", true),
                m("partial_usage_turns", "部分计量回合", "", "usageStatus=partial 的 provider 回合数：已包含的 Token 计数有效并计入总量，但完整回合总量未知，因此会话成本/Token 是下限而非完整精确值。", "basic", "down", true),
                m("unattributed_input", "未归因输入", "", "T3 otherUsage 中真实存在但缺少缓存/模型拆分的输入 Token（原生子代理、压缩等）。它们不并入逐模型精确计价，单列以防止静默漏计或编造成本。", "basic", "down", true),
                m("unattributed_output", "未归因输出", "", "T3 otherUsage 中真实存在但缺少模型归因的输出 Token。单列暴露计量盲区，不按默认价格伪造成本。", "basic", "down", true),
                m("context_window", "上下文窗口", "", "本地代理上报的 model_context_window，表示当前模型上下文窗口大小。", "basic", "", false),
                m("context_window_used", "窗口使用率", "", "公式：峰值输入 ÷ 上下文窗口\n说明：衡量「最挤的一轮」相对模型窗口的压力；≈1 表示顶满窗口，>1 偶见（上报窗口偏小或含系统开销）。不用会话累计总输入，避免多轮会话虚高到几十倍。", "basic", "down", false),
                m("est_output_tps", "估算输出速度", "token/秒", "公式：Σ 合格响应的输出 Token ÷ Σ 合格响应的估算耗时（秒）\n推荐：越高越快（仅供粗略参考）\n说明：≈ 估算值。耗时由日志时间戳推算，含首字等待（等模型开始吐字的时间），所以比代理实测的生成速度低，两者不可直接比较。\n门槛：单个响应输出 ≥ 200 Token 且耗时 ≥ 1 秒（耗时只收 0.1 秒–1 小时）才计入；汇总用「总输出 ÷ 总耗时」，不做逐条平均，避免被短响应带歪。\n耗时来源：Claude = 该响应首块沿 parentUuid 向上第一个非附件行的时间戳 → 同 message.id 各块最晚时间戳（要求有 stop_reason 且见到首块）；Codex = 按事件顺序推算（请求起点行 → token_count / token_usage_record）；OpenCode = time.streamed（缺则 completed）− created；Oh My Pi / Pi = 每响应自报 duration。Antigravity 无此数据，显示「不适用」。", "basic", "up", false),
                m("output_tps", "输出吞吐", "token/秒", "公式：Σ 输出 Token ÷ Σ 单次补全自报耗时（秒），不设输出/耗时门槛\n推荐：越高越快（仅供粗略参考）\n说明：每秒生成多少输出 Token，取每次 API 补全自报的 duration（仅 Oh My Pi / Pi 提供，含首字等待）。Codex 的 task_complete 耗时是整任务墙钟（含工具执行）、Claude 只有整轮墙钟，均不能当单次生成耗时，故这两者显示「不适用」——想跨源比较请看「估算输出速度」。", "basic", "up", false),
            ],
        ),
        build_group(
            "G3",
            "缓存效率",
            vec![
                m("chr", "缓存命中率", "", "AI 读进来的上下文里，有多少是从缓存直接拿的（便宜），而不是重新付全价。\n怎么看：≥85% 优秀 · 70–85% 良好，越高越省钱（缓存读只要全价的 1/10）。\n想提高：别频繁改提示词/系统设定，保持上下文稳定。", "basic", "up", false),
                m("io_ratio", "输入输出比", "", "AI 每写出 1 个字（Token），背后读进了多少字的上下文。\n怎么看：没有绝对好坏。对话越长、缓存越多这个值越大，更多反映「上下文有多厚」而非效率；>300 可能上下文过于庞大。\n总输入 ÷ 输出", "basic", "", false),
                m("caf", "缓存复用因子", "", "输入里有多大比例是「反复复用的缓存」，而不是每次都新读一遍。\n怎么看：=1 表示完全没复用，越大越好。\n偏技术的修正项，主要用于公平比较效率，日常可不深究。", "basic", "up", false),
                m("cache_efficiency", "缓存读写比", "", "从缓存「读出」的量 ÷ 写入缓存的量。>1 就说明缓存回本了——同一份上下文被重复利用。\n怎么看：>1 回本，≥2 说明工作流成熟、上下文很稳定。", "basic", "up", false),
                m("cache_write_ratio", "缓存写入占比", "", "这次输入里，有多少是「第一次见、需要新建缓存」的部分。\n怎么看：越低越好（说明大多命中了已有缓存）；首次会话或一次性灌入大量新内容时偏高很正常。", "basic", "down", false),
                m("non_cached_input_ratio", "非缓存输入占比", "", "输入里完全没走缓存、按全价付费的比例。\n怎么看：越低越好（越多来自缓存＝越省）；首次会话天然偏高。", "basic", "down", false),
            ],
        ),
        build_subgrouped(
            "G4",
            "代码产出与质量",
            vec![
                Subgroup {
                    name: "基础".to_string(),
                    metrics: vec![
                        m("net_loc", "净增行", "", "公式：写入行 − 删除行\n推荐：视任务而定（正值=增长，负值=重构/精简）\n说明：会话内 Write/Edit/MultiEdit 工具调用逐条统计的真实产出行数，不依赖 git。", "basic", "", true),
                        m("added", "写入行", "", "工具调用写入的总行数（代码/文档/配置，含重写/覆盖）。", "basic", "", true),
                        m("deleted", "删除行", "", "工具调用删除的总行数（代码/文档/配置）。", "basic", "", true),
                        m("files_touched", "涉及文件", "", "会话中读取、写入或编辑过的独立文件数，点击查看列表。", "basic", "", false),
                        m("code_loc", "代码行", "", "公式：净增行 − 文档行 − 测试行\n推荐：视任务而定（正值=增长，负值=重构/精简）\n说明：纯代码源文件的净增行（.py/.gd/.tscn 等产出，扣除文档与测试）；与「文档行」对偶。", "basic", "", true),
                        m("test_loc", "测试行", "", "测试文件（*test*.py、*/tests/ 等）的净增行，反映测试投入。", "basic", "", true),
                        m("doc_loc", "文档行", "", "文档/策划文本（*.md、*.txt、*.rst、*/docs/ 等）的净增行，反映文档投入。\n注：Word/Excel 等二进制文件不计——AI 的编辑是文本行模型，无法对其产出行数；策划通常在 .md/.txt 起草后再转成 Office。", "basic", "", true),
                    ],
                },
                Subgroup {
                    name: "行为".to_string(),
                    metrics: vec![
                        m("read_write_ratio", "读写比", "", "公式：Read ÷（Write + Edit）\n推荐：Read 为改动数的 3 倍以上较健康（仅供参考）\n说明：反映「先读后改」习惯。分子除 Read 外还计入抓取/读取类 MCP 工具（fetch/scrape/extract 等，经它们阅读的上下文同样是「读」）；经 Bash 的 cat/head 阅读不计入——创作/调试类会偏低，不必据此判定「盲写」。", "basic", "up", false),
                        m("edit_ratio", "编辑占比", "", "公式：Edit ÷（Edit + Write）\n推荐：>70%\n说明：越高越偏增量修改而非整文件重写；新建文件多时自然偏低。", "basic", "up", false),
                        m("exploration_ratio", "探索占比", "", "公式：（Grep + Glob + 网页搜索 + 搜索类 MCP 工具）÷ 总工具调用\n推荐：视任务而定（仅供参考）\n说明：Claude Code 大量探索走 Bash（rg/find/cat）与子代理，均不计入分子；分母含 Bash/TodoWrite 等，故实测普遍低于直觉。仅作粗略趋势参考。", "basic", "", false),
                        m("bash_ratio", "Bash 占比", "", "公式：Bash/PowerShell 调用 ÷ 总工具调用\n说明：量化「经 Bash 完成的阅读/搜索」盲区暴露面——占比越高，读写比与探索占比越失真（cat/rg/find 不计入专用工具统计）。", "basic", "", false),
                        m("first_edit_turn", "首次编辑回合", "", "第一次 Write/Edit 发生在第几回合——动手前的探索/热身长度。\n说明：调研/审查类会话可能从不动手（显示 -）；过早动手 + 高返工 = 盲写信号。", "basic", "", false),
                        m("edit_verify_ratio", "改后验证率", "", "公式：Write/Edit 后 3 回合内出现 Bash（跑测试/编译/lint）的占比\n推荐：越高越好\n说明：与「搜索后编辑比」互补——搜完是否动手、改完是否验证。", "basic", "up", false),
                        m("search_edit_ratio", "搜索后编辑比", "", "公式：搜索（Grep/Glob）后 3 回合内发生 Edit/Write 的占比\n推荐：越高越好\n说明：衡量「搜完是否跟进修改」的工作流;按回合就近匹配(不绑定具体文件，因 Grep 的 path 多为目录)；偏低=搜索后未动手(探索过度)。", "basic", "up", false),
                        m("read_truncations", "读取截断", "", "Read 结果因过长被截断的次数——每次截断都读入了用不上的内容又要重读，是上下文浪费的直接信号。", "basic", "down", true),
                        m("reasoning_time", "思考耗时", "秒", "推理（reasoning）内容块的累计生成耗时。", "basic", "", false),
                        m("thinking_count", "思考次数", "", "AI 输出 thinking（推理）内容块的次数,消耗 output token。⚠️ 对推理类模型(mimo/glm/带思考的 Claude)几乎每回合都有,≈回合数,并非「复杂度」信号;关闭思考的会话则恒为 0。", "basic", "", true),
                        m("reasoning_ratio", "推理输出占比", "", "公式：推理输出 Token ÷ 输出 Token\n说明：部分本地代理会把推理输出 Token 单独上报，比例越高通常表示更多输出预算用于推理。", "basic", "", false),
                        m("compactions", "上下文压缩", "", "本地代理记录中的上下文压缩次数；数值高表示会话发生过上下文压缩或窗口替换。", "basic", "", true),
                        m("compaction_cost", "压缩代价", "", "公式：Σ 压缩丢弃 Token（Claude compactMetadata 的 cumulativeDroppedTokens 或 pre−post；Oh My Pi / Pi 为 compaction 条目的 tokensBefore−tokensAfter）；括号内为压缩前上下文峰值与压缩总耗时。\n说明：回答「压缩到底丢了多少、值不值」——丢弃量 × 重新读入单价即压缩的隐性成本；部分版本只记 preTokens（无丢弃量字段）时显示 0，仅括号信息可用。", "basic", "down", true),
                        m("loc_confidence", "LOC 可信度", "", "公式：1 − |回放−patch| ÷ patch 行数（回放 added/deleted vs Claude 自算 structuredPatch）\n说明：给「净增行」标置信度——吻合率低提示回放假设失效（如 replace_all 多处替换只计一次），该会话的 LOC 类指标需谨慎读。", "basic", "up", false),
                        m("web_searches", "网页搜索", "", "本地代理记录中的网页搜索数量；旧格式仅有结束事件时用结束事件兜底。", "basic", "", true),
                        m("image_inputs", "图片输入", "", "用户消息中携带的远程图片和本地图片数量合计。\nCodex 来自 images/local_images；OpenCode 来自 image file part；omp/pi 来自内联 image 内容块。", "basic", "", true),
                    ],
                },
                Subgroup {
                    name: "质量".to_string(),
                    metrics: vec![
                        m("churn", "返工率", "", "公式：自返工删除行 ÷ 写入行\n推荐：≤15%，越低越好\n说明：只计「本会话先写入、随后又被自己删除/替换」的行(真正的返工);删除会话之外的既有代码算正常编辑，不计入。0% 即一次写对。", "basic", "down", false),
                        m("read_before_write", "先读后写率", "", "公式：写入/编辑前曾被 Read 的文件占比\n推荐：越高越好（仅供参考）\n说明：低值多见于「新建文件」(无需先读)或经 Bash cat 阅读(不计入)的情形;并非都等于危险盲写,需结合任务类型看。", "basic", "up", false),
                        m("tool_error_rate", "工具错误率", "", "公式：工具出错次数 ÷ 总工具调用\n推荐：越低越好\n说明：反映操作可靠性，偏高常因文件不存在、命令失败、Edit 匹配不到；审查/探索类自然略高。\n口径分两档：Codex / Antigravity / T3 / Devin 的命令非零退出即计出错（测试没跑过也算）；Claude / omp / Pi / OpenCode 只认工具自己标记的错误，命令非零退出不计。跨源比较时须知。", "basic", "down", false),
                        m("retry_loops", "重试循环", "", "公式：同工具对同一路径连续重复调用 ≥3 次的循环个数\n推荐：0，越少越好\n说明：卡死信号——错误率只给比例，循环给结构：同一文件反复 Edit 失败、反复 Read 同一大文件，往往是陷入死循环的回合级证据。无路径的工具（Bash）不参与。", "basic", "down", true),
                        m("retry_loop_max", "最长重试", "", "公式：最长一次重试循环的连续重复次数\n推荐：≤3，越低越好\n说明：单个循环烧掉的回合数上限，与「重试循环」个数互补——个数少但很长时更值得复盘。", "basic", "down", false),
                        m("first_pass_ratio", "一次写对率", "", "公式：只编辑 1 次的文件数 ÷ 被编辑文件总数\n推荐：越高越好\n说明：与「高返工文件」互补的正面质量信号——一次到位、无需返场修改的文件占比。", "basic", "up", false),
                        m("high_churn_files", "高返工文件", "", "公式：被编辑 ≥3 次的文件数\n推荐：越少越好\n说明：同一文件反复修改多为一次没改对，比整体返工率更聚焦的质量信号。", "basic", "down", false),
                        m("unseen_writes", "盲写文件", "", "公式：Write 写入「此前未读取/未接触」文件的次数\n推荐：越低越可靠\n说明：既反映「盲写」习惯，也是净增行高估的上界——覆写已有文件会把旧内容计为新增。", "basic", "down", true),
                        m("task_completion", "任务完成率", "", "公式：task_complete ÷ task_started\n说明：本地代理任务开始 / 完成 / 中断事件给出的任务完成情况。", "basic", "up", false),
                        m("ttft", "首字延迟", "秒", "本地代理记录的首字延迟，表示任务从开始到首个模型输出的耗时；取逐回合首字延迟的中位数（比最小值更能代表平时的等待，无逐回合样本时回退会话最小值）。", "basic", "down", false),
                        m("ttft_p95", "首字延迟P95", "秒", "逐回合首字延迟样本的 P95 尾部值——「最卡的那些回合有多慢」，比最小值更能反映真实等待体验。", "basic", "down", false),
                        m("rate_limit_peak", "配额峰值", "", "限流窗口配额的峰值占用比例（primary/secondary 取最大）。\n接近 100% 说明会话逼近限流边缘，比「限流命中次数」更早预警。", "basic", "down", false),
                        m("patch_success", "补丁成功率", "", "公式：patch_apply_end.success ÷ patch_apply_end 总数\n说明：本地代理补丁应用事件的成功率，能解释 Edit 失败或工具错误率。", "basic", "up", false),
                        m("aborted_tasks", "中断任务", "", "本地代理任务中断次数。用户中断、取消或运行中止时会增加。\nCodex 来自 turn_aborted 事件；omp/pi 来自 stopReason=='aborted' 的回合。", "basic", "down", true),
                        m("rate_limit_hits", "限流命中", "", "限流命中次数：Claude 为 429 API 错误行，Codex 为限流快照记录。", "basic", "down", true),
                        m("user_modified", "人工修正", "", "AI 写入文件后被用户手动修改过的工具结果数（toolUseResult.userModified）。\n偏高说明 AI 产出常需要人再加工——最直接的产出质量信号之一。", "basic", "down", true),
                        m("revert_events", "回退事件", "", "用户回退（revert/rewind）AI 改动的事件数——「产出被拒绝」的显式信号。", "basic", "down", true),
                    ],
                },
            ],
        ),
        build_group(
            "G5",
            "成本分析",
            vec![
                m("cost", "总成本", "美元", "公式：各模型 Token × 官方标价，求和\n推荐：视任务而定（越低越好，无绝对基准）\n说明：按 API list price 估算的理论成本，非订阅实际扣费。", "basic", "down", true),
                m("cost_per_mt", "每百万Token成本", "美元/百万", "公式：总成本 ÷ 总 Token（百万）\n推荐：典型 $0.5–5/百万（视 CHR 与输出占比）\n说明：反映每百万 Token 平均实付，受缓存命中率影响大。", "basic", "down", false),
                m("cpe", "千行代码成本", "美元/千行", "公式：总成本 ÷ 净增行 × 1000\n推荐：<$10 优秀 · $10–30 良好 · >$30 需改进\n说明：每千行净代码花费，可跨项目/模型对比；调试任务偏高属正常。", "basic", "down", false),
                m("turn_cost_share", "最贵回合占比", "", "公式：最贵单个回合的成本 ÷ 全部回合成本合计\n推荐：≤30%，越低越好\n说明：单个回合吃掉全会话三成以上成本时值得复盘——常是失控循环、巨型粘贴或一次读爆上下文的文件；「-」表示无逐回合数据。", "basic", "down", false),
                m("cost_vs_reported", "自报成本偏差", "", "公式：价表计价成本 ÷ 源自报成本（1.00 = 口径一致）\n说明：交叉验证计价引擎——Claude 取 cost-state 累计总额、OpenCode 报会话总额、Oh My Pi / Pi 逐响应累加美元。显著偏离 1.0 提示价表错价、漏 1h 缓存档溢价、或未匹配模型走了默认价。", "basic", "", false),
            ],
        ),
        build_group(
            "G6",
            "效率基准",
            vec![
                m("tcer", "TCER", "行/百万", "核心指标：每烧 100 万 Token，AI 写出了多少行净代码——衡量「划不划算」。\n怎么看：越高越省；新功能通常 >50，参考中位数约 76.6；调试/重构天然偏低，正常。\n想提高：提高缓存命中率、少返工、别让 AI 反复重写整文件。", "basic", "up", false),
                m("efficiency_decay", "效率衰减比", "", "公式：会话末 1/3 回合的分段 TCER ÷ 首 1/3 回合的分段 TCER\n推荐：≥0.5；明显低于 0.5 说明上下文越拖越重、后期在空转\n说明：定位「长会话什么时候开始不划算」——衰减明显时收口新开一场往往更省；结合会话时间线里的压缩事件竖线看恢复情况。", "basic", "up", false),
                m("bl_tcer", "TCER 基准", "行/百万", "一条「参考线」，不是你的成绩——拿你的 TCER 跟它比即可粗判相对水平。上方数值即当前生效基准（默认来自框架自带的 16 个样本会话）。", "basic", "", false),
                m("bl_cpe", "成本基准", "美元/千行", "每千行代码花费的参考线，不是你的成绩。上方数值即当前生效基准（默认来自框架样本），可用个人基准替换（逐项目/逐数据源/全局，优先级同 TCER 基准）。", "basic", "", false),
            ],
        ),
    ]
});

pub static METRIC_BY_KEY: Lazy<HashMap<String, Metric>> = Lazy::new(|| {
    GROUPS
        .iter()
        .flat_map(|g| g.metrics.iter())
        .map(|m| (m.key.clone(), m.clone()))
        .collect()
});

pub static ALL_KEYS: Lazy<Vec<String>> = Lazy::new(|| {
    GROUPS
        .iter()
        .flat_map(|g| g.metrics.iter().map(|m| m.key.clone()))
        .collect()
});

pub static MODEL_GROUPS: Lazy<Vec<Group>> = Lazy::new(|| {
    let mm = |key: &str, name: &str, sentiment: &str| Metric {
        key: key.to_string(),
        name: name.to_string(),
        unit: String::new(),
        tip: String::new(),
        level: "basic".to_string(),
        sentiment: sentiment.to_string(),
        fmt: String::new(),
        additive: false,
    };
    vec![
        Group {
            id: "M_TOK".to_string(),
            name: "Token 用量".to_string(),
            metrics: vec![
                mm("m_total_tokens", "总 Token", ""),
                mm("m_input", "输入", ""),
                mm("m_output", "输出", ""),
                mm("m_cache_write", "缓存创建", ""),
                mm("m_cache_read", "缓存命中", ""),
            ],
            subgroups: None,
        },
        Group {
            id: "M_COST".to_string(),
            name: "成本".to_string(),
            metrics: vec![
                mm("m_cost", "总成本", "down"),
                mm("m_cost_share", "成本占比", ""),
                mm("m_tokens_per_dollar", "Token 效率", "up"),
                mm("m_code_per_dollar", "代码效率", "up"),
            ],
            subgroups: None,
        },
        Group {
            id: "M_EFF".to_string(),
            name: "效率".to_string(),
            metrics: vec![
                mm("m_token_share", "Token 占比", ""),
                mm("m_cache_hit_ratio", "缓存命中率", "up"),
                mm("m_session_count", "会话数", ""),
            ],
            subgroups: None,
        },
        Group {
            id: "M_QUAL".to_string(),
            name: "代码质量与行为".to_string(),
            metrics: vec![
                mm("m_net_loc_per_session", "净增行/会话", "up"),
                mm("m_tool_error_rate", "工具错误率", "down"),
                mm("m_exploration_ratio", "探索占比", ""),
                mm("m_edit_ratio", "编辑占比", "up"),
                mm("m_read_write_ratio", "读写比", "up"),
                mm("m_churn", "返工率", "down"),
                mm("m_read_before_write", "先读后写率", "up"),
                mm("m_files_per_session", "涉及文件/会话", ""),
            ],
            subgroups: None,
        },
    ]
});

pub static CONCEPT_NOTES: Lazy<Vec<ConceptNote>> = Lazy::new(|| {
    vec![
        ConceptNote {
            name: "LOC 来源".to_string(),
            explanation: "本工具不依赖 git：净增代码来自会话里 Write/Edit/MultiEdit 工具调用的逐条统计，按会话精确归因，不读取真实仓库、不做磁盘扫描。不安装任何包、不改 PATH。".to_string(),
            level: "basic".to_string(),
        },
        ConceptNote {
            name: "LOC 统计假设 ⚠️".to_string(),
            explanation: "【重要】Write 工具调用假设写入的是新文件（原大小 = 0）。若 Write 覆盖已有文件，added 会高估、deleted 会遗漏（Claude 的 originalFile 到达后会回溯修正）。Edit 不受影响（只看增量）。「盲写文件」计数是潜在高估的上界。".to_string(),
            level: "basic".to_string(),
        },
        ConceptNote {
            name: "如何提高效率".to_string(),
            explanation: "想提升 TCER？几个实用建议：①保持提示词稳定（提高缓存命中率）；②用 Edit 而非 Write 修改已有文件（更精确，返工率低）；③让 AI 先 Grep/Glob 搜索再动手（提高读写比）；④长会话留意效率衰减比，必要时收口新开一场。".to_string(),
            level: "basic".to_string(),
        },
    ]
});

pub fn schema_bundle() -> MetricSchemaBundle {
    MetricSchemaBundle {
        groups: GROUPS.clone(),
        model_groups: MODEL_GROUPS.clone(),
        concept_notes: CONCEPT_NOTES.clone(),
        featured_keys: FEATURED_KEYS.iter().map(|s| (*s).to_string()).collect(),
        approx_keys: APPROX_KEYS.iter().map(|s| (*s).to_string()).collect(),
        source_labels: SOURCE_LABELS
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
        native_sources: crate::models::NATIVE_SOURCES
            .iter()
            .map(|s| (*s).to_string())
            .collect(),
        orchestration_sources: crate::models::ORCHESTRATION_SOURCES
            .iter()
            .map(|s| (*s).to_string())
            .collect(),
        unsupported_label: UNSUPPORTED_LABEL.to_string(),
    }
}

pub fn report_source(report: &SessionReport) -> &str {
    if report.meta.source.is_empty() {
        "claude"
    } else {
        report.meta.source.as_str()
    }
}

pub fn is_supported(report: &SessionReport, key: &str) -> bool {
    // Older T3 projections never emitted compaction items. Only expose the
    // capability for reports with actual event evidence (including cancellations).
    if report_source(report) == "t3" && report.usage.compaction_event_count > 0 {
        if key == "compactions" {
            return true;
        }
        if key == "compaction_cost" {
            return report.usage.compaction_pre_tokens_max > 0;
        }
    }
    match SOURCE_SUPPORT_MAP.get(key) {
        Some(allowed) => allowed.contains(report_source(report)),
        None => true,
    }
}

fn is_unmetered(report: &SessionReport) -> bool {
    report.usage.assistant_msgs == 0 && report.usage.empty_usage_skipped > 0
}

pub fn metric_name(key: &str) -> String {
    METRIC_BY_KEY
        .get(key)
        .map(|m| m.name.clone())
        .unwrap_or_else(|| key.to_string())
}

pub fn metric_tip(key: &str) -> Option<String> {
    let m = METRIC_BY_KEY.get(key)?;
    if m.tip.is_empty() {
        None
    } else {
        Some(format!("{}\n{}", m.name, m.tip))
    }
}

pub fn format_native(fmt_spec: &str, v: NativeVal<'_>) -> String {
    match fmt_spec {
        "int" => match v {
            NativeVal::None => "-".to_string(),
            NativeVal::Int(i) => fmt::fmt_int(Some(i)),
            NativeVal::Float(f) => fmt::fmt_int(Some(metrics::round_py(f, 0) as i64)),
            NativeVal::Text(s) => s.to_string(),
        },
        "pct" => match v {
            NativeVal::Float(f) => fmt::fmt_pct(Some(f)),
            NativeVal::Int(i) => fmt::fmt_pct(Some(i as f64)),
            _ => "-".to_string(),
        },
        s if s.starts_with("float:") => {
            let pat = &s["float:".len()..];
            match v {
                NativeVal::Float(f) => fmt::fmt_float(Some(f), pat),
                NativeVal::Int(i) => fmt::fmt_float(Some(i as f64), pat),
                _ => "-".to_string(),
            }
        }
        "money" => match v {
            NativeVal::Float(f) => fmt::fmt_money(Some(f)),
            NativeVal::Int(i) => fmt::fmt_money(Some(i as f64)),
            _ => "-".to_string(),
        },
        "money2" => match v {
            NativeVal::Float(f) => format!("${f:.2}"),
            NativeVal::Int(i) => format!("${:.2}", i as f64),
            _ => "-".to_string(),
        },
        _ => match v {
            NativeVal::None => "-".to_string(),
            NativeVal::Text(s) => s.to_string(),
            NativeVal::Int(i) => i.to_string(),
            NativeVal::Float(f) => f.to_string(),
        },
    }
}

pub fn format_value(key: &str, v: NativeVal<'_>) -> String {
    let spec = METRIC_BY_KEY
        .get(key)
        .map(|m| m.fmt.as_str())
        .unwrap_or("");
    format_native(spec, v)
}

fn code_loc_native(r: &SessionReport) -> Option<i64> {
    let net = r.net_loc?;
    Some(net - r.doc_net_loc.unwrap_or(0) - r.test_net_loc.unwrap_or(0))
}

fn duration_hours_display(r: &SessionReport) -> String {
    match (r.usage.started_at, r.usage.ended_at) {
        (Some(s), Some(e)) if s != 0 && e != 0 => {
            let hours = ((e - s) as f64) / 3_600_000.0;
            if hours >= 0.1 {
                format!("{hours:.1}")
            } else {
                "<0.1".to_string()
            }
        }
        _ => "-".to_string(),
    }
}

fn active_duration_display(r: &SessionReport) -> String {
    match r.usage.active_duration_ms() {
        Some(act) if act != 0 => {
            let hours = (act as f64) / 3_600_000.0;
            if hours >= 0.1 {
                format!("{hours:.1}")
            } else {
                "<0.1".to_string()
            }
        }
        _ => "-".to_string(),
    }
}

fn compaction_cost_display(r: &SessionReport) -> String {
    let u = &r.usage;
    if u.compaction_count == 0 {
        return "-".to_string();
    }
    let mut text = fmt::fmt_int(Some(u.compaction_discarded_tokens));
    let mut parts: Vec<String> = Vec::new();
    if u.compaction_pre_tokens_max != 0 {
        parts.push(format!("峰 {}", fmt::fmt_int(Some(u.compaction_pre_tokens_max))));
    }
    if u.compaction_duration_ms_total != 0 {
        parts.push(format!(
            "压缩 {}",
            fmt::fmt_duration_ms(Some(u.compaction_duration_ms_total), true)
        ));
    }
    if !u.compaction_triggers.is_empty() {
        let trig: Vec<String> = u
            .compaction_triggers
            .iter()
            .map(|(k, v)| format!("{k}×{v}"))
            .collect();
        parts.push(format!("触发 {}", trig.join("·")));
    }
    if !parts.is_empty() {
        text.push_str(&format!("（{}）", parts.join(" · ")));
    }
    text
}

fn subagent_display(r: &SessionReport) -> String {
    let n = r.subagent_count;
    if r.subagent_names.is_empty() {
        return n.to_string();
    }
    let take_n = 5.min(r.subagent_names.len());
    let shown = r.subagent_names[..take_n].join("、");
    let more = if r.subagent_names.len() > 5 {
        format!(" 等{}个", r.subagent_names.len())
    } else {
        String::new()
    };
    format!("{n}（{shown}{more}）")
}

fn native_value<'a>(r: &'a SessionReport, key: &str) -> NativeVal<'a> {
    let u = &r.usage;
    let oi = |v: Option<i64>| v.map(NativeVal::Int).unwrap_or(NativeVal::None);
    let of = |v: Option<f64>| v.map(NativeVal::Float).unwrap_or(NativeVal::None);

    match key {
        // Usage attributes
        "total_tokens" => NativeVal::Int(u.total()),
        "input" => NativeVal::Int(u.input_tokens),
        "output" => NativeVal::Int(u.output_tokens),
        "cache_write" => NativeVal::Int(u.cache_creation_input_tokens),
        "cache_read" => NativeVal::Int(u.cache_read_input_tokens),
        "thinking_count" => NativeVal::Int(u.thinking_count),
        "reasoning_tokens" => NativeVal::Int(u.reasoning_output_tokens),
        "partial_usage_turns" => NativeVal::Int(u.partial_usage_turns),
        "unattributed_input" => NativeVal::Int(u.unattributed_input_tokens),
        "unattributed_output" => NativeVal::Int(u.unattributed_output_tokens),
        "context_window" => oi(u.model_context_window),
        "compactions" => NativeVal::Int(u.compaction_count),
        "web_searches" => NativeVal::Int(u.web_search_count),
        "aborted_tasks" => NativeVal::Int(u.aborted_task_count),
        "rate_limit_hits" => NativeVal::Int(u.rate_limit_reached_count),
        "rate_limit_peak" => of(u.rate_limit_peak_used),
        "user_modified" => NativeVal::Int(u.user_modified_count),
        "revert_events" => NativeVal::Int(u.revert_events),
        "slash_commands" => NativeVal::Int(u.slash_command_count),
        "plan_modes" => NativeVal::Int(u.plan_mode_count),
        "read_truncations" => NativeVal::Int(u.read_truncation_count),
        // Baselines
        "bl_tcer" => NativeVal::Float(metrics::resolve_baselines(None, Some(&r.meta.source)).tcer),
        "bl_cpe" => NativeVal::Float(metrics::resolve_baselines(None, Some(&r.meta.source)).cpe),
        // Report attributes (including _REPORT_ATTR aliases)
        "churn" => of(r.churn_ratio),
        "added" => oi(r.code_added),
        "deleted" => oi(r.code_deleted),
        "net_loc" => oi(r.net_loc),
        "test_loc" => oi(r.test_net_loc),
        "doc_loc" => oi(r.doc_net_loc),
        "high_churn_files" => NativeVal::Int(r.high_churn_file_count),
        "first_pass_ratio" => of(r.first_pass_file_ratio),
        "retry_loops" => NativeVal::Int(r.retry_loop_count),
        "retry_loop_max" => NativeVal::Int(r.retry_loop_max_len),
        "latency" => of(r.avg_request_latency_ms),
        "turn_cost_share" => of(r.turn_cost_max_share),
        "user_gap_median" => of(r.user_gap_median_min),
        "efficiency_decay" => of(r.efficiency_decay_ratio),
        "cost_vs_reported" => of(r.cost_reported_ratio),
        "loc_confidence" => of(r.loc_patch_agreement),
        "context_window_used" => of(r.context_window_used_ratio),
        "killed_subagents" => NativeVal::Int(r.killed_subagent_count),
        "reasoning_ratio" => of(r.reasoning_output_ratio),
        "task_completion" => of(r.task_completion_rate),
        "ttft" => of(r.time_to_first_token_sec),
        "ttft_p95" => of(r.ttft_p95_sec),
        "patch_success" => of(r.patch_apply_success_rate),
        "chr" => of(r.chr),
        "io_ratio" => of(r.io_ratio),
        "cost" => NativeVal::Float(r.cost),
        "cost_per_mt" => of(r.cost_per_mt),
        "tcer" => of(r.tcer),
        "cpe" => of(r.cpe),
        "caf" => of(r.caf),
        "cache_efficiency" => of(r.cache_efficiency),
        "cache_write_ratio" => of(r.cache_write_ratio),
        "non_cached_input_ratio" => of(r.non_cached_input_ratio),
        "files_touched" => NativeVal::Int(r.files_touched),
        "read_write_ratio" => of(r.read_write_ratio),
        "edit_ratio" => of(r.edit_ratio),
        "exploration_ratio" => of(r.exploration_ratio),
        "bash_ratio" => of(r.bash_ratio),
        "first_edit_turn" => oi(r.first_edit_turn),
        "edit_verify_ratio" => of(r.edit_verify_ratio),
        "search_edit_ratio" => of(r.search_edit_ratio),
        "read_before_write" => of(r.read_before_write),
        "tool_error_rate" => of(r.tool_error_rate),
        "unseen_writes" => NativeVal::Int(r.unseen_writes),
        "est_output_tps" => of(r.est_output_tps),
        "output_tps" => of(r.output_tps),
        _ => NativeVal::None,
    }
}

pub fn display(report: &SessionReport, key: &str) -> String {
    display_in(report, key, &chrono::Local)
}

fn display_in<T: chrono::TimeZone>(report: &SessionReport, key: &str, zone: &T) -> String
where
    T::Offset: std::fmt::Display,
{
    if !is_supported(report, key) {
        return UNSUPPORTED_LABEL.to_string();
    }
    if UNMETERED_KEYS.contains(key) && is_unmetered(report) {
        return UNSUPPORTED_LABEL.to_string();
    }

    let u = &report.usage;
    let non_empty_or_dash = |opt: Option<&str>| -> String {
        opt.filter(|s| !s.is_empty())
            .unwrap_or("-")
            .to_string()
    };

    match key {
        "subagent" => subagent_display(report),
        "code_loc" => fmt::fmt_int(code_loc_native(report)),
        "turns" => fmt::fmt_int(Some(u.assistant_msgs)),
        "started" => fmt::fmt_dt_in(u.started_at, "%H:%M", zone),
        "last_time" => fmt::fmt_dt_in(u.ended_at, "%H:%M", zone),
        "duration" => duration_hours_display(report),
        "active_duration" => active_duration_display(report),
        "models" => {
            if u.models.is_empty() {
                "-".to_string()
            } else {
                fmt::models_label(u, 2)
            }
        }
        "tools" => {
            if u.tool_calls.is_empty() {
                "-".to_string()
            } else {
                fmt::fmt_int(Some(u.tool_calls.values().sum()))
            }
        }
        "entrypoint" => non_empty_or_dash(report.meta.entrypoint.as_deref()),
        "cli_version" => non_empty_or_dash(report.meta.cli_version.as_deref()),
        "thread_source" => non_empty_or_dash(report.meta.thread_source.as_deref()),
        "approval_policy" => non_empty_or_dash(report.meta.approval_policy.as_deref()),
        "sandbox_policy" => non_empty_or_dash(
            report
                .meta
                .sandbox_policy
                .as_deref()
                .filter(|s| !s.is_empty())
                .or(report.meta.permission_profile.as_deref()),
        ),
        "reasoning_effort" => non_empty_or_dash(report.meta.reasoning_effort.as_deref()),
        "memory_files" => match &report.memory_files {
            Some(files) => files.len().to_string(),
            None => "-".to_string(),
        },
        "image_inputs" => fmt::fmt_int(Some(u.image_count + u.local_image_count)),
        "compaction_cost" => compaction_cost_display(report),
        "reasoning_time" => {
            if u.reasoning_ms_total != 0 {
                fmt::fmt_duration_ms(Some(u.reasoning_ms_total), true)
            } else {
                "-".to_string()
            }
        }
        "hook_overhead" => {
            if u.hook_run_count != 0 {
                let err_part = if u.hook_error_count != 0 {
                    format!("，{} 失败", u.hook_error_count)
                } else {
                    String::new()
                };
                format!(
                    "{}（{} 次{}）",
                    fmt::fmt_duration_ms(Some(u.hook_duration_ms_total), true),
                    u.hook_run_count,
                    err_part
                )
            } else {
                "-".to_string()
            }
        }
        _ => format_native(session_fmt_for(key), native_value(report, key)),
    }
}

pub fn report_values(report: &SessionReport) -> BTreeMap<String, String> {
    report_values_in(report, &chrono::Local)
}

/// Use the same metric definitions for timezone-independent audit snapshots.
pub fn report_values_in<T: chrono::TimeZone>(
    report: &SessionReport,
    zone: &T,
) -> BTreeMap<String, String>
where
    T::Offset: std::fmt::Display,
{
    ALL_KEYS
        .iter()
        .map(|k| (k.clone(), display_in(report, k, zone)))
        .collect()
}

pub fn raw_value(report: &SessionReport, key: &str) -> Option<f64> {
    if !is_supported(report, key) {
        return None;
    }
    if UNMETERED_KEYS.contains(key) && is_unmetered(report) {
        return None;
    }
    let u = &report.usage;
    match key {
        "chr" => report.chr.map(|c| c * 100.0),
        "duration" => match (u.started_at, u.ended_at) {
            (Some(s), Some(e)) if s != 0 && e != 0 => Some(((e - s) as f64) / 3_600_000.0),
            _ => None,
        },
        "active_duration" => u
            .active_duration_ms()
            .filter(|&a| a != 0)
            .map(|a| (a as f64) / 3_600_000.0),
        "tools" => {
            if u.tool_calls.is_empty() {
                None
            } else {
                Some(u.tool_calls.values().sum::<i64>() as f64)
            }
        }
        "image_inputs" => Some((u.image_count + u.local_image_count) as f64),
        "hook_overhead" => {
            if u.hook_run_count != 0 {
                Some((u.hook_duration_ms_total as f64) / 1000.0)
            } else {
                None
            }
        }
        "reasoning_time" => {
            if u.reasoning_ms_total != 0 {
                Some((u.reasoning_ms_total as f64) / 1000.0)
            } else {
                None
            }
        }
        "turns" => Some(u.assistant_msgs as f64),
        "subagent" => Some(report.subagent_count as f64),
        "code_loc" => code_loc_native(report).map(|v| v as f64),
        _ => match native_value(report, key) {
            NativeVal::Int(i) => Some(i as f64),
            NativeVal::Float(f) => Some(f),
            _ => None,
        },
    }
}

pub fn format_plot(key: &str, raw: f64, metric: Option<&Metric>) -> String {
    if key == "chr" {
        return format!("{raw:.1}%");
    }
    if matches!(key, "cost" | "cpe" | "cost_per_mt") {
        return format!("${raw:.4}");
    }
    if metric
        .map(|m| matches!(m.unit.as_str(), "行" | "个"))
        .unwrap_or(false)
        || raw.abs() >= 1000.0
    {
        let rounded = metrics::round_py(raw, 0) as i64;
        return fmt::fmt_int(Some(rounded));
    }
    let fixed = format!("{raw:.4}");
    let trimmed = fixed.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-0" {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

// ============================================================
// Per-Model SSOT (`MODEL_GROUPS`)
// ============================================================

pub const MODEL_SOLO_ONLY_KEYS: &[&str] = &[
    "m_code_per_dollar",
    "m_net_loc_per_session",
    "m_tool_error_rate",
    "m_exploration_ratio",
    "m_edit_ratio",
    "m_read_write_ratio",
    "m_churn",
    "m_read_before_write",
    "m_files_per_session",
];

fn model_tip_source_key(key: &str) -> Option<&'static str> {
    match key {
        "m_total_tokens" => Some("total_tokens"),
        "m_input" => Some("input"),
        "m_output" => Some("output"),
        "m_cache_write" => Some("cache_write"),
        "m_cache_read" => Some("cache_read"),
        "m_cost" => Some("cost"),
        "m_cache_hit_ratio" => Some("chr"),
        "m_tool_error_rate" => Some("tool_error_rate"),
        "m_exploration_ratio" => Some("exploration_ratio"),
        "m_edit_ratio" => Some("edit_ratio"),
        "m_read_write_ratio" => Some("read_write_ratio"),
        "m_churn" => Some("churn"),
        "m_read_before_write" => Some("read_before_write"),
        _ => None,
    }
}

pub fn model_tip(key: &str) -> Option<String> {
    let sk = model_tip_source_key(key)?;
    metric_tip(sk)
}

pub fn model_raw(mc: &ModelComparison, key: &str) -> Option<f64> {
    if mc.mixed_only && MODEL_SOLO_ONLY_KEYS.contains(&key) {
        return None;
    }
    match key {
        "m_total_tokens" => Some(mc.total_tokens() as f64),
        "m_input" => Some(mc.input_tokens as f64),
        "m_output" => Some(mc.output_tokens as f64),
        "m_cache_write" => Some(mc.cache_creation_tokens as f64),
        "m_cache_read" => Some(mc.cache_read_tokens as f64),
        "m_cost" => Some(mc.cost),
        "m_cost_share" => Some(mc.cost_share),
        "m_tokens_per_dollar" => mc.tokens_per_dollar,
        "m_code_per_dollar" => mc.code_per_dollar,
        "m_token_share" => Some(mc.token_share),
        "m_cache_hit_ratio" => mc.cache_hit_ratio,
        "m_session_count" => Some(mc.session_count as f64),
        "m_net_loc_per_session" => mc.net_loc_per_session,
        "m_tool_error_rate" => mc.tool_error_rate,
        "m_exploration_ratio" => mc.exploration_ratio,
        "m_edit_ratio" => mc.edit_ratio,
        "m_read_write_ratio" => mc.read_write_ratio,
        "m_churn" => mc.churn_ratio,
        "m_read_before_write" => mc.read_before_write,
        "m_files_per_session" => mc.files_per_session,
        _ => None,
    }
}

pub fn model_display(mc: &ModelComparison, key: &str) -> String {
    if mc.mixed_only && MODEL_SOLO_ONLY_KEYS.contains(&key) {
        return UNSUPPORTED_LABEL.to_string();
    }
    match key {
        "m_total_tokens" => format_value("total_tokens", NativeVal::Int(mc.total_tokens())),
        "m_input" => format_value("input", NativeVal::Int(mc.input_tokens)),
        "m_output" => format_value("output", NativeVal::Int(mc.output_tokens)),
        "m_cache_write" => format_value("cache_write", NativeVal::Int(mc.cache_creation_tokens)),
        "m_cache_read" => format_value("cache_read", NativeVal::Int(mc.cache_read_tokens)),
        "m_cost" => {
            if mc.cost == 0.0 {
                "免费".to_string()
            } else {
                format_value("cost", NativeVal::Float(mc.cost))
            }
        }
        "m_cost_share" => format!("{:.1}%", mc.cost_share),
        "m_tokens_per_dollar" => match mc.tokens_per_dollar {
            Some(tpd) if tpd != 0.0 => {
                format!("{}/$", fmt::fmt_int(Some(metrics::round_py(tpd, 0) as i64)))
            }
            _ => {
                if mc.cost == 0.0 {
                    "∞".to_string()
                } else {
                    "-".to_string()
                }
            }
        },
        "m_code_per_dollar" => match mc.code_per_dollar {
            Some(cpd) => format!("{cpd:.1} 行/$"),
            None => {
                if mc.cost == 0.0 {
                    "∞".to_string()
                } else {
                    "-".to_string()
                }
            }
        },
        "m_token_share" => format!("{:.1}%", mc.token_share),
        "m_cache_hit_ratio" => format_value(
            "chr",
            mc.cache_hit_ratio
                .map(NativeVal::Float)
                .unwrap_or(NativeVal::None),
        ),
        "m_session_count" => mc.session_count.to_string(),
        "m_net_loc_per_session" => match mc.net_loc_per_session {
            Some(v) => fmt::fmt_int(Some(metrics::round_py(v, 0) as i64)),
            None => "-".to_string(),
        },
        "m_tool_error_rate" => format_value(
            "tool_error_rate",
            mc.tool_error_rate
                .map(NativeVal::Float)
                .unwrap_or(NativeVal::None),
        ),
        "m_exploration_ratio" => format_value(
            "exploration_ratio",
            mc.exploration_ratio
                .map(NativeVal::Float)
                .unwrap_or(NativeVal::None),
        ),
        "m_edit_ratio" => format_value(
            "edit_ratio",
            mc.edit_ratio
                .map(NativeVal::Float)
                .unwrap_or(NativeVal::None),
        ),
        "m_read_write_ratio" => format_value(
            "read_write_ratio",
            mc.read_write_ratio
                .map(NativeVal::Float)
                .unwrap_or(NativeVal::None),
        ),
        "m_churn" => format_value(
            "churn",
            mc.churn_ratio
                .map(NativeVal::Float)
                .unwrap_or(NativeVal::None),
        ),
        "m_read_before_write" => format_value(
            "read_before_write",
            mc.read_before_write
                .map(NativeVal::Float)
                .unwrap_or(NativeVal::None),
        ),
        "m_files_per_session" => match mc.files_per_session {
            Some(v) => format!("{v:.1}"),
            None => "-".to_string(),
        },
        _ => "-".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::ComputeOptions;
    use crate::models::{SessionMeta, TokenUsage};
    use std::path::PathBuf;

    #[test]
    fn test_ssot_invariants_and_golden_strings() {
        assert_eq!(
            GROUPS.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(),
            vec!["G1", "G2", "G3", "G4", "G5", "G6"]
        );
        // TCER is the sole English metric name
        let english: Vec<&str> = GROUPS
            .iter()
            .flat_map(|g| g.metrics.iter())
            .filter(|m| m.name.is_ascii() && m.name.chars().any(|c| c.is_ascii_alphabetic()))
            .map(|m| m.name.as_str())
            .collect();
        assert_eq!(english, vec!["TCER"]);

        // All _SOURCE_SUPPORT keys exist in ALL_KEYS
        let all_set: HashSet<&str> = ALL_KEYS.iter().map(|s| s.as_str()).collect();
        for &k in SOURCE_SUPPORT_MAP.keys() {
            assert!(all_set.contains(k), "unknown _SOURCE_SUPPORT key: {k}");
        }

        let meta = SessionMeta {
            session_id: Some("s".into()),
            cwd: Some("/tmp".into()),
            title: Some("t".into()),
            path: PathBuf::from("/tmp/s.jsonl"),
            is_subagent: false,
            entrypoint: Some("claude-vscode".into()),
            ..Default::default()
        };
        let mut u = TokenUsage {
            input_tokens: 20_000,
            cache_creation_input_tokens: 180_000,
            cache_read_input_tokens: 4_700_000,
            output_tokens: 100_000,
            assistant_msgs: 50,
            empty_usage_skipped: 3,
            user_msgs: 12,
            thinking_count: 7,
            ..Default::default()
        };
        u.tool_calls.insert("Read".into(), 10);
        u.tool_calls.insert("Edit".into(), 5);
        let r = metrics::compute(
            meta,
            u,
            Some(400),
            &ComputeOptions {
                task_type: Some("code_creation".into()),
                code_added: Some(420),
                code_deleted: Some(20),
                code_reworked: Some(20),
                ..Default::default()
            },
        );
        let v = report_values(&r);
        assert_eq!(v["total_tokens"], "5,000,000");
        assert_eq!(v["input"], "20,000");
        assert_eq!(v["cache_read"], "4,700,000");
        assert_eq!(v["chr"], "95.9%");
        assert_eq!(v["net_loc"], "400");
        assert_eq!(v["added"], "420");
        assert_eq!(v["deleted"], "20");
        assert_eq!(v["churn"], "4.8%");
        assert!(!v.contains_key("user_msgs"));
        assert_eq!(v["turns"], "50");
        assert_eq!(v["thinking_count"], "7");
        assert_eq!(v["tools"], "15");
        assert_eq!(v["entrypoint"], "claude-vscode");
        assert_eq!(v["edit_ratio"], "100.0%");
        assert_eq!(v["read_write_ratio"], "2.0");
        assert_eq!(v["killed_subagents"], UNSUPPORTED_LABEL);
    }
}
