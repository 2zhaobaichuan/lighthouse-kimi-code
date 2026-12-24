mod support;

use std::collections::BTreeSet;
use std::path::PathBuf;

use serde_json::{Value, json};
use support::{
    TempHome, add_registered_session, append_tool_call, append_wire_record, default_goal_id,
    mk_session, now_ms, tool_call,
};

const CONT_TOOL: &str = "record_continuation_directive";

const ORIG6: [&str; 6] = [
    "get_context_status",
    "get_monitor_state",
    "get_relay_context",
    "adopt_handoff",
    "defer_handoff",
    "request_window_switch",
];
const GOV6: [&str; 6] = [
    "record_intent_review",
    "declare_write_scope",
    "begin_write_batch",
    "record_scope_evidence",
    "record_task_induction",
    "get_governance_state",
];
const TRACE4: [&str; 4] = [
    "trace_archive",
    "trace_relay",
    "trace_wire",
    "trace_artifacts",
];

fn names_of(v: &Value) -> Vec<String> {
    v.as_array()
        .expect("tools array")
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect()
}

fn expected_matrix_names(gov: bool, trace: bool, cont: bool) -> Vec<String> {
    let mut v = Vec::new();
    for s in ORIG6 {
        v.push(s.to_string());
    }
    if gov {
        for s in GOV6 {
            v.push(s.to_string());
        }
    }
    if trace {
        for s in TRACE4 {
            v.push(s.to_string());
        }
    }
    if cont {
        v.push(CONT_TOOL.to_string());
    }
    v
}

fn tools_from_run(run: &support::RunResult, id: i64) -> Vec<Value> {
    run.resp(id)
        .and_then(|r| r.pointer("/result/tools"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| panic!("tools list id={id} missing"))
}

fn setup_mcp_project(home: &TempHome) -> (String, String, PathBuf) {
    let sid = format!("session_l14_mcp_{}", support::next_id("s"));
    let project = home.path().join(format!("proj_{sid}"));
    std::fs::create_dir_all(project.join(".lighthouse")).unwrap();
    std::fs::write(project.join(".lighthouse/enabled"), b"").unwrap();
    let archive = project.join("archive.md");
    std::fs::write(
        &archive,
        "# 档案\n\n- 工作线：toolchain\n\n## 所需能力\n- Skill test-skill\n\n## 用户长期指令\n- 完成阶段后暂停\n\n## 下一步\n- 继续验证步骤\n\n## 待拍板\n- 无\n",
    )
    .unwrap();
    let proj_s = project.to_string_lossy().to_string();
    mk_session(home, &sid, &proj_s, Some(1000));
    add_registered_session(home, &sid, &proj_s);
    let gid = default_goal_id(&sid);
    home.update_state(|s| {
        s["goals"][&gid]["archive_path"] = json!(archive.to_string_lossy().to_string());
        s["sessions"][&sid]["goal_archive"] = json!(archive.to_string_lossy().to_string());
    });
    (sid, gid, project)
}

fn list_req(id: i64) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/list", "params": {}})
}

fn inproc_tool(home: &TempHome, name: &str, args: Value) -> (bool, String, Option<Value>) {
    let req = lh_mcp::Request {
        id: json!(1),
        method: Value::String("tools/call".into()),
        params: Some(json!({"name": name, "arguments": args})),
    };
    let resp = lh_mcp::handle_request(&home.paths(), &req);
    let is_err = resp["result"]["isError"].as_bool().unwrap_or(false);
    let text = resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let j = serde_json::from_str::<Value>(&text).ok();
    (is_err, text, j)
}

