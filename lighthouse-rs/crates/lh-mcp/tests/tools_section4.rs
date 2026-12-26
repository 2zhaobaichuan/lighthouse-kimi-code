mod support;

use serde_json::{Value, json};
use support::{
    SESSION_HOOK, SESSION_MEASURE, SESSION_NOGATE, SESSION_SELFTEST, SESSION_TWO, SESSION_UNIQUE,
    archive_path_in, consume_path_in, default_archive, default_goal_id, now_ms, record_defer_call,
    record_switch_call, record_switch_call_at, record_switch_call_by, selftest_fixture,
    set_mtime_secs_ago, tool_call, write_json,
};

fn keys_of(v: &Value) -> Vec<String> {
    let mut k: Vec<String> = v.as_object().expect("object").keys().cloned().collect();
    k.sort();
    k
}

fn sorted_keys(names: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = names.iter().map(|s| s.to_string()).collect();
    v.sort();
    v
}

/// State view that ignores v4 lazy migration defaults (`version`, `goals[].generation`,
/// `handoffs[].generation`, `handoffs[].legacy_unverified`) and the R09 `sessions[sid].dry_run`
/// record, so a dry-run can be asserted to change nothing else. Head fields
/// (`current_handoff_id` / `current_generation` / `head_revision`) and `superseded_by` /
/// `superseded_at` stay in the view so a dry-run that moved them would be caught.
fn dry_run_view(home: &support::TempHome, sid: &str) -> Value {
    let loaded = lh_core::load_state(&home.paths()).unwrap();
    let mut v = serde_json::to_value(&loaded).unwrap();
    v["version"] = json!(0);
    if let Some(sess) = v
        .get_mut("sessions")
        .and_then(|s| s.get_mut(sid))
        .and_then(Value::as_object_mut)
    {
        sess.remove("dry_run");
    }
    if let Some(goals) = v.get_mut("goals").and_then(Value::as_object_mut) {
        for goal in goals.values_mut() {
            if let Some(o) = goal.as_object_mut() {
                o.remove("generation");
            }
        }
    }
    if let Some(handoffs) = v.get_mut("handoffs").and_then(Value::as_array_mut) {
        for h in handoffs.iter_mut() {
            if let Some(o) = h.as_object_mut() {
                o.remove("generation");
                o.remove("legacy_unverified");
            }
        }
    }
    v
}

