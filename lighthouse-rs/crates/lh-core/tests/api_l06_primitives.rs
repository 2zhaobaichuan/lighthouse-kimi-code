mod l06_support;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use lh_core::Paths;
use lh_core::api::{
    ApiCallOptions, FetchSessionInfoOptions, PreflightOptions, api_call, api_http,
    encode_uri_component, fetch_session_info, find_server_instance, find_server_instances,
    normalize_cwd_for_api, read_latest_session_model, read_latest_session_model_with,
    read_server_token, resolve_effective_model,
};
use serde_json::{Value, json};

use l06_support::{
    FakeRequest, FakeResponse, FakeServer, TempHome, chunked, instance_at, mk_session, now_ms,
    raw_http, write_json, write_text,
};

#[test]
fn l06_instance_discovery_and_token() {
    let home = TempHome::new("inst");
    let paths = home.paths();
    let now = now_ms();
    assert!(find_server_instances(&paths, now).is_empty());
    assert!(find_server_instance(&paths, now).is_none());

    let dir = home.path().join("server").join("instances");
    write_json(
        &dir.join("a.json"),
        &json!({"port": 1111, "heartbeat_at": now - 1000, "server_id": "old"}),
    );
    write_json(
        &dir.join("b.json"),
        &json!({"host": "localhost", "port": 2222, "heartbeat_at": now - 100, "server_id": "new"}),
    );
    write_json(
        &dir.join("c.json"),
        &json!({"port": 0, "heartbeat_at": now}),
    );
    write_json(
        &dir.join("d.json"),
        &json!({"port": 4444, "heartbeat_at": now - 120_001}),
    );
    write_json(
        &dir.join("e.json"),
        &json!({"port": 5555, "heartbeat_at": now, "server_id": "ok"}),
    );
    write_text(&dir.join("bad.json"), "{not json");
    write_text(&dir.join("note.txt"), "ignored");
    write_json(&dir.join("array.json"), &json!([1, 2, 3]));
    write_json(
        &dir.join("zero-string.json"),
        &json!({"port": 9999, "heartbeat_at": "0"}),
    );
    write_json(&dir.join("no-heartbeat.json"), &json!({"port": 9998}));

    let list = find_server_instances(&paths, now);
    assert_eq!(list.len(), 3, "{list:?}");
    assert_eq!(list[0].port, 5555);
    assert_eq!(list[0].host, "127.0.0.1");
    assert_eq!(list[0].server_id, json!("ok"));
    assert_eq!(list[1].port, 2222);
    assert_eq!(list[1].host, "localhost");
    assert_eq!(list[1].server_id, json!("new"));
    assert_eq!(list[2].port, 1111);
    assert_eq!(list[2].server_id, json!("old"));
    assert_eq!(list[2].heartbeat_at, (now - 1000) as f64);
    assert_eq!(find_server_instance(&paths, now).unwrap().port, 5555);

    // Exactly 120000 ms old is still fresh; a future heartbeat is kept and sorts first.
    write_json(
        &dir.join("edge.json"),
        &json!({"port": 6666, "heartbeat_at": now - 120_000}),
    );
    assert!(
        find_server_instances(&paths, now)
            .iter()
            .any(|i| i.port == 6666)
    );
    write_json(
        &dir.join("future.json"),
        &json!({"port": 7777, "heartbeat_at": now + 5000}),
    );
    assert_eq!(find_server_instances(&paths, now)[0].port, 7777);

    // Truthy port coercion (`Number(d.port) || 0`), default server_id null.
    write_json(
        &dir.join("strport.json"),
        &json!({"port": "1234", "heartbeat_at": now}),
    );
    write_json(
        &dir.join("nanport.json"),
        &json!({"port": "abc", "heartbeat_at": now}),
    );
    let list2 = find_server_instances(&paths, now);
    let strport = list2.iter().find(|i| i.port == 1234).expect("strport");
    assert_eq!(strport.server_id, Value::Null);
    assert!(list2.iter().any(|i| i.port == 0 && i.host == "127.0.0.1"));

    // Not cached: removing the directory is visible on the next call.
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(find_server_instances(&paths, now).is_empty());

    // Token: trimmed, empty → None, missing → None.
    assert_eq!(read_server_token(&paths), None);
    home.write_token("  test-token \n");
    assert_eq!(read_server_token(&paths), Some("test-token".to_string()));
    home.write_token("  \n\t ");
    assert_eq!(read_server_token(&paths), None);
}

