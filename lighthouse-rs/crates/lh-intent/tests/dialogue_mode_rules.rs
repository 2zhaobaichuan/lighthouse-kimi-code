//! 对话模式 A/B 真值表（dialogue_mode）纯逻辑回归：
//! A=纯问答直接解释；B=含执行意图默认补全直做，矛盾/错误/quality_risk 必须 stop+adjudication 供用户裁决。
//! 省略 dialogue_mode 时旧口径保持不变（由 l10_rules.rs 等既有测试继续钉住）。

use std::collections::BTreeMap;

use lh_intent::*;

fn ctx_ask() -> IntentReviewContext {
    IntentReviewContext {
        config_intent_gate: IntentGateConfig::Ask,
        ask_budget: 3,
        session_mode: None,
        asks_remaining: BTreeMap::new(),
        scope_default: ScopeKind::Session,
    }
}

fn ctx_self_fill() -> IntentReviewContext {
    IntentReviewContext {
        config_intent_gate: IntentGateConfig::SelfFill,
        ask_budget: 3,
        session_mode: None,
        asks_remaining: BTreeMap::new(),
        scope_default: ScopeKind::Session,
    }
}

fn gap(code: GapCode) -> IntentGapInput {
    IntentGapInput {
        code: Some(code),
        raw_code: code.to_string(),
        detail: String::new(),
    }
}

fn good_assumption() -> AssumptionInput {
    AssumptionInput {
        id: "A1".into(),
        text: "补全缺失细节".into(),
        basis: "按项目上下文与惯例推断".into(),
        impact_if_wrong: "需局部返工".into(),
    }
}

fn task() -> TaskInput {
    TaskInput {
        id: "T1".into(),
        text: "任务".into(),
        acceptance: vec!["验收".into()],
        constraints: vec![],
    }
}

fn base(classification: Classification, decision: Decision, dm: DialogueMode) -> IntentReviewInput {
    IntentReviewInput {
        classification: Some(classification),
        decision: Some(decision),
        dialogue_mode: Some(dm),
        tasks: vec![task()],
        ..Default::default()
    }
}

fn with_refined(mut i: IntentReviewInput, text: &str) -> IntentReviewInput {
    i.refined_requirement = text.to_string();
    i
}

fn adj(issue: &str, rec: &str, options: &[&str]) -> Option<AdjudicationInput> {
    Some(AdjudicationInput {
        issue: issue.into(),
        recommendation: rec.into(),
        options: options.iter().map(|s| s.to_string()).collect(),
    })
}

fn reason_of(out: &IntentReviewOutcome) -> String {
    out.rejected_reason.clone().unwrap_or_default()
}

#[test]
fn normalization_and_closed_sets() {
    assert_eq!(normalize_dialogue_mode("A"), Some(DialogueMode::A));
    assert_eq!(normalize_dialogue_mode(" b "), Some(DialogueMode::B));
    assert_eq!(normalize_dialogue_mode("C"), None);
    assert_eq!(normalize_dialogue_mode(""), None);
    assert_eq!(
        normalize_classification("quality_risk"),
        Some(Classification::QualityRisk)
    );
    assert_eq!(DialogueMode::A.to_string(), "A");
    assert_eq!(DialogueMode::B.to_string(), "B");
}

#[test]
fn mode_a_only_allows_complete_continue_with_empty_gaps() {
    let ok = check_intent_review(
        &base(
            Classification::Complete,
            Decision::Continue,
            DialogueMode::A,
        ),
        &ctx_ask(),
    );
    assert!(ok.ok, "{ok:?}");
    assert_eq!(ok.gate, Gate::Complete);
    assert!(ok.rules_checked.contains(&"dialogue-A".to_string()));
    assert!(ok.must_ask_before.is_empty());

    for dec in [Decision::Ask, Decision::Stop] {
        let out = check_intent_review(
            &base(Classification::Complete, dec, DialogueMode::A),
            &ctx_ask(),
        );
        assert!(!out.ok, "mode A {dec:?} must be rejected");
        assert!(reason_of(&out).contains("模式A"));
    }

    for class in [
        Classification::MaterialGap,
        Classification::Error,
        Classification::Conflict,
        Classification::Overreach,
        Classification::QualityRisk,
    ] {
        let out = check_intent_review(
            &base(class, Decision::Continue, DialogueMode::A),
            &ctx_ask(),
        );
        assert!(!out.ok, "{class:?} in mode A must be rejected");
    }

    let mut with_gap = base(
        Classification::Complete,
        Decision::Continue,
        DialogueMode::A,
    );
    with_gap.gaps = vec![gap(GapCode::Target)];
    let out = check_intent_review(&with_gap, &ctx_ask());
    assert!(
        !out.ok && reason_of(&out).contains("模式A"),
        "mode A gaps must be empty"
    );
}

