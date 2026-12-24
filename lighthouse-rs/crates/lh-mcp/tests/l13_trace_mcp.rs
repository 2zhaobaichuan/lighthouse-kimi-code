mod support;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use support::{TempHome, tool_call};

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

fn expected_names(gov: bool, trace: bool) -> Vec<String> {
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
    v
}

fn expected_names_with_cont(gov: bool, trace: bool) -> Vec<String> {
    let mut v = expected_names(gov, trace);
    v.push("record_continuation_directive".to_string());
    v
}

fn names_of_tools(tools: &[Value]) -> Vec<String> {
    tools
        .iter()
        .map(|t| t["name"].as_str().unwrap_or("").to_string())
        .collect()
}

fn tools_from_resp(run: &support::RunResult, id: i64) -> Vec<Value> {
    run.resp(id)
        .and_then(|r| r.pointer("/result/tools"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| panic!("tools list response {id} missing"))
}

fn check_mcp_tool_text(v_text: &str) -> Value {
    assert!(
        v_text.chars().count() <= 20000,
        "MCP content[0].text chars <= 20000"
    );
    let parsed: Value = serde_json::from_str(v_text).expect("MCP content text is valid JSON");
    assert_eq!(
        serde_json::to_string_pretty(&parsed).unwrap(),
        v_text,
        "MCP text is serde_json::to_string_pretty of result"
    );
    parsed
}

fn assert_mcp_content_budget(v: &Value) {
    if v["ok"] != json!(true) {
        return;
    }
    let ap = v["applied_max_chars"].as_u64().unwrap() as usize;
    match v["tool"].as_str().unwrap() {
        "trace_archive" => {
            let sum: usize = v["sections"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s["text"].as_str().unwrap().chars().count())
                .sum();
            assert!(sum <= ap, "mcp archive sum(text) <= applied");
        }
        "trace_relay" => {
            let sum: usize = v["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|it| it["excerpt"].as_str().unwrap().chars().count())
                .sum();
            assert!(sum <= ap, "mcp relay sum(excerpt) <= applied");
        }
        "trace_wire" => {
            let sum: usize = v["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|it| it["snippet"].as_str().unwrap().chars().count())
                .sum();
            assert!(sum <= ap, "mcp wire sum(snippet) <= applied");
        }
        "trace_artifacts" => {
            let items = v["items"].as_array().unwrap();
            for it in items {
                assert!(it.get("path_truncated").is_none());
                assert_eq!(it.as_object().unwrap().len(), 10);
            }
            if !items.is_empty() {
                let first = items[0]["path"].as_str().unwrap().chars().count();
                let sum: usize = items
                    .iter()
                    .map(|it| it["path"].as_str().unwrap().chars().count())
                    .sum();
                assert!(sum <= ap.max(first), "mcp artifacts path budget");
            }
        }
        _ => {}
    }
}

#[test]
fn l13_cfg_02_tools_list_four_quadrants_exact_names() {
    let tv = lh_mcp::tools_value();
    assert_eq!(tv.as_array().unwrap().len(), 17);

    // Direct tools_for_flags exact sequences for all 4 quadrants.
    for (gov, trace, count) in [
        (true, true, 16usize),
        (false, true, 10),
        (true, false, 12),
        (false, false, 6),
    ] {
        let out = lh_mcp::tools_for_flags(gov, trace, false);
        let arr = out.as_array().unwrap();
        assert_eq!(arr.len(), count);
        assert_eq!(names_of_tools(arr), expected_names(gov, trace));
    }
    // Explicitly prove (false, true) is original 6 + 4 trace and NOT take(10) which would include governance.
    let ft = lh_mcp::tools_for_flags(false, true, false);
    let ft_names = names_of_tools(ft.as_array().unwrap());
    assert_eq!(ft_names.len(), 10);
    for g in GOV6 {
        assert!(
            !ft_names.iter().any(|n| n == g),
            "gov=false trace=true must not contain governance {g}"
        );
    }
    for t in TRACE4 {
        assert!(ft_names.iter().any(|n| n == t));
    }

    // Via real MCP stdio run_mcp for all 4 quadrants exact name sequences.
    let home = TempHome::new("l13-cfg02");
    for (gov, trace) in [(true, true), (false, true), (true, false), (false, false)] {
        home.write_config(
            &json!({"launch": "none", "governance_enabled": gov, "trace_enabled": trace, "continuation_enabled": false}),
        );
        let run = home
            .run_mcp(&[json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}})]);
        assert_eq!(run.status, 0, "stderr={}", run.stderr);
        let tools = tools_from_resp(&run, 1);
        assert_eq!(names_of_tools(&tools), expected_names(gov, trace));
        // Original 12 definitions (when gov=true) identical across trace on/off.
        if gov && trace {
            home.write_config(
                &json!({"launch": "none", "governance_enabled": true, "trace_enabled": false, "continuation_enabled": false}),
            );
            let run_off = home.run_mcp(&[
                json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
            ]);
            let off_tools = tools_from_resp(&run_off, 2);
            assert_eq!(
                tools[..12],
                off_tools[..],
                "original 12 tools definitions byte-equal regardless of trace_enabled"
            );
        }
        if !gov && !trace {
            assert_eq!(tools.len(), 6);
            assert_eq!(names_of_tools(&tools), expected_names(false, false));
        }
    }

    // tools/list config read failure falls back to (true, true) -> 16, config file bytes not rewritten.
    let cfg_path = home.config_path();
    std::fs::write(&cfg_path, b"{ broken config json").unwrap();
    let run_badcfg =
        home.run_mcp(&[json!({"jsonrpc": "2.0", "id": 9, "method": "tools/list", "params": {}})]);
    assert_eq!(run_badcfg.status, 0);
    let tools_bad = tools_from_resp(&run_badcfg, 9);
    assert_eq!(
        names_of_tools(&tools_bad),
        expected_names_with_cont(true, true)
    );
    assert_eq!(std::fs::read(&cfg_path).unwrap(), b"{ broken config json");

    // Also non-boolean trace_enabled ("false" string) normalizes to true in tools/list (via build_config).
    home.write_config(&json!({"governance_enabled": false, "trace_enabled": "false"}));
    let run_str =
        home.run_mcp(&[json!({"jsonrpc": "2.0", "id": 10, "method": "tools/list", "params": {}})]);
    assert_eq!(
        names_of_tools(&tools_from_resp(&run_str, 10)),
        expected_names_with_cont(false, true)
    );
}

