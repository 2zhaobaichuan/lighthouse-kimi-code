mod l06_support;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use lh_core::api::{FetchSessionInfoOptions, PreflightOptions};
use lh_core::tools::switch::{SwitchRuntime, tool_request_window_switch_with};
use lh_core::{api_http, fetch_session_info, preflight_kimi_session};
use serde_json::{Value, json};

use l06_support::{
    FakeRequest, FakeResponse, FakeServer, L06Fixture, add_registered_session, api_args,
    instance_at, mk_session, now_ms, raw_http, record_switch_call,
};

fn no_clip_rt() -> SwitchRuntime<'static> {
    let mut rt = SwitchRuntime::production();
    rt.clipboard_disabled = true;
    rt
}

#[test]
fn chunked_declared_oversize_and_extension_fail_fast() {
    let server = FakeServer::start(|req: FakeRequest| {
        match req.path.as_str() {
        "/c-bighex" => FakeResponse::Raw {
            bytes: b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n10000000\r\n".to_vec(),
            hold_ms: 0,
        },
        "/c-ext" => FakeResponse::Raw {
            bytes: b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n2000001;name=val\r\n".to_vec(),
            hold_ms: 0,
        },
        _ => FakeResponse::status_json(404, json!({"error": "nf"})),
    }
    });
    let inst = instance_at(server.port, "127.0.0.1");
    for path in ["/c-bighex", "/c-ext"] {
        let err = api_http(&inst, "tok", "GET", path, None, 2_000)
            .expect_err("declared oversize chunk must fail immediately");
        assert!(
            err.message().contains("响应过大"),
            "expected 响应过大 for {path}, got: {}",
            err.message()
        );
    }
}

#[test]
fn chunked_usize_max_hex_rejected_cleanly() {
    let server = FakeServer::start(|_req: FakeRequest| {
        FakeResponse::Raw {
        bytes: b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\nffffffffffffffff\r\n".to_vec(),
        hold_ms: 0,
    }
    });
    let inst = instance_at(server.port, "127.0.0.1");
    let res = std::panic::catch_unwind(|| api_http(&inst, "tok", "GET", "/c-maxhex", None, 2_000));
    match res {
        Ok(Err(err)) => assert!(err.message().contains("响应过大"), "got: {}", err.message()),
        Ok(Ok(_)) => panic!("usize::MAX chunk size unexpectedly succeeded"),
        Err(_) => panic!("decode_chunked panicked instead of returning 响应过大 error"),
    }
}

#[test]
fn chunked_valid_and_extension_positive_controls() {
    let payload = br#"{"ok":true,"n":1}"#;
    let mut body = Vec::new();
    body.extend_from_slice(format!("{:X};ext=1\r\n", 6).as_bytes());
    body.extend_from_slice(&payload[..6]);
    body.extend_from_slice(b"\r\n");
    body.extend_from_slice(format!("{:X}\r\n", payload.len() - 6).as_bytes());
    body.extend_from_slice(&payload[6..]);
    body.extend_from_slice(b"\r\n0\r\n\r\n");
    let valid_bytes = raw_http(200, &[("Transfer-Encoding", "chunked")], &body);
    let empty_chunked = raw_http(200, &[("Transfer-Encoding", "chunked")], b"0\r\n\r\n");
    let bad_hex = raw_http(200, &[("Transfer-Encoding", "chunked")], b"zz\r\n");
    let server = FakeServer::start(move |req: FakeRequest| match req.path.as_str() {
        "/ok-chunk" => FakeResponse::Raw {
            bytes: valid_bytes.clone(),
            hold_ms: 0,
        },
        "/empty-chunk" => FakeResponse::Raw {
            bytes: empty_chunked.clone(),
            hold_ms: 0,
        },
        "/bad-hex" => FakeResponse::Raw {
            bytes: bad_hex.clone(),
            hold_ms: 0,
        },
        _ => FakeResponse::status_json(404, json!({})),
    });
    let inst = instance_at(server.port, "127.0.0.1");
    let ok = api_http(&inst, "tok", "GET", "/ok-chunk", None, 2_000).expect("valid chunked");
    assert_eq!(ok.status, 200);
    assert_eq!(ok.json, Some(json!({"ok": true, "n": 1})));

    let empty = api_http(&inst, "tok", "GET", "/empty-chunk", None, 2_000).expect("empty chunked");
    assert_eq!(empty.status, 200);
    assert!(empty.text.is_empty());

    let bad =
        api_http(&inst, "tok", "GET", "/bad-hex", None, 2_000).expect_err("invalid hex must fail");
    assert!(bad.message().contains("格式无效"), "got {}", bad.message());
}

