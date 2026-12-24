mod support;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lh_core::Paths;
use lh_mcp::{Request, handle_request};
use serde_json::{Value, json};
use support::{SESSION_SELFTEST, selftest_fixture, tool_call};

static SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p = std::env::temp_dir().join(format!(
            "lh-cfg-mcp-f1-{tag}-{}-{stamp}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn list_names(paths: &Paths) -> Vec<String> {
    let resp = handle_request(
        paths,
        &Request {
            id: json!(1),
            method: json!("tools/list"),
            params: Some(json!({})),
        },
    );
    resp["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_string))
        .collect()
}

fn call_tool(paths: &Paths, name: &str) -> Value {
    handle_request(
        paths,
        &Request {
            id: json!(2),
            method: json!("tools/call"),
            params: Some(json!({"name": name, "arguments": {}})),
        },
    )
}

fn write_flags_cfg(paths: &Paths, trace_enabled: bool, continuation_enabled: bool) {
    std::fs::create_dir_all(&paths.state_dir).unwrap();
    std::fs::write(
        &paths.config_file,
        json!({
            "launch": "none", "governance_enabled": true,
            "trace_enabled": trace_enabled, "continuation_enabled": continuation_enabled
        })
        .to_string(),
    )
    .unwrap();
}

// ---------------------------------------------------------------- collected cfg_mcp (original assertions unchanged)

#[test]
fn r_trace_cfg_mcp_01_tools_list_excludes_4_trace_when_false() {
    let tmp = TempDir::new("tr-list-off");
    let paths = Paths::new(&tmp.0);
    write_flags_cfg(&paths, false, true);
    let names = list_names(&paths);
    let trace4 = [
        "trace_archive",
        "trace_relay",
        "trace_wire",
        "trace_artifacts",
    ];
    let present: Vec<&str> = trace4
        .iter()
        .filter(|n| names.iter().any(|x| x == **n))
        .copied()
        .collect();
    let call_trace = call_tool(&paths, "trace_archive");
    assert!(
        present.is_empty(),
        "trace_enabled=false must exclude all 4 trace_* tools from tools/list"
    );
    assert_eq!(call_trace["result"]["isError"], json!(true));
}

#[test]
fn r_trace_cfg_mcp_02_tools_list_includes_4_trace_when_true_control() {
    let tmp = TempDir::new("tr-list-on");
    let paths = Paths::new(&tmp.0);
    write_flags_cfg(&paths, true, true);
    let names = list_names(&paths);
    let trace4 = [
        "trace_archive",
        "trace_relay",
        "trace_wire",
        "trace_artifacts",
    ];
    let present: Vec<&str> = trace4
        .iter()
        .filter(|n| names.iter().any(|x| x == **n))
        .copied()
        .collect();
    assert_eq!(present.len(), 4);
}

#[test]
fn r_cont_cfg_mcp_01_tools_list_and_call_gated_when_cont_false() {
    let tmp = TempDir::new("cont-mcp-off");
    let paths = Paths::new(&tmp.0);
    write_flags_cfg(&paths, true, false);
    let names = list_names(&paths);
    let has_cont = names.iter().any(|n| n == "record_continuation_directive");
    let call_cont = call_tool(&paths, "record_continuation_directive");
    let text0 = call_cont["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .to_string();
    assert!(
        !has_cont,
        "continuation_enabled=false must exclude record_continuation_directive from tools/list"
    );
    assert_eq!(call_cont["result"]["isError"], json!(true));
    assert!(
        text0.contains("未知工具：record_continuation_directive"),
        "expected unknown-tool rejection, got {text0}"
    );
}

#[test]
fn r_cont_cfg_mcp_02_tools_list_includes_cont_when_true_control() {
    let tmp = TempDir::new("cont-mcp-on");
    let paths = Paths::new(&tmp.0);
    write_flags_cfg(&paths, true, true);
    let names = list_names(&paths);
    let has_cont = names.iter().any(|n| n == "record_continuation_directive");
    assert!(has_cont);
}

// ---------------------------------------------------------------- new schema contract assertions

fn tool_def<'a>(tools: &'a Value, name: &str) -> &'a Value {
    tools
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == json!(name))
        .unwrap_or_else(|| panic!("tool {name} missing in tools/list"))
}