fn setup_mcp_env(home: &TempHome) -> (String, String, PathBuf, String) {
    let project = home.path().join("project_l13");
    std::fs::create_dir_all(project.join(".lighthouse/relay")).unwrap();
    std::fs::write(project.join(".lighthouse/enabled"), b"").unwrap();
    let archive = project.join("archive.md");
    std::fs::write(&archive, "# 档案\n\n## 所需能力\n- Skill A\n\n## 用户长期指令\n- 质量唯一优先\n\n## 下一步\n- 继续\n\n## 待拍板\n- 无\n").unwrap();
    let pr_str = project.to_string_lossy().to_string();
    let ap_str = archive.to_string_lossy().to_string();
    let sid = "session_l13_mcp_s";

    let goal_id = "goal_l13_mcp";
    home.write_state_json(&json!({
        "version": 4,
        "current": sid,
        "sessions": { sid: {"id": sid, "status": "active", "goal_id": goal_id} },
        "goals": {
            goal_id: {"id": goal_id, "project_root": pr_str, "archive_path": ap_str}
        },
        "handoffs": []
    }));
    std::fs::write(
        project.join(".lighthouse/relay/r1.md"),
        "relay record 1\n目标ID：goal_l13_mcp\n",
    )
    .unwrap();
    std::fs::write(project.join(lh_core::HISTORY_LOG_FILENAME), "# 历史日志\n").unwrap();

    let wire_dir = home
        .path()
        .join("sessions/wd_test")
        .join(sid)
        .join("agents/main");
    std::fs::create_dir_all(&wire_dir).unwrap();
    let mut wl = String::new();
    for i in 0..30 {
        wl.push_str(&format!("{{\"type\":\"context.append_loop_event\",\"event\":{{\"type\":\"tool.call\",\"i\":{i}}},\"time\":{}}}\n", 1000 + i));
    }
    wl.push_str("{\"type\":\"prompt.completed\",\"reason\":\"completed\",\"time\":9999}\n");
    std::fs::write(wire_dir.join("wire.jsonl"), wl).unwrap();
    let wire_p = wire_dir.join("wire.jsonl");

    (
        pr_str,
        sid.to_string(),
        archive,
        wire_p.to_string_lossy().to_string(),
    )
}