#[test]
fn fetch_session_info_non_object_fails_closed() {
    let fx = L06Fixture::new("f3-fetch-nonobj");
    fx.home.write_token("test-token");
    let server = FakeServer::start(|req: FakeRequest| {
        let sid = req.path.trim_start_matches("/api/v1/sessions/");
        match sid {
            "s_empty" => FakeResponse::Empty { status: 200 },
            "s_arr" => FakeResponse::ok_data(json!([1, 2])),
            "s_str" => FakeResponse::ok_data(json!("bad")),
            "s_num" => FakeResponse::ok_data(json!(42)),
            "s_ok" => FakeResponse::ok_data(json!({"id": "s_ok", "title": "t"})),
            "s_empty_obj" => FakeResponse::Json {
                status: 200,
                body: json!({"code": 0}),
            },
            _ => FakeResponse::business_fail(404, "nf"),
        }
    });
    fx.home.add_instance("f3-fetch.json", server.port, now_ms());
    let inst = instance_at(server.port, "127.0.0.1");
    let opts = FetchSessionInfoOptions {
        try_all: false,
        instance: Some(&inst),
        timeout_ms: Some(2_000),
    };
    let paths = fx.paths();

    let ok_v = fetch_session_info(&paths, "s_ok", &opts, now_ms()).expect("object session ok");
    assert_eq!(ok_v["id"], json!("s_ok"));
    let ok_obj =
        fetch_session_info(&paths, "s_empty_obj", &opts, now_ms()).expect("code=0 empty obj ok");
    assert!(ok_obj.is_object(), "code=0 without data yields object");

    for sid in ["s_empty", "s_arr", "s_str", "s_num"] {
        let res = fetch_session_info(&paths, sid, &opts, now_ms());
        assert!(
            res.is_err(),
            "session_info {sid} non-object must fail, got {res:?}"
        );
    }
}

#[test]
fn preflight_explicit_session_info_non_object_rejected() {
    let fx = L06Fixture::new("f3-pf-nonobj");
    fx.home.write_token("test-token");
    let project = fx.project.clone();
    let server = FakeServer::start(move |req: FakeRequest| {
        if req.method == "GET" && req.path.starts_with("/api/v1/sessions/") {
            return FakeResponse::ok_data(json!({
                "id": "s1", "agent_config": {"model": "test/model"},
                "workspace_id": "ws_good", "cwd": project, "status": "idle"
            }));
        }
        FakeResponse::business_fail(404, "nf")
    });
    let inst = instance_at(server.port, "127.0.0.1");
    let paths = fx.paths();
    mk_session(&fx.home, "s1", &fx.project, Some(1_000));

    let good_info = json!({"title": "正常", "agent_config": {"model": "test/model"}});
    let pf_ok = preflight_kimi_session(
        &paths,
        &PreflightOptions {
            session_id: "s1",
            session_info: Some(&good_info),
            instance: Some(&inst),
            session_state: None,
        },
    );
    assert!(
        pf_ok.ok,
        "object session_info positive control must pass: {:?}",
        pf_ok.error
    );

    for v in [json!([1]), json!("abc"), json!(7)] {
        let pf = preflight_kimi_session(
            &paths,
            &PreflightOptions {
                session_id: "s1",
                session_info: Some(&v),
                instance: Some(&inst),
                session_state: None,
            },
        );
        assert!(
            !pf.ok,
            "non-object session_info {v} must be rejected (preflight ok=true)"
        );
        assert!(
            pf.error.as_deref().unwrap_or("").contains("session_info"),
            "error must mention session_info, got {:?}",
            pf.error
        );
    }
}

