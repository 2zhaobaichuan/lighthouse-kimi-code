//! L15 long-turn context-switch guard and post-compaction verification reminder.
//!
//! Pure decision logic (`evaluate_l15`, `subagents_active_for_l15`) is separated from IO.
//! Delivery goes through loopback `/steer` only; `run_hook` external `HookOutcome` for
//! `post-tool-use` stays exit 0 with empty stdout/stderr. Never alters tool output and
//! never blocks ordinary tools.

use lh_core::SUBAGENT_TTL_MS;
use lh_core::api::read_server_token;
use lh_core::config::Config;
use lh_core::js::js_truthy;
use lh_core::log::log;
use lh_core::measure::{MeasureResult, measure_session};
use lh_core::paths::Paths;
use lh_core::state::{Session, SessionStatus};
use lh_core::steer_common;
use lh_core::subagents::{LifecycleState, list_agent_wires, read_agent_lifecycle};
use serde_json::{Value, json};

use crate::l15_http::{L15Transport, LhCoreApiTransport, is_allowed_loopback_host};
use crate::messages::L15_SAFETY_FOOTER;
pub use crate::messages::{L15_REMINDER_MARKER, L15_SYSTEM_LINE};

pub const L15_CHECK_INTERVAL_MS: i64 = 5_000;
pub const L15_FAILURE_BACKOFF_MS: i64 = 15_000;
pub const L15_STEER_MIN_GAP_NORMAL_MS: i64 = 30_000;
pub const L15_STEER_MIN_GAP_URGENT_MS: i64 = 20_000;
pub const L15_STEER_REPEAT_NORMAL_MS: i64 = 120_000;
pub const L15_STEER_REPEAT_URGENT_MS: i64 = 45_000;
pub const L15_MARKER_START_GRACE_MS: i64 = 10_000;
pub const L15_POSTCOMPACT_MIN_SPACING_MS: i64 = 5_000;
pub const L15_SUBAGENT_ACTIVE_RECHECK_MS: i64 = 3_000;
pub const L15_HTTP_GET_TIMEOUT_MS: u64 = 600;
pub const L15_HTTP_POST_TIMEOUT_MS: u64 = 900;

pub const L15_NEXT_CHECK_KEY: &str = "l15_next_check_at";
pub const L15_LAST_STEER_AT_KEY: &str = "l15_last_steer_at";
pub const L15_LAST_STEER_BAND_KEY: &str = "l15_last_steer_band";
pub const L15_POSTCOMPACT_FOR_KEY: &str = "l15_postcompact_notice_for";

#[derive(Debug, Clone, PartialEq)]
pub struct L15MeasureSummary {
    pub tokens: f64,
    pub pct: Option<f64>,
    pub limit_known: bool,
    pub fresh: bool,
    pub age_ms: Option<f64>,
}

impl L15MeasureSummary {
    pub fn from_measure(m: &MeasureResult) -> Self {
        Self {
            tokens: m.tokens,
            pct: m.pct,
            limit_known: m.limit_known,
            fresh: m.fresh,
            age_ms: m.age_ms,
        }
    }
}