#[test]
fn l06_api_http_loopback_timeout_and_half_packets() {
    let home = TempHome::new("http");
    let _paths = Paths::new(home.path());
    let token = "tok";

    // Non-loopback hosts are rejected before any connection attempt.
    let rejected = api_http(
        &instance_at(1, "192.168.1.5"),
        token,
        "GET",
        "/x",
        None,
        100,
    )
    .expect_err("non-loopback host must be rejected");
    assert_eq!(
        rejected.message(),
        "本地 API 仅允许回环地址（拒绝 host=192.168.1.5）"
    );
    assert_eq!(rejected.http_status(), None);
    assert_eq!(rejected.api_code(), None);

    let calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let calls_h = Arc::clone(&calls);
    let server = FakeServer::start(move |req: FakeRequest| {
        calls_h.lock().unwrap().push(req.path.clone());
        match req.path.as_str() {
            "/ping" => FakeResponse::ok_data(json!({"pong": true})),
            "/slow" | "/slow-post" => FakeResponse::DelayedJson {
                delay_ms: 300,
                status: 200,
                body: json!({"code": 0, "data": {"late": true}}),
            },
            "/half" => FakeResponse::Raw {
                bytes: b"HTTP/1.1 200 OK\r\nContent-Length: 50\r\n\r\n{\"partial\":".to_vec(),
                hold_ms: 500,
            },
            "/half-close" => FakeResponse::Raw {
                bytes: b"HTTP/1.1 200 OK\r\nContent-Length: 50\r\n\r\n{\"partial\":".to_vec(),
                hold_ms: 0,
            },
            "/headers-close" => FakeResponse::Raw {
                bytes: b"HTTP/1.1 200 OK\r\n".to_vec(),
                hold_ms: 0,
            },
            "/empty-close" => FakeResponse::Raw {
                bytes: Vec::new(),
                hold_ms: 0,
            },
            "/half-chunked" => FakeResponse::Raw {
                bytes: b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhel".to_vec(),
                hold_ms: 0,
            },
            "/bad-chunk" => FakeResponse::Raw {
                bytes: b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n".to_vec(),
                hold_ms: 0,
            },
            _ => FakeResponse::status_json(404, json!({"error": "not found"})),
        }
    });

    // localhost maps to 127.0.0.1 and the Bearer token is sent verbatim.
    let resp = api_http(
        &instance_at(server.port, "localhost"),
        token,
        "GET",
        "/ping",
        None,
        1000,
    )
    .expect("ping");
    assert_eq!(resp.status, 200);
    assert_eq!(
        resp.json.as_ref().unwrap(),
        &json!({"code": 0, "data": {"pong": true}})
    );
    assert!(resp.text.contains("pong"));
    let recorded = server.calls();
    assert_eq!(recorded[0].auth.as_deref(), Some("Bearer tok"));

    // F1: delayed responses exceed the timeout and do not hang.
    let started = Instant::now();
    let timed_out = api_http(
        &instance_at(server.port, "127.0.0.1"),
        token,
        "GET",
        "/slow",
        None,
        100,
    )
    .expect_err("must time out");
    assert_eq!(timed_out.message(), "请求超时（100ms）：GET /slow");
    assert!(started.elapsed().as_millis() < 2000);
    let timed_out_post = api_http(
        &instance_at(server.port, "127.0.0.1"),
        token,
        "POST",
        "/slow-post",
        Some(&json!({"a": 1})),
        100,
    )
    .expect_err("must time out");
    assert_eq!(
        timed_out_post.message(),
        "请求超时（100ms）：POST /slow-post"
    );

    // F2: half packets — an idle connection times out, a closed one errors out.
    let half = api_http(
        &instance_at(server.port, "127.0.0.1"),
        token,
        "GET",
        "/half",
        None,
        150,
    )
    .expect_err("half packet must time out");
    assert_eq!(half.message(), "请求超时（150ms）：GET /half");
    let half_close = api_http(
        &instance_at(server.port, "127.0.0.1"),
        token,
        "GET",
        "/half-close",
        None,
        1000,
    )
    .expect_err("closed half body must error");
    assert_eq!(half_close.message(), "响应在正文完成前关闭");
    let headers_close = api_http(
        &instance_at(server.port, "127.0.0.1"),
        token,
        "GET",
        "/headers-close",
        None,
        1000,
    )
    .expect_err("closed headers must error");
    assert_eq!(headers_close.message(), "连接在响应头完成前关闭");
    let empty_close = api_http(
        &instance_at(server.port, "127.0.0.1"),
        token,
        "GET",
        "/empty-close",
        None,
        1000,
    )
    .expect_err("closed connection must error");
    assert_eq!(empty_close.message(), "连接在响应头完成前关闭");
    for err in [&half_close, &headers_close, &empty_close] {
        assert_eq!(err.http_status(), None);
        assert_eq!(err.api_code(), None);
    }
    let half_chunked = api_http(
        &instance_at(server.port, "127.0.0.1"),
        token,
        "GET",
        "/half-chunked",
        None,
        1000,
    )
    .expect_err("closed chunked body must error");
    assert_eq!(half_chunked.message(), "响应在分块编码完成前关闭");
    let bad_chunk = api_http(
        &instance_at(server.port, "127.0.0.1"),
        token,
        "GET",
        "/bad-chunk",
        None,
        1000,
    )
    .expect_err("bad chunk size must error");
    assert!(
        bad_chunk.message().contains("分块响应格式无效"),
        "{}",
        bad_chunk.message()
    );

    // Connection refused: a bound-then-dropped port yields a transport error (no
    // httpStatus/apiCode). On Windows the refused connect can itself hit the timeout.
    let dropped = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let dead_port = dropped.local_addr().unwrap().port();
    drop(dropped);
    let refused_started = Instant::now();
    let refused = api_http(
        &instance_at(dead_port, "127.0.0.1"),
        token,
        "GET",
        "/ping",
        None,
        5000,
    )
    .expect_err("refused connection must error");
    assert!(!refused.message().is_empty());
    assert!(
        refused.message().contains("请求超时（5000ms）：GET /ping")
            || !refused.message().contains("请求超时"),
        "unexpected message: {} (elapsed {}ms)",
        refused.message(),
        refused_started.elapsed().as_millis()
    );
    assert_eq!(refused.http_status(), None);
    assert_eq!(refused.api_code(), None);

    // A transport-level failure (dead port) falls through to the next instance with tryAll.
    let home2 = TempHome::new("refused-fallback");
    home2.write_token("test-token");
    let live = FakeServer::start(|_req: FakeRequest| FakeResponse::ok_data(json!({"live": true})));
    let now = now_ms();
    write_json(
        &home2
            .path()
            .join("server")
            .join("instances")
            .join("dead.json"),
        &json!({"host": "127.0.0.1", "port": dead_port, "heartbeat_at": now}),
    );
    write_json(
        &home2
            .path()
            .join("server")
            .join("instances")
            .join("live.json"),
        &json!({"host": "127.0.0.1", "port": live.port, "heartbeat_at": now - 1000}),
    );
    let try_opts = ApiCallOptions {
        timeout_ms: Some(300),
        try_all: true,
        instance: None,
    };
    let value = api_call(&home2.paths(), "GET", "/x", None, &try_opts, now).unwrap();
    assert_eq!(value, json!({"live": true}));
}