fn build_switch_server(
    source: &'static str,
    empty_source_info: bool,
    created_count: Arc<AtomicUsize>,
    project: String,
    new_id: &'static str,
) -> FakeServer {
    FakeServer::start(move |req: FakeRequest| {
        if req.method == "GET" && req.path.starts_with("/api/v1/sessions/") {
            if empty_source_info {
                return FakeResponse::Empty { status: 200 };
            }
            return FakeResponse::ok_data(json!({
                "id": source, "title": "正常对象", "agent_config": {"model": "test/model"},
                "workspace_id": "ws_good", "cwd": project, "status": "idle", "last_prompt": ""
            }));
        }
        if req.method == "POST" && req.path == "/api/v1/sessions" {
            created_count.fetch_add(1, Ordering::SeqCst);
            return FakeResponse::ok_data(json!({"id": new_id, "workspace_id": "ws_good"}));
        }
        if req.method == "POST" && req.path.ends_with("/profile") {
            return FakeResponse::ok_data(json!({}));
        }
        if req.method == "POST" && req.path.ends_with("/prompts") {
            return FakeResponse::ok_data(json!({"status": "queued"}));
        }
        FakeResponse::business_fail(404, "not found")
    })
}

#[test]
fn switch_api_empty_2xx_session_info_no_create_e2e() {
    let fx = L06Fixture::new("f3-empty2xx-e2e");
    fx.enable_api(1);
    let source = "session_f3_empty_2xx_src";
    mk_session(&fx.home, source, &fx.project, Some(1_000));
    add_registered_session(&fx.home, source, &fx.project);
    let created_count = Arc::new(AtomicUsize::new(0));
    let server = build_switch_server(
        source,
        true,
        Arc::clone(&created_count),
        fx.project.clone(),
        "session_should_not_exist_f3",
    );
    fx.home.add_instance("fake.json", server.port, now_ms());
    let args = api_args(source, "F3 空 2xx 会话信息拒绝建窗");
    record_switch_call(&fx.home, source, &args);
    let paths = fx.paths();
    let res = tool_request_window_switch_with(&paths, &args, &no_clip_rt());
    assert_eq!(
        created_count.load(Ordering::SeqCst),
        0,
        "空 2xx session_info 时不得发出建会话 POST；res={res:?}"
    );
    match res {
        Err(e) => {
            let m = e.message();
            assert!(
                m.contains("读取会话信息失败") || m.contains("session_info"),
                "unexpected error message: {m}"
            );
        }
        Ok(v) => panic!("expected Err for empty 2xx session_info, got Ok {v}"),
    }
    let posts_create = server
        .calls()
        .iter()
        .filter(|c| c.method == "POST" && c.path == "/api/v1/sessions")
        .count();
    assert_eq!(posts_create, 0);
}

#[test]
fn switch_api_object_session_info_creates_ok() {
    let fx = L06Fixture::new("f3-objinfo-e2e");
    fx.enable_api(1);
    let source = "session_f3_obj_src";
    mk_session(&fx.home, source, &fx.project, Some(1_000));
    add_registered_session(&fx.home, source, &fx.project);
    let created_count = Arc::new(AtomicUsize::new(0));
    let server = build_switch_server(
        source,
        false,
        Arc::clone(&created_count),
        fx.project.clone(),
        "session_f3_obj_child",
    );
    fx.home.add_instance("fake.json", server.port, now_ms());
    let args = api_args(source, "F3 正常对象会话信息建窗");
    record_switch_call(&fx.home, source, &args);
    let paths = fx.paths();
    let out: Value = tool_request_window_switch_with(&paths, &args, &no_clip_rt())
        .unwrap_or_else(|e| panic!("switch failed: {}", e.message()));
    assert_eq!(out["ok"], json!(true));
    assert_eq!(created_count.load(Ordering::SeqCst), 1);
}
