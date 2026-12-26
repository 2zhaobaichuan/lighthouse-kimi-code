mod support;

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Instant;

use serde_json::{Value, json};
use support::{
    MCP_BIN, SESSION_SELFTEST, SESSION_TWO, SESSION_UNIQUE, TempHome, add_registered_session,
    archive_text, default_archive, default_goal_id, mk_session, now_ms, record_adopt_call,
    record_defer_call, record_switch_call, selftest_fixture, tool_call, write_text,
};

#[test]
fn f3_missing_required_arguments() {
    let fx = selftest_fixture("f3");
    let home = &fx.home;
    let run = home.run_mcp(&[
        tool_call(1, "request_window_switch", json!({})),
        tool_call(
            2,
            "request_window_switch",
            json!({"handoff_prompt": "继续"}),
        ),
        tool_call(3, "adopt_handoff", json!({"session_id": SESSION_SELFTEST})),
        tool_call(4, "defer_handoff", json!({})),
        tool_call(
            5,
            "get_context_status",
            json!({"session_id": "session_missing"}),
        ),
        tool_call(6, "get_relay_context", json!({"goal_id": "nope"})),
    ]);
    assert_eq!(run.status, 0, "stderr={}", run.stderr);
    let check = |id: i64, needle: &str| {
        let out = run.tool(id);
        assert!(out.is_error, "id={id} {}", out.text);
        assert!(
            out.text.contains(needle),
            "id={id} missing {needle}: {}",
            out.text
        );
        out.text
    };
    assert_eq!(
        check(1, "handoff_prompt 不能为空"),
        "handoff_prompt 不能为空：请传入要在新窗口执行的完整交接提示词。"
    );
    assert!(check(2, "必须传 session_id").starts_with("必须传 session_id（本窗口会话ID）。"));
    assert_eq!(
        check(3, "人工接力绑定必须传 handoff_id"),
        "人工接力绑定必须传 handoff_id；不要凭目标名或时间猜交接身份。"
    );
    assert!(check(4, "必须传 session_id").starts_with("必须传 session_id（本窗口会话ID）。"));
    assert!(check(5, "不存在").contains("不存在或已被裁剪"));
    assert_eq!(
        check(6, "不存在"),
        "目标 nope 不存在。请用 get_monitor_state 核对目标清单，不要猜测 goal_id。"
    );
}

#[test]
fn f4_multi_window_ambiguity_surfaces() {
    let fx = selftest_fixture("f4");
    let home = &fx.home;
    let run = home.run_mcp(&[
        tool_call(1, "get_context_status", json!({})),
        tool_call(2, "get_relay_context", json!({"cwd": fx.project})),
        tool_call(
            3,
            "request_window_switch",
            json!({"handoff_prompt": "继续"}),
        ),
    ]);
    let r1 = run.tool(1);
    assert!(!r1.is_error, "{}", r1.text);
    let j = r1.json.unwrap();
    assert_eq!(j["ambiguous"], json!(true));
    assert!(j["candidates"].as_array().unwrap().len() >= 2);
    assert_eq!(j["session_id"], json!(null));
    assert_eq!(j["status"], json!("ambiguous"));
    assert_eq!(j["measured"], json!(null));
    let r2 = run.tool(2);
    assert!(r2.is_error);
    assert!(r2.text.contains("无法安全判断"), "{}", r2.text);
    assert!(r2.text.contains("不会仅凭 cwd"), "{}", r2.text);
    let r3 = run.tool(3);
    assert!(r3.is_error);
    assert!(r3.text.contains("必须传 session_id"), "{}", r3.text);
}

