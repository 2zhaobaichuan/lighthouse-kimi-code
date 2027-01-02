//! R12 `risk_consent` MCP stdio JSON-RPC contract tests against the real `lighthouse-mcp` binary.
//! Caller proofs come from production `caller_fixture` 7/8-key Pre flow (`real_pre_payload` +
//! production `record_pending_caller_tool_call`) before wire `tool.call` and MCP `tools/call`.

mod support;

use lh_core::caller::record_pending_caller_tool_call;
use lh_core::{UpdateOptions, register_session, update_state};
use serde_json::{Value, json};
use support::caller_fixture;
use support::{TempHome, now_ms, tool_call};

const SID: &str = "session_r12_mcp_rc";

fn setup_home_with_session(tag: &str, cfg_extra: Value) -> (TempHome, String, std::path::PathBuf) {
    let home = TempHome::new(tag);
    let root = home.path();
    let project = root.join("project");
    std::fs::create_dir_all(project.join(".lighthouse")).unwrap();
    std::fs::write(project.join(".lighthouse").join("enabled"), b"").unwrap();
    std::fs::create_dir_all(root.join("lighthouse")).unwrap();
    let mut cfg = json!({
        "launch": "none", "governance_enabled": true, "trace_enabled": true, "continuation_enabled": true,
        "model_limit": 100_000, "threshold": 0.99, "relay_require_context": false,
    });
    if let Some(obj) = cfg_extra.as_object() {
        for (k, v) in obj {
            cfg[k] = v.clone();
        }
    }
    home.write_config(&cfg);
    std::fs::write(root.join("config.toml"), support::CONFIG_TOML).unwrap();

    let proj_s = project.to_string_lossy().to_string();
    let sdir = root.join("sessions").join("wd_test").join(SID);
    std::fs::create_dir_all(sdir.join("agents").join("main")).unwrap();
    std::fs::write(
        sdir.join("state.json"),
        json!({"id": SID, "cwd": proj_s, "createdAt": now_ms(), "updatedAt": now_ms()}).to_string(),
    )
    .unwrap();
    let wire = sdir.join("agents").join("main").join("wire.jsonl");
    std::fs::write(&wire, "").unwrap();

    let paths = home.paths();
    let p2 = paths.clone();
    let prj = proj_s.clone();
    update_state(&paths, &UpdateOptions::default(), move |s| {
        register_session(s, &p2, SID, Some(&prj), "session-start", "disk", now_ms()).unwrap();
        if let Some(sess) = s.sessions.get_mut(SID) {
            sess.set_extra("goal_id", json!("goal_mcp_rc"));
        }
        let g = s.goals.entry("goal_mcp_rc".to_string()).or_default();
        g.fields.insert("id".into(), json!("goal_mcp_rc"));
        g.fields.insert("status".into(), json!("active"));
    })
    .unwrap()
    .unwrap();
    (home, proj_s, wire)
}

fn pre_caller_proof(
    home: &TempHome,
    wire: &std::path::Path,
    agent: &str,
    tool: &str,
    args: &Value,
    seven_keys: bool,
) -> String {
    let tcid = caller_fixture::unique_tool_call_id();
    assert!(
        !std::fs::read_to_string(wire)
            .unwrap_or_default()
            .contains(&tcid)
    );
    let mut payload =
        caller_fixture::real_pre_payload(SID, &home.str_path("project"), tool, args, &tcid);
    if seven_keys {
        payload.as_object_mut().unwrap().remove("session_title");
    }
    caller_fixture::assert_real_pre_keys(&payload);
    record_pending_caller_tool_call(&home.paths(), SID, &payload, now_ms())
        .expect("production Pre proof write");
    // Host async wire tool.call lands after Pre with matching event.toolCallId.
    caller_fixture::append_wire_tool_call_for_tcid(wire, agent, tool, args, &tcid, now_ms());
    tcid
}

fn append_user_prompt(wire: &std::path::Path, text: &str) {
    caller_fixture::append_real_user_message(wire, text);
}