#[derive(Debug, Clone)]
pub struct L15Inputs {
    pub has_server_and_token: bool,
    pub project_on: bool,
    pub can_prompt: bool,
    pub subagents_active: bool,
    pub now_ms: i64,
    pub next_check_at: i64,
    pub last_steer_at: i64,
    pub last_steer_band: i64,
    pub last_compaction_at: i64,
    pub postcompact_notice_for: i64,
    pub trace_enabled: bool,
    pub threshold_pct: f64,
    pub reminder_step_pct: f64,
    pub measure: Option<L15MeasureSummary>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum L15SteerKind {
    ContextSwitch,
    PostCompactVerify,
}

impl L15SteerKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ContextSwitch => "context_switch",
            Self::PostCompactVerify => "post_compact_verify",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum L15Plan {
    Skip,
    NoSteer {
        next_check_at: i64,
        clear_band: bool,
    },
    SendSteer {
        kind: L15SteerKind,
        text: String,
        band_for_stamp: i64,
        next_check_at: i64,
        reset_band: bool,
    },
}

pub fn subagents_active_for_l15(
    pending_call_count: usize,
    active_ttl_wire_count: usize,
    young_or_unknown_marker_count: usize,
) -> bool {
    pending_call_count > 0 || active_ttl_wire_count > 0 || young_or_unknown_marker_count > 0
}

pub fn l15_subagent_counts(
    paths: &Paths,
    session_id: &str,
    sess_opt: Option<&Session>,
    now_ms: i64,
) -> (usize, usize, usize) {
    let running = lh_core::running_subagents(paths, session_id, sess_opt, now_ms);
    let pending_call_count = running
        .iter()
        .filter(|m| m.source == "pending_call")
        .count();

    let wires = list_agent_wires(paths, session_id);
    let mut active_ttl_wire_count = 0usize;
    for w in &wires {
        if w.agent_id == "main" {
            continue;
        }
        let lifecycle = read_agent_lifecycle(w);
        if lifecycle.state == LifecycleState::Ended {
            continue;
        }
        if (now_ms as f64) - w.mtime_ms <= SUBAGENT_TTL_MS as f64 {
            active_ttl_wire_count += 1;
        }
    }

    let markers = lh_core::subagent_markers_all(sess_opt);
    let young_or_unknown_marker_count = markers
        .iter()
        .filter(|m| {
            let s = m.started_at;
            !s.is_finite() || s <= 0.0 || (now_ms as f64) - s <= L15_MARKER_START_GRACE_MS as f64
        })
        .count();

    (
        pending_call_count,
        active_ttl_wire_count,
        young_or_unknown_marker_count,
    )
}

pub(crate) fn read_extra_i64(sess: Option<&Session>, key: &str, default: i64) -> i64 {
    let Some(v) = sess.and_then(|s| s.extra.get(key)) else {
        return default;
    };
    match v {
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i
            } else if let Some(f) = n.as_f64().filter(|f| f.is_finite()) {
                f as i64
            } else {
                default
            }
        }
        _ => default,
    }
}

pub fn can_prompt_for_l15(sess: Option<&Session>) -> bool {
    match sess {
        Some(s) => {
            s.status == SessionStatus::Active
                && !s.extra.get("skip_until").map(js_truthy).unwrap_or(false)
        }
        None => false,
    }
}

fn clear_band_rule(
    m: Option<&L15MeasureSummary>,
    threshold_pct: f64,
    last_steer_band: i64,
) -> bool {
    match m {
        Some(mm)
            if mm
                .pct
                .map(|v| v.is_finite() && v < threshold_pct)
                .unwrap_or(false) =>
        {
            last_steer_band != -1
        }
        _ => false,
    }
}

pub fn evaluate_l15(inputs: &L15Inputs) -> L15Plan {
    if !inputs.has_server_and_token
        || !inputs.project_on
        || !inputs.can_prompt
        || inputs.subagents_active
        || inputs.now_ms < inputs.next_check_at
    {
        return L15Plan::Skip;
    }

    let next_check_at = inputs.now_ms.saturating_add(L15_CHECK_INTERVAL_MS);
    let m = inputs.measure.as_ref();
    let threshold_pct = if inputs.threshold_pct.is_finite() {
        inputs.threshold_pct
    } else {
        50.0
    };
    let step = if inputs.reminder_step_pct.is_finite() && inputs.reminder_step_pct > 0.0 {
        inputs.reminder_step_pct
    } else {
        5.0
    };

    let postcompact_due = inputs.trace_enabled
        && inputs.last_compaction_at > 0
        && inputs.postcompact_notice_for != inputs.last_compaction_at;
    if postcompact_due
        && (inputs.last_steer_at <= 0
            || inputs.now_ms.saturating_sub(inputs.last_steer_at) >= L15_POSTCOMPACT_MIN_SPACING_MS)
    {
        return L15Plan::SendSteer {
            kind: L15SteerKind::PostCompactVerify,
            text: build_postcompact_verify_text(inputs.last_compaction_at),
            band_for_stamp: -1,
            next_check_at,
            reset_band: true,
        };
    }

    let candidate_pct = m
        .filter(|mm| mm.limit_known)
        .and_then(|mm| mm.pct.filter(|p| p.is_finite()))
        .filter(|p| *p >= threshold_pct);

    if let (Some(mm), Some(p)) = (m, candidate_pct) {
        let band = (((p - threshold_pct) / step).floor()).max(0.0) as i64;
        let tier_urgent = p >= 80.0;
        let min_gap = if tier_urgent {
            L15_STEER_MIN_GAP_URGENT_MS
        } else {
            L15_STEER_MIN_GAP_NORMAL_MS
        };
        let repeat_after = if tier_urgent {
            L15_STEER_REPEAT_URGENT_MS
        } else {
            L15_STEER_REPEAT_NORMAL_MS
        };
        let effective_prev_band = if inputs.last_steer_at <= 0 {
            -1
        } else {
            inputs.last_steer_band
        };
        let elapsed = inputs.now_ms.saturating_sub(inputs.last_steer_at);
        let gap_ok = inputs.last_steer_at <= 0 || elapsed >= min_gap;
        let fresh_band_or_repeat =
            (band > effective_prev_band) || (inputs.last_steer_at > 0 && elapsed >= repeat_after);
        if gap_ok && fresh_band_or_repeat {
            return L15Plan::SendSteer {
                kind: L15SteerKind::ContextSwitch,
                text: build_context_switch_text(mm, threshold_pct, band, tier_urgent),
                band_for_stamp: band,
                next_check_at,
                reset_band: false,
            };
        }
    }

    L15Plan::NoSteer {
        next_check_at,
        clear_band: clear_band_rule(m, threshold_pct, inputs.last_steer_band),
    }
}