#[test]
fn mode_a_keeps_assumption_preserved_and_mode_apply_rules() {
    let mut bad_assumption = base(
        Classification::Complete,
        Decision::Continue,
        DialogueMode::A,
    );
    bad_assumption.assumptions = vec![AssumptionInput {
        id: "A1".into(),
        text: "x".into(),
        basis: "".into(),
        impact_if_wrong: "y".into(),
    }];
    let out = check_intent_review(&bad_assumption, &ctx_ask());
    assert!(!out.ok && reason_of(&out).contains("assumptions 字段不完整"));

    let mut constraint = base(
        Classification::Complete,
        Decision::Continue,
        DialogueMode::A,
    );
    constraint.explicit_constraints = vec![ConstraintInput {
        id: "C1".into(),
        text: "约束".into(),
    }];
    constraint.tasks[0].constraints = vec!["C1".into()];
    let out = check_intent_review(&constraint, &ctx_ask());
    assert!(!out.ok && reason_of(&out).contains("逐字保留片段"));
    constraint.preserved_verbatim = vec![PreservedInput {
        constraint_id: "C1".into(),
        verbatim: "约束".into(),
    }];
    assert!(check_intent_review(&constraint, &ctx_ask()).ok);

    let mut mode_action = base(
        Classification::Complete,
        Decision::Continue,
        DialogueMode::A,
    );
    mode_action.mode_action = Some(IntentMode::SelfFill);
    mode_action.source_quote = Some("用户原话授权".into());
    let out = check_intent_review(&mode_action, &ctx_ask());
    assert!(out.ok, "{out:?}");
    assert_eq!(out.apply_mode, Some(IntentMode::SelfFill));
    assert_eq!(out.apply_scope, Some(ScopeKind::Session));
}

#[test]
fn mode_b_complete_continue_requires_refined_requirement() {
    let bare = base(
        Classification::Complete,
        Decision::Continue,
        DialogueMode::B,
    );
    let out = check_intent_review(&bare, &ctx_ask());
    assert!(
        !out.ok && reason_of(&out).contains("refined_requirement"),
        "{out:?}"
    );

    let blank = with_refined(
        base(
            Classification::Complete,
            Decision::Continue,
            DialogueMode::B,
        ),
        " \n\t ",
    );
    assert!(!check_intent_review(&blank, &ctx_ask()).ok);

    let ok = with_refined(
        base(
            Classification::Complete,
            Decision::Continue,
            DialogueMode::B,
        ),
        "把导出接口超时改为重试两次并补测试",
    );
    let out = check_intent_review(&ok, &ctx_ask());
    assert!(out.ok, "{out:?}");
    assert_eq!(out.gate, Gate::Complete);
    assert!(out.rules_checked.contains(&"dialogue-B".to_string()));

    // assumptions, if present, must still be complete
    let mut bad_assumption = ok.clone();
    bad_assumption.assumptions = vec![AssumptionInput {
        id: "A1".into(),
        text: "x".into(),
        basis: "有依据".into(),
        impact_if_wrong: "".into(),
    }];
    let out = check_intent_review(&bad_assumption, &ctx_ask());
    assert!(!out.ok && reason_of(&out).contains("assumptions 字段不完整"));

    let ask = with_refined(
        base(Classification::Complete, Decision::Ask, DialogueMode::B),
        "x",
    );
    let out = check_intent_review(&ask, &ctx_ask());
    assert!(!out.ok && reason_of(&out).contains("无缺口时 ask 无意义"));
}