#[test]
fn l06_api_call_envelope_errors_and_retry() {
    let home = TempHome::new("envelope");
    let paths = home.paths();
    home.write_token("test-token");
    let server =
        FakeServer::start(
            |req: FakeRequest| match (req.method.as_str(), req.path.as_str()) {
                ("GET", "/e1") => FakeResponse::status_json(
                    500,
                    json!({"msg": "m1", "message": "m2", "error": "e3"}),
                ),
                ("GET", "/e2") => {
                    FakeResponse::status_json(400, json!({"message": "m2", "error": "e3"}))
                }
                ("GET", "/e3") => FakeResponse::status_json(422, json!({"error": "e3"})),
                ("GET", "/e4") => {
                    let mut bytes =
                        b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 260\r\n\r\n"
                            .to_vec();
                    bytes.extend_from_slice(&[b'x'; 260]);
                    FakeResponse::Raw { bytes, hold_ms: 0 }
                }
                ("GET", "/e5") => FakeResponse::Raw {
                    bytes: b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec(),
                    hold_ms: 0,
                },
                ("GET", "/e6") => {
                    FakeResponse::status_json(500, json!({"code": 500, "msg": "boom"}))
                }
                ("GET", "/empty-200") => FakeResponse::Raw {
                    bytes: b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec(),
                    hold_ms: 0,
                },
                ("GET", "/empty-204") => FakeResponse::Empty { status: 204 },
                ("GET", "/not-json") => FakeResponse::Raw {
                    bytes: b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\n\r\nnot json".to_vec(),
                    hold_ms: 0,
                },
                ("GET", "/array") => FakeResponse::status_json(200, json!([])),
                ("GET", "/string") => FakeResponse::status_json(200, json!("str")),
                ("GET", "/code-123") => FakeResponse::business_fail(123, "bad"),
                ("GET", "/code-123-nomsg") => FakeResponse::status_json(200, json!({"code": 123})),
                ("GET", "/code-str-zero") => {
                    FakeResponse::status_json(200, json!({"code": "0", "data": {"x": 1}}))
                }
                ("GET", "/data") => FakeResponse::ok_data(json!({"x": 1})),
                ("GET", "/data-null") => {
                    FakeResponse::status_json(200, json!({"code": 0, "data": null}))
                }
                ("GET", "/code-zero-nodata") => FakeResponse::status_json(200, json!({"code": 0})),
                ("GET", "/plain-object") => FakeResponse::status_json(200, json!({"x": 1})),
                ("GET", "/data-falsy") => {
                    FakeResponse::status_json(200, json!({"code": 0, "data": false}))
                }
                ("GET", "/data-empty-string") => {
                    FakeResponse::status_json(200, json!({"code": 0, "data": ""}))
                }
                ("POST", "/echo") => {
                    let parsed = req.json().unwrap_or(Value::Null);
                    FakeResponse::ok_data(parsed)
                }
                _ => FakeResponse::status_json(404, json!({"error": "not found"})),
            },
        );
    let inst = instance_at(server.port, "127.0.0.1");
    let opts = ApiCallOptions {
        timeout_ms: None,
        try_all: false,
        instance: Some(&inst),
    };
    let call = |method: &str, path: &str, body: Option<&Value>| {
        api_call(&paths, method, path, body, &opts, now_ms())
    };
    let expect_err = |method: &str, path: &str| -> lh_core::api::ApiError {
        match call(method, path, None) {
            Ok(v) => panic!("expected error for {path}, got {v}"),
            Err(err) => err,
        }
    };

    let e1 = expect_err("GET", "/e1");
    assert_eq!(e1.message(), "本地 API HTTP 500：m1");
    assert_eq!(e1.http_status(), Some(500));
    assert_eq!(e1.api_code(), None);
    let e2 = expect_err("GET", "/e2");
    assert_eq!(e2.message(), "本地 API HTTP 400：m2");
    let e3 = expect_err("GET", "/e3");
    assert_eq!(e3.message(), "本地 API HTTP 422：e3");
    let e4 = expect_err("GET", "/e4");
    assert_eq!(
        e4.message(),
        format!("本地 API HTTP 500：{}", "x".repeat(200))
    );
    assert_eq!(e4.http_status(), Some(500));
    let e5 = expect_err("GET", "/e5");
    assert_eq!(e5.message(), "本地 API HTTP 404：HTTP 404");
    let e6 = expect_err("GET", "/e6");
    assert_eq!(e6.message(), "本地 API HTTP 500：boom");
    assert_eq!(e6.http_status(), Some(500));
    assert_eq!(e6.api_code(), Some(&json!(500)));

    assert_eq!(call("GET", "/empty-200", None).unwrap(), Value::Null);
    assert_eq!(call("GET", "/empty-204", None).unwrap(), Value::Null);
    assert_eq!(
        expect_err("GET", "/not-json").message(),
        "本地 API 返回非 JSON 对象（HTTP 200）：not json"
    );
    assert_eq!(
        expect_err("GET", "/array").message(),
        "本地 API 返回非 JSON 对象（HTTP 200）：[]"
    );
    assert_eq!(
        expect_err("GET", "/string").message(),
        "本地 API 返回非 JSON 对象（HTTP 200）：\"str\""
    );
    let c123 = expect_err("GET", "/code-123");
    assert_eq!(c123.message(), "本地 API 错误 123：bad");
    assert_eq!(c123.api_code(), Some(&json!(123)));
    assert_eq!(c123.http_status(), Some(200));
    assert_eq!(
        expect_err("GET", "/code-123-nomsg").message(),
        "本地 API 错误 123：(无消息)"
    );
    let cstr = expect_err("GET", "/code-str-zero");
    assert_eq!(cstr.message(), "本地 API 错误 0：(无消息)");
    assert_eq!(cstr.api_code(), Some(&json!("0")));
    assert_eq!(call("GET", "/data", None).unwrap(), json!({"x": 1}));
    assert_eq!(call("GET", "/data-null", None).unwrap(), json!({}));
    assert_eq!(call("GET", "/code-zero-nodata", None).unwrap(), json!({}));
    assert_eq!(call("GET", "/plain-object", None).unwrap(), json!({"x": 1}));
    assert_eq!(call("GET", "/data-falsy", None).unwrap(), json!(false));
    assert_eq!(call("GET", "/data-empty-string", None).unwrap(), json!(""));
    let echoed = call("POST", "/echo", Some(&json!({"b": 2, "a": 1}))).unwrap();
    assert_eq!(echoed, json!({"a": 1, "b": 2}));
    let calls = server.calls();
    let echo_call = calls.iter().find(|c| c.path == "/echo").expect("echo call");
    assert_eq!(echo_call.method, "POST");
    assert_eq!(echo_call.auth.as_deref(), Some("Bearer test-token"));
    assert_eq!(echo_call.body.as_ref().unwrap(), &json!({"a": 1, "b": 2}));
    assert!(
        server
            .calls()
            .iter()
            .all(|c| c.auth.as_deref() == Some("Bearer test-token"))
    );

    // ---- tryAll across two instances (A newest, B older) ----
    let home2 = TempHome::new("envelope-tryall");
    let paths2 = home2.paths();
    home2.write_token("test-token");
    let server_b = FakeServer::start(|req: FakeRequest| match req.path.as_str() {
        "/retry-404" => FakeResponse::ok_data(json!({"from": "B"})),
        "/both-404" => FakeResponse::status_json(404, json!({"error": "b404"})),
        "/biz-404" => FakeResponse::ok_data(json!({"from": "B"})),
        "/mixed" => FakeResponse::ok_data(json!({"from": "B"})),
        _ => FakeResponse::ok_data(json!({"from": "B"})),
    });
    let server_a = FakeServer::start(|req: FakeRequest| match req.path.as_str() {
        "/retry-404" => FakeResponse::status_json(404, json!({"error": "nope"})),
        "/retry-500" => FakeResponse::status_json(500, json!({"error": "boom"})),
        "/retry-destroy" => FakeResponse::Destroy,
        "/both-404" => FakeResponse::status_json(404, json!({"error": "a404"})),
        "/biz-404" => FakeResponse::business_fail(404, "missing"),
        "/biz-500" => FakeResponse::business_fail(500, "server said no"),
        "/mixed" => FakeResponse::status_json(404, json!({"code": 500, "msg": "x"})),
        _ => FakeResponse::ok_data(json!({"from": "A"})),
    });
    let now = now_ms();
    write_json(
        &home2.path().join("server").join("instances").join("a.json"),
        &json!({"host": "127.0.0.1", "port": server_a.port, "heartbeat_at": now, "server_id": "a"}),
    );
    write_json(
        &home2.path().join("server").join("instances").join("b.json"),
        &json!({"host": "127.0.0.1", "port": server_b.port, "heartbeat_at": now - 500, "server_id": "b"}),
    );
    let default_opts = ApiCallOptions::default();
    assert_eq!(
        api_call(&paths2, "GET", "/retry-404", None, &default_opts, now).unwrap(),
        json!({"from": "B"})
    );
    assert_eq!(
        api_call(&paths2, "GET", "/retry-destroy", None, &default_opts, now).unwrap(),
        json!({"from": "B"})
    );
    assert_eq!(
        api_call(&paths2, "GET", "/biz-404", None, &default_opts, now).unwrap(),
        json!({"from": "B"})
    );
    // Status 404 with a non-404 business code still continues before the catch checks.
    assert_eq!(
        api_call(&paths2, "GET", "/mixed", None, &default_opts, now).unwrap(),
        json!({"from": "B"})
    );
    let err_500 = api_call(&paths2, "GET", "/retry-500", None, &default_opts, now).unwrap_err();
    assert_eq!(err_500.message(), "本地 API HTTP 500：boom");
    assert_eq!(err_500.http_status(), Some(500));
    let err_biz_500 = api_call(&paths2, "GET", "/biz-500", None, &default_opts, now).unwrap_err();
    assert_eq!(err_biz_500.message(), "本地 API 错误 500：server said no");
    assert_eq!(err_biz_500.api_code(), Some(&json!(500)));
    let both = api_call(&paths2, "GET", "/both-404", None, &default_opts, now).unwrap_err();
    assert_eq!(both.message(), "本地 API HTTP 404：b404");
    let no_try = ApiCallOptions {
        timeout_ms: None,
        try_all: false,
        instance: None,
    };
    let strict_404 = api_call(&paths2, "GET", "/retry-404", None, &no_try, now).unwrap_err();
    assert_eq!(strict_404.message(), "本地 API HTTP 404：nope");
    let b_calls = server_b.calls();
    assert!(!b_calls.iter().any(|c| c.path == "/retry-500"));
    assert!(!b_calls.iter().any(|c| c.path == "/biz-500"));
}

