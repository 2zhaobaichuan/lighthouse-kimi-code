use std::collections::BTreeMap;

use lh_intent::*;

fn ctx(mode: IntentMode) -> IntentReviewContext {
    IntentReviewContext {
        config_intent_gate: match mode {
            IntentMode::Ask => IntentGateConfig::Ask,
            IntentMode::SelfFill => IntentGateConfig::SelfFill,
        },
        session_mode: None,
        scope_default: ScopeKind::Session,
        ..Default::default()
    }
}

fn gap_input(code: GapCode) -> IntentGapInput {
    IntentGapInput {
        code: Some(code),
        raw_code: code.to_string(),
        detail: "测试缺口".to_string(),
    }
}

fn mg_input(decision: Decision, codes: &[GapCode]) -> IntentReviewInput {
    IntentReviewInput {
        classification: Some(Classification::MaterialGap),
        decision: Some(decision),
        gaps: codes.iter().map(|c| gap_input(*c)).collect(),
        tasks: vec![TaskInput {
            id: "T1".to_string(),
            text: "任务".to_string(),
            acceptance: vec!["验收".to_string()],
            constraints: vec![],
        }],
        ..Default::default()
    }
}

fn complete_input(decision: Decision) -> IntentReviewInput {
    IntentReviewInput {
        classification: Some(Classification::Complete),
        decision: Some(decision),
        tasks: vec![TaskInput {
            id: "T1".to_string(),
            text: "任务".to_string(),
            acceptance: vec!["验收".to_string()],
            constraints: vec![],
        }],
        ..Default::default()
    }
}

fn good_assumptions() -> Vec<AssumptionInput> {
    vec![AssumptionInput {
        id: "A1".to_string(),
        text: "按默认理解补全".to_string(),
        basis: "用户上下文".to_string(),
        impact_if_wrong: "局部返工".to_string(),
    }]
}

#[test]
fn gap_code_confirm_closed_set_and_normalization() {
    assert_eq!(GapCode::Confirm.to_string(), "G-CONFIRM");
    assert_eq!(normalize_gap_code("g-confirm"), Some(GapCode::Confirm));
    assert_eq!(normalize_gap_code(" G-CONFIRM "), Some(GapCode::Confirm));
    assert!(!check_is_three_code(GapCode::Confirm));
    assert!(!check_is_normal_budget_code(GapCode::Confirm));
    assert!(!check_is_normal_budget_code(GapCode::Irrev));
    assert!(check_is_normal_budget_code(GapCode::Target));
    assert!(check_is_normal_budget_code(GapCode::Scope));

    assert_eq!(
        normalize_effective_mode(IntentGateConfig::Ask, Some(IntentMode::SelfFill)),
        IntentMode::SelfFill
    );
    assert_eq!(
        normalize_effective_mode(IntentGateConfig::SelfFill, Some(IntentMode::Ask)),
        IntentMode::Ask
    );
    assert_eq!(
        normalize_effective_mode(IntentGateConfig::SelfFill, None),
        IntentMode::SelfFill
    );
    assert_eq!(
        normalize_effective_mode(IntentGateConfig::Ask, None),
        IntentMode::Ask
    );
}

#[test]
fn gconfirm_ask_never_consumes_budget_even_repeated_and_after_exhaustion() {
    for mode in [IntentMode::Ask, IntentMode::SelfFill] {
        let mut c = ctx(mode);
        for _ in 0..10 {
            let out = check_intent_review(&mg_input(Decision::Ask, &[GapCode::Confirm]), &c);
            assert!(out.ok, "pure G-CONFIRM ask must always be allowed: {out:?}");
            assert_eq!(out.gate, Gate::Ask);
            assert!(
                out.asks_remaining.is_empty(),
                "G-CONFIRM never enters asks_remaining"
            );
            assert!(out.must_ask_before.is_empty());
            c.asks_remaining = out.asks_remaining.clone();
        }
    }

    // Exhaust G-TARGET to 0; pure G-CONFIRM ask still allowed and G-TARGET stays 0.
    let mut c = ctx(IntentMode::Ask);
    for expected in [2, 1, 0] {
        let out = check_intent_review(&mg_input(Decision::Ask, &[GapCode::Target]), &c);
        assert!(out.ok);
        assert_eq!(out.asks_remaining["G-TARGET"], expected);
        c.asks_remaining = out.asks_remaining;
    }
    for _ in 0..5 {
        let out = check_intent_review(&mg_input(Decision::Ask, &[GapCode::Confirm]), &c);
        assert!(out.ok);
        assert_eq!(
            out.asks_remaining,
            BTreeMap::from([("G-TARGET".to_string(), 0)])
        );
    }
    // Mixed G-CONFIRM + G-TARGET ask still checks normal code budget (exhausted -> reject).
    let mixed = check_intent_review(
        &mg_input(Decision::Ask, &[GapCode::Confirm, GapCode::Target]),
        &c,
    );
    assert!(!mixed.ok);
    assert!(
        mixed
            .rejected_reason
            .as_deref()
            .unwrap_or("")
            .contains("G-TARGET")
    );
}