#[test]
fn l13_reg_01_stdio_jsonrpc_trace_gate_and_structured_rejections() {
    let home = TempHome::new("l13-reg01");
    let (_pr, sid, _ap, _wp) = setup_mcp_env(&home);
    let paths = home.paths();
    let goal_id = "goal_l13_mcp";
    let art_path = home.str_path("project_l13/archive.md");

    // Default config without trace_enabled key -> default true.
    home.write_config(
        &json!({"launch": "none", "governance_enabled": true, "continuation_enabled": false}),
    );

    let mut reqs = vec![
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}),
        tool_call(2, "trace_archive", json!({"goal_id": goal_id})),
        tool_call(3, "trace_relay", json!({"goal_id": goal_id})),
        tool_call(4, "trace_wire", json!({"session_id": sid})),
        tool_call(
            5,
            "trace_artifacts",
            json!({"paths": [art_path], "with_sha256": true}),
        ),
    ];
    let over200: Vec<Value> = (0..205).map(|i| json!(format!("p{i}"))).collect();
    reqs.push(tool_call(
        6,
        "trace_artifacts",
        json!({"paths": over200, "with_sha256": true}),
    ));
    reqs.push(tool_call(
        7,
        "trace_archive",
        json!({"goal_id": goal_id, "cursor": "not-valid-hex-cursor"}),
    ));
    reqs.push(tool_call(8, "trace_wire", json!({"session_id": "../bad"})));

    let run = home.run_mcp(&reqs);
    assert_eq!(run.status, 0, "mcp exit 0, stderr={}", run.stderr);
    assert!(run.stderr.is_empty(), "stderr clean: {}", run.stderr);

    let tools = tools_from_resp(&run, 1);
    assert_eq!(tools.len(), 16);
    let all_names = names_of_tools(&tools);
    for tn in TRACE4 {
        assert!(all_names.contains(&tn.to_string()));
    }

    for (id, expected_tool) in [
        (2, "trace_archive"),
        (3, "trace_relay"),
        (4, "trace_wire"),
        (5, "trace_artifacts"),
    ] {
        let t = run.tool(id);
        assert!(
            !t.is_error,
            "{expected_tool} must not be isError: {}",
            t.text
        );
        let v = check_mcp_tool_text(&t.text);
        assert_eq!(v["ok"], json!(true), "{expected_tool} ok:true");
        assert_eq!(v["tool"], json!(expected_tool));
        assert_eq!(v["covers"].as_array().unwrap().len(), 1);
        assert!(v["applied_max_chars"].as_u64().unwrap() <= 20000);
        assert!(t.text.chars().count() <= 20000);
        assert_mcp_content_budget(&v);
    }

    // Structured rejections return isError=false with ok:false.
    let t6 = run.tool(6);
    assert!(!t6.is_error, "paths>200 must be isError=false");
    let j6 = check_mcp_tool_text(&t6.text);
    assert_eq!(j6["ok"], json!(false));
    assert_eq!(j6["executed"], json!(false));
    assert_eq!(j6["items"], json!([]));
    assert!(j6["rejected_reason"].as_str().unwrap().contains("200"));

    let t7 = run.tool(7);
    assert!(!t7.is_error);
    let j7 = check_mcp_tool_text(&t7.text);
    assert_eq!(j7["ok"], json!(false));
    let r7 = j7["rejected_reason"].as_str().unwrap();
    assert!(r7.contains("cursor") && (r7.contains("无效") || r7.contains("失效")));

    let t8 = run.tool(8);
    assert!(!t8.is_error);
    let j8 = check_mcp_tool_text(&t8.text);
    assert_eq!(j8["ok"], json!(false));
    assert_eq!(j8["items"], json!([]));

    // trace_enabled=false: tools/list excludes trace, all 4 calls isError=true text 未知工具：<name>.
    home.write_config(
        &json!({"launch": "none", "governance_enabled": true, "trace_enabled": false, "continuation_enabled": false}),
    );
    let mut reqs_off =
        vec![json!({"jsonrpc": "2.0", "id": 20, "method": "tools/list", "params": {}})];
    for (i, tn) in TRACE4.iter().enumerate() {
        reqs_off.push(tool_call(
            21 + i as i64,
            tn,
            json!({"goal_id": goal_id, "session_id": sid, "paths": [art_path]}),
        ));
    }
    // Also original 12 tool still listed & callable.
    reqs_off.push(tool_call(30, "get_monitor_state", json!({})));
    let run_off = home.run_mcp(&reqs_off);
    assert_eq!(run_off.status, 0);
    let tools_off = tools_from_resp(&run_off, 20);
    assert_eq!(tools_off.len(), 12);
    assert_eq!(names_of_tools(&tools_off), expected_names(true, false));
    for (i, tn) in TRACE4.iter().enumerate() {
        let out = run_off.tool(21 + i as i64);
        assert!(out.is_error, "{tn} must be isError=true when disabled");
        assert_eq!(out.text, format!("未知工具：{tn}"));
    }
    assert!(!run_off.tool(30).is_error);

    // tools/list direct gate without MCP process: original 12 unchanged between trace on/off.
    let list_on = lh_mcp::tools_for_flags(true, true, false);
    let list_off = lh_mcp::tools_for_flags(true, false, false);
    assert_eq!(
        list_on.as_array().unwrap()[..12],
        list_off.as_array().unwrap()[..]
    );
    assert_eq!(
        &list_off.as_array().unwrap()[..6],
        &lh_mcp::tools_for_flags(false, false, false)
            .as_array()
            .unwrap()[..]
    );

    // dispatch_tool directly also Err with exact unknown tool message when off.
    let wire_name_v = json!("trace_wire");
    let direct_err =
        lh_core::tools::dispatch_tool(&paths, Some(&wire_name_v), &json!({"session_id": sid}));
    assert_eq!(direct_err.unwrap_err().message(), "未知工具：trace_wire");
}