#[test]
fn l06_api_call_no_instances_no_token_and_uri_encoding() {
    let home = TempHome::new("f7");
    let paths = home.paths();
    let opts = ApiCallOptions::default();
    let err = api_call(&paths, "GET", "/api/v1/sessions/x", None, &opts, now_ms()).unwrap_err();
    assert_eq!(
        err.message(),
        "未发现运行中的 Kimi Code 本地服务（~/.kimi-code/server/instances 无新鲜心跳）。api 模式需要 Kimi Code 桌面客户端（或带本地服务的环境）在运行；纯 TUI 环境请在 ~/.kimi-code/lighthouse/config.json 里设 \"launch\": \"cli\"。"
    );
    // Instance present but no token file.
    let server = FakeServer::start(|_req: FakeRequest| FakeResponse::ok_data(json!({})));
    home.add_instance("fake.json", server.port, now_ms());
    let err = api_call(&paths, "GET", "/api/v1/sessions/x", None, &opts, now_ms()).unwrap_err();
    assert_eq!(
        err.message(),
        format!(
            "缺少鉴权文件 {}，无法调用本地 API。",
            home.path().join("server.token").display()
        )
    );
    // With a token, fetchSessionInfo encodes the session id like encodeURIComponent.
    home.write_token("test-token");
    let fetch_opts = FetchSessionInfoOptions {
        try_all: false,
        instance: None,
        timeout_ms: None,
    };
    fetch_session_info(&paths, "a b/c?d", &fetch_opts, now_ms()).unwrap();
    let calls = server.calls();
    assert_eq!(calls[0].path, "/api/v1/sessions/a%20b%2Fc%3Fd");
    assert_eq!(encode_uri_component("a b/c?d"), "a%20b%2Fc%3Fd");
    assert_eq!(
        normalize_cwd_for_api("C:\\a\\b"),
        if cfg!(windows) { "C:/a/b" } else { "C:\\a\\b" }
    );
}