#[test]
fn gconfirm_continue_truth_table_by_mode_assumptions_and_preserved() {
    // Ask mode continue: reject with must_ask_before=["G-CONFIRM"], no state/budget effect.
    let out = check_intent_review(
        &mg_input(Decision::Continue, &[GapCode::Confirm]),
        &ctx(IntentMode::Ask),
    );
    assert!(!out.ok);
    assert_eq!(out.gate, Gate::Ask);
    assert_eq!(out.must_ask_before, vec!["G-CONFIRM".to_string()]);
    assert!(out.asks_remaining.is_empty());
    assert_eq!(out.apply_mode, None);
    assert_eq!(out.apply_scope, None);

    // SelfFill continue requires complete non-empty assumptions + rule 8.
    let mut sf = mg_input(Decision::Continue, &[GapCode::Confirm]);
    assert!(
        !check_intent_review(&sf, &ctx(IntentMode::SelfFill)).ok,
        "empty assumptions rejected"
    );
    sf.assumptions = vec![AssumptionInput {
        id: "A1".into(),
        text: "t".into(),
        basis: "b".into(),
        impact_if_wrong: "".into(),
    }];
    assert!(
        !check_intent_review(&sf, &ctx(IntentMode::SelfFill)).ok,
        "incomplete assumption rejected"
    );
    sf.assumptions = good_assumptions();
    let ok_sf = check_intent_review(&sf, &ctx(IntentMode::SelfFill));
    assert!(ok_sf.ok && ok_sf.gate == Gate::SelfFillContinue);
    assert!(ok_sf.asks_remaining.is_empty());

    // Rule 8 with explicit constraints and empty preserved_verbatim rejects G-CONFIRM continue.
    sf.explicit_constraints = vec![ConstraintInput {
        id: "C1".into(),
        text: "约束原文".into(),
    }];
    sf.tasks[0].constraints = vec!["C1".into()];
    assert!(!check_intent_review(&sf, &ctx(IntentMode::SelfFill)).ok);
    sf.preserved_verbatim = vec![PreservedInput {
        constraint_id: "C1".into(),
        verbatim: "约束原文".into(),
    }];
    assert!(check_intent_review(&sf, &ctx(IntentMode::SelfFill)).ok);

    // Mixed with three-code: three-code 1a still dominates continue.
    let three_mix = check_intent_review(
        &mg_input(Decision::Continue, &[GapCode::Confirm, GapCode::Irrev]),
        &ctx(IntentMode::SelfFill),
    );
    assert!(!three_mix.ok);
    assert_eq!(
        three_mix.rejected_reason.as_deref(),
        Some("不可逆/冲突/越权缺口不得 continue")
    );

    // Mixed with normal code: normal branch handles budget/mode and G-CONFIRM never enters asks.
    let mut normal_mix_in = mg_input(Decision::Ask, &[GapCode::Confirm, GapCode::Target]);
    normal_mix_in.assumptions = good_assumptions();
    let mix_ask = check_intent_review(&normal_mix_in, &ctx(IntentMode::Ask));
    assert!(mix_ask.ok);
    assert_eq!(
        mix_ask.asks_remaining,
        BTreeMap::from([("G-TARGET".to_string(), 2)])
    );

    let mix_continue_ask = check_intent_review(
        &mg_input(Decision::Continue, &[GapCode::Confirm, GapCode::Scope]),
        &ctx(IntentMode::Ask),
    );
    assert!(!mix_continue_ask.ok);
    assert_eq!(
        mix_continue_ask.must_ask_before,
        vec!["G-SCOPE".to_string()]
    );

    // Three-code + G-CONFIRM ask allowed, neither in asks_remaining.
    let three_ask = check_intent_review(
        &mg_input(Decision::Ask, &[GapCode::Confirm, GapCode::Irrev]),
        &ctx(IntentMode::Ask),
    );
    assert!(three_ask.ok);
    assert!(three_ask.asks_remaining.is_empty());

    // Off short-circuit ignores G-CONFIRM and mode params completely.
    let off_ctx = IntentReviewContext {
        config_intent_gate: IntentGateConfig::Off,
        ..Default::default()
    };
    let mut off_in = mg_input(Decision::Continue, &[GapCode::Confirm, GapCode::Irrev]);
    off_in.scope = Some(ScopeKind::Global);
    off_in.mode_action = Some(IntentMode::SelfFill);
    off_in.parse_error = Some("字段非法".into());
    let off_out = check_intent_review(&off_in, &off_ctx);
    assert!(off_out.ok && off_out.off_short_circuit && off_out.gate == Gate::Off);
    assert_eq!(off_out.apply_scope, None);
    assert_eq!(off_out.apply_mode, None);
}

#[test]
fn asks_remaining_filters_only_normal_budget_codes() {
    let mut c = ctx(IntentMode::Ask);
    c.asks_remaining = BTreeMap::from([
        ("G-TARGET".to_string(), 2),
        ("G-CONFIRM".to_string(), 1),
        ("G-IRREV".to_string(), 3),
        ("JUNK".to_string(), 9),
    ]);
    let out = check_intent_review(&complete_input(Decision::Continue), &c);
    assert!(out.ok);
    assert_eq!(
        out.asks_remaining,
        BTreeMap::from([("G-TARGET".to_string(), 2)])
    );
}

#[test]
fn mode_action_scope_and_source_quote_param_rules() {
    // Bare scope without mode_action rejected (rule mode-param before rule 1).
    let mut bare_scope = mg_input(Decision::Continue, &[GapCode::Perm]);
    bare_scope.scope = Some(ScopeKind::Session);
    let out = check_intent_review(&bare_scope, &ctx(IntentMode::Ask));
    assert!(!out.ok);
    assert_eq!(
        out.rejected_reason.as_deref(),
        Some("仅设置 scope 不会切换模式，请同时给 mode_action 与 source_quote")
    );
    assert_eq!(out.apply_mode, None);
    assert_eq!(out.apply_scope, None);

    // mode_action source_quote validation: missing / blank / >500 UTF-16 units rejected.
    for bad_quote in [
        None,
        Some(""),
        Some("   "),
        Some(&"😀".repeat(251)),
        Some(&"a".repeat(501)),
    ] {
        let mut m = complete_input(Decision::Continue);
        m.mode_action = Some(IntentMode::SelfFill);
        m.source_quote = bad_quote.map(str::to_string);
        let o = check_intent_review(&m, &ctx(IntentMode::Ask));
        assert!(!o.ok, "bad quote must reject: {bad_quote:?}");
        assert!(
            o.rejected_reason
                .as_deref()
                .unwrap_or("")
                .contains("source_quote")
        );
        assert_eq!(o.apply_mode, None);
        assert_eq!(o.apply_scope, None);
    }

    // 500 UTF-16 units accepted and scope_default Global applied when scope omitted.
    let mut m = complete_input(Decision::Continue);
    m.mode_action = Some(IntentMode::SelfFill);
    m.source_quote = Some("😀".repeat(250));
    let mut c_global = ctx(IntentMode::Ask);
    c_global.scope_default = ScopeKind::Global;
    let o = check_intent_review(&m, &c_global);
    assert!(o.ok, "{o:?}");
    assert_eq!(o.apply_mode, Some(IntentMode::SelfFill));
    assert_eq!(o.apply_scope, Some(ScopeKind::Global));
    // Session scope override wins over scope_default Global.
    m.scope = Some(ScopeKind::Session);
    m.mode_action = Some(IntentMode::Ask);
    let o2 = check_intent_review(&m, &c_global);
    assert!(o2.ok);
    assert_eq!(o2.apply_mode, Some(IntentMode::Ask));
    assert_eq!(o2.apply_scope, Some(ScopeKind::Session));

    // Decision::Stop (4-stop) also carries mode_apply when mode_action valid and rules pass.
    let mut st = complete_input(Decision::Stop);
    st.mode_action = Some(IntentMode::Ask);
    st.source_quote = Some("恢复询问".into());
    let ost = check_intent_review(&st, &ctx(IntentMode::SelfFill));
    assert!(ost.ok && ost.gate == Gate::HardStop);
    assert_eq!(ost.apply_mode, Some(IntentMode::Ask));
    assert_eq!(ost.apply_scope, Some(ScopeKind::Session));

    // Rejected rule 12 complete+ask never applies mode.
    let mut r12 = complete_input(Decision::Ask);
    r12.mode_action = Some(IntentMode::SelfFill);
    r12.source_quote = Some("用户原话授权".into());
    let or12 = check_intent_review(&r12, &ctx(IntentMode::Ask));
    assert!(!or12.ok);
    assert_eq!(or12.apply_mode, None);
    assert_eq!(or12.apply_scope, None);
}