pub fn build_context_switch_text(
    mm: &L15MeasureSummary,
    threshold_pct: f64,
    band: i64,
    tier_urgent: bool,
) -> String {
    let p = mm.pct.unwrap_or(0.0);
    let p_text = format!("{p:.1}");
    let freshness_part = if mm.fresh {
        "新鲜实测".to_string()
    } else {
        let age_s = (mm.age_ms.unwrap_or(0.0).max(0.0) / 1000.0).round() as i64;
        format!("缓存估算（测量年龄约 {age_s}s，非刚刷新实测）")
    };
    if tier_urgent || p >= 80.0 {
        format!(
            "{L15_REMINDER_MARKER}（紧急换窗提示）当前主窗口上下文占比为 {p_text}%，数据性质：{freshness_part}，已达 80% 紧急档（阈值 {threshold_pct:.1}%，band={band}）。本提醒属非用户新指令的自动守卫提示。风险背景：宿主 triggerRatio 约 85%。宿主自动压缩随时触发，立刻停止新工作与开新子代理，只做最小落盘后马上交班（先保存当前产物与目标档案【进行中】，在无真实运行子代理的安全点调用 request_window_switch 交班，按协议核对档案、长期指令、能力与禁止事项）。{L15_SAFETY_FOOTER}"
        )
    } else if p >= 70.0 {
        format!(
            "{L15_REMINDER_MARKER}（换窗提示·优先交班）当前主窗口上下文占比为 {p_text}%，数据性质：{freshness_part}，已达 70% 加强档（阈值 {threshold_pct:.1}%，band={band}）。本提醒属非用户新指令的自动守卫提示。宿主自动压缩 triggerRatio 约 85%，继续扩张上下文风险高。请暂停开启新的大块工作或新子代理，优先交班：完成当前原子步骤并把产物/目标档案【进行中】落盘 → 在无真实运行子代理的安全点调用 request_window_switch 交班（按协议核对档案、长期指令、能力与禁止事项）。{L15_SAFETY_FOOTER}"
        )
    } else {
        format!(
            "{L15_REMINDER_MARKER}（换窗提示）当前主窗口上下文占比为 {p_text}%，数据性质：{freshness_part}，已超过换窗阈值 {threshold_pct:.1}%（band={band}）。本提醒属非用户新指令的自动守卫提示。宿主自动压缩 triggerRatio 约 85%，长单回合继续推进可能遭遇有损压缩。建议完成当前原子步骤并把产物/目标档案【进行中】落盘 → 在无真实运行子代理的安全点调用 request_window_switch 交班（按协议核对档案、长期指令、能力与禁止事项）。{L15_SAFETY_FOOTER}"
        )
    }
}

pub fn build_postcompact_verify_text(last_compaction_at: i64) -> String {
    format!(
        "{L15_REMINDER_MARKER}（压缩后复核）刚发生过宿主上下文自动压缩（属有损摘要压缩，本次压缩标记 {last_compaction_at}）。摘要中的数字、sha、文件路径与『已通过』结论可能有事实偏差，宿主压缩后的提示还可能劝你直接信摘要不要重查。本提醒属非用户新指令的自动守卫提示。在继续关键写盘/放行前，以磁盘文件 sha、原 wire/trace 工具（trace_wire、trace_artifacts）与目标档案原文实测核验现实（不符以现实为准），不要仅凭摘要跳过重核。每次压缩本提醒只发一次。{L15_SAFETY_FOOTER}"
    )
}