#[test]
fn l06_read_latest_session_model_and_resolve_effective_model() {
    let fx = l06_support::L06Fixture::new("wiremodel");
    let home = &fx.home;
    let paths = fx.paths();
    let session = "sess_wire";
    let wire = mk_session(home, session, &fx.project, Some(1000));
    let wire_str = wire.to_string_lossy().to_string();

    // agent_config.model wins (trimmed).
    let info = json!({"agent_config": {"model": "  cfg/model  "}});
    let eff = resolve_effective_model(&paths, session, Some(&info), None);
    assert_eq!(eff.model.as_deref(), Some("cfg/model"));
    assert_eq!(eff.source, "agent_config");
    assert!(eff.evidence.is_none());
    assert!(eff.warnings.is_empty());

    // modelAlias evidence from the wire.
    let latest = read_latest_session_model(&paths, session).expect("wire model");
    assert_eq!(latest.model, "test/model");
    assert_eq!(latest.source, "modelAlias");
    assert_eq!(latest.time, None);
    assert_eq!(latest.file, wire_str);
    let eff = resolve_effective_model(&paths, session, None, None);
    assert_eq!(eff.model.as_deref(), Some("test/model"));
    assert_eq!(eff.source, "wire");
    let evidence = eff.evidence.as_ref().unwrap();
    assert_eq!(evidence.source, "modelAlias");
    assert_eq!(evidence.time, None);
    assert_eq!(
        eff.warnings,
        vec!["来源会话未暴露 agent_config.model；已按主 wire 最新模型证据 test/model（modelAlias）建窗。".to_string()]
    );
    let null_config = json!({"agent_config": null});
    assert_eq!(
        resolve_effective_model(&paths, session, Some(&null_config), None).source,
        "wire"
    );

    // usage.record evidence (newest line wins), with numeric time.
    l06_support::append_main_wire(
        home,
        session,
        &json!({"type": "usage.record", "model": "  usage/model ", "time": 1_700_000_000_123_i64}),
    );
    let latest = read_latest_session_model(&paths, session).unwrap();
    assert_eq!(latest.model, "usage/model");
    assert_eq!(latest.source, "usage.record");
    assert_eq!(latest.time, Some(1_700_000_000_123.0));

    // Non-main agent events are skipped; bad JSON lines are skipped.
    l06_support::append_main_wire(
        home,
        session,
        &json!({"type": "usage.record", "model": "sub/model", "agentId": "agent-7", "time": 99}),
    );
    l06_support::append_main_wire(
        home,
        session,
        &json!({"type": "llm.request", "modelAlias": "sub-agent/model", "agentId": "agent-1"}),
    );
    let latest = read_latest_session_model(&paths, session).unwrap();
    assert_eq!(latest.model, "usage/model");
    assert_eq!(latest.source, "usage.record");
    let wire_path = wire.clone();
    let mut text = std::fs::read_to_string(&wire_path).unwrap();
    text.push_str("{\"modelAlias\": broken\n");
    text.push_str("{\"type\":\"x\",\"modelAlias\":\"   \",\"time\":5}\n");
    std::fs::write(&wire_path, text).unwrap();
    assert_eq!(
        read_latest_session_model(&paths, session).unwrap().model,
        "usage/model"
    );

    // time coercion: numeric strings count, 0 / non-numeric become null.
    l06_support::append_main_wire(
        home,
        session,
        &json!({"type": "llm.request", "modelAlias": "t/model", "time": "1700000000999"}),
    );
    let latest = read_latest_session_model(&paths, session).unwrap();
    assert_eq!(latest.model, "t/model");
    assert_eq!(latest.time, Some(1_700_000_000_999.0));
    l06_support::append_main_wire(
        home,
        session,
        &json!({"type": "llm.request", "modelAlias": "t/model", "time": 0}),
    );
    assert_eq!(
        read_latest_session_model(&paths, session).unwrap().time,
        None
    );
    l06_support::append_main_wire(
        home,
        session,
        &json!({"type": "llm.request", "modelAlias": "t/model", "time": "abc"}),
    );
    assert_eq!(
        read_latest_session_model(&paths, session).unwrap().time,
        None
    );

    // No wire / no model → unavailable.
    assert!(read_latest_session_model(&paths, "sess_missing").is_none());
    let eff = resolve_effective_model(&paths, "sess_missing", None, None);
    assert_eq!(eff.model, None);
    assert_eq!(eff.source, "unavailable");
    assert!(eff.warnings.is_empty());

    // maxBytes budget: a >512 KiB wire with the model line only in the older chunk.
    let big = "sess_big";
    let big_wire = home
        .path()
        .join("sessions")
        .join("wd_test")
        .join(big)
        .join("agents")
        .join("main")
        .join("wire.jsonl");
    std::fs::create_dir_all(big_wire.parent().unwrap()).unwrap();
    let mut big_text = String::from("{\"type\":\"llm.request\",\"modelAlias\":\"big/model\"}\n");
    big_text.push('"');
    big_text.push_str(&"a".repeat(600_000));
    big_text.push_str("\"\n");
    std::fs::write(&big_wire, &big_text).unwrap();
    assert!(read_latest_session_model(&paths, big).is_some());
    let mut real_clock = now_ms;
    assert!(
        read_latest_session_model_with(&paths, big, 1024, 700, &mut real_clock).is_none(),
        "maxBytes smaller than one chunk must stop before the older chunk"
    );
    assert!(read_latest_session_model_with(&paths, big, 600_000, 700, &mut real_clock).is_some());

    // deadline budget via an injected clock.
    let small = "sess_small";
    mk_session(home, small, &fx.project, Some(1000));
    let mut calls = 0u32;
    let mut late_clock = {
        let counter = &mut calls;
        move || -> i64 {
            *counter += 1;
            if *counter == 1 { 0 } else { 800 }
        }
    };
    assert!(
        read_latest_session_model_with(&paths, small, 16 * 1024 * 1024, 700, &mut late_clock)
            .is_none()
    );
    let mut calls2 = 0u32;
    let mut ok_clock = move || -> i64 {
        calls2 += 1;
        if calls2 == 1 { 0 } else { 800 }
    };
    assert!(
        read_latest_session_model_with(&paths, small, 16 * 1024 * 1024, 900, &mut ok_clock)
            .is_some()
    );
}