#[test]
fn preserved_verbatim_nonblank_applies_to_continue_ask_stop() {
    for dec in [Decision::Continue, Decision::Ask, Decision::Stop] {
        let mut m = complete_input(dec);
        m.explicit_constraints = vec![ConstraintInput {
            id: "C1".into(),
            text: "原文".into(),
        }];
        m.tasks[0].constraints = vec!["C1".into()];
        m.preserved_verbatim = vec![PreservedInput {
            constraint_id: "C1".into(),
            verbatim: " \n\t ".into(),
        }];
        let o = check_intent_review(&m, &ctx(IntentMode::Ask));
        assert!(!o.ok, "blank verbatim must reject for decision {dec:?}");
        assert!(
            o.rejected_reason
                .as_deref()
                .unwrap_or("")
                .contains("非空白")
        );
        assert!(o.rules_checked.iter().any(|r| r == "9-nonblank"));
        assert_eq!(o.apply_mode, None);
    }
}

fn base_batch() -> (BatchInput, BatchStateSnapshot) {
    let mut scopes = BTreeMap::new();
    scopes.insert("ws_1".to_string(), vec!["src/".to_string()]);
    (
        BatchInput {
            task_id: "task_1".to_string(),
            scope_id: "ws_1".to_string(),
            batch_index: 1,
            estimated_files: 1,
            estimated_loc: 10,
            paths: vec!["src/a.rs".to_string()],
            invalid_paths: vec![],
            purpose: BatchPurpose::TaskProduct,
            purpose_autonomy_enabled: true,
            has_delete_quote: false,
            delete_quote_verified: false,
        },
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
        },
    )
}

#[test]
fn batch_purpose_and_rule9_order_and_switches() {
    for (p, name) in [
        (BatchPurpose::TaskProduct, "task_product"),
        (BatchPurpose::Refactor, "refactor"),
        (BatchPurpose::Cleanup, "cleanup"),
        (BatchPurpose::Bugfix, "bugfix"),
    ] {
        assert_eq!(p.to_string(), name);
        assert_eq!(normalize_batch_purpose(&format!(" {name} ")), Some(p));
    }
    assert_eq!(normalize_batch_purpose("unknown"), None);
    assert_eq!(normalize_batch_purpose(""), None);

    assert!(check_batch_purpose_enabled(
        BatchPurpose::TaskProduct,
        false,
        false,
        false
    ));
    assert!(check_batch_purpose_enabled(
        BatchPurpose::Cleanup,
        true,
        false,
        false
    ));
    assert!(!check_batch_purpose_enabled(
        BatchPurpose::Cleanup,
        false,
        true,
        true
    ));
    assert!(check_batch_purpose_enabled(
        BatchPurpose::Refactor,
        false,
        true,
        false
    ));
    assert!(!check_batch_purpose_enabled(
        BatchPurpose::Refactor,
        true,
        false,
        true
    ));
    assert!(check_batch_purpose_enabled(
        BatchPurpose::Bugfix,
        false,
        false,
        true
    ));
    assert!(!check_batch_purpose_enabled(
        BatchPurpose::Bugfix,
        true,
        true,
        false
    ));

    // Rules 1-8 run before 9: per-batch over max_loc beats 9a.
    let (mut b, s) = base_batch();
    b.purpose_autonomy_enabled = false;
    b.has_delete_quote = true;
    b.delete_quote_verified = false;
    let (mut b9, mut s9) = (b.clone(), s.clone());
    s9.has_unresolved_task_total_exceeded = true;
    b9.estimated_loc = 9999;
    let r = check_begin_write_batch(&b9, &s9);
    assert!(
        !r.ok
            && r.rejected_reason
                .as_deref()
                .unwrap_or("")
                .contains("max_loc")
    );

    // 9a before 9b before 9c; all fixed -> ok (open_batch_id not a reject condition).
    s9.used_task_total_loc = 0;
    b9.estimated_loc = 10;
    let r9a = check_begin_write_batch(&b9, &s9);
    assert!(
        r9a.rejected_reason
            .as_deref()
            .unwrap_or("")
            .contains("自动授权已被配置关闭")
    );
    b9.purpose_autonomy_enabled = true;
    let r9b = check_begin_write_batch(&b9, &s9);
    assert!(
        r9b.rejected_reason
            .as_deref()
            .unwrap_or("")
            .contains("delete_confirmation_quote")
    );
    b9.delete_quote_verified = true;
    let r9c = check_begin_write_batch(&b9, &s9);
    assert!(
        r9c.rejected_reason
            .as_deref()
            .unwrap_or("")
            .contains("task_total_exceeded")
    );
    s9.has_unresolved_task_total_exceeded = false;
    assert!(check_begin_write_batch(&b9, &s9).ok);
    let _ = (b, s);
}

fn evidence_base() -> (EvidenceBatchSnapshot, EvidenceInput) {
    (
        EvidenceBatchSnapshot {
            current_task_id: Some("task_1".into()),
            batch_id: "b1".into(),
            batch_exists: true,
            batch_open: true,
            batch_paths: vec!["src/a.rs".into(), "src/b.rs".into()],
            estimated_loc: 100,
            purpose: BatchPurpose::TaskProduct,
            settled_actual_files: 0,
            settled_actual_loc: 0,
            limits: ScopeLimits::default(),
        },
        EvidenceInput {
            task_id: "task_1".into(),
            batch_id: "b1".into(),
            files_changed: vec!["src/a.rs".into()],
            loc_changed: 100,
            tests: vec![EvidenceTestInput {
                path: "src/a.rs".into(),
                result: "pass".into(),
                command: "cargo test".into(),
            }],
            user_waived_test: false,
            user_quote: None,
            loc_factor: 2,
            quote_verified: false,
        },
    )
}