#[test]
fn f1_tool_count_stays_17_and_new_schemas_exact() {
    let tv = lh_mcp::tools_value();
    assert_eq!(
        tv.as_array().unwrap().len(),
        17,
        "embedded TOOLS array still 17 tools"
    );
    let all_flags = lh_mcp::tools_for_flags(true, true, true);
    assert_eq!(
        all_flags.as_array().unwrap().len(),
        17,
        "tools_for_flags(T,T,T) returns 17 tools"
    );

    let icg = tool_def(tv, "record_intent_review");
    let props = &icg["inputSchema"]["properties"];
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
    assert_eq!(props["mode_action"]["type"], json!("string"));
    assert_eq!(props["mode_action"]["enum"], json!(["self_fill", "ask"]));
    assert!(
        props["mode_action"]["description"]
            .as_str()
            .unwrap_or("")
            .contains("off")
    );
    assert_eq!(props["source_quote"]["type"], json!("string"));
    let sq_desc = props["source_quote"]["description"].as_str().unwrap_or("");
    assert!(sq_desc.contains("500") && sq_desc.contains("原话") && sq_desc.contains("主会话"));
    let scope_desc = props["scope"]["description"].as_str().unwrap_or("");
    assert!(scope_desc.contains("mode_action") && scope_desc.contains("intent_gate_scope_default"));
    assert!(scope_desc.contains("单独传 scope"));
    let pv_desc = props["preserved_verbatim"]["description"]
        .as_str()
        .unwrap_or("");
    assert!(pv_desc.contains("非空白") && pv_desc.contains("真实用户消息子串"));
    let gaps_desc = props["gaps"]["description"].as_str().unwrap_or("");
    for token in ["G-CONFIRM", "不占", "普通源码/文档文件编辑不算 G-IRREV"] {
        assert!(
            gaps_desc.contains(token),
            "gaps description missing {token}"
        );
    }
    let icg_desc = icg["description"].as_str().unwrap_or("");
    assert!(
        icg_desc.contains("G-CONFIRM")
            && icg_desc.contains("机械子串核验")
            && icg_desc.contains("mode_action")
    );

    let decl = tool_def(tv, "declare_write_scope");
    assert_eq!(
        decl["inputSchema"]["properties"]["restore_enforcement"]["type"],
        json!("boolean")
    );
    let uq_desc = decl["inputSchema"]["properties"]["user_quote"]["description"]
        .as_str()
        .unwrap_or("");
    assert!(
        uq_desc.contains("restore_enforcement")
            && uq_desc.contains("new_task_approved_by_user")
            && uq_desc.contains("原话核验")
    );
    let decl_desc = decl["description"].as_str().unwrap_or("");
    assert!(decl_desc.contains("原话核验") && decl_desc.contains("主动"));

    let begin = tool_def(tv, "begin_write_batch");
    assert_eq!(
        begin["inputSchema"]["properties"]["purpose"]["enum"],
        json!(["task_product", "refactor", "cleanup", "bugfix"])
    );
    assert_eq!(
        begin["inputSchema"]["properties"]["purpose"]["default"],
        json!("task_product")
    );
    assert_eq!(
        begin["inputSchema"]["properties"]["delete_confirmation_quote"]["type"],
        json!(["string", "null"])
    );
    let begin_desc = begin["description"].as_str().unwrap_or("");
    assert!(
        begin_desc.contains("purpose")
            && begin_desc.contains("autonomy")
            && begin_desc.contains("task_total_exceeded")
    );

    let ev = tool_def(tv, "record_scope_evidence");
    let waived_desc = ev["inputSchema"]["properties"]["user_waived_test"]["description"]
        .as_str()
        .unwrap_or("");
    assert!(waived_desc.contains("task_product") && waived_desc.contains("原话核验"));
    let ev_uq_desc = ev["inputSchema"]["properties"]["user_quote"]["description"]
        .as_str()
        .unwrap_or("");
    assert!(ev_uq_desc.contains("task_total") && ev_uq_desc.contains("子串核验"));

    // F2: request_window_switch and record_continuation_directive descriptions come from lh_core::copy.
    let sw = tool_def(tv, "request_window_switch");
    let cont = tool_def(tv, "record_continuation_directive");
    let pairs = [
        (
            sw["description"].as_str().unwrap_or(""),
            lh_core::copy::SWITCH_TOOL_DESC,
        ),
        (
            sw["inputSchema"]["properties"]["work_line"]["description"]
                .as_str()
                .unwrap_or(""),
            lh_core::copy::SWITCH_WORK_LINE_DESC,
        ),
        (
            sw["inputSchema"]["properties"]["handoff_intent"]["description"]
                .as_str()
                .unwrap_or(""),
            lh_core::copy::SWITCH_HANDOFF_INTENT_DESC,
        ),
        (
            sw["inputSchema"]["properties"]["allow_oversize"]["description"]
                .as_str()
                .unwrap_or(""),
            lh_core::copy::SWITCH_ALLOW_OVERSIZE_DESC,
        ),
        (
            cont["description"].as_str().unwrap_or(""),
            lh_core::copy::CONTINUATION_TOOL_DESC,
        ),
        (
            cont["inputSchema"]["properties"]["source_quote"]["description"]
                .as_str()
                .unwrap_or(""),
            lh_core::copy::CONTINUATION_SOURCE_QUOTE_DESC,
        ),
    ];
    for (got, want) in pairs {
        assert!(!got.is_empty(), "overridden description must not be empty");
        assert_eq!(
            got, want,
            "schema description must equal copy constant verbatim"
        );
    }
    fn assert_all_descriptions_non_empty(v: &Value) {
        match v {
            Value::Object(m) => {
                for (k, val) in m {
                    if k == "description" {
                        assert!(
                            val.as_str().is_some_and(|s| !s.trim().is_empty()),
                            "description must be non-empty string: {val}"
                        );
                    }
                    assert_all_descriptions_non_empty(val);
                }
            }
            Value::Array(a) => {
                for item in a {
                    assert_all_descriptions_non_empty(item);
                }
            }
            _ => {}
        }
    }
    assert_eq!(tv.as_array().unwrap().len(), 17);
    assert_all_descriptions_non_empty(tv);
    let wl_d = sw["inputSchema"]["properties"]["work_line"]["description"]
        .as_str()
        .unwrap();
    assert!(wl_d.contains("允许域") && wl_d.contains("resume_decision"));
    assert!(!wl_d.contains("2.2.0") && !wl_d.contains("必须传 work_line"));
    for d in [
        cont["description"].as_str().unwrap(),
        cont["inputSchema"]["properties"]["source_quote"]["description"]
            .as_str()
            .unwrap(),
    ] {
        assert!(d.contains("原话") && (d.contains("子串") || d.contains("机械")));
        assert!(!d.contains("只做结构校验"));
    }
    assert!(!lh_core::copy::RELAY_CTX_HINT.is_empty());
    let hint_fx = selftest_fixture("f2-hint-single-source");
    let ctx_hint = lh_core::tool_get_relay_context(
        &hint_fx.home.paths(),
        &json!({"session_id": SESSION_SELFTEST}),
    )
    .expect("get relay context");
    assert_eq!(
        ctx_hint["hint"],
        json!(lh_core::copy::RELAY_CTX_HINT),
        "runtime hint must equal RELAY_CTX_HINT single source"
    );
}

