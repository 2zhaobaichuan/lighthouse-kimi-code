mod support;

use serde_json::{Value, json};
use support::*;

fn archive_without(tag: &str, capabilities: bool, directives: bool) -> String {
    let mut text = format!("# {tag}\n\n");
    if capabilities {
        text.push_str("## 七 本项目所需能力（插件 / Skill / MCP）\n- Skill: test-skill\n\n");
    }
    if directives {
        text.push_str("## 八 用户长期指令与阶段目标\n- 阶段目标：完成 A 后暂停\n\n");
    }
    text.push_str("## 四 进度快照\n### 下一步\n- 继续 B\n");
    text
}

#[test]
fn mcp_tools_list_gate_and_governance_calls_over_jsonrpc() {
    let fx = selftest_fixture("l10-mcp");
    let home = &fx.home;
    let sid = SESSION_SELFTEST;

    // all six governance tools are callable through tools/call
    let r1 = home.run_mcp(&[tool_call(
        1,
        "record_intent_review",
        json!({
            "session_id": sid,
            "classification": "complete",
            "decision": "continue",
            "tasks": [{"id": "T1", "text": "t", "acceptance": ["done"], "constraints": []}],
        }),
    )]);
    let t1 = r1.tool(1);
    assert!(!t1.is_error, "{}", t1.text);
    let j1 = t1.json.clone().unwrap();
    assert_eq!(j1["ok"], json!(true), "{j1}");
    assert_eq!(j1["gate"], json!("complete"));
    let audit_file = j1["audit_file"].as_str().unwrap().to_string();
    assert!(
        audit_file.starts_with(".lighthouse/governance/"),
        "{audit_file}"
    );

    let r2 = home.run_mcp(&[tool_call(
        2,
        "declare_write_scope",
        json!({"session_id": sid, "paths": ["src/"]}),
    )]);
    let t2 = r2.tool(2);
    assert!(!t2.is_error, "{}", t2.text);
    let j2 = t2.json.clone().unwrap();
    assert_eq!(j2["ok"], json!(true), "{j2}");
    let task_id = j2["task_id"].as_str().unwrap().to_string();
    let scope_id = j2["scope_id"].as_str().unwrap().to_string();

    let r3 = home.run_mcp(&[tool_call(
        3,
        "begin_write_batch",
        json!({
            "session_id": sid, "task_id": task_id, "scope_id": scope_id,
            "batch_index": 1, "estimated_files": 1, "estimated_loc": 5,
            "paths": ["src/a.rs"],
        }),
    )]);
    let t3 = r3.tool(3);
    assert!(!t3.is_error, "{}", t3.text);
    let j3 = t3.json.clone().unwrap();
    assert_eq!(j3["ok"], json!(true), "{j3}");
    let batch_id = j3["batch_id"].as_str().unwrap().to_string();

    let r4 = home.run_mcp(&[tool_call(
        4,
        "record_scope_evidence",
        json!({
            "session_id": sid, "task_id": task_id, "batch_id": batch_id,
            "files_changed": ["src/a.rs"], "loc_changed": 5,
            "tests": [{"path": "tests/a.rs", "result": "pass", "command": "cargo test"}],
        }),
    )]);
    let t4 = r4.tool(4);
    assert!(!t4.is_error, "{}", t4.text);
    let j4 = t4.json.clone().unwrap();
    assert_eq!(j4["ok"], json!(true), "{j4}");
    assert_eq!(j4["requires_c_level"], json!(false));

    let r5 = home.run_mcp(&[tool_call(
        5,
        "record_task_induction",
        json!({
            "session_id": sid,
            "verbatim_items": [{"id": "V1", "text": "原句", "duplicate_of": null}],
            "explicit_constraints": [],
            "inferred": [],
            "missing": [],
            "tasks": [{"id": "T1", "text": "t", "acceptance": ["done"], "constraints": [], "from": ["V1"]}],
            "excluded": [],
        }),
    )]);
    let t5 = r5.tool(5);
    assert!(!t5.is_error, "{}", t5.text);
    let j5 = t5.json.clone().unwrap();
    assert_eq!(j5["ok"], json!(true), "{j5}");
    assert_eq!(
        j5["verified"],
        json!({"verbatim": 1, "constraints": 0, "tasks": 1})
    );

    let r6 = home.run_mcp(&[tool_call(
        6,
        "get_governance_state",
        json!({"session_id": sid}),
    )]);
    let t6 = r6.tool(6);
    assert!(!t6.is_error, "{}", t6.text);
    let j6 = t6.json.clone().unwrap();
    assert_eq!(j6["session_id"], json!(sid));
    assert_eq!(j6["intent"]["gate"], json!("complete"));
    assert_eq!(j6["scope"]["task_id"], json!(task_id));
    assert_eq!(j6["induction"]["count"], json!(1));
    assert!(j6["governance_files"].as_array().unwrap().len() >= 2);

    // structured ok:false stays an ordinary JSON payload (isError=false)
    let r7 = home.run_mcp(&[tool_call(
        7,
        "record_intent_review",
        json!({"session_id": sid, "classification": "error", "decision": "continue",
               "tasks": [{"id": "T1", "text": "t", "acceptance": ["done"], "constraints": []}]}),
    )]);
    let t7 = r7.tool(7);
    assert!(
        !t7.is_error,
        "structured rejection must not be a tool error: {}",
        t7.text
    );
    let j7 = t7.json.clone().unwrap();
    assert_eq!(j7["ok"], json!(false));
    assert_eq!(j7["gate"], json!("hard_stop"));
    assert_eq!(j7["rejected_reason"], json!("error 类不得 continue"));

    // session-level errors stay isError=true with the existing tokens
    let r8 = home.run_mcp(&[tool_call(
        8,
        "record_intent_review",
        json!({"classification": "complete", "decision": "continue"}),
    )]);
    let t8 = r8.tool(8);
    assert!(t8.is_error);
    assert!(t8.text.contains("必须传 session_id"), "{}", t8.text);

    // unknown tool still errors; original tools unaffected
    let r9 = home.run_mcp(&[
        tool_call(9, "no_such_tool", json!({})),
        tool_call(
            10,
            "get_governance_state",
            json!({"session_id": "session_missing"}),
        ),
    ]);
    assert!(r9.tool(9).is_error);
    assert_eq!(r9.tool(9).text, "未知工具：no_such_tool");
    let t10 = r9.tool(10);
    assert!(t10.is_error);
    assert!(t10.text.contains("不在助手状态里"), "{}", t10.text);

    // governance_enabled=false: tools/list returns the original 6, governance calls are unknown
    home.write_config(
        &json!({"launch": "none", "governance_enabled": false, "trace_enabled": false, "continuation_enabled": false}),
    );
    let run = home.run_mcp(&[
        json!({"jsonrpc": "2.0", "id": 20, "method": "tools/list", "params": {}}),
        tool_call(
            21,
            "record_intent_review",
            json!({"session_id": sid, "classification": "complete", "decision": "continue"}),
        ),
        tool_call(
            22,
            "declare_write_scope",
            json!({"session_id": sid, "paths": ["src/"]}),
        ),
        tool_call(23, "begin_write_batch", json!({"session_id": sid})),
        tool_call(24, "record_scope_evidence", json!({"session_id": sid})),
        tool_call(25, "record_task_induction", json!({"session_id": sid})),
        tool_call(26, "get_governance_state", json!({"session_id": sid})),
        tool_call(27, "get_context_status", json!({"session_id": sid})),
    ]);
    let tools = run
        .resp(20)
        .and_then(|r| r.get("result"))
        .and_then(|r| r.get("tools"))
        .and_then(Value::as_array)
        .unwrap();
    let names: Vec<&str> = tools
        .iter()
        .map(|t| t.get("name").and_then(Value::as_str).unwrap_or(""))
        .collect();
    assert_eq!(names.len(), 6);
    assert_eq!(
        names,
        vec![
            "get_context_status",
            "get_monitor_state",
            "get_relay_context",
            "adopt_handoff",
            "defer_handoff",
            "request_window_switch"
        ]
    );
    for (id, name) in [
        (21, "record_intent_review"),
        (22, "declare_write_scope"),
        (23, "begin_write_batch"),
        (24, "record_scope_evidence"),
        (25, "record_task_induction"),
        (26, "get_governance_state"),
    ] {
        let out = run.tool(id);
        assert!(out.is_error, "{name} must be unreachable when disabled");
        assert_eq!(out.text, format!("未知工具：{name}"));
    }
    let legacy = run.tool(27);
    assert!(
        !legacy.is_error,
        "original tool still works: {}",
        legacy.text
    );
}