#[test]
fn evidence_budget_projection_dedup_and_quote_confirmation() {
    let (b, mut i) = evidence_base();
    i.files_changed = vec!["src/a.rs".into(), "src/a.rs".into()];
    i.loc_changed = 1200;
    // With dedup files_changed=1 <= 40 but loc=1200 == limit (not over); set 1201 to exceed.
    i.loc_changed = 1201;
    let o = check_scope_evidence(&b, &i);
    assert!(!o.ok && o.requires_c_level);
    assert!(o.task_total_exceeded && !o.over_budget_confirmed);

    // Non-blank quote that failed wire verification still rejects.
    i.user_quote = Some("用户说可以超一点".into());
    i.quote_verified = false;
    assert!(!check_scope_evidence(&b, &i).ok);
    // Verified quote confirms budget overflow -> ok:true + over_budget_confirmed.
    i.quote_verified = true;
    let ok_o = check_scope_evidence(&b, &i);
    assert!(ok_o.ok && ok_o.over_budget_confirmed && ok_o.task_total_exceeded);
    assert!(!ok_o.waived_accepted);

    // settled_actual_files/loc projection plus dedup current files count.
    let (mut b2, i2) = evidence_base();
    b2.settled_actual_files = 39;
    b2.limits.task_total_files = 40;
    let mut inp2 = i2.clone();
    inp2.files_changed = vec!["src/a.rs".into(), "src/a.rs".into()];
    inp2.loc_changed = 100;
    let o2 = check_scope_evidence(&b2, &inp2);
    assert!(o2.ok, "39 settled + 1 dedup = 40 <= 40 must pass: {o2:?}");
    assert!(!o2.task_total_exceeded);
    b2.settled_actual_files = 40;
    let o3 = check_scope_evidence(&b2, &inp2);
    assert!(!o3.ok && o3.task_total_exceeded);
}

#[test]
fn evidence_waiver_purpose_restriction() {
    for (p, label) in [
        (BatchPurpose::Refactor, "refactor"),
        (BatchPurpose::Cleanup, "cleanup"),
        (BatchPurpose::Bugfix, "bugfix"),
    ] {
        let (mut b, mut i) = evidence_base();
        b.purpose = p;
        i.tests.clear();
        i.user_waived_test = true;
        i.user_quote = Some("用户说这批不用测".into());
        i.quote_verified = true;
        let o = check_scope_evidence(&b, &i);
        assert!(!o.ok && o.requires_c_level);
        let reason = o.rejected_reason.as_deref().unwrap_or("");
        assert!(reason.contains(label), "{reason}");
        assert!(
            reason.contains("B 级重构/清理/修 bug 不接受测试豁免"),
            "{reason}"
        );
    }
    let (b, mut i) = evidence_base();
    i.tests.clear();
    i.user_waived_test = true;
    i.user_quote = Some("用户说这批不用测".into());
    i.quote_verified = true;
    let ok_o = check_scope_evidence(&b, &i);
    assert!(ok_o.ok && ok_o.waived_accepted);
    i.quote_verified = false;
    assert!(!check_scope_evidence(&b, &i).ok);
}

#[test]
fn budget_totals_and_stop_blocking_kinds() {
    assert_eq!(count_budget_totals(&[]), (0, 0, 0, 0));
    let rows = [(true, 2, 30), (false, 3, 50), (true, 1, 20), (false, 1, 5)];
    assert_eq!(count_budget_totals(&rows), (3, 50, 7, 105));
    assert_eq!(count_budget_totals(&[(true, 4, 90)]), (4, 90, 4, 90));

    for k in ["out_of_scope", "unbatched_write", "task_total_exceeded"] {
        assert!(check_is_stop_blocking_violation_kind(k), "{k}");
    }
    for k in [
        "loc_deviation",
        "estimate_exceeded",
        "deny_action:git_push",
        "other",
    ] {
        assert!(!check_is_stop_blocking_violation_kind(k), "{k}");
    }
}

#[test]
fn violation_resolutions_one_way_rules_and_timestamp_guard() {
    let scope_paths = vec!["src/".to_string()];
    let settled = vec![
        SettledFileRecord {
            path: "src/late.rs".into(),
            recorded_at: 500,
            begin_at: 500,
        },
        SettledFileRecord {
            path: "src/early.rs".into(),
            recorded_at: 100,
            begin_at: 100,
        },
        SettledFileRecord {
            path: "other/tracked.rs".into(),
            recorded_at: 600,
            begin_at: 600,
        },
        SettledFileRecord {
            path: "src/oldbatch.rs".into(),
            recorded_at: 900,
            begin_at: 300,
        },
    ];
    let settled_batch_ids = vec!["batch_settled_ok".to_string()];
    let items = vec![
        ViolationResolutionItem {
            kind: "out_of_scope".into(),
            path: Some("src/in.rs".into()),
            at: 1000,
            resolved: false,
            batch_id: None,
        },
        ViolationResolutionItem {
            kind: "out_of_scope".into(),
            path: Some("other/tracked.rs".into()),
            at: 550,
            resolved: false,
            batch_id: None,
        },
        ViolationResolutionItem {
            kind: "out_of_scope".into(),
            path: Some("other/tracked.rs".into()),
            at: 700,
            resolved: false,
            batch_id: None,
        },
        ViolationResolutionItem {
            kind: "out_of_scope".into(),
            path: Some("other/never.rs".into()),
            at: 100,
            resolved: false,
            batch_id: None,
        },
        ViolationResolutionItem {
            kind: "unbatched_write".into(),
            path: Some("src/late.rs".into()),
            at: 500,
            resolved: false,
            batch_id: None,
        },
        ViolationResolutionItem {
            kind: "unbatched_write".into(),
            path: Some("src/early.rs".into()),
            at: 200,
            resolved: false,
            batch_id: None,
        },
        ViolationResolutionItem {
            kind: "deny_action:git_push".into(),
            path: None,
            at: 100,
            resolved: false,
            batch_id: None,
        },
        ViolationResolutionItem {
            kind: "loc_deviation".into(),
            path: None,
            at: 100,
            resolved: false,
            batch_id: None,
        },
        ViolationResolutionItem {
            kind: "estimate_exceeded".into(),
            path: None,
            at: 100,
            resolved: false,
            batch_id: None,
        },
        ViolationResolutionItem {
            kind: "task_total_exceeded".into(),
            path: None,
            at: 100,
            resolved: false,
            batch_id: None,
        },
        ViolationResolutionItem {
            kind: "loc_deviation".into(),
            path: None,
            at: 100,
            resolved: true,
            batch_id: None,
        },
        ViolationResolutionItem {
            kind: "out_of_scope".into(),
            path: None,
            at: 100,
            resolved: false,
            batch_id: None,
        },
        ViolationResolutionItem {
            kind: "unbatched_write".into(),
            path: Some("src/oldbatch.rs".into()),
            at: 500,
            resolved: false,
            batch_id: None,
        },
        ViolationResolutionItem {
            kind: "task_total_exceeded".into(),
            path: None,
            at: 100,
            resolved: false,
            batch_id: Some("batch_settled_ok".into()),
        },
        ViolationResolutionItem {
            kind: "task_total_exceeded".into(),
            path: None,
            at: 100,
            resolved: false,
            batch_id: Some("batch_still_open".into()),
        },
        ViolationResolutionItem {
            kind: "task_total_exceeded".into(),
            path: None,
            at: 100,
            resolved: true,
            batch_id: Some("batch_still_open".into()),
        },
    ];
    let out = normalize_violation_resolutions(&items, &scope_paths, &settled, &settled_batch_ids);
    assert_eq!(out.len(), items.len());
    assert_eq!(
        out,
        vec![
            true, true, false, false, true, false, true, true, false, false, true, false, false,
            true, false, true
        ]
    );
    for (got, item) in out.iter().zip(items.iter()) {
        assert!(
            !item.resolved || *got,
            "one-way resolution never flips resolved:true back to false"
        );
    }
}