#[test]
fn l06_preflight_cases() {
    // No instance at all.
    let home = TempHome::new("preflight-none");
    let paths = home.paths();
    let args = PreflightOptions {
        session_id: "sess_x",
        session_info: None,
        instance: None,
        session_state: None,
    };
    let pf = lh_core::api::preflight_kimi_session(&paths, &args);
    assert!(!pf.ok);
    assert_eq!(pf.stage.as_deref(), Some("preflight"));
    assert_eq!(pf.outcome.as_deref(), Some("not_created"));
    assert_eq!(
        pf.error.as_deref(),
        Some("未发现运行中的 Kimi Code 本地服务（无新鲜实例心跳）；api 模式已拒绝启动。")
    );
    let value = pf.to_value();
    assert_eq!(value["ok"], json!(false));
    assert_eq!(value["stage"], json!("preflight"));
    assert_eq!(value["outcome"], json!("not_created"));
    assert!(value["error"].as_str().unwrap().contains("已拒绝启动"));

    // Fetch failure → 读取会话信息失败：…
    let home2 = TempHome::new("preflight-fetch");
    let paths2 = home2.paths();
    home2.write_token("test-token");
    let server = FakeServer::start(|req: FakeRequest| match req.path.as_str() {
        "/api/v1/sessions/sess_fetch_fail" => {
            FakeResponse::status_json(500, json!({"error": "bad"}))
        }
        "/api/v1/sessions/sess_ok_agent" => FakeResponse::ok_data(json!({
            "id": "sess_ok_agent",
            "agent_config": {"model": " test/model "},
        })),
        "/api/v1/sessions/sess_ok_wire" => FakeResponse::ok_data(json!({
            "id": "sess_ok_wire",
            "agent_config": null,
        })),
        "/api/v1/sessions/sess_no_model" => FakeResponse::ok_data(json!({
            "id": "sess_no_model",
            "agent_config": null,
        })),
        _ => FakeResponse::status_json(404, json!({"error": "not found"})),
    });
    let inst = instance_at(server.port, "127.0.0.1");
    home2.add_instance("fake.json", server.port, now_ms());
    let pf = lh_core::api::preflight_kimi_session(
        &paths2,
        &PreflightOptions {
            session_id: "sess_fetch_fail",
            session_info: None,
            instance: Some(&inst),
            session_state: None,
        },
    );
    assert!(!pf.ok);
    assert_eq!(
        pf.error.as_deref(),
        Some("读取会话信息失败：本地 API HTTP 500：bad")
    );

    // Provided session_info skips the fetch and trims agent_config.model.
    let before_calls = server.calls().len();
    let info = json!({"title": "T", "agent_config": {"model": " test/model "}});
    let pf = lh_core::api::preflight_kimi_session(
        &paths2,
        &PreflightOptions {
            session_id: "sess_ok_agent",
            session_info: Some(&info),
            instance: Some(&inst),
            session_state: None,
        },
    );
    assert!(pf.ok);
    assert_eq!(
        server.calls().len(),
        before_calls,
        "provided session_info skips fetch"
    );
    assert_eq!(pf.model.as_deref(), Some("test/model"));
    assert_eq!(pf.model_source.as_deref(), Some("agent_config"));
    assert!(pf.warnings.is_empty());
    assert_eq!(pf.instance.as_ref().unwrap().port, server.port);
    let value = pf.to_value();
    assert_eq!(value["ok"], json!(true));
    assert_eq!(value["model"], json!("test/model"));
    assert_eq!(value["model_source"], json!("agent_config"));
    assert_eq!(value["instance"]["port"], json!(server.port));

    // Wire fallback when agent_config is missing.
    mk_session(&home2, "sess_ok_wire", "/tmp/project", Some(1000));
    let pf = lh_core::api::preflight_kimi_session(
        &paths2,
        &PreflightOptions {
            session_id: "sess_ok_wire",
            session_info: None,
            instance: Some(&inst),
            session_state: None,
        },
    );
    assert!(pf.ok, "{:?}", pf.error);
    assert_eq!(pf.model.as_deref(), Some("test/model"));
    assert_eq!(pf.model_source.as_deref(), Some("wire"));
    assert_eq!(
        pf.warnings,
        vec!["来源会话未暴露 agent_config.model；已按主 wire 最新模型证据 test/model（modelAlias）建窗。".to_string()]
    );

    // Neither agent_config nor wire model → refuse with 有效模型.
    let no_model_wire = home2
        .path()
        .join("sessions")
        .join("wd_test")
        .join("sess_no_model")
        .join("agents")
        .join("main")
        .join("wire.jsonl");
    write_text(
        &no_model_wire,
        &format!(
            "{}\n",
            json!({"type": "token_counting.measured", "tokens": 1000, "time": now_ms()})
        ),
    );
    let pf = lh_core::api::preflight_kimi_session(
        &paths2,
        &PreflightOptions {
            session_id: "sess_no_model",
            session_info: None,
            instance: Some(&inst),
            session_state: None,
        },
    );
    assert!(!pf.ok);
    assert_eq!(
        pf.error.as_deref(),
        Some(
            "旧会话 sess_no_model 无法确定有效模型：agent_config.model 与 wire 实际模型均为空，拒绝裸跑新会话。"
        )
    );
    assert_eq!(pf.outcome.as_deref(), Some("not_created"));
}

