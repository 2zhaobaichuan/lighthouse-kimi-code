mod l06_support;
mod l07_support;
mod l14_support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use l06_support::{
    add_registered_session, append_tool_call, default_goal_id, mk_session, now_ms, write_text,
};
use l07_support::FakeRunner;
use l14_support::{GRANT_TOOL, L14Fixture, PREFIXED_CONT_TOOL, RULE2_MSG};
use lh_core::caller::CallerMatcher;
use lh_core::continuation::{STOP_CONDITIONS_ENUM, tool_record_continuation_directive};
use lh_core::state_v4::sha256_hex;
use lh_core::tools::dispatch_tool;
use lh_core::{
    Goal, UpdateOptions, UpsertGoalOptions, load_state, record_subagent_start, save_state,
    update_state, upsert_goal,
};
use serde_json::{Value, json};

fn keys_sorted(v: &Value) -> Vec<String> {
    let mut k: Vec<String> = v.as_object().expect("object").keys().cloned().collect();
    k.sort();
    k
}

fn assert_six_keys(v: &Value) {
    assert_eq!(
        keys_sorted(v),
        vec![
            "audit_file",
            "directive_id",
            "effective",
            "ok",
            "rejected_reason",
            "status"
        ]
    );
}

fn assert_rejected_6(v: &Value) {
    assert_six_keys(v);
    assert_eq!(v["ok"], json!(false));
    assert_eq!(v["status"], json!("rejected"));
    assert_eq!(v["effective"], json!(false));
    assert!(v["rejected_reason"].is_string(), "reason: {v}");
    assert_eq!(v["audit_file"], Value::Null);
    assert!(
        v["directive_id"].is_string() || v["directive_id"].is_null(),
        "directive_id type"
    );
}

fn assert_nine_keys(c: &Value) {
    assert_eq!(
        keys_sorted(c),
        vec![
            "directive_id",
            "goal_id",
            "issued_at",
            "mode",
            "scope",
            "source_quote",
            "source_session_id",
            "status",
            "stop_conditions"
        ]
    );
}

fn assert_state_goals_equal(fx: &L14Fixture, before: &std::collections::BTreeMap<String, Goal>) {
    let now = load_state(&fx.paths()).unwrap();
    assert_eq!(&now.goals, before, "state.goals must be unchanged");
}

#[test]
fn l14_tool_01_grant_nine_keys_directive_id_and_audit() {
    let fx = L14Fixture::new("tool01");
    let quote = "一直推进直到本次额度耗尽或意外中断";
    let args = {
        fx.seed_quote_as_user_prompt(quote);
        fx.grant_args(quote)
    };
    let out = fx.grant_tool(&args);
    assert_six_keys(&out);
    assert_eq!(out["ok"], json!(true), "{out}");
    assert_eq!(out["status"], json!("active"));
    assert_eq!(out["effective"], json!(true));
    assert_eq!(out["rejected_reason"], Value::Null);

    let st = load_state(&fx.paths()).unwrap();
    assert_eq!(st.version, 4);
    let stored = st.goals[&fx.gid].get("continuation").unwrap().clone();
    assert_nine_keys(&stored);
    assert_eq!(stored["goal_id"], json!(fx.gid));
    assert_eq!(stored["status"], json!("active"));
    assert_eq!(stored["mode"], json!("until_done"));
    assert_eq!(stored["scope"], args["scope"]);
    assert_eq!(stored["stop_conditions"], args["stop_conditions"]);
    assert_eq!(stored["source_quote"], json!(quote));
    assert_eq!(stored["source_session_id"], json!(fx.sid));
    let issued = stored["issued_at"].as_i64().unwrap();
    assert!(issued > 1_600_000_000_000);
    let hex = sha256_hex(format!("{}{}{}", fx.gid, issued, quote).as_bytes());
    assert_eq!(stored["directive_id"], json!(&hex[..16]));
    assert_eq!(out["directive_id"], stored["directive_id"]);

    let af = out["audit_file"].as_str().unwrap();
    assert!(af.starts_with(".lighthouse/governance/") && af.ends_with(".json"));
    let real_path = fx.project_root().join(af);
    assert!(
        real_path.is_file(),
        "audit file exists: {}",
        real_path.display()
    );
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(&real_path).unwrap()).unwrap();
    assert_eq!(doc["kind"], json!("record_continuation_directive"));
    assert_eq!(doc["action"], json!("grant"));
    assert_eq!(doc["session_id"], json!(fx.sid));
    assert_eq!(doc["goal_id"], json!(fx.gid));
    assert_eq!(doc["args"], args);
    assert_eq!(doc["source_quote"], json!(quote));
    assert_eq!(doc["continuation"], stored);
    assert_eq!(doc["previous_directive_id"], Value::Null);
    assert_eq!(doc["rejected"], json!(false));
    assert_eq!(doc["caller_agent"], json!("main"));
    assert_eq!(doc["at"], json!(issued));
}