#[test]
fn r12_mcp_tools_list_counts_and_enums_and_schema_sync() {
    let (home, _, _) = setup_home_with_session("schema-counts", json!({}));

    let run17 =
        home.run_mcp(&[json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}})]);
    assert_eq!(run17.status, 0);
    let tools = run17.resp(1).unwrap()["result"]["tools"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(tools.len(), 17);
    let icg = tools
        .iter()
        .find(|t| t["name"] == json!("record_intent_review"))
        .unwrap();
    let props = &icg["inputSchema"]["properties"];
    assert_eq!(
        props["classification"]["enum"],
        json!([
            "complete",
            "material_gap",
            "error",
            "conflict",
            "overreach",
            "quality_risk"
        ])
    );
    assert_eq!(
        props["gaps"]["items"]["properties"]["code"]["enum"],
        json!([
            "G-TARGET",
            "G-SCOPE",
            "G-CONFIRM",
            "G-IRREV",
            "G-CONFLICT",
            "G-PERM"
        ])
    );
    assert_eq!(
        props["decision"]["enum"],
        json!(["ask", "continue", "stop"])
    );
    assert_eq!(
        icg["inputSchema"]["required"],
        json!(["session_id", "classification", "decision"])
    );

    let rc = &props["risk_consent"];
    assert_eq!(rc["type"], json!("object"));
    assert_eq!(
        rc["properties"]["mode"]["enum"],
        json!(["no_risk_task", "ask_on_risk", "pre_authorized"])
    );
    assert_eq!(rc["properties"]["action"]["enum"], json!(["set", "revoke"]));
    let rk_enum = rc["properties"]["approved_risk_kinds"]["items"]["enum"]
        .as_array()
        .unwrap();
    assert_eq!(rk_enum.len(), 8, "7 risk kinds + R-ALL");
    for v in rk_enum {
        let s = v.as_str().unwrap();
        assert!(
            s.starts_with("R-"),
            "risk code namespace separate from G-* gap codes: {s}"
        );
    }
    // risk_consent has no goal_id/session_id/status/granted_at client fields in properties.
    for srv in ["goal_id", "session_id", "status", "granted_at"] {
        assert!(
            rc["properties"].get(srv).is_none(),
            "server field {srv} not in input properties"
        );
    }

    // Three-switch hidden counts 11 / 13 / 16 via real binary tools/list.
    for (cfg, want) in [
        (
            json!({"governance_enabled": false, "trace_enabled": true, "continuation_enabled": true}),
            11usize,
        ),
        (
            json!({"governance_enabled": true, "trace_enabled": false, "continuation_enabled": true}),
            13usize,
        ),
        (
            json!({"governance_enabled": true, "trace_enabled": true, "continuation_enabled": false}),
            16usize,
        ),
    ] {
        home.write_config(&cfg);
        let r = home
            .run_mcp(&[json!({"jsonrpc": "2.0", "id": 9, "method": "tools/list", "params": {}})]);
        assert_eq!(
            r.resp(9).unwrap()["result"]["tools"]
                .as_array()
                .unwrap()
                .len(),
            want,
            "cfg={cfg}"
        );
    }
}