#[test]
fn l13_art_02_over_200_mcp_is_error_false() {
    let home = TempHome::new("l13-art02-mcp");
    let real_file = home.path().join("real_exist.txt");
    std::fs::write(&real_file, b"real").unwrap();
    home.write_config(&json!({"trace_enabled": true}));
    let mut arr: Vec<Value> = (0..200)
        .map(|_| json!(real_file.to_string_lossy().to_string()))
        .collect();
    arr.push(json!(real_file.to_string_lossy().to_string()));
    let run = home.run_mcp(&[tool_call(1, "trace_artifacts", json!({"paths": arr}))]);
    let t = run.tool(1);
    assert!(!t.is_error, "MCP isError must be false for paths>200");
    let v = check_mcp_tool_text(&t.text);
    assert_eq!(v["ok"], json!(false));
    assert_eq!(v["executed"], json!(false));
    assert_eq!(v["items"], json!([]));
    assert_eq!(v["found"], json!(false));
    assert_eq!(v["next_cursor"], Value::Null);
    assert!(v["rejected_reason"].as_str().unwrap().contains("200"));
}

#[test]
fn l13_nl_01_trace_schemas_static_no_forbidden_phrase_and_mcp_found_false() {
    let tv = lh_mcp::tools_value();
    let arr = tv.as_array().unwrap();
    for (i, name) in TRACE4.iter().enumerate() {
        let tool_def = &arr[12 + i];
        assert_eq!(tool_def["name"], json!(*name));
        let s = serde_json::to_string(tool_def).unwrap();
        assert!(
            !s.contains("不存在"),
            "schema for {name} contains forbidden phrase"
        );
        assert!(
            tool_def["description"]
                .as_str()
                .is_some_and(|d| d.contains("只读"))
        );
    }
    // src/trace static 不存在 absence cross-check from MCP crate too.
    let trace_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../lh-core/src/trace");
    let mut scanned = 0;
    for entry in std::fs::read_dir(&trace_dir).unwrap() {
        let p = entry.unwrap().path();
        if p.extension().is_some_and(|e| e == "rs") {
            let txt = std::fs::read_to_string(&p).unwrap();
            assert!(
                !txt.contains("不存在"),
                "src/trace file {} has forbidden phrase",
                p.display()
            );
            scanned += 1;
        }
    }
    assert!(scanned >= 7);

    // Runtime over MCP: found:false text also never contains forbidden phrase.
    let home = TempHome::new("l13-nl01-mcp");
    setup_mcp_env(&home);
    home.write_config(&json!({"trace_enabled": true}));
    let run = home.run_mcp(&[
        tool_call(1, "trace_archive", json!({"goal_id": "missing_goal_nl"})),
        tool_call(2, "trace_relay", json!({"goal_id": "missing_goal_nl"})),
        tool_call(
            3,
            "trace_wire",
            json!({"session_id": "session_missing_nl_zzz"}),
        ),
        tool_call(
            4,
            "trace_artifacts",
            json!({"paths": [home.str_path("definitely_missing_artifact_qq.txt")]}),
        ),
    ]);
    for id in 1..=4 {
        let t = run.tool(id);
        assert!(!t.is_error, "found:false over MCP is isError=false");
        assert!(
            !t.text.contains("不存在"),
            "MCP text found:false has no forbidden phrase: {}",
            t.text
        );
        let v: Value = serde_json::from_str(&t.text).unwrap();
        assert_eq!(v["found"], json!(false));
        assert_eq!(v["found"].as_bool(), Some(false));
    }
}