#[test]
fn l14_cfg_02_rollback_mcp_tools_and_call_gate() {
    // In-process tools_for_flags checks: (T,T,F) = 16 identical to tools_value first 16; (F,F,F) = 6.
    let t16 = lh_mcp::tools_for_flags(true, true, false);
    assert_eq!(t16.as_array().unwrap().len(), 16);
    assert_eq!(names_of(&t16), expected_matrix_names(true, true, false));
    assert_eq!(
        &t16.as_array().unwrap()[..],
        &lh_mcp::tools_value().as_array().unwrap()[..16]
    );
    let fff = lh_mcp::tools_for_flags(false, false, false);
    assert_eq!(names_of(&fff), expected_matrix_names(false, false, false));

    // Real MCP stdio subprocess with cont=false: 16 tools, trace 4 callable with ok field.
    let home = TempHome::new("l14-cfg02");
    let (sid, gid, project) = setup_mcp_project(&home);
    let art = project.join("artifact.txt");
    std::fs::write(&art, b"trace payload").unwrap();
    home.write_config(&json!({
        "launch": "none", "governance_enabled": true, "trace_enabled": true,
        "continuation_enabled": false
    }));
    let state_before = std::fs::read(home.state_path()).unwrap();
    let run = home.run_mcp(&[
        list_req(1),
        tool_call(2, "trace_artifacts", json!({"paths": [art.to_string_lossy().to_string()]})),
        tool_call(
            3,
            CONT_TOOL,
            json!({"session_id": sid, "goal_id": gid, "action": "grant", "mode": "until_done", "scope": ["toolchain"], "stop_conditions": ["goal_complete", "quota_exhausted"], "source_quote": "回滚下应拒绝"}),
        ),
    ]);
    assert_eq!(run.status, 0, "stderr={}", run.stderr);
    let tools = tools_from_run(&run, 1);
    assert_eq!(tools.len(), 16);
    assert!(!names_of(&json!(tools)).iter().any(|n| n == CONT_TOOL));
    let t_trace = run.tool(2);
    assert!(!t_trace.is_error, "trace still works: {}", t_trace.text);
    assert_eq!(t_trace.json.unwrap()["ok"], json!(true));
    let t_cont = run.tool(3);
    assert!(t_cont.is_error, "cont tool off must be isError=true");
    assert_eq!(t_cont.text, "未知工具：record_continuation_directive");
    assert_eq!(std::fs::read(home.state_path()).unwrap(), state_before);

    // handle_request layer too; no governance audit dir created; no continuation read/written.
    let (is_err, text, _) = inproc_tool(&home, CONT_TOOL, json!({"session_id": sid}));
    assert!(is_err);
    assert_eq!(text, "未知工具：record_continuation_directive");
    let name_v = Value::String(CONT_TOOL.to_string());
    let direct_err =
        lh_core::tools::dispatch_tool(&home.paths(), Some(&name_v), &json!({"session_id": sid}))
            .expect_err("dispatch Err");
    assert_eq!(
        direct_err.message(),
        "未知工具：record_continuation_directive"
    );
    assert!(!project.join(".lighthouse/governance").exists());
    assert_eq!(std::fs::read(home.state_path()).unwrap(), state_before);

    // (F,F,F) via handle_request tools/list is 6 tools.
    home.write_config(&json!({
        "launch": "none", "governance_enabled": false, "trace_enabled": false,
        "continuation_enabled": false
    }));
    let req = lh_mcp::Request {
        id: json!(9),
        method: Value::String("tools/list".into()),
        params: None,
    };
    let resp = lh_mcp::handle_request(&home.paths(), &req);
    let list_val = &resp["result"]["tools"];
    assert_eq!(list_val.as_array().unwrap().len(), 6);
    assert_eq!(
        names_of(list_val),
        expected_matrix_names(false, false, false)
    );
}