pub fn fnv1a64_hex(data: &[u8]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in data {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

pub fn safe_session_id_fragment(session_id: &str) -> String {
    let replaced: String = session_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let chars: Vec<char> = replaced.chars().collect();
    let start = chars.len().saturating_sub(24);
    let tail: String = chars[start..].iter().collect();
    if tail.is_empty() {
        "_".to_string()
    } else {
        tail
    }
}

pub fn body_hash16_for(kind: L15SteerKind, text: &str) -> String {
    let material = format!("{}\n{}", kind.as_str(), text);
    fnv1a64_hex(material.as_bytes())
}

pub fn prompt_id_for(session_id: &str, kind: L15SteerKind, text: &str) -> String {
    format!(
        "lh-l15-{}-{}",
        safe_session_id_fragment(session_id),
        body_hash16_for(kind, text)
    )
}

pub fn build_steer_body(kind: L15SteerKind, text: &str, prompt_id: &str) -> Value {
    json!({
        "content": [{"type": "text", "text": text}],
        "metadata": {"lighthouse_guard": "l15", "kind": kind.as_str()},
        "prompt_id": prompt_id,
    })
}

fn apply_l15_state<F>(paths: &Paths, session_id: &str, f: F)
where
    F: FnOnce(&mut Session),
{
    let st = steer_common::apply_session_update(paths, session_id, move |sess| {
        f(sess);
        true
    });
    if st != steer_common::StateApplyStatus::Applied(true) {
        log(paths, &format!("l15-warn state-update-skip {}", session_id));
    }
}

enum L15ClaimOutcome {
    Send(ClaimedL15Steer),
    NoSend,
}

struct ClaimedL15Steer {
    kind: L15SteerKind,
    text: String,
    band_for_stamp: i64,
    prev_last_steer_at: i64,
    prev_last_steer_band: i64,
    prev_postcompact_for: i64,
}

fn rollback_l15_claim(
    paths: &Paths,
    session_id: &str,
    prev_last_steer_at: i64,
    prev_last_steer_band: i64,
    prev_postcompact_for: i64,
    now_ms: i64,
) {
    let backoff_at = now_ms.saturating_add(L15_FAILURE_BACKOFF_MS);
    apply_l15_state(paths, session_id, move |sess| {
        sess.set_extra(L15_LAST_STEER_AT_KEY, Value::from(prev_last_steer_at));
        sess.set_extra(L15_LAST_STEER_BAND_KEY, Value::from(prev_last_steer_band));
        sess.set_extra(L15_POSTCOMPACT_FOR_KEY, Value::from(prev_postcompact_for));
        sess.set_extra(L15_NEXT_CHECK_KEY, Value::from(backoff_at));
    });
}

pub fn run_l15_with_transport(
    paths: &Paths,
    session_id: &str,
    sess0: Option<&Session>,
    cfg: &Config,
    project_on: bool,
    now_ms: i64,
    transport: Option<&dyn L15Transport>,
) {
    let Some(transport) = transport else {
        return;
    };
    if !project_on || !can_prompt_for_l15(sess0) {
        return;
    }
    let next_check_at0 = read_extra_i64(sess0, L15_NEXT_CHECK_KEY, 0);
    if now_ms < next_check_at0 {
        return;
    }

    let (pending_calls, active_wires, young_markers) =
        l15_subagent_counts(paths, session_id, sess0, now_ms);
    if subagents_active_for_l15(pending_calls, active_wires, young_markers) {
        let recheck_at = now_ms.saturating_add(L15_SUBAGENT_ACTIVE_RECHECK_MS);
        apply_l15_state(paths, session_id, move |sess| {
            let cur = read_extra_i64(Some(&*sess), L15_NEXT_CHECK_KEY, 0);
            if cur <= now_ms {
                sess.set_extra(L15_NEXT_CHECK_KEY, Value::from(recheck_at));
            }
        });
        return;
    }

    let sess0_measure: Option<Value> = sess0.and_then(|s| s.measure.clone()).map(Value::Object);
    let m = measure_session(paths, session_id, cfg, sess0_measure.as_ref(), now_ms);
    let summary = m.as_ref().map(L15MeasureSummary::from_measure);

    let trace_enabled = cfg.trace_enabled;
    let pre_inputs = L15Inputs {
        has_server_and_token: true,
        project_on,
        can_prompt: can_prompt_for_l15(sess0),
        subagents_active: false,
        now_ms,
        next_check_at: next_check_at0,
        last_steer_at: read_extra_i64(sess0, L15_LAST_STEER_AT_KEY, 0),
        last_steer_band: read_extra_i64(sess0, L15_LAST_STEER_BAND_KEY, -1),
        last_compaction_at: read_extra_i64(sess0, "last_compaction_at", 0),
        postcompact_notice_for: read_extra_i64(sess0, L15_POSTCOMPACT_FOR_KEY, 0),
        trace_enabled,
        threshold_pct: cfg.threshold * 100.0,
        reminder_step_pct: cfg.reminder_step_pct as f64,
        measure: summary.clone(),
    };
    let kind_hint = match evaluate_l15(&pre_inputs) {
        L15Plan::SendSteer { kind, .. } => kind.as_str(),
        _ => "reeval",
    };

    let sid = session_id.to_string();
    let threshold_pct = cfg.threshold * 100.0;
    let reminder_step_pct = cfg.reminder_step_pct as f64;
    let claim_opt = steer_common::run_steer_state_tx(paths, move |s| {
        let Some(sess) = s.sessions.get_mut(&sid) else {
            return L15ClaimOutcome::NoSend;
        };
        let young_markers_in_lock = lh_core::subagent_markers_all(Some(&*sess))
            .iter()
            .filter(|m| {
                let st = m.started_at;
                !st.is_finite()
                    || st <= 0.0
                    || (now_ms as f64) - st <= L15_MARKER_START_GRACE_MS as f64
            })
            .count();
        let sub_active = subagents_active_for_l15(0, 0, young_markers_in_lock);
        let fresh_next_check_at = read_extra_i64(Some(&*sess), L15_NEXT_CHECK_KEY, 0);
        let fresh_inputs = L15Inputs {
            has_server_and_token: true,
            project_on,
            can_prompt: can_prompt_for_l15(Some(&*sess)),
            subagents_active: sub_active,
            now_ms,
            next_check_at: fresh_next_check_at,
            last_steer_at: read_extra_i64(Some(&*sess), L15_LAST_STEER_AT_KEY, 0),
            last_steer_band: read_extra_i64(Some(&*sess), L15_LAST_STEER_BAND_KEY, -1),
            last_compaction_at: read_extra_i64(Some(&*sess), "last_compaction_at", 0),
            postcompact_notice_for: read_extra_i64(Some(&*sess), L15_POSTCOMPACT_FOR_KEY, 0),
            trace_enabled,
            threshold_pct,
            reminder_step_pct,
            measure: summary,
        };
        match evaluate_l15(&fresh_inputs) {
            L15Plan::Skip => L15ClaimOutcome::NoSend,
            L15Plan::NoSteer {
                next_check_at,
                clear_band,
            } => {
                if clear_band || next_check_at != fresh_next_check_at {
                    sess.set_extra(L15_NEXT_CHECK_KEY, Value::from(next_check_at));
                    if clear_band {
                        sess.set_extra(L15_LAST_STEER_BAND_KEY, Value::from(-1i64));
                    }
                }
                L15ClaimOutcome::NoSend
            }
            L15Plan::SendSteer {
                kind,
                text,
                band_for_stamp,
                next_check_at,
                ..
            } => {
                let prev_last_steer_at = fresh_inputs.last_steer_at;
                let prev_last_steer_band = fresh_inputs.last_steer_band;
                let prev_postcompact_for = fresh_inputs.postcompact_notice_for;
                let last_compaction_at = fresh_inputs.last_compaction_at;
                sess.set_extra(L15_LAST_STEER_AT_KEY, Value::from(now_ms));
                sess.set_extra(L15_LAST_STEER_BAND_KEY, Value::from(band_for_stamp));
                sess.set_extra(L15_NEXT_CHECK_KEY, Value::from(next_check_at));
                if kind == L15SteerKind::PostCompactVerify {
                    sess.set_extra(L15_POSTCOMPACT_FOR_KEY, Value::from(last_compaction_at));
                }
                L15ClaimOutcome::Send(ClaimedL15Steer {
                    kind,
                    text,
                    band_for_stamp,
                    prev_last_steer_at,
                    prev_last_steer_band,
                    prev_postcompact_for,
                })
            }
        }
    });

    let claim = match claim_opt {
        Some(L15ClaimOutcome::Send(claim)) => claim,
        Some(L15ClaimOutcome::NoSend) => return,
        None => {
            log(
                paths,
                &format!(
                    "l15-steer abort reason=claim-not-committed kind={} sid={}",
                    kind_hint, session_id
                ),
            );
            return;
        }
    };

    let precheck_ok =
        steer_common::precheck_turn_activity(transport, session_id, L15_HTTP_GET_TIMEOUT_MS);
    if !precheck_ok {
        rollback_l15_claim(
            paths,
            session_id,
            claim.prev_last_steer_at,
            claim.prev_last_steer_band,
            claim.prev_postcompact_for,
            now_ms,
        );
        log(
            paths,
            &format!(
                "l15-steer skip reason=activity-precheck kind={} sid={}",
                claim.kind.as_str(),
                session_id
            ),
        );
        return;
    }

    // POST 前锁外轻量复查：覆盖预占/precheck GET 窗口内新启动的子代理；state 读取失败（None）
    // 走保守方向不发 POST、回滚预占（宁可少提醒一次也不误发），回滚内部自管 update_state 锁。
    let rec_state = lh_core::load_state_with_now(paths, now_ms).ok();
    let rec_active = match &rec_state {
        Some(st) => {
            let (rec_pc, rec_w, rec_m) =
                l15_subagent_counts(paths, session_id, st.sessions.get(session_id), now_ms);
            subagents_active_for_l15(rec_pc, rec_w, rec_m)
        }
        None => true,
    };
    if rec_active {
        rollback_l15_claim(
            paths,
            session_id,
            claim.prev_last_steer_at,
            claim.prev_last_steer_band,
            claim.prev_postcompact_for,
            now_ms,
        );
        log(
            paths,
            &format!(
                "l15-steer skip reason=subagent-recheck-active kind={} sid={}",
                claim.kind.as_str(),
                session_id
            ),
        );
        return;
    }

    let prompt_id = prompt_id_for(session_id, claim.kind, &claim.text);
    let body = build_steer_body(claim.kind, &claim.text, &prompt_id);
    let outcome = steer_common::post_steer(transport, session_id, &body, L15_HTTP_POST_TIMEOUT_MS);

    match outcome {
        steer_common::SteerPostOutcome::SentOk => {
            let pct_text = m
                .as_ref()
                .and_then(|mm| mm.pct)
                .filter(|p| p.is_finite())
                .map(|p| format!("{p:.1}"))
                .unwrap_or_else(|| "-".to_string());
            log(
                paths,
                &format!(
                    "l15-steer ok kind={} band={} pct={} sid={}",
                    claim.kind.as_str(),
                    claim.band_for_stamp,
                    pct_text,
                    session_id
                ),
            );
        }
        steer_common::SteerPostOutcome::TimeoutAfterSend => {
            log(
                paths,
                &format!(
                    "l15-steer timeout-after-send kind={} band={} note=dispatched_cooldown",
                    claim.kind.as_str(),
                    claim.band_for_stamp
                ),
            );
        }
        steer_common::SteerPostOutcome::Failed(status) => {
            rollback_l15_claim(
                paths,
                session_id,
                claim.prev_last_steer_at,
                claim.prev_last_steer_band,
                claim.prev_postcompact_for,
                now_ms,
            );
            log(
                paths,
                &format!(
                    "l15-steer failed kind={} status={} band={}",
                    claim.kind.as_str(),
                    status,
                    claim.band_for_stamp
                ),
            );
        }
    }
}

pub fn maybe_run_l15_post_tool_use(
    paths: &Paths,
    session_id: &str,
    sess0: Option<&Session>,
    cfg: &Config,
    project_on: bool,
    now_ms: i64,
) {
    if !project_on || !can_prompt_for_l15(sess0) {
        return;
    }
    let next_check_at = read_extra_i64(sess0, L15_NEXT_CHECK_KEY, 0);
    if now_ms < next_check_at {
        return;
    }

    let Some(inst) = lh_core::api::find_server_instance_for_session(paths, session_id, now_ms)
    else {
        return;
    };
    if !is_allowed_loopback_host(&inst.host) {
        return;
    }
    let Some(token) = read_server_token(paths) else {
        return;
    };
    let Some(transport) = LhCoreApiTransport::new(inst, token) else {
        return;
    };

    run_l15_with_transport(
        paths,
        session_id,
        sess0,
        cfg,
        project_on,
        now_ms,
        Some(&transport),
    );
}