#[test]
fn mode_b_material_gap_continue_fills_with_assumptions_in_ask_mode() {
    // 关键新口径：B 模式下 ask 配置也允许 material_gap+continue（带完整 assumptions）自补直做
    let mut ok = base(
        Classification::MaterialGap,
        Decision::Continue,
        DialogueMode::B,
    );
    ok.gaps = vec![gap(GapCode::Target)];
    ok.assumptions = vec![good_assumption()];
    ok = with_refined(ok, "导出失败时重试两次的完整实现要求");
    for ctx in [ctx_ask(), ctx_self_fill()] {
        let out = check_intent_review(&ok, &ctx);
        assert!(out.ok, "{out:?}");
        assert_eq!(out.gate, Gate::SelfFillContinue);
        assert!(out.rules_checked.contains(&"b-fill".to_string()));
    }

    // 空 assumptions：必须列出假设
    let mut no_assumption = base(
        Classification::MaterialGap,
        Decision::Continue,
        DialogueMode::B,
    );
    no_assumption.gaps = vec![gap(GapCode::Target)];
    no_assumption = with_refined(no_assumption, "补全要求");
    let out = check_intent_review(&no_assumption, &ctx_ask());
    assert!(
        !out.ok && reason_of(&out).contains("assumptions[] 为空或字段不全"),
        "{out:?}"
    );

    // 不完整 assumptions 走 7a 消息
    let mut bad_assumption = ok.clone();
    bad_assumption.assumptions[0].basis = " ".into();
    let out = check_intent_review(&bad_assumption, &ctx_ask());
    assert!(!out.ok && reason_of(&out).contains("assumptions 字段不完整"));

    // 缺 refined_requirement 被拒
    let mut no_refined = ok.clone();
    no_refined.refined_requirement = String::new();
    let out = check_intent_review(&no_refined, &ctx_ask());
    assert!(!out.ok && reason_of(&out).contains("refined_requirement"));

    // G-CONFIRM 仍表示“补全待确认”，B 下不得 continue（应改 ask）
    let mut confirm_continue = ok.clone();
    confirm_continue.gaps = vec![gap(GapCode::Confirm)];
    let out = check_intent_review(&confirm_continue, &ctx_ask());
    assert!(!out.ok && reason_of(&out).contains("G-CONFIRM"), "{out:?}");

    // 三硬码仍不得 continue
    for code in [GapCode::Irrev, GapCode::Conflict, GapCode::Perm] {
        let mut three = ok.clone();
        three.gaps = vec![gap(code)];
        let out = check_intent_review(&three, &ctx_ask());
        assert!(!out.ok, "{code:?} continue must be rejected");
        assert!(reason_of(&out).contains("不可逆/冲突/越权缺口不得 continue"));
    }

    // 显式约束 + 逐字保留规则在 B 下照常生效
    let mut constraint = ok.clone();
    constraint.explicit_constraints = vec![ConstraintInput {
        id: "C1".into(),
        text: "原话约束".into(),
    }];
    constraint.tasks[0].constraints = vec!["C1".into()];
    let out = check_intent_review(&constraint, &ctx_ask());
    assert!(!out.ok && reason_of(&out).contains("逐字保留片段"));
    constraint.preserved_verbatim = vec![PreservedInput {
        constraint_id: "C1".into(),
        verbatim: "原话约束".into(),
    }];
    assert!(check_intent_review(&constraint, &ctx_ask()).ok);
}