#[test]
fn r12_mcp_real_stdio_risk_consent_main_ok_sub_rejected_and_status_readback() {
    let (home, _proj_s, main_wire) = setup_home_with_session("stdio-rc", json!({}));
    append_user_prompt(
        &main_wire,
        "本任务推送风险在批准范围内不用问，本任务全部危险操作不用问",
    );
    let quote = "本任务推送风险在批准范围内不用问";
    let rc_obj = json!({"mode": "pre_authorized", "approved_risk_kinds": ["R-EXTERNAL"], "source_quote": quote});
    let args = json!({"session_id": SID, "classification": "complete", "decision": "continue", "risk_consent": rc_obj});

    // Main 8-key Pre proof -> wire -> real MCP stdio tools/call.
    pre_caller_proof(
        &home,
        &main_wire,
        "main",
        "record_intent_review",
        &args,
        false,
    );
    let r1 = home.run_mcp(&[tool_call(1, "record_intent_review", args.clone())]);
    let t1 = r1.tool(1);
    assert!(
        !t1.is_error,
        "business result is isError=false: {}",
        t1.text
    );
    let j1 = t1.json.unwrap();
    assert_eq!(j1["ok"], json!(true), "{j1}");
    assert_eq!(j1["risk_consent"]["mode"], json!("pre_authorized"));
    assert_eq!(j1["risk_consent"]["goal_id"], json!("goal_mcp_rc"));

    // get_context_status via real MCP stdio returns same goal risk_consent summary.
    let rs = home.run_mcp(&[tool_call(
        2,
        "get_context_status",
        json!({"session_id": SID}),
    )]);
    let js = rs.tool(2).json.unwrap();
    assert_eq!(js["risk_consent"]["mode"], json!("pre_authorized"), "{js}");
    assert_eq!(js["risk_consent"]["status"], json!("active"));
    assert_eq!(js["risk_consent"]["goal_id"], json!("goal_mcp_rc"));
    assert_eq!(js["risk_consent"]["source_quote"], json!(quote));

    // state.json stores risk_consent under goals[goal_mcp_rc].risk_consent.
    let st = home.read_state_json();
    assert_eq!(
        st["goals"]["goal_mcp_rc"]["risk_consent"]["mode"],
        json!("pre_authorized")
    );

    // Subagent proof via agent-0 wire -> real MCP stdio rejects risk_consent write, state unchanged.
    let sub_args = json!({"session_id": SID, "classification": "complete", "decision": "continue", "risk_consent": {"mode": "no_risk_task", "approved_risk_kinds": []}});
    let sub_wire = main_wire
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("agent-0")
        .join("wire.jsonl");
    std::fs::create_dir_all(sub_wire.parent().unwrap()).unwrap();
    std::fs::write(&sub_wire, "").unwrap();
    let before_sub = std::fs::read(home.state_path()).unwrap();
    // Use sub wire path in pre proof helper (manual 7-key Pre flow for agent-0):
    let tcid_sub = caller_fixture::unique_tool_call_id();
    let p_sub = caller_fixture::real_pre_payload(
        SID,
        &home.str_path("project"),
        "record_intent_review",
        &sub_args,
        &tcid_sub,
    );
    let mut p_sub7 = p_sub.clone();
    p_sub7.as_object_mut().unwrap().remove("session_title");
    caller_fixture::assert_real_pre_keys(&p_sub7);
    record_pending_caller_tool_call(&home.paths(), SID, &p_sub7, now_ms()).unwrap();
    caller_fixture::append_wire_tool_call_for_tcid(
        &sub_wire,
        "agent-0",
        "record_intent_review",
        &sub_args,
        &tcid_sub,
        now_ms(),
    );

    let r2 = home.run_mcp(&[tool_call(3, "record_intent_review", sub_args)]);
    let t2 = r2.tool(3);
    assert!(!t2.is_error);
    let j2 = t2.json.unwrap();
    assert_eq!(
        j2["ok"],
        json!(false),
        "subagent rejected over real stdio MCP: {j2}"
    );
    assert_eq!(
        std::fs::read(home.state_path()).unwrap(),
        before_sub,
        "state.json byte-identical after subagent stdio call"
    );

    // Normal non-risk record_intent_review without risk_consent still works without Pre proof over stdio (R10 contract).
    let plain = home.run_mcp(&[tool_call(
        4,
        "record_intent_review",
        json!({"session_id": SID, "classification": "complete", "decision": "continue"}),
    )]);
    assert_eq!(plain.tool(4).json.unwrap()["ok"], json!(true));
    assert_eq!(
        home.read_state_json()["goals"]["goal_mcp_rc"]["risk_consent"]["mode"],
        json!("pre_authorized"),
        "ordinary intent review leaves goal risk_consent intact"
    );
}
