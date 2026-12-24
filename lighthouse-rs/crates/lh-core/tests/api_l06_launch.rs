mod l06_support;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use lh_core::api::{LaunchOptions, launch_kimi_session};
use lh_core::js::slice_utf16;
use serde_json::{Value, json};

use l06_support::{
    FakeRequest, FakeResponse, FakeServer, L06Fixture, RecordedCall, TempHome, append_main_wire,
    mk_session, now_ms,
};

fn opts<'a>(session: &'a str, cwd: &'a str, prompt: &'a str) -> LaunchOptions<'a> {
    LaunchOptions {
        session_id: session,
        cwd,
        handoff_prompt: prompt,
        session_info: None,
        instance: None,
        goal_title: None,
        handoff_id: None,
        preflight: None,
        retry_delay_ms: 10,
    }
}

#[test]
fn l06_section9_api_launch_135_to_141() {
    let fx = L06Fixture::new("sec9");
    let home = &fx.home;
    let paths = fx.paths();
    fx.enable_api(2);
    let project = fx.project.clone();
    mk_session(home, "session_selftest", &project, Some(1000));
    append_main_wire(
        home,
        "session_selftest",
        &json!({
            "type": "profile.bind",
            "agentId": "main",
            "modelAlias": "test/model",
            "thinkingEffort": "high",
            "time": now_ms(),
        }),
    );
    let fail_workspace_once = Arc::new(AtomicBool::new(true));
    let fw = Arc::clone(&fail_workspace_once);
    let project_h = project.clone();
    let server = FakeServer::start(move |req: FakeRequest| {
        if req.method == "GET" && req.path == "/api/v1/workspaces" {
            return FakeResponse::ok_data(json!({"items": [{"id": "ws_good"}]}));
        }
        if req.method == "GET" && req.path.starts_with("/api/v1/sessions/") {
            return FakeResponse::ok_data(json!({
                "id": "session_selftest", "title": "测试会话",
                "agent_config": {"model": "test/model", "permission_mode": "auto"},
                "workspace_id": "ws_good", "metadata": {"cwd": project_h}, "last_prompt": "接力测试",
            }));
        }
        if req.method == "POST" && req.path == "/api/v1/sessions" {
            let parsed = req.json();
            let has_ws = parsed
                .as_ref()
                .and_then(|p| p.get("workspace_id"))
                .is_some_and(|v| !v.is_null());
            if has_ws && fw.swap(false, Ordering::SeqCst) {
                return FakeResponse::business_fail(
                    40409,
                    "workspace root sample-workspace does not exist",
                );
            }
            return FakeResponse::ok_data(
                json!({"id": "session_relay_test", "workspace_id": "ws_good"}),
            );
        }
        if req.method == "POST" && req.path.ends_with("/profile") {
            return FakeResponse::ok_data(json!({}));
        }
        if req.method == "POST" && req.path.ends_with("/prompts") {
            return FakeResponse::ok_data(json!({"status": "queued"}));
        }
        FakeResponse::business_fail(404, "not found")
    });
    home.add_instance("fake.json", server.port, now_ms());
    let info = json!({
        "id": "session_selftest", "title": "测试会话",
        "agent_config": {"model": "test/model", "permission_mode": "auto"},
        "workspace_id": "ws_good", "metadata": {"cwd": project},
    });
    let options = LaunchOptions {
        session_info: Some(&info),
        ..opts("session_selftest", &project, "接力测试")
    };
    let r = launch_kimi_session(&paths, &options, None).expect("launch result");
    // 135: api 启动成功
    assert!(
        r.ok && r.session_id.as_deref() == Some("session_relay_test"),
        "{}",
        r.to_value()
    );
    // 136: 标题接力计数
    assert_eq!(r.title.as_deref(), Some("测试会话（接力 1）"));
    let calls = server.calls();
    let creates: Vec<&RecordedCall> = calls
        .iter()
        .filter(|c| c.method == "POST" && c.path == "/api/v1/sessions")
        .collect();
    // 137: 40409 后去掉 workspace_id 重试
    assert_eq!(creates.len(), 2);
    assert!(
        creates[0]
            .body
            .as_ref()
            .unwrap()
            .get("workspace_id")
            .is_some_and(|v| v == "ws_good")
    );
    assert!(
        creates[1]
            .body
            .as_ref()
            .unwrap()
            .get("workspace_id")
            .is_none()
    );
    // 138: profile 继承完整 agent_config
    let profile = calls
        .iter()
        .find(|c| c.path.ends_with("/profile"))
        .expect("profile call");
    let profile_cfg = &profile.body.as_ref().unwrap()["agent_config"];
    assert_eq!(profile_cfg["permission_mode"], json!("auto"));
    assert_eq!(profile_cfg["model"], json!("test/model"));
    // 139: prompt 携带交接正文与目标会话投递凭证
    let prompt = calls
        .iter()
        .find(|c| c.path.ends_with("/prompts"))
        .expect("prompt call");
    let prompt_text = prompt.body.as_ref().unwrap()["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(prompt_text.starts_with("接力测试"));
    assert!(prompt_text.contains("目标会话ID（即本窗口 session_id）：session_relay_test"));
    // 140: create 使用原生 cwd（与 workspace root 同格式）
    let create_cwd = creates[1].body.as_ref().unwrap()["metadata"]["cwd"]
        .as_str()
        .unwrap();
    assert!(!create_cwd.is_empty());
    assert_eq!(create_cwd, project);
    // 141: 鉴权头正确
    assert!(
        calls
            .iter()
            .all(|c| c.auth.as_deref() == Some("Bearer test-token")),
        "{:?}",
        calls.iter().map(|c| c.auth.clone()).collect::<Vec<_>>()
    );

    // response shape / ws note / prompt credential text
    let value = r.to_value();
    assert_eq!(value["ok"], json!(true));
    assert_eq!(value["mode"], json!("api"));
    assert_eq!(value["workspace_id"], json!("ws_good"));
    assert_eq!(
        r.ws_note.as_deref(),
        Some("40409：workspace 派生失败，去掉 workspace_id 后重试")
    );
    assert_eq!(r.model.as_deref(), Some("test/model"));
    assert_eq!(r.model_source.as_deref(), Some("agent_config"));
    assert_eq!(r.attempts, Some(2));
    assert_eq!(r.handoff_id, None);
    assert_eq!(value["handoff_id"], Value::Null);
    let final_prompt = r.final_prompt.as_deref().unwrap();
    assert!(final_prompt.starts_with("接力测试\n\n【本次交接投递凭证】\n"));
    assert!(final_prompt.contains("目标会话ID（即本窗口 session_id）：session_relay_test\n交接ID：未分配\n本窗口必须沿用上方目标ID；如需查询，优先使用本窗口 session_id，避免同项目多窗口歧义。"));
    assert!(r.warnings.is_empty());
    assert_eq!(value["attempts"], json!(2));
}

#[derive(Default)]
struct Sec14State {
    mode: String,
    profile400_pending: bool,
    created: usize,
    prompts: usize,
    profiles: usize,
    profile_bodies: Vec<Option<Value>>,
    last_prompt: String,
}

#[test]
fn l06_section14_launch_195_to_201() {
    let fx = L06Fixture::new("sec14");
    let paths = fx.paths();
    fx.enable_api(1);
    let project = fx.project.clone();
    let shared = Arc::new(Mutex::new(Sec14State::default()));
    let st = Arc::clone(&shared);
    let project_h = project.clone();
    let server = FakeServer::start(move |req: FakeRequest| {
        let mode = st.lock().unwrap().mode.clone();
        if req.method == "GET" && req.path == "/api/v1/workspaces" {
            return FakeResponse::ok_data(json!({"items": [{"id": "ws_good"}]}));
        }
        if req.method == "GET" && req.path.starts_with("/api/v1/sessions/") {
            let last_prompt = st.lock().unwrap().last_prompt.clone();
            return FakeResponse::ok_data(json!({
                "id": "session_api_source", "title": "API源会话",
                "agent_config": {"model": "test/model", "permission_mode": "auto"},
                "workspace_id": "ws_good", "metadata": {"cwd": project_h},
                "status": "idle", "last_prompt": last_prompt,
            }));
        }
        if req.method == "POST" && req.path == "/api/v1/sessions" {
            st.lock().unwrap().created += 1;
            if mode == "drop-create" {
                return FakeResponse::Destroy;
            }
            return FakeResponse::ok_data(
                json!({"id": "session_api_target", "workspace_id": "ws_good"}),
            );
        }
        if req.method == "POST" && req.path.ends_with("/profile") {
            let parsed = req.json();
            {
                let mut guard = st.lock().unwrap();
                guard.profiles += 1;
                guard
                    .profile_bodies
                    .push(parsed.as_ref().and_then(|v| v.get("agent_config")).cloned());
            }
            if mode == "profile-500" {
                return FakeResponse::status_json(500, json!({"error": "profile failed"}));
            }
            if mode == "profile-400-once" {
                let mut guard = st.lock().unwrap();
                if guard.profile400_pending {
                    guard.profile400_pending = false;
                    return FakeResponse::status_json(
                        400,
                        json!({"error": "unknown agent_config field"}),
                    );
                }
            }
            return FakeResponse::ok_data(json!({}));
        }
        if req.method == "POST" && req.path.ends_with("/prompts") {
            let parsed = req.json();
            let text = parsed
                .as_ref()
                .and_then(|v| v.get("content"))
                .and_then(|c| c.get(0))
                .and_then(|c| c.get("text"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            {
                let mut guard = st.lock().unwrap();
                guard.prompts += 1;
                guard.last_prompt = text;
            }
            if mode == "http-500-prompt" {
                return FakeResponse::status_json(500, json!({"error": "prompt failed"}));
            }
            if mode == "empty-prompt" {
                st.lock().unwrap().last_prompt = String::new();
                return FakeResponse::Empty { status: 204 };
            }
            if mode == "drop-prompt-unknown" {
                st.lock().unwrap().last_prompt = "unrelated".to_string();
                return FakeResponse::Destroy;
            }
            if mode == "drop-prompt-recover" {
                return FakeResponse::Destroy;
            }
            return FakeResponse::ok_data(json!({"status": "queued"}));
        }
        FakeResponse::status_json(404, json!({"error": "not found"}))
    });
    fx.home
        .add_instance("fake-negative.json", server.port, now_ms());
    let info = json!({
        "id": "session_api_source", "title": "API源会话",
        "agent_config": {"model": "test/model", "permission_mode": "auto"},
        "workspace_id": "ws_good", "metadata": {"cwd": project},
    });
    mk_session(&fx.home, "session_api_source", &project, Some(1000));
    append_main_wire(
        &fx.home,
        "session_api_source",
        &json!({
            "type": "profile.bind",
            "agentId": "main",
            "modelAlias": "test/model",
            "thinkingEffort": "high",
            "time": now_ms(),
        }),
    );
    let launch_with = |mode: &str, handoff_id: &str| -> lh_core::api::LaunchResult {
        {
            let mut guard = shared.lock().unwrap();
            guard.mode = mode.to_string();
            guard.profile400_pending = mode == "profile-400-once";
        }
        let options = LaunchOptions {
            session_info: Some(&info),
            handoff_id: Some(handoff_id),
            ..opts("session_api_source", &project, "异常测试")
        };
        launch_kimi_session(&paths, &options, None).expect("launch result")
    };

    // 195: create 响应丢失时不重复创建
    let before = shared.lock().unwrap().created;
    let r = launch_with("drop-create", "h_drop_create");
    assert!(
        !r.ok
            && r.outcome.as_deref() == Some("unknown")
            && shared.lock().unwrap().created - before == 1,
        "{}",
        r.to_value()
    );
    assert!(
        r.error
            .as_deref()
            .unwrap()
            .contains("连接在响应头完成前关闭")
    );
    assert!(
        r.error
            .as_deref()
            .unwrap()
            .contains("第 1 次尝试后停止（fail-closed）")
    );

    // 196: prompt HTTP 500 不会被当成成功
    let r = launch_with("http-500-prompt", "h_http_500");
    let err = r.error.clone().unwrap_or_default();
    assert!(
        !r.ok && r.outcome.as_deref() == Some("needs_recovery") && err.contains("HTTP 500"),
        "{err}"
    );
    assert_eq!(
        err,
        "接力启动在第 1 次尝试后停止（fail-closed）：本地 API HTTP 500：prompt failed"
    );
    assert_eq!(r.partial_session_id.as_deref(), Some("session_api_target"));

    // 197: prompt 空 204 不会被当成已接受
    let r = launch_with("empty-prompt", "h_empty_prompt");
    let err = r.error.clone().unwrap_or_default();
    assert!(
        !r.ok && err.contains("空 2xx"),
        "err={err} value={}",
        r.to_value()
    );
    assert_eq!(
        err,
        "接力启动在第 1 次尝试后停止（fail-closed）：prompts 返回空 2xx，没有接力包已接受的明确证据。"
    );
    assert_eq!(r.outcome.as_deref(), Some("needs_recovery"));

    // 198: profile 500 不静默降级为仅 model
    let before = shared.lock().unwrap().profile_bodies.len();
    let r = launch_with("profile-500", "h_profile_500");
    {
        let guard = shared.lock().unwrap();
        assert!(!r.ok, "{}", r.to_value());
        assert!(
            guard.profile_bodies[before..]
                .iter()
                .all(|c| c.as_ref().and_then(|v| v.get("permission_mode")) == Some(&json!("auto"))),
            "{:?}",
            &guard.profile_bodies[before..]
        );
    }
    assert!(!r.warnings.iter().any(|w| w.contains("仅继承")));
    assert!(
        r.error
            .as_deref()
            .unwrap()
            .contains("本地 API HTTP 500：profile failed")
    );
    assert_eq!(r.outcome.as_deref(), Some("needs_recovery"));

    // 199: profile 明确字段错误才降级且给警告
    let before = shared.lock().unwrap().profiles;
    let r = launch_with("profile-400-once", "h_profile_400");
    assert!(r.ok, "{}", r.to_value());
    assert!(r.warnings.iter().any(|w| w.contains("仅继承 model")));
    assert_eq!(
        r.warnings,
        vec![
            "完整 agent_config 被服务拒绝，已仅继承 model；权限模式等其他配置未确认继承。"
                .to_string(),
            "宿主 profile 接口拒绝了含 thinking 的完整配置，已回退仅 model 保底完成交班；源思考强度 high 未自动写入，请在新窗口手动设为 high。"
                .to_string(),
        ]
    );
    {
        let guard = shared.lock().unwrap();
        let bodies = &guard.profile_bodies[before..];
        assert_eq!(bodies.len(), 2, "{bodies:?}");
        let first = bodies[0].as_ref().unwrap();
        assert_eq!(first["permission_mode"], json!("auto"));
        assert_eq!(first["model"], json!("test/model"));
        let second = bodies[1].as_ref().unwrap();
        assert_eq!(second, &json!({"model": "test/model"}));
    }

    // 200: prompt 结果不明时不重复投递
    let before = shared.lock().unwrap().prompts;
    let r = launch_with("drop-prompt-unknown", "h_drop_unknown");
    assert!(
        !r.ok
            && shared.lock().unwrap().prompts - before == 1
            && r.outcome.as_deref() == Some("needs_recovery"),
        "{}",
        r.to_value()
    );
    assert!(
        r.error
            .as_deref()
            .unwrap()
            .contains("连接在响应头完成前关闭")
    );

    // 201: 断连后按交接ID核实可避免重复投递
    let before = shared.lock().unwrap().prompts;
    let r = launch_with("drop-prompt-recover", "h_drop_recover");
    assert!(
        r.ok && shared.lock().unwrap().prompts - before == 1,
        "{}",
        r.to_value()
    );
    assert!(
        r.final_prompt
            .as_deref()
            .unwrap()
            .contains("交接ID：h_drop_recover")
    );
    let log_text = fx.home.monitor_log();
    assert!(
        log_text.contains(
            "launchKimiSession prompt accepted after lost response: session_api_target idle"
        ),
        "{log_text}"
    );
    assert!(log_text.contains(
        "launchKimiSession ok: session_api_target API源会话（接力 1） model= test/model cwd= "
    ));
    let attempts_expected = 1 + usize::from(cfg!(windows));
    assert!(
        log_text.contains(&format!(
            "launchKimiSession 第 1/{attempts_expected} 次失败（create）： 连接在响应头完成前关闭"
        )),
        "{log_text}"
    );
}

#[test]
fn l06_launch_title_workspace_and_cwd_rules() {
    // ---- title rules via create bodies ----
    let fx = L06Fixture::new("title");
    let home = &fx.home;
    let paths = fx.paths();
    fx.enable_api(1);
    let project = fx.project.clone();
    let counter = Arc::new(AtomicUsize::new(0));
    let counter_h = Arc::clone(&counter);
    let server = FakeServer::start(move |req: FakeRequest| {
        if req.method == "GET" && req.path == "/api/v1/workspaces" {
            return FakeResponse::ok_data(json!({"items": [{"id": "ws_good"}]}));
        }
        if req.method == "POST" && req.path == "/api/v1/sessions" {
            let n = counter_h.fetch_add(1, Ordering::SeqCst) + 1;
            return FakeResponse::ok_data(
                json!({"id": format!("session_t_{n}"), "workspace_id": "ws_good"}),
            );
        }
        if req.method == "POST" && req.path.ends_with("/profile") {
            return FakeResponse::ok_data(json!({}));
        }
        if req.method == "POST" && req.path.ends_with("/prompts") {
            return FakeResponse::ok_data(json!({"status": "queued"}));
        }
        FakeResponse::business_fail(404, "not found")
    });
    home.add_instance("fake.json", server.port, now_ms());
    let base_info = |title: Option<&str>, ws: Option<&str>| {
        let mut map = serde_json::Map::new();
        map.insert("id".into(), json!("sess_title"));
        if let Some(t) = title {
            map.insert("title".into(), json!(t));
        }
        if let Some(w) = ws {
            map.insert("workspace_id".into(), json!(w));
        }
        map.insert(
            "agent_config".into(),
            json!({"model": "test/model", "permission_mode": "auto"}),
        );
        Value::Object(map)
    };
    let run_title = |info: &Value, goal_title: Option<&Value>| -> String {
        let options = LaunchOptions {
            session_info: Some(info),
            goal_title,
            ..opts("sess_title", &project, "标题测试")
        };
        let r = launch_kimi_session(&paths, &options, None).expect("launch");
        assert!(r.ok, "{}", r.to_value());
        r.title.unwrap()
    };
    let info_plain = base_info(Some("测试会话"), Some("ws_good"));
    assert_eq!(run_title(&info_plain, None), "测试会话（接力 1）");
    let info_chain = base_info(Some("测试会话（接力 3）"), Some("ws_good"));
    assert_eq!(run_title(&info_chain, None), "测试会话（接力 4）");
    assert_eq!(
        run_title(&info_chain, Some(&json!("别的目标"))),
        "别的目标（接力 1）"
    );
    assert_eq!(
        run_title(&info_chain, Some(&json!("测试会话"))),
        "测试会话（接力 4）"
    );
    assert_eq!(
        run_title(&info_chain, Some(&json!("测试会话（接力 2）"))),
        "测试会话（接力 4）"
    );
    let long = "一二三四五六七八九十一二三四五六七八九十一二三四五六七八九十一二三四五六七八九";
    let info_long = base_info(Some(long), Some("ws_good"));
    assert_eq!(
        run_title(&info_long, None),
        format!("{}…（接力 1）", slice_utf16(long, 36))
    );
    let info_no_title = base_info(None, Some("ws_good"));
    assert_eq!(run_title(&info_no_title, None), "project（接力 1）");
    assert_eq!(
        run_title(&info_no_title, Some(&json!(""))),
        "project（接力 1）"
    );
    let creates: Vec<RecordedCall> = server
        .calls()
        .into_iter()
        .filter(|c| c.method == "POST" && c.path == "/api/v1/sessions")
        .collect();
    assert_eq!(creates.len(), 8);
    assert_eq!(
        creates[0].body.as_ref().unwrap()["title"],
        json!("测试会话（接力 1）")
    );
    assert_eq!(
        creates[1].body.as_ref().unwrap()["title"],
        json!("测试会话（接力 4）")
    );
    assert!(
        creates[5].body.as_ref().unwrap()["title"]
            .as_str()
            .unwrap()
            .starts_with(&format!("{}…（接力 1）", slice_utf16(long, 36)))
    );
    assert_eq!(
        creates[7].body.as_ref().unwrap()["title"],
        json!("project（接力 1）")
    );

    // ---- workspace notes ----
    // (a) old workspace missing from /workspaces → fall back to cwd-derived.
    let fx2 = L06Fixture::new("ws-missing");
    let paths2 = fx2.paths();
    fx2.enable_api(1);
    let project2 = fx2.project.clone();
    let project2_h = project2.clone();
    let server2 = FakeServer::start(move |req: FakeRequest| {
        if req.method == "GET" && req.path == "/api/v1/workspaces" {
            return FakeResponse::ok_data(json!({"items": [{"id": "ws_good"}]}));
        }
        if req.method == "POST" && req.path == "/api/v1/sessions" {
            return FakeResponse::ok_data(json!({"id": "session_ws1"}));
        }
        if req.method == "POST"
            && (req.path.ends_with("/profile") || req.path.ends_with("/prompts"))
        {
            return if req.path.ends_with("/profile") {
                FakeResponse::ok_data(json!({}))
            } else {
                FakeResponse::ok_data(json!({"status": "queued"}))
            };
        }
        let _ = &project2_h;
        FakeResponse::business_fail(404, "not found")
    });
    fx2.home.add_instance("fake.json", server2.port, now_ms());
    let info_missing_ws = json!({
        "id": "sess_ws", "title": "T",
        "agent_config": {"model": "test/model"}, "workspace_id": "ws_old",
    });
    let options = LaunchOptions {
        session_info: Some(&info_missing_ws),
        ..opts("sess_ws", &project2, "ws 测试")
    };
    let r = launch_kimi_session(&paths2, &options, None).expect("launch");
    assert!(r.ok);
    assert_eq!(
        r.ws_note.as_deref(),
        Some("旧 workspace ws_old 已不存在，改由服务端按 cwd 派生")
    );
    assert_eq!(r.workspace_id, Value::Null);
    let create = server2
        .calls()
        .into_iter()
        .find(|c| c.path == "/api/v1/sessions")
        .unwrap();
    assert!(create.body.as_ref().unwrap().get("workspace_id").is_none());

    // (b) /workspaces list failure is ignored; the old workspace is kept in the body.
    let fx3 = L06Fixture::new("ws-list-fail");
    let paths3 = fx3.paths();
    fx3.enable_api(1);
    let project3 = fx3.project.clone();
    let server3 = FakeServer::start(|req: FakeRequest| {
        if req.method == "GET" && req.path == "/api/v1/workspaces" {
            return FakeResponse::status_json(500, json!({"error": "list failed"}));
        }
        if req.method == "POST" && req.path == "/api/v1/sessions" {
            return FakeResponse::ok_data(json!({"id": "session_ws2", "workspace_id": "ws_new"}));
        }
        if req.method == "POST" && req.path.ends_with("/profile") {
            return FakeResponse::ok_data(json!({}));
        }
        if req.method == "POST" && req.path.ends_with("/prompts") {
            return FakeResponse::ok_data(json!({"status": "queued"}));
        }
        FakeResponse::business_fail(404, "not found")
    });
    fx3.home.add_instance("fake.json", server3.port, now_ms());
    let info_keep_ws = json!({
        "id": "sess_ws", "title": "T",
        "agent_config": {"model": "test/model"}, "workspace_id": "ws_old",
    });
    let options3 = LaunchOptions {
        session_info: Some(&info_keep_ws),
        ..opts("sess_ws", &project3, "ws 保留")
    };
    let r = launch_kimi_session(&paths3, &options3, None).expect("launch");
    assert!(r.ok);
    assert_eq!(r.ws_note.as_deref(), Some("沿用旧会话 workspace"));
    assert_eq!(r.workspace_id, json!("ws_new"));
    let create = server3
        .calls()
        .into_iter()
        .find(|c| c.path == "/api/v1/sessions")
        .unwrap();
    assert_eq!(
        create.body.as_ref().unwrap()["workspace_id"],
        json!("ws_old")
    );

    // (c) no workspace on the old session → server derives from cwd, no list call.
    let fx4 = L06Fixture::new("ws-none");
    let paths4 = fx4.paths();
    fx4.enable_api(1);
    let project4 = fx4.project.clone();
    let server4 = FakeServer::start(|req: FakeRequest| {
        if req.method == "POST" && req.path == "/api/v1/sessions" {
            return FakeResponse::ok_data(json!({"id": "session_ws3"}));
        }
        if req.method == "POST" && req.path.ends_with("/profile") {
            return FakeResponse::ok_data(json!({}));
        }
        if req.method == "POST" && req.path.ends_with("/prompts") {
            return FakeResponse::ok_data(json!({"status": "queued"}));
        }
        FakeResponse::business_fail(404, "not found")
    });
    fx4.home.add_instance("fake.json", server4.port, now_ms());
    let info_no_ws =
        json!({"id": "sess_ws", "title": "T", "agent_config": {"model": "test/model"}});
    let options4 = LaunchOptions {
        session_info: Some(&info_no_ws),
        ..opts("sess_ws", &project4, "无 workspace")
    };
    let r = launch_kimi_session(&paths4, &options4, None).expect("launch");
    assert!(r.ok);
    assert_eq!(
        r.ws_note.as_deref(),
        Some("旧会话无 workspace，交服务端按 cwd 派生")
    );
    assert!(r.workspace_id.is_null());
    let calls4 = server4.calls();
    assert!(!calls4.iter().any(|c| c.path == "/api/v1/workspaces"));
    let create = calls4
        .into_iter()
        .find(|c| c.path == "/api/v1/sessions")
        .unwrap();
    assert!(create.body.as_ref().unwrap().get("workspace_id").is_none());

    // (d) 40410 removes workspace_id and retries; message-only workspace error retries too.
    let fx5 = L06Fixture::new("ws-40410");
    let paths5 = fx5.paths();
    fx5.enable_api(1);
    let project5 = fx5.project.clone();
    let create_calls = Arc::new(AtomicUsize::new(0));
    let cc = Arc::clone(&create_calls);
    let server5 = FakeServer::start(move |req: FakeRequest| {
        if req.method == "GET" && req.path == "/api/v1/workspaces" {
            return FakeResponse::ok_data(json!({"items": [{"id": "ws_old"}]}));
        }
        if req.method == "POST" && req.path == "/api/v1/sessions" {
            let n = cc.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                return FakeResponse::business_fail(40410, "workspace ws_old does not exist");
            }
            return FakeResponse::ok_data(json!({"id": "session_ws4", "workspace_id": "ws_old"}));
        }
        if req.method == "POST" && req.path.ends_with("/profile") {
            return FakeResponse::ok_data(json!({}));
        }
        if req.method == "POST" && req.path.ends_with("/prompts") {
            return FakeResponse::ok_data(json!({"status": "queued"}));
        }
        FakeResponse::business_fail(404, "not found")
    });
    fx5.home.add_instance("fake.json", server5.port, now_ms());
    let info_40410 = json!({
        "id": "sess_ws", "title": "T",
        "agent_config": {"model": "test/model"}, "workspace_id": "ws_old",
    });
    let options5 = LaunchOptions {
        session_info: Some(&info_40410),
        ..opts("sess_ws", &project5, "40410")
    };
    let r = launch_kimi_session(&paths5, &options5, None).expect("launch");
    assert!(r.ok, "{}", r.to_value());
    assert_eq!(
        r.ws_note.as_deref(),
        Some("workspace ws_old 无效，改由服务端按 cwd 派生")
    );
    let creates5: Vec<RecordedCall> = server5
        .calls()
        .into_iter()
        .filter(|c| c.path == "/api/v1/sessions")
        .collect();
    assert_eq!(creates5.len(), 2);
    assert_eq!(
        creates5[0].body.as_ref().unwrap()["workspace_id"],
        json!("ws_old")
    );
    assert!(
        creates5[1]
            .body
            .as_ref()
            .unwrap()
            .get("workspace_id")
            .is_none()
    );

    let fx6 = L06Fixture::new("ws-msg");
    let paths6 = fx6.paths();
    fx6.enable_api(1);
    let project6 = fx6.project.clone();
    let create_calls6 = Arc::new(AtomicUsize::new(0));
    let cc6 = Arc::clone(&create_calls6);
    let server6 = FakeServer::start(move |req: FakeRequest| {
        if req.method == "GET" && req.path == "/api/v1/workspaces" {
            return FakeResponse::ok_data(json!({"items": [{"id": "ws_old"}]}));
        }
        if req.method == "POST" && req.path == "/api/v1/sessions" {
            let n = cc6.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                return FakeResponse::business_fail(1, "workspace ws_old does not exist");
            }
            return FakeResponse::ok_data(json!({"id": "session_ws5"}));
        }
        if req.method == "POST" && req.path.ends_with("/profile") {
            return FakeResponse::ok_data(json!({}));
        }
        if req.method == "POST" && req.path.ends_with("/prompts") {
            return FakeResponse::ok_data(json!({"status": "queued"}));
        }
        FakeResponse::business_fail(404, "not found")
    });
    fx6.home.add_instance("fake.json", server6.port, now_ms());
    let options6 = LaunchOptions {
        session_info: Some(&info_40410),
        ..opts("sess_ws", &project6, "message-only workspace")
    };
    let r = launch_kimi_session(&paths6, &options6, None).expect("launch");
    assert!(r.ok, "{}", r.to_value());
    assert_eq!(
        r.ws_note.as_deref(),
        Some("workspace ws_old 无效，改由服务端按 cwd 派生")
    );
    assert_eq!(create_calls6.load(Ordering::SeqCst), 2);

    // (e) 40001 / "metadata.cwd must equal workspace root" cwd fallback (Windows only).
    let fx7 = L06Fixture::new("cwd-fallback");
    let paths7 = fx7.paths();
    fx7.enable_api(1);
    let project7 = fx7.project.clone();
    let project7_h = project7.clone();
    let create_calls7 = Arc::new(AtomicUsize::new(0));
    let cc7 = Arc::clone(&create_calls7);
    let mode7 = Arc::new(AtomicUsize::new(0));
    let mode7_h = Arc::clone(&mode7);
    let server7 = FakeServer::start(move |req: FakeRequest| {
        if req.method == "GET" && req.path == "/api/v1/workspaces" {
            return FakeResponse::ok_data(json!({"items": [{"id": "ws_good"}]}));
        }
        if req.method == "POST" && req.path == "/api/v1/sessions" {
            let n = cc7.fetch_add(1, Ordering::SeqCst);
            let body = req.json().unwrap_or(Value::Null);
            let cwd = body["metadata"]["cwd"].as_str().unwrap_or("").to_string();
            let m = mode7_h.load(Ordering::SeqCst);
            if n == 0 {
                if m == 0 {
                    return FakeResponse::business_fail(40001, "cwd rejected");
                }
                return FakeResponse::business_fail(1, "metadata.cwd must equal workspace root");
            }
            // The second create must carry the forward-slash cwd on Windows.
            if cfg!(windows) && cwd != project7_h.replace('\\', "/") {
                return FakeResponse::business_fail(400, "second cwd is not forward-slash");
            }
            return FakeResponse::ok_data(json!({"id": "session_cwd", "workspace_id": "ws_good"}));
        }
        if req.method == "POST" && req.path.ends_with("/profile") {
            return FakeResponse::ok_data(json!({}));
        }
        if req.method == "POST" && req.path.ends_with("/prompts") {
            return FakeResponse::ok_data(json!({"status": "queued"}));
        }
        FakeResponse::business_fail(404, "not found")
    });
    fx7.home.add_instance("fake.json", server7.port, now_ms());
    let info7 = json!({
        "id": "sess_cwd", "title": "T",
        "agent_config": {"model": "test/model"}, "workspace_id": "ws_good",
    });
    let options7 = LaunchOptions {
        session_info: Some(&info7),
        ..opts("sess_cwd", &project7, "cwd 回退")
    };
    let r = launch_kimi_session(&paths7, &options7, None).expect("launch");
    if cfg!(windows) {
        assert!(r.ok, "{}", r.to_value());
        assert_eq!(
            r.ws_note.as_deref(),
            Some("cwd 格式不被本地服务接受，回退为 正斜杠")
        );
        let creates7: Vec<RecordedCall> = server7
            .calls()
            .into_iter()
            .filter(|c| c.path == "/api/v1/sessions")
            .collect();
        assert_eq!(creates7.len(), 2);
        assert_eq!(
            creates7[0].body.as_ref().unwrap()["metadata"]["cwd"],
            json!(project7)
        );
        assert_eq!(
            creates7[1].body.as_ref().unwrap()["metadata"]["cwd"],
            json!(project7.replace('\\', "/"))
        );
        assert_eq!(
            creates7[1].body.as_ref().unwrap()["workspace_id"],
            json!("ws_good")
        );
    } else {
        assert!(!r.ok);
        assert_eq!(create_calls7.load(Ordering::SeqCst), 1);
        assert!(
            r.error
                .as_deref()
                .unwrap()
                .contains("本地 API 错误 40001：cwd rejected")
        );
    }

    // message-only cwd mismatch (same platform caveat) on a fresh home.
    let fx8 = L06Fixture::new("cwd-msg");
    let paths8 = fx8.paths();
    fx8.enable_api(1);
    let project8 = fx8.project.clone();
    let cc8 = Arc::new(AtomicUsize::new(0));
    let counter8 = Arc::clone(&cc8);
    let project8_h = project8.clone();
    let server8 = FakeServer::start(move |req: FakeRequest| {
        if req.method == "GET" && req.path == "/api/v1/workspaces" {
            return FakeResponse::ok_data(json!({"items": [{"id": "ws_good"}]}));
        }
        if req.method == "POST" && req.path == "/api/v1/sessions" {
            let n = counter8.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                return FakeResponse::business_fail(1, "metadata.cwd must equal workspace root");
            }
            let body = req.json().unwrap_or(Value::Null);
            let cwd = body["metadata"]["cwd"].as_str().unwrap_or("").to_string();
            if cfg!(windows) && cwd != project8_h.replace('\\', "/") {
                return FakeResponse::business_fail(400, "second cwd is not forward-slash");
            }
            return FakeResponse::ok_data(json!({"id": "session_cwd2", "workspace_id": "ws_good"}));
        }
        if req.method == "POST" && req.path.ends_with("/profile") {
            return FakeResponse::ok_data(json!({}));
        }
        if req.method == "POST" && req.path.ends_with("/prompts") {
            return FakeResponse::ok_data(json!({"status": "queued"}));
        }
        FakeResponse::business_fail(404, "not found")
    });
    fx8.home.add_instance("fake.json", server8.port, now_ms());
    let options8 = LaunchOptions {
        session_info: Some(&info7),
        ..opts("sess_cwd", &project8, "cwd 文案回退")
    };
    let r = launch_kimi_session(&paths8, &options8, None).expect("launch");
    if cfg!(windows) {
        assert!(r.ok, "{}", r.to_value());
        assert_eq!(
            r.ws_note.as_deref(),
            Some("cwd 格式不被本地服务接受，回退为 正斜杠")
        );
        assert_eq!(cc8.load(Ordering::SeqCst), 2);
    } else {
        assert!(!r.ok);
        assert_eq!(cc8.load(Ordering::SeqCst), 1);
    }
}