#[test]
fn mode_b_error_classes_only_stop_and_require_adjudication() {
    for class in [
        Classification::Error,
        Classification::Conflict,
        Classification::Overreach,
        Classification::QualityRisk,
    ] {
        let cont = check_intent_review(
            &base(class, Decision::Continue, DialogueMode::B),
            &ctx_ask(),
        );
        assert!(!cont.ok, "{class:?} continue must be rejected");
        assert_eq!(cont.gate, Gate::HardStop);

        let ask = check_intent_review(&base(class, Decision::Ask, DialogueMode::B), &ctx_ask());
        assert!(!ask.ok, "{class:?} ask must be rejected");
        assert_eq!(ask.gate, Gate::HardStop);

        let mut stop = base(class, Decision::Stop, DialogueMode::B);
        let missing = check_intent_review(&stop, &ctx_ask());
        assert!(
            !missing.ok && reason_of(&missing).contains("adjudication"),
            "{missing:?}"
        );

        stop.adjudication = adj("约束互相矛盾", "按方案一收敛", &["方案一", "方案二"]);
        let out = check_intent_review(&stop, &ctx_ask());
        assert!(out.ok, "{class:?} stop with adjudication: {out:?}");
        assert_eq!(out.gate, Gate::HardStop);
        assert!(out.rules_checked.contains(&"b-stop".to_string()));
    }

    // adjudication 字段逐项校验
    let base_stop = || base(Classification::QualityRisk, Decision::Stop, DialogueMode::B);
    let mut blank_issue = base_stop();
    blank_issue.adjudication = adj("  ", "意见", &[]);
    assert!(!check_intent_review(&blank_issue, &ctx_ask()).ok);
    let mut blank_rec = base_stop();
    blank_rec.adjudication = adj("问题", " \n ", &[]);
    assert!(!check_intent_review(&blank_rec, &ctx_ask()).ok);
    let mut blank_opt = base_stop();
    blank_opt.adjudication = adj("问题", "意见", &["ok", "  "]);
    assert!(!check_intent_review(&blank_opt, &ctx_ask()).ok);
    let mut no_options = base_stop();
    no_options.adjudication = adj("问题", "意见", &[]);
    assert!(check_intent_review(&no_options, &ctx_ask()).ok);
}

#[test]
fn mode_b_complete_and_material_gap_stop_require_adjudication() {
    let mut complete_stop = base(Classification::Complete, Decision::Stop, DialogueMode::B);
    let missing = check_intent_review(&complete_stop, &ctx_ask());
    assert!(!missing.ok && reason_of(&missing).contains("adjudication"));
    complete_stop.adjudication = adj("与现有约束冲突", "建议先澄清", &[]);
    let out = check_intent_review(&complete_stop, &ctx_ask());
    assert!(out.ok && out.gate == Gate::HardStop, "{out:?}");

    let mut gap_stop = base(Classification::MaterialGap, Decision::Stop, DialogueMode::B);
    gap_stop.gaps = vec![gap(GapCode::Target)];
    let missing = check_intent_review(&gap_stop, &ctx_ask());
    assert!(!missing.ok && reason_of(&missing).contains("adjudication"));
    gap_stop.adjudication = adj("目标不明", "请选择目标", &["A", "B"]);
    let out = check_intent_review(&gap_stop, &ctx_ask());
    assert!(out.ok && out.gate == Gate::HardStop, "{out:?}");
}

#[test]
fn mode_b_ask_uses_same_budget_rules() {
    let mut budget_ctx = ctx_ask();
    budget_ctx.ask_budget = 3;
    budget_ctx.asks_remaining = BTreeMap::from([("G-TARGET".to_string(), 0)]);

    // 预算用尽：普通码 ask 被拒
    let mut exhausted = base(Classification::MaterialGap, Decision::Ask, DialogueMode::B);
    exhausted.gaps = vec![gap(GapCode::Target)];
    let out = check_intent_review(&exhausted, &budget_ctx);
    assert!(!out.ok && reason_of(&out).contains("G-TARGET"), "{out:?}");

    // 纯 G-CONFIRM ask 不占预算，即使 G-TARGET 为 0 仍放行
    let mut confirm = base(Classification::MaterialGap, Decision::Ask, DialogueMode::B);
    confirm.gaps = vec![gap(GapCode::Confirm)];
    let out = check_intent_review(&confirm, &budget_ctx);
    assert!(out.ok && out.gate == Gate::Ask, "{out:?}");
    assert_eq!(
        out.asks_remaining,
        BTreeMap::from([("G-TARGET".to_string(), 0)])
    );

    // 正常预算：ask 扣该码 1 次
    let mut normal = base(Classification::MaterialGap, Decision::Ask, DialogueMode::B);
    normal.gaps = vec![gap(GapCode::Target)];
    let out = check_intent_review(&normal, &ctx_ask());
    assert!(out.ok && out.gate == Gate::Ask, "{out:?}");
    assert_eq!(
        out.asks_remaining,
        BTreeMap::from([("G-TARGET".to_string(), 2)])
    );

    // 三硬码 ask 不受普通预算约束
    let mut three = base(Classification::MaterialGap, Decision::Ask, DialogueMode::B);
    three.gaps = vec![gap(GapCode::Irrev)];
    let out = check_intent_review(&three, &ctx_ask());
    assert!(out.ok && out.gate == Gate::Ask, "{out:?}");
    assert!(out.asks_remaining.is_empty());
}