#[test]
fn l14_reg_01_tools_matrix_8_combos_and_schema_snapshots() {
    let matrix = [
        (true, true, true, 17usize),
        (true, true, false, 16),
        (true, false, true, 13),
        (true, false, false, 12),
        (false, true, true, 11),
        (false, true, false, 10),
        (false, false, true, 7),
        (false, false, false, 6),
    ];
    for (gov, trace, cont, n) in matrix {
        let v = lh_mcp::tools_for_flags(gov, trace, cont);
        assert_eq!(v.as_array().unwrap().len(), n, "{gov}/{trace}/{cont}");
        assert_eq!(names_of(&v), expected_matrix_names(gov, trace, cont));
    }
    let all17 = lh_mcp::tools_value().as_array().unwrap();
    assert_eq!(all17.len(), 17);
    assert_eq!(all17[16]["name"], json!(CONT_TOOL));

    // Default empty config {} -> 17 tools via real MCP subprocess.
    let home = TempHome::new("l14-reg01");
    home.write_config(&json!({}));
    let run_def = home.run_mcp(&[list_req(1)]);
    let def_tools = tools_from_run(&run_def, 1);
    assert_eq!(def_tools.len(), 17);
    assert_eq!(
        names_of(&json!(def_tools)),
        expected_matrix_names(true, true, true)
    );
    assert_eq!(
        def_tools[..16],
        lh_mcp::tools_value().as_array().unwrap()[..16]
    );

    // Broken config JSON -> fallback 17 via handle_request and subprocess; file bytes untouched.
    std::fs::write(home.config_path(), b"{ not valid json").unwrap();
    let req_list = lh_mcp::Request {
        id: json!(2),
        method: Value::String("tools/list".into()),
        params: None,
    };
    let resp_bad = lh_mcp::handle_request(&home.paths(), &req_list);
    assert_eq!(resp_bad["result"]["tools"].as_array().unwrap().len(), 17);
    let run_bad = home.run_mcp(&[list_req(3)]);
    assert_eq!(tools_from_run(&run_bad, 3).len(), 17);
    assert_eq!(
        std::fs::read(home.config_path()).unwrap(),
        b"{ not valid json"
    );

    // request_window_switch schema invariants: name/description/required unchanged, 18 original props unchanged.
    let sw_desc = lh_core::copy::SWITCH_TOOL_DESC;
    let wl_desc = lh_core::copy::SWITCH_WORK_LINE_DESC;
    let hi_desc = lh_core::copy::SWITCH_HANDOFF_INTENT_DESC;
    let os_desc = lh_core::copy::SWITCH_ALLOW_OVERSIZE_DESC;
    let tv = lh_mcp::tools_value().as_array().unwrap();
    let sw = &tv[5];
    assert_eq!(sw["name"], json!("request_window_switch"));
    assert_eq!(sw["description"].as_str().unwrap(), sw_desc);
    assert_eq!(
        sw["inputSchema"]["required"],
        json!(["handoff_prompt", "session_id"])
    );
    let orig18: Value = json!({
        "handoff_prompt": {
          "type": "string",
          "description": "上一窗口交接正文：当前进度、下一步、关键文件绝对路径、坑与注意事项。"
        },
        "session_id": {
          "type": "string",
          "description": "本窗口会话ID（首条用户消息/提醒里会给出）。必传，否则拒绝交班。"
        },
        "goal_id": {
          "type": "string",
          "description": "目标ID：缺省沿用当前会话目标；同一目标的接力窗口必须一致。填写既有目标可显式汇合，但禁止跨项目。"
        },
        "goal_title": {
          "type": "string",
          "description": "目标名称：用于同项目多会话候选列表与新会话标题；应能区分互不相关的工作。"
        },
        "goal_objective": {
          "type": "string",
          "description": "目标说明：本目标要完成什么、完成边界是什么；不改变用户长期指令。"
        },
        "goal_archive": {
          "type": "string",
          "description": "目标档案（可选）：项目目录内的 Markdown 路径或相对路径。缺省用当前目标绑定档案；新目标自动分配 .lighthouse/goals/ 独立档案；显式切换目标时不带当前会话档案。"
        },
        "required_capabilities": {
          "type": "string",
          "description": "本项目所需能力（插件/Skill/MCP，灯塔除外）的 Markdown 列表；缺省时自动读接手必读.md 对应章节。"
        },
        "user_directives": {
          "type": "string",
          "description": "用户长期指令与阶段目标（完成到什么程度暂停、交付节奏、禁止事项）的 Markdown 列表；缺省时自动读档案。"
        },
        "work_line": {
          "type": "string",
          "enum": ["production", "toolchain", "maintenance", "research", "mixed"],
          "description": wl_desc
        },
        "handoff_intent": {
          "type": "string",
          "enum": ["continue", "await_user", "await_decision", "closed"],
          "description": hi_desc
        },
        "changed_scope": {
          "type": "string",
          "description": "上一窗口改动的对象范围，例如「技能本体（condense-novel-engine），项目文件零改动」——防止新窗口把\"工具链改了\"误当\"项目已达新标准\"。"
        },
        "next_action": {
          "type": "string",
          "description": "新窗口第一动作（一句话），例如「向用户汇报技能改进情况，并问还有没有其他需求」。"
        },
        "do_not": {
          "type": "string",
          "description": "禁止事项 Markdown 列表（本窗口交接专用的硬禁止），例如「不得执行小说项目生产」「不得按档案下一步顺推」。"
        },
        "allow_missing_context": {
          "type": "boolean",
          "description": "确实没有所需能力/用户长期指令时传 true；接力包会带 ⚠ 让新窗口先向用户确认。"
        },
        "allow_oversize": {
          "type": "boolean",
          "description": os_desc
        },
        "expected_current_handoff_id": {
          "type": "string",
          "description": "当前 head 的 handoff_id（R06）：同一会话同一目标复活后再次正式交班必须传入，且必须等于当前 head；缺失或与当前 head 不符时拒绝正式交班。dry-run 不要求。"
        },
        "state_manifest": {
          "type": ["object", "null"],
          "description": "状态胶囊 capsule envelope（R11/R12，可选）：提供时校验必需字段与 manifest_path/manifest_sha256 复算、goal_id/generation/parent_handoff_id 匹配；通过后原样落盘 state_manifest，并在响应返回派生 capsule_status。缺失或 null 走 legacy 路径（legacy_unverified=true）。"
        },
        "dry_run": {
          "type": "boolean",
          "description": "true 时校验并预览（含目录/配对/接力包；api 还共享正式建窗的服务、来源会话与有效模型只读预检），不写交接文件、不改交班状态或目标绑定、不建会话/窗口；可能回收已终止子代理标记、写日志，并尝试写剪贴板且如实返回结果。"
        }
    });
    let props = sw["inputSchema"]["properties"].as_object().unwrap();
    assert_eq!(orig18.as_object().unwrap().len(), 18);
    assert_eq!(props.len(), 20);
    for (k, v) in orig18.as_object().unwrap() {
        assert_eq!(props.get(k), Some(v), "original prop {k} unchanged");
    }
    let new_keys: BTreeSet<&String> = props
        .keys()
        .filter(|k| !orig18.as_object().unwrap().contains_key(*k))
        .collect();
    let expected_new: BTreeSet<&String> =
        ["user_message_authorizes_continue", "user_continue_quote"]
            .iter()
            .map(|s| props.keys().find(|k| k.as_str() == *s).unwrap())
            .collect();
    assert_eq!(new_keys, expected_new);
    assert_eq!(
        props["user_message_authorizes_continue"]["type"],
        json!("boolean")
    );
    assert_eq!(props["user_continue_quote"]["type"], json!("string"));
    assert_eq!(
        props["user_message_authorizes_continue"]["description"],
        json!(
            "可选，缺省 false：本轮用户消息是否明确授权新窗口继续（语义真伪由调用方模型判断，插件只验结构与 user_continue_quote 非空 ≤500 字）；true 时 resume_decision.basis=user_message 优先于持续指令。"
        )
    );
    assert_eq!(
        props["user_continue_quote"]["description"],
        json!(
            "可选，≤500 字：本轮用户授权继续的原话引用；user_message_authorizes_continue=true 时必填（缺失/空/超长则入参错误、不生成接力包）；插件不做关键词判定。"
        )
    );

    // Also protocol.rs expected_tools() sync check: source file contains all 17 exact names and expected_tools comparison.
    let protocol_src = include_str!("protocol.rs");
    for tool in all17 {
        let n = tool["name"].as_str().unwrap();
        assert!(protocol_src.contains(&format!("\"name\": \"{n}\"")));
    }

    // 17th tool schema required fields do NOT include mode/scope/stop_conditions.
    assert_eq!(
        tv[16]["inputSchema"]["required"],
        json!(["session_id", "goal_id", "action", "source_quote"])
    );
    assert_eq!(
        tv[16]["inputSchema"]["properties"]
            .as_object()
            .unwrap()
            .len(),
        7
    );
}

