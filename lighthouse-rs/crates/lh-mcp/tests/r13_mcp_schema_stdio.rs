//! R13 MCP stdio JSON-RPC contract tests: tools/list counts 17/11/13/16, schema required/enum closures
//! unchanged, optional requirement_updates schema exact, and real stdio execution of combined
//! record_intent_review and requirement_updates using real `lighthouse-tool.exe` Pre subprocess proofs.

mod support;

use lh_core::Paths;
use serde_json::{Value, json};
use support::caller_fixture;
use support::{TempHome, now_ms};

const SID: &str = "session_r13_mcp_stdio";
const GID: &str = "goal_r13_mcp_stdio";

fn setup_home(
    tag: &str,
    cfg_extra: Value,
) -> (TempHome, std::path::PathBuf, std::path::PathBuf, String) {
    let home = TempHome::new(tag);
    let root = home.path().to_path_buf();
    let project = root.join("project");
    std::fs::create_dir_all(project.join(".lighthouse")).unwrap();
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(project.join(".lighthouse/enabled"), b"").unwrap();
    std::fs::write(project.join(lh_core::ARCHIVE_FILENAME), "# 档案\n").unwrap();
    std::fs::write(project.join("src/a.rs"), "fn a() {}\n").unwrap();
    std::fs::create_dir_all(root.join("lighthouse")).unwrap();
    let mut cfg = json!({
        "launch": "none", "governance_enabled": true, "trace_enabled": true, "continuation_enabled": true,
        "model_limit": 100_000, "threshold": 0.99, "relay_require_context": false, "intent_gate": "ask",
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
    std::fs::write(
        &wire,
        format!(
            "{}\n{}\n",
            json!({"type": "llm.request", "modelAlias": "test/model", "time": now_ms() - 100}),
            json!({"type": "token_counting.measured", "tokens": 1000, "time": now_ms()})
        ),
    )
    .unwrap();
    let paths: Paths = home.paths();
    let p2 = paths.clone();
    let prj = proj_s.clone();
    let ap = project
        .join("goal-archive.md")
        .to_string_lossy()
        .to_string();
    std::fs::write(&ap, "# 目标档案\n\n## 四 进度快照\n### 下一步\n- x\n\n## 九 当前工作线\n- **本轮工作线**：production\n").unwrap();
    let gid_s = GID.to_string();
    lh_core::update_state(&paths, &lh_core::UpdateOptions::default(), move |s| {
        lh_core::register_session(s, &p2, SID, Some(&prj), "session-start", "disk", now_ms())
            .unwrap();
        if let Some(sess) = s.sessions.get_mut(SID) {
            sess.set_extra("goal_id", json!(gid_s.clone()));
            sess.set_extra("cwd", json!(prj.clone()));
        }
        let g = s.goals.entry(gid_s.clone()).or_default();
        g.fields.insert("id".into(), json!(gid_s.clone()));
        g.fields.insert("status".into(), json!("active"));
        g.fields.insert("project_root".into(), json!(prj.clone()));
        g.fields.insert("archive_path".into(), json!(ap));
    })
    .unwrap()
    .unwrap();
    (home, project, wire, proj_s)
}

fn pre_proof_via_subprocess(
    home: &TempHome,
    project: &std::path::Path,
    tool: &str,
    args: &Value,
    agent_wire: &std::path::Path,
    agent_id: &str,
    seven_keys: bool,
) -> String {
    let sdir = home.path().join("sessions").join("wd_test").join(SID);
    let (out, tcid) = caller_fixture::real_pre_subprocess(
        home.path(),
        &sdir,
        project,
        SID,
        tool,
        args,
        seven_keys,
    );
    assert_eq!(out.exit_code, 0, "Pre subprocess exit 0: {}", out.stderr);
    assert!(lh_core::caller::caller_proof_file_path(&home.paths(), SID, &tcid).is_file());
    caller_fixture::append_wire_tool_call_for_tcid(
        agent_wire,
        agent_id,
        tool,
        args,
        &tcid,
        now_ms(),
    );
    tcid
}

fn call_mcp_tool(
    home: &TempHome,
    project: &std::path::Path,
    id: u64,
    name: &str,
    args: &Value,
) -> (bool, Value) {
    let bin = caller_fixture::find_workspace_bin("lighthouse-mcp.exe");
    let req = json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": args}});
    let out = caller_fixture::run_mcp_stdio_subprocess(&bin, home.path(), project, &[req]);
    assert_eq!(out.exit_code, 0, "mcp subprocess exit 0: {}", out.stderr);
    let mut found: Option<Value> = None;
    for line in out.stdout.lines().filter(|l| !l.trim().is_empty()) {
        let v: Value = serde_json::from_str(line).unwrap();
        if v.get("id").and_then(Value::as_u64) == Some(id) {
            found = Some(v);
        }
    }
    let resp = found.expect("response for request id");
    let result = &resp["result"];
    let is_err = result
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let text = result
        .pointer("/content/0/text")
        .and_then(Value::as_str)
        .expect("tool text");
    (
        is_err,
        serde_json::from_str(text).expect("tool result JSON"),
    )
}

#[test]
fn r13_mcp_tools_list_counts_required_and_enum_sets_unchanged() {
    let (home, _p, _w, _ps) = setup_home("schema", json!({}));
    let bin = caller_fixture::find_workspace_bin("lighthouse-mcp.exe");
    let list_out = caller_fixture::run_mcp_stdio_subprocess(
        &bin,
        home.path(),
        home.path(),
        &[json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}})],
    );
    assert_eq!(list_out.exit_code, 0);
    let first: Value = serde_json::from_str(list_out.stdout.lines().next().unwrap()).unwrap();
    let tools = first["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 17);
    let icg = tools
        .iter()
        .find(|t| t["name"] == json!("record_intent_review"))
        .unwrap();
    assert_eq!(
        icg["inputSchema"]["required"],
        json!(["session_id", "classification", "decision"])
    );
    assert_eq!(
        icg["inputSchema"]["properties"]["classification"]["enum"],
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
        icg["inputSchema"]["properties"]["decision"]["enum"],
        json!(["ask", "continue", "stop"])
    );
    assert_eq!(
        icg["inputSchema"]["properties"]["gaps"]["items"]["properties"]["code"]["enum"],
        json!([
            "G-TARGET",
            "G-SCOPE",
            "G-CONFIRM",
            "G-IRREV",
            "G-CONFLICT",
            "G-PERM"
        ])
    );

    let ind = tools
        .iter()
        .find(|t| t["name"] == json!("record_task_induction"))
        .unwrap();
    assert_eq!(
        ind["inputSchema"]["required"],
        json!([
            "session_id",
            "verbatim_items",
            "explicit_constraints",
            "inferred",
            "missing",
            "tasks",
            "excluded"
        ]),
        "record_task_induction top-level required unchanged (7 keys)"
    );
    let ru = &ind["inputSchema"]["properties"]["requirement_updates"];
    assert_eq!(ru["type"], json!("array"));
    assert_eq!(
        ru["items"]["properties"]["disposition"]["enum"],
        json!(["task", "answered", "excluded", "await_user"])
    );
    assert_eq!(ru["items"]["required"], json!(["req_id", "disposition"]));
    assert!(
        !ru["items"]["properties"]["disposition"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str() == Some("unreviewed"))
    );

    // Three-switch hidden counts 11 / 13 / 16 unchanged.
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
        let mut m = cfg.as_object().unwrap().clone();
        m.insert("launch".into(), json!("none"));
        m.insert("model_limit".into(), json!(100_000));
        home.write_config(&Value::Object(m));
        let out = caller_fixture::run_mcp_stdio_subprocess(
            &bin,
            home.path(),
            home.path(),
            &[json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})],
        );
        let v: Value = serde_json::from_str(out.stdout.lines().next().unwrap()).unwrap();
        assert_eq!(
            v["result"]["tools"].as_array().unwrap().len(),
            want,
            "cfg {cfg}"
        );
    }
}