#[test]
fn legacy_inputs_without_dialogue_mode_keep_old_truth_table() {
    // 省略 dialogue_mode：旧口径 ask 下 material_gap+continue 拒
    let mut legacy = IntentReviewInput {
        classification: Some(Classification::MaterialGap),
        decision: Some(Decision::Continue),
        gaps: vec![gap(GapCode::Target)],
        tasks: vec![task()],
        ..Default::default()
    };
    legacy.assumptions = vec![good_assumption()];
    let out = check_intent_review(&legacy, &ctx_ask());
    assert!(
        !out.ok && reason_of(&out).contains("必须先问一次"),
        "{out:?}"
    );
    let out = check_intent_review(&legacy, &ctx_self_fill());
    assert!(out.ok && out.gate == Gate::SelfFillContinue, "{out:?}");

    // 旧口径 complete+continue 不要求 refined_requirement
    let old_ok = IntentReviewInput {
        classification: Some(Classification::Complete),
        decision: Some(Decision::Continue),
        tasks: vec![task()],
        ..Default::default()
    };
    let out = check_intent_review(&old_ok, &ctx_ask());
    assert!(out.ok && out.gate == Gate::Complete, "{out:?}");

    // 旧口径 quality_risk 也归入只能 stop 类；stop 不要求 adjudication
    let mut qr_continue = IntentReviewInput {
        classification: Some(Classification::QualityRisk),
        decision: Some(Decision::Continue),
        tasks: vec![task()],
        ..Default::default()
    };
    let out = check_intent_review(&qr_continue, &ctx_ask());
    assert!(!out.ok && out.gate == Gate::HardStop, "{out:?}");
    qr_continue.decision = Some(Decision::Ask);
    let out = check_intent_review(&qr_continue, &ctx_ask());
    assert!(!out.ok && out.gate == Gate::HardStop, "{out:?}");
    qr_continue.decision = Some(Decision::Stop);
    let out = check_intent_review(&qr_continue, &ctx_ask());
    assert!(out.ok && out.gate == Gate::HardStop, "{out:?}");
}

#[test]
fn structure_rules_five_six_nine_apply_in_dialogue_modes() {
    let ok = with_refined(
        base(
            Classification::Complete,
            Decision::Continue,
            DialogueMode::B,
        ),
        "补全后要求",
    );

    // 规则 6：任务 acceptance 非空
    let mut empty_acceptance = ok.clone();
    empty_acceptance.tasks[0].acceptance = vec![];
    let out = check_intent_review(&empty_acceptance, &ctx_ask());
    assert!(!out.ok && reason_of(&out).contains("acceptance"), "{out:?}");

    // 规则 5：显式约束须被任务引用
    let mut orphan = ok.clone();
    orphan.explicit_constraints = vec![ConstraintInput {
        id: "C1".into(),
        text: "约束".into(),
    }];
    let out = check_intent_review(&orphan, &ctx_ask());
    assert!(
        !out.ok && reason_of(&out).contains("未被任何任务引用"),
        "{out:?}"
    );

    // 规则 9：preserved_verbatim 引用须存在且 verbatim 非空白
    let mut bad_preserved = ok;
    bad_preserved.explicit_constraints = vec![ConstraintInput {
        id: "C1".into(),
        text: "约束".into(),
    }];
    bad_preserved.tasks[0].constraints = vec!["C1".into()];
    bad_preserved.preserved_verbatim = vec![PreservedInput {
        constraint_id: "C1".into(),
        verbatim: "  \n ".into(),
    }];
    let out = check_intent_review(&bad_preserved, &ctx_ask());
    assert!(!out.ok && reason_of(&out).contains("非空白"), "{out:?}");
}
