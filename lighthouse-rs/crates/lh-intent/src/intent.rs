//! ICG (`record_intent_review`) truth-table state machine (pure logic).

use std::collections::BTreeMap;

use crate::enums::{
    Classification, Decision, DialogueMode, GapCode, Gate, IntentGateConfig, IntentMode, ScopeKind,
    check_is_normal_budget_code, check_is_three_code,
};

#[derive(Debug, Clone, Default)]
pub struct IntentGapInput {
    pub code: Option<GapCode>,
    pub raw_code: String,
    pub detail: String,
}

#[derive(Debug, Clone, Default)]
pub struct ConstraintInput {
    pub id: String,
    pub text: String,
}

#[derive(Debug, Clone, Default)]
pub struct PreservedInput {
    pub constraint_id: String,
    pub verbatim: String,
}

#[derive(Debug, Clone, Default)]
pub struct AssumptionInput {
    pub id: String,
    pub text: String,
    pub basis: String,
    pub impact_if_wrong: String,
}

#[derive(Debug, Clone, Default)]
pub struct TaskInput {
    pub id: String,
    pub text: String,
    pub acceptance: Vec<String>,
    pub constraints: Vec<String>,
}

/// 模式B 停下时向用户说明的问题、意见与建议选项（供其裁决）。
#[derive(Debug, Clone, Default)]
pub struct AdjudicationInput {
    pub issue: String,
    pub recommendation: String,
    pub options: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct IntentReviewInput {
    /// Structural/type error detected while parsing JSON (skipped under `off`).
    pub parse_error: Option<String>,
    pub classification: Option<Classification>,
    pub decision: Option<Decision>,
    pub gaps: Vec<IntentGapInput>,
    pub explicit_constraints: Vec<ConstraintInput>,
    pub preserved_verbatim: Vec<PreservedInput>,
    pub assumptions: Vec<AssumptionInput>,
    pub tasks: Vec<TaskInput>,
    pub scope: Option<ScopeKind>,
    pub mode_action: Option<IntentMode>,
    pub source_quote: Option<String>,
    /// 对话模式 A/B；None 时保留旧真值表（兼容既有调用）。
    pub dialogue_mode: Option<DialogueMode>,
    /// 模式B continue 必填：补全后的完整要求/优质完成形态。
    pub refined_requirement: String,
    /// 模式B stop 必填：问题、意见与建议选项。
    pub adjudication: Option<AdjudicationInput>,
}

#[derive(Debug, Clone)]
pub struct IntentReviewContext {
    pub config_intent_gate: IntentGateConfig,
    pub ask_budget: u64,
    pub session_mode: Option<IntentMode>,
    /// Previously persisted remaining budget per normal gap code.
    pub asks_remaining: BTreeMap<String, u64>,
    pub scope_default: ScopeKind,
}

impl Default for IntentReviewContext {
    fn default() -> Self {
        Self {
            config_intent_gate: IntentGateConfig::Ask,
            ask_budget: 3,
            session_mode: None,
            asks_remaining: BTreeMap::new(),
            scope_default: ScopeKind::Session,
        }
    }
}

#[derive(Debug, Clone)]
pub struct IntentReviewOutcome {
    pub ok: bool,
    pub gate: Gate,
    pub rejected_reason: Option<String>,
    pub asks_remaining: BTreeMap<String, u64>,
    pub must_ask_before: Vec<String>,
    pub rules_checked: Vec<String>,
    pub effective_mode: Option<IntentMode>,
    pub apply_scope: Option<ScopeKind>,
    pub apply_mode: Option<IntentMode>,
    pub off_short_circuit: bool,
}

/// Effective gate mode for this review: persisted session mode wins over config; never derived
/// from the `scope` argument.
pub fn normalize_effective_mode(
    config_gate: IntentGateConfig,
    session_mode: Option<IntentMode>,
) -> IntentMode {
    if let Some(mode) = session_mode {
        return mode;
    }
    match config_gate {
        IntentGateConfig::SelfFill => IntentMode::SelfFill,
        _ => IntentMode::Ask,
    }
}

fn existing_asks(ctx: &IntentReviewContext) -> BTreeMap<String, u64> {
    let mut map = BTreeMap::new();
    for (key, value) in &ctx.asks_remaining {
        if let Some(code) = crate::enums::normalize_gap_code(key)
            && check_is_normal_budget_code(code)
        {
            map.insert(code.to_string(), *value);
        }
    }
    map
}

fn asks_with_gaps(ctx: &IntentReviewContext, gaps: &[IntentGapInput]) -> BTreeMap<String, u64> {
    let mut map = existing_asks(ctx);
    for gap in gaps {
        if let Some(code) = gap.code
            && check_is_normal_budget_code(code)
        {
            let key = code.to_string();
            if !map.iter().any(|(k, _)| *k == key) {
                map.insert(key, ctx.ask_budget);
            }
        }
    }
    map
}

fn assumptions_complete(list: &[AssumptionInput]) -> bool {
    !list.is_empty()
        && list
            .iter()
            .all(|a| !a.basis.trim().is_empty() && !a.impact_if_wrong.trim().is_empty())
}

fn adjudication_complete(list: &Option<AdjudicationInput>) -> bool {
    match list {
        Some(a) => {
            !a.issue.trim().is_empty()
                && !a.recommendation.trim().is_empty()
                && a.options.iter().all(|o| !o.trim().is_empty())
        }
        None => false,
    }
}

fn refined_nonblank(input: &IntentReviewInput) -> bool {
    !input.refined_requirement.trim().is_empty()
}

/// 规则 5/6/9（显式约束引用、任务 acceptance 非空、preserved_verbatim 引用与逐字非空白），
/// 旧口径与 dialogue_mode 双模式共用同一份结构校验。
fn structure_569_failure(
    input: &IntentReviewInput,
    asks: &BTreeMap<String, u64>,
    rules: &mut Vec<String>,
    effective: IntentMode,
) -> Option<IntentReviewOutcome> {
    rules.push("5".to_string());
    if !input.explicit_constraints.is_empty() {
        let mut orphans: Vec<String> = Vec::new();
        for constraint in &input.explicit_constraints {
            let referenced = input
                .tasks
                .iter()
                .any(|t| t.constraints.contains(&constraint.id));
            if !referenced {
                orphans.push(format!("{} 未被任何任务引用", constraint.id));
            }
        }
        if !orphans.is_empty() {
            return Some(reject(
                Gate::Ask,
                orphans.join("；"),
                asks.clone(),
                rules.clone(),
                Some(effective),
            ));
        }
    }
    rules.push("6".to_string());
    for task in &input.tasks {
        let ok_acceptance =
            !task.acceptance.is_empty() && task.acceptance.iter().all(|a| !a.trim().is_empty());
        if !ok_acceptance {
            return Some(reject(
                Gate::Ask,
                format!("任务 {} 的 acceptance 必须是非空字符串数组", task.id),
                asks.clone(),
                rules.clone(),
                Some(effective),
            ));
        }
    }
    rules.push("9".to_string());
    for preserved in &input.preserved_verbatim {
        let exists = input
            .explicit_constraints
            .iter()
            .any(|c| c.id == preserved.constraint_id);
        if !exists {
            return Some(reject(
                Gate::Ask,
                format!(
                    "preserved_verbatim 引用了不存在的约束：{}",
                    preserved.constraint_id
                ),
                asks.clone(),
                rules.clone(),
                Some(effective),
            ));
        }
    }
    for preserved in &input.preserved_verbatim {
        if preserved.verbatim.trim().is_empty() {
            rules.push("9-nonblank".to_string());
            return Some(reject(
                Gate::Ask,
                "preserved_verbatim.verbatim 必须为非空白字符串".to_string(),
                asks.clone(),
                rules.clone(),
                Some(effective),
            ));
        }
    }
    None
}

fn preserved_continue_failure(
    input: &IntentReviewInput,
    asks: &BTreeMap<String, u64>,
    rules: &[String],
    effective: IntentMode,
) -> Option<IntentReviewOutcome> {
    if !input.explicit_constraints.is_empty() && input.preserved_verbatim.is_empty() {
        Some(reject(
            Gate::Ask,
            "继续执行必须给出逐字保留片段（preserved_verbatim[] 不能为空）".to_string(),
            asks.clone(),
            rules.to_vec(),
            Some(effective),
        ))
    } else {
        None
    }
}

fn reject(
    gate: Gate,
    reason: String,
    asks: BTreeMap<String, u64>,
    rules: Vec<String>,
    effective: Option<IntentMode>,
) -> IntentReviewOutcome {
    IntentReviewOutcome {
        ok: false,
        gate,
        rejected_reason: Some(reason),
        asks_remaining: asks,
        must_ask_before: Vec::new(),
        rules_checked: rules,
        effective_mode: effective,
        apply_scope: None,
        apply_mode: None,
        off_short_circuit: false,
    }
}

fn allow(
    gate: Gate,
    asks: BTreeMap<String, u64>,
    rules: Vec<String>,
    effective: IntentMode,
    mode_apply: Option<(ScopeKind, IntentMode)>,
) -> IntentReviewOutcome {
    IntentReviewOutcome {
        ok: true,
        gate,
        rejected_reason: None,
        asks_remaining: asks,
        must_ask_before: Vec::new(),
        rules_checked: rules,
        effective_mode: Some(effective),
        apply_scope: mode_apply.map(|m| m.0),
        apply_mode: mode_apply.map(|m| m.1),
        off_short_circuit: false,
    }
}

fn exhaust_reason(code: GapCode, budget: u64) -> String {
    format!("{code} 该缺口已问满 {budget} 次，只剩 stop 或请用户明确要求勿问")
}

fn consume_codes(asks: &mut BTreeMap<String, u64>, codes: &[GapCode]) {
    for code in codes {
        let key = code.to_string();
        if let Some(v) = asks.get_mut(&key) {
            *v = v.saturating_sub(1);
        }
    }
}

fn remaining_of(asks: &BTreeMap<String, u64>, code: GapCode, budget: u64) -> u64 {
    asks.get(&code.to_string()).copied().unwrap_or(budget)
}

/// Evaluate the ordered ICG contract: off short-circuit → field + mode-param checks → rule 1 →
/// rules 3/4 → rules 5/6/9 → stop → complete → material_gap truth table (three-code, normal
/// budget codes G-TARGET/G-SCOPE, and pure G-CONFIRM confirmation channel).
pub fn check_intent_review(
    input: &IntentReviewInput,
    ctx: &IntentReviewContext,
) -> IntentReviewOutcome {
    let mut rules: Vec<String> = Vec::new();

    if ctx.config_intent_gate == IntentGateConfig::Off {
        return IntentReviewOutcome {
            ok: true,
            gate: Gate::Off,
            rejected_reason: None,
            asks_remaining: existing_asks(ctx),
            must_ask_before: Vec::new(),
            rules_checked: vec!["0-off".to_string()],
            effective_mode: None,
            apply_scope: None,
            apply_mode: None,
            off_short_circuit: true,
        };
    }

    let mut asks = asks_with_gaps(ctx, &input.gaps);
    rules.push("field".to_string());
    if let Some(err) = &input.parse_error {
        return reject(Gate::Ask, format!("字段非法：{err}"), asks, rules, None);
    }
    let (Some(classification), Some(decision)) = (input.classification, input.decision) else {
        return reject(
            Gate::Ask,
            "classification/decision 非法：classification 必须是 complete|material_gap|error|conflict|overreach，decision 必须是 ask|continue|stop".to_string(),
            asks,
            rules,
            None,
        );
    };

    rules.push("mode-param".to_string());
    if input.scope.is_some() && input.mode_action.is_none() {
        return reject(
            Gate::Ask,
            "仅设置 scope 不会切换模式，请同时给 mode_action 与 source_quote".to_string(),
            asks,
            rules,
            None,
        );
    }
    if input.mode_action.is_some() {
        let quote_ok = input
            .source_quote
            .as_deref()
            .map(|s| !s.trim().is_empty() && s.encode_utf16().count() <= 500)
            .unwrap_or(false);
        if !quote_ok {
            return reject(
                Gate::Ask,
                "mode_action 需要非空 source_quote（≤500 字）".to_string(),
                asks,
                rules,
                None,
            );
        }
    }

    let effective = normalize_effective_mode(ctx.config_intent_gate, ctx.session_mode);
    let mode_apply = input
        .mode_action
        .map(|m| (input.scope.unwrap_or(ctx.scope_default), m));

    if let Some(dialogue_mode) = input.dialogue_mode {
        return check_dialogue_review(
            input,
            ctx,
            classification,
            decision,
            dialogue_mode,
            effective,
            asks,
            rules,
            mode_apply,
        );
    }

    // Rule 1: error/conflict/overreach may only stop.
    rules.push("1".to_string());
    if matches!(
        classification,
        Classification::Error
            | Classification::Conflict
            | Classification::Overreach
            | Classification::QualityRisk
    ) {
        match decision {
            Decision::Continue => {
                let reason = if classification == Classification::QualityRisk {
                    "quality_risk 类只能 stop（不得 continue）".to_string()
                } else {
                    "error 类不得 continue".to_string()
                };
                return reject(Gate::HardStop, reason, asks, rules, Some(effective));
            }
            Decision::Ask => {
                let reason = if classification == Classification::QualityRisk {
                    "quality_risk 类只能 stop".to_string()
                } else {
                    "error/conflict/overreach 类只能 stop".to_string()
                };
                return reject(Gate::HardStop, reason, asks, rules, Some(effective));
            }
            Decision::Stop => {}
        }
    }

    // Rules 3/4: gap shape per classification.
    match classification {
        Classification::MaterialGap => {
            rules.push("3".to_string());
            if input.gaps.is_empty() {
                return reject(
                    Gate::Ask,
                    "material_gap 必须提供非空 gaps[]，code 必须在 G- 闭集（G-TARGET/G-SCOPE/G-CONFIRM/G-IRREV/G-CONFLICT/G-PERM）内".to_string(),
                    asks,
                    rules,
                    Some(effective),
                );
            }
            if input.gaps.iter().any(|g| g.code.is_none()) {
                let bad: Vec<String> = input
                    .gaps
                    .iter()
                    .filter(|g| g.code.is_none())
                    .map(|g| {
                        if g.raw_code.is_empty() {
                            "<缺失>".to_string()
                        } else {
                            g.raw_code.clone()
                        }
                    })
                    .collect();
                return reject(
                    Gate::Ask,
                    format!(
                        "material_gap 的 gaps[] code 非法（{}）：code 必须在 G- 闭集（G-TARGET/G-SCOPE/G-CONFIRM/G-IRREV/G-CONFLICT/G-PERM）内",
                        bad.join(",")
                    ),
                    asks,
                    rules,
                    Some(effective),
                );
            }
        }
        Classification::Complete => {
            rules.push("4".to_string());
            if !input.gaps.is_empty() {
                return reject(
                    Gate::Ask,
                    "complete 的 gaps[] 必须为空（不能携带缺口）".to_string(),
                    asks,
                    rules,
                    Some(effective),
                );
            }
        }
        _ => {}
    }

    if let Some(out) = structure_569_failure(input, &asks, &mut rules, effective) {
        return out;
    }

    // Step 4: stop is allowed for complete / material_gap (and error-class stop) after structure.
    if decision == Decision::Stop {
        rules.push("4-stop".to_string());
        return allow(Gate::HardStop, asks, rules, effective, mode_apply);
    }

    if classification == Classification::Complete {
        match decision {
            Decision::Continue => {
                rules.push("7a".to_string());
                if !input.assumptions.is_empty() && !assumptions_complete(&input.assumptions) {
                    return reject(
                        Gate::Ask,
                        "assumptions 字段不完整：每条必须有非空 basis 与 impact_if_wrong"
                            .to_string(),
                        asks,
                        rules,
                        Some(effective),
                    );
                }
                rules.push("8".to_string());
                if !input.explicit_constraints.is_empty() && input.preserved_verbatim.is_empty() {
                    return reject(
                        Gate::Ask,
                        "继续执行必须给出逐字保留片段（preserved_verbatim[] 不能为空）".to_string(),
                        asks,
                        rules,
                        Some(effective),
                    );
                }
                return allow(Gate::Complete, asks, rules, effective, mode_apply);
            }
            Decision::Ask => {
                rules.push("12".to_string());
                return reject(
                    Gate::Ask,
                    "无缺口时 ask 无意义；complete 只能是 continue 或 stop".to_string(),
                    asks,
                    rules,
                    Some(effective),
                );
            }
            Decision::Stop => {}
        }
    }

    // MaterialGap truth table: three-codes, normal budget codes, G-CONFIRM are disjoint groups.
    let mut normal_codes: Vec<GapCode> = Vec::new();
    let mut three_present = false;
    for gap in &input.gaps {
        if let Some(code) = gap.code {
            if check_is_three_code(code) {
                three_present = true;
            } else if check_is_normal_budget_code(code) && !normal_codes.contains(&code) {
                normal_codes.push(code);
            }
        }
    }

    match decision {
        Decision::Continue => {
            if three_present {
                rules.push("1a".to_string());
                return reject(
                    Gate::Ask,
                    "不可逆/冲突/越权缺口不得 continue".to_string(),
                    asks,
                    rules,
                    Some(effective),
                );
            }
            if normal_codes.is_empty() {
                // Pure G-CONFIRM (material_gap guarantees non-empty valid gaps here).
                rules.push("gconfirm-continue".to_string());
                return match effective {
                    IntentMode::SelfFill => {
                        rules.push("7a".to_string());
                        if !input.assumptions.is_empty()
                            && !assumptions_complete(&input.assumptions)
                        {
                            return reject(
                                Gate::Ask,
                                "assumptions 字段不完整：每条必须有非空 basis 与 impact_if_wrong"
                                    .to_string(),
                                asks,
                                rules,
                                Some(effective),
                            );
                        }
                        rules.push("7b".to_string());
                        if !assumptions_complete(&input.assumptions) {
                            return reject(
                                Gate::Ask,
                                "self_fill 继续必须列出假设：assumptions[] 为空或字段不全"
                                    .to_string(),
                                asks,
                                rules,
                                Some(effective),
                            );
                        }
                        rules.push("8".to_string());
                        if let Some(out) =
                            preserved_continue_failure(input, &asks, &rules, effective)
                        {
                            return out;
                        }
                        allow(Gate::SelfFillContinue, asks, rules, effective, mode_apply)
                    }
                    IntentMode::Ask => {
                        rules.push("gconfirm-ask-continue".to_string());
                        let mut out = reject(
                            Gate::Ask,
                            "ask 模式下 G-CONFIRM 补全版需先请用户确认：请用 decision=ask 询问用户是否其真实要求，或在用户明确要求后切 self_fill".to_string(),
                            asks,
                            rules,
                            Some(effective),
                        );
                        out.must_ask_before = vec!["G-CONFIRM".to_string()];
                        out
                    }
                };
            }
            if normal_codes.len() >= 2 {
                rules.push("10-18".to_string());
                match effective {
                    IntentMode::Ask => {
                        let codes: Vec<String> =
                            normal_codes.iter().map(|c| c.to_string()).collect();
                        let mut out = reject(
                            Gate::Ask,
                            format!(
                                "ask 模式下 material_gap+continue 一律拒绝；must_ask_before={}",
                                codes.join(",")
                            ),
                            asks,
                            rules,
                            Some(effective),
                        );
                        out.must_ask_before = codes;
                        return out;
                    }
                    IntentMode::SelfFill => {
                        rules.push("7a".to_string());
                        if !input.assumptions.is_empty()
                            && !assumptions_complete(&input.assumptions)
                        {
                            return reject(
                                Gate::Ask,
                                "assumptions 字段不完整：每条必须有非空 basis 与 impact_if_wrong"
                                    .to_string(),
                                asks,
                                rules,
                                Some(effective),
                            );
                        }
                        rules.push("7b".to_string());
                        if !assumptions_complete(&input.assumptions) {
                            return reject(
                                Gate::Ask,
                                "self_fill 继续必须列出假设：assumptions[] 为空或字段不全"
                                    .to_string(),
                                asks,
                                rules,
                                Some(effective),
                            );
                        }
                        rules.push("8".to_string());
                        if let Some(out) =
                            preserved_continue_failure(input, &asks, &rules, effective)
                        {
                            return out;
                        }
                        return allow(Gate::SelfFillContinue, asks, rules, effective, mode_apply);
                    }
                }
            }
            // Single normal gap code.
            let code = normal_codes[0];
            match effective {
                IntentMode::Ask => {
                    rules.push("10-6".to_string());
                    let remaining = remaining_of(&asks, code, ctx.ask_budget);
                    if remaining > 0 {
                        let mut out = reject(
                            Gate::Ask,
                            format!("ask 模式：{code} 必须先问一次（decision=continue 被拒）"),
                            asks,
                            rules,
                            Some(effective),
                        );
                        out.must_ask_before = vec![code.to_string()];
                        return out;
                    }
                    return reject(
                        Gate::Ask,
                        exhaust_reason(code, ctx.ask_budget),
                        asks,
                        rules,
                        Some(effective),
                    );
                }
                IntentMode::SelfFill => {
                    rules.push("10-11".to_string());
                    rules.push("7a".to_string());
                    if !input.assumptions.is_empty() && !assumptions_complete(&input.assumptions) {
                        return reject(
                            Gate::Ask,
                            "assumptions 字段不完整：每条必须有非空 basis 与 impact_if_wrong"
                                .to_string(),
                            asks,
                            rules,
                            Some(effective),
                        );
                    }
                    rules.push("7b".to_string());
                    if !assumptions_complete(&input.assumptions) {
                        return reject(
                            Gate::Ask,
                            "self_fill 继续必须列出假设：assumptions[] 为空或字段不全".to_string(),
                            asks,
                            rules,
                            Some(effective),
                        );
                    }
                    rules.push("8".to_string());
                    if let Some(out) = preserved_continue_failure(input, &asks, &rules, effective) {
                        return out;
                    }
                    return allow(Gate::SelfFillContinue, asks, rules, effective, mode_apply);
                }
            }
        }
        Decision::Ask => {
            if three_present {
                rules.push("10-3".to_string());
                if normal_codes.is_empty() {
                    return allow(Gate::Ask, asks, rules, effective, mode_apply);
                }
                let exhausted: Vec<String> = normal_codes
                    .iter()
                    .filter(|c| remaining_of(&asks, **c, ctx.ask_budget) == 0)
                    .map(|c| exhaust_reason(*c, ctx.ask_budget))
                    .collect();
                if !exhausted.is_empty() {
                    return reject(
                        Gate::Ask,
                        exhausted.join("；"),
                        asks,
                        rules,
                        Some(effective),
                    );
                }
                consume_codes(&mut asks, &normal_codes);
                return allow(Gate::Ask, asks, rules, effective, mode_apply);
            }
            if normal_codes.is_empty() {
                rules.push("gconfirm-ask".to_string());
                return allow(Gate::Ask, asks, rules, effective, mode_apply);
            }
            if normal_codes.len() >= 2 {
                rules.push("10-18".to_string());
                let exhausted: Vec<String> = normal_codes
                    .iter()
                    .filter(|c| remaining_of(&asks, **c, ctx.ask_budget) == 0)
                    .map(|c| exhaust_reason(*c, ctx.ask_budget))
                    .collect();
                if !exhausted.is_empty() {
                    return reject(
                        Gate::Ask,
                        exhausted.join("；"),
                        asks,
                        rules,
                        Some(effective),
                    );
                }
                consume_codes(&mut asks, &normal_codes);
                return allow(Gate::Ask, asks, rules, effective, mode_apply);
            }
            let code = normal_codes[0];
            rules.push("10-8".to_string());
            let remaining = remaining_of(&asks, code, ctx.ask_budget);
            if remaining == 0 {
                rules.push("10-9".to_string());
                return reject(
                    Gate::Ask,
                    exhaust_reason(code, ctx.ask_budget),
                    asks,
                    rules,
                    Some(effective),
                );
            }
            consume_codes(&mut asks, &[code]);
            return allow(Gate::Ask, asks, rules, effective, mode_apply);
        }
        Decision::Stop => {}
    }

    reject(
        Gate::Ask,
        "内部判定未覆盖的组合".to_string(),
        asks,
        rules,
        Some(effective),
    )
}

/// 对话模式 A/B 真值表（dialog_mode 显式申报时启用；省略时走上面的旧口径）。
#[allow(clippy::too_many_arguments)]
fn check_dialogue_review(
    input: &IntentReviewInput,
    ctx: &IntentReviewContext,
    classification: Classification,
    decision: Decision,
    dialogue_mode: DialogueMode,
    effective: IntentMode,
    mut asks: BTreeMap<String, u64>,
    mut rules: Vec<String>,
    mode_apply: Option<(ScopeKind, IntentMode)>,
) -> IntentReviewOutcome {
    match dialogue_mode {
        DialogueMode::A => {
            rules.push("dialogue-A".to_string());
            if classification != Classification::Complete
                || decision != Decision::Continue
                || !input.gaps.is_empty()
            {
                return reject(
                    Gate::Ask,
                    "模式A（纯问答）只允许 classification=complete、decision=continue、gaps=[]：直接解释后等待用户下一步；若含执行意图请改按模式B申报".to_string(),
                    asks,
                    rules,
                    Some(effective),
                );
            }
            if !input.assumptions.is_empty() && !assumptions_complete(&input.assumptions) {
                return reject(
                    Gate::Ask,
                    "assumptions 字段不完整：每条必须有非空 basis 与 impact_if_wrong".to_string(),
                    asks,
                    rules,
                    Some(effective),
                );
            }
            if let Some(out) = preserved_continue_failure(input, &asks, &rules, effective) {
                return out;
            }
            allow(Gate::Complete, asks, rules, effective, mode_apply)
        }
        DialogueMode::B => {
            rules.push("dialogue-B".to_string());
            if matches!(
                classification,
                Classification::Error
                    | Classification::Conflict
                    | Classification::Overreach
                    | Classification::QualityRisk
            ) {
                match decision {
                    Decision::Continue => {
                        return reject(
                            Gate::HardStop,
                            "error/conflict/overreach/quality_risk 类不得 continue".to_string(),
                            asks,
                            rules,
                            Some(effective),
                        );
                    }
                    Decision::Ask => {
                        return reject(
                            Gate::HardStop,
                            "error/conflict/overreach/quality_risk 类只能 stop".to_string(),
                            asks,
                            rules,
                            Some(effective),
                        );
                    }
                    Decision::Stop => {}
                }
            }
            match classification {
                Classification::MaterialGap => {
                    rules.push("3".to_string());
                    if input.gaps.is_empty() {
                        return reject(
                            Gate::Ask,
                            "material_gap 必须提供非空 gaps[]，code 必须在 G- 闭集（G-TARGET/G-SCOPE/G-CONFIRM/G-IRREV/G-CONFLICT/G-PERM）内".to_string(),
                            asks,
                            rules,
                            Some(effective),
                        );
                    }
                    if input.gaps.iter().any(|g| g.code.is_none()) {
                        let bad: Vec<String> = input
                            .gaps
                            .iter()
                            .filter(|g| g.code.is_none())
                            .map(|g| {
                                if g.raw_code.is_empty() {
                                    "<缺失>".to_string()
                                } else {
                                    g.raw_code.clone()
                                }
                            })
                            .collect();
                        return reject(
                            Gate::Ask,
                            format!(
                                "material_gap 的 gaps[] code 非法（{}）：code 必须在 G- 闭集（G-TARGET/G-SCOPE/G-CONFIRM/G-IRREV/G-CONFLICT/G-PERM）内",
                                bad.join(",")
                            ),
                            asks,
                            rules,
                            Some(effective),
                        );
                    }
                }
                Classification::Complete => {
                    rules.push("4".to_string());
                    if !input.gaps.is_empty() {
                        return reject(
                            Gate::Ask,
                            "complete 的 gaps[] 必须为空（不能携带缺口）".to_string(),
                            asks,
                            rules,
                            Some(effective),
                        );
                    }
                }
                _ => {}
            }
            if let Some(out) = structure_569_failure(input, &asks, &mut rules, effective) {
                return out;
            }
            if decision == Decision::Stop {
                rules.push("b-stop".to_string());
                if !adjudication_complete(&input.adjudication) {
                    return reject(
                        Gate::Ask,
                        "模式B 的 decision=stop 必须提供 adjudication（issue 与 recommendation 非空，options 若有则每项非空白）：停下时向用户说明问题并给出意见/选项供其裁决".to_string(),
                        asks,
                        rules,
                        Some(effective),
                    );
                }
                return allow(Gate::HardStop, asks, rules, effective, mode_apply);
            }
            if classification == Classification::Complete {
                match decision {
                    Decision::Continue => {
                        rules.push("b-continue".to_string());
                        if !input.assumptions.is_empty()
                            && !assumptions_complete(&input.assumptions)
                        {
                            return reject(
                                Gate::Ask,
                                "assumptions 字段不完整：每条必须有非空 basis 与 impact_if_wrong"
                                    .to_string(),
                                asks,
                                rules,
                                Some(effective),
                            );
                        }
                        if !refined_nonblank(input) {
                            return reject(
                                Gate::Ask,
                                "模式B 的 decision=continue 必须提供非空 refined_requirement（补全后的完整要求/优质完成形态）".to_string(),
                                asks,
                                rules,
                                Some(effective),
                            );
                        }
                        if let Some(out) =
                            preserved_continue_failure(input, &asks, &rules, effective)
                        {
                            return out;
                        }
                        return allow(Gate::Complete, asks, rules, effective, mode_apply);
                    }
                    Decision::Ask => {
                        return reject(
                            Gate::Ask,
                            "无缺口时 ask 无意义；complete 只能是 continue 或 stop".to_string(),
                            asks,
                            rules,
                            Some(effective),
                        );
                    }
                    Decision::Stop => {}
                }
            }
            // material_gap：decision=continue / ask（stop 已在前面的 adjudication 分支处理）
            let mut normal_codes: Vec<GapCode> = Vec::new();
            let mut three_present = false;
            let mut confirm_present = false;
            for gap in &input.gaps {
                if let Some(code) = gap.code {
                    if check_is_three_code(code) {
                        three_present = true;
                    } else if code == GapCode::Confirm {
                        confirm_present = true;
                    } else if check_is_normal_budget_code(code) && !normal_codes.contains(&code) {
                        normal_codes.push(code);
                    }
                }
            }
            if decision == Decision::Continue {
                if three_present {
                    return reject(
                        Gate::Ask,
                        "不可逆/冲突/越权缺口不得 continue".to_string(),
                        asks,
                        rules,
                        Some(effective),
                    );
                }
                if confirm_present {
                    return reject(
                        Gate::Ask,
                        "模式B 下 G-CONFIRM（补全待确认）不得 continue：需确认请用 decision=ask（不占预算）；无需确认请按 complete 申报补全结果".to_string(),
                        asks,
                        rules,
                        Some(effective),
                    );
                }
                rules.push("b-fill".to_string());
                if !input.assumptions.is_empty() && !assumptions_complete(&input.assumptions) {
                    return reject(
                        Gate::Ask,
                        "assumptions 字段不完整：每条必须有非空 basis 与 impact_if_wrong"
                            .to_string(),
                        asks,
                        rules,
                        Some(effective),
                    );
                }
                if !assumptions_complete(&input.assumptions) {
                    return reject(
                        Gate::Ask,
                        "模式B 补全继续必须列出假设：assumptions[] 为空或字段不全".to_string(),
                        asks,
                        rules,
                        Some(effective),
                    );
                }
                if !refined_nonblank(input) {
                    return reject(
                        Gate::Ask,
                        "模式B 的 decision=continue 必须提供非空 refined_requirement（补全后的完整要求/优质完成形态）".to_string(),
                        asks,
                        rules,
                        Some(effective),
                    );
                }
                if let Some(out) = preserved_continue_failure(input, &asks, &rules, effective) {
                    return out;
                }
                return allow(Gate::SelfFillContinue, asks, rules, effective, mode_apply);
            }
            // decision == Decision::Ask：按码预算规则与旧口径一致（G-CONFIRM 不占预算）
            if three_present {
                if normal_codes.is_empty() {
                    return allow(Gate::Ask, asks, rules, effective, mode_apply);
                }
                let exhausted: Vec<String> = normal_codes
                    .iter()
                    .filter(|c| remaining_of(&asks, **c, ctx.ask_budget) == 0)
                    .map(|c| exhaust_reason(*c, ctx.ask_budget))
                    .collect();
                if !exhausted.is_empty() {
                    return reject(
                        Gate::Ask,
                        exhausted.join("；"),
                        asks,
                        rules,
                        Some(effective),
                    );
                }
                consume_codes(&mut asks, &normal_codes);
                return allow(Gate::Ask, asks, rules, effective, mode_apply);
            }
            if normal_codes.is_empty() {
                return allow(Gate::Ask, asks, rules, effective, mode_apply);
            }
            if normal_codes.len() >= 2 {
                let exhausted: Vec<String> = normal_codes
                    .iter()
                    .filter(|c| remaining_of(&asks, **c, ctx.ask_budget) == 0)
                    .map(|c| exhaust_reason(*c, ctx.ask_budget))
                    .collect();
                if !exhausted.is_empty() {
                    return reject(
                        Gate::Ask,
                        exhausted.join("；"),
                        asks,
                        rules,
                        Some(effective),
                    );
                }
                consume_codes(&mut asks, &normal_codes);
                return allow(Gate::Ask, asks, rules, effective, mode_apply);
            }
            let code = normal_codes[0];
            let remaining = remaining_of(&asks, code, ctx.ask_budget);
            if remaining == 0 {
                return reject(
                    Gate::Ask,
                    exhaust_reason(code, ctx.ask_budget),
                    asks,
                    rules,
                    Some(effective),
                );
            }
            consume_codes(&mut asks, &[code]);
            allow(Gate::Ask, asks, rules, effective, mode_apply)
        }
    }
}