#[test]
fn l14_reg_02_stdio_subprocess_tools_and_call_iserror() {
    let home = TempHome::new("l14-reg02");
    let (sid, gid, _project) = setup_mcp_project(&home);
    home.write_config(&json!({"launch": "none"}));

    let run1 = home.run_mcp(&[
        list_req(1),
        tool_call(
            2,
            CONT_TOOL,
            json!({"session_id": sid, "goal_id": "goal_not_bound_other", "action": "grant", "mode": "until_done", "scope": ["toolchain"], "stop_conditions": ["goal_complete", "quota_exhausted"], "source_quote": "跨目标拒绝测试"}),
        ),
        tool_call(
            3,
            CONT_TOOL,
            json!({"session_id": sid, "goal_id": gid, "action": "grant", "mode": "until_done", "scope": ["toolchain"], "stop_conditions": ["goal_complete", "quota_exhausted"], "source_quote": ""}),
        ),
    ]);
    assert_eq!(run1.status, 0, "stderr={}", run1.stderr);
    let tools1 = tools_from_run(&run1, 1);
    assert_eq!(tools1.len(), 17);
    assert_eq!(tools1[16]["name"], json!(CONT_TOOL));
    for id in [2, 3] {
        let t = run1.tool(id);
        assert!(
            !t.is_error,
            "business rejection must be isError=false: {}",
            t.text
        );
        let text_json: Value = serde_json::from_str(&t.text).unwrap();
        assert_eq!(text_json["ok"], json!(false));
        assert_eq!(text_json["status"], json!("rejected"));
        assert_eq!(t.json.unwrap(), text_json);
    }

    // Also handle_request in-process business rejection isError=false.
    let (is_err_biz, _, j_biz) = inproc_tool(
        &home,
        CONT_TOOL,
        json!({"session_id": sid, "goal_id": "goal_other", "action": "grant", "source_quote": "x"}),
    );
    assert!(!is_err_biz);
    assert_eq!(j_biz.unwrap()["status"], json!("rejected"));

    // Turn off continuation_enabled: new subprocess list excludes tool, call is isError=true exact text.
    home.write_config(&json!({"launch": "none", "continuation_enabled": false}));
    let run2 = home.run_mcp(&[
        list_req(4),
        tool_call(
            5,
            CONT_TOOL,
            json!({"session_id": sid, "goal_id": gid, "action": "grant", "mode": "until_done", "scope": ["toolchain"], "stop_conditions": ["goal_complete", "quota_exhausted"], "source_quote": "开关关闭调用"}),
        ),
    ]);
    let tools2 = tools_from_run(&run2, 4);
    assert_eq!(tools2.len(), 16);
    assert!(!names_of(&json!(tools2)).contains(&CONT_TOOL.to_string()));
    let t5 = run2.tool(5);
    assert!(t5.is_error);
    assert_eq!(t5.text, "未知工具：record_continuation_directive");
}