#[test]
fn r13_mcp_stdio_combined_risk_and_requirement_updates_and_status_readback() {
    let (home, project, wire, _proj_s) = setup_home("stdio", json!({}));
    caller_fixture::append_real_user_message(
        &wire,
        "本任务外部上传网页不用逐次问我；非技术细节授权你自己裁决",
    );

    // 1. Combined record_intent_review over real MCP stdio after real Pre subprocess proof.
    let combo_args = json!({
        "session_id": SID, "classification": "complete", "decision": "continue",
        "mode_action": "self_fill", "source_quote": "非技术细节授权你自己裁决",
        "risk_consent": {
            "mode": "pre_authorized", "approved_risk_kinds": ["R-EXTERNAL"],
            "source_quote": "本任务外部上传网页不用逐次问我"
        }
    });
    pre_proof_via_subprocess(
        &home,
        &project,
        "record_intent_review",
        &combo_args,
        &wire,
        "main",
        true,
    );
    let (is_err, c_res) = call_mcp_tool(&home, &project, 10, "record_intent_review", &combo_args);
    assert!(!is_err, "business rejection not used for ok result");
    assert_eq!(c_res["ok"], json!(true), "{c_res}");
    assert_eq!(
        c_res["risk_consent"]["covered_risk_kinds"],
        json!(["R-EXTERNAL"])
    );
    assert_eq!(c_res["mode"], json!("self_fill"));

    // 2. Append boss requirement message to main wire; reconcile via real UPS hook subprocess.
    let req_text = "老板新要求：补一个导出文件名清洗函数并写测试";
    caller_fixture::append_wire_line(
        &wire,
        &json!({
            "type": "turn.prompt", "agentId": "main", "origin": {"kind": "user"},
            "input": [{"type": "text", "text": req_text}], "time": now_ms(),
        }),
    );
    let ups_out = caller_fixture::run_tool_hook_subprocess(
        home.path(),
        &project,
        "user-prompt-submit",
        &json!({"hook_event_name": "UserPromptSubmit", "session_id": SID, "cwd": project.to_string_lossy(), "client_type": "kimi_code_cli", "prompt": req_text, "is_steer": false}),
        &[],
    );
    assert_eq!(ups_out.exit_code, 0);
    assert!(ups_out.stdout.contains("【灯塔老板需求账本"));

    // 3. get_context_status over real stdio returns boss_requirements with unreviewed item and boss_reqs_view read-only.
    let (e_st, st1) = call_mcp_tool(
        &home,
        &project,
        11,
        "get_context_status",
        &json!({"session_id": SID}),
    );
    assert!(!e_st);
    // Both real user prompts in wire are mechanically collected (initial risk quote prompt + new requirement prompt).
    assert_eq!(
        st1["boss_requirements"]["unreviewed_count"],
        json!(2),
        "{st1}"
    );
    assert_eq!(st1["boss_requirements"]["enabled"], json!(true));
    let open_arr = st1["boss_requirements"]["open_items"].as_array().unwrap();
    let rid = open_arr
        .iter()
        .find(|it| it["preview"].as_str() == Some(req_text))
        .expect("open_items contains req_text item")["req_id"]
        .as_str()
        .unwrap()
        .to_string();
    let rid_first = open_arr
        .iter()
        .find(|it| it["req_id"].as_str() != Some(rid.as_str()))
        .unwrap()["req_id"]
        .as_str()
        .unwrap()
        .to_string();

    // 4. Subagent stdio requirement_updates rejected via real Pre subprocess landed in subagent wire.
    let sub_wire = home
        .path()
        .join("sessions/wd_test")
        .join(SID)
        .join("agents/agent-1/wire.jsonl");
    std::fs::create_dir_all(sub_wire.parent().unwrap()).unwrap();
    std::fs::write(&sub_wire, b"").unwrap();
    let sub_upd = json!([{"req_id": rid, "disposition": "excluded", "reason": "子代理想排除"}]);
    let sub_args = json!({
        "session_id": SID, "verbatim_items": [], "explicit_constraints": [], "inferred": [],
        "missing": [], "tasks": [], "excluded": [], "requirement_updates": sub_upd
    });
    let before_sub = std::fs::read(home.state_path()).unwrap();
    pre_proof_via_subprocess(
        &home,
        &project,
        "record_task_induction",
        &sub_args,
        &sub_wire,
        "agent-1",
        false,
    );
    // Land tool.result in subagent wire? MCP called immediately while subagent running -> rejected running-subagent / non-main.
    let (se, sr) = call_mcp_tool(&home, &project, 12, "record_task_induction", &sub_args);
    assert!(
        !se,
        "requirement_updates business rejection uses isError=false envelope: {sr}"
    );
    assert_eq!(
        sr["ok"],
        json!(false),
        "subagent stdio requirement_updates rejected"
    );
    assert_eq!(
        std::fs::read(home.state_path()).unwrap(),
        before_sub,
        "state.json byte-identical after subagent rejection"
    );
    // End subagent in wire so running_subagents stops blocking unrelated main calls.
    caller_fixture::append_wire_line(
        &sub_wire,
        &json!({"type": "agent.turn.ended", "agentId": "agent-1", "time": now_ms(), "outcome": "completed"}),
    );

    // 5. Main stdio requirement_updates (task + answer first prompt) succeeds once; replay over stdio rejected.
    let main_upd = json!([
        {"req_id": rid, "disposition": "task", "plan_ref": "下一步#导出清洗", "acceptance": ["单测绿"]},
        {"req_id": rid_first, "disposition": "answered", "reason": "风险口径说明已在组合登记中处理"}
    ]);
    let main_args = json!({
        "session_id": SID, "verbatim_items": [], "explicit_constraints": [], "inferred": [],
        "missing": [], "tasks": [], "excluded": [], "requirement_updates": main_upd
    });
    pre_proof_via_subprocess(
        &home,
        &project,
        "record_task_induction",
        &main_args,
        &wire,
        "main",
        true,
    );
    let (me, mr) = call_mcp_tool(&home, &project, 13, "record_task_induction", &main_args);
    assert!(!me);
    assert_eq!(mr["ok"], json!(true), "{mr}");
    assert_eq!(mr["remaining"]["unreviewed_count"], json!(0));
    assert_eq!(mr["remaining"]["open_task_count"], json!(1));
    let (me2, mr2) = call_mcp_tool(&home, &project, 14, "record_task_induction", &main_args);
    assert!(!me2);
    assert_eq!(
        mr2["ok"],
        json!(false),
        "stdio replay of consumed requirement_updates proof rejected"
    );

    // 6. status readback via stdio shows open task and zero unreviewed.
    let (_, st2) = call_mcp_tool(
        &home,
        &project,
        15,
        "get_context_status",
        &json!({"session_id": SID}),
    );
    assert_eq!(st2["boss_requirements"]["open_task_count"], json!(1));
    assert_eq!(st2["boss_requirements"]["unreviewed_count"], json!(0));
}