#[test]
fn t2_get_context_status_chain() {
    let fx = selftest_fixture("t2");
    let home = &fx.home;
    let now = now_ms();
    let run = home.run_mcp(&[
        tool_call(
            1,
            "get_context_status",
            json!({"session_id": SESSION_SELFTEST}),
        ),
        tool_call(
            2,
            "get_context_status",
            json!({"session_id": "session_missing"}),
        ),
        tool_call(
            3,
            "get_context_status",
            json!({"goal_id": "goal_session_hook"}),
        ),
        tool_call(4, "get_context_status", json!({"goal_id": "goal_nope"})),
        tool_call(5, "get_context_status", json!({"cwd": fx.unique_project})),
        tool_call(6, "get_context_status", json!({"cwd": fx.empty_project})),
        tool_call(
            7,
            "get_context_status",
            json!({"cwd": home.path().join("no-such-dir").to_string_lossy()}),
        ),
    ]);
    assert_eq!(run.status, 0, "stderr={}", run.stderr);

    let r1 = run.tool(1);
    assert!(!r1.is_error, "{}", r1.text);
    let j = r1.json.as_ref().expect("json");
    assert_eq!(j["measured"]["pct"], json!(60));
    assert_eq!(j["status"], json!("unhealthy"));
    assert_eq!(j["cwd"], json!(fx.project));
    assert_eq!(j["cwd_source"], json!("disk"));
    assert_eq!(j["cwd_trusted"], json!(true));
    assert_eq!(j["healthy"], json!(false));
    assert_eq!(j["session_id"], json!(SESSION_SELFTEST));
    assert_eq!(j["goal"]["id"], json!(default_goal_id(SESSION_SELFTEST)));
    assert_eq!(j["project_enabled"], json!(true));
    assert_eq!(j["project_root"], json!(fx.project));
    assert_eq!(j["ambiguous"], json!(false));
    assert_eq!(j["candidates"], json!([]));
    assert_eq!(j["subagents_running"], json!([]));
    assert_eq!(j["threshold"], json!(0.5));
    assert_eq!(j["enforce"], json!("once"));
    assert_eq!(j["skip_until"], json!(0));
    assert_eq!(j["skip_reason"], json!(null));
    assert_eq!(j["cwd_hint"], json!("C:\\Program Files\\Kimi Code"));
    assert!(j["alerts"].is_object());
    assert!(j["hint"].as_str().unwrap().contains("上下文不健康"));
    assert!(
        j["hint"]
            .as_str()
            .unwrap()
            .contains("request_window_switch")
    );
    assert_eq!(
        keys_of(j),
        sorted_keys(&[
            "session_id",
            "cwd",
            "cwd_source",
            "cwd_trusted",
            "cwd_hint",
            "project_enabled",
            "project_root",
            "goal",
            "status",
            "measured",
            "measurement",
            "threshold",
            "healthy",
            "ambiguous",
            "candidates",
            "subagents_running",
            "alerts",
            "skip_until",
            "skip_reason",
            "enforce",
            "hint",
            "continuation",
            "risk_consent",
            "boss_requirements",
        ])
    );
    let measured = j["measured"].as_object().expect("measured");
    assert!(
        !measured.contains_key("cache"),
        "stripMeasure removes cache"
    );
    assert_eq!(measured["tokens"], json!(60000));
    assert_eq!(measured["limit"], json!(100000));
    assert_eq!(measured["limit_known"], json!(true));
    assert_eq!(measured["model"], json!("test/model"));
    assert_eq!(measured["fresh"], json!(true));
    assert_eq!(measured["source"], json!("measured"));
    let measurement = j["measurement"].as_object().expect("measurement");
    assert_eq!(
        keys_of(&j["measurement"]),
        sorted_keys(&[
            "source",
            "age_ms",
            "fresh",
            "fresh_window_ms",
            "measurement_behind",
            "session_busy",
            "wire_active",
            "wire_size",
            "latest_event_at",
            "latest_event_type",
            "latest_llm_at",
            "cache_hit",
            "cache_invalid_reason",
            "miss_reason",
            "read_windows",
            "reason",
        ])
    );
    assert!(measurement["age_ms"].is_number());
    assert!(measurement["reason"].as_str().unwrap().contains("新事件"));
    // A cache write-back happened through update_state.
    let state = home.state();
    let cache = state.sessions[SESSION_SELFTEST]
        .measure
        .clone()
        .expect("cache written");
    assert_eq!(cache["last_tokens"], json!(60000));
    // The fixture timestamps stay fresh during the test run.
    assert!(now_ms() - now < 60_000);

    let r2 = run.tool(2);
    assert!(r2.is_error);
    assert!(r2.text.contains("不存在"), "{}", r2.text);
    assert_eq!(
        r2.text,
        "会话 session_missing 不存在或已被裁剪。请使用本窗口提醒里的 session_id；不要凭猜测传 id，助手不会回退到其他窗口。"
    );

    let r3 = run.tool(3);
    assert!(!r3.is_error, "{}", r3.text);
    assert_eq!(r3.json.as_ref().unwrap()["session_id"], json!(SESSION_HOOK));
    assert_eq!(r3.json.as_ref().unwrap()["status"], json!("unhealthy"));
    assert_eq!(r3.json.as_ref().unwrap()["cwd_source"], json!("disk"));

    let r4 = run.tool(4);
    assert!(r4.is_error);
    assert_eq!(
        r4.text,
        "目标 goal_nope 没有活动会话；请改用明确 session_id，或核对 goal_id。"
    );

    let r5 = run.tool(5);
    assert!(!r5.is_error, "{}", r5.text);
    assert_eq!(
        r5.json.as_ref().unwrap()["session_id"],
        json!(SESSION_UNIQUE)
    );
    assert_eq!(r5.json.as_ref().unwrap()["ambiguous"], json!(false));
    assert_eq!(r5.json.as_ref().unwrap()["cwd"], json!(fx.unique_project));
    assert_eq!(
        r5.json.as_ref().unwrap()["goal"]["id"],
        json!(default_goal_id(SESSION_UNIQUE))
    );

    let r6 = run.tool(6);
    assert!(!r6.is_error, "{}", r6.text);
    let j6 = r6.json.as_ref().unwrap();
    assert_eq!(j6["ambiguous"], json!(true));
    assert_eq!(j6["session_id"], json!(null));
    assert_eq!(j6["status"], json!("ambiguous"));
    assert_eq!(j6["measured"], json!(null));
    assert_eq!(j6["healthy"], json!(null));
    assert_eq!(j6["goal_id"], json!(null));
    assert_eq!(j6["candidates"].as_array().unwrap().len(), 2);
    let c6: Vec<String> = j6["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["session_id"].as_str().unwrap().to_string())
        .collect();
    assert!(c6.contains(&SESSION_NOGATE.to_string()));
    assert!(c6.contains(&SESSION_TWO.to_string()));
    for cand in j6["candidates"].as_array().unwrap() {
        assert_eq!(
            keys_of(cand),
            sorted_keys(&[
                "session_id",
                "cwd",
                "status",
                "last_seen",
                "goal_id",
                "goal_title"
            ])
        );
        assert_eq!(cand["cwd"], json!(fx.empty_project));
        assert!(cand["last_seen"].is_number());
    }
    assert_eq!(
        keys_of(j6),
        sorted_keys(&[
            "healthy",
            "status",
            "session_id",
            "goal_id",
            "measured",
            "ambiguous",
            "candidates",
            "threshold",
            "enforce",
            "hint",
            "continuation",
            "risk_consent",
            "boss_requirements",
        ])
    );

    let r7 = run.tool(7);
    assert!(r7.is_error);
    assert!(r7.text.contains("cwd 没有匹配到活动会话："), "{}", r7.text);
    assert!(r7.text.contains("或确认项目目录正确。"));
}

#[test]
fn get_context_status_no_session_when_state_is_empty() {
    let home = support::TempHome::new("nosession");
    home.write_config(&json!({"launch": "none"}));
    home.write_state_json(
        &json!({"version": 3, "current": null, "sessions": {}, "goals": {}, "handoffs": []}),
    );
    let run = home.run_mcp(&[tool_call(1, "get_context_status", json!({}))]);
    let out = run.tool(1);
    assert!(!out.is_error, "{}", out.text);
    let j = out.json.unwrap();
    assert_eq!(j["healthy"], json!(null));
    assert_eq!(j["status"], json!("no_session"));
    assert_eq!(j["threshold"], json!(0.5));
    assert_eq!(j["enforce"], json!("once"));
    assert_eq!(j["note"], json!("暂无已注册的活动会话（钩子尚未上报）。"));
    assert_eq!(
        keys_of(&j),
        sorted_keys(&[
            "healthy",
            "status",
            "threshold",
            "enforce",
            "note",
            "continuation",
            "risk_consent",
            "boss_requirements"
        ])
    );
}

#[test]
fn t3_get_relay_context_sections_sizes_available_hint() {
    let fx = selftest_fixture("t3");
    let home = &fx.home;
    let args = json!({"session_id": SESSION_SELFTEST});
    let run = home.run_mcp(&[
        tool_call(1, "get_relay_context", args.clone()),
        tool_call(
            2,
            "get_relay_context",
            json!({"session_id": "session_missing"}),
        ),
        tool_call(3, "get_relay_context", json!({"goal_id": "nope"})),
        tool_call(
            4,
            "get_relay_context",
            json!({"session_id": SESSION_NOGATE}),
        ),
    ]);
    assert_eq!(run.status, 0, "stderr={}", run.stderr);
    let r1 = run.tool(1);
    assert!(!r1.is_error, "{}", r1.text);
    let j = r1.json.clone().unwrap();
    assert_eq!(
        keys_of(&j),
        sorted_keys(&[
            "cwd",
            "project_root",
            "goal",
            "project_enabled",
            "archive_path",
            "archive_exists",
            "sections",
            "missing",
            "sizes",
            "available",
            "config",
            "hint",
            "continuation",
        ])
    );
    let sections = &j["sections"];
    assert_eq!(
        keys_of(sections),
        sorted_keys(&[
            "capabilities",
            "user_directives",
            "next_steps",
            "pending_decisions",
            "work_line",
            "handoff_intent",
        ])
    );
    assert!(
        sections["capabilities"]
            .as_str()
            .unwrap()
            .contains("test-skill")
    );
    assert!(
        sections["capabilities"]
            .as_str()
            .unwrap()
            .contains("test-mcp")
    );
    assert!(
        sections["user_directives"]
            .as_str()
            .unwrap()
            .contains("第一阶段")
    );
    assert!(
        sections["user_directives"]
            .as_str()
            .unwrap()
            .contains("每卷写完暂停")
    );
    assert!(sections["next_steps"].as_str().unwrap().contains("完成 B"));
    assert!(
        sections["pending_decisions"]
            .as_str()
            .unwrap()
            .contains("是否继续 C")
    );
    assert_eq!(sections["work_line"], json!(""));
    assert_eq!(sections["handoff_intent"], json!(""));
    assert_eq!(
        j["missing"],
        json!({"capabilities": false, "user_directives": false})
    );
    let root_archive = archive_path_in(&fx.project);
    assert_eq!(j["archive_path"], json!(root_archive));
    assert_eq!(j["archive_exists"], json!(true));
    assert_eq!(j["cwd"], json!(fx.project));
    assert_eq!(j["project_root"], json!(fx.project));
    assert_eq!(j["project_enabled"], json!(true));
    assert_eq!(j["goal"]["id"], json!(default_goal_id(SESSION_SELFTEST)));
    assert_eq!(j["goal"]["archive_path"], json!(root_archive));
    let avail = &j["available"];
    assert_eq!(
        keys_of(avail),
        sorted_keys(&["mcp_servers", "plugins", "skills"])
    );
    let mcps = avail["mcp_servers"].as_array().unwrap();
    assert!(
        mcps.iter()
            .any(|m| m["name"] == "test-mcp" && m["source"] == "mcp.json")
    );
    assert!(!mcps.iter().any(|m| {
        m["name"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("lighthouse")
    }));
    let plugins = avail["plugins"].as_array().unwrap();
    assert!(
        plugins
            .iter()
            .any(|p| p["name"] == "test-plugin" && p["source"] == "managed")
    );
    assert!(!plugins.iter().any(|p| p["name"] == "lighthouse"));
    let skills = avail["skills"].as_array().unwrap();
    assert!(
        skills
            .iter()
            .any(|s| s["name"] == "test-skill" && s["source"] == "user")
    );
    assert!(
        skills
            .iter()
            .any(|s| s["name"] == "test-skill2" && s["source"] == "plugin:test-plugin")
    );
    assert_eq!(
        j["config"],
        json!({"threshold": 0.5, "launch": "none", "enforce": "once", "relay_require_context": true, "relay_require_work_line": false})
    );
    let hint = j["hint"].as_str().unwrap();
    assert!(hint.contains("request_window_switch"));
    assert!(hint.contains("work_line"));
    assert!(hint.contains("handoff_intent"));
    assert!(hint.contains("新窗口仍需逐项确认"));

    // sizes == to_value(measure_archive(...)) and the P2-L03R-03 serialize shape.
    let direct = lh_core::measure_archive(&fx.project, "", Some(&root_archive));
    let direct_value = serde_json::to_value(&direct).expect("serialize measure_archive");
    assert_eq!(j["sizes"], direct_value);
    assert_eq!(
        keys_of(&j["sizes"]),
        sorted_keys(&[
            "archive",
            "board",
            "relay",
            "total_chars",
            "verdict",
            "advice"
        ])
    );
    assert_eq!(
        j["sizes"]["archive"]["budget"],
        json!({"ok": 8000, "warn": 14000, "label": "接手必读"})
    );
    assert_eq!(j["sizes"]["archive"]["grade"], json!("ok"));
    assert_eq!(j["sizes"]["board"]["path"], json!(null));
    assert_eq!(j["sizes"]["verdict"], json!("ok"));
    assert_eq!(j["sizes"]["advice"], json!([]));

    // The MCP text frame is pretty-printed JSON equal to the direct lh-core call result.
    assert!(
        r1.text.starts_with("{\n  \""),
        "pretty JSON with 2-space indent"
    );
    assert!(r1.text.contains("\n  \"sections\": {"));
    let paths = home.paths();
    let direct_call = lh_core::tool_get_relay_context(&paths, &args).expect("direct call");
    assert_eq!(direct_call, j);
    assert_eq!(serde_json::to_string_pretty(&direct_call).unwrap(), r1.text);

    let r2 = run.tool(2);
    assert!(r2.is_error);
    assert_eq!(r2.text, "会话 session_missing 不存在或已被裁剪。");
    let r3 = run.tool(3);
    assert!(r3.is_error);
    assert_eq!(
        r3.text,
        "目标 nope 不存在。请用 get_monitor_state 核对目标清单，不要猜测 goal_id。"
    );

    let r4 = run.tool(4);
    assert!(!r4.is_error, "{}", r4.text);
    let j4 = r4.json.unwrap();
    assert_eq!(j4["archive_exists"], json!(false));
    assert_eq!(j4["sections"]["capabilities"], json!(""));
    assert_eq!(
        j4["missing"],
        json!({"capabilities": true, "user_directives": true})
    );
    assert_eq!(j4["sizes"]["board"]["path"], json!(null));
    assert_eq!(
        j4["sizes"]["archive"]["path"],
        json!(default_archive(
            &fx.empty_project,
            &default_goal_id(SESSION_NOGATE)
        ))
    );
    assert_eq!(j4["sizes"]["archive"]["exists"], json!(false));
    assert_eq!(j4["project_root"], json!(fx.empty_project));
}

#[test]
fn t4_request_window_switch_dry_run() {
    let fx = selftest_fixture("t4");
    let home = &fx.home;
    home.write_config(&json!({"launch": "none", "continuation_enabled": false}));
    let args6 = json!({
        "session_id": SESSION_SELFTEST,
        "handoff_prompt": "继续 B",
        "work_line": "toolchain",
        "handoff_intent": "await_user",
        "changed_scope": "技能本体，项目文件零改动",
        "next_action": "汇报并问用户还有没有其他需求",
        "do_not": ["不得执行小说项目生产"],
        "dry_run": true,
    });
    let args7 = json!({"session_id": SESSION_NOGATE, "handoff_prompt": "继续", "dry_run": true});
    let args8 = json!({"session_id": SESSION_NOGATE, "handoff_prompt": "继续", "allow_missing_context": true, "dry_run": true});
    let args9 = json!({"session_id": SESSION_TWO, "minutes": 5, "reason": "selftest"});
    record_switch_call(home, SESSION_SELFTEST, &args6);
    record_switch_call(home, SESSION_NOGATE, &args7);
    record_switch_call(home, SESSION_NOGATE, &args8);
    record_defer_call(home, SESSION_TWO, &args9);

    let run = home.run_mcp(&[
        tool_call(
            1,
            "get_context_status",
            json!({"session_id": SESSION_SELFTEST}),
        ),
        tool_call(
            2,
            "get_context_status",
            json!({"session_id": "session_missing"}),
        ),
        tool_call(
            3,
            "get_relay_context",
            json!({"session_id": SESSION_SELFTEST}),
        ),
        tool_call(4, "request_window_switch", args6),
        tool_call(5, "request_window_switch", args7),
        tool_call(6, "request_window_switch", args8),
        tool_call(7, "defer_handoff", args9),
    ]);
    assert_eq!(run.status, 0, "stderr={}", run.stderr);
    assert!(run.tool(1).json.is_some());
    assert!(run.tool(2).is_error);
    assert!(run.tool(3).json.is_some());

    let r6 = run.tool(4);
    assert!(!r6.is_error, "{}", r6.text);
    let j6 = r6.json.clone().unwrap();
    assert_eq!(
        keys_of(&j6),
        sorted_keys(&[
            "ok",
            "dry_run",
            "mode",
            "caller_agent",
            "handoff_file",
            "handoff_id",
            "goal",
            "clipboard_set",
            "preflight",
            "relay_package",
            "handoff_preview",
            "next_steps",
            "prompt_revision",
            "capsule_status",
            "resume_decision",
        ])
    );
    assert_eq!(j6["ok"], json!(true));
    assert_eq!(j6["dry_run"], json!(true));
    assert_eq!(j6["mode"], json!("none"));
    assert_eq!(j6["caller_agent"], json!("main"));
    assert_eq!(j6["handoff_file"], json!(null));
    assert_eq!(j6["clipboard_set"], json!(false));
    assert_eq!(j6["preflight"], json!({"checked": true, "server": false}));
    let handoff_id = j6["handoff_id"].as_str().unwrap();
    assert!(handoff_id.starts_with("h_"), "{handoff_id}");
    let parts: Vec<&str> = handoff_id.split('_').collect();
    assert_eq!(parts.len(), 4);
    assert!(parts[1].chars().all(|c| c.is_ascii_digit()));
    assert!(parts[2].chars().all(|c| c.is_ascii_digit()));
    assert!(parts[2].parse::<u32>().unwrap() > 0);
    assert_eq!(parts[3].len(), 8);
    assert_eq!(j6["goal"]["id"], json!(default_goal_id(SESSION_SELFTEST)));
    assert_eq!(j6["goal"]["project_root"], json!(fx.project));
    assert_eq!(
        j6["goal"]["archive_path"],
        json!(archive_path_in(&fx.project))
    );
    let rp = &j6["relay_package"];
    assert_eq!(
        keys_of(rp),
        sorted_keys(&[
            "goal_id",
            "handoff_id",
            "capabilities",
            "user_directives",
            "work_line",
            "work_line_known",
            "handoff_intent",
            "handoff_intent_known",
            "must_await_user",
            "warnings",
            "size_report",
            "resume_decision",
        ])
    );
    assert_eq!(rp["goal_id"], json!(default_goal_id(SESSION_SELFTEST)));
    assert_eq!(rp["handoff_id"], json!(handoff_id));
    assert!(rp["capabilities"].as_str().unwrap().contains("test-skill"));
    assert!(rp["user_directives"].as_str().unwrap().contains("第一阶段"));
    assert_eq!(rp["work_line"], json!("toolchain"));
    assert_eq!(rp["work_line_known"], json!(true));
    assert_eq!(rp["handoff_intent"], json!("await_user"));
    assert_eq!(rp["handoff_intent_known"], json!(true));
    assert_eq!(rp["must_await_user"], json!(true));
    assert_eq!(
        rp["warnings"],
        json!(["剪贴板未写入；dry-run 的文件/状态/建窗检查不受影响，但不能把提示词当作已复制。"])
    );
    assert_eq!(rp["size_report"]["verdict"], json!("ok"));
    let preview = j6["handoff_preview"].as_str().unwrap();
    assert!(preview.contains("复工判定"), "{preview}");
    assert!(preview.contains("toolchain"));
    assert!(preview.contains("await_user"));
    assert!(preview.contains("不得自行开工项目生产"));
    assert!(preview.contains("项目文件零改动"));
    assert!(preview.contains("还有没有其他需求"));
    assert!(preview.contains("不得执行小说项目生产"));
    assert_eq!(
        j6["next_steps"],
        json!([
            "这是演练：未写交接文件、未进入交班预留、未改交班状态或目标绑定、未启动新会话/窗口；可能回收已终止子代理标记并写日志。目录与接力包校验已通过。",
            "提示词未写入剪贴板；请使用 handoff_preview 或正式交接生成的文件。"
        ])
    );
    assert!(r6.text.starts_with("{\n  \""));

    let r7 = run.tool(5);
    assert!(r7.is_error);
    assert!(r7.text.contains("缺少"), "{}", r7.text);
    assert_eq!(
        r7.text,
        format!(
            "交接被拒绝：接力包缺少必要内容。\n缺失项：缺少「本项目所需能力（插件 / Skill / MCP）」；缺少「用户长期指令与阶段目标（含暂停/交付条件）」；未声明「工作线」（work_line：production/toolchain/maintenance/research/mixed），新窗口将按 await_user 保守处理；未声明「接管意图」（handoff_intent：continue/await_user/await_decision/closed），新窗口将按 await_user 保守处理\n处理方式：① 先读 {} 的对应章节并补录；② 或通过 required_capabilities / user_directives 传入（可先用 get_relay_context 取可用清单）；③ 确实没有就传 allow_missing_context=true（新窗口会看到 ⚠ 并先向用户确认）。",
            default_archive(&fx.empty_project, &default_goal_id(SESSION_NOGATE))
        )
    );

    let r8 = run.tool(6);
    assert!(!r8.is_error, "{}", r8.text);
    let j8 = r8.json.clone().unwrap();
    let rp8 = &j8["relay_package"];
    let warnings8 = rp8["warnings"].as_array().unwrap();
    assert!(warnings8.len() >= 4, "{warnings8:?}");
    assert!(
        warnings8
            .iter()
            .any(|w| w.as_str().unwrap().contains("所需能力"))
    );
    assert!(
        warnings8
            .iter()
            .any(|w| w.as_str().unwrap().contains("用户长期指令"))
    );
    assert!(
        warnings8
            .iter()
            .any(|w| w.as_str().unwrap().contains("未声明「工作线」"))
    );
    assert!(
        warnings8
            .iter()
            .any(|w| w.as_str().unwrap().contains("未声明「接管意图」"))
    );
    assert!(
        warnings8
            .iter()
            .any(|w| w.as_str().unwrap().contains("剪贴板未写入"))
    );
    assert_eq!(rp8["capabilities"], json!(null));
    assert_eq!(rp8["user_directives"], json!(null));
    assert_eq!(rp8["work_line"], json!("unknown"));
    assert_eq!(rp8["work_line_known"], json!(false));
    assert_eq!(rp8["handoff_intent"], json!("unknown"));
    assert_eq!(rp8["must_await_user"], json!(true));
    assert!(j8["handoff_preview"].as_str().unwrap().contains("未记录"));

    let r9 = run.tool(7);
    assert!(!r9.is_error, "{}", r9.text);
    let j9 = r9.json.clone().unwrap();
    assert_eq!(
        keys_of(&j9),
        sorted_keys(&[
            "ok",
            "session_id",
            "skip_until",
            "minutes",
            "reason",
            "note"
        ])
    );
    assert_eq!(j9["ok"], json!(true));
    assert_eq!(j9["session_id"], json!(SESSION_TWO));
    assert_eq!(j9["minutes"], json!(5));
    assert_eq!(j9["reason"], json!("selftest"));
    assert_eq!(
        j9["note"],
        json!("已暂停本窗口的换窗提醒；到期后自动恢复。用户再次叫停可再次调用。")
    );
    let until = j9["skip_until"].as_str().unwrap();
    assert!(until.ends_with('Z') && until.contains('T'), "{until}");

    // dry-run/handoff state invariants, defer persisted
    let state = home.state();
    assert_eq!(state.sessions[SESSION_SELFTEST].status.as_str(), "active");
    assert!(state.handoffs.is_empty());
    let skip = state.sessions[SESSION_TWO]
        .get_extra("skip_until")
        .expect("skip_until");
    assert!(skip.as_f64().unwrap() > now_ms() as f64);
    assert_eq!(
        state.sessions[SESSION_TWO].get_extra("skip_reason"),
        Some(&json!("selftest"))
    );
    assert_eq!(
        state.sessions[SESSION_TWO].alerts.get("soft"),
        Some(&json!(true))
    );
    assert_eq!(
        state.sessions[SESSION_TWO].alerts.get("stop"),
        Some(&json!(true))
    );
}

#[test]
fn t5_defer_handoff_minutes_and_handed_off_note() {
    let fx = selftest_fixture("t5");
    let home = &fx.home;
    // default 60 when omitted
    let a_default = json!({"session_id": SESSION_TWO, "reason": "default-min"});
    record_defer_call(home, SESSION_TWO, &a_default);
    // 0 -> 60
    let a_zero = json!({"session_id": SESSION_TWO, "minutes": 0, "reason": "zero-min"});
    record_defer_call(home, SESSION_TWO, &a_zero);
    // 1 stays 1
    let a_one = json!({"session_id": SESSION_TWO, "minutes": 1, "reason": "one-min"});
    record_defer_call(home, SESSION_TWO, &a_one);
    // 1441 -> 1440
    let a_big = json!({"session_id": SESSION_TWO, "minutes": 1441, "reason": "big-min"});
    record_defer_call(home, SESSION_TWO, &a_big);
    let run = home.run_mcp(&[
        tool_call(1, "defer_handoff", a_default),
        tool_call(2, "defer_handoff", a_zero),
        tool_call(3, "defer_handoff", a_one),
        tool_call(4, "defer_handoff", a_big),
    ]);
    assert_eq!(run.status, 0);
    let expect_minutes = |id: i64, minutes: i64, reason: &str| {
        let out = run.tool(id);
        assert!(!out.is_error, "{}", out.text);
        let j = out.json.unwrap();
        assert_eq!(j["minutes"], json!(minutes), "id={id} {j}");
        assert_eq!(j["reason"], json!(reason));
        assert_eq!(j["ok"], json!(true));
        assert!(j["skip_until"].as_str().unwrap().ends_with('Z'));
    };
    expect_minutes(1, 60, "default-min");
    expect_minutes(2, 60, "zero-min");
    expect_minutes(3, 1, "one-min");
    expect_minutes(4, 1440, "big-min");

    // skip_until persisted: one dedicated sequential call (concurrent batch order is not
    // deterministic, matching the Node server where each request runs as its own promise).
    let persist_args = json!({"session_id": SESSION_TWO, "minutes": 1440, "reason": "persist"});
    record_defer_call(home, SESSION_TWO, &persist_args);
    let started = now_ms();
    let run_persist = home.run_mcp(&[tool_call(5, "defer_handoff", persist_args)]);
    let out5 = run_persist.tool(5);
    assert!(!out5.is_error, "{}", out5.text);
    assert_eq!(out5.json.unwrap()["minutes"], json!(1440));
    let state = home.state();
    let skip = state.sessions[SESSION_TWO]
        .get_extra("skip_until")
        .and_then(Value::as_f64)
        .expect("skip_until number");
    let expected = started as f64 + 1440.0 * 60000.0;
    assert!((skip - expected).abs() < 60_000.0, "{skip} vs {expected}");
    assert_eq!(
        state.sessions[SESSION_TWO].get_extra("skip_reason"),
        Some(&json!("persist"))
    );

    // handed_off session returns the short note without needing caller proof
    home.update_state(|s| {
        s["sessions"][SESSION_TWO]["status"] = json!("handed_off");
    });
    let run2 = home.run_mcp(&[tool_call(
        1,
        "defer_handoff",
        json!({"session_id": SESSION_TWO, "reason": "x"}),
    )]);
    let out = run2.tool(1);
    assert!(!out.is_error, "{}", out.text);
    let j = out.json.unwrap();
    assert_eq!(
        j,
        json!({"ok": true, "session_id": SESSION_TWO, "note": "该会话已交班，无需再暂停提醒。"})
    );
}

#[test]
fn t6_subagent_isolation_caller_proof() {
    let fx = selftest_fixture("t6");
    let home = &fx.home;
    let no_proof =
        json!({"session_id": SESSION_UNIQUE, "handoff_prompt": "没有来源凭据", "dry_run": true});

    // 048: no proof at all -> fail closed
    let run48 = home.run_mcp(&[tool_call(31, "request_window_switch", no_proof.clone())]);
    let r48 = run48.tool(31);
    assert!(r48.is_error, "{}", r48.text);
    assert!(r48.text.contains("无法从会话记录确认"), "{}", r48.text);
    assert!(r48.text.contains("拒绝交班：已短暂等待 wire.jsonl 落盘"));

    // 049: proof older than CALLER_PROOF_WINDOW_MS (20 minutes) does not count
    record_switch_call_at(home, SESSION_UNIQUE, &no_proof, now_ms() - 20 * 60 * 1000);
    let run49 = home.run_mcp(&[tool_call(32, "request_window_switch", no_proof.clone())]);
    let r49 = run49.tool(32);
    assert!(r49.is_error, "{}", r49.text);
    assert!(r49.text.contains("无法从会话记录确认"), "{}", r49.text);

    // 050: proof from a subagent wire -> rejected by agent id
    record_switch_call_by(home, SESSION_UNIQUE, "agent-99", &no_proof, now_ms());
    let sub_wire = support::agent_wire_path(home, SESSION_UNIQUE, "agent-99");
    set_mtime_secs_ago(&sub_wire, 5 * 60);
    let run50 = home.run_mcp(&[tool_call(33, "request_window_switch", no_proof)]);
    let r50 = run50.tool(33);
    assert!(r50.is_error, "{}", r50.text);
    assert!(r50.text.contains("来自子代理 agent-99"), "{}", r50.text);
    assert!(r50.text.contains("不是主会话"));
    assert!(r50.text.contains("2026-10-22 事故修复"));
}

#[test]
fn host_existing_051_052_053_running_subagent_blocks_and_main_allows() {
    let fx = selftest_fixture("t6b");
    let home = &fx.home;
    let busy_args =
        json!({"session_id": SESSION_NOGATE, "handoff_prompt": "子代理运行中", "dry_run": true});
    record_switch_call(home, SESSION_NOGATE, &busy_args);
    home.update_state(|s| {
        s["sessions"][SESSION_NOGATE]["subagents"] = json!({"agent-77": {"started_at": now_ms()}});
    });
    let run = home.run_mcp(&[tool_call(34, "request_window_switch", busy_args)]);
    let r51 = run.tool(34);
    assert!(r51.is_error, "{}", r51.text);
    assert!(r51.text.contains("子代理正在运行"), "{}", r51.text);
    assert!(r51.text.contains("（agent-77）"), "{}", r51.text);
    assert!(
        r51.text
            .contains("拒绝交班：本会话有子代理正在运行或刚刚活跃")
    );

    // 老板新拍板（2026-12-25）：子代理运行期间主会话仍可调用 defer_handoff 暂停提醒，真正交班（上方 r51）仍拒绝；
    // 子代理冒充调用仍由 assert_main_caller_allow_subagents 的 agent_id==main 凭据检查拒绝。
    let defer_busy = json!({"session_id": SESSION_NOGATE, "minutes": 5, "reason": "subagent"});
    record_defer_call(home, SESSION_NOGATE, &defer_busy);
    let run2 = home.run_mcp(&[tool_call(36, "defer_handoff", defer_busy)]);
    let r52 = run2.tool(36);
    assert!(!r52.is_error, "{}", r52.text);
    let r52_json = r52.json.as_ref().expect("r52 json");
    assert_eq!(r52_json["ok"], json!(true), "{}", r52.text);
    assert!(
        r52_json["skip_until"]
            .as_str()
            .map(|s| !s.is_empty())
            .unwrap_or(false),
        "{}",
        r52.text
    );
    let st_after_r52 = home.state();
    let skip_ms = st_after_r52.sessions[SESSION_NOGATE]
        .get_extra("skip_until")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    assert!(
        skip_ms > now_ms() as f64,
        "defer_handoff must persist future skip_until: {skip_ms}"
    );

    home.update_state(|s| {
        s["sessions"][SESSION_NOGATE]["subagents"] = json!({});
    });
    let ok_args = json!({"session_id": SESSION_SELFTEST, "handoff_prompt": "主会话交班（selftest dry-run）", "dry_run": true});
    record_switch_call(home, SESSION_SELFTEST, &ok_args);
    let run3 = home.run_mcp(&[tool_call(35, "request_window_switch", ok_args)]);
    let r53 = run3.tool(35);
    assert!(!r53.is_error, "{}", r53.text);
    let j = r53.json.unwrap();
    assert_eq!(j["dry_run"], json!(true));
    assert_eq!(j["caller_agent"], json!("main"));
}

#[test]
fn t7_multi_window_ambiguity() {
    let fx = selftest_fixture("t7");
    let home = &fx.home;
    let run = home.run_mcp(&[
        tool_call(11, "get_context_status", json!({})),
        tool_call(
            12,
            "request_window_switch",
            json!({"handoff_prompt": "继续"}),
        ),
        tool_call(13, "get_context_status", json!({"cwd": fx.unique_project})),
        tool_call(14, "get_context_status", json!({"cwd": fx.empty_project})),
        tool_call(
            15,
            "get_context_status",
            json!({"goal_id": default_goal_id(SESSION_SELFTEST)}),
        ),
        tool_call(16, "get_relay_context", json!({"cwd": fx.project})),
    ]);
    assert_eq!(run.status, 0, "stderr={}", run.stderr);
    let r11 = run.tool(11);
    assert!(!r11.is_error, "{}", r11.text);
    let j11 = r11.json.unwrap();
    assert_eq!(j11["ambiguous"], json!(true));
    assert_eq!(j11["session_id"], json!(null));
    assert_eq!(j11["status"], json!("ambiguous"));
    assert_eq!(j11["measured"], json!(null));
    assert!(j11["candidates"].as_array().unwrap().len() >= 2);
    assert_eq!(j11["candidates"].as_array().unwrap().len(), 6);
    assert_eq!(
        j11["hint"],
        json!(
            "有多个候选会话；为避免串目标，本次不在顶层选中会话，也不读取任何候选的测量值。候选列表只用于识别；请按 goal_id/goal_title 判断，再用本窗口 session_id 或唯一 goal_id 重新查询。"
        )
    );

    let r12 = run.tool(12);
    assert!(r12.is_error);
    assert!(r12.text.contains("必须传 session_id"), "{}", r12.text);
    assert_eq!(
        r12.text,
        "必须传 session_id（本窗口会话ID）。助手不会再用 current 兜底，以免交班到别的窗口。不知道 id 时，先用 get_context_status(cwd=项目目录) 反查，或从首条用户消息/提醒里取。"
    );

    let r13 = run.tool(13);
    assert!(!r13.is_error, "{}", r13.text);
    let j13 = r13.json.unwrap();
    assert_eq!(j13["session_id"], json!(SESSION_UNIQUE));
    assert_eq!(j13["ambiguous"], json!(false));
    assert_eq!(j13["cwd"], json!(fx.unique_project));

    let r14 = run.tool(14);
    assert!(!r14.is_error, "{}", r14.text);
    let j14 = r14.json.unwrap();
    assert_eq!(j14["ambiguous"], json!(true));
    assert_eq!(j14["session_id"], json!(null));
    assert_eq!(j14["status"], json!("ambiguous"));
    assert_eq!(j14["measured"], json!(null));
    assert_eq!(j14["candidates"].as_array().unwrap().len(), 2);

    let r15 = run.tool(15);
    assert!(!r15.is_error, "{}", r15.text);
    assert_eq!(r15.json.unwrap()["session_id"], json!(SESSION_SELFTEST));

    let r16 = run.tool(16);
    assert!(r16.is_error);
    assert!(r16.text.contains("无法安全判断"), "{}", r16.text);
    assert!(r16.text.contains("不会仅凭 cwd"), "{}", r16.text);
    assert_eq!(
        r16.text,
        "当前有 3 个候选窗口，无法安全判断读哪个目标的档案。请传本窗口 session_id 或 goal_id；不会仅凭 cwd 猜读项目根或其他目标档案。"
    );
}

#[test]
fn t8_launch_none_real_handoff() {
    let fx = selftest_fixture("t8");
    let home = &fx.home;
    let real_args =
        json!({"session_id": SESSION_SELFTEST, "handoff_prompt": "继续 B（selftest 真实交班）"});
    record_switch_call(home, SESSION_SELFTEST, &real_args);
    let run = home.run_mcp(&[tool_call(21, "request_window_switch", real_args.clone())]);
    assert_eq!(run.status, 0, "stderr={}", run.stderr);
    let r21 = run.tool(21);
    assert!(!r21.is_error, "{}", r21.text);
    let j = r21.json.clone().unwrap();
    assert_eq!(
        keys_of(&j),
        sorted_keys(&[
            "ok",
            "dry_run",
            "mode",
            "handoff_id",
            "goal",
            "caller_agent",
            "handoff_file",
            "record_file",
            "clipboard_set",
            "relay_package",
            "next_steps",
            "capsule_status",
            "resume_decision",
        ])
    );
    assert_eq!(j["ok"], json!(true));
    assert_eq!(j["dry_run"], json!(false));
    assert_eq!(j["mode"], json!("none"));
    assert_eq!(j["caller_agent"], json!("main"));
    assert_eq!(j["clipboard_set"], json!(false));
    let handoff_id = j["handoff_id"].as_str().unwrap().to_string();
    let handoff_file = j["handoff_file"].as_str().unwrap().to_string();
    let record_file = j["record_file"].as_str().unwrap().to_string();
    let consume = consume_path_in(&fx.project);
    assert_eq!(handoff_file, consume);
    assert!(handoff_file.ends_with("【灯塔协议】交接提示词.md"));
    assert!(std::path::Path::new(&handoff_file).is_file());
    assert!(std::path::Path::new(&record_file).is_file());
    assert!(record_file.contains(".lighthouse"));
    let consume_text = std::fs::read_to_string(&handoff_file).unwrap();
    assert!(
        consume_text.starts_with("<!-- 灯塔协议交接文件：由换窗助手生成，供新窗口消费。 -->\n")
    );
    assert!(consume_text.contains(&format!(
        "<!-- 交接ID：{handoff_id} ｜ 目标ID：{}；其他目标的窗口不得消费。 -->",
        default_goal_id(SESSION_SELFTEST)
    )));
    assert!(consume_text.contains("<!-- 生成时间："));
    assert!(consume_text.contains(&format!(
        " ｜ 来源会话：{SESSION_SELFTEST} ｜ 目标目录：{} -->",
        fx.project
    )));
    assert!(consume_text.contains("【灯塔接力包 · 自动附加 · 新窗口必须逐项确认】"));
    assert!(consume_text.contains(&format!("交接ID：{handoff_id}")));
    assert!(consume_text.contains("继续 B（selftest 真实交班）"));
    assert!(consume_text.ends_with('\n'));
    let record_text = std::fs::read_to_string(&record_file).unwrap();
    assert!(
        record_text.starts_with(
            "<!-- 灯塔接力记录：由换窗助手生成；仅作审计，禁止新窗口执行本文件。 -->\n"
        )
    );
    assert!(record_text.contains(&format!("<!-- 来源会话：{SESSION_SELFTEST} -->")));
    assert!(record_text.contains("<!-- 目标会话：尚未创建 -->"));
    assert!(record_text.contains(&format!("<!-- 交接ID：{handoff_id} -->")));
    assert!(record_text.contains("<!-- 交接状态：launched -->"));
    assert!(record_text.contains("<!-- cli/none 模式只允许消费项目根的【灯塔协议】交接提示词.md；api 模式只执行首条已注入消息。 -->"));

    let rp = &j["relay_package"];
    assert!(rp["capabilities"].as_str().unwrap().contains("test-skill"));
    assert!(rp["user_directives"].as_str().unwrap().contains("第一阶段"));
    assert_eq!(rp["work_line"], json!("unknown"));
    assert_eq!(rp["work_line_known"], json!(false));
    assert_eq!(rp["handoff_intent"], json!("unknown"));
    assert_eq!(rp["must_await_user"], json!(true));
    assert!(rp["warnings"].as_array().unwrap().iter().any(|w| {
        w == "剪贴板未写入；请使用交接文件，不要要求用户 Ctrl+V。"
    }));
    assert_eq!(rp["size_report"]["verdict"], json!("ok"));

    assert_eq!(
        j["next_steps"],
        json!([
            "launch=\"none\"：已写交接文件与接力记录，但剪贴板未写入；没有自动创建会话/窗口。",
            format!("请让新窗口读取交接文件：{handoff_file}；不要使用空剪贴板粘贴。"),
            "注意：接力包有警告（未声明「工作线」（work_line：production/toolchain/maintenance/research/mixed），新窗口将按 await_user 保守处理；未声明「接管意图」（handoff_intent：continue/await_user/await_decision/closed），新窗口将按 await_user 保守处理；剪贴板未写入；请使用交接文件，不要要求用户 Ctrl+V。），新窗口会先向你确认缺失项。",
            "旧窗口现在可以收工。"
        ])
    );

    let raw_state = home.read_state_json();
    let st = home.state();
    assert_eq!(st.sessions[SESSION_SELFTEST].status.as_str(), "handed_off");
    assert_eq!(
        st.sessions[SESSION_SELFTEST].get_extra("handoff_owner"),
        Some(&json!(handoff_id))
    );
    assert_eq!(st.handoffs.len(), 1);
    let h = &raw_state["handoffs"][0];
    assert_eq!(h["method"], json!("none"));
    assert!(h.as_object().unwrap().contains_key("to"));
    assert_eq!(h["to"], json!(null));
    assert_eq!(h["id"], json!(handoff_id));
    assert_eq!(h["from"], json!(SESSION_SELFTEST));
    assert_eq!(h["cwd"], json!(fx.project));
    assert_eq!(h["project_root"], json!(fx.project));
    assert_eq!(h["goal_id"], json!(default_goal_id(SESSION_SELFTEST)));
    assert_eq!(h["goal_title"], json!(null));
    assert_eq!(h["goal_objective"], json!(null));
    assert_eq!(h["goal_archive"], json!(archive_path_in(&fx.project)));
    assert_eq!(h["handoff_file"], json!(consume));
    assert_eq!(h["record_file"], json!(record_file));
    assert_eq!(h["status"], json!("launched"));
    assert_eq!(h["rollback_status"], json!("active"));
    assert_eq!(h["rollback_owner"], json!(null));
    assert_eq!(
        h["rollback_source"],
        json!({"goal_id": default_goal_id(SESSION_SELFTEST), "goal_title": null, "goal_objective": null, "goal_archive": archive_path_in(&fx.project)})
    );
    assert_eq!(h["capabilities"], json!(true));
    assert_eq!(h["user_directives"], json!(true));
    assert!(h["at"].is_number());
    assert!(h["launched_at"].is_number());
    assert_eq!(raw_state["current"], json!(null));
    assert_eq!(
        st.goals[&default_goal_id(SESSION_SELFTEST)].get("last_session_id"),
        Some(&json!(SESSION_SELFTEST))
    );

    // 067: unconsumed file blocks the next handoff from another session
    let second_args = json!({
        "session_id": SESSION_HOOK,
        "handoff_prompt": "第二个交班",
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 完成后暂停",
        "work_line": "toolchain",
        "handoff_intent": "await_user",
    });
    record_switch_call(home, SESSION_HOOK, &second_args);
    let run2 = home.run_mcp(&[tool_call(22, "request_window_switch", second_args.clone())]);
    let r22 = run2.tool(22);
    assert!(r22.is_error, "{}", r22.text);
    assert!(r22.text.contains("已存在未消费"), "{}", r22.text);
    assert_eq!(
        r22.text,
        format!("已存在未消费的交接文件：{consume}。请先让新窗口消费它，或手动改名归档后重试。")
    );
    let state_after_block = home.state();
    assert_eq!(state_after_block.handoffs.len(), 1);
    assert_eq!(
        state_after_block.sessions[SESSION_HOOK].status.as_str(),
        "active"
    );

    // remove the consume file -> the same second handoff passes (R05 sample C)
    let _ = std::fs::remove_file(&consume);
    let run3 = home.run_mcp(&[tool_call(23, "request_window_switch", second_args)]);
    let r23 = run3.tool(23);
    assert!(!r23.is_error, "{}", r23.text);
    let j23 = r23.json.unwrap();
    assert_eq!(j23["mode"], json!("none"));
    assert_eq!(j23["handoff_file"], json!(consume));
    let state_after = home.state();
    assert_eq!(state_after.handoffs.len(), 2);
    assert_eq!(
        state_after.sessions[SESSION_HOOK].status.as_str(),
        "handed_off"
    );
}

#[test]
fn r05_handed_off_repeat_and_unconsumed_file() {
    let fx = selftest_fixture("r05");
    let home = &fx.home;
    let real_args = json!({"session_id": SESSION_SELFTEST, "handoff_prompt": "继续 B（R05）"});
    record_switch_call(home, SESSION_SELFTEST, &real_args);
    let run = home.run_mcp(&[tool_call(1, "request_window_switch", real_args)]);
    let r1 = run.tool(1);
    assert!(!r1.is_error, "{}", r1.text);
    let consume = consume_path_in(&fx.project);
    assert!(std::path::Path::new(&consume).is_file());

    // Sample A: handed_off old window repeats the switch (dry_run and formal)
    let run2 = home.run_mcp(&[
        tool_call(
            2,
            "request_window_switch",
            json!({"session_id": SESSION_SELFTEST, "handoff_prompt": "重复", "dry_run": true}),
        ),
        tool_call(
            3,
            "request_window_switch",
            json!({"session_id": SESSION_SELFTEST, "handoff_prompt": "重复"}),
        ),
    ]);
    let r2 = run2.tool(2);
    assert!(r2.is_error, "{}", r2.text);
    assert!(r2.text.contains("已交班"), "{}", r2.text);
    assert!(r2.text.contains("请勿重复"), "{}", r2.text);
    assert_eq!(
        r2.text,
        format!(
            "会话 {SESSION_SELFTEST} 已交班，请勿重复切换。若用户又在本窗口说话，请先发一条消息让本窗口复活。"
        )
    );
    let r3 = run2.tool(3);
    assert!(r3.is_error, "{}", r3.text);
    assert_eq!(
        r3.text,
        format!(
            "会话 {SESSION_SELFTEST} 已交班，请勿重复切换。若用户又在本窗口说话，请先发一条消息让本窗口复活。"
        )
    );

    // Sample B: unconsumed file blocks another active window
    let other_args = json!({
        "session_id": SESSION_HOOK,
        "handoff_prompt": "另一窗口交班",
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 完成后暂停",
        "work_line": "toolchain",
        "handoff_intent": "await_user",
    });
    record_switch_call(home, SESSION_HOOK, &other_args);
    let run3 = home.run_mcp(&[tool_call(4, "request_window_switch", other_args.clone())]);
    let r4 = run3.tool(4);
    assert!(r4.is_error, "{}", r4.text);
    assert!(r4.text.contains("已存在未消费"), "{}", r4.text);
    // Sample C: negative sample passes once the consume file is removed
    std::fs::remove_file(&consume).expect("remove consume file");
    let run4 = home.run_mcp(&[tool_call(5, "request_window_switch", other_args)]);
    let r5 = run4.tool(5);
    assert!(!r5.is_error, "{}", r5.text);
    assert_eq!(r5.json.unwrap()["mode"], json!("none"));
}

#[test]
fn t11_section12_gates_and_disabled_project() {
    let fx = selftest_fixture("t11");
    let home = &fx.home;
    let cfg_before = std::fs::read_to_string(home.config_path()).unwrap();
    // 165: relay_require_work_line gate independent of context switch / allow_missing_context
    write_json(
        &home.config_path(),
        &json!({"launch": "none", "relay_require_context": false, "relay_require_work_line": true}),
    );
    let gate_args = json!({"session_id": SESSION_UNIQUE, "handoff_prompt": "工作线门禁", "dry_run": true, "allow_missing_context": true});
    record_switch_call(home, SESSION_UNIQUE, &gate_args);
    let run = home.run_mcp(&[tool_call(1201, "request_window_switch", gate_args)]);
    let r165 = run.tool(1201);
    assert!(r165.is_error, "{}", r165.text);
    assert!(
        r165.text.contains("relay_require_work_line"),
        "{}",
        r165.text
    );
    assert_eq!(
        r165.text,
        "交接被拒绝：本机开启了 relay_require_work_line，必须明确传 work_line 与 handoff_intent。allow_missing_context 只豁免能力/用户指令，不能豁免工作线安全闸。"
    );
    std::fs::write(home.config_path(), &cfg_before).unwrap();

    // 166: dry-run proof must not authorize a formal handoff
    let proof_args = json!({"session_id": SESSION_UNIQUE, "handoff_prompt": "凭据隔离", "dry_run": true, "allow_missing_context": true});
    record_switch_call(home, SESSION_UNIQUE, &proof_args);
    let mut real_args = proof_args.clone();
    real_args.as_object_mut().unwrap().remove("dry_run");
    let run2 = home.run_mcp(&[tool_call(1202, "request_window_switch", real_args)]);
    let r166 = run2.tool(1202);
    assert!(r166.is_error, "{}", r166.text);
    assert!(r166.text.contains("无法从会话记录确认"), "{}", r166.text);

    // 167/168: project with no archive and no enabled marker can hand off directly
    let empty_meta = std::path::Path::new(&fx.empty_project).join(".lighthouse");
    assert!(!empty_meta.join("relay").exists());
    let global_args = json!({
        "session_id": SESSION_NOGATE,
        "handoff_prompt": "无标记项目真实交班",
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 完成后暂停",
        "work_line": "production",
        "handoff_intent": "continue",
        "allow_missing_context": true,
    });
    record_switch_call(home, SESSION_NOGATE, &global_args);
    let run3 = home.run_mcp(&[tool_call(1203, "request_window_switch", global_args)]);
    let r167 = run3.tool(1203);
    assert!(!r167.is_error, "{}", r167.text);
    let j = r167.json.unwrap();
    assert_eq!(
        j["goal"]["archive_path"],
        json!(default_archive(
            &fx.empty_project,
            &default_goal_id(SESSION_NOGATE)
        ))
    );
    assert_eq!(j["goal"]["project_root"], json!(fx.empty_project));
    assert!(
        empty_meta.join("relay").is_dir(),
        "relay dir created only on formal handoff"
    );

    // 172/173: disabled project refuses formal handoff and writes nothing
    let disabled_project = home.path().join("disabled-project");
    let disabled_nested = disabled_project.join("nested");
    std::fs::create_dir_all(disabled_project.join(".lighthouse")).unwrap();
    std::fs::create_dir_all(&disabled_nested).unwrap();
    std::fs::write(disabled_project.join(".lighthouse").join("disabled"), "").unwrap();
    let disabled_project_s = disabled_project.to_string_lossy().to_string();
    let disabled_nested_s = disabled_nested.to_string_lossy().to_string();
    mk_session_direct(home, "session_disabled", &disabled_nested_s, 60000);
    let now = now_ms();
    home.update_state(|s| {
        let mut entry = support::sess_entry(now);
        let obj = entry.as_object_mut().unwrap();
        obj.insert("cwd".into(), json!(disabled_nested_s));
        obj.insert("cwd_source".into(), json!("disk"));
        obj.insert("subagents".into(), json!({}));
        s["sessions"]["session_disabled"] = entry;
    });
    let disabled_args = json!({
        "session_id": "session_disabled",
        "handoff_prompt": "显式停用项目交班",
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 完成后暂停",
        "work_line": "production",
        "handoff_intent": "continue",
        "allow_missing_context": true,
    });
    record_switch_call(home, "session_disabled", &disabled_args);
    let handoffs_before = home.state().handoffs.len();
    let run4 = home.run_mcp(&[tool_call(1204, "request_window_switch", disabled_args)]);
    let r172 = run4.tool(1204);
    assert!(r172.is_error, "{}", r172.text);
    assert!(r172.text.contains("明确排除"), "{}", r172.text);
    assert_eq!(
        r172.text,
        "拒绝交班：当前目录被 .lighthouse/disabled 或 excluded_paths 明确排除。请先由用户解除排除；无档案、无 enabled 的普通项目不需要 init，可直接交班。"
    );
    assert!(!disabled_project.join(".lighthouse").join("relay").exists());
    assert!(!std::path::Path::new(&consume_path_in(&disabled_project_s)).exists());
    assert_eq!(home.state().handoffs.len(), handoffs_before);
    assert_eq!(
        home.state().sessions["session_disabled"].status.as_str(),
        "active"
    );
}

fn mk_session_direct(home: &support::TempHome, id: &str, cwd: &str, tokens: i64) {
    support::mk_session(home, id, cwd, Some(tokens));
}

#[test]
fn launch_api_and_cli_fail_closed() {
    // L07：launch=cli 不再在入口 fail-closed——无主会话调用凭据时在 assert_main_caller 拒绝
    // （零变更）；记录 tool.call 后 cli dry-run 成功，MCP 子进程 env LIGHTHOUSE_NO_CLIPBOARD=1
    // 使 clipboard_set=false（HOST-EXISTING-247 进程级验证）。正式 cli 开窗由 lh-core L07 测试
    // 以 FakeRunner 覆盖（避免测试真调 PowerShell）。launch=api 进入预检（dry-run 无实例时
    // 预检失败、零变更）。正式 api 路径由 lh-core 的 L06 测试覆盖。
    let fx = selftest_fixture("apicli");
    let home = &fx.home;
    let relay_dir = std::path::Path::new(&fx.project)
        .join(".lighthouse")
        .join("relay");
    let args_dry = json!({
        "session_id": SESSION_SELFTEST, "handoff_prompt": "api/cli 边界", "dry_run": true,
        "required_capabilities": "- Skill: test-skill", "user_directives": "- 完成后暂停",
        "work_line": "toolchain", "handoff_intent": "await_user",
    });
    let mut args_formal = args_dry.clone();
    args_formal.as_object_mut().unwrap().remove("dry_run");

    write_json(&home.config_path(), &json!({"launch": "cli"}));
    let before = std::fs::read(home.state_path()).unwrap();
    assert!(!relay_dir.exists());
    let run_cli = home.run_mcp(&[
        tool_call(1, "request_window_switch", args_dry.clone()),
        tool_call(2, "request_window_switch", args_formal.clone()),
        tool_call(
            3,
            "request_window_switch",
            json!({"session_id": SESSION_SELFTEST, "handoff_prompt": ""}),
        ),
    ]);
    let caller_proof_expected = "拒绝交班：已短暂等待 wire.jsonl 落盘，仍无法从会话记录确认本次调用来自主会话。请核对本窗口 session_id 并重试；若这是子代理调用，请停止——子代理不得交班/暂停/绑定灯塔目标。";
    for id in [1, 2] {
        let out = run_cli.tool(id);
        assert!(out.is_error, "cli id={id} {}", out.text);
        assert_eq!(out.text, caller_proof_expected);
    }
    let r3 = run_cli.tool(3);
    assert!(r3.is_error);
    assert_eq!(
        r3.text,
        "handoff_prompt 不能为空：请传入要在新窗口执行的完整交接提示词。"
    );
    assert_eq!(std::fs::read(home.state_path()).unwrap(), before);
    assert!(!relay_dir.exists());
    assert!(!std::path::Path::new(&consume_path_in(&fx.project)).exists());
    let state = home.state();
    assert!(state.handoffs.is_empty());
    assert_eq!(state.sessions[SESSION_SELFTEST].status.as_str(), "active");

    let view_before_dry = dry_run_view(home, SESSION_SELFTEST);
    record_switch_call(home, SESSION_SELFTEST, &args_dry);
    let run_cli_dry = home.run_mcp(&[tool_call(1, "request_window_switch", args_dry.clone())]);
    let dry_out = run_cli_dry.tool(1);
    assert!(!dry_out.is_error, "{}", dry_out.text);
    let dry_json = dry_out.json.clone().expect("cli dry-run json");
    assert_eq!(dry_json["ok"], json!(true));
    assert_eq!(dry_json["dry_run"], json!(true));
    assert_eq!(dry_json["mode"], json!("cli"));
    assert_eq!(dry_json["clipboard_set"], json!(false));
    assert_eq!(
        dry_json["preflight"],
        json!({"checked": true, "server": false})
    );
    assert_eq!(
        dry_json["next_steps"][1],
        json!("提示词未写入剪贴板；请使用 handoff_preview 或正式交接生成的文件。")
    );
    assert_eq!(dry_run_view(home, SESSION_SELFTEST), view_before_dry);
    assert!(
        dry_json["prompt_revision"]
            .as_str()
            .is_some_and(|s| s.starts_with("sha256:"))
    );
    assert!(!relay_dir.exists());
    assert!(!std::path::Path::new(&consume_path_in(&fx.project)).exists());

    write_json(&home.config_path(), &json!({"launch": "api"}));
    let before_api = std::fs::read(home.state_path()).unwrap();
    // The api path reaches the caller-proof check, so record the main-session tool.call.
    record_switch_call(home, SESSION_SELFTEST, &args_dry);
    let run_api = home.run_mcp(&[
        tool_call(1, "request_window_switch", args_dry),
        tool_call(
            2,
            "request_window_switch",
            json!({"session_id": SESSION_SELFTEST, "handoff_prompt": ""}),
        ),
    ]);
    let r1 = run_api.tool(1);
    assert!(r1.is_error, "{}", r1.text);
    assert_eq!(
        r1.text,
        "api 交班预检失败：未发现运行中的 Kimi Code 本地服务（无新鲜实例心跳）；api 模式已拒绝启动。 未进入交班预留，未改交班状态或目标绑定，未创建新会话。"
    );
    let r2 = run_api.tool(2);
    assert!(r2.is_error);
    assert_eq!(
        r2.text,
        "handoff_prompt 不能为空：请传入要在新窗口执行的完整交接提示词。"
    );
    assert_eq!(std::fs::read(home.state_path()).unwrap(), before_api);
    assert!(!relay_dir.exists());
    assert!(!std::path::Path::new(&consume_path_in(&fx.project)).exists());
    let state_after = home.state();
    assert!(state_after.handoffs.is_empty());
    assert_eq!(
        state_after.sessions[SESSION_SELFTEST].status.as_str(),
        "active"
    );

    // restore for good measure
    write_json(&home.config_path(), &json!({"launch": "none"}));
}

#[test]
fn get_monitor_state_shapes_slice_and_log_size() {
    let fx = selftest_fixture("monitor");
    let home = &fx.home;
    home.update_state(|s| {
        let mut handoffs = Vec::new();
        for i in 0..12 {
            handoffs.push(json!({
                "id": format!("h_dummy_{i}"),
                "from": SESSION_MEASURE,
                "to": null,
                "method": "none",
                "status": "launched",
                "at": 1_700_000_000_000_i64 + i,
            }));
        }
        s["handoffs"] = json!(handoffs);
    });
    let run = home.run_mcp(&[tool_call(1, "get_monitor_state", json!({}))]);
    assert_eq!(run.status, 0, "stderr={}", run.stderr);
    let out = run.tool(1);
    assert!(!out.is_error, "{}", out.text);
    let j = out.json.clone().unwrap();
    assert_eq!(
        keys_of(&j),
        sorted_keys(&[
            "server_version",
            "current_session",
            "active_sessions",
            "stale_active_sessions",
            "threshold",
            "launch",
            "enforce",
            "reminder_step_pct",
            "model_limit",
            "relay_require_context",
            "model_limit_note",
            "sessions",
            "goals",
            "handoffs",
            "state_file",
            "log_file",
            "log_size",
            "state_version",
        ])
    );
    assert_eq!(j["server_version"], json!("3.0"));
    let cur = &j["current_session"];
    assert_eq!(
        keys_of(cur),
        sorted_keys(&["id", "cwd", "status", "last_seen"])
    );
    assert_eq!(cur["id"], json!(SESSION_SELFTEST));
    assert_eq!(cur["cwd"], json!(fx.project));
    assert_eq!(cur["status"], json!("active"));
    assert!(cur["last_seen"].is_number());
    let active = j["active_sessions"].as_array().unwrap();
    assert_eq!(active.len(), 6);
    for a in active {
        assert_eq!(
            keys_of(a),
            sorted_keys(&[
                "id",
                "cwd",
                "cwd_source",
                "alerts",
                "skip_until",
                "last_seen"
            ])
        );
        assert_eq!(a["skip_until"], json!(0));
        assert!(a["alerts"].is_object());
    }
    assert_eq!(j["stale_active_sessions"], json!(0));
    assert_eq!(j["threshold"], json!(0.5));
    assert_eq!(j["launch"], json!("none"));
    assert_eq!(j["enforce"], json!("once"));
    assert_eq!(j["reminder_step_pct"], json!(5));
    assert_eq!(j["model_limit"], json!(null));
    assert_eq!(j["relay_require_context"], json!(true));
    assert_eq!(
        j["model_limit_note"],
        json!(
            "model_limit=null 时按会话 wire 的 modelAlias 从 config.toml 解析；解析不到会标记 limit unknown 并且不按百分比告警（不会猜）。"
        )
    );
    let sessions = j["sessions"].as_object().unwrap();
    assert_eq!(sessions.len(), 6);
    for (_, s) in sessions {
        assert_eq!(
            keys_of(s),
            sorted_keys(&[
                "cwd",
                "cwd_source",
                "status",
                "goal_id",
                "goal_title",
                "activation_status",
                "handoff_id",
                "alerts",
                "skip_until",
                "last_seen",
                "subagents",
                "subagents_running",
                "measure",
            ])
        );
        assert_eq!(s["measure"], json!(null));
        assert_eq!(s["subagents"], json!({}));
        assert_eq!(s["subagents_running"], json!([]));
    }
    assert_eq!(
        sessions[SESSION_SELFTEST]["goal_id"],
        json!(default_goal_id(SESSION_SELFTEST))
    );
    assert_eq!(
        sessions[SESSION_HOOK]["goal_id"],
        json!(default_goal_id(SESSION_HOOK))
    );
    assert_eq!(sessions[SESSION_HOOK]["status"], json!("active"));
    let goals = j["goals"].as_array().unwrap();
    assert_eq!(goals.len(), 1);
    assert_eq!(
        keys_of(&goals[0]),
        sorted_keys(&[
            "id",
            "title",
            "objective",
            "project_root",
            "archive_path",
            "last_session_id",
            "status",
            "updated_at",
        ])
    );
    let handoffs = j["handoffs"].as_array().unwrap();
    assert_eq!(handoffs.len(), 10, "slice(-10)");
    assert_eq!(handoffs[0]["id"], json!("h_dummy_2"));
    assert_eq!(handoffs[9]["id"], json!("h_dummy_11"));
    let paths = home.paths();
    assert_eq!(
        j["state_file"],
        json!(lh_core::normalize_node_path(
            &paths.state_file.to_string_lossy()
        ))
    );
    assert_eq!(
        j["log_file"],
        json!(lh_core::normalize_node_path(
            &paths.log_file.to_string_lossy()
        ))
    );
    assert!(j["log_size"].is_number());
    // The fixture's raw state file declares version 1; load_state keeps the file's numeric
    // version (L09 v4 migration only happens on write).
    assert_eq!(j["state_version"], json!(1));
}

#[test]
fn get_monitor_state_omits_undefined_keys() {
    let home = support::TempHome::new("monitor2");
    home.write_config(&json!({"launch": "none"}));
    home.write_state_json(&json!({
        "version": 3,
        "current": "s1",
        "sessions": {"s1": {"status": "active"}},
        "goals": {},
        "handoffs": []
    }));
    let run = home.run_mcp(&[tool_call(1, "get_monitor_state", json!({}))]);
    let out = run.tool(1);
    assert!(!out.is_error, "{}", out.text);
    let j = out.json.unwrap();
    assert_eq!(
        j["current_session"],
        json!({"id": "s1", "status": "active"})
    );
    let sess = &j["sessions"]["s1"];
    assert!(
        sess.as_object().unwrap().get("last_seen").is_none(),
        "undefined omitted: {sess}"
    );
    assert_eq!(sess["cwd"], json!(null));
    assert_eq!(sess["cwd_source"], json!(null));
    assert_eq!(sess["goal_id"], json!("goal_s1"));
    assert_eq!(
        j["active_sessions"],
        json!([]),
        "no last_seen means not live"
    );
    assert_eq!(j["stale_active_sessions"], json!(1));
}