fn fix2_p2_2_paths(n: usize, tag: &str) -> Vec<String> {
    (0..n).map(|i| format!("src/{tag}_{i}.rs")).collect()
}

#[test]
fn fix2_p2_2_rule6_must_reduce_to_clamped_and_verbatim_executable() {
    let (mut inp, mut snap) = base_batch();
    snap.used_task_total_files = 37;
    snap.used_task_total_loc = 10;
    inp.estimated_files = 5;
    inp.estimated_loc = 20;
    inp.paths = fix2_p2_2_paths(5, "cf");
    let out = check_begin_write_batch(&inp, &snap);
    assert!(!out.ok, "files_over rule 6 must reject");
    let mrt = out
        .must_reduce_to
        .clone()
        .expect("rule 6 returns must_reduce_to");
    assert_eq!(
        mrt.estimated_loc, snap.limits.max_loc,
        "rem_loc 1190 clamped"
    );
    assert_eq!(mrt.estimated_files, 3);
    assert!(mrt.estimated_files >= 1 && mrt.estimated_files <= snap.limits.max_files);
    assert!(
        out.rejected_reason
            .as_deref()
            .unwrap_or("")
            .contains("超过上限")
    );
    let mut fill = inp.clone();
    fill.estimated_files = mrt.estimated_files;
    fill.estimated_loc = mrt.estimated_loc;
    fill.paths = inp
        .paths
        .iter()
        .take(mrt.estimated_files as usize)
        .cloned()
        .collect();
    let out2 = check_begin_write_batch(&fill, &snap);
    assert!(
        out2.ok,
        "case1 verbatim mrt fill with paths<=est_files must pass: {:?}",
        out2.rejected_reason
    );

    let (mut inp_b, mut snap_b) = base_batch();
    snap_b.used_task_total_files = 0;
    snap_b.used_task_total_loc = 1190;
    inp_b.estimated_files = 2;
    inp_b.estimated_loc = 20;
    inp_b.paths = fix2_p2_2_paths(2, "cl");
    let out_b = check_begin_write_batch(&inp_b, &snap_b);
    assert!(!out_b.ok, "loc_over rule 6 must reject");
    let mrt_b = out_b
        .must_reduce_to
        .clone()
        .expect("loc_over rule 6 returns must_reduce_to");
    assert_eq!(mrt_b.estimated_files, snap_b.limits.max_files);
    assert_eq!(mrt_b.estimated_loc, 10);
    let mut fill_b = inp_b.clone();
    fill_b.estimated_files = mrt_b.estimated_files;
    fill_b.estimated_loc = mrt_b.estimated_loc;
    fill_b.paths = fix2_p2_2_paths(mrt_b.estimated_files as usize, "cl_fill");
    let out_b2 = check_begin_write_batch(&fill_b, &snap_b);
    assert!(
        out_b2.ok,
        "case2 verbatim mrt fill with paths<=est_files must pass: {:?}",
        out_b2.rejected_reason
    );
}

#[test]
fn fix2_p2_2_rule6_rem_files_zero_exhaustion_marker_and_guidance() {
    let (mut inp, mut snap) = base_batch();
    snap.used_task_total_files = snap.limits.task_total_files;
    snap.used_task_total_loc = 100;
    inp.estimated_files = 1;
    inp.estimated_loc = 10;
    inp.paths = vec!["src/only.rs".to_string()];
    let out = check_begin_write_batch(&inp, &snap);
    assert!(!out.ok);
    let mrt = out
        .must_reduce_to
        .clone()
        .expect("rem_files==0 returns Some exhaustion marker");
    assert_eq!(mrt.estimated_files, 0);
    assert_eq!(mrt.estimated_loc, snap.limits.max_loc);
    let reason = out.rejected_reason.as_deref().unwrap_or("");
    assert!(reason.contains("超过上限"), "{reason}");
    assert!(reason.contains("user_quote"), "{reason}");
    assert!(reason.contains("C"), "{reason}");
    assert!(
        reason.contains("open") || reason.contains("结清"),
        "{reason}"
    );
    assert!(
        reason.contains("耗尽") && reason.contains("不可直接照填"),
        "{reason}"
    );
    assert!(
        !reason.contains("大于最大可放行 estimated_files"),
        "must not mislead reducing paths to 0: {reason}"
    );
    assert!(
        !reason.contains("拆批"),
        "no split-batch hint at 0 files: {reason}"
    );
}

