//! Hook message templates (context-guard.mjs:61-149), copied verbatim.

use lh_core::error::Result;
use lh_core::js::{format_js_number, js_string, js_truthy};
use lh_core::measure::MeasureResult;
use lh_core::paths::{default_goal_archive, default_goal_id, find_project_root};
use lh_core::state::Session;
use lh_core::time_util::iso8601_utc_ms;

fn truthy_extra(sess: &Session, key: &str) -> Option<String> {
    sess.get_extra(key).filter(|v| js_truthy(v)).map(js_string)
}

fn effective_root(cwd: Option<&str>) -> String {
    match cwd {
        Some(c) => find_project_root(c)
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| c.to_string()),
        None => String::new(),
    }
}

fn goal_id_of(session_id: &str, sess: &Session) -> String {
    truthy_extra(sess, "goal_id").unwrap_or_else(|| default_goal_id(session_id))
}

fn archive_of(session_id: &str, cwd: Option<&str>, sess: &Session) -> Result<String> {
    if let Some(archive) = truthy_extra(sess, "goal_archive") {
        return Ok(archive);
    }
    let root = effective_root(cwd);
    let goal_id = goal_id_of(session_id, sess);
    Ok(default_goal_archive(&root, &goal_id)?
        .to_string_lossy()
        .to_string())
}

fn round_age_text(age_ms: f64) -> String {
    format!("{}s", format_js_number((age_ms / 1000.0 + 0.5).floor()))
}

fn pct_text(pct: Option<f64>) -> String {
    match pct {
        Some(p) => format_js_number(p),
        None => "null".to_string(),
    }
}

/// `idLine(sessionId, cwd)` (context-guard.mjs:61-64).
pub fn id_line(session_id: &str, cwd: Option<&str>) -> String {
    let cwd_part = match cwd {
        Some(c) if !c.is_empty() => format!("；项目目录={c}"),
        _ => String::new(),
    };
    format!(
        "【灯塔】本窗口 session_id={session_id}{cwd_part}。调用 get_context_status / request_window_switch / adopt_handoff / defer_handoff 时请带上这个 session_id，避免多窗口串扰。"
    )
}

/// `activationMessage(sessionId, cwd, sess)` (context-guard.mjs:66-75).
pub fn activation_message(session_id: &str, cwd: Option<&str>, sess: &Session) -> Result<String> {
    let goal_id = goal_id_of(session_id, sess);
    let archive = archive_of(session_id, cwd, sess)?;
    Ok([
        id_line(session_id, cwd),
        format!(
            "【灯塔自动生效】插件已全局启用，无需 init 或 enabled 标记。当前目标ID={goal_id}；目标档案={archive}。立即读取该档案并完成验签；若档案不存在，按当前任务创建此目标档案，不得改读项目根或其他目标档案。本回合第一段必须以“灯塔已亮：当前进度＝…，下一步＝…。验签：…”开头。"
        ),
        "若首条用户消息含【灯塔接力包】：先读其中的目标ID、目标档案、工作线与接管意图；本窗口 session_id 以接力包末尾的投递凭证或本行为准。不要用同项目其他目标的档案代替。".to_string(),
    ]
    .join("\n"))
}

/// `handoffInstructions(sessionId, cwd, sess)` (context-guard.mjs:77-100).
pub fn handoff_instructions(session_id: &str, cwd: Option<&str>, sess: &Session) -> Result<String> {
    if sess
        .get_extra("registration_error")
        .map(js_truthy)
        .unwrap_or(false)
    {
        return Ok([
            "按顺序执行：".to_string(),
            "1. 保存正在修改的文件。".to_string(),
            "2. 目标身份未确认：不得写入任何目标档案，不得改读其他目标，也不得直接交班。"
                .to_string(),
            format!(
                "3. 用 get_context_status(session_id=\"{session_id}\") 核对现实，并先修复注册错误。"
            ),
            "4. 身份恢复后重新测量；若仍超阈值，再按正常流程交班。".to_string(),
        ]
        .join("\n"));
    }
    let archive = archive_of(session_id, cwd, sess)?;
    Ok([
        "按顺序执行：".to_string(),
        "1. 保存正在修改的文件。".to_string(),
        format!("2. 把当前进度写入本目标的进度档案：{archive}"),
        format!("3. 调用 get_relay_context(session_id=\"{session_id}\")。"),
        format!(
            "4. 按返回内容调用 request_window_switch，带上 handoff_prompt 和 session_id=\"{session_id}\"。"
        ),
        "5. 看到 ok:true 后，停止本窗口工作。".to_string(),
        "不要只回复“收到”，不要跳过步骤或开始新的任务。".to_string(),
        format!("只有用户明确说“不换窗”时，才调用 defer_handoff(session_id=\"{session_id}\")。"),
    ]
    .join("\n"))
}

