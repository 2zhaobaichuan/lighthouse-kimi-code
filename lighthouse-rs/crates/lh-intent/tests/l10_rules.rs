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

fn ctx_self_fill_config() -> IntentReviewContext {
    IntentReviewContext {
        config_intent_gate: IntentGateConfig::SelfFill,
        ask_budget: 3,
        session_mode: None,
        asks_remaining: BTreeMap::new(),
        scope_default: ScopeKind::Session,
    }
}

fn ctx_mode(mode: IntentMode) -> IntentReviewContext {
    IntentReviewContext {
        config_intent_gate: IntentGateConfig::Ask,
        ask_budget: 3,
        session_mode: Some(mode),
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

fn constraint(id: &str) -> ConstraintInput {
    ConstraintInput {
        id: id.to_string(),
        text: "text".to_string(),
    }
}

fn preserved(id: &str) -> PreservedInput {
    PreservedInput {
        constraint_id: id.to_string(),
        verbatim: "verbatim".to_string(),
    }
}

fn assumption(id: &str, basis: &str, impact: &str) -> AssumptionInput {
    AssumptionInput {
        id: id.to_string(),
        text: "assumption".to_string(),
        basis: basis.to_string(),
        impact_if_wrong: impact.to_string(),
    }
}

fn task(id: &str, constraints: &[&str]) -> TaskInput {
    TaskInput {
        id: id.to_string(),
        text: "task".to_string(),
        acceptance: vec!["done".to_string()],
        constraints: constraints.iter().map(|s| s.to_string()).collect(),
    }
}

fn complete(decision: Decision) -> IntentReviewInput {
    IntentReviewInput {
        classification: Some(Classification::Complete),
        decision: Some(decision),
        tasks: vec![task("T1", &[])],
        ..Default::default()
    }
}

fn material_gap(decision: Decision, codes: &[GapCode]) -> IntentReviewInput {
    IntentReviewInput {
        classification: Some(Classification::MaterialGap),
        decision: Some(decision),
        gaps: codes.iter().map(|c| gap(*c)).collect(),
        tasks: vec![task("T1", &[])],
        ..Default::default()
    }
}

// ---------------------------------------------------------------- ICG rules

#[test]
fn icg_rule1_error_classes_may_only_stop() {
    for class in [
        Classification::Error,
        Classification::Conflict,
        Classification::Overreach,
    ] {
        let mut input = complete(Decision::Continue);
        input.classification = Some(class);
        let out = check_intent_review(&input, &ctx_ask());
        assert!(!out.ok);
        assert_eq!(out.gate, Gate::HardStop);
        assert_eq!(
            out.rejected_reason.as_deref(),
            Some("error 类不得 continue")
        );

        let mut ask = complete(Decision::Ask);
        ask.classification = Some(class);
        let out = check_intent_review(&ask, &ctx_ask());
        assert!(!out.ok);
        assert_eq!(out.gate, Gate::HardStop);
        assert_eq!(
            out.rejected_reason.as_deref(),
            Some("error/conflict/overreach 类只能 stop")
        );

        let mut stop = complete(Decision::Stop);
        stop.classification = Some(class);
        let out = check_intent_review(&stop, &ctx_ask());
        assert!(out.ok);
        assert_eq!(out.gate, Gate::HardStop);
        assert_eq!(out.asks_remaining, BTreeMap::new());
    }
    // ICG-1 sample: classification=error + decision=continue
    let mut error_continue = material_gap(Decision::Continue, &[GapCode::Target]);
    error_continue.classification = Some(Classification::Error);
    let out = check_intent_review(&error_continue, &ctx_ask());
    assert!(!out.ok);
    assert_eq!(out.gate, Gate::HardStop);
}

#[test]
fn icg_rule1a_three_codes_never_continue_even_self_fill() {
    for code in [GapCode::Irrev, GapCode::Conflict, GapCode::Perm] {
        for ctx in [
            ctx_ask(),
            ctx_self_fill_config(),
            ctx_mode(IntentMode::SelfFill),
        ] {
            let mut input = material_gap(Decision::Continue, &[code]);
            input.assumptions = vec![assumption("A1", "b", "i")];
            let out = check_intent_review(&input, &ctx);
            assert!(!out.ok, "code {code}");
            assert_eq!(out.gate, Gate::Ask);
            assert_eq!(
                out.rejected_reason.as_deref(),
                Some("不可逆/冲突/越权缺口不得 continue")
            );
        }
        // ask is allowed without budget consumption; three codes never enter asks_remaining
        let input = material_gap(Decision::Ask, &[code]);
        let out = check_intent_review(&input, &ctx_ask());
        assert!(out.ok, "code {code} ask");
        assert_eq!(out.gate, Gate::Ask);
        assert!(out.asks_remaining.is_empty());
        assert_eq!(out.rules_checked.last().map(String::as_str), Some("10-3"));
        // stop allowed
        let out = check_intent_review(&material_gap(Decision::Stop, &[code]), &ctx_ask());
        assert!(out.ok);
        assert_eq!(out.gate, Gate::HardStop);
    }
}

#[test]
fn icg_rule3_rule4_gap_shape() {
    let empty_gap = IntentReviewInput {
        classification: Some(Classification::MaterialGap),
        decision: Some(Decision::Ask),
        gaps: vec![],
        tasks: vec![task("T1", &[])],
        ..Default::default()
    };
    let out = check_intent_review(&empty_gap, &ctx_ask());
    assert!(!out.ok);
    assert!(
        out.rejected_reason
            .as_deref()
            .unwrap()
            .contains("material_gap")
    );
    assert!(out.rejected_reason.as_deref().unwrap().contains("G-"));

    let mut invalid_code = material_gap(Decision::Ask, &[GapCode::Target]);
    invalid_code.gaps[0] = IntentGapInput {
        code: None,
        raw_code: "G-NOPE".to_string(),
        detail: String::new(),
    };
    let out = check_intent_review(&invalid_code, &ctx_ask());
    assert!(!out.ok);
    let reason = out.rejected_reason.unwrap();
    assert!(reason.contains("G-"), "{reason}");
    assert!(reason.contains("闭集"), "{reason}");

    let mut complete_with_gap = complete(Decision::Continue);
    complete_with_gap.gaps = vec![gap(GapCode::Target)];
    let out = check_intent_review(&complete_with_gap, &ctx_ask());
    assert!(!out.ok);
    let reason = out.rejected_reason.unwrap();
    assert!(
        reason.contains("complete") && reason.contains("gaps"),
        "{reason}"
    );
}

#[test]
fn icg_rule5_orphan_constraint_and_zero_constraint_pass() {
    let mut input = complete(Decision::Continue);
    input.explicit_constraints = vec![constraint("C1"), constraint("C2")];
    input.preserved_verbatim = vec![preserved("C1"), preserved("C2")];
    input.tasks = vec![task("T1", &["C1"])];
    let out = check_intent_review(&input, &ctx_ask());
    assert!(!out.ok);
    let reason = out.rejected_reason.unwrap();
    assert!(reason.contains("C2 未被任何任务引用"), "{reason}");
    assert!(!reason.contains("C1 未被"), "{reason}");

    // ICG-11 positive: zero explicit constraints, complete + continue
    let zero = complete(Decision::Continue);
    let out = check_intent_review(&zero, &ctx_ask());
    assert!(out.ok, "{:?}", out.rejected_reason);
    assert_eq!(out.gate, Gate::Complete);
}

#[test]
fn icg_rule6_acceptance_non_empty() {
    let mut input = complete(Decision::Continue);
    input.tasks = vec![TaskInput {
        id: "T7".to_string(),
        text: "t".to_string(),
        acceptance: vec![],
        constraints: vec![],
    }];
    let out = check_intent_review(&input, &ctx_ask());
    assert!(!out.ok);
    let reason = out.rejected_reason.unwrap();
    assert!(
        reason.contains("T7") && reason.contains("acceptance"),
        "{reason}"
    );

    let mut blank = complete(Decision::Continue);
    blank.tasks[0].acceptance = vec!["  ".to_string()];
    let out = check_intent_review(&blank, &ctx_ask());
    assert!(!out.ok);
}

#[test]
fn icg_rule7a_7b_assumptions() {
    // ICG-3: continue with incomplete assumption rejected (complete class -> 7a)
    let mut input = complete(Decision::Continue);
    input.assumptions = vec![assumption("A1", "basis", "")];
    let out = check_intent_review(&input, &ctx_ask());
    assert!(!out.ok);
    let reason = out.rejected_reason.unwrap();
    assert!(
        reason.contains("assumptions")
            && reason.contains("basis")
            && reason.contains("impact_if_wrong"),
        "{reason}"
    );
    // assumptions empty passes 7a
    let out = check_intent_review(&complete(Decision::Continue), &ctx_ask());
    assert!(out.ok);

    // ICG-6b: self_fill + material_gap + continue + empty assumptions
    let out = check_intent_review(
        &material_gap(Decision::Continue, &[GapCode::Target]),
        &ctx_mode(IntentMode::SelfFill),
    );
    assert!(!out.ok);
    assert_eq!(
        out.rejected_reason.as_deref(),
        Some("self_fill 继续必须列出假设：assumptions[] 为空或字段不全")
    );

    // ICG-6: self_fill exhausted budget + complete assumptions allowed; missing field rejected
    let mut ctx = ctx_mode(IntentMode::SelfFill);
    ctx.asks_remaining.insert("G-TARGET".to_string(), 0);
    let mut input = material_gap(Decision::Continue, &[GapCode::Target]);
    input.assumptions = vec![assumption("A1", "basis", "impact")];
    let out = check_intent_review(&input, &ctx);
    assert!(out.ok);
    assert_eq!(out.gate, Gate::SelfFillContinue);
    input.assumptions = vec![assumption("A1", "basis", "")];
    let out = check_intent_review(&input, &ctx);
    assert!(!out.ok);
    assert_eq!(out.gate, Gate::Ask);
}

#[test]
fn icg_rule8_rule9_preserved_verbatim() {
    let mut input = complete(Decision::Continue);
    input.explicit_constraints = vec![constraint("C1")];
    input.tasks = vec![task("T1", &["C1"])];
    let out = check_intent_review(&input, &ctx_ask());
    assert!(!out.ok);
    assert!(
        out.rejected_reason
            .as_deref()
            .unwrap()
            .contains("继续执行必须给出逐字保留片段")
    );

    input.preserved_verbatim = vec![preserved("C1")];
    let out = check_intent_review(&input, &ctx_ask());
    assert!(out.ok);

    // Rule 8 also applies to material_gap self_fill continue
    let mut mg = material_gap(Decision::Continue, &[GapCode::Target]);
    mg.assumptions = vec![assumption("A1", "b", "i")];
    mg.explicit_constraints = vec![constraint("C1")];
    mg.tasks = vec![task("T1", &["C1"])];
    let out = check_intent_review(&mg, &ctx_mode(IntentMode::SelfFill));
    assert!(!out.ok);
    assert!(
        out.rejected_reason
            .as_deref()
            .unwrap()
            .contains("继续执行必须给出逐字保留片段")
    );

    // ICG-8: preserved pointing at a missing constraint
    let mut bad = complete(Decision::Continue);
    bad.explicit_constraints = vec![constraint("C1")];
    bad.tasks = vec![task("T1", &["C1"])];
    bad.preserved_verbatim = vec![preserved("C9")];
    let out = check_intent_review(&bad, &ctx_ask());
    assert!(!out.ok);
    assert!(out.rejected_reason.as_deref().unwrap().contains("C9"));
}

#[test]
fn icg_rule12_complete_ask_rejected_continue_allowed() {
    let out = check_intent_review(&complete(Decision::Ask), &ctx_ask());
    assert!(!out.ok);
    assert_eq!(
        out.rejected_reason.as_deref(),
        Some("无缺口时 ask 无意义；complete 只能是 continue 或 stop")
    );
    let out = check_intent_review(&complete(Decision::Continue), &ctx_ask());
    assert!(out.ok);
    assert_eq!(out.gate, Gate::Complete);
    // 10-16: complete stop allowed
    let out = check_intent_review(&complete(Decision::Stop), &ctx_ask());
    assert!(out.ok);
    assert_eq!(out.gate, Gate::HardStop);
}

#[test]
fn icg_single_normal_code_cells_10_6_to_10_14() {
    // 10-6 ask mode continue, budget remains
    let input = material_gap(Decision::Continue, &[GapCode::Target]);
    let out = check_intent_review(&input, &ctx_ask());
    assert!(!out.ok);
    assert_eq!(out.must_ask_before, vec!["G-TARGET".to_string()]);
    let reason = out.rejected_reason.unwrap();
    assert!(reason.contains("必须先问一次"), "{reason}");
    assert_eq!(out.asks_remaining.get("G-TARGET"), Some(&3));

    // 10-7 ask mode continue, budget exhausted
    let mut ctx = ctx_ask();
    ctx.asks_remaining.insert("G-TARGET".to_string(), 0);
    let out = check_intent_review(&input, &ctx);
    assert!(!out.ok);
    assert!(out.must_ask_before.is_empty());
    let reason = out.rejected_reason.unwrap();
    assert!(
        reason.contains("该缺口已问满 3 次") && reason.contains("只剩 stop"),
        "{reason}"
    );

    // 10-8 ask mode ask consumes one
    let ask_input = material_gap(Decision::Ask, &[GapCode::Target]);
    let out = check_intent_review(&ask_input, &ctx_ask());
    assert!(out.ok);
    assert_eq!(out.gate, Gate::Ask);
    assert_eq!(out.asks_remaining.get("G-TARGET"), Some(&2));

    // 10-9 ask mode ask at 0 rejected, no consumption
    let out = check_intent_review(&ask_input, &ctx);
    assert!(!out.ok);
    assert!(out.rejected_reason.unwrap().contains("该缺口已问满 3 次"));
    assert_eq!(out.asks_remaining.get("G-TARGET"), Some(&0));

    // 10-10 ask mode stop allowed
    let out = check_intent_review(
        &material_gap(Decision::Stop, &[GapCode::Target]),
        &ctx_ask(),
    );
    assert!(out.ok);
    assert_eq!(out.gate, Gate::HardStop);

    // 10-12 self_fill ask consumes; 10-13 at 0 rejected
    let sf = ctx_mode(IntentMode::SelfFill);
    let out = check_intent_review(&ask_input, &sf);
    assert!(out.ok);
    assert_eq!(out.asks_remaining.get("G-TARGET"), Some(&2));
    let mut sf0 = ctx_mode(IntentMode::SelfFill);
    sf0.asks_remaining.insert("G-TARGET".to_string(), 0);
    let out = check_intent_review(&ask_input, &sf0);
    assert!(!out.ok);

    // 10-14 self_fill stop allowed
    let out = check_intent_review(
        &material_gap(Decision::Stop, &[GapCode::Target]),
        &ctx_mode(IntentMode::SelfFill),
    );
    assert!(out.ok);
    assert_eq!(out.gate, Gate::HardStop);
}

#[test]
fn icg_multi_code_10_18_and_three_member_rule() {
    // ICG-14 ask mode two codes budget 3/3 -> allowed each -1
    let two = material_gap(Decision::Ask, &[GapCode::Target, GapCode::Scope]);
    let out = check_intent_review(&two, &ctx_ask());
    assert!(out.ok);
    assert_eq!(out.asks_remaining.get("G-TARGET"), Some(&2));
    assert_eq!(out.asks_remaining.get("G-SCOPE"), Some(&2));
    // self_fill same
    let out = check_intent_review(&two, &ctx_mode(IntentMode::SelfFill));
    assert!(out.ok);
    assert_eq!(out.asks_remaining.get("G-TARGET"), Some(&2));
    assert_eq!(out.asks_remaining.get("G-SCOPE"), Some(&2));

    // ICG-13 mixed budgets: G-TARGET 0, G-SCOPE 3 -> ask rejected, no consumption
    let mut ctx = ctx_ask();
    ctx.asks_remaining.insert("G-TARGET".to_string(), 0);
    ctx.asks_remaining.insert("G-SCOPE".to_string(), 3);
    let out = check_intent_review(&two, &ctx);
    assert!(!out.ok);
    let reason = out.rejected_reason.unwrap();
    assert!(reason.contains("G-TARGET"), "{reason}");
    assert_eq!(out.asks_remaining.get("G-TARGET"), Some(&0));
    assert_eq!(out.asks_remaining.get("G-SCOPE"), Some(&3));

    // ICG-15 ask mode continue -> must_ask_before in gaps order (all normal codes)
    let out = check_intent_review(
        &material_gap(Decision::Continue, &[GapCode::Scope, GapCode::Target]),
        &ctx_ask(),
    );
    assert!(!out.ok);
    assert_eq!(
        out.must_ask_before,
        vec!["G-SCOPE".to_string(), "G-TARGET".to_string()]
    );
    let reason = out.rejected_reason.unwrap();
    assert!(
        reason.contains("ask 模式") && reason.contains("must_ask_before"),
        "{reason}"
    );

    // self_fill continue requires assumptions
    let mut sf = ctx_mode(IntentMode::SelfFill);
    let mut mg = material_gap(Decision::Continue, &[GapCode::Target, GapCode::Scope]);
    let out = check_intent_review(&mg, &sf);
    assert!(!out.ok);
    mg.assumptions = vec![assumption("A1", "b", "i")];
    let out = check_intent_review(&mg, &sf);
    assert!(out.ok);
    assert_eq!(out.gate, Gate::SelfFillContinue);
    sf.asks_remaining.insert("G-TARGET".to_string(), 0);
    let out = check_intent_review(&mg, &sf);
    assert!(out.ok, "self_fill continue ignores budget");

    // ICG-16 three code + normal code:
    let mixed = material_gap(Decision::Ask, &[GapCode::Irrev, GapCode::Target]);
    let out = check_intent_review(&mixed, &ctx_ask());
    assert!(out.ok);
    assert_eq!(out.asks_remaining.get("G-TARGET"), Some(&2));
    assert!(!out.asks_remaining.contains_key("G-IRREV"));
    // normal budget 0 -> whole batch rejected, no consumption
    let mut ctx0 = ctx_ask();
    ctx0.asks_remaining.insert("G-TARGET".to_string(), 0);
    let mixed_two = material_gap(
        Decision::Ask,
        &[GapCode::Irrev, GapCode::Scope, GapCode::Target],
    );
    let out = check_intent_review(&mixed_two, &ctx0);
    assert!(!out.ok);
    let reason = out.rejected_reason.unwrap();
    assert!(reason.contains("G-TARGET"), "{reason}");
    assert_eq!(out.asks_remaining.get("G-TARGET"), Some(&0));
    assert_eq!(out.asks_remaining.get("G-SCOPE"), Some(&3));
    // continue with three code -> rule 1a gate ask even in self_fill
    let mut mixed_continue = material_gap(Decision::Continue, &[GapCode::Irrev, GapCode::Target]);
    mixed_continue.assumptions = vec![assumption("A1", "b", "i")];
    let out = check_intent_review(&mixed_continue, &ctx_mode(IntentMode::SelfFill));
    assert!(!out.ok);
    assert_eq!(out.gate, Gate::Ask);
    assert_eq!(
        out.rejected_reason.as_deref(),
        Some("不可逆/冲突/越权缺口不得 continue")
    );
    // three code + normal stop allowed
    let out = check_intent_review(
        &material_gap(Decision::Stop, &[GapCode::Irrev, GapCode::Target]),
        &ctx_ask(),
    );
    assert!(out.ok);
    assert_eq!(out.gate, Gate::HardStop);
}

#[test]
fn icg_dedup_gaps_consume_once_per_code() {
    let input = material_gap(
        Decision::Ask,
        &[
            GapCode::Target,
            GapCode::Target,
            GapCode::Scope,
            GapCode::Target,
        ],
    );
    let out = check_intent_review(&input, &ctx_ask());
    assert!(out.ok);
    assert_eq!(out.asks_remaining.get("G-TARGET"), Some(&2));
    assert_eq!(out.asks_remaining.get("G-SCOPE"), Some(&2));
}

#[test]
fn icg_off_short_circuit_skips_all_rules_and_scope() {
    let mut input = complete(Decision::Ask);
    input.classification = Some(Classification::Error);
    input.parse_error = Some("fields broken".to_string());
    input.scope = Some(ScopeKind::Global);
    let mut ctx = ctx_ask();
    ctx.config_intent_gate = IntentGateConfig::Off;
    ctx.asks_remaining.insert("G-TARGET".to_string(), 1);
    let out = check_intent_review(&input, &ctx);
    assert!(out.ok);
    assert_eq!(out.gate, Gate::Off);
    assert!(out.off_short_circuit);
    assert!(out.rejected_reason.is_none());
    assert_eq!(out.asks_remaining.get("G-TARGET"), Some(&1));
    assert!(!out.asks_remaining.contains_key("G-SCOPE"));
    assert!(out.must_ask_before.is_empty());
    assert!(out.apply_scope.is_none());
}

#[test]
fn icg_mode_action_applies_scope_and_never_hijacks_current_mode() {
    let mut bare = material_gap(Decision::Continue, &[GapCode::Target]);
    bare.assumptions = vec![assumption("A1", "b", "i")];
    bare.scope = Some(ScopeKind::Session);
    let bare_out = check_intent_review(&bare, &ctx_ask());
    assert!(
        !bare_out.ok,
        "bare scope without mode_action must be rejected"
    );
    assert_eq!(bare_out.apply_scope, None);
    assert_eq!(bare_out.apply_mode, None);

    // mode_action applies after review ok; current review mode is NOT hijacked by mode_action/scope.
    let mut input = material_gap(Decision::Continue, &[GapCode::Target]);
    input.assumptions = vec![assumption("A1", "b", "i")];
    input.scope = Some(ScopeKind::Session);
    input.mode_action = Some(IntentMode::SelfFill);
    input.source_quote = Some("用户明确说别问".to_string());
    let current_still_ask = check_intent_review(&input, &ctx_ask());
    assert!(
        !current_still_ask.ok,
        "current review still uses persisted/config mode (ask)"
    );
    assert_eq!(current_still_ask.gate, Gate::Ask);
    assert_eq!(current_still_ask.apply_scope, None);
    assert_eq!(current_still_ask.apply_mode, None);

    let mut comp = complete(Decision::Continue);
    comp.mode_action = Some(IntentMode::SelfFill);
    comp.source_quote = Some("用户明确说别问".to_string());
    comp.scope = Some(ScopeKind::Session);
    let out = check_intent_review(&comp, &ctx_ask());
    assert!(out.ok);
    assert_eq!(out.gate, Gate::Complete);
    assert_eq!(out.apply_scope, Some(ScopeKind::Session));
    assert_eq!(out.apply_mode, Some(IntentMode::SelfFill));
    comp.scope = Some(ScopeKind::Global);
    comp.mode_action = Some(IntentMode::Ask);
    let out_g = check_intent_review(&comp, &ctx_ask());
    assert!(out_g.ok);
    assert_eq!(out_g.apply_scope, Some(ScopeKind::Global));
    assert_eq!(out_g.apply_mode, Some(IntentMode::Ask));
}

#[test]
fn icg_invalid_classification_or_decision_is_rejected_not_complete() {
    let mut input = complete(Decision::Continue);
    input.classification = None;
    let out = check_intent_review(&input, &ctx_ask());
    assert!(!out.ok);
    assert_eq!(out.gate, Gate::Ask);
    assert!(
        out.rejected_reason
            .unwrap()
            .contains("classification/decision 非法")
    );
    let mut input = complete(Decision::Continue);
    input.decision = None;
    let out = check_intent_review(&input, &ctx_ask());
    assert!(!out.ok);
    let mut input = complete(Decision::Continue);
    input.parse_error = Some("tasks 必须是数组".to_string());
    let out = check_intent_review(&input, &ctx_ask());
    assert!(!out.ok);
    assert!(out.rejected_reason.unwrap().contains("tasks 必须是数组"));
}

#[test]
fn icg_asks_remaining_lists_only_normal_codes_sorted_and_clamped() {
    let mut ctx = ctx_ask();
    ctx.asks_remaining.insert("G-SCOPE".to_string(), 1);
    ctx.asks_remaining.insert("G-IRREV".to_string(), 2);
    let input = material_gap(Decision::Ask, &[GapCode::Target]);
    let out = check_intent_review(&input, &ctx);
    assert!(out.ok);
    let keys: Vec<&String> = out.asks_remaining.keys().collect();
    assert_eq!(keys, vec!["G-SCOPE", "G-TARGET"]);
    assert_eq!(out.asks_remaining.get("G-SCOPE"), Some(&1));
    assert_eq!(out.asks_remaining.get("G-TARGET"), Some(&2));
}

// ---------------------------------------------------------------- paths / limits / scope

#[test]
fn path_normalization_and_rejections() {
    assert_eq!(normalize_relative_path("src/a.rs").unwrap(), "src/a.rs");
    assert_eq!(normalize_relative_path("src\\a.rs").unwrap(), "src/a.rs");
    assert_eq!(
        normalize_relative_path("./src//./a.rs").unwrap(),
        "src/a.rs"
    );
    assert_eq!(normalize_relative_path("src/foo/").unwrap(), "src/foo/");
    assert_eq!(normalize_relative_path("src\\foo\\").unwrap(), "src/foo/");
    for (raw, token) in [
        ("", "空串"),
        ("   ", "空串"),
        ("/etc/passwd", "绝对路径"),
        ("\\windows\\x", "绝对路径"),
        ("C:/tmp/x", "盘符"),
        ("c:x", "盘符"),
        ("\\\\server\\share", "UNC"),
        ("//server/share", "UNC"),
        ("../etc", ".."),
        ("src/../etc", ".."),
    ] {
        let err = normalize_relative_path(raw).unwrap_err();
        assert_eq!(err.reason, token, "raw={raw}");
    }
    assert!(normalize_relative_path(".").is_err());

    let paths = check_declare_paths(
        &["src/a.rs".to_string(), "src/".to_string()],
        "D:/Proj",
        "D:/Proj",
    )
    .unwrap();
    assert_eq!(paths, vec!["src/a.rs", "src/"]);
    let err = check_declare_paths(&["../etc".to_string()], "D:/Proj", "D:/Proj").unwrap_err();
    assert!(err.contains("路径不合法") && err.contains(".."), "{err}");
    let err = check_declare_paths(&[".lighthouse/backup/".to_string()], "D:/Proj", "D:/Proj")
        .unwrap_err();
    assert!(err.contains("备份目录不得出现在 paths"), "{err}");
    assert!(check_backup_dir_forbidden(".lighthouse/backup/x.json"));
    assert!(check_backup_dir_forbidden(".Lighthouse/Backup/"));
    assert!(!check_backup_dir_forbidden(".lighthouse/governance/a.json"));
}

#[test]
fn scope_path_unify_normalization_and_case() {
    use lh_intent::{
        check_is_absolute_scope_path, check_path_in_scope, check_paths_equal, normalize_scope_path,
    };
    assert_eq!(
        normalize_scope_path("src/a.rs", "D:/Proj").unwrap(),
        "src/a.rs"
    );
    assert_eq!(
        normalize_scope_path("D:\\Proj\\Src\\AGENTS.md", "d:/proj/").unwrap(),
        "Src/AGENTS.md"
    );
    assert_eq!(
        normalize_scope_path("d:/proj/./src/../Src/a.rs", "D:/Proj").unwrap(),
        "Src/a.rs"
    );
    assert_eq!(
        normalize_scope_path("C:\\Users\\X\\AGENTS.md", "D:/Proj").unwrap(),
        "C:/Users/X/AGENTS.md"
    );
    assert_eq!(
        normalize_scope_path("C:/Users/X/sub/", "D:/Proj").unwrap(),
        "C:/Users/X/sub/"
    );
    assert!(normalize_scope_path("D:/../outside.txt", "D:/Proj").is_err());
    assert!(normalize_scope_path("../etc", "D:/Proj").is_err());
    assert!(normalize_scope_path("c:rel", "D:/Proj").is_err());
    assert!(normalize_scope_path("D:/Proj", "D:/Proj").is_err());
    assert_eq!(
        normalize_scope_path("C:/Proj", "D:/Proj").unwrap(),
        "C:/Proj"
    );

    assert!(check_is_absolute_scope_path("C:/x"));
    assert!(check_is_absolute_scope_path("/x"));
    assert!(!check_is_absolute_scope_path("src/x"));

    let declared = vec!["src/AGENTS.md".to_string()];
    if cfg!(windows) {
        assert!(check_paths_equal("src/A.rs", "src/a.rs"));
        assert!(check_path_in_scope(&declared, "src/agents.md"));
        assert!(check_path_in_scope(&declared, "SRC/AGENTS.MD"));
    } else {
        assert!(!check_paths_equal("src/A.rs", "src/a.rs"));
        assert!(!check_path_in_scope(&declared, "src/agents.md"));
    }
    assert!(check_declare_paths(&["C:/Other/x.md".to_string()], "D:/Proj", "D:/Proj").is_ok());
    assert_eq!(
        check_declare_paths(&["D:/Proj/src/a.rs".to_string()], "D:/Proj", "D:/Proj").unwrap(),
        vec!["src/a.rs".to_string()]
    );
}

#[test]
fn prefix_domains_and_scope_membership() {
    assert!(path_prefix_within("src/", "src/a.rs"));
    assert!(!path_prefix_within("src/", "other/a.rs"));
    assert!(path_prefix_within("src/a.rs", "src/a.rs"));
    assert!(!path_prefix_within("src/a.rs", "src/b.rs"));
    assert!(path_prefix_within("", "anything/here.rs"));
    assert_eq!(normalize_parent_domain("src/bar.rs"), "src/");
    assert_eq!(normalize_parent_domain("a.rs"), "");
    assert_eq!(normalize_parent_domain("src/foo/"), "src/foo/");
    let declared = vec!["src/".to_string(), "README.md".to_string()];
    assert!(check_path_in_scope(&declared, "src/a.rs"));
    assert!(!check_path_in_scope(&declared, "src/a/"));
    assert!(check_path_in_scope(&declared, "README.md"));
    assert!(!check_path_in_scope(&declared, "README.md.bak"));
    assert!(!check_path_in_scope(&declared, "other/x.rs"));
}

#[test]
fn limits_tighten_and_relax_rejection() {
    let config = ScopeLimits::default();
    let patch = LimitsPatch {
        max_files: Some(5),
        max_loc: None,
        task_total_files: Some(20),
        task_total_loc: None,
        max_scope_extensions: Some(2),
    };
    let eff = check_limits_tighten(&config, &config, &patch).unwrap();
    assert_eq!(eff.max_files, 5);
    assert_eq!(eff.max_loc, 400);
    assert_eq!(eff.task_total_files, 20);
    assert_eq!(eff.max_scope_extensions, 2);
    // second call cannot relax back to config values
    let relax_current = LimitsPatch {
        max_files: Some(6),
        ..Default::default()
    };
    let err = check_limits_tighten(&config, &eff, &relax_current).unwrap_err();
    assert!(err.contains("limits 只能收紧，不得放宽"), "{err}");
    assert!(
        err.contains("max_files") && err.contains('6') && err.contains('5'),
        "{err}"
    );
    // relaxation over config lists both values
    let relax_config = LimitsPatch {
        task_total_files: Some(9999),
        ..Default::default()
    };
    let err = check_limits_tighten(&config, &config, &relax_config).unwrap_err();
    assert!(err.contains("limits 只能收紧，不得放宽"), "{err}");
    assert!(
        err.contains("task_total_files") && err.contains("9999") && err.contains("40"),
        "{err}"
    );
    // equal is allowed
    let equal = LimitsPatch {
        max_files: Some(12),
        ..Default::default()
    };
    assert!(check_limits_tighten(&config, &config, &equal).is_ok());
}

#[test]
fn task_boundary_rules() {
    assert_eq!(
        check_task_boundary(true, None, None, false, None).unwrap(),
        TaskBoundaryAction::IssueFirstTask
    );
    let err = check_task_boundary(true, None, Some("task_x"), false, None).unwrap_err();
    assert!(err.contains("task_id") && err.contains("首次"), "{err}");
    assert_eq!(
        check_task_boundary(false, Some("task_a"), None, false, None).unwrap(),
        TaskBoundaryAction::ReuseCurrent
    );
    assert_eq!(
        check_task_boundary(false, Some("task_a"), Some("task_a"), false, None).unwrap(),
        TaskBoundaryAction::ReuseCurrent
    );
    let err = check_task_boundary(false, Some("task_a"), Some("task_b"), false, None).unwrap_err();
    assert!(err.contains("task_id") && err.contains("不符"), "{err}");
    assert!(
        err.contains("new_task_approved_by_user") && err.contains("user_quote"),
        "{err}"
    );
    // new task needs both flag and quote
    assert_eq!(
        check_task_boundary(false, Some("task_a"), None, true, Some("用户批准")).unwrap(),
        TaskBoundaryAction::OpenNewTask
    );
    let err = check_task_boundary(false, Some("task_a"), None, true, None).unwrap_err();
    assert!(
        err.contains("new_task_approved_by_user") && err.contains("user_quote"),
        "{err}"
    );
    let err = check_task_boundary(false, Some("task_a"), None, true, Some("  ")).unwrap_err();
    assert!(err.contains("user_quote"), "{err}");
    let err = check_task_boundary(false, Some("task_a"), None, false, Some("quote")).unwrap_err();
    assert!(err.contains("new_task_approved_by_user"), "{err}");
}

#[test]
fn extend_boundary_rule7_rule8() {
    // WS-10 / WS-5 three branches
    let err =
        check_write_scope_extend(&["src/".to_string()], &["lib/x.rs".to_string()]).unwrap_err();
    assert!(
        err.contains("追加路径越出已有声明边界") && err.contains("C 级"),
        "{err}"
    );
    assert!(
        check_write_scope_extend(&["src/bar.rs".to_string()], &["src/baz.rs".to_string()]).is_ok()
    );
    let err = check_write_scope_extend(&["src/bar.rs".to_string()], &["other/x.rs".to_string()])
        .unwrap_err();
    assert!(err.contains("追加路径越出已有声明边界"), "{err}");
    // rule 8: cannot widen to ancestor directory
    let err =
        check_write_scope_extend(&["src/bar.rs".to_string()], &["src/".to_string()]).unwrap_err();
    assert!(
        err.contains("追加路径越出已有声明边界") && err.contains("宽于已有声明"),
        "{err}"
    );
    let err =
        check_write_scope_extend(&["src/foo/".to_string()], &["src/".to_string()]).unwrap_err();
    assert!(err.contains("越出已有声明边界"), "{err}");
    // directory declaration keeps itself; root-level file allows any path
    assert!(
        check_write_scope_extend(&["src/foo/".to_string()], &["src/foo/x.rs".to_string()]).is_ok()
    );
    assert!(check_write_scope_extend(&["a.rs".to_string()], &["any/where.rs".to_string()]).is_ok());
    // re-declaring an existing path is allowed
    assert!(
        check_write_scope_extend(&["src/bar.rs".to_string()], &["src/bar.rs".to_string()]).is_ok()
    );

    assert!(check_extend_reference("ws_a", &["ws_a".to_string()]).is_ok());
    let err = check_extend_reference("ws_b", &["ws_a".to_string()]).unwrap_err();
    assert!(err.contains("extend_of") && err.contains("不存在"), "{err}");
    let err = check_extend_reason(None).unwrap_err();
    assert!(
        err.contains("reason")
            && err.contains("declare_write_scope")
            && !err.contains("extend_write_scope"),
        "{err}"
    );
    assert!(check_extend_reason(Some("  ")).is_err());
    assert!(check_extend_reason(Some("补充调用点")).is_ok());
    assert!(check_extend_count(2, 3).is_ok());
    let err = check_extend_count(3, 3).unwrap_err();
    assert!(
        err.contains("扩展次数已达上限") && err.contains("C 级"),
        "{err}"
    );

    let old = vec![vec!["src/".to_string()]];
    assert!(check_declared_entries(&old, &["src/a.rs".to_string()], 40).is_ok());
    let many: Vec<String> = (0..48).map(|i| format!("src/f{i}.rs")).collect();
    let err = check_declared_entries(&[], &many, 40).unwrap_err();
    assert!(
        err.contains("累计声明") && err.contains("task_total_files"),
        "{err}"
    );
    assert!(err.contains("48") && err.contains("40"), "{err}");
    assert!(err.contains("拆批不解除总量"), "{err}");
}

fn batch_snapshot() -> BatchStateSnapshot {
    let mut scopes = BTreeMap::new();
    scopes.insert(
        "ws_1".to_string(),
        vec!["src/".to_string(), "README.md".to_string()],
    );
    BatchStateSnapshot {
        current_task_id: Some("task_1".to_string()),
        scope_ids: vec!["ws_1".to_string()],
        scopes,
        next_batch_index: 1,
        limits: ScopeLimits::default(),
        used_task_total_files: 0,
        used_task_total_loc: 0,
        extensions_used: 0,
        has_unresolved_task_total_exceeded: false,
    }
}

fn batch_input(est_files: u64, est_loc: u64, paths: &[&str]) -> BatchInput {
    BatchInput {
        task_id: "task_1".to_string(),
        scope_id: "ws_1".to_string(),
        batch_index: 1,
        estimated_files: est_files,
        estimated_loc: est_loc,
        paths: paths.iter().map(|s| s.to_string()).collect(),
        invalid_paths: Vec::new(),
        purpose: BatchPurpose::TaskProduct,
        purpose_autonomy_enabled: true,
        has_delete_quote: false,
        delete_quote_verified: false,
    }
}

#[test]
fn begin_write_batch_eight_checks() {
    let snap = batch_snapshot();
    // 1 task_id
    let mut input = batch_input(1, 10, &["src/a.rs"]);
    input.task_id = "task_other".to_string();
    let out = check_begin_write_batch(&input, &snap);
    assert!(!out.ok);
    assert!(out.rejected_reason.unwrap().contains("task_id"));
    // 2 scope_id
    let mut input = batch_input(1, 10, &["src/a.rs"]);
    input.scope_id = "ws_missing".to_string();
    let out = check_begin_write_batch(&input, &snap);
    assert!(!out.ok);
    let reason = out.rejected_reason.unwrap();
    assert!(
        reason.contains("scope_id") && reason.contains("不存在"),
        "{reason}"
    );
    // 3 out of scope + directory item
    let out = check_begin_write_batch(&batch_input(1, 10, &["other/x.rs"]), &snap);
    assert!(!out.ok);
    assert!(out.rejected_reason.unwrap().contains("越界"));
    let out = check_begin_write_batch(&batch_input(1, 10, &["src/"]), &snap);
    assert!(!out.ok);
    let reason = out.rejected_reason.unwrap();
    assert!(
        reason.contains("必须给到具体文件") && reason.contains("越界"),
        "{reason}"
    );
    let mut with_invalid = batch_input(1, 10, &["src/a.rs"]);
    with_invalid.invalid_paths = vec!["../etc".to_string()];
    let out = check_begin_write_batch(&with_invalid, &snap);
    assert!(!out.ok);
    assert!(out.rejected_reason.unwrap().contains("越界"));
    // 4 batch_index expected value
    let mut input = batch_input(1, 10, &["src/a.rs"]);
    input.batch_index = 2;
    let out = check_begin_write_batch(&input, &snap);
    assert!(!out.ok);
    let reason = out.rejected_reason.unwrap();
    assert!(
        reason.contains("batch_index") && reason.contains('1'),
        "{reason}"
    );
    // 5 per-batch limits (WS-3: 13 files > 12)
    let thirteen: Vec<&str> = vec![
        "src/f1.rs",
        "src/f2.rs",
        "src/f3.rs",
        "src/f4.rs",
        "src/f5.rs",
        "src/f6.rs",
        "src/f7.rs",
        "src/f8.rs",
        "src/f9.rs",
        "src/f10.rs",
        "src/f11.rs",
        "src/f12.rs",
        "src/f13.rs",
    ];
    let out = check_begin_write_batch(&batch_input(13, 100, &thirteen), &snap);
    assert!(!out.ok);
    let reason = out.rejected_reason.unwrap();
    assert!(
        reason.contains("estimated_files") && reason.contains("max_files"),
        "{reason}"
    );
    let out = check_begin_write_batch(&batch_input(1, 401, &["src/a.rs"]), &snap);
    assert!(!out.ok);
    assert!(out.rejected_reason.unwrap().contains("max_loc"));
    // 6 cumulative with must_reduce_to (WS-4 final batch)
    let mut snap36 = batch_snapshot();
    snap36.used_task_total_files = 36;
    snap36.used_task_total_loc = 1080;
    snap36.next_batch_index = 4;
    let twelve: Vec<&str> = vec![
        "src/a1.rs",
        "src/a2.rs",
        "src/a3.rs",
        "src/a4.rs",
        "src/a5.rs",
        "src/a6.rs",
        "src/a7.rs",
        "src/a8.rs",
        "src/a9.rs",
        "src/a10.rs",
        "src/a11.rs",
        "src/a12.rs",
    ];
    let mut input = batch_input(12, 120, &twelve);
    input.batch_index = 4;
    let out = check_begin_write_batch(&input, &snap36);
    assert!(!out.ok);
    let reduce = out.must_reduce_to.unwrap();
    assert_eq!(reduce.estimated_files, 4);
    assert_eq!(reduce.estimated_loc, 120);
    let reason = out.rejected_reason.unwrap();
    assert!(reason.contains("48") && reason.contains("40"), "{reason}");
    assert!(reason.contains("拆批"), "{reason}");
    // 7 extensions == max is allowed (D2), > max rejected
    let mut snap_ext = batch_snapshot();
    snap_ext.extensions_used = 3;
    assert!(check_begin_write_batch(&batch_input(1, 10, &["src/a.rs"]), &snap_ext).ok);
    snap_ext.extensions_used = 4;
    let out = check_begin_write_batch(&batch_input(1, 10, &["src/a.rs"]), &snap_ext);
    assert!(!out.ok);
    assert!(
        out.rejected_reason
            .unwrap()
            .contains("max_scope_extensions")
    );
    // 8 estimated_files < paths len (WS-14)
    let out = check_begin_write_batch(&batch_input(1, 50, &twelve), &snap);
    assert!(!out.ok);
    assert!(out.must_reduce_to.is_none());
    let reason = out.rejected_reason.unwrap();
    assert!(
        reason.contains("estimated_files=1") && reason.contains("12"),
        "{reason}"
    );
    assert!(reason.contains(">= 12"), "{reason}");
    // positive
    let out = check_begin_write_batch(&batch_input(1, 10, &["src/a.rs", "README.md"]), &snap);
    assert!(!out.ok, "paths len 2 > estimated 1");
    let out = check_begin_write_batch(&batch_input(2, 10, &["src/a.rs", "README.md"]), &snap);
    assert!(out.ok, "{:?}", out.rejected_reason);
}

#[test]
fn scope_evidence_four_checks() {
    let batch = EvidenceBatchSnapshot {
        current_task_id: Some("task_1".to_string()),
        batch_id: "batch_1".to_string(),
        batch_exists: true,
        batch_open: true,
        batch_paths: vec!["src/a.rs".to_string(), "src/b.rs".to_string()],
        estimated_loc: 100,
        purpose: BatchPurpose::TaskProduct,
        settled_actual_files: 0,
        settled_actual_loc: 0,
        limits: ScopeLimits::default(),
    };
    let tests_pass = vec![EvidenceTestInput {
        path: "tests/a.rs".to_string(),
        result: "pass".to_string(),
        command: "cargo test".to_string(),
    }];
    let base = EvidenceInput {
        task_id: "task_1".to_string(),
        batch_id: "batch_1".to_string(),
        files_changed: vec!["src/a.rs".to_string()],
        loc_changed: 100,
        tests: tests_pass.clone(),
        user_waived_test: false,
        user_quote: None,
        loc_factor: 2,
        quote_verified: false,
    };
    assert!(check_scope_evidence(&batch, &base).ok);

    // 1 missing / settled / task mismatch
    let missing = EvidenceBatchSnapshot {
        batch_exists: false,
        ..batch.clone()
    };
    let out = check_scope_evidence(&missing, &base);
    assert!(!out.ok);
    assert!(out.rejected_reason.unwrap().contains("batch_id"));
    let settled = EvidenceBatchSnapshot {
        batch_open: false,
        ..batch.clone()
    };
    let out = check_scope_evidence(&settled, &base);
    assert!(!out.ok);
    assert!(out.rejected_reason.unwrap().contains("已结清"));
    let wrong_task = EvidenceBatchSnapshot {
        current_task_id: Some("task_other".to_string()),
        ..batch.clone()
    };
    let out = check_scope_evidence(&wrong_task, &base);
    assert!(!out.ok);
    assert!(out.rejected_reason.unwrap().contains("task_id"));
    // 2 files_changed outside batch
    let mut bad_files = base.clone();
    bad_files.files_changed = vec!["src/a.rs".to_string(), "src/c.rs".to_string()];
    let out = check_scope_evidence(&batch, &bad_files);
    assert!(!out.ok);
    let reason = out.rejected_reason.unwrap();
    assert!(
        reason.contains("files_changed") && reason.contains("src/c.rs"),
        "{reason}"
    );
    // 3 loc deviation (not rejected)
    let mut big = base.clone();
    big.loc_changed = 201;
    let out = check_scope_evidence(&batch, &big);
    assert!(out.ok);
    assert!(out.loc_deviation);
    let mut small = base.clone();
    small.loc_changed = 49;
    let out = check_scope_evidence(&batch, &small);
    assert!(out.ok);
    assert!(out.loc_deviation);
    let mut exact = base.clone();
    exact.loc_changed = 200;
    let out = check_scope_evidence(&batch, &exact);
    assert!(out.ok);
    assert!(!out.loc_deviation);
    // 4 no pass test -> requires C level even with untested field (ignored by pure layer)
    let mut no_pass = base.clone();
    no_pass.tests = vec![EvidenceTestInput {
        path: "tests/a.rs".to_string(),
        result: "fail".to_string(),
        command: "cargo test".to_string(),
    }];
    let out = check_scope_evidence(&batch, &no_pass);
    assert!(!out.ok);
    assert!(out.requires_c_level);
    assert!(out.rejected_reason.unwrap().contains("result=pass"));
    let mut waived = no_pass.clone();
    waived.user_waived_test = true;
    let out = check_scope_evidence(&batch, &waived);
    assert!(!out.ok);
    assert!(out.requires_c_level);
    assert!(out.rejected_reason.unwrap().contains("user_quote"));
    waived.user_quote = Some("用户说这批不用测".to_string());
    waived.quote_verified = true;
    let out = check_scope_evidence(&batch, &waived);
    assert!(out.ok);
    assert!(out.waived_accepted);
    waived.quote_verified = false;
    let out_unverified = check_scope_evidence(&batch, &waived);
    assert!(!out_unverified.ok);
    assert!(out_unverified.requires_c_level);
}

// ---------------------------------------------------------------- induction

fn induction_base() -> InductionInput {
    InductionInput {
        verbatim_items: vec![
            VerbatimItem {
                id: "V1".into(),
                text: "a".into(),
                duplicate_of: None,
            },
            VerbatimItem {
                id: "V2".into(),
                text: "b".into(),
                duplicate_of: None,
            },
        ],
        explicit_constraints: vec![ExplicitConstraintItem {
            id: "C1".into(),
            text: "c".into(),
        }],
        inferred: vec![InferredItem {
            id: "I1".into(),
            text: "i".into(),
            basis: "b".into(),
            if_wrong: "w".into(),
        }],
        missing: vec![MissingItem {
            id: "M1".into(),
            text: "m".into(),
            why_blocking: true,
            gap_code: Some("G-TARGET".into()),
        }],
        tasks: vec![InductionTask {
            id: "T1".into(),
            text: "t".into(),
            acceptance: vec!["acc".into()],
            constraints: vec!["C1".into()],
            from: vec!["V1".into(), "V2".into()],
        }],
        dedupe_map: vec![],
        excluded: vec![],
        parse_errors: vec![],
    }
}

#[test]
fn induction_n1_n6_and_ind_samples() {
    let ok = check_induction(&induction_base());
    assert!(ok.ok, "{:?}", ok.errors);
    assert_eq!(ok.verified_verbatim, 2);
    assert_eq!(ok.verified_constraints, 1);
    assert_eq!(ok.verified_tasks, 1);
    assert!(ok.warnings.is_empty());

    // IND-1: verbatim items neither referenced nor excluded
    let mut ind1 = induction_base();
    ind1.verbatim_items.push(VerbatimItem {
        id: "V3".into(),
        text: "x".into(),
        duplicate_of: None,
    });
    ind1.verbatim_items.push(VerbatimItem {
        id: "V4".into(),
        text: "y".into(),
        duplicate_of: None,
    });
    let out = check_induction(&ind1);
    assert!(!out.ok);
    assert!(
        out.errors.iter().any(|e| e.contains("N1: V3")),
        "{:?}",
        out.errors
    );
    assert!(
        out.errors.iter().any(|e| e.contains("N1: V4")),
        "{:?}",
        out.errors
    );
    // excluded with reason passes N1
    ind1.excluded = vec![
        ExcludedItem {
            id: "V3".into(),
            text: "x".into(),
            reason: "用户明确不做".into(),
        },
        ExcludedItem {
            id: "V4".into(),
            text: "y".into(),
            reason: "重复".into(),
        },
    ];
    let out = check_induction(&ind1);
    assert!(out.ok, "{:?}", out.errors);
    // excluded with empty reason does not satisfy N1
    ind1.excluded[0].reason = "  ".into();
    let out = check_induction(&ind1);
    assert!(!out.ok);
    assert!(out.errors.iter().any(|e| e.contains("N1: V3")));

    // IND-2: dedupe_map cycle + self loop
    let mut ind2 = induction_base();
    ind2.verbatim_items.push(VerbatimItem {
        id: "V3".into(),
        text: "c".into(),
        duplicate_of: None,
    });
    ind2.tasks[0].from.push("V3".into());
    ind2.dedupe_map = vec![
        DedupeMapItem {
            from: vec!["V1".into(), "V2".into()],
            to: "V3".into(),
        },
        DedupeMapItem {
            from: vec!["V3".into()],
            to: "V1".into(),
        },
    ];
    let out = check_induction(&ind2);
    assert!(!out.ok);
    assert!(
        out.errors
            .iter()
            .any(|e| e.contains("N2") && e.contains("成环")),
        "{:?}",
        out.errors
    );
    ind2.dedupe_map = vec![DedupeMapItem {
        from: vec!["V1".into()],
        to: "V1".into(),
    }];
    let out = check_induction(&ind2);
    assert!(!out.ok);
    assert!(
        out.errors.iter().any(|e| e.contains("成环")),
        "{:?}",
        out.errors
    );
    // duplicate_of pointing to a missing id
    let mut dup = induction_base();
    dup.verbatim_items[1].duplicate_of = Some("V9".into());
    let out = check_induction(&dup);
    assert!(!out.ok);
    assert!(
        out.errors
            .iter()
            .any(|e| e.contains("N2") && e.contains("V9")),
        "{:?}",
        out.errors
    );
    // dedupe_map reference to missing id
    let mut missing_ref = induction_base();
    missing_ref.dedupe_map = vec![DedupeMapItem {
        from: vec!["V8".into()],
        to: "V1".into(),
    }];
    let out = check_induction(&missing_ref);
    assert!(!out.ok);
    assert!(
        out.errors
            .iter()
            .any(|e| e.contains("N2") && e.contains("V8"))
    );

    // N3 constraint not referenced
    let mut n3 = induction_base();
    n3.tasks[0].constraints.clear();
    let out = check_induction(&n3);
    assert!(!out.ok);
    assert!(
        out.errors.iter().any(|e| e.contains("N3: C1")),
        "{:?}",
        out.errors
    );

    // IND-3 / N4 empty acceptance
    let mut n4 = induction_base();
    n4.tasks[0].acceptance.clear();
    let out = check_induction(&n4);
    assert!(!out.ok);
    assert!(
        out.errors.iter().any(|e| e.contains("N4: T1")),
        "{:?}",
        out.errors
    );

    // N5 blocking missing without valid gap code
    let mut n5 = induction_base();
    n5.missing[0].gap_code = None;
    let out = check_induction(&n5);
    assert!(!out.ok);
    assert!(
        out.errors.iter().any(|e| e.contains("N5: M1")),
        "{:?}",
        out.errors
    );
    n5.missing[0].gap_code = Some("G-NOPE".into());
    assert!(!check_induction(&n5).ok);
    n5.missing[0].why_blocking = false;
    n5.missing[0].gap_code = None;
    assert!(
        check_induction(&n5).ok,
        "non-blocking missing needs no code"
    );

    // N6 identical acceptance -> warning only
    let mut n6 = induction_base();
    n6.tasks.push(InductionTask {
        id: "T2".into(),
        text: "t2".into(),
        acceptance: vec!["acc".into()],
        constraints: vec!["C1".into()],
        from: vec!["V2".into()],
    });
    let out = check_induction(&n6);
    assert!(out.ok, "{:?}", out.errors);
    assert!(
        out.warnings
            .iter()
            .any(|w| w.contains("T1/T2") && w.contains("acceptance 相同")),
        "{:?}",
        out.warnings
    );
}

#[test]
fn detect_cycle_direct() {
    let edges = vec![
        ("A".to_string(), "B".to_string()),
        ("B".to_string(), "C".to_string()),
        ("C".to_string(), "A".to_string()),
    ];
    let cycle = detect_cycle_edges(&edges).expect("cycle");
    assert_eq!(cycle.len(), 4);
    assert_eq!(cycle.first(), cycle.last());
    let acyclic = vec![
        ("A".to_string(), "B".to_string()),
        ("C".to_string(), "B".to_string()),
    ];
    assert!(detect_cycle_edges(&acyclic).is_none());
    let self_loop = vec![("X".to_string(), "X".to_string())];
    let cycle = detect_cycle_edges(&self_loop).unwrap();
    assert_eq!(cycle, vec!["X".to_string(), "X".to_string()]);
}

#[test]
fn detect_cycle_multi_outgoing_edges_duplicates_dag_and_self_loop() {
    // Review counterexample: a per-node first-edge map keeps only V1->V2 and misses V1->V3->V1.
    let review_edges = vec![
        ("V1".to_string(), "V2".to_string()),
        ("V3".to_string(), "V1".to_string()),
        ("V1".to_string(), "V3".to_string()),
    ];
    let cycle = detect_cycle_edges(&review_edges).expect("multi-outgoing cycle");
    assert_eq!(cycle.first(), cycle.last());
    assert_eq!(cycle, vec!["V1", "V3", "V1"]);

    // Duplicate edges and multiple outgoing edges in an acyclic DAG -> no cycle.
    let dag = vec![
        ("V1".to_string(), "V2".to_string()),
        ("V1".to_string(), "V2".to_string()),
        ("V1".to_string(), "V3".to_string()),
        ("V2".to_string(), "V4".to_string()),
        ("V3".to_string(), "V4".to_string()),
        ("V4".to_string(), "V5".to_string()),
    ];
    assert!(detect_cycle_edges(&dag).is_none());

    // Self-loop is still detected.
    let self_loop = vec![("S".to_string(), "S".to_string())];
    assert_eq!(
        detect_cycle_edges(&self_loop),
        Some(vec!["S".to_string(), "S".to_string()])
    );

    // check_induction N2 catches the review counterexample expressed as dedupe_map entries.
    let mut input = induction_base();
    input.verbatim_items.push(VerbatimItem {
        id: "V3".into(),
        text: "c".into(),
        duplicate_of: None,
    });
    input.tasks[0].from.push("V3".into());
    input.dedupe_map = vec![
        DedupeMapItem {
            from: vec!["V1".into()],
            to: "V2".into(),
        },
        DedupeMapItem {
            from: vec!["V3".into()],
            to: "V1".into(),
        },
        DedupeMapItem {
            from: vec!["V1".into()],
            to: "V3".into(),
        },
    ];
    let out = check_induction(&input);
    assert!(!out.ok, "{:?}", out.errors);
    assert!(
        out.errors
            .iter()
            .any(|e| e.contains("N2") && e.contains("成环")),
        "{:?}",
        out.errors
    );

    // Duplicate/multi-outgoing dedupe entries that form a DAG pass N2.
    let mut dag_input = induction_base();
    dag_input.verbatim_items.push(VerbatimItem {
        id: "V3".into(),
        text: "c".into(),
        duplicate_of: None,
    });
    dag_input.tasks[0].from.push("V3".into());
    dag_input.dedupe_map = vec![
        DedupeMapItem {
            from: vec!["V1".into()],
            to: "V3".into(),
        },
        DedupeMapItem {
            from: vec!["V2".into()],
            to: "V3".into(),
        },
        DedupeMapItem {
            from: vec!["V1".into()],
            to: "V3".into(),
        },
    ];
    let dag_out = check_induction(&dag_input);
    assert!(dag_out.ok, "{:?}", dag_out.errors);

    // dedupe_map self-loop is still reported as a cycle.
    let mut loop_input = induction_base();
    loop_input.dedupe_map = vec![DedupeMapItem {
        from: vec!["V1".into()],
        to: "V1".into(),
    }];
    let loop_out = check_induction(&loop_input);
    assert!(!loop_out.ok);
    assert!(
        loop_out
            .errors
            .iter()
            .any(|e| e.contains("N2") && e.contains("成环")),
        "{:?}",
        loop_out.errors
    );
}

// ---------------------------------------------------------------- blacklist

#[test]
fn blacklist_structured_matching() {
    assert_eq!(normalize_tool_name("  Bash.EXE "), "bash");
    assert!(check_is_write_tool("Write"));
    assert!(check_is_write_tool("MultiEdit.exe"));
    assert!(!check_is_write_tool("read"));

    assert_eq!(DENY_ACTION_NAMES.len(), 6);
    let all: Vec<String> = DENY_ACTION_NAMES.iter().map(|s| s.to_string()).collect();
    assert_eq!(
        check_deny_action("bash", Some("git push origin main"), None, &all).as_deref(),
        Some("git_push")
    );
    assert_eq!(
        check_deny_action("bash", Some("git status"), None, &all),
        None
    );
    assert_eq!(
        check_deny_action("bash", Some("git reset --hard HEAD~1"), None, &all).as_deref(),
        Some("reset_hard")
    );
    assert_eq!(
        check_deny_action("bash", Some("git reset --soft HEAD~1"), None, &all),
        None
    );
    assert_eq!(
        check_deny_action("bash", Some("npm publish"), None, &all).as_deref(),
        Some("publish")
    );
    assert_eq!(
        check_deny_action("bash", Some("cargo publish --dry-run"), None, &all).as_deref(),
        Some("publish")
    );
    assert_eq!(
        check_deny_action("bash", Some("cargo test"), None, &all),
        None
    );
    assert_eq!(
        check_deny_action("write", None, Some("C:/proj/.env"), &all).as_deref(),
        Some("credential_write")
    );
    assert_eq!(
        check_deny_action("bash", Some("cat ./config/id_rsa"), None, &all),
        None,
        "read-only cat of private key is not credential_write"
    );
    assert_eq!(
        check_deny_action("bash", Some("echo key > ./config/id_rsa"), None, &all).as_deref(),
        Some("credential_write")
    );
    assert_eq!(
        check_deny_action("bash", Some("echo .env"), None, &all),
        None,
        "echoing a filename without redirect is not credential_write"
    );
    assert_eq!(
        check_deny_action("bash", Some("echo x > .env"), None, &all).as_deref(),
        Some("credential_write")
    );
    assert_eq!(
        check_deny_action("write", None, Some("Cargo.toml"), &all).as_deref(),
        Some("dependency_change")
    );
    assert_eq!(
        check_deny_action("edit", None, Some("sub/package-lock.json"), &all).as_deref(),
        Some("dependency_change")
    );
    assert_eq!(
        check_deny_action("bash", Some("cat Cargo.toml"), None, &all),
        None,
        "dependency_change only applies to write-class tool paths"
    );
    // deny_actions filter applies
    let only_publish = vec!["publish".to_string()];
    assert_eq!(
        check_deny_action("bash", Some("git push"), None, &only_publish),
        None
    );
    assert_eq!(
        check_deny_action("bash", Some("yarn publish"), None, &only_publish).as_deref(),
        Some("publish")
    );
    // credential_write is strict write semantics: read tool is not a write tool; write tool is.
    assert_eq!(check_deny_action("read", None, Some("/x/.env"), &all), None);
    assert_eq!(
        check_deny_action("write", None, Some("/x/.env"), &all).as_deref(),
        Some("credential_write")
    );
    assert_eq!(
        normalize_deny_action("delete_non_temp"),
        Some("delete_non_temp")
    );
}