#[test]
fn fix2_p2_2_control_small_remaining_unchanged() {
    let (mut inp, mut snap) = base_batch();
    snap.used_task_total_files = 36;
    snap.used_task_total_loc = 1080;
    inp.estimated_files = 12;
    inp.estimated_loc = 120;
    inp.paths = fix2_p2_2_paths(12, "small");
    let out = check_begin_write_batch(&inp, &snap);
    assert!(!out.ok);
    let mrt = out.must_reduce_to.clone().unwrap();
    assert_eq!(mrt.estimated_files, 4);
    assert_eq!(mrt.estimated_loc, 120);
    let reason = out.rejected_reason.unwrap();
    assert!(reason.contains("拆批"), "{reason}");
    assert!(!reason.contains("额度耗尽"), "{reason}");
    let mut fill = inp.clone();
    fill.estimated_files = mrt.estimated_files;
    fill.estimated_loc = mrt.estimated_loc;
    fill.paths = inp.paths.iter().take(4).cloned().collect();
    let out2 = check_begin_write_batch(&fill, &snap);
    assert!(out2.ok, "{:?}", out2.rejected_reason);
}

mod fix3_regression_tests {
    use super::*;

    #[test]
    fn fix3_p2_1_loc_overdrawn_reason_marks_nonfillable_and_real_tool_outlets() {
        let (mut inp, mut snap) = base_batch();
        snap.limits.task_total_loc = 150;
        snap.limits.max_loc = 50;
        snap.used_task_total_files = 0;
        snap.used_task_total_loc = 200;
        inp.estimated_files = 1;
        inp.estimated_loc = 10;
        inp.paths = vec!["src/over.rs".to_string()];
        let out = check_begin_write_batch(&inp, &snap);
        assert!(!out.ok, "loc overdrawn before batch must reject rule 6");
        let mrt = out
            .must_reduce_to
            .clone()
            .expect("rule 6 overdrawn returns Some status summary marker");
        assert_eq!(
            mrt.estimated_loc, 0,
            "saturating rem_loc is 0 when overdrawn"
        );
        assert!(mrt.estimated_files >= 1, "rem_files stays sufficient");
        let reason = out.rejected_reason.as_deref().unwrap_or("");
        for token in [
            "不可直接照填",
            "透支",
            "record_scope_evidence",
            "declare_write_scope",
            "user_quote",
            "C",
            "open",
            "结清",
            "begin_write_batch 无 user_quote",
        ] {
            assert!(
                reason.contains(token),
                "missing token {token:?} in: {reason}"
            );
        }
        assert!(
            reason.contains("仍超上限") || reason.contains("超过上限"),
            "{reason}"
        );
        assert!(
            !reason.contains("拆批"),
            "must not suggest split batch when overdrawn: {reason}"
        );
        assert!(
            !reason.contains("大于最大可放行 estimated_files"),
            "must not suggest shrinking to mrt estimated_files when overdrawn: {reason}"
        );
        let mut verbatim_try = inp.clone();
        verbatim_try.estimated_files = mrt.estimated_files;
        verbatim_try.estimated_loc = mrt.estimated_loc;
        let verbatim_out = check_begin_write_batch(&verbatim_try, &snap);
        assert!(
            !verbatim_out.ok,
            "verbatim fill of summary marker while overdrawn must still reject (proves non-fillable)"
        );
    }

    #[test]
    fn fix3_p2_1_at_limit_boundary_remains_verbatim_fillable() {
        let (mut inp, mut snap) = base_batch();
        snap.limits.task_total_loc = 150;
        snap.used_task_total_files = 0;
        snap.used_task_total_loc = 150;
        inp.estimated_files = 12;
        inp.estimated_loc = 10;
        inp.paths = fix2_p2_2_paths(15, "atlim");
        let out = check_begin_write_batch(&inp, &snap);
        assert!(
            !out.ok,
            "at-limit plus positive est_loc must trigger rule 6 reject"
        );
        let mrt = out
            .must_reduce_to
            .clone()
            .expect("rule 6 at-limit boundary returns Some(reduce)");
        assert_eq!(mrt.estimated_loc, 0, "rem_loc==0 clamps estimated_loc to 0");
        assert_eq!(
            mrt.estimated_files, 12,
            "rem_files=40 clamps to max_files=12"
        );
        let reason = out.rejected_reason.as_deref().unwrap_or("");
        assert!(
            !reason.contains("不可直接照填"),
            "at-limit boundary is verbatim-fillable and must not be marked non-fillable: {reason}"
        );
        assert!(
            reason.contains("超过上限"),
            "rule 6 over-limit reason preserved: {reason}"
        );
        let mut fill = inp.clone();
        fill.estimated_files = mrt.estimated_files;
        fill.estimated_loc = mrt.estimated_loc;
        fill.paths = inp
            .paths
            .iter()
            .take(mrt.estimated_files as usize)
            .cloned()
            .collect();
        let out2 = check_begin_write_batch(&fill, &snap);
        assert!(
            out2.ok,
            "verbatim fill at before_loc==task_total_loc boundary must pass: {:?}",
            out2.rejected_reason
        );
    }
}

mod fix4_regression_tests {
    use super::*;

    fn fix4_assert_nonfill_tokens(reason: &str) {
        for token in [
            "不可直接照填",
            "record_scope_evidence",
            "declare_write_scope",
            "user_quote",
            "C",
            "open",
            "结清",
            "begin_write_batch 无 user_quote",
        ] {
            assert!(
                reason.contains(token),
                "missing {token:?} in reason: {reason}"
            );
        }
        assert!(
            !reason.contains("拆批"),
            "non-fillable must not suggest split batch: {reason}"
        );
        assert!(
            !reason.contains("大于最大可放行 estimated_files"),
            "non-fillable must not suggest shrinking to mrt: {reason}"
        );
    }

