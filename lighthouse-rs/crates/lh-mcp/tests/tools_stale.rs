mod support;

use serde_json::json;
use support::{TempHome, add_registered_session, now_ms, tool_call, write_text};

const STALE_SESSION: &str = "session_stale_measure";

#[test]
fn t12_stale_status_surface_and_recovery() {
    let home = TempHome::new("t12");
    home.write_config(&json!({"launch": "none"}));
    write_text(&home.path().join("config.toml"), support::CONFIG_TOML);
    let project_dir = home.path().join("project");
    std::fs::create_dir_all(&project_dir).unwrap();
    let project = project_dir.to_string_lossy().to_string();
    let old = now_ms() - 300_000 - 60_000;
    let main_dir = home
        .path()
        .join("sessions")
        .join("wd_test")
        .join(STALE_SESSION)
        .join("agents")
        .join("main");
    std::fs::create_dir_all(&main_dir).unwrap();
    write_text(
        &home
            .path()
            .join("sessions")
            .join("wd_test")
            .join(STALE_SESSION)
            .join("state.json"),
        &json!({"id": STALE_SESSION, "cwd": project, "createdAt": old, "updatedAt": old})
            .to_string(),
    );
    let wire = main_dir.join("wire.jsonl");
    let wire_text = format!(
        "{}\n{}\n",
        json!({"type": "llm.request", "modelAlias": "test/model"}),
        json!({"type": "token_counting.measured", "tokens": 10000, "time": old})
    );
    write_text(&wire, &wire_text);
    add_registered_session(&home, STALE_SESSION, &project);

    let run_a = home.run_mcp(&[tool_call(
        1,
        "get_context_status",
        json!({"session_id": STALE_SESSION}),
    )]);
    let out_a = run_a.tool(1);
    assert!(!out_a.is_error, "{}", out_a.text);
    let ja = out_a.json.clone().unwrap();
    assert_ne!(
        ja["healthy"],
        json!(true),
        "stale measurement must not be healthy"
    );
    assert_eq!(ja["healthy"], json!(null));
    let status = ja["status"].as_str().unwrap();
    assert!(status.starts_with("stale"), "status={status}");
    assert_eq!(status, "stale");
    let hint = ja["hint"].as_str().unwrap();
    assert!(!hint.contains("上下文健康"), "hint={hint}");
    assert!(hint.contains("测量已过期"), "hint={hint}");
    assert!(hint.contains("tokens=10000"), "hint={hint}");
    assert!(hint.contains("约 10%"), "hint={hint}");
    assert!(hint.contains("时限 300s"), "hint={hint}");
    assert!(hint.contains("当前没有检测到新的 LLM 推进"), "hint={hint}");
    let measurement = &ja["measurement"];
    assert!(measurement["age_ms"].is_number());
    assert!(measurement["age_ms"].as_f64().unwrap() >= 360_000.0);
    assert_eq!(measurement["source"], json!("measured"));
    assert!(
        measurement["reason"]
            .as_str()
            .unwrap()
            .contains("新事件 measured")
    );
    assert_eq!(measurement["fresh"], json!(false));
    assert_eq!(measurement["session_busy"], json!(false));
    assert_eq!(ja["measured"]["pct"], json!(10));
    assert_eq!(ja["measured"]["tokens"], json!(10000));
    assert_eq!(ja["measured"]["fresh"], json!(false));

    // (b) non-measure progress events, then (c) a fresh token_counting.turn_recorded event.
    let now = now_ms();
    let mut text = std::fs::read_to_string(&wire).unwrap();
    text.push_str(
        &json!({"type": "turn.prompt", "agentId": "main", "turnId": 1, "time": now}).to_string(),
    );
    text.push('\n');
    text.push_str(
        &json!({"type": "context.append_loop_event", "agentId": "main", "time": now}).to_string(),
    );
    text.push('\n');
    write_text(&wire, &text);
    let run_b = home.run_mcp(&[tool_call(
        1,
        "get_context_status",
        json!({"session_id": STALE_SESSION}),
    )]);
    let jb = run_b.tool(1).json.clone().expect("json");
    assert_ne!(jb["healthy"], json!(true));
    assert_eq!(jb["measurement"]["cache_hit"], json!(true));
    assert!(jb["measurement"]["miss_reason"].is_string());
    assert_eq!(jb["measured"]["from_cache"], json!(true));
    assert_eq!(jb["measured"]["fresh"], json!(false));

    let mut text = std::fs::read_to_string(&wire).unwrap();
    text.push_str(
        &json!({"type": "token_counting.turn_recorded", "agentId": "main", "turnId": 1, "tokens": 40000, "time": now_ms()}).to_string(),
    );
    text.push('\n');
    write_text(&wire, &text);
    let run_c = home.run_mcp(&[tool_call(
        1,
        "get_context_status",
        json!({"session_id": STALE_SESSION}),
    )]);
    let out_c = run_c.tool(1);
    assert!(!out_c.is_error, "{}", out_c.text);
    let jc = out_c.json.clone().unwrap();
    assert_eq!(jc["status"], json!("healthy"));
    assert_eq!(jc["healthy"], json!(true));
    assert_eq!(jc["measured"]["tokens"], json!(40000));
    assert_eq!(jc["measured"]["pct"], json!(40));
    assert_eq!(jc["measured"]["source"], json!("turn_recorded"));
    assert_eq!(jc["measurement"]["source"], json!("turn_recorded"));
    assert_eq!(jc["measurement"]["fresh"], json!(true));
    assert!(
        jc["hint"]
            .as_str()
            .unwrap()
            .contains("上下文健康（测量来源 turn_recorded")
    );
}