#[test]
fn r10_n1_explicit_continue_missing_capabilities_or_directives_is_rejected() {
    let fx = selftest_fixture("l10-r10n1");
    let home = &fx.home;
    let sid = SESSION_SELFTEST;
    let archive_path = lh_core::join_node_path(
        std::path::Path::new(&fx.project),
        &[lh_core::ARCHIVE_FILENAME],
    );
    let args = json!({
        "session_id": sid,
        "handoff_prompt": "继续 B",
        "work_line": "production",
        "handoff_intent": "continue",
        "dry_run": true,
    });
    // archive missing capabilities (and directives)
    write_text(&archive_path, &archive_without("缺能力", false, false));
    record_switch_call(home, sid, &args);
    let run = home.run_mcp(&[tool_call(1, "request_window_switch", args.clone())]);
    let out = run.tool(1);
    assert!(
        out.is_error,
        "explicit continue without capabilities must be rejected: {}",
        out.text
    );
    assert!(out.text.contains("所需能力"), "text={}", out.text);

    // archive with capabilities but missing directives: still rejected, token 用户长期指令
    write_text(&archive_path, &archive_without("缺指令", true, false));
    let args2 = json!({
        "session_id": sid,
        "handoff_prompt": "继续 C",
        "work_line": "production",
        "handoff_intent": "continue",
        "dry_run": true,
    });
    record_switch_call(home, sid, &args2);
    let run2 = home.run_mcp(&[tool_call(2, "request_window_switch", args2)]);
    let out2 = run2.tool(2);
    assert!(
        out2.is_error,
        "explicit continue without directives must be rejected: {}",
        out2.text
    );
    assert!(out2.text.contains("用户长期指令"), "text={}", out2.text);
}
