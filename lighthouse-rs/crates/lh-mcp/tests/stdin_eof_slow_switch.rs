//! Stdin EOF drain contract: closing stdin right after writing requests (the same shape as
//! `spawnSync`/shell pipes/`mcp_run`) must not kill in-flight requests that take longer than the
//! legacy 2s grace window, drop their JSON-RPC responses, or strand handoff/state transactions.

#[path = "../../lh-core/tests/l06_support/mod.rs"]
mod l06_support;

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use l06_support::{
    FakeRequest, FakeResponse, FakeServer, L06Fixture, add_registered_session, api_args,
    decode_uri_component, mk_session, now_ms, record_switch_call,
};
use serde_json::{Value, json};

const MCP_BIN: &str = env!("CARGO_BIN_EXE_lighthouse-mcp");

struct McpExitCapture {
    elapsed_ms: u128,
    status: Option<i32>,
    stdout: String,
    stderr: String,
    timed_out: bool,
}

fn run_mcp_stdin_closed_immediately(
    home: &Path,
    requests: &[Value],
    timeout_ms: u64,
) -> McpExitCapture {
    let started = Instant::now();
    let mut child = Command::new(MCP_BIN)
        .env("KIMI_CODE_HOME", home)
        .env("LIGHTHOUSE_NO_CLIPBOARD", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn lighthouse-mcp");
    let mut out_pipe = child.stdout.take().expect("stdout");
    let out_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = out_pipe.read_to_end(&mut buf);
        buf
    });
    let mut err_pipe = child.stderr.take().expect("stderr");
    let err_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = err_pipe.read_to_end(&mut buf);
        buf
    });
    {
        let mut stdin = child.stdin.take().expect("stdin");
        for req in requests {
            stdin
                .write_all(req.to_string().as_bytes())
                .expect("write request line");
            stdin.write_all(b"\n").expect("write newline");
        }
        stdin.flush().expect("flush stdin");
    }

    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut status = None;
    let mut timed_out = false;
    loop {
        match child.try_wait() {
            Ok(Some(exit)) => {
                status = exit.code();
                break;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    timed_out = true;
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(_) => break,
        }
    }
    let stdout = String::from_utf8_lossy(&out_handle.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&err_handle.join().unwrap_or_default()).into_owned();
    McpExitCapture {
        elapsed_ms: started.elapsed().as_millis(),
        status,
        stdout,
        stderr,
        timed_out,
    }
}

fn tool_text_for(responses: &[Value], id: i64) -> (bool, String, Option<Value>) {
    let Some(resp) = responses
        .iter()
        .find(|r| r.get("id").and_then(Value::as_i64) == Some(id))
    else {
        return (true, "no response".to_string(), None);
    };
    let text = resp
        .pointer("/result/content/0/text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let is_error = resp
        .pointer("/result/isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let json = serde_json::from_str::<Value>(&text).ok();
    (is_error, text, json)
}

fn tool_call(id: i64, args: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {"name": "request_window_switch", "arguments": args}
    })
}

fn start_slow_prompt_server(fx: &L06Fixture, prompt_delay_ms: u64) -> FakeServer {
    let project = fx.project.clone();
    let server = FakeServer::start(move |req: FakeRequest| {
        if req.method == "GET" && req.path == "/api/v1/workspaces" {
            return FakeResponse::ok_data(json!({"items": [{"id": "ws_good"}]}));
        }
        if req.method == "GET" && req.path.starts_with("/api/v1/sessions/") {
            let id = decode_uri_component(req.path.rsplit('/').next().unwrap_or(""));
            return FakeResponse::ok_data(json!({
                "id": id,
                "title": "slow-eof-test",
                "agent_config": {"model": "test/model", "permission_mode": "auto"},
                "workspace_id": "ws_good",
                "cwd": project,
                "status": "idle",
                "last_prompt": "",
            }));
        }
        if req.method == "POST" && req.path == "/api/v1/sessions" {
            return FakeResponse::ok_data(
                json!({"id": format!("session_eof_slow_target_{}", now_ms()), "workspace_id": "ws_good"}),
            );
        }
        if req.method == "POST" && req.path.ends_with("/profile") {
            return FakeResponse::ok_data(json!({}));
        }
        if req.method == "POST" && req.path.ends_with("/prompts") {
            return FakeResponse::DelayedJson {
                delay_ms: prompt_delay_ms,
                status: 200,
                body: json!({"code": 0, "data": {"status": "queued"}}),
            };
        }
        FakeResponse::status_json(404, json!({"error": "not found"}))
    });
    fx.home
        .add_instance("eof-slow-server.json", server.port, now_ms());
    server
}