#[test]
fn f1_governance_schema_over_jsonrpc_and_behavior_consistency() {
    let fx = selftest_fixture("f1-schema-mcp");
    let home = &fx.home;
    let sid = SESSION_SELFTEST;

    // tools/list via stdio subprocess has 17 tools when all flags on.
    let list_run =
        home.run_mcp(&[json!({"jsonrpc": "2.0", "id": 99, "method": "tools/list", "params": {}})]);
    let listed = list_run.resp(99).unwrap()["result"]["tools"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(listed.len(), 17);
    let listed_v = Value::Array(listed);
    assert_eq!(
        tool_def(&listed_v, "record_intent_review"),
        tool_def(lh_mcp::tools_value(), "record_intent_review")
    );

    let run = home.run_mcp(&[
        tool_call(
            1,
            "record_intent_review",
            json!({
                "session_id": sid, "classification": "material_gap", "decision": "ask",
                "gaps": [{"code": "G-CONFIRM", "detail": "补全版确认"}],
            }),
        ),
        tool_call(
            2,
            "record_intent_review",
            json!({
                "session_id": sid, "classification": "complete", "decision": "continue", "scope": "session",
            }),
        ),
        tool_call(
            3,
            "declare_write_scope",
            json!({"session_id": sid, "paths": ["src/"]}),
        ),
    ]);
    let t1 = run.tool(1);
    assert!(!t1.is_error, "{}", t1.text);
    let j1 = t1.json.unwrap();
    assert_eq!(j1["ok"], json!(true), "{j1}");
    assert_eq!(j1["gate"], json!("ask"));
    assert_eq!(
        j1["asks_remaining"],
        json!({}),
        "G-CONFIRM consumes no normal budget"
    );

    let t2 = run.tool(2);
    assert!(
        !t2.is_error,
        "structured rejection stays isError=false: {}",
        t2.text
    );
    let j2 = t2.json.unwrap();
    assert_eq!(j2["ok"], json!(false));
    assert!(
        j2["rejected_reason"]
            .as_str()
            .unwrap_or("")
            .contains("仅设置 scope 不会切换模式")
    );

    let t3 = run.tool(3);
    assert!(!t3.is_error);
    let j3 = t3.json.unwrap();
    assert_eq!(j3["ok"], json!(true), "{j3}");

    // Invalid purpose rejected by begin_write_batch over MCP (rule 9 pure layer reachable via schema field).
    let r_bad_begin = home.run_mcp(&[tool_call(
        4,
        "begin_write_batch",
        json!({
            "session_id": sid, "task_id": j3["task_id"], "scope_id": j3["scope_id"],
            "batch_index": 1, "estimated_files": 1, "estimated_loc": 5,
            "paths": ["src/a.rs"], "purpose": "not_a_purpose",
        }),
    )]);
    let t4 = r_bad_begin.tool(4);
    let j4 = t4.json.unwrap();
    assert_eq!(j4["ok"], json!(false));
    assert!(
        j4["rejected_reason"]
            .as_str()
            .unwrap_or("")
            .contains("purpose")
    );
}