#[test]
fn f5_four_concurrent_tool_calls_and_ping_not_blocked() {
    let fx = selftest_fixture("f5");
    let home = &fx.home;
    let defer_args = json!({"session_id": SESSION_TWO, "minutes": 5, "reason": "selftest"});
    record_defer_call(home, SESSION_TWO, &defer_args);
    let run = home.run_mcp(&[
        tool_call(
            1,
            "get_context_status",
            json!({"session_id": SESSION_SELFTEST}),
        ),
        tool_call(2, "get_monitor_state", json!({})),
        tool_call(
            3,
            "get_relay_context",
            json!({"session_id": SESSION_SELFTEST}),
        ),
        tool_call(4, "defer_handoff", defer_args),
    ]);
    assert_eq!(run.status, 0, "stderr={}", run.stderr);
    assert_eq!(run.lines.len(), 4, "four responses: {:?}", run.lines);
    for line in &run.lines {
        let v: Value = serde_json::from_str(line).expect("each line valid JSON");
        assert_eq!(v["jsonrpc"], json!("2.0"));
    }
    let r1 = run.tool(1);
    let r2 = run.tool(2);
    let r3 = run.tool(3);
    let r4 = run.tool(4);
    assert!(!r1.is_error, "{}", r1.text);
    assert_eq!(r1.json.unwrap()["status"], json!("unhealthy"));
    assert!(!r2.is_error, "{}", r2.text);
    assert_eq!(r2.json.unwrap()["server_version"], json!("3.0"));
    assert!(!r3.is_error, "{}", r3.text);
    assert!(
        r3.json.unwrap()["sections"]["capabilities"]
            .as_str()
            .unwrap()
            .contains("test-skill")
    );
    assert!(!r4.is_error, "{}", r4.text);
    assert_eq!(r4.json.unwrap()["minutes"], json!(5));

    // slow request (R7: Pre provenance recorded with tool_call_id not yet flushed to wire ->
    // !view.all_resolved -> full ~1.05s retry wait) must not delay ping.
    let slow_args =
        json!({"session_id": SESSION_UNIQUE, "handoff_prompt": "慢请求", "dry_run": true});
    support::caller_fixture::record_pre_only(
        &home.paths(),
        SESSION_UNIQUE,
        &support::caller_fixture::default_cwd_for_home(home.path()),
        "request_window_switch",
        &slow_args,
        now_ms(),
    );
    let slow = tool_call(101, "request_window_switch", slow_args);
    let ping = json!({"jsonrpc": "2.0", "id": 102, "method": "ping"});
    let mut child = Command::new(MCP_BIN)
        .env("KIMI_CODE_HOME", home.path())
        .env("LIGHTHOUSE_NO_CLIPBOARD", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn mcp");
    let stdout = child.stdout.take().expect("stdout");
    let (tx, rx) = mpsc::channel::<(u128, String)>();
    let reader = std::thread::spawn(move || {
        let rdr = BufReader::new(stdout);
        for line in rdr.lines() {
            match line {
                Ok(line) => {
                    let _ = tx.send((0, line));
                }
                Err(_) => break,
            }
        }
    });
    let started = Instant::now();
    {
        let mut stdin = child.stdin.take().expect("stdin");
        let payload = format!(
            "{}\n{}\n",
            serde_json::to_string(&slow).unwrap(),
            serde_json::to_string(&ping).unwrap()
        );
        stdin.write_all(payload.as_bytes()).expect("write requests");
        stdin.flush().expect("flush");
    }
    let mut events: Vec<(u128, Value)> = Vec::new();
    while let Ok((_, line)) = rx.recv() {
        events.push((
            started.elapsed().as_millis(),
            serde_json::from_str(&line).expect("json line"),
        ));
    }
    reader.join().expect("reader thread");
    let status = child.wait().expect("wait");
    assert_eq!(status.code(), Some(0));
    assert_eq!(events.len(), 2, "{events:?}");
    let ping_pos = events
        .iter()
        .position(|(_, v)| v.get("id").and_then(Value::as_i64) == Some(102))
        .expect("ping response");
    let slow_pos = events
        .iter()
        .position(|(_, v)| v.get("id").and_then(Value::as_i64) == Some(101))
        .expect("slow response");
    let (ping_ms, ping_resp) = &events[ping_pos];
    let (slow_ms, slow_resp) = &events[slow_pos];
    eprintln!(
        "F5 ping_ms={ping_ms} slow_ms={slow_ms} ping_before_slow={}",
        ping_pos < slow_pos
    );
    assert!(
        ping_pos < slow_pos,
        "ping must arrive before the slow response: {events:?}"
    );
    assert!(*ping_ms < 500, "ping took {ping_ms}ms");
    assert!(
        *slow_ms >= 1000,
        "slow request should hit the retry delays, took {slow_ms}ms"
    );
    assert_eq!(ping_resp["result"], json!({}));
    assert_eq!(slow_resp.pointer("/result/isError"), Some(&json!(true)));
    assert!(
        slow_resp
            .pointer("/result/content/0/text")
            .and_then(Value::as_str)
            .unwrap()
            .contains("来源不明")
    );
}

#[test]
fn f7_stdin_eof_with_inflight_request_flushes_complete_response() {
    let fx = selftest_fixture("f7");
    let home = &fx.home;
    let slow_args =
        json!({"session_id": SESSION_UNIQUE, "handoff_prompt": "EOF 在途", "dry_run": true});
    support::caller_fixture::record_pre_only(
        &home.paths(),
        SESSION_UNIQUE,
        &support::caller_fixture::default_cwd_for_home(home.path()),
        "request_window_switch",
        &slow_args,
        now_ms(),
    );
    let slow = tool_call(55, "request_window_switch", slow_args);
    let mut input = serde_json::to_string(&slow).unwrap();
    input.push('\n');
    let run = home.run_raw(input.as_bytes(), &[]);
    eprintln!(
        "F7 elapsed_ms={} status={} lines={}",
        run.elapsed_ms,
        run.status,
        run.lines.len()
    );
    assert_eq!(run.status, 0);
    assert!(run.stdout.ends_with('\n'), "stdout must end with a newline");
    assert_eq!(run.lines.len(), 1, "stdout={}", run.stdout);
    let resp: Value = serde_json::from_str(&run.lines[0]).expect("complete JSON line");
    assert_eq!(resp["id"], json!(55));
    assert_eq!(resp.pointer("/result/isError"), Some(&json!(true)));
    let text = resp
        .pointer("/result/content/0/text")
        .and_then(Value::as_str)
        .unwrap();
    assert!(text.contains("来源不明"), "{text}");
    assert!(
        run.elapsed_ms >= 1000,
        "slow retry wait expected, elapsed={}ms",
        run.elapsed_ms
    );
    assert!(
        run.elapsed_ms <= 2600,
        "2s drain cap plus margin, elapsed={}ms",
        run.elapsed_ms
    );
}

#[test]
fn f8_stdout_stays_protocol_pure_while_logs_go_to_monitor_log() {
    let fx = selftest_fixture("f8");
    let home = &fx.home;
    let dry_args = json!({
        "session_id": SESSION_SELFTEST,
        "handoff_prompt": "dry 日志",
        "work_line": "toolchain",
        "handoff_intent": "await_user",
        "changed_scope": "范围",
        "next_action": "动作",
        "do_not": ["禁止项"],
        "dry_run": true,
    });
    let formal_args = json!({
        "session_id": SESSION_SELFTEST,
        "handoff_prompt": "正式交班（F8）",
        "work_line": "toolchain",
        "handoff_intent": "await_user",
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 完成后暂停",
    });
    let defer_args = json!({"session_id": SESSION_TWO, "minutes": 5, "reason": "selftest"});
    record_switch_call(home, SESSION_SELFTEST, &dry_args);
    record_switch_call(home, SESSION_SELFTEST, &formal_args);
    record_defer_call(home, SESSION_TWO, &defer_args);
    let run = home.run_mcp(&[
        tool_call(1, "request_window_switch", dry_args),
        tool_call(2, "request_window_switch", formal_args),
        tool_call(3, "defer_handoff", defer_args),
    ]);
    assert_eq!(run.status, 0, "stderr={}", run.stderr);
    assert!(run.stderr.is_empty(), "stderr={}", run.stderr);
    for line in &run.lines {
        let v: Value = serde_json::from_str(line).expect("stdout line must be JSON-RPC");
        assert_eq!(v["jsonrpc"], json!("2.0"));
        assert!(v.get("id").is_some());
        for forbidden in ["window switch", "defer_handoff", "adopt_handoff", "[20"] {
            assert!(
                !line.contains(forbidden),
                "stdout polluted with `{forbidden}`: {line}"
            );
        }
    }
    let r1 = run.tool(1);
    let r2 = run.tool(2);
    let r3 = run.tool(3);
    assert!(!r1.is_error, "{}", r1.text);
    assert_eq!(r1.json.unwrap()["dry_run"], json!(true));
    assert!(!r2.is_error, "{}", r2.text);
    let formal_handoff_id = r2.json.unwrap()["handoff_id"].as_str().unwrap().to_string();
    assert!(!r3.is_error, "{}", r3.text);

    // adopt_handoff on the freshly launched handoff (also writes a log line)
    let adopt_target = "session_f8_adopt";
    mk_session(home, adopt_target, &fx.project, Some(1000));
    add_registered_session(home, adopt_target, &fx.project);
    let adopt_args = json!({
        "session_id": adopt_target,
        "handoff_id": formal_handoff_id,
        "goal_id": default_goal_id(SESSION_SELFTEST),
    });
    record_adopt_call(home, adopt_target, &adopt_args);
    let run2 = home.run_mcp(&[tool_call(4, "adopt_handoff", adopt_args)]);
    assert_eq!(run2.status, 0, "stderr={}", run2.stderr);
    assert!(run2.stderr.is_empty());
    for line in &run2.lines {
        let v: Value = serde_json::from_str(line).expect("stdout line must be JSON-RPC");
        assert_eq!(v["jsonrpc"], json!("2.0"));
        assert!(!line.contains("adopt_handoff:"));
    }
    let r4 = run2.tool(4);
    assert!(!r4.is_error, "{}", r4.text);
    let j4 = r4.json.unwrap();
    assert_eq!(j4["record_updated"], json!(true));
    assert_eq!(j4["warnings"], json!([]));
    assert_eq!(j4["goal"]["id"], json!(default_goal_id(SESSION_SELFTEST)));

    let log_text = std::fs::read_to_string(home.path().join("lighthouse").join("monitor.log"))
        .expect("monitor.log");
    let expected_dry = format!(
        "window switch: dry-run from= {SESSION_SELFTEST} mode= none cwd= {} caps= true dirs= true clipboard= false",
        fx.project
    );
    let expected_formal = format!(
        "window switch: none from= {SESSION_SELFTEST} to= (manual) cwd= {} caps= true dirs= true warnings= 1",
        fx.project
    );
    let expected_defer = format!("defer_handoff: {SESSION_TWO} minutes= 5 reason= selftest");
    let expected_adopt = format!(
        "adopt_handoff: {formal_handoff_id} target= {adopt_target} goal= {} record_updated= true",
        default_goal_id(SESSION_SELFTEST)
    );
    for needle in [
        expected_dry,
        expected_formal,
        expected_defer,
        expected_adopt,
    ] {
        assert!(
            log_text.contains(&needle),
            "monitor.log missing `{needle}`:\n{log_text}"
        );
    }
}

#[test]
fn f9_same_cwd_different_goal_and_adopt_race() {
    let home = TempHome::new("f9");
    home.write_config(&json!({"launch": "none"}));
    write_text(&home.path().join("config.toml"), support::CONFIG_TOML);
    let project_dir = home.path().join("project");
    std::fs::create_dir_all(project_dir.join(".lighthouse")).unwrap();
    write_text(&project_dir.join(".lighthouse").join("enabled"), "");
    let project = project_dir.to_string_lossy().to_string();
    let unique_dir = home.path().join("unique-project");
    std::fs::create_dir_all(&unique_dir).unwrap();
    let unique_project = unique_dir.to_string_lossy().to_string();
    let session_a = "session_f9_a";
    let session_b = "session_f9_b";
    let session_u = "session_f9_unique";
    mk_session(&home, session_a, &project, Some(1000));
    mk_session(&home, session_b, &project, Some(1000));
    mk_session(&home, session_u, &unique_project, Some(1000));
    add_registered_session(&home, session_a, &project);
    add_registered_session(&home, session_b, &project);
    add_registered_session(&home, session_u, &unique_project);
    let archive_a = default_archive(&project, &default_goal_id(session_a));
    let archive_b = default_archive(&project, &default_goal_id(session_b));
    write_text(std::path::Path::new(&archive_a), &archive_text("目标甲"));
    write_text(std::path::Path::new(&archive_b), &archive_text("目标乙"));

    let run = home.run_mcp(&[
        tool_call(1, "get_context_status", json!({"cwd": project})),
        tool_call(2, "get_context_status", json!({"cwd": unique_project})),
        tool_call(3, "get_relay_context", json!({"session_id": session_a})),
        tool_call(4, "get_relay_context", json!({"session_id": session_b})),
        tool_call(5, "get_relay_context", json!({"cwd": project})),
    ]);
    let ambiguous = run.tool(1);
    assert!(!ambiguous.is_error, "{}", ambiguous.text);
    let aj = ambiguous.json.unwrap();
    assert_eq!(aj["ambiguous"], json!(true));
    assert_eq!(aj["session_id"], json!(null));
    assert_eq!(aj["status"], json!("ambiguous"));
    let unique = run.tool(2);
    assert!(!unique.is_error, "{}", unique.text);
    let uj = unique.json.unwrap();
    assert_eq!(uj["session_id"], json!(session_u));
    assert_eq!(uj["ambiguous"], json!(false));
    let ra = run.tool(3);
    let rb = run.tool(4);
    let raj = ra.json.as_ref().unwrap();
    let rbj = rb.json.as_ref().unwrap();
    assert_eq!(raj["archive_path"], json!(archive_a));
    assert!(
        raj["sections"]["user_directives"]
            .as_str()
            .unwrap()
            .contains("目标甲")
    );
    assert_eq!(rbj["archive_path"], json!(archive_b));
    assert!(
        rbj["sections"]["user_directives"]
            .as_str()
            .unwrap()
            .contains("目标乙")
    );
    let guessed = run.tool(5);
    assert!(guessed.is_error);
    assert!(guessed.text.contains("无法安全判断"));
    assert!(guessed.text.contains("不会仅凭 cwd"));

    // concurrent adopt_handoff contention: exactly one winner
    let race_target = "session_f9_adopt_target";
    mk_session(&home, race_target, &project, Some(1000));
    add_registered_session(&home, race_target, &project);
    let ids = ["h_f9_race_1", "h_f9_race_2"];
    let now = now_ms();
    home.update_state(|s| {
        for (index, id) in ids.iter().enumerate() {
            let goal_id = format!("goal_f9_race_{}", index + 1);
            s["handoffs"].as_array_mut().unwrap().push(json!({
                "id": id,
                "from": session_a,
                "to": null,
                "cwd": project,
                "project_root": project,
                "goal_id": goal_id,
                "goal_title": format!("F9 并发目标{}", index + 1),
                "goal_objective": "验证并发绑定",
                "goal_archive": default_archive(&project, &goal_id),
                "at": now,
                "method": "api",
                "status": "failed",
                "launch_outcome": "not_created",
            }));
        }
    });
    let args: Vec<Value> = ids
        .iter()
        .map(|id| json!({"session_id": race_target, "handoff_id": id}))
        .collect();
    for a in &args {
        record_adopt_call(&home, race_target, a);
    }
    let results = std::thread::scope(|scope| {
        let h1 = scope.spawn(|| home.run_mcp(&[tool_call(1, "adopt_handoff", args[0].clone())]));
        let h2 = scope.spawn(|| home.run_mcp(&[tool_call(2, "adopt_handoff", args[1].clone())]));
        let r1 = h1.join().expect("thread 1").tool(1);
        let r2 = h2.join().expect("thread 2").tool(2);
        vec![r1, r2]
    });
    assert_eq!(
        results.iter().filter(|r| !r.is_error).count(),
        1,
        "{:?}",
        results
    );
    assert_eq!(
        results.iter().filter(|r| r.is_error).count(),
        1,
        "{:?}",
        results
    );
    let state = home.state();
    assert_eq!(
        state
            .handoffs
            .iter()
            .filter(|h| h.get("to") == Some(&json!(race_target)))
            .count(),
        1
    );
}