#[test]
fn l06_fault_f4_f5_f6_f8_http_shapes() {
    let home = TempHome::new("fault-http");
    let paths = home.paths();
    home.write_token("test-token");
    let big_one_mib = "x".repeat(1024 * 1024);
    let big_for_server = big_one_mib.clone();
    let server = FakeServer::start(move |req: FakeRequest| match req.path.as_str() {
        // F4
        "/f4-not-json" => FakeResponse::Raw {
            bytes: raw_http(200, &[("Content-Length", "8")], b"not json"),
            hold_ms: 0,
        },
        "/f4-array" => FakeResponse::status_json(200, json!([])),
        // F5: 1 MiB JSON via Content-Length and via chunked.
        "/f5-miB" => FakeResponse::ok_data(json!({"blob": big_for_server})),
        "/f5-chunked" => {
            let body = serde_json::to_string(&json!({"code": 0, "data": {"blob": big_for_server}}))
                .unwrap();
            let mut bytes =
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
                    .to_vec();
            for chunk in body.as_bytes().chunks(64 * 1024) {
                bytes.extend_from_slice(format!("{:X}\r\n", chunk.len()).as_bytes());
                bytes.extend_from_slice(chunk);
                bytes.extend_from_slice(b"\r\n");
            }
            bytes.extend_from_slice(b"0\r\n\r\n");
            FakeResponse::Raw { bytes, hold_ms: 0 }
        }
        "/f5-too-large" => {
            let mut bytes = b"HTTP/1.1 200 OK\r\nContent-Length: 9000000\r\n\r\n".to_vec();
            bytes.extend_from_slice(&vec![b'x'; 9_000_000]);
            FakeResponse::Raw { bytes, hold_ms: 0 }
        }
        "/f5-too-large-chunked" => {
            let mut bytes = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
            let chunk = vec![b'y'; 9_000_000];
            bytes.extend_from_slice(format!("{:X}\r\n", chunk.len()).as_bytes());
            bytes.extend_from_slice(&chunk);
            bytes.extend_from_slice(b"\r\n0\r\n\r\n");
            FakeResponse::Raw { bytes, hold_ms: 0 }
        }
        // F6
        "/f6-401" => FakeResponse::status_json(401, json!({"error": "unauthorized"})),
        "/f6-403" => FakeResponse::status_json(403, json!({"code": 403, "msg": "forbidden"})),
        // F8
        "/f8-chunked" => {
            let mut bytes = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
            bytes.extend_from_slice(&chunked(&["{\"code\":0,", "\"data\":{\"ok\":true}}"]));
            FakeResponse::Raw { bytes, hold_ms: 0 }
        }
        "/f8-chunked-empty" => FakeResponse::Raw {
            bytes: b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n".to_vec(),
            hold_ms: 0,
        },
        "/f8-cl-zero" => FakeResponse::Raw {
            bytes: b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec(),
            hold_ms: 0,
        },
        "/f8-chunked-ext" => {
            let mut bytes = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
            bytes.extend_from_slice(b"5;foo=bar\r\nhello\r\n0\r\n\r\n");
            FakeResponse::Raw { bytes, hold_ms: 0 }
        }
        "/f8-204" => FakeResponse::Empty { status: 204 },
        _ => FakeResponse::status_json(404, json!({"error": "not found"})),
    });
    let inst = instance_at(server.port, "127.0.0.1");
    let opts = ApiCallOptions {
        timeout_ms: None,
        try_all: false,
        instance: Some(&inst),
    };
    let call = |path: &str| api_call(&paths, "GET", path, None, &opts, now_ms());

    // F4
    assert_eq!(
        call("/f4-not-json").unwrap_err().message(),
        "本地 API 返回非 JSON 对象（HTTP 200）：not json"
    );
    assert_eq!(
        call("/f4-array").unwrap_err().message(),
        "本地 API 返回非 JSON 对象（HTTP 200）：[]"
    );

    // F5
    let one_mib = call("/f5-miB").unwrap();
    assert_eq!(one_mib["blob"].as_str().unwrap().len(), 1024 * 1024);
    let one_mib_chunked = call("/f5-chunked").unwrap();
    assert_eq!(one_mib_chunked["blob"].as_str().unwrap().len(), 1024 * 1024);
    let too_large = call("/f5-too-large").unwrap_err();
    assert!(
        too_large.message().contains("响应过大"),
        "{}",
        too_large.message()
    );
    assert!(
        too_large.message().contains("8388608"),
        "{}",
        too_large.message()
    );
    let too_large_chunked = call("/f5-too-large-chunked").unwrap_err();
    assert!(
        too_large_chunked.message().contains("响应过大"),
        "{}",
        too_large_chunked.message()
    );

    // F6
    let e401 = call("/f6-401").unwrap_err();
    assert_eq!(e401.message(), "本地 API HTTP 401：unauthorized");
    assert_eq!(e401.http_status(), Some(401));
    assert_eq!(e401.api_code(), None);
    let e403 = call("/f6-403").unwrap_err();
    assert_eq!(e403.message(), "本地 API HTTP 403：forbidden");
    assert_eq!(e403.http_status(), Some(403));
    assert_eq!(e403.api_code(), Some(&json!(403)));

    // F6: 401/403 never fall back to another instance.
    let home2 = TempHome::new("f6-retry");
    let paths2 = home2.paths();
    home2.write_token("test-token");
    let fallback_hits = Arc::new(AtomicUsize::new(0));
    let fallback_hits_h = Arc::clone(&fallback_hits);
    let fallback_server = FakeServer::start(move |_req: FakeRequest| {
        fallback_hits_h.fetch_add(1, Ordering::SeqCst);
        FakeResponse::ok_data(json!({"fallback": true}))
    });
    let primary = FakeServer::start(|req: FakeRequest| match req.path.as_str() {
        "/f6-401" => FakeResponse::status_json(401, json!({"error": "unauthorized"})),
        "/f6-403" => FakeResponse::status_json(403, json!({"code": 403, "msg": "forbidden"})),
        _ => FakeResponse::ok_data(json!({})),
    });
    let now = now_ms();
    write_json(
        &home2.path().join("server").join("instances").join("p.json"),
        &json!({"host": "127.0.0.1", "port": primary.port, "heartbeat_at": now}),
    );
    write_json(
        &home2.path().join("server").join("instances").join("f.json"),
        &json!({"host": "127.0.0.1", "port": fallback_server.port, "heartbeat_at": now - 100}),
    );
    let default_opts = ApiCallOptions::default();
    assert!(api_call(&paths2, "GET", "/f6-401", None, &default_opts, now).is_err());
    assert!(api_call(&paths2, "GET", "/f6-403", None, &default_opts, now).is_err());
    assert_eq!(
        fallback_hits.load(Ordering::SeqCst),
        0,
        "401/403 must not retry"
    );

    // F8
    assert_eq!(call("/f8-chunked").unwrap(), json!({"ok": true}));
    assert_eq!(call("/f8-chunked-empty").unwrap(), Value::Null);
    assert_eq!(call("/f8-cl-zero").unwrap(), Value::Null);
    assert_eq!(call("/f8-204").unwrap(), Value::Null);
    let ext = api_http(&inst, "test-token", "GET", "/f8-chunked-ext", None, 1000).unwrap();
    assert_eq!(ext.status, 200);
    assert_eq!(ext.text, "hello");
    assert_eq!(ext.json, None);
}