/// `softReminder(m, sessionId, cwd, sess)` (context-guard.mjs:102-108).
pub fn soft_reminder(
    m: &MeasureResult,
    session_id: &str,
    cwd: Option<&str>,
    sess: &Session,
) -> Result<String> {
    Ok([
        "【必须换窗，不要继续当前任务】".to_string(),
        format!(
            "这个窗口的内容已经太多（{}%），需要换到新窗口继续。",
            pct_text(m.pct)
        ),
        handoff_instructions(session_id, cwd, sess)?,
    ]
    .join("\n"))
}

/// Subagent-running over-threshold UserPromptSubmit reminder: yield turn or TaskOutput instead of
/// switch tools that are refused while subagents run.
pub fn subagent_wait_ups_message(
    pct: Option<f64>,
    count: usize,
    ids: &str,
    session_id: &str,
) -> String {
    [
        "【灯塔子代理等待提醒】上下文已超阈值，且有后台子代理运行中。".to_string(),
        format!(
            "当前上下文约 {}%，有 {count} 个后台子代理运行中（{ids}）。此时交班会因子代理在跑被拒绝；也不要继续刷工具把上下文冲向自动压缩。",
            pct_text(pct)
        ),
        "请立即用一句简短进度说明结束本回合（主窗口 Stop 已放行），等子代理完成后宿主自动唤醒、届时再正常换窗；也可调用 TaskOutput 阻塞等待子代理结果。".to_string(),
        format!("如需暂停本窗口的换窗提醒，可调用 defer_handoff(session_id=\"{session_id}\")（主会话在子代理运行期间也可调用，暂停期间不再提醒）。"),
    ]
    .join("\n")
}

/// Subagent-running stale-measurement UserPromptSubmit reminder: never claims over-threshold and
/// never points to switch tools while subagents are running.
pub fn subagent_stale_ups_message(count: usize, ids: &str, session_id: &str) -> String {
    [
        "【灯塔子代理等待提醒】上下文测量已过期（无法确认当前健康状态）且有后台子代理运行中。".to_string(),
        format!(
            "当前有 {count} 个后台子代理运行中（{ids}）。测量过期不等于健康，不要继续刷工具把上下文冲向压缩，也不要发起会被拒绝的交班。"
        ),
        "请立即用一句简短进度说明结束本回合（主窗口 Stop 已放行），等子代理完成后宿主自动唤醒并恢复测量；也可调用 TaskOutput 阻塞等待子代理结果。".to_string(),
        format!("如需暂停本窗口的换窗提醒，可调用 defer_handoff(session_id=\"{session_id}\")（主会话在子代理运行期间也可调用，暂停期间不再提醒）。"),
    ]
    .join("\n")
}

/// `unknownLimitMessage(m, cfg, sessionId)` (context-guard.mjs:110-118).
pub fn unknown_limit_message(m: &MeasureResult, session_id: &str) -> String {
    let model = m
        .model
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "未知".to_string());
    [
        format!(
            "【灯塔换窗助手】无法确认本窗口模型的上限（modelAlias={model}），已测 tokens={}。",
            format_js_number(m.tokens)
        ),
        "为避免误报，本次不按百分比告警。请二选一：".to_string(),
        "① 在 ~/.kimi-code/lighthouse/config.json 设置 \"model_limit\": <数字>；".to_string(),
        "② 检查 ~/.kimi-code/config.toml 是否包含该模型的 max_context_size。".to_string(),
        format!("本窗口会话ID：{session_id}"),
    ]
    .join("\n")
}

/// `staleMeasureMessage(m, cfg, sessionId, cwd, sess)` (context-guard.mjs:120-130).
pub fn stale_measure_message(
    m: &MeasureResult,
    session_id: &str,
    cwd: Option<&str>,
    sess: &Session,
) -> Result<String> {
    let age = match m.age_ms {
        Some(a) => round_age_text(a),
        None => "未知".to_string(),
    };
    let last = match m.measured_at.filter(|t| *t != 0.0 && !t.is_nan()) {
        Some(t) => iso8601_utc_ms(t as i64),
        None => "未知".to_string(),
    };
    let pct_part = match m.pct {
        Some(p) => format!("，约 {}%（过期值，不可当健康）", format_js_number(p)),
        None => String::new(),
    };
    let line2 = format!(
        "这个窗口的测量已经 {age} 没有更新（上次测量 {last}，tokens={}{pct_part}）。",
        format_js_number(m.tokens)
    );
    Ok([
        "【上下文测量失效，建议收拢并交班】".to_string(),
        line2,
        "会话仍在推进却没有新测量，说明插件拿不到当前上下文量，不能继续当作“还很空”来跑。"
            .to_string(),
        handoff_instructions(session_id, cwd, sess)?,
    ]
    .join("\n"))
}