#[test]
fn l13_wir_03_trace_wire_schema_and_mcp_full_params_bounded() {
    let tv = lh_mcp::tools_value();
    let wt = &tv.as_array().unwrap()[14];
    assert_eq!(wt["name"], json!("trace_wire"));
    let props = wt["inputSchema"]["properties"].as_object().unwrap();
    for forbidden in [
        "full",
        "full_text",
        "raw",
        "raw_all",
        "all",
        "unbounded",
        "no_limit",
        "limit",
        "offset",
    ] {
        assert!(
            !props.contains_key(forbidden),
            "trace_wire schema must not expose {forbidden}"
        );
    }
    assert_eq!(wt["inputSchema"]["required"], json!(["session_id"]));

    // Also all 4 trace schemas have additionalProperties style matching original tools (none forced false).
    for idx in 12..16 {
        let sc = &tv.as_array().unwrap()[idx]["inputSchema"];
        assert_eq!(sc["type"], json!("object"));
    }

    // Over MCP stdio with bogus full/max args: content[0].text bounded <=20,000 total chars with snippet content sum <= applied_max_chars.
    let home = TempHome::new("l13-wir03-mcp");
    setup_mcp_env(&home);
    home.write_config(&json!({"trace_enabled": true}));
    let sid = "session_l13_mcp_s";
    let run = home.run_mcp(&[tool_call(
        1,
        "trace_wire",
        json!({
            "session_id": sid, "event_types": ["tool.call"],
            "full": true, "raw": true, "max_items": 9999, "max_chars": 999999
        }),
    )]);
    let t = run.tool(1);
    assert!(!t.is_error);
    assert!(t.text.chars().count() <= 20000);
    let v = check_mcp_tool_text(&t.text);
    assert_eq!(v["applied_max_items"], json!(200));
    assert_eq!(v["applied_max_chars"], json!(20000));
    assert!(t.text.chars().count() <= 20000);
    assert_mcp_content_budget(&v);
    assert!(v["items"].as_array().unwrap().len() <= 200);
}