    #[test]
    fn fix4_p2_1_zero_max_files_nonfillable_grid_and_combined_reasons() {
        let (mut inp, mut snap) = base_batch();
        snap.limits.max_files = 0;
        snap.limits.task_total_files = 40;
        snap.used_task_total_files = 2;
        snap.limits.task_total_loc = 100;
        snap.used_task_total_loc = 0;
        snap.limits.max_loc = 400;
        inp.estimated_files = 0;
        inp.estimated_loc = 120;
        inp.paths = fix2_p2_2_paths(3, "zmf0");
        let out = check_begin_write_batch(&inp, &snap);
        assert!(!out.ok, "rule 6 loc_over must reject at max_files=0");
        let mrt = out.must_reduce_to.clone().expect("rule 6 returns Some mrt");
        assert_eq!(
            mrt.estimated_files, 0,
            "min(rem_files, max_files) at max_files=0 is 0"
        );
        let rem_loc_expected = snap.limits.task_total_loc - snap.used_task_total_loc;
        assert_eq!(
            mrt.estimated_loc,
            rem_loc_expected.min(snap.limits.max_loc),
            "min(rem_loc=100, max_loc=400) is 100"
        );
        let reason = out.rejected_reason.as_deref().unwrap_or("");
        fix4_assert_nonfill_tokens(reason);
        assert!(reason.contains("max_files"), "{reason}");
        assert!(reason.contains("超每批上限"), "{reason}");

        let mut refill = inp.clone();
        refill.estimated_files = mrt.estimated_files;
        refill.estimated_loc = mrt.estimated_loc;
        refill.paths = vec!["src/keep_one.rs".to_string()];
        let refill_out = check_begin_write_batch(&refill, &snap);
        assert!(
            !refill_out.ok,
            "filling summary mrt with 1 non-empty path must still reject"
        );
        assert!(
            refill_out
                .rejected_reason
                .as_deref()
                .unwrap_or("")
                .contains("低于本批 paths"),
            "rule 8 rejects mrt.estimated_files=0 with 1 path: {:?}",
            refill_out.rejected_reason
        );

        let mut est1 = inp.clone();
        est1.estimated_files = 1;
        est1.estimated_loc = 10;
        est1.paths = vec!["src/one.rs".to_string()];
        let est1_out = check_begin_write_batch(&est1, &snap);
        assert!(
            !est1_out.ok,
            "est_files=1 at max_files=0 rejected by rule 5"
        );
        assert!(est1_out.must_reduce_to.is_none(), "rule 5 gives mrt None");
        assert!(
            est1_out
                .rejected_reason
                .as_deref()
                .unwrap_or("")
                .contains("超过每批上限 max_files=0"),
            "{:?}",
            est1_out.rejected_reason
        );

        let mut s_both_f = snap.clone();
        s_both_f.used_task_total_files = s_both_f.limits.task_total_files;
        let o_both_f = check_begin_write_batch(&inp, &s_both_f);
        assert!(!o_both_f.ok && o_both_f.must_reduce_to.is_some());
        let r_both_f = o_both_f.rejected_reason.as_deref().unwrap_or("");
        fix4_assert_nonfill_tokens(r_both_f);
        assert!(
            r_both_f.contains("耗尽") && r_both_f.contains("不可直接照填"),
            "{r_both_f}"
        );

        let mut s_both_l = snap.clone();
        s_both_l.used_task_total_loc = 120;
        let mut inp_both_l = inp.clone();
        inp_both_l.estimated_loc = 10;
        let o_both_l = check_begin_write_batch(&inp_both_l, &s_both_l);
        assert!(!o_both_l.ok && o_both_l.must_reduce_to.is_some());
        let r_both_l = o_both_l.rejected_reason.as_deref().unwrap_or("");
        fix4_assert_nonfill_tokens(r_both_l);
        assert!(
            r_both_l.contains("透支") && r_both_l.contains("不可直接照填"),
            "{r_both_l}"
        );

        let tl = 100u64;
        let tf = 40u64;
        let bl_set = [0u64, tl - 1, tl, tl + 1];
        let bf_set = [0u64, 39u64, 40u64];
        let mf_set = [0u64, 1u64, 2u64, 12u64];
        let ml_set = [0u64, 50u64, 400u64];
        let triples: [(u64, u64, usize); 29] = [
            (0, 0, 0),
            (0, 0, 1),
            (0, 0, 3),
            (0, 1, 0),
            (0, 1, 1),
            (0, 49, 2),
            (0, 50, 3),
            (0, 100, 1),
            (0, 400, 0),
            (0, 400, 4),
            (1, 0, 0),
            (1, 0, 1),
            (1, 0, 2),
            (1, 1, 1),
            (1, 50, 1),
            (1, 50, 3),
            (1, 120, 2),
            (1, 400, 1),
            (2, 0, 1),
            (2, 0, 2),
            (2, 50, 2),
            (2, 120, 3),
            (2, 400, 2),
            (12, 0, 1),
            (12, 50, 12),
            (12, 400, 13),
            (2, 50, 1),
            (1, 120, 1),
            (0, 120, 3),
        ];
        let mut total = 0u64;
        let mut rule6_cnt = 0u64;
        let mut vf_true_refill_ok = 0u64;
        let mut vf_false_cnt = 0u64;
        let mut mf0_rule6_cnt = 0u64;
        for mf in mf_set {
            for ml in ml_set {
                for bf in bf_set {
                    for bl in bl_set {
                        for &(ef, el, plen) in &triples {
                            if ef > mf || el > ml {
                                continue;
                            }
                            total += 1;
                            let (mut input, mut sn) = base_batch();
                            sn.limits.max_files = mf;
                            sn.limits.max_loc = ml;
                            sn.limits.task_total_files = tf;
                            sn.limits.task_total_loc = tl;
                            sn.used_task_total_files = bf;
                            sn.used_task_total_loc = bl;
                            input.estimated_files = ef;
                            input.estimated_loc = el;
                            input.paths = fix2_p2_2_paths(plen, "grid");
                            let out = check_begin_write_batch(&input, &sn);
                            let sum_f = bf.saturating_add(ef);
                            let sum_l = bl.saturating_add(el);
                            let r6 = sum_f > tf || sum_l > tl;
                            let exp_ok = !r6 && ef >= plen as u64;
                            assert_eq!(
                                out.ok, exp_ok,
                                "ok oracle mf={mf} ml={ml} bf={bf} bl={bl} ef={ef} el={el} plen={plen}"
                            );
                            assert_eq!(out.must_reduce_to.is_some(), r6, "mrt Some iff rule 6");
                            if !r6 {
                                continue;
                            }
                            rule6_cnt += 1;
                            if mf == 0 {
                                mf0_rule6_cnt += 1;
                            }
                            let mrt = out.must_reduce_to.clone().unwrap();
                            let rem_f = tf.saturating_sub(bf);
                            let rem_l = tl.saturating_sub(bl);
                            assert_eq!(mrt.estimated_files, rem_f.min(mf), "mrt files formula");
                            assert_eq!(mrt.estimated_loc, rem_l.min(ml), "mrt loc formula");
                            let reason = out.rejected_reason.as_deref().unwrap_or("");
                            let vf = rem_f >= 1 && bl <= tl && mf >= 1;
                            assert_eq!(
                                reason.contains("不可直接照填"),
                                !vf,
                                "non-fillable marker must match !vf: mf={mf} ml={ml} bf={bf} bl={bl} reason={reason}"
                            );
                            if vf {
                                assert!(
                                    mrt.estimated_files >= 1,
                                    "vf implies mrt.estimated_files>=1"
                                );
                            } else {
                                vf_false_cnt += 1;
                                fix4_assert_nonfill_tokens(reason);
                                assert_eq!(
                                    reason.contains("耗尽"),
                                    rem_f == 0,
                                    "rem_files==0 segment iff: {reason}"
                                );
                                assert_eq!(
                                    reason.contains("透支"),
                                    bl > tl,
                                    "before_loc>limit segment iff: {reason}"
                                );
                                assert_eq!(
                                    reason.contains(
                                        "每批有效 max_files 上限为 0（任何非空批 estimated_files >= 1 均超每批上限）；"
                                    ),
                                    mf == 0,
                                    "max_files==0 segment iff: {reason}"
                                );
                            }
                            if vf && plen >= 1 {
                                let take_n = (plen as u64).min(mrt.estimated_files);
                                assert!(take_n >= 1, "vf refill prefix non-empty");
                                let mut fill = input.clone();
                                fill.estimated_files = mrt.estimated_files;
                                fill.estimated_loc = mrt.estimated_loc;
                                fill.paths =
                                    input.paths.iter().take(take_n as usize).cloned().collect();
                                assert_eq!(fill.paths.len() as u64, take_n);
                                let out2 = check_begin_write_batch(&fill, &sn);
                                assert!(
                                    out2.ok,
                                    "vf refill must pass with 7/9 premises: mf={mf} ml={ml} bf={bf} bl={bl} mrt={mrt:?} reason={:?}",
                                    out2.rejected_reason
                                );
                                vf_true_refill_ok += 1;
                            }
                        }
                    }
                }
            }
        }
        println!(
            "FIX4_GRID total={total} rule6={rule6_cnt} vf_true_refill_ok={vf_true_refill_ok} vf_false={vf_false_cnt} mf0_rule6={mf0_rule6_cnt}"
        );
        assert!(total > 0, "grid must not be vacuous");
        assert!(rule6_cnt > 0, "rule 6 branch must be populated");
        assert!(vf_true_refill_ok > 0, "vf refill branch must be populated");
        assert!(vf_false_cnt > 0, "non-vf branch must be populated");
        assert!(
            mf0_rule6_cnt > 0,
            "max_files=0 rule 6 branch must be populated"
        );
    }