fn prepare_session(fx: &L06Fixture, sid: &str) -> Value {
    mk_session(&fx.home, sid, &fx.project, Some(1000));
    add_registered_session(&fx.home, sid, &fx.project);
    api_args(sid, &format!("EOF 慢交班 {sid} 必须完整跑完并返回响应"))
}

fn parse_responses(stdout: &str) -> Vec<Value> {
    stdout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .collect()
}

#[test]
fn eof_single_switch_slower_than_2s_flushes_response_and_finishes_launch() {
    let fx = L06Fixture::new("eof-single-slow");
    fx.enable_api(1);
    let _server = start_slow_prompt_server(&fx, 3_200);
    let sid = "session_eof_slow_single";
    let args = prepare_session(&fx, sid);
    record_switch_call(&fx.home, sid, &args);

    let cap = run_mcp_stdin_closed_immediately(fx.home.path(), &[tool_call(7701, args)], 30_000);
    let responses = parse_responses(&cap.stdout);
    let (is_error, text, j) = tool_text_for(&responses, 7701);

    assert!(
        !cap.timed_out,
        "MCP process hung past timeout: stderr={}",
        cap.stderr
    );
    assert_eq!(
        cap.status,
        Some(0),
        "unexpected exit code, stderr={}",
        cap.stderr
    );
    assert_eq!(
        responses.len(),
        1,
        "expected 1 JSON-RPC response, got {} (elapsed_ms={} vs server prompt delay 3200ms): {}",
        responses.len(),
        cap.elapsed_ms,
        cap.stdout
    );
    assert!(
        cap.elapsed_ms >= 3_000,
        "in-flight request must genuinely exceed legacy 2s window, elapsed_ms={}",
        cap.elapsed_ms
    );
    assert!(!is_error, "slow switch failed: {text}");
    let j = j.expect("result json object");
    assert_eq!(j["ok"], json!(true), "result json: {j}");
    let handoff_id = j["handoff_id"].as_str().expect("handoff_id").to_string();

    let st = fx.home.state();
    let rec = st
        .handoffs
        .iter()
        .find(|h| h.get_str("id") == Some(handoff_id.as_str()))
        .expect("handoff record present");
    assert_eq!(rec.get_str("status"), Some("launched"));
    assert_eq!(rec.get_str("from"), Some(sid));
    let sess = st.sessions.get(sid).expect("source session present");
    assert_eq!(sess.status.as_str(), "handed_off");
    assert_eq!(
        sess.get_extra("handoff_owner").and_then(Value::as_str),
        Some(handoff_id.as_str())
    );
    assert!(
        !fx.paths().lock_file.exists(),
        "state.lock must not be left behind"
    );
}

#[test]
fn eof_two_concurrent_slow_switches_on_multi_worker_both_complete() {
    let fx = L06Fixture::new("eof-pair-slow");
    fx.enable_api(1);
    let _server = start_slow_prompt_server(&fx, 3_200);
    let sid_a = "session_eof_slow_a";
    let sid_b = "session_eof_slow_b";
    let args_a = prepare_session(&fx, sid_a);
    let args_b = prepare_session(&fx, sid_b);
    record_switch_call(&fx.home, sid_a, &args_a);
    record_switch_call(&fx.home, sid_b, &args_b);

    let reqs = [tool_call(7801, args_a), tool_call(7802, args_b)];
    let cap = run_mcp_stdin_closed_immediately(fx.home.path(), &reqs, 30_000);
    let responses = parse_responses(&cap.stdout);

    assert!(
        !cap.timed_out,
        "MCP process hung past timeout: stderr={}",
        cap.stderr
    );
    assert_eq!(cap.status, Some(0), "stderr={}", cap.stderr);
    assert_eq!(
        responses.len(),
        2,
        "both concurrent in-flight responses must flush: {}",
        cap.stdout
    );

    let st = fx.home.state();
    for (req_id, sid) in [(7801_i64, sid_a), (7802_i64, sid_b)] {
        let (is_error, text, j) = tool_text_for(&responses, req_id);
        assert!(!is_error, "request {req_id} failed: {text}");
        let j = j.expect("result json");
        assert_eq!(j["ok"], json!(true), "request {req_id} json: {j}");
        let handoff_id = j["handoff_id"].as_str().expect("handoff_id").to_string();
        let rec = st
            .handoffs
            .iter()
            .find(|h| h.get_str("id") == Some(handoff_id.as_str()))
            .expect("handoff record");
        assert_eq!(
            rec.get_str("status"),
            Some("launched"),
            "handoff {handoff_id} status"
        );
        assert_eq!(rec.get_str("from"), Some(sid));
    }
    assert!(
        !fx.paths().lock_file.exists(),
        "state.lock must not be left behind"
    );
}