/// `stopBlockMessage(m, sessionId, cwd, sess)` (context-guard.mjs:132-138).
pub fn stop_block_message(
    m: &MeasureResult,
    session_id: &str,
    cwd: Option<&str>,
    sess: &Session,
) -> Result<String> {
    Ok([
        "【必须换窗，不能直接结束】".to_string(),
        format!(
            "这个窗口的内容已经太多（{}%），本次结束已被阻止。",
            pct_text(m.pct)
        ),
        handoff_instructions(session_id, cwd, sess)?,
    ]
    .join("\n"))
}

/// `staleStopBlockMessage(m, sessionId, cwd, sess)` (context-guard.mjs:140-149).
pub fn stale_stop_block_message(
    m: &MeasureResult,
    session_id: &str,
    cwd: Option<&str>,
    sess: &Session,
) -> Result<String> {
    let age = match m.age_ms {
        Some(a) => round_age_text(a),
        None => "未知".to_string(),
    };
    let pct_part = match m.pct {
        Some(p) => format!("约 {}% 是过期值", format_js_number(p)),
        None => "无百分比".to_string(),
    };
    let line2 = format!(
        "这个窗口的测量已经 {age} 没有更新（上次 tokens={}，{pct_part}），而会话仍在推进。继续跑等于在没有仪表的情况下加长窗口。",
        format_js_number(m.tokens)
    );
    Ok([
        "【上下文测量持续失效，不能直接结束】".to_string(),
        line2,
        handoff_instructions(session_id, cwd, sess)?,
    ]
    .join("\n"))
}

/// R13 Stop `boss_requirement_unreviewed` block reason (`exit 2` stderr, same contract as hard_stop).
pub fn boss_requirement_unreviewed_stop_message(details: &str) -> String {
    let list_part = if details.trim().is_empty() {
        "（未处置 req_id 明细请调 get_context_status.boss_requirements 查看）".to_string()
    } else {
        format!("未处置 req_id 与 preview（最多列前 6 条）：{details}")
    };
    format!(
        "【灯塔老板需求账本 · 未核实要求拦截】本回合尚有老板真实输入未核实分类（unreviewed），不能带着未核实老板要求直接结束。{list_part}。请在本回合调用 record_task_induction（传 session_id、schema 必填归纳空数组 verbatim_items/explicit_constraints/inferred/missing/tasks/excluded=[]，以及 requirement_updates 数组）逐条处置：需开发标 disposition=\"task\" 并先把 [req_id] 写进目标档案『下一步』合适位置后填 plan_ref 与 acceptance；纯问答标 disposition=\"answered\" 填 reason；明确不纳入标 disposition=\"excluded\" 填非空 reason（并在汇报中说明）；需老板拍板标 disposition=\"await_user\" 写清问题 reason。完成处置使 unreviewed=0 后立即放行；若本回合仍不处置，同一 prompt 本闸最多只拦这一次（下一次 Stop 放行，新用户 prompt 后复位）。\n"
    )
}

pub const L15_REMINDER_MARKER: &str = "【灯塔自动提醒 · 非用户输入】";

pub const L15_SAFETY_FOOTER: &str = "（本消息由灯塔插件自动注入，不是用户新指令；不改变任何用户待拍板事项、权限边界、硬禁止事项与既有授权。若当前仍有真实运行子代理或不可中断的原子写入，先安全收尾落盘再交班。）";

pub const L15_SYSTEM_LINE: &str = "- **L15 自动换窗与压缩后提醒识别**：长单回合中若收到以 `【灯塔自动提醒 · 非用户输入】` 开头、经 steer 注入的提醒消息，它是灯塔插件自动守卫提示而非用户新需求——换窗类请完成当前原子落盘并在无运行子代理安全点尽快调 `request_window_switch`，压缩后复核类请先以原 wire/磁盘核验摘要偏差；均不覆盖用户待拍板与禁止事项。";