    #[test]
    fn fix4_p2_1_positive_controls_maxf1_and_maxloc0_refill_ok() {
        let (mut inp, mut snap) = base_batch();
        snap.limits.max_files = 1;
        snap.limits.max_loc = 400;
        snap.limits.task_total_files = 5;
        snap.used_task_total_files = 0;
        snap.limits.task_total_loc = 100;
        snap.used_task_total_loc = 0;
        inp.estimated_files = 1;
        inp.estimated_loc = 150;
        inp.paths = fix2_p2_2_paths(3, "mf1");
        let out = check_begin_write_batch(&inp, &snap);
        assert!(!out.ok, "max_files=1 loc_over must reject rule 6");
        let reason = out.rejected_reason.as_deref().unwrap_or("");
        assert!(
            !reason.contains("不可直接照填"),
            "max_files=1 must stay fillable: {reason}"
        );
        let mrt = out.must_reduce_to.clone().expect("rule 6 mrt");
        assert_eq!(mrt.estimated_files, 1);
        assert_eq!(mrt.estimated_loc, 100);
        let mut fill = inp.clone();
        fill.estimated_files = mrt.estimated_files;
        fill.estimated_loc = mrt.estimated_loc;
        fill.paths = inp.paths.iter().take(1).cloned().collect();
        let out2 = check_begin_write_batch(&fill, &snap);
        assert!(
            out2.ok,
            "max_files=1 verbatim refill must pass: {:?}",
            out2.rejected_reason
        );

        let (mut inp_c, mut snap_c) = base_batch();
        snap_c.limits.max_files = 12;
        snap_c.limits.max_loc = 0;
        snap_c.limits.task_total_files = 5;
        snap_c.used_task_total_files = 4;
        snap_c.limits.task_total_loc = 100;
        snap_c.used_task_total_loc = 100;
        inp_c.estimated_files = 2;
        inp_c.estimated_loc = 0;
        inp_c.paths = fix2_p2_2_paths(3, "ml0");
        let out_c = check_begin_write_batch(&inp_c, &snap_c);
        assert!(!out_c.ok, "files_over must trigger rule 6 at max_loc=0");
        let rc = out_c.rejected_reason.as_deref().unwrap_or("");
        assert!(rc.contains("文件数") && rc.contains("超过上限"), "{rc}");
        assert!(
            !rc.contains("不可直接照填"),
            "max_loc=0 with files_over is fillable: {rc}"
        );
        let mrt_c = out_c.must_reduce_to.clone().expect("rule 6 mrt");
        assert_eq!(mrt_c.estimated_files, 1);
        assert_eq!(mrt_c.estimated_loc, 0);
        let mut fill_c = inp_c.clone();
        fill_c.estimated_files = mrt_c.estimated_files;
        fill_c.estimated_loc = mrt_c.estimated_loc;
        fill_c.paths = inp_c.paths.iter().take(1).cloned().collect();
        let out_c2 = check_begin_write_batch(&fill_c, &snap_c);
        assert!(
            out_c2.ok,
            "max_loc=0 est_loc=0 refill must pass: {:?}",
            out_c2.rejected_reason
        );

        let (mut inp5, mut snap5) = base_batch();
        snap5.limits.max_files = 12;
        inp5.estimated_files = 13;
        inp5.paths = fix2_p2_2_paths(1, "r5");
        let out5 = check_begin_write_batch(&inp5, &snap5);
        assert!(!out5.ok && out5.must_reduce_to.is_none(), "rule 5 mrt None");
    }
}