#[test]
fn l14_mcp_call_02_subagent_is_error_false() {
    let home = TempHome::new("l14-call02-mcp");
    let (sid, gid, _project) = setup_mcp_project(&home);
    home.write_config(&json!({"launch": "none"}));
    let args = json!({
        "session_id": sid, "goal_id": gid, "action": "grant", "mode": "until_done",
        "scope": ["toolchain"], "stop_conditions": ["goal_complete", "quota_exhausted"],
        "source_quote": "子代理经 MCP tools/call 调用"
    });
    // Only in agent-1 wire (non-ended so subagent running or agent caller check rejects).
    append_tool_call(&home, &sid, "agent-1", CONT_TOOL, &args, now_ms());
    let before_goals = home.state().goals;
    let run = home.run_mcp(&[tool_call(1, CONT_TOOL, args.clone())]);
    let t = run.tool(1);
    assert!(!t.is_error, "MCP isError must be false: {}", t.text);
    let v = t.json.unwrap();
    assert_eq!(v["ok"], json!(false));
    assert_eq!(v["status"], json!("rejected"));
    assert_eq!(home.state().goals, before_goals);

    let (is_err2, _, j2) = inproc_tool(&home, CONT_TOOL, args);
    assert!(!is_err2);
    assert_eq!(j2.unwrap()["status"], json!("rejected"));
}

#[test]
fn l14_fi_03_subagent_grant_no_state_no_audit() {
    let home = TempHome::new("l14-fi03-mcp");
    let (sid, gid, project) = setup_mcp_project(&home);
    home.write_config(&json!({"launch": "none"}));
    let args = json!({
        "session_id": sid, "goal_id": gid, "action": "grant", "mode": "until_done",
        "scope": ["toolchain"], "stop_conditions": ["goal_complete", "quota_exhausted"],
        "source_quote": "FI03 已完结子代理 wire 里的 tool.call 仍非主会话凭据"
    });
    let t0 = now_ms();
    append_wire_record(
        &home,
        &sid,
        "agent-1",
        &json!({"type": "agent.turn.started", "time": t0}),
    );
    append_tool_call(&home, &sid, "agent-1", CONT_TOOL, &args, t0 + 1);
    append_wire_record(
        &home,
        &sid,
        "agent-1",
        &json!({"type": "agent.turn.ended", "outcome": "done", "time": t0 + 2}),
    );
    append_wire_record(
        &home,
        &sid,
        "agent-1",
        &json!({"type": "turn.ended", "reason": "completed", "agentId": "agent-1", "time": t0 + 3}),
    );

    let state_bytes_before = std::fs::read(home.state_path()).unwrap();
    let run = home.run_mcp(&[tool_call(1, CONT_TOOL, args)]);
    assert_eq!(run.status, 0, "stderr={}", run.stderr);
    let t = run.tool(1);
    assert!(!t.is_error, "FI03 MCP isError=false required: {}", t.text);
    let v = t.json.unwrap();
    assert_eq!(v["ok"], json!(false));
    assert_eq!(v["status"], json!("rejected"));
    assert_eq!(v["effective"], json!(false));
    assert_eq!(v["audit_file"], Value::Null);
    assert!(
        v["rejected_reason"].as_str().unwrap().contains("agent-1")
            || v["rejected_reason"].as_str().unwrap().contains("子代理"),
        "rejected_reason should identify subagent origin: {v}"
    );
    assert_eq!(
        std::fs::read(home.state_path()).unwrap(),
        state_bytes_before
    );
    assert!(home.state().goals[&gid].get("continuation").is_none());
    assert!(!project.join(".lighthouse/governance").exists());
}

