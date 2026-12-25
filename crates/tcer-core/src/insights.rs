//! Deterministic offline session and project insight engine (`core/insights.py` port).
//!
//! Pure rule-based diagnostics grounded in replayed `SessionReport` metrics — zero LLM calls,
//! zero fabricated claims. Emits per-session `Insight`s (`good`, `drag`, `cost`, `tip`),
//! cross-session `project_insights`, `activity_overview`, copyable `CLAUDE.md` rule snippets,
//! `feature_suggestions`, and `horizon_suggestions`.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{Local, TimeZone, Timelike};
use serde::{Deserialize, Serialize};

use crate::format as fmt;
use crate::metrics;
use crate::models::SessionReport;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Insight {
    pub kind: String, // "good" | "drag" | "cost" | "tip"
    pub title: String,
    pub evidence: String,
    pub action: String,
    pub metric: String,
}

impl Insight {
    pub fn new(
        kind: &str,
        title: impl Into<String>,
        evidence: impl Into<String>,
        action: impl Into<String>,
        metric: &str,
    ) -> Self {
        Self {
            kind: kind.to_string(),
            title: title.into(),
            evidence: evidence.into(),
            action: action.into(),
            metric: metric.to_string(),
        }
    }
}

mod th {
    pub const CHURN_HIGH: f64 = 0.30;
    pub const CHURN_SEVERE: f64 = 0.60;
    pub const CHURN_LOW: f64 = 0.05;
    pub const TOOL_ERR_HIGH: f64 = 0.15;
    pub const TOOL_ERR_LOW: f64 = 0.02;
    pub const TOOL_MIN_CALLS: i64 = 10;
    pub const RBW_LOW: f64 = 0.40;
    pub const RBW_HIGH: f64 = 0.80;
    pub const CHR_LOW: f64 = 0.50;
    pub const CHR_HIGH: f64 = 0.85;
    pub const UNSEEN_WRITES: i64 = 3;
    pub const RETRY_LOOP_LEN: i64 = 4;
    pub const EDIT_RATIO_LOW: f64 = 0.30;
    pub const EXPLORE_LOW: f64 = 0.05;
    pub const EXPLORE_HIGH: f64 = 0.55;
    pub const BASH_HIGH: f64 = 0.45;
    pub const HIGH_CHURN_FILES: i64 = 2;
    pub const EDIT_VERIFY_LOW: f64 = 0.20;
    pub const EDIT_VERIFY_HIGH: f64 = 0.70;
    pub const TEST_RATIO_LOW: f64 = 0.02;
    pub const TEST_RATIO_GOOD: f64 = 0.15;
    pub const CTX_HIGH: f64 = 0.80;
    pub const CACHE_EFF_LOW: f64 = 1.0;
    pub const CORRECTION_MSGS: i64 = 3;
    pub const NET_LOC_MIN_FOR_TEST: i64 = 100;
    pub const COST_HIGH_USD: f64 = 5.0;
    pub const TURN_COST_SPIKE: f64 = 0.30;
    pub const RATE_LIMIT_HITS: i64 = 3;
    pub const DECAY_LOW: f64 = 0.5;
    pub const DECAY_MIN_TURNS: usize = 9;
    pub const CPE_HIGH_MULT: f64 = 1.5;
    pub const CHURN_COST_MIN: f64 = 0.30;
}

const DRAG_PREVALENCE: f64 = 0.40;
const GOOD_PREVALENCE: f64 = 0.60;
const MIN_SESSIONS: usize = 2;
const MIN_COUNT: usize = 2;
const TOOL_FAIL_MIN_TOTAL: i64 = 10;
const TOOL_FAIL_DOMINANT: f64 = 0.5;

fn pct0(x: Option<f64>) -> String {
    match x {
        Some(v) => format!("{:.0}%", v * 100.0),
        None => "-".to_string(),
    }
}