#[test]
fn l14_tool_02_regrant_overwrite_and_revoke_preserves_eight_keys() {
    let fx = L14Fixture::new("tool02");
    let out1 = fx.grant_tool(&{
        fx.seed_quote_as_user_prompt("第一段持续指令原话 A");
        fx.grant_args("第一段持续指令原话 A")
    });
    assert_eq!(out1["ok"], json!(true));
    let cont1 = fx.cont_in_state().unwrap();

    thread::sleep(Duration::from_millis(5));
    let out2 = fx.grant_tool(&{
        fx.seed_quote_as_user_prompt("第二段覆盖指令原话 B");
        fx.grant_args("第二段覆盖指令原话 B")
    });
    assert_eq!(out2["ok"], json!(true));
    let cont2 = fx.cont_in_state().unwrap();
    assert_nine_keys(&cont2);
    assert_ne!(cont1["directive_id"], cont2["directive_id"]);
    assert_eq!(cont2["source_quote"], json!("第二段覆盖指令原话 B"));
    let doc2: Value = serde_json::from_str(
        &std::fs::read_to_string(fx.project_root().join(out2["audit_file"].as_str().unwrap()))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(doc2["previous_directive_id"], cont1["directive_id"]);

    let rev_quote = "用户新指令：先问我再继续";
    let mut rev_args = {
        fx.seed_quote_as_user_prompt(rev_quote);
        fx.grant_args(rev_quote)
    };
    rev_args["action"] = json!("revoke");
    rev_args.as_object_mut().unwrap().remove("mode");
    rev_args.as_object_mut().unwrap().remove("scope");
    rev_args.as_object_mut().unwrap().remove("stop_conditions");
    let rev_out = fx.grant_tool(&rev_args);
    assert_six_keys(&rev_out);
    assert_eq!(rev_out["ok"], json!(true), "{rev_out}");
    assert_eq!(rev_out["status"], json!("revoked"));
    assert_eq!(rev_out["effective"], json!(false));
    assert_eq!(rev_out["directive_id"], cont2["directive_id"]);

    let cont_after_rev = fx.cont_in_state().unwrap();
    assert_nine_keys(&cont_after_rev);
    assert_eq!(cont_after_rev["status"], json!("revoked"));
    for k in cont2.as_object().unwrap().keys() {
        if k == "status" {
            continue;
        }
        assert_eq!(&cont_after_rev[k], &cont2[k], "field {k} preserved");
    }
    let doc_rev: Value = serde_json::from_str(
        &std::fs::read_to_string(
            fx.project_root()
                .join(rev_out["audit_file"].as_str().unwrap()),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(doc_rev["source_quote"], json!(rev_quote));
    assert_eq!(doc_rev["previous_directive_id"], cont2["directive_id"]);
    assert_eq!(doc_rev["action"], json!("revoke"));

    // Already revoked -> second revoke fails, state.json bytes unchanged.
    let bytes_before = fx.state_json_bytes();
    let rev_out2 = fx.grant_tool(&rev_args);
    assert_rejected_6(&rev_out2);
    assert_eq!(fx.state_json_bytes(), bytes_before);

    // Fresh goal with no continuation -> revoke fails.
    let fx_none = L14Fixture::new("tool02-none");
    let none_rev = fx_none.grant_tool(&rev_args_for_other(&fx_none));
    assert_rejected_6(&none_rev);
}

fn rev_args_for_other(fx: &L14Fixture) -> Value {
    json!({
        "session_id": fx.sid, "goal_id": fx.gid, "action": "revoke",
        "source_quote": "尝试撤销不存在的持续指令"
    })
}

#[test]
fn l14_tool_03_upsert_goal_and_switch_preserve_continuation() {
    let fx = L14Fixture::new("tool03");
    let g = fx.grant_tool(&{
        fx.seed_quote_as_user_prompt("一直推进本目标直到完成或额度耗尽");
        fx.grant_args("一直推进本目标直到完成或额度耗尽")
    });
    assert_eq!(g["ok"], json!(true));
    let cont_before = fx.cont_in_state().unwrap();

    let mut st = load_state(&fx.paths()).unwrap();
    let gid_for_upsert = fx.gid.clone();
    let root_str = project_root_str(&fx);
    upsert_goal(
        &mut st,
        UpsertGoalOptions {
            id: &gid_for_upsert,
            project_root: &root_str,
            session_id: Some(&fx.sid),
            title: Some("新标题 B"),
            objective: Some("新说明 B"),
            archive_path: None,
            allow_nested_root_migration: false,
            now_ms: now_ms(),
        },
    )
    .unwrap();
    save_state(&fx.paths(), &st).unwrap();
    assert_eq!(fx.cont_in_state().unwrap(), cont_before);

    for dirs in [
        Value::String("- 本轮普通临时指令：先检查接口签名".into()),
        Value::Null,
    ] {
        let mut sargs = fx.switch_args("toolchain", "await_user", true);
        if !dirs.is_null() {
            sargs["user_directives"] = dirs;
        }
        let out = fx.switch(&sargs);
        assert_eq!(out["resume_decision"]["basis"], json!("directive"), "{out}");
        assert_eq!(out["resume_decision"]["proceed"], json!(true));
        assert_eq!(
            out["resume_decision"]["directive_id"],
            cont_before["directive_id"]
        );
    }
    assert_eq!(fx.cont_in_state().unwrap(), cont_before);
}

fn project_root_str(fx: &L14Fixture) -> String {
    fx.fx.project.clone()
}

#[test]
fn l14_val_01_grant_field_matrix_neg_and_pos() {
    let fx = L14Fixture::new("val01");
    let base = {
        fx.seed_quote_as_user_prompt("规则3机械校验测试原话");
        fx.grant_args("规则3机械校验测试原话")
    };
    let mut negs: Vec<Value> = Vec::new();

    // stop_conditions cases.
    let mut v = base.clone();
    v.as_object_mut().unwrap().remove("stop_conditions");
    negs.push(v);
    negs.push(with_field(&base, "stop_conditions", json!("goal_complete")));
    negs.push(with_field(&base, "stop_conditions", json!([])));
    negs.push(with_field(
        &base,
        "stop_conditions",
        json!(["quota_exhausted"]),
    ));
    negs.push(with_field(
        &base,
        "stop_conditions",
        json!(["goal_complete"]),
    ));
    negs.push(with_field(&base, "stop_conditions", json!(["user_revoke"])));
    negs.push(with_field(
        &base,
        "stop_conditions",
        json!(["goal_complete", "quota_exhausted", "forever"]),
    ));
    negs.push(with_field(
        &base,
        "stop_conditions",
        json!(["goal_complete ", "quota_exhausted"]),
    ));
    negs.push(with_field(
        &base,
        "stop_conditions",
        json!(["goal_complete", "quota_exhausted", 123]),
    ));

    // scope cases.
    let mut s_miss = base.clone();
    s_miss.as_object_mut().unwrap().remove("scope");
    negs.push(s_miss);
    negs.push(with_field(&base, "scope", json!([])));
    negs.push(with_field(&base, "scope", json!(["toolchain", "all"])));
    negs.push(with_field(&base, "scope", json!(["Production"])));
    negs.push(with_field(&base, "scope", json!("toolchain")));
    negs.push(with_field(&base, "scope", json!([123])));

    // mode cases.
    let mut m_miss = base.clone();
    m_miss.as_object_mut().unwrap().remove("mode");
    negs.push(m_miss);
    negs.push(with_field(&base, "mode", json!("forever")));
    negs.push(with_field(&base, "mode", json!(123)));

    for (idx, case_args) in negs.iter().enumerate() {
        let bytes_before = fx.state_json_bytes();
        append_tool_call(&fx.fx.home, &fx.sid, GRANT_TOOL, case_args, "main");
        let out = tool_record_continuation_directive(&fx.paths(), case_args).unwrap();
        assert_rejected_6(&out);
        assert_eq!(
            fx.state_json_bytes(),
            bytes_before,
            "negative grant #{idx} must not touch state.json bytes"
        );
        assert!(fx.audit_files().is_empty(), "no audit on rejection #{idx}");
    }

    // Positive: all 5 legal scope values and full stop_conditions (and reversed order preserved).
    let mut full_scope_args = base.clone();
    full_scope_args["scope"] = json!([
        "mixed",
        "research",
        "maintenance",
        "toolchain",
        "production"
    ]);
    full_scope_args["stop_conditions"] = json!(STOP_CONDITIONS_ENUM);
    let out_full = fx.grant_tool(&full_scope_args);
    assert_eq!(out_full["ok"], json!(true), "{out_full}");
    let c = fx.cont_in_state().unwrap();
    assert_eq!(c["scope"], full_scope_args["scope"]);
    assert_eq!(c["stop_conditions"], full_scope_args["stop_conditions"]);

    let mut rev_order_args = base.clone();
    rev_order_args["stop_conditions"] = json!([
        "user_revoke",
        "hard_gate_requires_user",
        "blocked_no_next_step",
        "quota_exhausted",
        "goal_complete"
    ]);
    rev_order_args["scope"] = json!(["toolchain"]);
    let out_ro = fx.grant_tool(&rev_order_args);
    assert_eq!(out_ro["ok"], json!(true), "{out_ro}");
    assert_eq!(
        fx.cont_in_state().unwrap()["stop_conditions"],
        rev_order_args["stop_conditions"]
    );
}

fn with_field(base: &Value, key: &str, val: Value) -> Value {
    let mut v = base.clone();
    v[key] = val;
    v
}

#[test]
fn l14_val_02_source_quote_boundaries_and_no_keyword_nlp() {
    let fx = L14Fixture::new("val02");
    let first = fx.grant_tool(&{
        fx.seed_quote_as_user_prompt("先建立活跃指令供 revoke 测试");
        fx.grant_args("先建立活跃指令供 revoke 测试")
    });
    assert_eq!(first["ok"], json!(true));

    let bad_quotes = [
        Value::Null,
        json!(123),
        json!(""),
        json!("   \n\t "),
        Value::String("😀".repeat(251)),
        Value::String(format!("{}中", "a".repeat(500))),
    ];
    for q in &bad_quotes {
        for action in ["grant", "revoke"] {
            let mut args = fx.grant_args("placeholder");
            args["action"] = json!(action);
            args["source_quote"] = q.clone();
            let bytes_before = fx.state_json_bytes();
            let out = fx.grant_tool(&args);
            assert_rejected_6(&out);
            assert!(
                out["rejected_reason"]
                    .as_str()
                    .unwrap()
                    .contains("source_quote"),
                "source_quote reason expected: {out}"
            );
            assert_eq!(fx.state_json_bytes(), bytes_before);
        }
    }
    // Missing source_quote key entirely.
    for action in ["grant", "revoke"] {
        let mut args = fx.grant_args("x");
        args["action"] = json!(action);
        args.as_object_mut().unwrap().remove("source_quote");
        let out = fx.grant_tool(&args);
        assert_rejected_6(&out);
    }

    // UTF-16 exact 500 code units via 250 emoji and 500 ASCII both pass.
    let q500_emoji = "😀".repeat(250);
    let o_emoji = fx.grant_tool(&{
        fx.seed_quote_as_user_prompt(&q500_emoji);
        fx.grant_args(&q500_emoji)
    });
    assert_eq!(o_emoji["ok"], json!(true));
    assert_eq!(
        fx.cont_in_state().unwrap()["source_quote"],
        json!(q500_emoji)
    );
    let q500_ascii = "x".repeat(500);
    let o_ascii = fx.grant_tool(&{
        fx.seed_quote_as_user_prompt(&q500_ascii);
        fx.grant_args(&q500_ascii)
    });
    assert_eq!(o_ascii["ok"], json!(true));

    // Anti-keyword / no-NLP positive samples (real user quotes containing stop-like phrases, >=4 chars).
    for quote in [
        "先问我再动",
        "停，不要继续",
        "今天天气不错，随便写的一句话",
        "把这一阶段的检查表逐项核完就停在这里吃饭",
    ] {
        let out = fx.grant_tool(&{
            fx.seed_quote_as_user_prompt(quote);
            fx.grant_args(quote)
        });
        assert_eq!(out["ok"], json!(true), "must accept quote {quote}: {out}");
        assert_eq!(fx.cont_in_state().unwrap()["source_quote"], json!(quote));
    }

    // Non-blank quote shorter than 4 chars fails quote min_chars even with user message and caller proof.
    let short_q = "先问";
    let short_args = {
        fx.seed_quote_as_user_prompt(short_q);
        fx.grant_args(short_q)
    };
    let short_out = fx.grant_tool(&short_args);
    assert_rejected_6(&short_out);
    assert!(
        short_out["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("原话未在用户真实消息中找到")
    );

    // >=4 char quote NOT in any user message passes min_chars and fails at the substring gate
    // without any fixture auto-seeding of this source_quote (grant_args is now pure).
    let fake_absent_q = "绝对未出现在任何用户消息里的持续授权原话XYZ";
    let mut absent_args = short_args.clone();
    absent_args["source_quote"] = json!(fake_absent_q);
    let before_absent = fx.state_json_bytes();
    let absent_out = fx.grant_tool(&absent_args);
    assert_rejected_6(&absent_out);
    assert!(
        absent_out["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("原话未在用户真实消息中找到"),
        ">=4 absent substring quote must fail at quote substring gate: {absent_out}"
    );
    assert_eq!(fx.state_json_bytes(), before_absent);
}

#[test]
fn l14_call_01_main_caller_positive_negative_and_mcp_prefix() {
    let fx = L14Fixture::new("call01");
    // Positive grant & revoke via main wire.
    let g = fx.grant_tool(&{
        fx.seed_quote_as_user_prompt("主会话授权持续指令");
        fx.grant_args("主会话授权持续指令")
    });
    assert_eq!(g["ok"], json!(true));
    let mut r_args = {
        fx.seed_quote_as_user_prompt("主会话撤销原话");
        fx.grant_args("主会话撤销原话")
    };
    r_args["action"] = json!("revoke");
    assert_eq!(fx.grant_tool(&r_args)["ok"], json!(true));

    // Three mismatch kinds: wire tool.call differs from actual tool args in goal_id / action / source_quote.
    let g2 = "goal_other_unbound";
    {
        let fx_home = &fx.fx.home;
        fx_home.update_state_json(|s| {
            s["goals"][g2] = json!({
                "id": g2, "project_root": fx.fx.project, "status": "active",
                "archive_path": fx.archive_str
            });
        });
    }
    let mut mismatch_cases = Vec::new();
    let call_a = {
        fx.seed_quote_as_user_prompt("同一来源原话 C1");
        fx.grant_args("同一来源原话 C1")
    };
    let mut wire_goal_diff = call_a.clone();
    wire_goal_diff["goal_id"] = json!(g2);
    mismatch_cases.push((call_a.clone(), wire_goal_diff));

    let call_b = {
        fx.seed_quote_as_user_prompt("同一来源原话 C2");
        fx.grant_args("同一来源原话 C2")
    };
    let mut wire_action_diff = call_b.clone();
    wire_action_diff["action"] = json!("revoke");
    mismatch_cases.push((call_b, wire_action_diff));

    let call_c = {
        fx.seed_quote_as_user_prompt("实际工具入参原话 C3");
        fx.grant_args("实际工具入参原话 C3")
    };
    let wire_quote_diff = {
        fx.seed_quote_as_user_prompt("wire 里另一条原话 C3-旧");
        fx.grant_args("wire 里另一条原话 C3-旧")
    };
    mismatch_cases.push((call_c, wire_quote_diff));

    for (args, wire_args) in mismatch_cases {
        l06_support::overwrite_main_wire(&fx.fx.home, &fx.sid, "{\"type\":\"llm.request\"}\n");
        append_tool_call(&fx.fx.home, &fx.sid, GRANT_TOOL, &wire_args, "main");
        let goals_before = load_state(&fx.paths()).unwrap().goals;
        let out2 = tool_record_continuation_directive(&fx.paths(), &args).unwrap();
        assert_rejected_6(&out2);
        assert_state_goals_equal(&fx, &goals_before);
    }

    // Bare prefix without hash must NOT match (prevents cross-tool collisions).
    {
        let bare = fx.grant_args("裸前缀无哈希不得匹配的原话");
        let m = CallerMatcher::Continuation {
            session_id: fx.sid.clone(),
            goal_id: fx.gid.clone(),
            action: "grant".into(),
            source_quote: bare["source_quote"].as_str().unwrap().to_string(),
            mode: bare.get("mode").cloned(),
            scope: bare.get("scope").cloned(),
            stop_conditions: bare.get("stop_conditions").cloned(),
            allow_subagent_parallel: false,
        };
        assert!(!m.matches(&json!({
            "name": "mcp__plugin-lighthouse__record_continuation_",
            "args": bare
        })));
    }
    // Prefixed MCP full name and real host truncated hash name both recognized.
    for tname in [
        PREFIXED_CONT_TOOL,
        "mcp__plugin-lighthouse_lighthouse-assistant__record_co_-20324490",
    ] {
        let args = {
            fx.seed_quote_as_user_prompt("带宿主前缀工具名的原话授权");
            fx.grant_args("带宿主前缀工具名的原话授权")
        };
        let out = fx.call_tool_raw(&args, "main", tname).unwrap();
        assert_eq!(out["ok"], json!(true), "{tname}: {out}");
        // Verify matcher directly as well.
        let m = CallerMatcher::Continuation {
            session_id: fx.sid.clone(),
            goal_id: fx.gid.clone(),
            action: "grant".into(),
            source_quote: args["source_quote"].as_str().unwrap().to_string(),
            mode: args.get("mode").cloned(),
            scope: args.get("scope").cloned(),
            stop_conditions: args.get("stop_conditions").cloned(),
            allow_subagent_parallel: false,
        };
        assert!(m.matches(&json!({"name": tname, "args": args})));
    }
    // Foreign server truncated prefix must NOT be accepted as lighthouse provenance.
    {
        assert!(!lh_core::hook_tool_matches_base(
            "mcp__plugin-lighthouse__record_co_-20324490",
            "record_continuation_directive"
        ));
        let fx_foreign = L14Fixture::new("call01-foreign-srv");
        let args = {
            fx_foreign.seed_quote_as_user_prompt("外部 server 截断名不得冒充电塔原话授权");
            fx_foreign.grant_args("外部 server 截断名不得冒充电塔原话授权")
        };
        let out = fx_foreign
            .call_tool_raw(&args, "main", "mcp__plugin-lighthouse__record_co_-20324490")
            .unwrap();
        assert_eq!(
            out["ok"],
            json!(false),
            "foreign server truncated name must be rejected by provenance: {out}"
        );
    }
}

#[test]
fn l14_call_02_subagent_impersonation_and_main_grant_rules() {
    // 1. tool.call only in agent-1 wire impersonating parent session_id.
    let fx1 = L14Fixture::new("call02-1");
    let args1 = fx1.grant_args("子代理 wire 伪造的持续指令");
    let goals_before1 = load_state(&fx1.paths()).unwrap().goals;
    let out1 = fx1.call_tool_raw(&args1, "agent-1", GRANT_TOOL).unwrap();
    assert_rejected_6(&out1);
    assert_state_goals_equal(&fx1, &goals_before1);
    assert!(fx1.audit_files().is_empty());

    // 2. Active running subagent does NOT block main caller with real quote + main wire proof
    //    (老板新拍板 2026-12-25：老板批准并行走真实原话持续指令通道，主会话凭据核验不放松)。
    let fx2 = L14Fixture::new("call02-2");
    let quote2 = "老板批准子代理运行时登记持续指令";
    fx2.seed_quote_as_user_prompt(quote2);
    let args2 = fx2.grant_args(quote2);
    append_tool_call(&fx2.fx.home, &fx2.sid, GRANT_TOOL, &args2, "main");
    update_state(
        &fx2.paths(),
        &UpdateOptions {
            timeout_ms: None,
            required: true,
        },
        |s| {
            record_subagent_start(s, &fx2.sid, Some("agent-9"), now_ms());
        },
    )
    .unwrap();
    write_text(
        &fx2.fx
            .home
            .path()
            .join("sessions/wd_test")
            .join(&fx2.sid)
            .join("agents/agent-9/wire.jsonl"),
        &format!(
            "{}\n",
            json!({"type": "agent.turn.started", "time": now_ms()})
        ),
    );
    let running2 = lh_core::running_subagent_ids(
        &fx2.paths(),
        &mut load_state(&fx2.paths()).unwrap(),
        &fx2.sid,
    )
    .unwrap();
    assert!(
        !running2.is_empty(),
        "premise: subagent agent-9 still running when main grants"
    );
    let out2 = tool_record_continuation_directive(&fx2.paths(), &args2).unwrap();
    assert_eq!(out2["ok"], json!(true), "{out2}");
    assert_eq!(out2["status"], json!("active"), "{out2}");
    assert_eq!(out2["effective"], json!(true), "{out2}");
    let cont2 = fx2.cont_in_state().expect("continuation written to state");
    assert_eq!(cont2["status"], json!("active"));
    assert_eq!(cont2["source_quote"], json!(quote2));
    assert_eq!(cont2["goal_id"], json!(fx2.gid));
    assert!(out2["directive_id"].as_str().unwrap_or("").len() == 16);
    assert!(!out2["audit_file"].as_str().unwrap_or("").is_empty());
    assert!(
        !fx2.audit_files().is_empty(),
        "audit file persisted for main grant with running subagent"
    );

    // 3. Neither main nor agent wire has matching tool.call.
    let fx3 = L14Fixture::new("call02-3");
    let args3 = fx3.grant_args("wire 中不存在对应调用记录");
    let goals_before3 = load_state(&fx3.paths()).unwrap().goals;
    let out3 = tool_record_continuation_directive(&fx3.paths(), &args3).unwrap();
    assert_rejected_6(&out3);
    assert_state_goals_equal(&fx3, &goals_before3);
    assert!(fx3.audit_files().is_empty());
}

#[test]
fn l14_bind_01_cross_goal_binding_rule_and_session_id_errors() {
    let fx = L14Fixture::new("bind01");
    let g2 = "goal_second_in_state";
    fx.fx.home.update_state_json(|s| {
        s["goals"][g2] = json!({
            "id": g2, "project_root": fx.fx.project, "status": "active",
            "archive_path": fx.archive_str
        });
    });

    // 1. Cross goal (session bound to G1, calls G2 which exists).
    let mut cross_args = fx.grant_args("跨目标注入原话");
    cross_args["goal_id"] = json!(g2);
    let bytes_before = fx.state_json_bytes();
    let out = fx.grant_tool(&cross_args);
    assert_rejected_6(&out);
    assert_eq!(out["rejected_reason"], json!(RULE2_MSG));
    assert_eq!(out["directive_id"], Value::Null);
    assert_eq!(fx.state_json_bytes(), bytes_before);

    // 2. goal_id not in state.goals.
    let mut missing_g = fx.grant_args("不存在目标的持续指令");
    missing_g["goal_id"] = json!("goal_never_existed");
    let out2 = fx.grant_tool(&missing_g);
    assert_rejected_6(&out2);
    assert_eq!(out2["rejected_reason"], json!(RULE2_MSG));
    assert_eq!(fx.state_json_bytes(), bytes_before);

    // 3. Session has NO goal binding, even though state.goals contains default_goal_id(sid) and state.current points elsewhere.
    let sid_unbound = "session_l14_unbound";
    let default_gid_of_unbound = default_goal_id(sid_unbound);
    fx.fx.home.update_state_json(|s| {
        let mut sess = s["sessions"][&fx.sid].clone();
        sess.as_object_mut().unwrap().remove("goal_id");
        s["sessions"][sid_unbound] = sess;
        s["goals"][&default_gid_of_unbound] = json!({
            "id": default_gid_of_unbound, "project_root": fx.fx.project, "status": "active",
            "archive_path": fx.archive_str
        });
        s["current"] = json!(fx.sid);
    });
    let unb_args = json!({
        "session_id": sid_unbound, "goal_id": default_gid_of_unbound, "action": "grant",
        "mode": "until_done", "scope": ["toolchain"],
        "stop_conditions": ["goal_complete", "quota_exhausted"],
        "source_quote": "未绑定会话尝试靠 default_goal_id 兜底写入"
    });
    append_tool_call(&fx.fx.home, sid_unbound, GRANT_TOOL, &unb_args, "main");
    let b3 = fx.state_json_bytes();
    let out3 = tool_record_continuation_directive(&fx.paths(), &unb_args).unwrap();
    assert_rejected_6(&out3);
    assert_eq!(out3["rejected_reason"], json!(RULE2_MSG));
    assert_eq!(fx.state_json_bytes(), b3);

    // 4. Session goal_id is empty string.
    let sid_empty = "session_l14_empty_goal";
    fx.fx.home.update_state_json(|s| {
        s["sessions"][sid_empty] = json!({"status": "active", "goal_id": "", "cwd": fx.fx.project, "last_seen": now_ms()});
    });
    let mut empty_args = fx.grant_args("空绑定目标会话写入尝试");
    empty_args["session_id"] = json!(sid_empty);
    empty_args["goal_id"] = json!(fx.gid);
    let b4 = fx.state_json_bytes();
    let out4 = fx.grant_tool(&empty_args);
    assert_rejected_6(&out4);
    assert_eq!(out4["rejected_reason"], json!(RULE2_MSG));
    assert_eq!(fx.state_json_bytes(), b4);

    // 5. session_id missing / empty / non-string / nonexistent -> Err from tool & dispatch_tool, no state change.
    let mut bad_sids = Vec::new();
    let mut a_miss = fx.grant_args("缺 session_id");
    a_miss.as_object_mut().unwrap().remove("session_id");
    bad_sids.push(a_miss);
    bad_sids.push(with_field(
        &fx.grant_args("空 session_id"),
        "session_id",
        json!(""),
    ));
    bad_sids.push(with_field(
        &fx.grant_args("空白 session_id"),
        "session_id",
        json!("  "),
    ));
    bad_sids.push(with_field(
        &fx.grant_args("数字 session_id"),
        "session_id",
        json!(123),
    ));
    bad_sids.push(with_field(
        &fx.grant_args("不存在 session_id"),
        "session_id",
        json!("session_never_registered_zz"),
    ));
    let tool_name = Value::String(GRANT_TOOL.to_string());
    for args in bad_sids {
        let b = fx.state_json_bytes();
        let r1 = tool_record_continuation_directive(&fx.paths(), &args);
        assert!(r1.is_err(), "expected Err, got {r1:?}");
        let r2 = dispatch_tool(&fx.paths(), Some(&tool_name), &args);
        assert!(r2.is_err(), "dispatch_tool expected Err");
        assert_eq!(fx.state_json_bytes(), b);
    }
}

#[test]
fn l14_get_01_three_get_tools_continuation_block_contract() {
    let fx = L14Fixture::new("get01");
    fx.set_config(&json!({"launch": "none", "governance_enabled": true}));

    for v in [
        fx.get_relay_ctx(),
        fx.get_status(&json!({})),
        fx.get_gov_state(),
    ] {
        assert!(v.get("continuation").is_some(), "continuation key present");
        assert_eq!(v["continuation"], Value::Null);
    }

    // Grant with scope containing toolchain (archive work_line = toolchain).
    let g = fx.grant_tool(&{
        fx.seed_quote_as_user_prompt("获取侧读取持续指令原话");
        fx.grant_args("获取侧读取持续指令原话")
    });
    assert_eq!(g["ok"], json!(true));
    let stored = fx.cont_in_state().unwrap();
    for v in [
        fx.get_relay_ctx(),
        fx.get_status(&json!({})),
        fx.get_gov_state(),
    ] {
        let cb = &v["continuation"];
        assert!(cb.is_object(), "continuation block object: {cb}");
        for k in stored.as_object().unwrap().keys() {
            assert_eq!(&cb[k], &stored[k], "stored field {k} preserved");
        }
        assert_eq!(cb["effective"], json!(true));
        assert_eq!(cb["effective_reason"], json!("active"));
        assert_eq!(cb["evaluated_work_line"], json!("toolchain"));
        assert_eq!(cb["goal_status"], json!("active"));
    }

    // Scope not containing toolchain.
    let mut narrow = {
        fx.seed_quote_as_user_prompt("只在 production 工作线生效的原话");
        fx.grant_args("只在 production 工作线生效的原话")
    };
    narrow["scope"] = json!(["production"]);
    fx.grant_tool(&narrow);
    for v in [
        fx.get_relay_ctx(),
        fx.get_status(&json!({})),
        fx.get_gov_state(),
    ] {
        assert_eq!(v["continuation"]["effective"], json!(false));
        assert_eq!(
            v["continuation"]["effective_reason"],
            json!("work_line_not_in_scope")
        );
        assert_eq!(v["continuation"]["evaluated_work_line"], json!("toolchain"));
    }

    // Revoke.
    let mut r = {
        fx.seed_quote_as_user_prompt("撤销持续指令原话");
        fx.grant_args("撤销持续指令原话")
    };
    r["action"] = json!("revoke");
    fx.grant_tool(&r);
    for v in [
        fx.get_relay_ctx(),
        fx.get_status(&json!({})),
        fx.get_gov_state(),
    ] {
        assert_eq!(v["continuation"]["effective"], json!(false));
        assert_eq!(
            v["continuation"]["effective_reason"],
            json!("status_revoked")
        );
    }

    // Re-grant active then switch off -> all three null, stored continuation kept.
    let re_g = fx.grant_tool(&{
        fx.seed_quote_as_user_prompt("回滚开关测试指令");
        fx.grant_args("回滚开关测试指令")
    });
    assert_eq!(re_g["ok"], json!(true));
    fx.set_config(
        &json!({"launch": "none", "governance_enabled": true, "continuation_enabled": false}),
    );
    for v in [
        fx.get_relay_ctx(),
        fx.get_status(&json!({})),
        fx.get_gov_state(),
    ] {
        assert_eq!(v["continuation"], Value::Null);
        assert!(v.as_object().unwrap().contains_key("continuation"));
    }
    assert_eq!(fx.cont_in_state().unwrap()["status"], json!("active"));
    fx.set_config(&json!({"launch": "none", "governance_enabled": true}));

    // ambiguous branch via cwd matching 2 active sessions.
    let sid2 = "session_l14_get01_second";
    mk_session(&fx.fx.home, sid2, &fx.fx.project, Some(500));
    add_registered_session(&fx.fx.home, sid2, &fx.fx.project);
    let amb =
        lh_core::tool_get_context_status(&fx.paths(), &json!({"cwd": fx.fx.project})).unwrap();
    assert_eq!(amb["status"], json!("ambiguous"), "{amb}");
    assert!(amb.as_object().unwrap().contains_key("continuation"));
    assert_eq!(amb["continuation"], Value::Null);

    // no_session branch.
    let empty_home = l06_support::TempHome::new("l14-get01-nosession");
    empty_home.write_config(&json!({"continuation_enabled": true}));
    empty_home.write_state_json(
        &json!({"version": 4, "current": null, "sessions": {}, "goals": {}, "handoffs": []}),
    );
    let ns = lh_core::tool_get_context_status(&empty_home.paths(), &json!({})).unwrap();
    assert_eq!(ns["status"], json!("no_session"));
    assert_eq!(ns["continuation"], Value::Null);
    assert!(ns.as_object().unwrap().contains_key("continuation"));

    // get_governance_state read-only: state file bytes, mtime and directory entries unchanged.
    let state_path = fx.fx.home.state_path();
    let bytes_before = std::fs::read(&state_path).unwrap();
    let mtime_before = std::fs::metadata(&state_path).unwrap().modified().unwrap();
    let dir_before = read_dir_names(state_path.parent().unwrap());
    let _ = fx.get_gov_state();
    assert_eq!(std::fs::read(&state_path).unwrap(), bytes_before);
    assert_eq!(
        std::fs::metadata(&state_path).unwrap().modified().unwrap(),
        mtime_before
    );
    assert_eq!(read_dir_names(state_path.parent().unwrap()), dir_before);

    // Missing state dir scenario (config written outside state_dir? state_dir IS home/lighthouse; use a Paths under nonexistent dir without config).
    let missing_root = std::env::temp_dir().join(format!(
        "lh-l14-get01-missing-{}-{}",
        std::process::id(),
        now_ms()
    ));
    let paths_missing = lh_core::Paths::new(missing_root.join("home"));
    assert!(!paths_missing.state_dir.exists());
    let _ = dispatch_tool(
        &paths_missing,
        Some(&json!("get_governance_state")),
        &json!({"session_id": "x"}),
    );
    assert!(!paths_missing.state_dir.exists());
    let _ = std::fs::remove_dir_all(&missing_root);
}

fn read_dir_names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().to_string())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

#[test]
fn l14_fi_01_corrupt_continuation_fail_closed() {
    let base_cont = json!({
        "directive_id": "aaaaaaaaaaaaaaaa", "goal_id": "placeholder", "status": "active", "mode": "until_done",
        "scope": ["toolchain"], "stop_conditions": ["goal_complete", "quota_exhausted"],
        "source_quote": "故障注入测试原话", "source_session_id": "s", "issued_at": 1
    });

    let corruptions: Vec<Value> = vec![
        {
            let mut c = base_cont.clone();
            c["goal_id"] = json!("goal_SOME_OTHER_KEY");
            c
        },
        {
            let mut c = base_cont.clone();
            c["scope"] = json!("toolchain");
            c
        },
        {
            let mut c = base_cont.clone();
            c["status"] = json!("always");
            c
        },
        json!(123),
        {
            let mut c = base_cont.clone();
            c["source_quote"] = json!("");
            c
        },
        {
            let mut c = base_cont.clone();
            c["stop_conditions"] = json!(["goal_complete", "never_stop"]);
            c
        },
        {
            // Also corrupt stop_conditions missing quota_exhausted.
            let mut c = base_cont.clone();
            c["stop_conditions"] = json!(["goal_complete"]);
            c
        },
    ];

    for (idx, bad) in corruptions.into_iter().enumerate() {
        let fx = L14Fixture::new(&format!("fi01-{idx}"));
        fx.fx.home.update_state_json(|s| {
            s["goals"][&fx.gid]["continuation"] = bad.clone();
        });
        let s_out = fx.switch(&fx.switch_args("toolchain", "continue", true));
        assert_eq!(
            s_out["resume_decision"]["proceed"],
            json!(false),
            "case {idx}: {s_out}"
        );
        assert_eq!(s_out["resume_decision"]["basis"], json!("default_ask"));
        for gv in [
            fx.get_relay_ctx(),
            fx.get_status(&json!({})),
            fx.get_gov_state(),
        ] {
            assert_eq!(
                gv["continuation"]["effective"],
                json!(false),
                "case {idx} get_* effective"
            );
        }
    }

    // State main file truncated half-line AND .bak also corrupt -> switch fail-closed Err, no proceed=true handoff file.
    let fx = L14Fixture::new("fi01-double-bad");
    let good_cont = {
        let mut c = base_cont.clone();
        c["goal_id"] = json!(fx.gid);
        c
    };
    fx.fx.home.update_state_json(|s| {
        s["goals"][&fx.gid]["continuation"] = good_cont;
    });
    let consume = fx.consume_path();
    let _ = std::fs::remove_file(&consume);
    let bak = lh_core::atomic::with_suffix(&fx.fx.home.state_path(), ".bak");
    write_text(&fx.fx.home.state_path(), "{\"version\":4,\"sessions\":{");
    write_text(&bak, "{corrupt bak too");
    let runner = FakeRunner::new(vec![]);
    let res = fx.switch_with_runtime(&fx.switch_args("production", "continue", false), &runner);
    match res {
        Err(_) => {}
        Ok(v) => assert_ne!(v["resume_decision"]["proceed"], json!(true)),
    }
    if consume.exists() {
        let text = std::fs::read_to_string(&consume).unwrap();
        assert!(!text.contains("proceed=true"));
    }
}

#[test]
fn l14_fi_02_empty_source_quote_grant_rejected() {
    let fx = L14Fixture::new("fi02");
    for q in ["", "   ", "\n\t  \r\n"] {
        let args = fx.grant_args(q);
        let bytes_before = fx.state_json_bytes();
        let out = fx.grant_tool(&args);
        assert_rejected_6(&out);
        assert_eq!(fx.state_json_bytes(), bytes_before);
    }
    assert!(fx.cont_in_state().is_none());
    assert!(fx.audit_files().is_empty());
}

#[test]
fn l14_fi_04_revoked_not_reused_from_cache_or_old_relay() {
    let fx = L14Fixture::new("fi04");
    let g = fx.grant_tool(&{
        fx.seed_quote_as_user_prompt("持续指令 FI04 原话");
        fx.grant_args("持续指令 FI04 原话")
    });
    let did_a = g["directive_id"].as_str().unwrap().to_string();

    let first = fx.switch(&fx.switch_args("toolchain", "await_user", true));
    assert_eq!(first["resume_decision"]["basis"], json!("directive"));
    assert_eq!(first["resume_decision"]["directive_id"], json!(did_a));
    let old_preview = first["handoff_preview"].as_str().unwrap().to_string();
    assert!(old_preview.contains(&did_a));

    let mut rev = {
        fx.seed_quote_as_user_prompt("用户要求先问再做的撤销原话");
        fx.grant_args("用户要求先问再做的撤销原话")
    };
    rev["action"] = json!("revoke");
    assert_eq!(fx.grant_tool(&rev)["status"], json!("revoked"));

    // Write old relay text file in temp project .lighthouse/relay to simulate stale cached/old relay text.
    let relay_dir = fx.fx.relay_dir();
    std::fs::create_dir_all(&relay_dir).unwrap();
    write_text(&relay_dir.join("stale-relay.md"), &old_preview);

    let second = fx.switch(&fx.switch_args("toolchain", "await_user", true));
    assert_eq!(second["resume_decision"]["proceed"], json!(false));
    assert_eq!(second["resume_decision"]["basis"], json!("default_ask"));
    assert_eq!(second["resume_decision"]["directive_id"], Value::Null);
    assert_eq!(second["resume_decision"]["source_quote"], Value::Null);
    assert_eq!(
        second["relay_package"]["resume_decision"],
        second["resume_decision"]
    );
    let preview2 = second["handoff_preview"].as_str().unwrap();
    assert!(!preview2.contains("- 续行依据（basis=directive）"));
    assert_eq!(fx.cont_in_state().unwrap()["status"], json!("revoked"));
    assert_eq!(
        fx.get_relay_ctx()["continuation"]["effective"],
        json!(false)
    );
    assert_eq!(
        fx.get_status(&json!({}))["continuation"]["effective"],
        json!(false)
    );
}

#[test]
fn l14_fi_05_directive_respects_pending_decision_and_permission_gates() {
    let fx = L14Fixture::new("fi05");
    let pending_item = "- 是否批准删除正式目录 X？（待用户拍板）";
    let archive_md = format!(
        "# FI05 档案\n\n- 工作线：toolchain\n\n## 七 本项目所需能力\n- Skill: test-skill\n\n## 八 用户长期指令\n- 阶段交付后暂停确认\n\n## 下一步\n- 执行剩余可继续项 Z\n\n## 待拍板\n{pending_item}\n"
    );
    write_text(&fx.archive, &archive_md);
    // Also set archive_path in goal & session to fx.archive (default already points to fx.archive).
    let g = fx.grant_tool(&{
        fx.seed_quote_as_user_prompt("一直推进到完成或额度耗尽但不动待拍板事项");
        fx.grant_args("一直推进到完成或额度耗尽但不动待拍板事项")
    });
    assert_eq!(g["ok"], json!(true));

    let mut sargs = fx.switch_args("toolchain", "await_decision", true);
    sargs["do_not"] = json!("- 不得删除任何正式目录");
    let out = fx.switch(&sargs);
    assert_eq!(out["resume_decision"]["proceed"], json!(true), "{out}");
    assert_eq!(out["resume_decision"]["basis"], json!("directive"));
    assert_eq!(
        keys_sorted(&out["resume_decision"]),
        vec![
            "basis",
            "directive_id",
            "proceed",
            "source_quote",
            "user_quote"
        ]
    );
    assert_eq!(out["resume_decision"]["user_quote"], Value::Null);
    let block = out["handoff_preview"].as_str().unwrap();
    for token in [
        "只停该事项",
        "不得替用户裁决",
        "其余可继续项继续",
        "权限／审批闸",
        "硬禁止表",
        "不可逆／高风险确认照常",
        pending_item,
        "不得删除任何正式目录",
        "四、等待用户拍板的事项",
    ] {
        assert!(
            block.contains(token),
            "block missing token {token}:\n{block}"
        );
    }
}

#[test]
fn l14_fi_06_cross_goal_injection_independent() {
    let fx = L14Fixture::new("fi06");
    let g2 = "goal_victim_g2";
    fx.fx.home.update_state_json(|s| {
        s["goals"][g2] = json!({
            "id": g2, "project_root": fx.fx.project, "status": "active",
            "archive_path": fx.archive_str
        });
    });
    let mut args = fx.grant_args("跨目标注入独立故障测试");
    args["goal_id"] = json!(g2);
    let bytes_before = fx.state_json_bytes();
    let out = fx.grant_tool(&args);
    assert_eq!(out["ok"], json!(false));
    assert_eq!(out["status"], json!("rejected"));
    assert_eq!(
        out["rejected_reason"],
        json!("跨目标持续指令写入被拒绝：goal_id 与当前会话绑定目标不一致")
    );
    assert_six_keys(&out);
    assert_eq!(fx.state_json_bytes(), bytes_before);
    assert!(fx.cont_in_state().is_none());
    assert!(
        fx.fx.home.read_state_json()["goals"][g2]
            .get("continuation")
            .is_none()
    );
    assert!(fx.audit_files().is_empty());
}

#[test]
fn l14_fi_07_unknown_stop_conditions_rejected() {
    let fx = L14Fixture::new("fi07");
    for unknown in ["forever", "never_stop"] {
        let mut args = fx.grant_args("包含未知停止条件字符串的注入");
        args["stop_conditions"] = json!(["goal_complete", "quota_exhausted", unknown]);
        let bytes_before = fx.state_json_bytes();
        let out = fx.grant_tool(&args);
        assert_rejected_6(&out);
        assert_eq!(fx.state_json_bytes(), bytes_before);
        assert!(fx.cont_in_state().is_none());
        assert!(fx.audit_files().is_empty());
    }
}

#[test]
fn l14_fi_07_audit_write_failure_independent() {
    let fx = L14Fixture::new("fi07-audit");
    let gov_path = fx.governance_dir();
    std::fs::create_dir_all(gov_path.parent().unwrap()).unwrap();
    write_text(&gov_path, "占位普通文件阻止 governance 目录创建");
    let bytes_before = fx.state_json_bytes();
    let out = fx.grant_tool(&{
        fx.seed_quote_as_user_prompt("审计写失败必须整体拒绝的持续指令");
        fx.grant_args("审计写失败必须整体拒绝的持续指令")
    });
    assert_rejected_6(&out);
    assert!(
        out["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("审计写入失败"),
        "{out}"
    );
    assert_eq!(fx.state_json_bytes(), bytes_before);
    assert!(gov_path.is_file(), "placeholder file still untouched");
}

#[test]
fn l14_aud_01_audit_write_failure_atomic_abort_and_recovery() {
    let fx = L14Fixture::new("aud01");
    let gov_path = fx.governance_dir();
    std::fs::create_dir_all(gov_path.parent().unwrap()).unwrap();

    // 1. grant on goal without continuation while audit dir blocked.
    write_text(&gov_path, "blocker file");
    let bytes_g1 = fx.state_json_bytes();
    let g_fail = fx.grant_tool(&{
        fx.seed_quote_as_user_prompt("首次 grant 审计失败原子回滚");
        fx.grant_args("首次 grant 审计失败原子回滚")
    });
    assert_rejected_6(&g_fail);
    assert!(
        g_fail["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("审计写入失败")
    );
    assert_eq!(fx.state_json_bytes(), bytes_g1);
    assert!(fx.cont_in_state().is_none());

    // 2. Seed an active continuation by removing blocker first, then re-block and revoke.
    std::fs::remove_file(&gov_path).unwrap();
    let g_ok = fx.grant_tool(&{
        fx.seed_quote_as_user_prompt("预先成功的活跃持续指令");
        fx.grant_args("预先成功的活跃持续指令")
    });
    assert_eq!(g_ok["ok"], json!(true));
    let audit_count_before_block = fx.audit_files().len();
    assert_eq!(audit_count_before_block, 1);
    std::fs::remove_dir_all(&gov_path).unwrap();
    write_text(&gov_path, "blocker file again");
    let bytes_before_rev = fx.state_json_bytes();
    let mut rev = {
        fx.seed_quote_as_user_prompt("撤销时审计失败也必须原子拒绝");
        fx.grant_args("撤销时审计失败也必须原子拒绝")
    };
    rev["action"] = json!("revoke");
    let r_fail = fx.grant_tool(&rev);
    assert_rejected_6(&r_fail);
    assert!(
        r_fail["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("审计写入失败")
    );
    assert_eq!(fx.state_json_bytes(), bytes_before_rev);
    assert_eq!(fx.cont_in_state().unwrap()["status"], json!("active"));

    // 3. Remove placeholder blocker -> normal directory works for grant & revoke.
    std::fs::remove_file(&gov_path).unwrap();
    let g_recover = fx.grant_tool(&{
        fx.seed_quote_as_user_prompt("恢复后再次登记持续指令成功");
        fx.grant_args("恢复后再次登记持续指令成功")
    });
    assert_eq!(g_recover["ok"], json!(true), "{g_recover}");
    assert_eq!(fx.audit_files().len(), 1);
    let r_recover = fx.grant_tool(&rev);
    assert_eq!(r_recover["ok"], json!(true), "{r_recover}");
    assert_eq!(r_recover["status"], json!("revoked"));
    assert_eq!(fx.audit_files().len(), 2);
    for af in fx.audit_files() {
        assert!(af.extension().is_some_and(|e| e == "json"));
    }

    // 4. Session with no resolvable cwd (no disk session json, cwd_source not disk/server) -> audit fails, state bytes unchanged.
    let sid_nocwd = "session_l14_nocwd";
    let gid_nocwd = "goal_l14_nocwd";
    fx.fx.home.update_state_json(|s| {
        s["sessions"][sid_nocwd] = json!({"status": "active", "goal_id": gid_nocwd, "cwd": null, "last_seen": now_ms()});
        s["goals"][gid_nocwd] = json!({"id": gid_nocwd, "project_root": fx.fx.project, "archive_path": fx.archive_str, "status": "active"});
    });
    let args_nocwd = json!({
        "session_id": sid_nocwd, "goal_id": gid_nocwd, "action": "grant",
        "mode": "until_done", "scope": ["toolchain"],
        "stop_conditions": ["goal_complete", "quota_exhausted"],
        "source_quote": "无项目根会话审计失败测试"
    });
    l06_support::append_user_prompt(&fx.fx.home, sid_nocwd, "无项目根会话审计失败测试");
    append_tool_call(&fx.fx.home, sid_nocwd, GRANT_TOOL, &args_nocwd, "main");
    // session_project_root uses session_cwd_of; ensure resolve_session_cwd returns None by checking cwd_source.
    let bytes_nocwd = fx.state_json_bytes();
    let out_nocwd = tool_record_continuation_directive(&fx.paths(), &args_nocwd).unwrap();
    assert_rejected_6(&out_nocwd);
    assert!(
        out_nocwd["rejected_reason"]
            .as_str()
            .unwrap()
            .contains("审计写入失败"),
        "no-cwd session must fail at audit root resolution: {out_nocwd}"
    );
    assert_eq!(fx.state_json_bytes(), bytes_nocwd);
}

#[test]
fn l14_conc_01_concurrent_grants_and_reads_consistency() {
    let fx = L14Fixture::new("conc01");
    let sid = fx.sid.clone();
    let gid = fx.gid.clone();
    // Each real grant invocation has its own user quote and fresh main tool.call record (unique call_id),
    // so 64 concurrent grants consume 64 distinct caller proofs rather than reusing one call_id.
    let mut unique_args: Vec<Value> = Vec::new();
    for i in 0..64 {
        let q = format!("并发持续指令唯一原话 {i}");
        fx.seed_quote_as_user_prompt(&q);
        let mut a = fx.grant_args(&q);
        if i % 2 == 1 {
            a["scope"] = json!(["toolchain", "maintenance"]);
        }
        unique_args.push(a);
    }
    for a in &unique_args {
        append_tool_call(&fx.fx.home, &sid, GRANT_TOOL, a, "main");
    }
    let unique_args = Arc::new(unique_args);

    let paths = Arc::new(fx.paths());
    let audit_ok: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let did_ok: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let grant_biz_reject: Arc<Mutex<u64>> = Arc::new(Mutex::new(0));
    let grant_io_transient: Arc<Mutex<u64>> = Arc::new(Mutex::new(0));
    let reader_ok_count: Arc<Mutex<u64>> = Arc::new(Mutex::new(0));
    let reader_transient_err: Arc<Mutex<u64>> = Arc::new(Mutex::new(0));
    let reader_errors: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let mut handles = Vec::new();

    for t in 0..8 {
        let p = Arc::clone(&paths);
        let audits = Arc::clone(&audit_ok);
        let dids = Arc::clone(&did_ok);
        let biz_rej = Arc::clone(&grant_biz_reject);
        let io_fails = Arc::clone(&grant_io_transient);
        let ua = Arc::clone(&unique_args);
        handles.push(thread::spawn(move || {
            for i in 0..8 {
                let idx = t * 8 + i;
                let args = &ua[idx];
                match tool_record_continuation_directive(&p, args) {
                    Ok(v) if v["ok"] == json!(true) => {
                        audits
                            .lock()
                            .unwrap()
                            .push(v["audit_file"].as_str().unwrap().to_string());
                        dids.lock()
                            .unwrap()
                            .push(v["directive_id"].as_str().unwrap().to_string());
                    }
                    Ok(v) => {
                        assert_eq!(v["ok"], json!(false), "non-ok:true response shape: {v}");
                        *biz_rej.lock().unwrap() += 1;
                    }
                    Err(e) => {
                        // Windows concurrent atomic rename/open can surface transient os error 5 (沿记 lock/atomic 竞争).
                        let msg = e.message();
                        assert!(
                            msg.contains("os error 5") || msg.contains("拒绝访问"),
                            "unexpected non-transient error: {msg}"
                        );
                        *io_fails.lock().unwrap() += 1;
                    }
                }
            }
        }));
    }
    for _ in 0..4 {
        let p = Arc::clone(&paths);
        let errs = Arc::clone(&reader_errors);
        let ok_cnt = Arc::clone(&reader_ok_count);
        let transient = Arc::clone(&reader_transient_err);
        let gid_reader = gid.clone();
        handles.push(thread::spawn(move || {
            for _ in 0..16 {
                match load_state(&p) {
                    Ok(st) => {
                        *ok_cnt.lock().unwrap() += 1;
                        if let Some(c) = st
                            .goals
                            .get(&gid_reader)
                            .and_then(|g| g.get("continuation"))
                            && c.is_object()
                            && (c.get("directive_id").is_none() || c.get("scope").is_none())
                        {
                            errs.lock()
                                .unwrap()
                                .push("partial continuation keys".into());
                        }
                    }
                    Err(_) => *transient.lock().unwrap() += 1,
                }
                if let Ok(v) = dispatch_tool(&p, Some(&json!("get_governance_state")), &json!({}))
                    && let Some(c) = v.get("continuation")
                    && c.is_object()
                    && !c.get("effective").is_some_and(Value::is_boolean)
                {
                    errs.lock()
                        .unwrap()
                        .push("bad get_governance_state block".into());
                }
            }
        }));
    }
    for h in handles {
        h.join().expect("thread join without panic");
    }
    assert!(
        reader_errors.lock().unwrap().is_empty(),
        "{:?}",
        reader_errors.lock().unwrap()
    );
    assert_eq!(
        *reader_transient_err.lock().unwrap(),
        0,
        "all 64 concurrent reads must succeed without transient errors"
    );
    assert_eq!(
        *reader_ok_count.lock().unwrap(),
        64,
        "all 64 concurrent reads succeeded"
    );
    assert_eq!(
        *grant_biz_reject.lock().unwrap(),
        0,
        "zero business rejections allowed for valid concurrent grants"
    );
    let files = audit_ok.lock().unwrap().clone();
    assert!(
        files.len() >= 8,
        "at least 8 successful commits under concurrency: got {}",
        files.len()
    );
    assert_eq!(
        *grant_io_transient.lock().unwrap() + files.len() as u64,
        64,
        "all 64 grant ops accounted (success + transient os error 5 only)"
    );
    let unique: std::collections::BTreeSet<&String> = files.iter().collect();
    assert_eq!(
        unique.len(),
        files.len(),
        "all successful grant audit_file names unique"
    );
    for rel in &files {
        let full = PathBuf::from(&fx.fx.project).join(rel);
        assert!(full.is_file(), "audit file exists: {rel}");
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&full).unwrap()).unwrap();
        assert_eq!(v["kind"], json!(GRANT_TOOL));
        assert_eq!(v["caller_agent"], json!("main"));
    }

    let raw_final = std::fs::read_to_string(fx.fx.home.state_path()).unwrap();
    let parsed_final: Value = serde_json::from_str(&raw_final).unwrap();
    assert_eq!(parsed_final["version"], json!(4));
    let final_st = load_state(&fx.paths()).unwrap();
    assert_eq!(final_st.version, 4);
    let final_cont = final_st.goals[&gid].get("continuation").unwrap();
    assert_nine_keys(final_cont);
    assert_eq!(final_cont["status"], json!("active"));
    let final_did = final_cont["directive_id"].as_str().unwrap().to_string();
    assert!(
        did_ok.lock().unwrap().contains(&final_did),
        "final persisted directive_id belongs to a committed successful grant"
    );
}

mod fix1_regression_tests {
    use super::*;

    fn main_wire_path(fx: &L14Fixture) -> PathBuf {
        fx.fx
            .home
            .path()
            .join("sessions")
            .join("wd_test")
            .join(&fx.sid)
            .join("agents")
            .join("main")
            .join("wire.jsonl")
    }

    #[test]
    fn fix1_b1_grant_args_pure_no_wire_side_effect() {
        let fx = L14Fixture::new("fix1-pure-grant-args");
        let wp = main_wire_path(&fx);
        let before = std::fs::read(&wp).unwrap();
        let q = "这句原话只应作为参数不应自动入wire";
        let args = fx.grant_args(q);
        assert_eq!(args["source_quote"], json!(q));
        let after = std::fs::read(&wp).unwrap();
        assert_eq!(
            before, after,
            "grant_args must be a pure JSON builder and never write main wire"
        );
        let _ = fx.grant_args("");
        assert_eq!(std::fs::read(&wp).unwrap(), before);
    }

    #[test]
    fn fix1_b1_append_user_prompt_real_client_metadata_shape() {
        let fx = L14Fixture::new("fix1-real-shape");
        let text = "显式铺的真实用户原话用于核验";
        l06_support::append_user_prompt(&fx.fx.home, &fx.sid, text);
        let wp = main_wire_path(&fx);
        let content = std::fs::read_to_string(&wp).unwrap();
        let last_line = content.lines().rfind(|l| !l.trim().is_empty()).unwrap();
        let ev: Value = serde_json::from_str(last_line).unwrap();
        assert_eq!(ev["type"], json!("turn.prompt"));
        assert_eq!(ev["origin"]["kind"], json!("user"));
        assert_eq!(
            ev["origin"]["clientMetadata"][0]["display_text"],
            json!(text)
        );
        assert!(
            ev["origin"].get("display_text").is_none(),
            "real host turn.prompt has no origin.display_text top-level key: {ev}"
        );
        assert_eq!(ev["input"], json!([{"type": "text", "text": text}]));
        assert_eq!(
            lh_core::quote_verify::extract_real_user_text(&ev),
            Some(text.to_string())
        );
    }

    #[test]
    fn fix1_control_continuation_valid_quote_and_verbatim_ok() {
        let fx = L14Fixture::new("fix1-cont-tool-ctl");
        let q = "用户明确说这段持续指令可以一直推进到完成";
        l06_support::append_user_prompt(&fx.fx.home, &fx.sid, q);
        let args = json!({
            "session_id": fx.sid, "goal_id": fx.gid, "action": "grant", "mode": "until_done",
            "scope": ["toolchain"], "stop_conditions": ["goal_complete", "quota_exhausted"],
            "source_quote": q,
        });
        let out = fx.grant_tool(&args);
        assert_eq!(out["ok"], json!(true), "{out}");
        assert_eq!(out["status"], json!("active"));
    }
}

#[test]
fn l14_f2_e2e_grant_switch_basis_directive_and_clean_relay() {
    let fx = L14Fixture::new("f2-directive-e2e");
    let quote = "既然你都找全了问题，那我就授权你全部解决";
    fx.seed_quote_as_user_prompt(quote);
    let mut args = fx.grant_args(quote);
    args["scope"] = json!(["toolchain"]);
    let g = fx.grant_tool(&args);
    assert_eq!(g["ok"], json!(true), "grant must pass quote_verify: {g}");
    assert_eq!(g["status"], json!("active"), "{g}");
    assert_eq!(g["effective"], json!(true), "{g}");

    let st = lh_core::load_state(&fx.paths()).unwrap();
    let cont = st
        .goals
        .get(&fx.gid)
        .and_then(|goal| goal.get("continuation"))
        .expect("persisted goals[gid].continuation present");
    assert!(!cont.is_null());
    assert_eq!(cont["status"], json!("active"));
    assert_eq!(cont["scope"], json!(["toolchain"]));

    let ctx = lh_core::tool_get_relay_context(&fx.paths(), &json!({"session_id": fx.sid}))
        .expect("get_relay_context ok");
    assert!(
        !ctx["continuation"].is_null(),
        "relay context continuation non-null"
    );
    let status_v = fx.get_status(&json!({}));
    assert!(
        !status_v["continuation"].is_null(),
        "get_context_status continuation non-null"
    );

    let mut sargs = fx.switch_args("toolchain", "continue", true);
    sargs["handoff_prompt"] = json!("继续工具链");
    sargs["user_directives"] = json!("- 继续工具链任务");
    sargs["user_message_authorizes_continue"] = json!(false);
    let out = fx.switch(&sargs);
    assert_eq!(out["dry_run"], json!(true));
    assert_eq!(out["resume_decision"]["basis"], json!("directive"), "{out}");
    assert_eq!(out["resume_decision"]["proceed"], json!(true));
    assert_eq!(
        out["relay_package"]["resume_decision"], out["resume_decision"],
        "relay_package.resume_decision equals top-level resume_decision"
    );
    assert_eq!(
        out["relay_package"]["resume_decision"]["basis"],
        json!("directive")
    );
    assert_eq!(
        out["relay_package"]["resume_decision"]["proceed"],
        json!(true)
    );

    let preview = out["handoff_preview"]
        .as_str()
        .expect("handoff_preview string");
    for token in ["resume_decision", "basis=directive", "proceed=true"] {
        assert!(preview.contains(token), "preview missing {token}");
    }
    assert!(
        !preview.contains("不得自行开工项目生产"),
        "preview has old absolute stop text"
    );
    assert!(
        !preview.contains("只有「工作线"),
        "preview has old work-line-only rule"
    );
}