#[test]
fn l06_launch_prompt_states_and_error_shapes() {
    let fx = L06Fixture::new("prompt-states");
    let home = &fx.home;
    let paths = fx.paths();
    fx.enable_api(1);
    let project = fx.project.clone();
    mk_session(home, "session_p", &project, Some(1000));
    append_main_wire(
        home,
        "session_p",
        &json!({
            "type": "profile.bind",
            "agentId": "main",
            "modelAlias": "test/model",
            "thinkingEffort": "high",
            "time": now_ms(),
        }),
    );
    let mode = Arc::new(Mutex::new(String::from("ok")));
    let mode_h = Arc::clone(&mode);
    let session_get_count = Arc::new(AtomicUsize::new(0));
    let sgc = Arc::clone(&session_get_count);
    let project_h = project.clone();
    let server = FakeServer::start(move |req: FakeRequest| {
        let m = mode_h.lock().unwrap().clone();
        if req.method == "GET" && req.path.starts_with("/api/v1/sessions/") {
            sgc.fetch_add(1, Ordering::SeqCst);
            if m == "recover-failed" {
                return FakeResponse::ok_data(json!({
                    "id": "session_p", "status": "failed",
                    "last_prompt": "x 交接ID：h_failed_exact y",
                    "agent_config": {"model": "test/model"},
                    "metadata": {"cwd": project_h},
                }));
            }
            return FakeResponse::ok_data(json!({
                "id": req.path.rsplit('/').next().unwrap_or(""),
                "status": "idle", "last_prompt": "",
                "agent_config": {"model": "test/model"},
                "metadata": {"cwd": project_h},
            }));
        }
        if req.method == "POST" && req.path == "/api/v1/sessions" {
            return match m.as_str() {
                "missing-id" => FakeResponse::ok_data(json!({"title": "x"})),
                "missing-id-data-null" => FakeResponse::ok_data(Value::Null),
                "create-500" => FakeResponse::status_json(500, json!({"code": 500, "msg": "nope"})),
                _ => FakeResponse::ok_data(json!({"id": "session_p", "workspace_id": "ws_good"})),
            };
        }
        if req.method == "POST" && req.path.ends_with("/profile") {
            return FakeResponse::ok_data(json!({}));
        }
        if req.method == "POST" && req.path.ends_with("/prompts") {
            return match m.as_str() {
                "failed" => FakeResponse::ok_data(json!({"status": "failed"})),
                "error" => FakeResponse::ok_data(json!({"status": "error"})),
                "recover-failed" => FakeResponse::Destroy,
                "biz-500" => FakeResponse::business_fail(500, "nope"),
                "empty-object-data" => FakeResponse::ok_data(json!({})),
                "empty-cl0" => FakeResponse::Raw {
                    bytes: l06_support::raw_http(200, &[("Content-Length", "0")], b""),
                    hold_ms: 0,
                },
                "running" => FakeResponse::ok_data(json!({"status": "running"})),
                "queued" => FakeResponse::ok_data(json!({"status": "queued"})),
                _ => FakeResponse::ok_data(json!({"status": "queued"})),
            };
        }
        FakeResponse::business_fail(404, "not found")
    });
    home.add_instance("fake.json", server.port, now_ms());
    let info = json!({
        "id": "session_p", "title": "T",
        "agent_config": {"model": "test/model", "permission_mode": "auto"},
        "workspace_id": "ws_good",
    });
    let run = |m: &str, handoff_id: Option<&str>| -> lh_core::api::LaunchResult {
        *mode.lock().unwrap() = m.to_string();
        let options = LaunchOptions {
            session_info: Some(&info),
            handoff_id,
            ..opts("session_p", &project, "接力正文")
        };
        launch_kimi_session(&paths, &options, None).expect("launch")
    };

    let r = run("failed", Some("h1"));
    assert_eq!(
        r.error.as_deref(),
        Some(
            "接力启动在第 1 次尝试后停止（fail-closed）：prompts 返回失败状态：{\"status\":\"failed\"}"
        )
    );
    assert_eq!(r.outcome.as_deref(), Some("needs_recovery"));
    assert!(r.warnings.is_empty());

    let r = run("error", Some("h1"));
    assert_eq!(
        r.error.as_deref(),
        Some(
            "接力启动在第 1 次尝试后停止（fail-closed）：prompts 返回失败状态：{\"status\":\"error\"}"
        )
    );

    // Exact handoff evidence recovers, but a failed status still fails with recovered:true.
    let r = run("recover-failed", Some("h_failed_exact"));
    assert_eq!(
        r.error.as_deref(),
        Some(
            "接力启动在第 1 次尝试后停止（fail-closed）：prompts 返回失败状态：{\"status\":\"failed\",\"recovered\":true}"
        )
    );
    assert_eq!(r.outcome.as_deref(), Some("needs_recovery"));

    // Explicit business rejection at prompt stage is thrown without a status query.
    let before_gets = session_get_count.load(Ordering::SeqCst);
    let r = run("biz-500", Some("h1"));
    assert_eq!(
        r.error.as_deref(),
        Some("接力启动在第 1 次尝试后停止（fail-closed）：本地 API 错误 500：nope")
    );
    assert_eq!(session_get_count.load(Ordering::SeqCst), before_gets);

    assert!(run("empty-object-data", Some("h1")).ok);
    // F8: `Content-Length: 0` counts as an empty 2xx too → same prompt refusal.
    let r = run("empty-cl0", Some("h1"));
    assert_eq!(
        r.error.as_deref(),
        Some(
            "接力启动在第 1 次尝试后停止（fail-closed）：prompts 返回空 2xx，没有接力包已接受的明确证据。"
        )
    );
    assert!(run("running", Some("h1")).ok);
    assert!(run("queued", None).ok);
    let no_handoff = run("queued", None);
    assert!(
        no_handoff
            .final_prompt
            .as_deref()
            .unwrap()
            .contains("交接ID：未分配")
    );

    // Create responses without a usable id.
    let r = run("missing-id", Some("h1"));
    assert_eq!(
        r.error.as_deref(),
        Some("接力启动在第 1 次尝试后停止（fail-closed）：创建会话响应缺少 id：{\"title\":\"x\"}")
    );
    assert_eq!(r.outcome.as_deref(), Some("unknown"));
    let r = run("missing-id-data-null", Some("h1"));
    assert_eq!(
        r.error.as_deref(),
        Some("接力启动在第 1 次尝试后停止（fail-closed）：创建会话响应缺少 id：{}")
    );
    assert_eq!(r.outcome.as_deref(), Some("unknown"));
    let r = run("create-500", Some("h1"));
    assert!(
        r.error
            .as_deref()
            .unwrap()
            .contains("本地 API HTTP 500：nope")
    );
    assert_eq!(r.outcome.as_deref(), Some("unknown"));
    let failed_value = r.to_value();
    assert!(
        failed_value.get("stage").is_none(),
        "loop failure must not carry the preflight stage: {failed_value}"
    );
    assert_eq!(failed_value["partial_session_id"], Value::Null);
    assert_eq!(failed_value["outcome"], json!("unknown"));

    // Preflight failure inside launch (no instance) → not_created.
    let empty = TempHome::new("launch-no-instance");
    let empty_paths = empty.paths();
    let options = opts("sess_x", &project, "无实例");
    let r = launch_kimi_session(&empty_paths, &options, None).expect("launch");
    assert!(!r.ok);
    assert_eq!(r.outcome.as_deref(), Some("not_created"));
    assert_eq!(
        r.error.as_deref(),
        Some("未发现运行中的 Kimi Code 本地服务（无新鲜实例心跳）；api 模式已拒绝启动。")
    );
    let value = r.to_value();
    assert_eq!(value["stage"], json!("preflight"));
    assert_eq!(value["outcome"], json!("not_created"));

    // F7: instance exists but server.token is missing → preflight fetch fails.
    let bare = TempHome::new("launch-no-token");
    let bare_paths = bare.paths();
    bare.write_config(&json!({"launch": "api"}));
    let server_for_bare = FakeServer::start(|_req: FakeRequest| FakeResponse::ok_data(json!({})));
    bare.add_instance("fake.json", server_for_bare.port, now_ms());
    let options = opts("sess_x", &project, "无 token");
    let r = launch_kimi_session(&bare_paths, &options, None).expect("launch");
    assert_eq!(r.outcome.as_deref(), Some("not_created"));
    assert!(
        r.error
            .as_deref()
            .unwrap()
            .starts_with("读取会话信息失败：缺少鉴权文件 ")
    );
    assert!(
        r.error
            .as_deref()
            .unwrap()
            .ends_with("，无法调用本地 API。")
    );

    // F7b: provided session_info passes preflight, then create fails without a token (unknown).
    let options = LaunchOptions {
        session_info: Some(&info),
        ..opts("sess_p", &project, "无 token 创建")
    };
    let r = launch_kimi_session(&bare_paths, &options, None).expect("launch");
    assert_eq!(r.outcome.as_deref(), Some("unknown"));
    assert!(r.error.as_deref().unwrap().contains("缺少鉴权文件 "));
    assert_eq!(server_for_bare.calls().len(), 0);

    // Launch preflight rejects a source session with no model.
    let no_model_home = TempHome::new("launch-no-model");
    let no_model_paths = no_model_home.paths();
    no_model_home.write_config(&json!({"launch": "api"}));
    no_model_home.write_token("test-token");
    let server_nm = FakeServer::start(|_req: FakeRequest| FakeResponse::ok_data(json!({})));
    no_model_home.add_instance("fake.json", server_nm.port, now_ms());
    let info_nm = json!({"id": "sess_nm", "title": "T", "agent_config": null});
    let options = LaunchOptions {
        session_info: Some(&info_nm),
        ..opts("sess_nm", &project, "无模型")
    };
    let r = launch_kimi_session(&no_model_paths, &options, None).expect("launch");
    assert_eq!(r.outcome.as_deref(), Some("not_created"));
    assert_eq!(
        r.error.as_deref(),
        Some(
            "旧会话 sess_nm 无法确定有效模型：agent_config.model 与 wire 实际模型均为空，拒绝裸跑新会话。"
        )
    );
    assert_eq!(server_nm.calls().len(), 0);
}