#[test]
fn l13_art_03_long_paths_200_paginate_under_20k_mcp() {
    let home = TempHome::new("l13-art03");
    let base_dir = home.path().join("art3");
    std::fs::create_dir_all(&base_dir).unwrap();

    let mut paths_strs: Vec<String> = Vec::with_capacity(200);
    let mut total_chars = 0usize;
    for i in 0..200usize {
        let subdir = format!("d{:02}_中文目录段", i % 8);
        let prefix_path = base_dir.join(&subdir).join(format!("f{i:03}_"));
        let prefix_str = prefix_path.to_string_lossy().to_string();
        let target_total_chars = 160 + (i % 70); // 160..=229 total path chars (<240 and <260 on NTFS)
        let prefix_chars = prefix_str.chars().count();
        let pad_chars = target_total_chars.saturating_sub(prefix_chars + 4).max(1);
        let pad = "中".repeat(pad_chars);
        let file_name = format!("f{i:03}_{pad}.txt");
        let full_path = base_dir.join(&subdir).join(&file_name);
        let s = full_path.to_string_lossy().to_string();
        let sc = s.chars().count();
        assert!(
            (150..=240).contains(&sc),
            "path string chars in 150..=240: {sc} ({s})"
        );
        assert!(sc < 255, "full NTFS path <255 chars: {sc}");
        std::fs::create_dir_all(full_path.parent().unwrap()).unwrap();
        std::fs::write(&full_path, format!("content of artifact {i}")).unwrap();
        assert!(full_path.is_file());
        total_chars += sc;
        paths_strs.push(s);
    }
    assert!(
        total_chars > 30_000,
        "sum of path chars > 30,000: {total_chars}"
    );

    home.write_config(&json!({"trace_enabled": true}));

    // One default-max_chars check (8000 applied).
    let p_default = home.run_mcp(&[tool_call(
        1,
        "trace_artifacts",
        json!({"paths": paths_strs, "with_sha256": true}),
    )]);
    let t_def = p_default.tool(1);
    assert!(!t_def.is_error);
    let j_def = check_mcp_tool_text(&t_def.text);
    assert_eq!(j_def["applied_max_chars"], json!(8000));
    assert_eq!(j_def["max_chars_clamped"], json!(false));
    assert!(t_def.text.chars().count() <= 20000);
    assert_mcp_content_budget(&j_def);
    assert_eq!(j_def["truncated"], json!(true));

    // Main pagination with max_chars:20000 via real MCP stdio content[0].text.
    let mut collected_paths: Vec<String> = Vec::new();
    let mut cursor: Option<Value> = None;
    let mut pages = 0usize;
    loop {
        let mut args = json!({"paths": paths_strs, "with_sha256": true, "max_chars": 20000});
        if let Some(c) = &cursor {
            args["cursor"] = c.clone();
        }
        let run = home.run_mcp(&[tool_call(100 + pages as i64, "trace_artifacts", args)]);
        assert_eq!(run.status, 0, "mcp exit 0 stderr={}", run.stderr);
        let t = run.tool(100 + pages as i64);
        assert!(!t.is_error, "isError false: {}", t.text);
        assert!(
            t.text.chars().count() <= 20000,
            "page {} text chars {}",
            pages,
            t.text.chars().count()
        );
        let v: Value = serde_json::from_str(&t.text).expect("page text valid JSON");
        assert_eq!(serde_json::to_string_pretty(&v).unwrap(), t.text);
        assert!(t.text.chars().count() <= 20000);
        assert_eq!(v["applied_max_chars"], json!(20000));
        assert_mcp_content_budget(&v);
        assert_eq!(v["ok"], json!(true));
        assert_eq!(v["found"], json!(true));
        assert_eq!(v["total"], json!(200));
        assert_eq!(v["total_existing"], json!(200));
        assert_eq!(v["truncated"].as_bool(), Some(v["next_cursor"].is_string()));

        for it in v["items"].as_array().unwrap() {
            assert!(it.get("path_truncated").is_none());
            assert_eq!(it["exists"], json!(true));
            assert_eq!(it["sha256_stable"], json!(true));
            assert!(it["sha256"].as_str().is_some_and(|s| s.len() == 64));
            collected_paths.push(it["path"].as_str().unwrap().to_string());
        }
        if v["next_cursor"].is_null() {
            break;
        }
        cursor = Some(v["next_cursor"].clone());
        pages += 1;
        assert!(pages < 50);
    }
    pages += 1;
    assert!(pages > 1, "must take multiple pages: {pages}");
    assert_eq!(
        collected_paths, paths_strs,
        "all 200 paths reassembled exactly in original order"
    );
    assert_eq!(collected_paths.len(), 200);
    let uniq: BTreeSet<String> = collected_paths.into_iter().collect();
    assert_eq!(uniq.len(), 200);
}

