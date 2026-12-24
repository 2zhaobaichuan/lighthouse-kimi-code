//! F2 cross-window prompt isolation at hook entry: non-main Stop & UPS early exit (B0-6).

mod support;

use std::fs;

use serde_json::json;
use support::{
    agent_wire_path, basic_home, main_wire_path, mk_session, now_ms, project_dir, write_text,
};

fn ups_payload(sid: &str, text: &str) -> serde_json::Value {
    json!({
        "session_id": sid,
        "hook_event_name": "UserPromptSubmit",
        "prompt": [{"type": "text", "text": text}],
        "is_steer": false,
    })
}

#[test]
fn non_main_stop_with_agent_transcript_is_ignored_without_touching_state() {
    let home = basic_home("nm-stop");
    let project = project_dir(&home);
    let sid = "session_nm_stop_39";
    mk_session(&home, sid, &project, Some(60000));
    let paths = home.paths();

    // Establish normal main state first so state.json exists with real fields.
    let up = lh_hook::run_hook(
        "user-prompt-submit",
        &ups_payload(sid, "主窗提问"),
        &paths,
        now_ms(),
    );
    assert_eq!(
        up.exit_code, 0,
        "main UPS precondition failed: {}",
        up.stderr
    );
    let state_path = home.state_path();
    assert!(state_path.is_file(), "main UPS must persist state.json");
    let before = fs::read(&state_path).unwrap();

    let now = now_ms();
    let agent_wire = agent_wire_path(&home, sid, "agent-39");
    write_text(
        &agent_wire,
        &format!(
            "{}\n{}\n",
            json!({"type":"turn.prompt","agentId":"agent-39","time":now-500}),
            json!({"type":"turn.ended","agentId":"agent-39","reason":"completed","time":now-100})
        ),
    );
    let payload = json!({
        "session_id": sid,
        "hook_event_name": "Stop",
        "transcript_path": agent_wire.to_string_lossy(),
        "turn_id": 0,
        "stop_hook_active": false,
    });
    let out = lh_hook::run_hook("stop", &payload, &paths, now_ms());
    assert_eq!(
        out.exit_code, 0,
        "non-main stop must exit 0, stderr={}",
        out.stderr
    );
    assert!(
        out.stdout.is_empty() && out.stderr.is_empty(),
        "non-main stop stdout/stderr must be empty"
    );
    let after = fs::read(&state_path).unwrap();
    assert_eq!(
        after, before,
        "non-main stop must not modify state.json bytes"
    );
}

#[test]
fn non_main_ups_after_fresh_config_update_is_ignored_and_creates_no_state() {
    let home = basic_home("nm-ups-fresh");
    let project = project_dir(&home);
    let sid = "session_nm_ups_9";
    mk_session(&home, sid, &project, Some(60000));
    let paths = home.paths();

    let t = now_ms();
    let agent_wire = agent_wire_path(&home, sid, "agent-9");
    write_text(
        &agent_wire,
        &format!(
            "{}\n",
            json!({"type":"config.update","agentId":"agent-9","thinkingEffort":"max","time":t})
        ),
    );

    let out = lh_hook::run_hook(
        "user-prompt-submit",
        &ups_payload(sid, "侧边窗测试提问"),
        &paths,
        now_ms(),
    );
    assert_eq!(
        out.exit_code, 0,
        "non-main ups exit={} stderr={}",
        out.exit_code, out.stderr
    );
    assert!(
        out.stdout.is_empty() && out.stderr.is_empty(),
        "non-main ups stdout={}",
        out.stdout
    );
    assert!(
        !home.state_path().exists(),
        "non-main ups must not create state.json"
    );
}

#[test]
fn main_first_ups_still_announces_and_writes_id_announced() {
    let home = basic_home("main-ups-ok");
    let project = project_dir(&home);
    let sid = "session_main_ups_ok";
    mk_session(&home, sid, &project, Some(60000));
    let paths = home.paths();

    let out = lh_hook::run_hook(
        "user-prompt-submit",
        &ups_payload(sid, "主窗首轮"),
        &paths,
        now_ms(),
    );
    assert_eq!(out.exit_code, 0);
    assert!(out.stderr.is_empty(), "stderr={}", out.stderr);
    assert!(
        out.stdout.contains("【灯塔自动生效】"),
        "main activation missing: {}",
        out.stdout
    );
    assert!(home.state_path().is_file());
    let st = lh_core::load_state(&paths).unwrap();
    let sess = st.sessions.get(sid).unwrap();
    assert_eq!(sess.get_extra("id_announced"), Some(&json!(true)));
}

#[test]
fn main_stop_with_main_transcript_still_blocks_over_threshold() {
    let home = basic_home("main-stop-ok");
    let project = project_dir(&home);
    let sid = "session_main_stop_ok";
    mk_session(&home, sid, &project, Some(60000));
    let paths = home.paths();

    let up = lh_hook::run_hook(
        "user-prompt-submit",
        &ups_payload(sid, "主窗提问"),
        &paths,
        now_ms(),
    );
    assert_eq!(up.exit_code, 0);
    let main_wire = main_wire_path(&home, sid);
    assert!(main_wire.is_file());
    let payload = json!({
        "session_id": sid,
        "hook_event_name": "Stop",
        "transcript_path": main_wire.to_string_lossy(),
        "turn_id": 0,
        "stop_hook_active": false,
    });
    let out = lh_hook::run_hook("stop", &payload, &paths, now_ms());
    assert_eq!(
        out.exit_code, 2,
        "main over-threshold stop must block: stderr={}",
        out.stderr
    );
    assert!(
        out.stdout.is_empty(),
        "main stop block stdout must be empty"
    );
    assert!(
        out.stderr.contains("【必须换窗"),
        "main stop block message missing: {}",
        out.stderr
    );
}

#[test]
fn non_main_ups_with_existing_state_leaves_bytes_and_alerts_untouched() {
    let home = basic_home("nm-ups-state");
    let project = project_dir(&home);
    let sid = "session_nm_ups_state";
    mk_session(&home, sid, &project, Some(60000));
    let paths = home.paths();

    let up = lh_hook::run_hook(
        "user-prompt-submit",
        &ups_payload(sid, "主窗先说话"),
        &paths,
        now_ms(),
    );
    assert_eq!(up.exit_code, 0);
    let state_path = home.state_path();
    let before = fs::read(&state_path).unwrap();
    assert!(!before.is_empty());

    let t = now_ms();
    let agent_wire = agent_wire_path(&home, sid, "agent-12");
    write_text(
        &agent_wire,
        &format!(
            "{}\n",
            json!({"type":"config.update","agentId":"agent-12","thinkingEffort":"max","time":t})
        ),
    );
    let out = lh_hook::run_hook(
        "user-prompt-submit",
        &ups_payload(sid, "侧边窗插话"),
        &paths,
        now_ms(),
    );
    assert_eq!(out.exit_code, 0);
    assert!(
        out.stdout.is_empty() && out.stderr.is_empty(),
        "non-main ups emitted text: {}",
        out.stdout
    );
    let after = fs::read(&state_path).unwrap();
    assert_eq!(
        after, before,
        "non-main ups must not touch existing state.json"
    );
}