#[test]
fn l06_fault_f1_f3_launch_timeouts_and_resets() {
    let fx = L06Fixture::new("f1-f3");
    let home = &fx.home;
    let paths = fx.paths();
    home.write_config(&json!({"launch": "api", "api_attempts": 2, "api_timeout_ms": 100}));
    home.write_token("test-token");
    let project = fx.project.clone();
    let project_h = project.clone();
    let mode = Arc::new(Mutex::new(String::from("ok")));
    let mode_h = Arc::clone(&mode);
    let creates = Arc::new(AtomicUsize::new(0));
    let prompts = Arc::new(AtomicUsize::new(0));
    let creates_h = Arc::clone(&creates);
    let prompts_h = Arc::clone(&prompts);
    let server = FakeServer::start(move |req: FakeRequest| {
        let m = mode_h.lock().unwrap().clone();
        if req.method == "GET" && req.path.starts_with("/api/v1/sessions/") {
            return FakeResponse::ok_data(json!({
                "id": "sess_f1", "status": "idle", "last_prompt": "",
                "agent_config": {"model": "test/model"},
                "metadata": {"cwd": project_h},
            }));
        }
        if req.method == "POST" && req.path == "/api/v1/sessions" {
            creates_h.fetch_add(1, Ordering::SeqCst);
            match m.as_str() {
                "create-timeout" => FakeResponse::DelayedJson {
                    delay_ms: 300,
                    status: 200,
                    body: json!({"code": 0, "data": {"id": "s_t", "workspace_id": "ws_good"}}),
                },
                "drop-create" => FakeResponse::Destroy,
                _ => FakeResponse::ok_data(json!({"id": "s_t", "workspace_id": "ws_good"})),
            }
        } else if req.method == "POST" && req.path.ends_with("/profile") {
            FakeResponse::ok_data(json!({}))
        } else if req.method == "POST" && req.path.ends_with("/prompts") {
            prompts_h.fetch_add(1, Ordering::SeqCst);
            match m.as_str() {
                "prompt-timeout" => FakeResponse::DelayedJson {
                    delay_ms: 300,
                    status: 200,
                    body: json!({"code": 0, "data": {"status": "queued"}}),
                },
                "drop-prompt" => FakeResponse::Destroy,
                _ => FakeResponse::ok_data(json!({"status": "queued"})),
            }
        } else {
            FakeResponse::business_fail(404, "not found")
        }
    });
    home.add_instance("fake.json", server.port, now_ms());
    let info = json!({
        "id": "sess_f1", "title": "T",
        "agent_config": {"model": "test/model", "permission_mode": "auto"},
        "workspace_id": "ws_good",
    });
    let run = |m: &str| -> lh_core::api::LaunchResult {
        *mode.lock().unwrap() = m.to_string();
        let options = LaunchOptions {
            session_info: Some(&info),
            handoff_id: Some("h_fault"),
            ..opts("sess_f1", &project, "故障测试")
        };
        launch_kimi_session(&paths, &options, None).expect("launch")
    };

    // F1: create delayed beyond timeout → unknown, exactly one create, no hang.
    let before = creates.load(Ordering::SeqCst);
    let started = Instant::now();
    let r = run("create-timeout");
    assert!(started.elapsed().as_millis() < 2000);
    assert!(!r.ok);
    assert_eq!(r.outcome.as_deref(), Some("unknown"));
    assert_eq!(
        r.error.as_deref(),
        Some(
            "接力启动在第 1 次尝试后停止（fail-closed）：请求超时（100ms）：POST /api/v1/sessions"
        )
    );
    assert_eq!(
        creates.load(Ordering::SeqCst) - before,
        1,
        "no duplicate create on timeout"
    );
    assert!(r.partial_session_id.is_none());

    // F1: prompt delayed beyond timeout → status check cannot prove acceptance → needs_recovery.
    let before_p = prompts.load(Ordering::SeqCst);
    let started = Instant::now();
    let r = run("prompt-timeout");
    assert!(started.elapsed().as_millis() < 2000);
    assert!(!r.ok, "{}", r.to_value());
    assert_eq!(r.outcome.as_deref(), Some("needs_recovery"));
    assert_eq!(r.partial_session_id.as_deref(), Some("s_t"));
    assert_eq!(
        r.error.as_deref(),
        Some(
            "接力启动在第 1 次尝试后停止（fail-closed）：请求超时（100ms）：POST /api/v1/sessions/s_t/prompts"
        )
    );
    assert_eq!(
        prompts.load(Ordering::SeqCst) - before_p,
        1,
        "no duplicate prompt on timeout"
    );

    // F3: connection reset on create / prompt.
    let before = creates.load(Ordering::SeqCst);
    let r = run("drop-create");
    assert_eq!(creates.load(Ordering::SeqCst) - before, 1);
    assert_eq!(r.outcome.as_deref(), Some("unknown"));
    assert_eq!(
        r.error.as_deref(),
        Some("接力启动在第 1 次尝试后停止（fail-closed）：连接在响应头完成前关闭")
    );
    let before_p = prompts.load(Ordering::SeqCst);
    let r = run("drop-prompt");
    assert_eq!(prompts.load(Ordering::SeqCst) - before_p, 1);
    assert_eq!(r.outcome.as_deref(), Some("needs_recovery"));
    assert_eq!(
        r.error.as_deref(),
        Some("接力启动在第 1 次尝试后停止（fail-closed）：连接在响应头完成前关闭")
    );
    assert_eq!(r.partial_session_id.as_deref(), Some("s_t"));

    // Sanity: the happy mode still works with this home.
    let ok = run("ok");
    assert!(ok.ok, "{}", ok.to_value());
}