#[test]
fn l14_mcp_bind_01_session_id_handle_request_is_error_true() {
    let home = TempHome::new("l14-bind01-mcp");
    let (_sid, gid, _project) = setup_mcp_project(&home);
    home.write_config(&json!({"launch": "none"}));
    let before_bytes = std::fs::read(home.state_path()).unwrap();

    let miss_sid = json!({"goal_id": gid, "action": "grant", "source_quote": "缺 session_id"});
    for args in [
        miss_sid,
        json!({"session_id": "", "goal_id": gid, "action": "grant", "source_quote": "空 session_id"}),
        json!({"session_id": "session_not_in_state_999", "goal_id": gid, "action": "grant", "source_quote": "不存在会话"}),
    ] {
        let req = lh_mcp::Request {
            id: json!(11),
            method: Value::String("tools/call".into()),
            params: Some(json!({"name": CONT_TOOL, "arguments": args})),
        };
        let resp = lh_mcp::handle_request(&home.paths(), &req);
        assert_eq!(resp["result"]["isError"], json!(true), "{resp}");
        let text = resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(!text.contains("\"ok\": true"));
    }
    assert_eq!(std::fs::read(home.state_path()).unwrap(), before_bytes);
}

#[test]
fn l14_mcp_um_02_handle_request_is_error_true() {
    let home = TempHome::new("l14-um02-mcp");
    let (sid, _gid, project) = setup_mcp_project(&home);
    home.write_config(&json!({"launch": "none"}));
    // Record matching main switch wire so failure cannot be attributed to caller proof (and also test with wire).
    let base_args = json!({
        "session_id": sid, "handoff_prompt": "继续验证 UM 入参失败不生成接力包",
        "work_line": "toolchain", "handoff_intent": "continue",
        "user_message_authorizes_continue": true
    });
    support::record_switch_call(&home, &sid, &base_args);

    for extra in [
        json!({}),
        json!({"user_continue_quote": ""}),
        json!({"user_continue_quote": "字".repeat(501)}),
        json!({"user_continue_quote": Value::Null}),
    ] {
        let mut args = base_args.clone();
        if let Some(o) = extra.as_object() {
            for (k, v) in o {
                args[k] = v.clone();
            }
        }
        // Write matching switch call for exact args in main wire (Switch matcher ignores extra keys anyway).
        support::record_switch_call(&home, &sid, &args);
        let before_state = std::fs::read(home.state_path()).unwrap();
        let before_handoffs = home.state().handoffs.len();
        let req = lh_mcp::Request {
            id: json!(21),
            method: Value::String("tools/call".into()),
            params: Some(json!({"name": "request_window_switch", "arguments": args})),
        };
        let resp = lh_mcp::handle_request(&home.paths(), &req);
        assert_eq!(resp["result"]["isError"], json!(true), "{resp}");
        let text = resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(!text.contains("relay_package"));
        assert!(!text.contains("\"ok\": true"));
        assert!(!project.join(lh_core::HANDOFF_FILENAME).exists());
        assert_eq!(std::fs::read(home.state_path()).unwrap(), before_state);
        assert_eq!(home.state().handoffs.len(), before_handoffs);

        // Also over real stdio MCP subprocess once per shape for isError=true wire protocol proof.
        let run = home.run_mcp(&[tool_call(22, "request_window_switch", args)]);
        let t = run.tool(22);
        assert!(t.is_error, "stdio switch invalid UM must be isError=true");
        assert!(!t.text.contains("relay_package"));
        assert!(!project.join(lh_core::HANDOFF_FILENAME).exists());
    }
}