fn basename(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn top_churn_file(report: &SessionReport) -> Option<(String, i64)> {
    let d = report.high_churn_details.as_ref()?;
    let (path, &cnt) = d.iter().max_by_key(|(_, c)| *c)?;
    Some((basename(path).to_string(), cnt))
}

fn top_error_tool(report: &SessionReport) -> Option<(String, i64)> {
    let (tool, &cnt) = report
        .usage
        .tool_errors_by_tool
        .iter()
        .max_by_key(|(_, c)| *c)?;
    Some((tool.clone(), cnt))
}

fn churn_copy(churn: f64) -> (&'static str, &'static str) {
    if churn >= th::CHURN_SEVERE {
        (
            "返工严重：AI 几乎在推倒重来",
            "返工这么高，多半是一开始方向没说清。下次先让它讲清整体思路、你点头后再落笔；把大目标拆成能独立验证的小步，一步跑通再下一步。",
        )
    } else if churn >= 0.45 {
        (
            "返工偏多：改了又推翻的比例不低",
            "多半是需求或方案中途在变。开工前把「要什么、不要什么」一次说清，让它用 Edit 局部改而非整文件重写，能明显减少回炉。",
        )
    } else {
        (
            "有一定返工：AI 重写了部分自己刚写的代码",
            "可以让它改动前先说方案、小步推进；改已有文件优先用 Edit 局部替换。",
        )
    }
}

fn err_copy(rate: f64) -> (&'static str, &'static str) {
    if rate >= 0.35 {
        (
            "AI 的命令/工具调用频繁失败",
            "失败率这么高，通常是运行环境没配好。先把「怎么跑」写清楚：命令、目录、依赖装法写进项目说明，别让它一遍遍试错。",
        )
    } else if rate >= 0.15 {
        (
            "AI 敲的命令时常报错",
            "先告诉它这个项目怎么跑（命令、目录、依赖装没装）；把常用命令写进项目说明，省得反复试。",
        )
    } else {
        (
            "偶有工具调用失败",
            "留意失败集中的那个工具，确认它的前置条件。",
        )
    }
}

fn is_substantive_session(report: &SessionReport) -> bool {
    report.usage.total() > 0
        || report.usage.assistant_msgs > 0
        || report.net_loc.unwrap_or(0) != 0
        || !report.usage.tool_calls.is_empty()
}

fn axis_insights(report: &SessionReport, good: &mut Vec<Insight>, drag: &mut Vec<Insight>) {
    let tcer_base = metrics::tcer_baseline();
    if let Some(tcer_val) = report.tcer.filter(|_| report.net_loc.unwrap_or(0) > 0 && tcer_base > 0.0)
    {
        if tcer_val >= tcer_base * 1.8 {
            good.push(Insight::new(
                "good",
                "Token 代码转化率很高：投入的上下文换来了充实产出",
                format!(
                    "实测 TCER 为 {tcer_val:.1} 行/百万 Token（参考基准 {tcer_base:.0}）"
                ),
                "",
                "tcer",
            ));
        } else if tcer_val < tcer_base * 0.45 && report.usage.total() >= 150_000 {
            drag.push(Insight::new(
                "drag",
                "Token 转化率偏低：消耗大量上下文但落地净增代码较少",
                format!(
                    "实测 TCER 为 {tcer_val:.1} 行/百万 Token（参考基准 {tcer_base:.0}）"
                ),
                "把任务拆小、目标说具体，减少来回确认和空转；让 AI 聚焦修改目标文件，避免在长篇解释或无关检索上消耗上下文。",
                "tcer",
            ));
        }
    }

    let cpe_base = metrics::cpe_baseline();
    if let Some(cpe_val) = report
        .cpe
        .filter(|&v| v > 0.0 && cpe_base > 0.0 && report.net_loc.unwrap_or(0) >= 30)
    {
        if cpe_val <= cpe_base * 0.55 {
            good.push(Insight::new(
                "good",
                "千行代码单位成本控制优秀",
                format!("每千行净增代码成本 ${cpe_val:.2}（参考基准 ${cpe_base:.2}）"),
                "",
                "cpe",
            ));
        }
    }
}

fn cost_insights(report: &SessionReport, cost: &mut Vec<Insight>) {
    let c = report.cost;
    if c >= th::COST_HIGH_USD {
        cost.push(Insight::new(
            "cost",
            "单次会话理论成本较高，建议复核投入产出",
            format!("本次会话按模型公开单价折算约 ${c:.2}"),
            "结合净增代码与问题复杂度评估性价比；若包含长程上下文反复重读，可优先检查缓存命中率与最高成本回合。",
            "cost",
        ));
    }

    let base = metrics::cpe_baseline();
    if let Some(cpe) = report.cpe.filter(|&v| v > 0.0 && base > 0.0 && v >= base * th::CPE_HIGH_MULT)
    {
        cost.push(Insight::new(
            "cost",
            "千行代码单位成本显著高于基准",
            format!(
                "每千行成本 ${cpe:.1}，约为参考基准（${base:.1}）的 {:.1} 倍",
                cpe / base
            ),
            "若属于复杂架构攻坚或深水区排查属合理投入；若为常规功能开发，建议回看是否存在反复返工或缓存前缀失效。",
            "cpe",
        ));
    }

    if let Some(churn) = report
        .churn_ratio
        .filter(|&v| v >= th::CHURN_COST_MIN && report.net_loc.unwrap_or(0) > 0)
    {
        cost.push(Insight::new(
            "cost",
            "自返工重写占用了可观的计费开销",
            format!("约 {} 的新增代码在本会话内被推翻重写", pct0(Some(churn))),
            "AI 推翻自身刚写代码所消耗的 Token 未形成净产出；动笔前先对齐方案与边界条件可显著压缩此类损耗。",
            "churn",
        ));
    }

    if let Some(share) = report
        .turn_cost_max_share
        .filter(|&v| v >= th::TURN_COST_SPIKE)
    {
        let where_str = match report.turn_cost_spike_turn {
            Some(turn) => format!("第 {} 回合", turn + 1),
            None => "单个峰值回合".to_string(),
        };
        cost.push(Insight::new(
            "cost",
            "单回合成本尖峰占整场开销三成以上",
            format!("整场会话 {} 的回合成本集中在{where_str}", pct0(Some(share))),
            "前往会话时间线或对话转录定位该峰值回合——常见原因为一次读入超大文件、缓存失效重建或连续工具重试。",
            "turn_cost_share",
        ));
    }
}

pub fn session_insights(report: &SessionReport) -> Vec<Insight> {
    if !is_substantive_session(report) {
        return vec![Insight::new(
            "tip",
            "该会话暂无有效计量记录",
            "未检测到模型 Token 消耗、工具调用或代码变更",
            "若预期该会话包含工作记录，请确认本地会话文件完整且未处于刚创建未发送首轮请求的初始状态。",
            "total_tokens",
        )];
    }

    let mut good = Vec::new();
    let mut drag = Vec::new();
    let mut tip = Vec::new();
    let mut cost = Vec::new();

    axis_insights(report, &mut good, &mut drag);

    if let Some(churn) = report.churn_ratio {
        if churn > th::CHURN_HIGH {
            let (t, a) = churn_copy(churn);
            let mut ev = format!("有 {} 的代码是写完又被自己删掉重来的", pct0(Some(churn)));
            if let Some((fname, cnt)) = top_churn_file(report).filter(|(_, c)| *c >= 3) {
                ev.push_str(&format!("；改得最多的是 {fname}（{cnt} 次）"));
            }
            drag.push(Insight::new("drag", t, ev, a, "churn"));
        } else if churn < th::CHURN_LOW && report.net_loc.unwrap_or(0) > 0 {
            good.push(Insight::new(
                "good",
                "基本一次写对，很少返工",
                format!("只有 {} 的代码被回炉重写", pct0(Some(churn))),
                "",
                "churn",
            ));
        }
    }

    let rl_hits = report.usage.rate_limit_reached_count;
    if rl_hits >= th::RATE_LIMIT_HITS {
        drag.push(Insight::new(
            "drag",
            "被限流反复打断，等恢复的时间全白等了",
            format!("会话内被 429 限流 {rl_hits} 次"),
            "限流多因短时间高频请求或配额见底：拉长请求间隔、给重活换更高配额的模型/渠道，或把大任务拆到低峰时段。",
            "rate_limit_reached_count",
        ));
    }

    let total_tools: i64 = report.usage.tool_calls.values().sum();
    if let Some(err) = report.tool_error_rate.filter(|_| total_tools >= th::TOOL_MIN_CALLS) {
        if err > th::TOOL_ERR_HIGH {
            let (t, a) = err_copy(err);
            let mut ev = format!("{total_tools} 次工具调用里有 {} 失败了", pct0(Some(err)));
            if let Some((tname, cnt)) = top_error_tool(report).filter(|(_, c)| *c >= 2) {
                ev.push_str(&format!("；出错最多的是 {tname}（{cnt} 次）"));
            }
            drag.push(Insight::new("drag", t, ev, a, "tool_error_rate"));
        } else if err < th::TOOL_ERR_LOW {
            good.push(Insight::new(
                "good",
                "命令和工具调用几乎不出错",
                format!(
                    "{total_tools} 次工具调用几乎零报错（错误率仅 {}）",
                    pct0(Some(err))
                ),
                "",
                "tool_error_rate",
            ));
        }
    }

    if let Some(rbw) = report.read_before_write {
        if rbw < th::RBW_LOW {
            drag.push(Insight::new(
                "drag",
                "经常没看文件内容就直接改",
                format!("只有 {} 的改动是先读后改的", pct0(Some(rbw))),
                "要求它「先读再动手」——改一个文件前，先把这个文件读一遍，不然容易改错地方或漏掉上下文。",
                "read_before_write",
            ));
        } else if rbw > th::RBW_HIGH {
            good.push(Insight::new(
                "good",
                "动手前会先读代码，很少盲改",
                format!("{} 的改动都先读过了代码", pct0(Some(rbw))),
                "",
                "read_before_write",
            ));
        }
    }

    if report.unseen_writes > th::UNSEEN_WRITES {
        drag.push(Insight::new(
            "drag",
            "有整个文件被直接覆盖写，可能盖掉原内容",
            format!("有 {} 个已存在的文件是没读过就被整篇重写的", report.unseen_writes),
            "对已经存在的文件，让它用 Edit 局部改，别用 Write 整篇覆盖——覆盖既有丢内容风险，也会让「新增行数」虚高。",
            "unseen_writes",
        ));
    }

    if report.retry_loop_count > 0 && report.retry_loop_max_len >= th::RETRY_LOOP_LEN {
        let label = report
            .retry_loop_details
            .as_ref()
            .and_then(|d| d.iter().max_by_key(|(_, c)| *c))
            .map(|(k, _)| basename(k).to_string())
            .unwrap_or_else(|| "同一目标".to_string());
        drag.push(Insight::new(
            "drag",
            "对同一文件反复重试，像是在原地打转",
            format!("{label} 连续被调用了 {} 次", report.retry_loop_max_len),
            "把该文件的相关上下文（完整内容或报错原文）直接贴进对话，让它一次看清再动手；仍打转就换个说法重述目标，或拆小任务。",
            "retry_loop_count",
        ));
    }

    if let Some(decay) = report.efficiency_decay_ratio.filter(|&d| {
        d < th::DECAY_LOW && report.usage.turn_stats.len() >= th::DECAY_MIN_TURNS
    }) {
        drag.push(Insight::new(
            "drag",
            "上下文越拖越重，后半场效率明显掉下去了",
            format!("末 1/3 回合的每百万 Token 产出只有开场的 {decay:.2} 倍"),
            "长会话后期空转是上下文税——收口这一场，把未完成事项整理成简短清单开新会话继续；新开场缓存冷但窗口轻，通常立刻回血。",
            "efficiency_decay_ratio",
        ));
    }

    if let Some(chr_val) = report.chr {
        if chr_val < th::CHR_LOW {
            tip.push(Insight::new(
                "tip",
                "缓存没怎么用上，白花了钱",
                format!("只有 {} 的输入命中了缓存", pct0(Some(chr_val))),
                "让每次对话的开头（系统提示、贴的长文件）尽量保持不变——变动越少，越多内容能走便宜的缓存读，成本自然降。",
                "chr",
            ));
        } else if chr_val > th::CHR_HIGH {
            good.push(Insight::new(
                "good",
                "缓存用得很充分，省了成本",
                format!("高达 {} 的输入都命中了缓存", pct0(Some(chr_val))),
                "",
                "chr",
            ));
        }
    }

    if let Some(er) = report.edit_ratio.filter(|&v| {
        v < th::EDIT_RATIO_LOW
            && report.net_loc.unwrap_or(0) > 0
            && total_tools >= th::TOOL_MIN_CALLS
    }) {
        tip.push(Insight::new(
            "tip",
            "改代码时整篇重写多、局部修改少",
            format!("改动里只有 {} 是局部修改，其余是整篇重写", pct0(Some(er))),
            "改已有文件时优先用 Edit 只改那几行——比整篇 Write 更准，返工少，也不会误盖别的内容。",
            "edit_ratio",
        ));
    }

    if let Some(explore) = report
        .exploration_ratio
        .filter(|_| total_tools >= th::TOOL_MIN_CALLS)
    {
        if explore < th::EXPLORE_LOW && report.net_loc.unwrap_or(0) > 0 {
            drag.push(Insight::new(
                "drag",
                "几乎没查代码就动手了",
                format!("只有 {} 的操作是在搜索/定位代码", pct0(Some(explore))),
                "让它动手前先搜一下（grep 关键字 / 找相关文件），确认改的是对的地方，别凭猜改。",
                "exploration_ratio",
            ));
        } else if explore > th::EXPLORE_HIGH {
            tip.push(Insight::new(
                "tip",
                "大量时间在翻找代码，真正产出偏少",
                format!("{} 的操作都花在搜索/翻找上", pct0(Some(explore))),
                "可能是它没找到目标在打转——直接告诉它相关文件路径或函数名，省得反复搜。",
                "exploration_ratio",
            ));
        }
    }

    if let Some(bash_r) = report
        .bash_ratio
        .filter(|&v| v > th::BASH_HIGH && total_tools >= th::TOOL_MIN_CALLS)
    {
        tip.push(Insight::new(
            "tip",
            "过度靠敲命令摸索，而不是读代码",
            format!("{} 的工具调用是在跑命令行", pct0(Some(bash_r))),
            "多让它直接读源码理解逻辑，少用一连串命令试探——读代码往往比试命令更快更准。",
            "bash_ratio",
        ));
    }

    if report.high_churn_file_count >= th::HIGH_CHURN_FILES {
        drag.push(Insight::new(
            "drag",
            "同一批文件被反复改了很多遍",
            format!("有 {} 个文件被改了 3 遍以上", report.high_churn_file_count),
            "文件反复回炉，通常是需求没定或设计没想清。先和 AI 把这几个文件要改成什么样谈定，再让它一次改到位。",
            "high_churn_file_count",
        ));
    }

    if let Some(verify) = report.edit_verify_ratio {
        if verify < th::EDIT_VERIFY_LOW && report.net_loc.unwrap_or(0) > 0 {
            drag.push(Insight::new(
                "drag",
                "改完代码很少跑一下验证",
                format!("改完后只有 {} 的情况会跑命令验证", pct0(Some(verify))),
                "让它「改完就验」——写完顺手跑个测试或命令确认没坏，问题早发现，省得后面返工。",
                "edit_verify_ratio",
            ));
        } else if verify > th::EDIT_VERIFY_HIGH {
            good.push(Insight::new(
                "good",
                "改完基本都会跑验证",
                format!("{} 的改动改完都验证了", pct0(Some(verify))),
                "",
                "edit_verify_ratio",
            ));
        }
    }

    if let Some(test_r) = report
        .test_loc_ratio
        .filter(|_| report.net_loc.unwrap_or(0) >= th::NET_LOC_MIN_FOR_TEST)
    {
        if test_r < th::TEST_RATIO_LOW {
            tip.push(Insight::new(
                "tip",
                "写了不少代码，却几乎没配测试",
                format!("测试代码只占产出的 {}", pct0(Some(test_r))),
                "让它给关键逻辑补上测试——哪怕几个用例，也能挡住以后的回归 bug。",
                "test_loc_ratio",
            ));
        } else if test_r >= th::TEST_RATIO_GOOD {
            good.push(Insight::new(
                "good",
                "代码有配套测试，习惯好",
                format!("测试代码占产出的 {}", pct0(Some(test_r))),
                "",
                "test_loc_ratio",
            ));
        }
    }

    if let Some(ctx) = report.context_window_used_ratio.filter(|&v| v > th::CTX_HIGH) {
        tip.push(Insight::new(
            "tip",
            "上下文快塞满了，AI 容易忘掉前面说的",
            format!("上下文窗口用到了 {}", pct0(Some(ctx))),
            "适时新开一轮对话或做一次总结压缩，别在一轮里堆太长——上下文越满，越容易丢前文、答偏。",
            "context_window_used_ratio",
        ));
    }

    if let Some(ce) = report.cache_efficiency.filter(|&v| {
        v < th::CACHE_EFF_LOW && report.usage.cache_creation_input_tokens > 0
    }) {
        tip.push(Insight::new(
            "tip",
            "缓存写得多、读得少，没回本",
            format!("缓存读只有写的 {ce:.2} 倍（大于 1 才算回本）"),
            "缓存是「写一次、后面反复读才划算」。如果每轮上下文都在变，写进去的缓存来不及被读就失效了——尽量让开头稳定、多轮复用。",
            "cache_efficiency",
        ));
    }

    let corrections = report.usage.correction_msg_count;
    if corrections >= th::CORRECTION_MSGS {
        tip.push(Insight::new(
            "tip",
            "你反复在纠正 AI，说明它常没领会意图",
            format!("这次你发了 {corrections} 条纠正/返工的消息"),
            "开头一次性把背景、目标、约束、期望产出讲清楚，比事后一句句纠正省时间；也可以先让它复述一遍，理解对了再干。",
            "correction_msg_count",
        ));
    }

    if report.cache_invalidation_events >= 2 {
        drag.push(Insight::new(
            "drag",
            "会话中途发生多次缓存失效重建",
            format!(
                "检测到 {} 次上下文缓存大规模重建（单轮缓存写激增且缓存读回落）",
                report.cache_invalidation_events
            ),
            "避免在长会话中途切换模型、改动系统指令或长时间搁置导致缓存 TTL 过期；离开超过 5 分钟前建议先阶段性收口。",
            "cache_efficiency",
        ));
    }

    if report.killed_subagent_count >= 1 {
        drag.push(Insight::new(
            "drag",
            "存在被中途移除的子代理，已耗 Token 未形成有效交付",
            format!(
                "共 {} 个并行子代理被协调者主动终止移除",
                report.killed_subagent_count
            ),
            "派发并行子代理前先明确各自独占的文件边界与验收标准，避免职责重叠或方向跑偏后被迫废弃。",
            "killed_subagents",
        ));
    }

    if report.usage.read_truncation_count >= 3 {
        drag.push(Insight::new(
            "drag",
            "多次读取大文件触发截断，产生重复上下文开销",
            format!(
                "文件读取输出因超长被截断 {} 次",
                report.usage.read_truncation_count
            ),
            "对大文件先用 Grep 定位目标行号，再指定起始与结束行号分段读取，避免整篇盲读被截断后反复补读。",
            "read_truncations",
        ));
    }

    if report.usage.revert_events >= 1 || report.usage.user_modified_count >= 2 {
        let mut ev_parts = Vec::new();
        if report.usage.revert_events > 0 {
            ev_parts.push(format!("回退操作 {} 次", report.usage.revert_events));
        }
        if report.usage.user_modified_count > 0 {
            ev_parts.push(format!("人工二次修改 {} 次", report.usage.user_modified_count));
        }
        let metric_key = if report.usage.revert_events >= 1 {
            "revert_events"
        } else {
            "user_modified"
        };
        drag.push(Insight::new(
            "drag",
            "AI 代码改动被人工回退或二次修正",
            format!("检测到{}", ev_parts.join("，")),
            "动笔前先让 AI 列出拟改文件与边界条件，确认方案一致后再执行编辑，减少事后人工兜底返工。",
            metric_key,
        ));
    }

    if report.usage.hook_error_count >= 2 || report.usage.hook_duration_ms_total >= 30_000 {
        let secs = (report.usage.hook_duration_ms_total as f64) / 1000.0;
        let kind = if report.usage.hook_error_count >= 2 {
            "drag"
        } else {
            "tip"
        };
        let target = if kind == "drag" { &mut drag } else { &mut tip };
        target.push(Insight::new(
            kind,
            "本地钩子（Hook）执行耗时或失败偏多",
            format!(
                "共运行 {} 次钩子，累计耗时 {secs:.1}s，失败 {} 次",
                report.usage.hook_run_count, report.usage.hook_error_count
            ),
            "检查本地配置的钩子是否包含全量慢速套件；高频回合钩子建议仅跑增量检查，全量测试放到阶段收尾。",
            "hook_overhead",
        ));
    }

    let unattr = report.usage.unattributed_input_tokens + report.usage.unattributed_output_tokens;
    if report.usage.partial_usage_turns > 0 || unattr > 0 {
        let mut details = Vec::new();
        if report.usage.partial_usage_turns > 0 {
            details.push(format!("{} 个部分记录回合", report.usage.partial_usage_turns));
        }
        if unattr > 0 {
            details.push(format!("{} 未归因 Token", fmt::fmt_int(Some(unattr))));
        }
        tip.push(Insight::new(
            "tip",
            "包含部分计量或未归因 Token，成本按已归因下限展示",
            format!("记录含{}", details.join("，")),
            "未归因 Token 已单列展示且不按默认单价编造成本；如需精确明细，可跳转至关联的本地原生执行会话核对。",
            "partial_usage_turns",
        ));
    }

    cost_insights(report, &mut cost);

    let mut ordered = Vec::new();
    ordered.extend(good);
    ordered.extend(drag);
    ordered.extend(cost);
    ordered.extend(tip);

    if ordered.is_empty() {
        ordered.push(Insight::new(
            "tip",
            "各项过程与成本指标处于平稳区间",
            format!(
                "共 {} 轮请求，消耗 {} Token，成本 ${:.2}",
                report.usage.assistant_msgs,
                fmt::fmt_int(Some(report.usage.total())),
                report.cost
            ),
            "当前会话未触发高返工、工具报错循环或单轮成本尖峰等异常阈值，可保持现有协作节奏。",
            "total_tokens",
        ));
    }
    ordered
}

fn tool_fail_advice(tool: &str) -> String {
    match tool {
        "Bash" => "命令老失败多半是路径、环境或依赖没配好——把常用命令、工作目录、依赖装法写进项目说明（CLAUDE.md / AGENTS.md），少让 AI 反复试。".to_string(),
        "Edit" => "Edit 失败常因目标文本没匹配上——让 AI 改前先读该文件确认原文，或改用更小的唯一定位串。".to_string(),
        "Read" => "Read 失败多是路径不对或文件太大——先 Grep/Glob 定位真实路径，大文件分段读。".to_string(),
        "Grep" => "Grep 失败常因正则不合法或路径不存在——用更简单的字面量搜索，先确认目录存在。".to_string(),
        "Write" => "Write 失败常因目录不存在或权限——先确认父目录，必要时先建目录。".to_string(),
        _ => format!("检查 {tool} 调用的前置条件，减少重复失败。"),
    }
}

fn tool_failure_insight(reports: &[SessionReport]) -> Option<Insight> {
    let mut agg: BTreeMap<String, i64> = BTreeMap::new();
    for r in reports {
        for (tool, &cnt) in &r.usage.tool_errors_by_tool {
            *agg.entry(tool.clone()).or_insert(0) += cnt;
        }
    }
    let total: i64 = agg.values().sum();
    if total < TOOL_FAIL_MIN_TOTAL {
        return None;
    }
    let (tool, &cnt) = agg.iter().max_by_key(|(_, c)| *c)?;
    let share = cnt as f64 / total as f64;
    if share < TOOL_FAIL_DOMINANT {
        return None;
    }
    let ev = format!(
        "{total} 次工具失败里，{cnt} 次出在 {tool}（占 {:.0}%）",
        share * 100.0
    );
    Some(Insight::new(
        "drag",
        format!("工具失败集中在 {tool}"),
        ev,
        tool_fail_advice(tool),
        "tool_error_rate",
    ))
}

pub fn project_insights(reports: &[SessionReport]) -> Vec<Insight> {
    let scored: Vec<&SessionReport> = reports.iter().filter(|r| is_substantive_session(r)).collect();
    let n = scored.len();
    if n < MIN_SESSIONS {
        return Vec::new();
    }

    let mut order_keys: Vec<(String, String)> = Vec::new();
    let mut tally: HashMap<(String, String), (usize, String, String)> = HashMap::new();

    for r in scored {
        let mut seen: HashSet<(String, String)> = HashSet::new();
        for it in session_insights(r) {
            let key = (it.kind.clone(), it.metric.clone());
            if !seen.insert(key.clone()) {
                continue;
            }
            if let Some(slot) = tally.get_mut(&key) {
                slot.0 += 1;
            } else {
                order_keys.push(key.clone());
                tally.insert(key, (1, it.title, it.action));
            }
        }
    }

    let mut drags: Vec<(usize, Insight)> = Vec::new();
    let mut goods: Vec<(usize, Insight)> = Vec::new();

    for key in order_keys {
        let (count, title, action) = &tally[&key];
        if *count < MIN_COUNT {
            continue;
        }
        let prev = *count as f64 / n as f64;
        let ev = format!("在 {count}/{n} 个会话出现（占比 {:.0}%）", prev * 100.0);
        if key.0 == "drag" && prev >= DRAG_PREVALENCE {
            drags.push((
                *count,
                Insight::new("drag", format!("系统性：{title}"), ev, action.clone(), &key.1),
            ));
        } else if key.0 == "good" && prev >= GOOD_PREVALENCE {
            goods.push((
                *count,
                Insight::new("good", format!("稳定优势：{title}"), ev, "", &key.1),
            ));
        }
    }

    drags.sort_by(|a, b| b.0.cmp(&a.0));
    goods.sort_by(|a, b| b.0.cmp(&a.0));

    let mut out: Vec<Insight> = drags
        .into_iter()
        .map(|(_, i)| i)
        .chain(goods.into_iter().map(|(_, i)| i))
        .collect();

    if let Some(frict) = tool_failure_insight(reports) {
        out.push(frict);
    }

    if out.is_empty() {
        out.push(Insight::new(
            "tip",
            "暂无跨会话的系统性模式",
            format!("已分析 {n} 个已评分会话，没有在多数会话反复出现的短板或亮点"),
            "点选左侧单个会话，查看该会话的具体洞察与改进建议。",
            "score",
        ));
    }
    out
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ActivityOverview {
    pub n_sessions: usize,
    pub task_type_dist: Vec<(String, usize)>,
    pub top_tools: Vec<(String, i64)>,
    pub time_of_day: Vec<(String, usize)>,
    pub size_dist: Vec<(String, usize)>,
    pub total_net_loc: i64,
    pub total_tool_calls: i64,
}

fn task_type_label(k: &str) -> &str {
    match k {
        "code_creation" => "代码创作",
        "code_maintenance" => "代码维护",
        "non_coding" => "非编码",
        _ => k,
    }
}

fn time_bucket(hour: u32) -> &'static str {
    match hour {
        6..=11 => "上午 (6–12)",
        12..=17 => "下午 (12–18)",
        18..=23 => "晚间 (18–24)",
        _ => "凌晨 (0–6)",
    }
}

pub fn activity_overview(reports: &[SessionReport]) -> ActivityOverview {
    let mut ov = ActivityOverview {
        n_sessions: reports.len(),
        ..Default::default()
    };
    let mut tt: HashMap<String, usize> = HashMap::new();
    let mut tools: HashMap<String, i64> = HashMap::new();
    let mut tod: HashMap<&'static str, usize> = HashMap::new();
    let mut sizes: [usize; 3] = [0, 0, 0];

    for r in reports {
        let key = r
            .task_category
            .as_deref()
            .or(r.task_type.as_deref())
            .unwrap_or("unknown");
        *tt.entry(task_type_label(key).to_string()).or_insert(0) += 1;
        for (tool, &cnt) in &r.usage.tool_calls {
            *tools.entry(tool.clone()).or_insert(0) += cnt;
            ov.total_tool_calls += cnt;
        }
        for ts in &r.usage.turn_stats {
            if let Some(ms) = ts.ts.filter(|&x| x > 0) {
                if let Some(dt) = Local.timestamp_millis_opt(ms).single() {
                    *tod.entry(time_bucket(dt.hour())).or_insert(0) += 1;
                }
            }
        }
        let nl = r.net_loc.unwrap_or(0);
        ov.total_net_loc += nl;
        if nl >= 0 && nl < 100 {
            sizes[0] += 1;
        } else if nl >= 100 && nl < 1000 {
            sizes[1] += 1;
        } else if nl >= 1000 {
            sizes[2] += 1;
        }
    }

    let mut tt_vec: Vec<(String, usize)> = tt.into_iter().collect();
    tt_vec.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ov.task_type_dist = tt_vec;

    let mut tools_vec: Vec<(String, i64)> = tools.into_iter().collect();
    tools_vec.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    tools_vec.truncate(6);
    ov.top_tools = tools_vec;

    for label in ["上午 (6–12)", "下午 (12–18)", "晚间 (18–24)", "凌晨 (0–6)"] {
        if let Some(&cnt) = tod.get(label).filter(|&&c| c > 0) {
            ov.time_of_day.push((label.to_string(), cnt));
        }
    }

    for (label, cnt) in [
        ("小 (<100 行)", sizes[0]),
        ("中 (100–1k 行)", sizes[1]),
        ("大 (>1k 行)", sizes[2]),
    ] {
        if cnt > 0 {
            ov.size_dist.push((label.to_string(), cnt));
        }
    }

    ov
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClaudeMdSuggestion {
    pub rule: String,
    pub evidence: String,
    pub metric: String,
}

fn claude_md_rule_for(metric: &str) -> Option<(&'static str, &'static str)> {
    match metric {
        "churn" => Some((
            "## 代码修改纪律\n- 动笔前先说明改动方案，得到确认后再写代码。\n- 大改拆成多个小步，每步只改一处、改完立即自查。\n- 修改已有代码用 Edit 局部替换，不要整文件 Write 重写。\n- 不确定就先只做最小改动验证思路，别一次铺开。",
            "的会话返工偏多（AI 反复重写自己刚写的代码）",
        )),
        "tool_error_rate" => Some((
            "## 运行环境约定\n- 本项目的运行方式：在此写明常用命令、工作目录、依赖安装步骤。\n- 执行命令前确认路径存在、依赖已装；失败先排查环境再重试。\n- 不要反复用同一条会失败的命令试探。",
            "的会话工具调用错误率偏高",
        )),
        "read_before_write" => Some((
            "## 先读后改\n- 修改任何已存在的文件前，先 Read 该文件或 Grep 相关代码。\n- 确认要改的位置与上下文后再动手，禁止未读先改。",
            "的会话经常没读文件就动手改",
        )),
        "unseen_writes" => Some((
            "## 避免盲写覆盖\n- 对已存在的文件一律用 Edit 增量修改。\n- 仅新建文件才用 Write；改旧文件用 Write 整篇覆盖是禁止的。",
            "的会话有整文件盲写覆盖",
        )),
        "edit_verify_ratio" => Some((
            "## 改完即验\n- 每次写完或改完代码，立刻运行相关测试或命令确认没坏，再进行下一步。\n- 不要把多处改动堆到最后才一次性验证。",
            "的会话改完很少验证",
        )),
        "exploration_ratio" => Some((
            "## 先定位后修改\n- 动手前先用 Grep/Glob 搜索定位相关代码，确认改的位置正确。\n- 不要凭猜测直接修改。",
            "的会话几乎不搜代码就动手",
        )),
        "test_loc_ratio" => Some((
            "## 测试要求\n- 实现有规模的功能时，为关键逻辑补上测试用例。\n- 优先测试先行：先写会失败的验收测试，再实现到测试通过。",
            "的会话产出上规模却几乎没配测试",
        )),
        "bash_ratio" => Some((
            "## 优先读代码而非试命令\n- 理解逻辑时优先直接读源码，不要靠一连串命令行反复试探。\n- 命令只用于确认/验证，不作为主要的探索手段。",
            "的会话过度依赖命令行试探",
        )),
        "cache_efficiency" => Some((
            "## 上下文与缓存稳定性\n- 同一任务内保持系统指令与工具集合稳定，避免中途频繁切换模型触发全量前缀重算。\n- 阶段性任务完成后及时收口新开会话，减少冷启动重读超长历史上下文。",
            "的会话多次触发缓存失效重建",
        )),
        "killed_subagents" => Some((
            "## 子代理派发边界\n- 仅在子任务文件边界清晰、互不重叠时派发并行子代理。\n- 每个子代理任务书必须写明独占文件范围与验收标准，禁止多代理同时编辑同一文件。",
            "的会话存在被中途废弃移除的子代理",
        )),
        "read_truncations" => Some((
            "## 大文件按需分段读取\n- 读取未知规模的源码或日志前，先用 Grep 搜索符号定位行号。\n- 对超过 500 行的文件指定起始与结束行号切片读取，避免触发输出截断后重复补读。",
            "的会话多次因大文件读取截断产生额外开销",
        )),
        "revert_events" | "user_modified" => Some((
            "## 关键改动先对齐方案\n- 涉及核心接口或跨文件修改时，先列出拟改文件清单与边界条件，确认一致后再落笔。\n- 每次仅落地已对齐的改动范围，禁止顺手改写无关逻辑。",
            "的会话出现人工回退或二次改写",
        )),
        _ => None,
    }
}

pub fn claude_md_suggestions(reports: &[SessionReport]) -> Vec<ClaudeMdSuggestion> {
    let scored: Vec<&SessionReport> = reports.iter().filter(|r| is_substantive_session(r)).collect();
    let n = scored.len();
    if n < MIN_SESSIONS {
        return Vec::new();
    }

    let mut order: Vec<String> = Vec::new();
    let mut drag_count: HashMap<String, usize> = HashMap::new();
    for r in scored {
        let mut seen: HashSet<String> = HashSet::new();
        for it in session_insights(r) {
            if it.kind != "drag" || !seen.insert(it.metric.clone()) {
                continue;
            }
            if !drag_count.contains_key(&it.metric) {
                order.push(it.metric.clone());
            }
            *drag_count.entry(it.metric).or_insert(0) += 1;
        }
    }

    let mut out: Vec<(usize, ClaudeMdSuggestion)> = Vec::new();
    for metric in order {
        let cnt = drag_count[&metric];
        let Some((rule, suffix)) = claude_md_rule_for(&metric) else {
            continue;
        };
        let ratio = cnt as f64 / n as f64;
        if ratio < DRAG_PREVALENCE {
            continue;
        }
        let ev = format!("{cnt}/{n}（{:.0}%） {suffix}", ratio * 100.0);
        out.push((
            cnt,
            ClaudeMdSuggestion {
                rule: rule.to_string(),
                evidence: ev,
                metric,
            },
        ));
    }
    out.sort_by(|a, b| b.0.cmp(&a.0));
    out.into_iter().map(|(_, s)| s).collect()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Recommendation {
    pub title: String,
    pub why: String,
    pub prompt: String,
}

#[derive(Default)]
struct AggSignals {
    n: usize,
    tool_errors: i64,
    big_sessions: usize,
    low_test_sessions: usize,
    total_calls: i64,
    high_churn_sessions: usize,
    low_rbw_sessions: usize,
    unseen_sessions: usize,
    ctx_high_sessions: usize,
    retry_loop_sessions: usize,
    total_net_loc: i64,
}

fn agg_signals(reports: &[SessionReport]) -> AggSignals {
    let mut s = AggSignals {
        n: reports.len(),
        ..Default::default()
    };
    for r in reports {
        s.tool_errors += r.usage.tool_errors;
        s.total_calls += r.usage.tool_calls.values().sum::<i64>();
        let nl = r.net_loc.unwrap_or(0);
        s.total_net_loc += nl;
        if r.retry_loop_count > 0 && r.retry_loop_max_len >= th::RETRY_LOOP_LEN {
            s.retry_loop_sessions += 1;
        }
        if nl >= 1000 {
            s.big_sessions += 1;
        }
        if let Some(tr) = r.test_loc_ratio {
            if tr < th::TEST_RATIO_LOW && nl >= th::NET_LOC_MIN_FOR_TEST {
                s.low_test_sessions += 1;
            }
        }
        if r.churn_ratio.map(|c| c > th::CHURN_HIGH).unwrap_or(false) {
            s.high_churn_sessions += 1;
        }
        if r.read_before_write
            .map(|v| v < th::RBW_LOW)
            .unwrap_or(false)
        {
            s.low_rbw_sessions += 1;
        }
        if r.unseen_writes > th::UNSEEN_WRITES {
            s.unseen_sessions += 1;
        }
        if r.context_window_used_ratio
            .map(|v| v > th::CTX_HIGH)
            .unwrap_or(false)
        {
            s.ctx_high_sessions += 1;
        }
    }
    s
}

pub fn feature_suggestions(reports: &[SessionReport]) -> Vec<Recommendation> {
    if reports.is_empty() {
        return Vec::new();
    }
    let s = agg_signals(reports);
    let mut out = Vec::new();

    if s.retry_loop_sessions >= 2 {
        out.push(Recommendation {
            title: "卡住就给足上下文（别让它空转）".into(),
            why: format!(
                "{} 个会话出现「对同一文件连续重试 ≥{} 次」的循环——通常是它看不全目标文件或报错原文，只能反复试错烧回合。",
                s.retry_loop_sessions,
                th::RETRY_LOOP_LEN
            ),
            prompt: "遇到你在同一处反复修改失败时：停下，把整个文件内容和完整报错贴给我，先解释哪里不一致，再一次性给出修正。".into(),
        });
    }
    if s.tool_errors >= 10 || s.high_churn_sessions >= 2 {
        out.push(Recommendation {
            title: "改完即测（每步验证）".into(),
            why: format!(
                "共 {} 次工具错误、{} 个会话返工偏多——把「改一处就跑一次」固化下来，能早发现自引 bug、少堆积返工。",
                s.tool_errors, s.high_churn_sessions
            ),
            prompt: "从现在起：每次修改代码后，立刻运行相关测试或命令验证这次改动，确认没坏再继续下一步。不要把多处改动堆到最后一次性验证。".into(),
        });
    }
    if s.low_test_sessions >= 1 {
        out.push(Recommendation {
            title: "测试先行（先写验收测试）".into(),
            why: format!(
                "{} 个有规模产出的会话几乎没配测试——先定义期望行为，再让 AI 实现到测试通过，产出更可靠。",
                s.low_test_sessions
            ),
            prompt: "这个功能用测试先行的方式做：先根据我的描述写出会失败的验收测试，我确认后你再实现代码直到测试全绿，中途不要改测试。".into(),
        });
    }
    if s.n >= 5 || s.total_calls >= 500 {
        out.push(Recommendation {
            title: "把重复流程固化成清单".into(),
            why: format!(
                "你已有 {} 个会话、{} 次工具调用——把常做的多步流程（如发布：测试→版本号→tag→推送）写成固定清单，让 AI 一步到位、不漏步。",
                s.n, s.total_calls
            ),
            prompt: "以后每次发布都严格按此清单执行，缺一步要提醒我：1) 跑全量测试并确认通过 2) 更新版本号 3) 提交 4) 打 tag 5) 推送 tag 6) 确认发布产物。".into(),
        });
    }
    if s.low_rbw_sessions >= 2 {
        out.push(Recommendation {
            title: "先读后改（固定习惯）".into(),
            why: format!(
                "{} 个会话经常没读文件就动手——先读再改能少踩坑、少改错地方。",
                s.low_rbw_sessions
            ),
            prompt: "接下来每次修改文件前，先把目标文件（或相关代码）读一遍再动手；找不到位置就先 Grep/Glob 定位，不要凭猜测直接改。".into(),
        });
    }
    if s.unseen_sessions >= 2 {
        out.push(Recommendation {
            title: "改旧文件只用 Edit".into(),
            why: format!(
                "{} 个会话出现整文件盲写覆盖——容易盖掉原内容、也让新增行数虚高。",
                s.unseen_sessions
            ),
            prompt: "改任何已存在的文件，一律用 Edit 局部替换，不要用 Write 整篇覆盖；只有新建文件才用 Write。".into(),
        });
    }
    if s.ctx_high_sessions >= 2 {
        out.push(Recommendation {
            title: "长会话适时收口".into(),
            why: format!(
                "{} 个会话上下文接近塞满——越满 AI 越容易忘掉前面说的、答偏。",
                s.ctx_high_sessions
            ),
            prompt: "当前上下文已经很长，请先用三五句话总结「已完成什么、还剩什么、关键决定」，我据此开新会话继续，避免你在满窗口里丢失前文。".into(),
        });
    }

    out
}

pub fn horizon_suggestions(reports: &[SessionReport]) -> Vec<Recommendation> {
    if reports.is_empty() {
        return Vec::new();
    }
    let s = agg_signals(reports);
    let mut out = Vec::new();

    if s.tool_errors >= 10 || s.high_churn_sessions >= 2 {
        out.push(Recommendation {
            title: "自主修复循环（测试门禁）".into(),
            why: format!(
                "{} 次工具错误 + {} 个高返工会话，很多是手动逐轮盯出来的——可以让 AI 对着测试自己迭代到全绿再回报。",
                s.tool_errors, s.high_churn_sessions
            ),
            prompt: "进入自主修复循环：读最近一次测试失败输出，诊断根因、改代码、重跑测试；失败就迭代，最多 5 轮。全程不要问我，直到测试全绿或 5 轮用尽再总结「哪里错了、改了什么、最终测试结果」。现在先跑一次测试开始。".into(),
        });
    }
    if s.big_sessions >= 2 || s.n >= 8 {
        let why = if s.big_sessions >= 2 {
            format!(
                "项目包含 {} 个千行级大会话——把跨模块实现、测试校验、变更日志与文档同步拆给文件边界不重叠的并行子代理，可显著缩短长链路等待。",
                s.big_sessions
            )
        } else {
            format!(
                "项目已累计 {} 个会话、{} 次工具调用——将多线程独立子任务（代码实现、测试验证、文档同步）拆给文件边界互不重叠的并行子代理同时推进，可大幅压缩串行耗时。",
                s.n, s.total_calls
            )
        };
        out.push(Recommendation {
            title: "并行子代理拆解大任务".into(),
            why,
            prompt: "这次任务请拆成文件边界互不重叠的并行子代理同时推进：A 跑全量测试并报结果；B 完成指定模块修改；C 核对接口契约与回归；D 同步更新相关文档。全部完成后汇总清单，我批准前不要提交。".into(),
        });
    }
    if s.ctx_high_sessions >= 1 || s.retry_loop_sessions >= 1 || s.n >= 6 {
        out.push(Recommendation {
            title: "结构化检查点与跨会话接力".into(),
            why: format!(
                "跨 {} 个会话累计 {} 行净增产出——在复杂特性中途输出结构化交接单开新会话接力，既能保持轻量上下文窗口，又能防止后期衰减。",
                s.n,
                fmt::fmt_int(Some(s.total_net_loc))
            ),
            prompt: "请输出一份结构化阶段交接单（包含：1. 已验证通过的改动与文件；2. 当前未决问题与关键约束；3. 下一阶段最小可执行步骤与验证命令），以便我在全新轻量会话中零损耗接力。".into(),
        });
    }
    if s.total_net_loc >= 5000 || s.n >= 10 {
        out.push(Recommendation {
            title: "让 AI 自己先自审再交".into(),
            why: format!(
                "你已累计 {} 行产出——大改交付前让 AI 先做一轮自我代码审查，能提前抓出参数不匹配、作用域、边界这类自引 bug。",
                fmt::fmt_int(Some(s.total_net_loc))
            ),
            prompt: "完成实现后，先别说「做完了」。以审查者视角把这次改动的 diff 过一遍，重点查：参数/签名是否匹配、变量作用域、边界与空值、有没有漏改的调用点。列出发现的问题并修掉，再给我最终结果。".into(),
        });
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{SessionMeta, TokenUsage};

    #[test]
    fn test_session_and_project_insights_deterministic() {
        let mut u = TokenUsage {
            input_tokens: 10_000,
            cache_read_input_tokens: 5_000,
            output_tokens: 4_000,
            tool_errors: 4,
            ..Default::default()
        };
        u.models.insert("claude-sonnet-4-6".into());
        u.bucket("claude-sonnet-4-6").add(10_000, 0, 5_000, 4_000, 0);
        u.tool_calls.insert("Bash".into(), 12);
        u.tool_errors_by_tool.insert("Bash".into(), 4);

        let rep = metrics::compute(
            SessionMeta::default(),
            u,
            Some(40),
            &metrics::ComputeOptions {
                task_type: Some("code_creation".into()),
                code_added: Some(100),
                code_deleted: Some(60),
                code_reworked: Some(50),
                ..Default::default()
            },
        );
        let ins = session_insights(&rep);
        assert!(ins.iter().any(|i| i.kind == "drag" && i.metric == "churn"));
        assert!(
            ins.iter()
                .any(|i| i.kind == "drag" && i.metric == "tool_error_rate")
        );

        let proj_ins = project_insights(&[rep.clone(), rep.clone()]);
        assert!(proj_ins.iter().any(|i| i.title.starts_with("系统性：")));
        let cmd_sugg = claude_md_suggestions(&[rep.clone(), rep]);
        assert!(cmd_sugg.iter().any(|s| s.metric == "churn"));
    }

    #[test]
    fn test_zero_or_negative_net_loc_sessions_receive_diagnostics_and_clean_horizon_copy() {
        let mut u = TokenUsage {
            input_tokens: 80_000,
            cache_creation_input_tokens: 40_000,
            cache_read_input_tokens: 20_000,
            output_tokens: 15_000,
            assistant_msgs: 6,
            tool_errors: 5,
            read_truncation_count: 4,
            revert_events: 1,
            ..Default::default()
        };
        u.models.insert("claude-opus-4-6".into());
        u.bucket("claude-opus-4-6").add(80_000, 40_000, 20_000, 15_000, 0);
        u.tool_calls.insert("Bash".into(), 14);
        let mut rep = metrics::compute(
            SessionMeta::default(),
            u,
            Some(-35),
            &metrics::ComputeOptions {
                code_added: Some(15),
                code_deleted: Some(50),
                ..Default::default()
            },
        );
        rep.cache_invalidation_events = 3;
        rep.killed_subagent_count = 1;
        assert!(rep.score.is_none());

        let ins = session_insights(&rep);
        assert!(!ins.iter().any(|i| i.title.contains("空的")));
        assert!(ins.iter().any(|i| i.metric == "tool_error_rate"));
        assert!(ins.iter().any(|i| i.metric == "cache_efficiency"));
        assert!(ins.iter().any(|i| i.metric == "killed_subagents"));
        assert!(ins.iter().any(|i| i.metric == "read_truncations"));
        assert!(ins.iter().any(|i| i.metric == "revert_events"));

        let eight = vec![rep; 8];
        let hz = horizon_suggestions(&eight);
        assert!(
            hz.iter().all(|h| !h.why.contains("0 个千行级")),
            "must never emit '0 个千行级大会话'"
        );
    }
}