#[test]
fn l13_fi_08_trace_enabled_rollback_and_restore_mcp() {
    let home = TempHome::new("l13-fi08-mcp");
    let (_pr, sid, _ap, _wp) = setup_mcp_env(&home);
    let goal_id = "goal_l13_mcp";
    let art_path = home.str_path("project_l13/archive.md");
    let state_path = home.state_path();
    let state_bytes_before = std::fs::read(&state_path).unwrap();
    let state_mtime_before = std::fs::metadata(&state_path).unwrap().modified().unwrap();

    let tools_args_for = |tn: &str| -> Value {
        match tn {
            "trace_archive" => json!({"goal_id": goal_id}),
            "trace_relay" => json!({"goal_id": goal_id}),
            "trace_wire" => json!({"session_id": sid}),
            _ => json!({"paths": [art_path]}),
        }
    };

    // 1. trace_enabled=false with governance_enabled=true -> 12 L10 tools exact names, 4 trace unknown.
    home.write_config(
        &json!({"launch": "none", "governance_enabled": true, "trace_enabled": false, "continuation_enabled": false}),
    );
    let mut reqs = vec![json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}})];
    for (i, tn) in TRACE4.iter().enumerate() {
        reqs.push(tool_call(10 + i as i64, tn, tools_args_for(tn)));
    }
    let run_off = home.run_mcp(&reqs);
    assert_eq!(run_off.status, 0);
    let tools_off = tools_from_resp(&run_off, 1);
    assert_eq!(tools_off.len(), 12);
    assert_eq!(names_of_tools(&tools_off), expected_names(true, false));
    for (i, tn) in TRACE4.iter().enumerate() {
        let t = run_off.tool(10 + i as i64);
        assert!(t.is_error);
        assert_eq!(t.text, format!("未知工具：{tn}"));
    }
    assert_eq!(
        std::fs::read(&state_path).unwrap(),
        state_bytes_before,
        "state.json bytes unchanged by off trace calls"
    );
    assert_eq!(
        std::fs::metadata(&state_path).unwrap().modified().unwrap(),
        state_mtime_before,
        "state.json mtime unchanged by off trace calls"
    );

    // 2. gov=false, trace=false -> 6 tools.
    home.write_config(
        &json!({"launch": "none", "governance_enabled": false, "trace_enabled": false, "continuation_enabled": false}),
    );
    let run_6 =
        home.run_mcp(&[json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})]);
    let tools_6 = tools_from_resp(&run_6, 2);
    assert_eq!(tools_6.len(), 6);
    assert_eq!(names_of_tools(&tools_6), expected_names(false, false));

    // 3. gov=false, trace=true -> 10 = original 6 + 4 trace.
    home.write_config(
        &json!({"launch": "none", "governance_enabled": false, "trace_enabled": true, "continuation_enabled": false}),
    );
    let run_10 =
        home.run_mcp(&[json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list", "params": {}})]);
    assert_eq!(
        names_of_tools(&tools_from_resp(&run_10, 3)),
        expected_names(false, true)
    );

    // 4. Restore trace_enabled=true -> 16 tools and callable; state.version stays 4.
    home.write_config(
        &json!({"launch": "none", "governance_enabled": true, "trace_enabled": true, "continuation_enabled": false}),
    );
    let mut reqs_on =
        vec![json!({"jsonrpc": "2.0", "id": 4, "method": "tools/list", "params": {}})];
    for (i, tn) in TRACE4.iter().enumerate() {
        reqs_on.push(tool_call(40 + i as i64, tn, tools_args_for(tn)));
    }
    let run_on = home.run_mcp(&reqs_on);
    assert_eq!(
        names_of_tools(&tools_from_resp(&run_on, 4)),
        expected_names(true, true)
    );
    for (i, tn) in TRACE4.iter().enumerate() {
        let t = run_on.tool(40 + i as i64);
        assert!(!t.is_error, "{tn} callable after restore");
        let v = check_mcp_tool_text(&t.text);
        assert_eq!(v["ok"], json!(true));
    }

    // 5. Remove trace_enabled key entirely -> default true also 16 and callable; state version still 4.
    home.write_config(
        &json!({"launch": "none", "governance_enabled": true, "continuation_enabled": false}),
    );
    let run_default = home.run_mcp(&[
        json!({"jsonrpc": "2.0", "id": 5, "method": "tools/list", "params": {}}),
        tool_call(50, "trace_artifacts", json!({"paths": [art_path]})),
    ]);
    assert_eq!(
        names_of_tools(&tools_from_resp(&run_default, 5)),
        expected_names(true, true)
    );
    assert!(!run_default.tool(50).is_error);
    assert_eq!(run_default.tool(50).json.unwrap()["ok"], json!(true));

    let state_now: Value = serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
    assert_eq!(
        state_now["version"],
        json!(4),
        "state.version stays 4 throughout rollback/restore"
    );
}

#[test]
fn l13_mcp_all_four_tools_explicit_max_chars_2000_ok_true() {
    let home = TempHome::new("l13-mcp-mc2000");
    setup_mcp_env(&home);
    home.write_config(&json!({"trace_enabled": true}));
    let goal_id = "goal_l13_mcp";
    let sid = "session_l13_mcp_s";
    let art1 = home.str_path("project_l13/archive.md");
    let art2 = home.str_path("project_l13/.lighthouse/relay/r1.md");

    let run = home.run_mcp(&[
        tool_call(
            11,
            "trace_archive",
            json!({"goal_id": goal_id, "max_chars": 2000}),
        ),
        tool_call(
            12,
            "trace_relay",
            json!({"goal_id": goal_id, "max_chars": 2000}),
        ),
        tool_call(
            13,
            "trace_wire",
            json!({"session_id": sid, "max_chars": 2000}),
        ),
        tool_call(
            14,
            "trace_artifacts",
            json!({"paths": [art1, art2], "with_sha256": true, "max_chars": 2000}),
        ),
    ]);
    assert_eq!(run.status, 0, "mcp exit 0 stderr={}", run.stderr);
    for (id, tn) in [
        (11, "trace_archive"),
        (12, "trace_relay"),
        (13, "trace_wire"),
        (14, "trace_artifacts"),
    ] {
        let t = run.tool(id);
        assert!(!t.is_error, "{tn} isError false: {}", t.text);
        let v = check_mcp_tool_text(&t.text);
        assert_eq!(v["ok"], json!(true), "{tn} ok:true at max_chars 2000");
        assert_eq!(v["tool"], json!(tn));
        assert_eq!(v["applied_max_chars"], json!(2000));
        assert_eq!(v["max_chars_clamped"], json!(false));
        assert!(t.text.chars().count() <= 20000);
        assert_mcp_content_budget(&v);
        match tn {
            "trace_archive" => assert!(!v["sections"].as_array().unwrap().is_empty()),
            _ => assert!(!v["items"].as_array().unwrap().is_empty()),
        }
    }
}
