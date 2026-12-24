mod l06_support;
mod l07_support;

use std::sync::{Arc, Mutex};
use std::thread;

use l07_support::tool_request_window_switch;
use lh_core::tools::{tool_adopt_handoff, tool_get_context_status};
use lh_core::{UpdateOptions, register_session, update_state_try};
use serde_json::{Value, json};

use l06_support::{
    FakeRequest, FakeResponse, FakeServer, L06Fixture, Section18State, add_registered_session,
    api_args, append_main_wire, default_archive, default_goal_id, err_text, mk_session, now_ms,
    overwrite_main_wire, record_adopt_call, record_switch_call, start_section18_server, wait_until,
    with_extra,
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
fn dry_run_view(paths: &lh_core::Paths, sid: &str) -> Value {
    let loaded = lh_core::load_state(paths).unwrap();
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

fn section18_fixture(tag: &str) -> (L06Fixture, FakeServer, Arc<Mutex<Section18State>>) {
    let fx = L06Fixture::new(tag);
    fx.enable_api(1);
    let (server, state) = start_section18_server(&fx.paths(), &fx.project);
    fx.home
        .add_instance("dogwang-regression.json", server.port, now_ms());
    (fx, server, state)
}

fn session_with_wire(fx: &L06Fixture, id: &str) {
    mk_session(&fx.home, id, &fx.project, Some(1000));
    add_registered_session(&fx.home, id, &fx.project);
}

fn revive_via_user_prompt(fx: &L06Fixture, session_id: &str) {
    let paths = fx.paths();
    let result = update_state_try(
        &paths,
        &UpdateOptions {
            timeout_ms: None,
            required: true,
        },
        |s| -> lh_core::Result<()> {
            register_session(
                s,
                &paths,
                session_id,
                None,
                "user-prompt-submit",
                "disk",
                now_ms(),
            )
        },
    );
    assert!(result.is_ok(), "revive failed: {result:?}");
}

#[test]
fn l06_switch_api_dry_run_preflight_255_257_and_cwd_field() {
    let (fx, server, state) = section18_fixture("dryrun");
    let home = &fx.home;
    let paths = fx.paths();

    // 255: agent_config missing → dry-run resolves the wire model, creates nothing.
    let wire_source = "session_api_wire_model";
    session_with_wire(&fx, wire_source);
    let dry_args = with_extra(
        api_args(wire_source, "wire 有效模型 dry-run"),
        json!({"dry_run": true}),
    );
    record_switch_call(home, wire_source, &dry_args);
    let before_create = state.lock().unwrap().created_count;
    let state_before_dry = dry_run_view(&paths, wire_source);
    let out = tool_request_window_switch(&paths, &dry_args).expect("dry-run ok");
    assert_eq!(
        dry_run_view(&paths, wire_source),
        state_before_dry,
        "dry-run must only record sessions[sid].dry_run (R09), nothing else"
    );
    let raw_after_dry: Value =
        serde_json::from_str(&std::fs::read_to_string(home.state_path()).unwrap()).unwrap();
    assert!(
        raw_after_dry["sessions"][wire_source]["dry_run"]["prompt_revision"]
            .as_str()
            .is_some_and(|s| s.starts_with("sha256:"))
    );
    assert_eq!(out["ok"], json!(true));
    assert_eq!(out["dry_run"], json!(true));
    assert_eq!(out["mode"], json!("api"));
    assert_eq!(out["clipboard_set"], json!(false));
    assert_eq!(out["handoff_file"], Value::Null);
    assert_eq!(out["caller_agent"], json!("main"));
    assert!(out["handoff_id"].as_str().unwrap().starts_with("h_"));
    let preflight = &out["preflight"];
    assert_eq!(
        keys_of(preflight),
        sorted_keys(&["checked", "server", "model", "model_source", "cwd_field"])
    );
    assert_eq!(preflight["checked"], json!(true));
    assert_eq!(preflight["server"], json!(true));
    assert_eq!(preflight["model"], json!("test/model"));
    assert_eq!(preflight["model_source"], json!("wire"));
    assert_eq!(preflight["cwd_field"], json!("cwd"));
    assert_eq!(state.lock().unwrap().created_count, before_create);
    let st = home.state();
    assert!(st.handoffs.is_empty());
    assert_eq!(st.sessions[wire_source].status.as_str(), "active");
    assert!(!fx.relay_dir().exists());
    let wire_warning = "来源会话未暴露 agent_config.model；已按主 wire 最新模型证据 test/model（modelAlias）建窗。";
    let warnings = out["relay_package"]["warnings"].as_array().unwrap();
    assert!(warnings.iter().any(|w| w == wire_warning), "{warnings:?}");
    assert_eq!(
        out["next_steps"][0],
        json!(
            "这是演练：未写交接文件、未进入交班预留、未改交班状态或目标绑定、未启动新会话/窗口；可能回收已终止子代理标记并写日志。本地服务、来源会话与有效模型的只读预检已通过；不代表后续创建请求必然成功。"
        )
    );
    assert_eq!(
        out["next_steps"][1],
        json!("提示词未写入剪贴板；请使用 handoff_preview 或正式交接生成的文件。")
    );
    assert!(
        out["handoff_preview"]
            .as_str()
            .unwrap()
            .contains("wire 有效模型 dry-run")
    );
    assert_eq!(
        server
            .calls()
            .iter()
            .filter(|c| c.method == "POST" && c.path == "/api/v1/sessions")
            .count(),
        0
    );

    // 257: no model anywhere → dry-run refuses with 有效模型 and leaves state untouched.
    let no_model_source = "session_api_no_model";
    mk_session(home, no_model_source, &fx.project, Some(1000));
    overwrite_main_wire(
        home,
        no_model_source,
        &format!(
            "{}\n",
            json!({"type": "token_counting.measured", "tokens": 1000, "time": now_ms()})
        ),
    );
    add_registered_session(home, no_model_source, &fx.project);
    let no_model_args = with_extra(
        api_args(no_model_source, "完全无模型时预检拒绝"),
        json!({"dry_run": true}),
    );
    record_switch_call(home, no_model_source, &no_model_args);
    let handoffs_before = home.state().handoffs.len();
    let state_bytes_before_preflight_fail = std::fs::read(home.state_path()).unwrap();
    let failure = err_text(tool_request_window_switch(&paths, &no_model_args));
    assert_eq!(
        std::fs::read(home.state_path()).unwrap(),
        state_bytes_before_preflight_fail,
        "preflight failure must not modify state.json"
    );
    assert_eq!(
        failure,
        "api 交班预检失败：旧会话 session_api_no_model 无法确定有效模型：agent_config.model 与 wire 实际模型均为空，拒绝裸跑新会话。 未进入交班预留，未改交班状态或目标绑定，未创建新会话。"
    );
    assert!(failure.contains("有效模型"));
    assert_eq!(home.state().handoffs.len(), handoffs_before);
    assert_eq!(state.lock().unwrap().created_count, before_create);
    assert!(!fx.relay_dir().exists());

    // cwd_field three states: metadata.cwd / cwd / disk.
    let cwd_home = L06Fixture::new("cwd-field");
    cwd_home.enable_api(1);
    let cwd_project = cwd_home.project.clone();
    let field_mode = Arc::new(Mutex::new(String::from("metadata")));
    let fm = Arc::clone(&field_mode);
    let proj_h = cwd_project.clone();
    let cwd_server = FakeServer::start(move |req: FakeRequest| {
        if req.method == "GET" && req.path.starts_with("/api/v1/sessions/") {
            let mode = fm.lock().unwrap().clone();
            let mut data = serde_json::Map::new();
            data.insert("id".into(), json!("sess_cwd_field"));
            data.insert("title".into(), json!("T"));
            data.insert(
                "agent_config".into(),
                json!({"model": "test/model", "permission_mode": "auto"}),
            );
            match mode.as_str() {
                "metadata" => {
                    data.insert("metadata".into(), json!({"cwd": proj_h}));
                }
                "cwd" => {
                    data.insert("cwd".into(), json!(proj_h));
                }
                _ => {}
            }
            return FakeResponse::ok_data(Value::Object(data));
        }
        FakeResponse::business_fail(404, "not found")
    });
    cwd_home
        .home
        .add_instance("fake.json", cwd_server.port, now_ms());
    session_with_wire(&cwd_home, "sess_cwd_field");
    for (mode, expected) in [
        ("metadata", "metadata.cwd"),
        ("cwd", "cwd"),
        ("disk", "disk"),
    ] {
        *field_mode.lock().unwrap() = mode.to_string();
        let args = with_extra(
            api_args("sess_cwd_field", "cwd_field 测试"),
            json!({"dry_run": true}),
        );
        record_switch_call(&cwd_home.home, "sess_cwd_field", &args);
        let out = tool_request_window_switch(&cwd_home.paths(), &args).expect("dry-run");
        assert_eq!(
            out["preflight"]["cwd_field"],
            json!(expected),
            "mode={mode}"
        );
        assert_eq!(out["preflight"]["model"], json!("test/model"));
        assert_eq!(out["preflight"]["model_source"], json!("agent_config"));
    }
    assert!(
        !cwd_server
            .calls()
            .iter()
            .any(|c| c.method == "POST" && c.path == "/api/v1/sessions")
    );
}

#[test]
fn l06_switch_api_success_202_to_207() {
    let fx = L06Fixture::new("switch-success");
    let home = &fx.home;
    let paths = fx.paths();
    fx.enable_api(1);
    let project = fx.project.clone();
    let project_h = project.clone();
    let last_prompt = Arc::new(Mutex::new(String::new()));
    let last_prompt_h = Arc::clone(&last_prompt);
    let server = FakeServer::start(move |req: FakeRequest| {
        if req.method == "GET" && req.path == "/api/v1/workspaces" {
            return FakeResponse::ok_data(json!({"items": [{"id": "ws_good"}]}));
        }
        if req.method == "GET" && req.path.starts_with("/api/v1/sessions/") {
            let last = last_prompt_h.lock().unwrap().clone();
            return FakeResponse::ok_data(json!({
                "id": "session_api_source", "title": "API源会话",
                "agent_config": {"model": "test/model", "permission_mode": "auto"},
                "workspace_id": "ws_good", "metadata": {"cwd": project_h}, "status": "idle",
                "last_prompt": last,
            }));
        }
        if req.method == "POST" && req.path == "/api/v1/sessions" {
            return FakeResponse::ok_data(
                json!({"id": "session_api_target", "workspace_id": "ws_good"}),
            );
        }
        if req.method == "POST" && req.path.ends_with("/profile") {
            return FakeResponse::ok_data(json!({}));
        }
        if req.method == "POST" && req.path.ends_with("/prompts") {
            let parsed = req.json().unwrap_or(Value::Null);
            let text = parsed["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .to_string();
            *last_prompt_h.lock().unwrap() = text;
            return FakeResponse::ok_data(json!({"status": "queued"}));
        }
        FakeResponse::business_fail(404, "not found")
    });
    home.add_instance("fake-negative.json", server.port, now_ms());
    session_with_wire(&fx, "session_api_source");
    append_main_wire(
        home,
        "session_api_source",
        &json!({
            "type": "profile.bind",
            "agentId": "main",
            "modelAlias": "test/model",
            "thinkingEffort": "high",
            "time": now_ms(),
        }),
    );
    let api_goal_args = json!({
        "session_id": "session_api_source", "handoff_prompt": "API 目标接力",
        "goal_id": "goal_API", "goal_title": "API目标", "goal_objective": "验证目标预注册",
        "required_capabilities": "- Skill: test-skill", "user_directives": "- 验证后暂停",
        "work_line": "production", "handoff_intent": "continue",
    });
    record_switch_call(home, "session_api_source", &api_goal_args);
    let out = tool_request_window_switch(&paths, &api_goal_args).expect("api switch ok");

    // 202: API 交接成功并返回目标身份
    assert_eq!(out["ok"], json!(true));
    assert_eq!(out["dry_run"], json!(false));
    assert_eq!(out["mode"], json!("api"));
    assert_eq!(out["caller_agent"], json!("main"));
    assert_eq!(out["clipboard_set"], json!(false));
    let new_session = &out["new_session"];
    assert_eq!(new_session["id"], json!("session_api_target"));
    assert_eq!(out["goal"]["id"], json!("goal_API"));
    assert_eq!(
        keys_of(&out),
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
            "new_session",
            "next_steps",
            "capsule_status",
            "resume_decision",
        ])
    );
    assert_eq!(
        keys_of(new_session),
        sorted_keys(&[
            "id",
            "title",
            "workspace_id",
            "ws_note",
            "model",
            "model_source"
        ])
    );
    assert_eq!(new_session["title"], json!("API目标（接力 1）"));
    assert_eq!(new_session["workspace_id"], json!("ws_good"));
    assert_eq!(new_session["ws_note"], json!("沿用旧会话 workspace"));
    assert_eq!(new_session["model"], json!("test/model"));
    assert_eq!(new_session["model_source"], json!("agent_config"));
    let handoff_id = out["handoff_id"].as_str().unwrap().to_string();
    let record_file = out["record_file"].as_str().unwrap().to_string();
    assert_eq!(out["handoff_file"], json!(record_file));
    assert!(record_file.contains(".lighthouse"));
    assert!(std::path::Path::new(&record_file).is_file());
    assert_eq!(
        keys_of(&out["relay_package"]),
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
    assert_eq!(out["relay_package"]["goal_id"], json!("goal_API"));
    assert_eq!(out["relay_package"]["handoff_id"], json!(handoff_id));
    assert_eq!(out["relay_package"]["work_line"], json!("production"));
    assert_eq!(out["relay_package"]["handoff_intent"], json!("continue"));
    assert_eq!(out["relay_package"]["warnings"], json!([]));
    assert_eq!(
        out["next_steps"],
        json!([
            "新会话「API目标（接力 1）」已自动创建并注入接力包（id=session_api_target），无需 Ctrl+V。",
            "接力包已包含所需能力与用户长期指令。",
            "新会话首条回复应逐项确认：所需能力是否齐全、用户长期指令是否复述；缺项它会先问用户。",
            "监视目标会在新会话首次非心跳事件时自动切过去（交接状态已提前登记）。",
            "旧窗口现在可以收工：把收尾做完，然后结束回合。",
        ])
    );

    // 203: create 后已注册目标会话及目标ID
    let st = home.state();
    let target = st
        .sessions
        .get("session_api_target")
        .expect("target session");
    assert_eq!(target.goal_id(), Some("goal_API"));
    assert_eq!(
        target.get_extra("activation_status"),
        Some(&json!("delivered"))
    );
    assert_eq!(
        st.goals["goal_API"].get("last_session_id"),
        Some(&json!("session_api_target"))
    );
    // 204: API 新目标与接力会话继承同一独立档案
    let expected_archive = default_archive(&project, "goal_API");
    assert_eq!(out["goal"]["archive_path"], json!(expected_archive));
    assert_eq!(
        target.get_extra("goal_archive"),
        Some(&json!(expected_archive))
    );
    assert_eq!(
        st.goals["goal_API"].get("archive_path"),
        Some(&json!(expected_archive))
    );
    // 205: 审计记录准确标记 delivered 与目标会话
    let record_text = std::fs::read_to_string(&record_file).unwrap();
    assert!(record_text.contains("交接状态：delivered"), "{record_text}");
    assert!(record_text.contains("<!-- 目标会话：session_api_target -->"));
    assert!(record_text.contains(&format!("<!-- 交接ID：{handoff_id} -->")));
    // 206: 实际 prompt 含本窗口 session_id 与交接ID
    let prompt_text = last_prompt.lock().unwrap().clone();
    assert!(prompt_text.contains("目标会话ID（即本窗口 session_id）：session_api_target"));
    assert!(prompt_text.contains(&format!("交接ID：{handoff_id}")));
    // 207: 无钩子/无 wire 时仍能按 goal_id 找到新会话
    let status = tool_get_context_status(&paths, &json!({"goal_id": "goal_API"}))
        .expect("get_context_status by goal_id");
    assert_eq!(status["session_id"], json!("session_api_target"));
    assert_eq!(status["status"], json!("unknown"));

    // state record fields for api
    assert_eq!(st.handoffs.len(), 1);
    let h = &st.handoffs[0];
    assert_eq!(h.get("method"), Some(&json!("api")));
    assert_eq!(h.get("status"), Some(&json!("launched")));
    assert_eq!(h.get("to"), Some(&json!("session_api_target")));
    assert_eq!(h.get("handoff_file"), Some(&json!(record_file)));
    assert_eq!(h.get("record_file"), Some(&json!(record_file)));
    assert_eq!(h.get("workspace_id"), Some(&json!("ws_good")));
    assert_eq!(h.get("warnings"), Some(&json!([])));
    assert_eq!(
        st.sessions["session_api_source"].status.as_str(),
        "handed_off"
    );
    assert_eq!(
        st.sessions["session_api_source"].get_extra("handoff_owner"),
        Some(&json!(handoff_id))
    );
    // No consume file is written in api mode.
    assert!(!fx.consume_path().exists());
    let log_text = home.monitor_log();
    assert!(
        log_text.contains(&format!(
            "window switch: api from= session_api_source to= session_api_target cwd= {} caps= true dirs= true warnings= 0",
            project
        )),
        "{log_text}"
    );
    assert!(
        log_text.contains(
            "launchKimiSession ok: session_api_target API目标（接力 1） model= test/model cwd= "
        ),
        "{log_text}"
    );
    assert!(log_text.contains("沿用旧会话 workspace | recovered= false"));
}

#[test]
fn l06_switch_api_wire_model_formal_256() {
    let fx = L06Fixture::new("switch-wire");
    let home = &fx.home;
    let paths = fx.paths();
    fx.enable_api(1);
    let project = fx.project.clone();
    let project_h = project.clone();
    let profile_bodies = Arc::new(Mutex::new(Vec::<Value>::new()));
    let pb = Arc::clone(&profile_bodies);
    let pb_h = Arc::clone(&profile_bodies);
    let server = FakeServer::start(move |req: FakeRequest| {
        if req.method == "GET" && req.path.starts_with("/api/v1/sessions/") {
            return FakeResponse::ok_data(json!({
                "id": "session_api_wire_model", "title": "嵌套项目事故回归",
                "agent_config": null, "workspace_id": "ws_good", "cwd": project_h,
                "status": "idle", "last_prompt": "",
            }));
        }
        if req.method == "POST" && req.path == "/api/v1/sessions" {
            return FakeResponse::ok_data(
                json!({"id": "session_target_wire", "workspace_id": "ws_good"}),
            );
        }
        if req.method == "POST" && req.path.ends_with("/profile") {
            let parsed = req.json().unwrap_or(Value::Null);
            pb_h.lock().unwrap().push(parsed["agent_config"].clone());
            return FakeResponse::ok_data(json!({}));
        }
        if req.method == "POST" && req.path.ends_with("/prompts") {
            return FakeResponse::ok_data(json!({"status": "queued"}));
        }
        FakeResponse::business_fail(404, "not found")
    });
    home.add_instance("fake.json", server.port, now_ms());
    let source = "session_api_wire_model";
    session_with_wire(&fx, source);
    let args = api_args(source, "wire 有效模型正式交班");
    record_switch_call(home, source, &args);
    let out = tool_request_window_switch(&paths, &args).expect("formal api switch");
    // 256: agent_config 缺失不再阻断已知实际模型的 API 交班
    assert_eq!(out["new_session"]["id"], json!("session_target_wire"));
    assert_eq!(out["new_session"]["model"], json!("test/model"));
    assert_eq!(out["new_session"]["model_source"], json!("wire"));
    assert_eq!(
        out["new_session"]["title"],
        json!("嵌套项目事故回归（接力 1）")
    );
    let warning = "来源会话未暴露 agent_config.model；已按主 wire 最新模型证据 test/model（modelAlias）建窗。";
    let warnings = out["relay_package"]["warnings"].as_array().unwrap();
    assert!(warnings.iter().any(|w| w == warning), "{warnings:?}");
    assert!(
        pb.lock()
            .unwrap()
            .iter()
            .any(|cfg| cfg["model"] == json!("test/model")),
        "{:?}",
        pb.lock().unwrap()
    );
    let st = home.state();
    let rec = st
        .handoffs
        .iter()
        .find(|h| h.get("goal_id") == Some(&json!(default_goal_id(source))))
        .unwrap();
    let recorded_warnings = rec.get("warnings").unwrap().as_array().unwrap();
    assert!(recorded_warnings.iter().any(|w| w == warning));
    let relay_note = out["next_steps"][1].as_str().unwrap();
    assert!(relay_note.starts_with("注意：接力包有警告（"));
    assert!(relay_note.contains(warning));
}

#[test]
fn l06_section18_preflight_failure_and_adopt_258_259() {
    let (fx, server, state) = section18_fixture("18-258");
    let home = &fx.home;
    let paths = fx.paths();
    let no_model_source = "session_api_no_model";
    mk_session(home, no_model_source, &fx.project, Some(1000));
    overwrite_main_wire(
        home,
        no_model_source,
        &format!(
            "{}\n",
            json!({"type": "token_counting.measured", "tokens": 1000, "time": now_ms()})
        ),
    );
    add_registered_session(home, no_model_source, &fx.project);
    let no_model_formal_args = api_args(no_model_source, "无有效模型正式失败需人工记录");
    record_switch_call(home, no_model_source, &no_model_formal_args);
    let err = err_text(tool_request_window_switch(&paths, &no_model_formal_args));
    // 258: 正式预检失败留下 not_created 审计且不改来源目标
    let st = home.state();
    let record = st
        .handoffs
        .iter()
        .find(|h| {
            h.get("from") == Some(&json!(no_model_source))
                && h.get("status") == Some(&json!("failed"))
        })
        .expect("failed handoff record")
        .clone();
    let record_id = record
        .get("id")
        .and_then(Value::as_str)
        .unwrap()
        .to_string();
    let record_file = record
        .get("record_file")
        .and_then(Value::as_str)
        .unwrap()
        .to_string();
    assert_eq!(record.get("launch_outcome"), Some(&json!("not_created")));
    assert_eq!(record.get("method"), Some(&json!("api")));
    assert_eq!(record.get("handoff_file"), Some(&json!(record_file)));
    assert!(std::path::Path::new(&record_file).is_file());
    assert_eq!(
        st.sessions[no_model_source].goal_id(),
        Some(default_goal_id(no_model_source).as_str())
    );
    assert!(err.contains(&format!("交接ID：{record_id}")), "{err}");
    assert!(err.contains("来源会话身份与状态已恢复"), "{err}");
    assert!(
        err.contains("（明确未创建目标会话；人工兜底可使用本条正式交接ID，勿使用 dry-run ID）"),
        "{err}"
    );
    assert!(
        err.contains("来源会话未暴露")
            || err.contains("旧会话 session_api_no_model 无法确定有效模型")
    );
    assert!(err.contains("旧会话 session_api_no_model 无法确定有效模型：agent_config.model 与 wire 实际模型均为空，拒绝裸跑新会话。"));
    assert_eq!(state.lock().unwrap().created_count, 0);
    let record_text = std::fs::read_to_string(&record_file).unwrap();
    assert!(record_text.contains("交接状态：failed"), "{record_text}");

    // 259: 新版正式预检失败记录可直接用于人工目标绑定
    let target = "session_preflight_manual_target";
    session_with_wire(&fx, target);
    let adopt_args = json!({
        "session_id": target,
        "handoff_id": record_id,
        "goal_id": record.get("goal_id").cloned().unwrap(),
    });
    record_adopt_call(home, target, &adopt_args);
    let adopted = tool_adopt_handoff(&paths, &adopt_args).expect("adopt preflight failure record");
    assert_eq!(
        adopted["goal"]["id"],
        record.get("goal_id").cloned().unwrap()
    );
    assert_eq!(adopted["record_updated"], json!(true));
    assert_eq!(
        server.calls().iter().filter(|c| c.method == "POST").count(),
        0
    );
}

#[test]
fn l06_section18_create_reject_and_partial_260_to_263() {
    let (fx, _server, state) = section18_fixture("18-260");
    let home = &fx.home;
    let paths = fx.paths();
    let reject_source = "session_api_create_reject";
    session_with_wire(&fx, reject_source);
    let before = home.state();
    let before_sess = before.sessions[reject_source].clone();
    let original_goal = (
        before_sess.goal_id().map(str::to_string),
        before_sess.get_extra("goal_title").cloned(),
        before_sess.get_extra("goal_objective").cloned(),
        before_sess.get_extra("goal_archive").cloned(),
    );
    let reject_args = with_extra(
        api_args(reject_source, "创建前明确失败完整回滚"),
        json!({
            "goal_id": "goal_create_reject",
            "goal_title": "失败不得改绑来源目标",
            "goal_objective": "验证回滚",
        }),
    );
    record_switch_call(home, reject_source, &reject_args);
    state.lock().unwrap().mode = "create-reject".to_string();
    let reject_error = err_text(tool_request_window_switch(&paths, &reject_args));
    let after = home.state();
    let after_sess = &after.sessions[reject_source];
    // 260: 创建前失败后恢复来源会话全部目标字段
    assert_eq!(after_sess.status.as_str(), "active");
    assert_eq!(after_sess.goal_id().map(str::to_string), original_goal.0);
    assert_eq!(after_sess.get_extra("goal_title").cloned(), original_goal.1);
    assert_eq!(
        after_sess.get_extra("goal_objective").cloned(),
        original_goal.2
    );
    assert_eq!(
        after_sess.get_extra("goal_archive").cloned(),
        original_goal.3
    );
    assert!(!after.goals.contains_key("goal_create_reject"));
    assert!(reject_error.contains("新会话/窗口启动失败：接力启动在第 1 次尝试后停止（fail-closed）：本地 API HTTP 400：explicit create rejection。来源会话身份与状态已恢复"), "{reject_error}");
    // 261: 明确创建拒绝记录为 not_created 而非结果不明
    let rejected_record = after
        .handoffs
        .iter()
        .find(|h| {
            h.get("from") == Some(&json!(reject_source))
                && h.get("goal_id") == Some(&json!("goal_create_reject"))
        })
        .expect("rejected record")
        .clone();
    assert_eq!(rejected_record.get("status"), Some(&json!("failed")));
    assert_eq!(
        rejected_record.get("launch_outcome"),
        Some(&json!("not_created"))
    );
    assert!(
        reject_error
            .contains("（明确未创建目标会话；人工兜底可使用本条正式交接ID，勿使用 dry-run ID）")
    );
    assert_eq!(state.lock().unwrap().created_count, 1);

    // 262/263: partial creation (profile failure after create) → needs_recovery + registration kept.
    let partial_args = with_extra(
        api_args(reject_source, "创建后失败保留目标注册"),
        json!({
            "goal_id": "goal_partial_created",
            "goal_title": "部分创建目标",
            "goal_objective": "验证恢复边界",
        }),
    );
    record_switch_call(home, reject_source, &partial_args);
    state.lock().unwrap().mode = "profile-reject".to_string();
    let partial_error = err_text(tool_request_window_switch(&paths, &partial_args));
    let partial_state = home.state();
    let partial_record = partial_state
        .handoffs
        .iter()
        .find(|h| {
            h.get("from") == Some(&json!(reject_source))
                && h.get("goal_id") == Some(&json!("goal_partial_created"))
        })
        .expect("partial record")
        .clone();
    let partial_target = partial_record
        .get("to")
        .and_then(Value::as_str)
        .expect("partial to")
        .to_string();
    // 262: 创建后失败仍恢复来源目标且保留目标会话注册
    assert_eq!(
        partial_state.sessions[reject_source]
            .goal_id()
            .map(str::to_string),
        original_goal.0
    );
    assert_eq!(
        partial_state.sessions[reject_source].status.as_str(),
        "active"
    );
    assert_eq!(
        partial_state.sessions[&partial_target].goal_id(),
        Some("goal_partial_created")
    );
    assert_eq!(
        partial_state.goals["goal_partial_created"].get("last_session_id"),
        Some(&json!(partial_target))
    );
    // 263: 创建后失败明确标记 needs_recovery
    assert_eq!(partial_record.get("status"), Some(&json!("failed")));
    assert_eq!(
        partial_record.get("launch_outcome"),
        Some(&json!("needs_recovery"))
    );
    assert!(partial_error.contains("本地 API HTTP 500：profile rejected after create"));
    assert!(partial_error.contains(&format!("（目标会话 {partial_target} 已创建或结果不明；registration_preserved=true；请核实后恢复，勿盲目重试）")), "{partial_error}");
    let expected_profile_calls = 1 + usize::from(cfg!(windows));
    assert_eq!(
        state.lock().unwrap().profile_bodies.len(),
        expected_profile_calls,
        "profile retry count"
    );
    assert!(
        partial_state.sessions[&partial_target]
            .get_extra("handoff_id")
            .is_some()
    );
    assert_eq!(
        partial_state.sessions[&partial_target].get_extra("activation_status"),
        Some(&json!("pending"))
    );
    assert_eq!(
        partial_state.goals["goal_partial_created"].get("title"),
        Some(&json!("部分创建目标"))
    );
}

#[test]
fn l06_section18_unknown_outcome_264() {
    let (fx, _server, state) = section18_fixture("18-264");
    let home = &fx.home;
    let paths = fx.paths();
    for (test_mode, marker) in [
        ("create-500-business", "HTTP500业务错误"),
        ("create-200-business", "HTTP200业务错误"),
    ] {
        let source = format!("session_{test_mode}");
        session_with_wire(&fx, &source);
        let goal_id = format!("goal_{test_mode}");
        let args = with_extra(api_args(&source, marker), json!({"goal_id": goal_id}));
        record_switch_call(home, &source, &args);
        {
            let mut guard = state.lock().unwrap();
            guard.mode = test_mode.to_string();
            guard.mode_source = source.clone();
        }
        let error = err_text(tool_request_window_switch(&paths, &args));
        let after = home.state();
        let record = after
            .handoffs
            .iter()
            .find(|h| {
                h.get("from") == Some(&json!(source)) && h.get("goal_id") == Some(&json!(goal_id))
            })
            .expect("record");
        // 264: 不得误标 not_created
        assert_eq!(
            record.get("launch_outcome"),
            Some(&json!("unknown")),
            "mode={test_mode} err={error}"
        );
        assert!(
            record.get("to").is_none_or(Value::is_null),
            "mode={test_mode} to={:?}",
            record.get("to")
        );
        assert!(after.sessions.contains_key(&source));
        assert!(!after.goals.contains_key(&goal_id));
        assert!(
            error.contains("（创建结果不明；请先查看会话列表，勿盲目重试）"),
            "{error}"
        );
        match test_mode {
            "create-500-business" => {
                assert!(
                    error.contains("本地 API HTTP 500：server outcome unknown"),
                    "{error}"
                );
            }
            _ => {
                assert!(
                    error.contains("本地 API 错误 49999：business outcome unknown"),
                    "{error}"
                );
            }
        }
    }
}

#[test]
fn l06_section18_audit_delete_265() {
    let (fx, _server, state) = section18_fixture("18-265");
    let home = &fx.home;
    let paths = fx.paths();
    let audit_source = "session_audit_delete_rollback";
    session_with_wire(&fx, audit_source);
    let original_goal = home.state().sessions[audit_source]
        .goal_id()
        .map(str::to_string);
    let args = with_extra(
        api_args(audit_source, "审计删除仍回滚"),
        json!({"goal_id": "goal_audit_delete_rollback"}),
    );
    record_switch_call(home, audit_source, &args);
    {
        let mut guard = state.lock().unwrap();
        guard.mode = "create-reject-delete-audit".to_string();
        guard.mode_source = audit_source.to_string();
    }
    let error = err_text(tool_request_window_switch(&paths, &args));
    let after = home.state();
    // 265: 审计记录删除不得阻断来源身份回滚
    assert_eq!(after.sessions[audit_source].status.as_str(), "active");
    assert_eq!(
        after.sessions[audit_source].goal_id().map(str::to_string),
        original_goal
    );
    assert!(!after.goals.contains_key("goal_audit_delete_rollback"));
    assert!(error.contains("来源会话身份与状态已恢复"), "{error}");
    // The server removed the audit file containing the marker during create.
    let relay_dir = fx.relay_dir();
    if let Ok(entries) = std::fs::read_dir(&relay_dir) {
        for entry in entries.flatten() {
            let text = std::fs::read_to_string(entry.path()).unwrap_or_default();
            assert!(
                !text.contains("审计删除仍回滚"),
                "audit record should have been deleted by the fake server"
            );
        }
    }
}

#[test]
fn l06_section18_revive_266() {
    let (fx, _server, state) = section18_fixture("18-266");
    let home = &fx.home;
    let paths = fx.paths();
    let revive_source = "session_revive_during_create";
    session_with_wire(&fx, revive_source);
    let original_goal = home.state().sessions[revive_source]
        .goal_id()
        .map(str::to_string);
    let args = with_extra(
        api_args(revive_source, "创建期间旧窗复活后失败"),
        json!({"goal_id": "goal_revive_during_create"}),
    );
    record_switch_call(home, revive_source, &args);
    {
        let mut guard = state.lock().unwrap();
        guard.mode = "create-reject-revive".to_string();
        guard.mode_source = revive_source.to_string();
    }
    let error = err_text(tool_request_window_switch(&paths, &args));
    let after = home.state();
    // 266: 旧窗在创建期间复活后失败仍恢复目标字段
    assert_eq!(after.sessions[revive_source].status.as_str(), "active");
    assert_eq!(
        after.sessions[revive_source].goal_id().map(str::to_string),
        original_goal
    );
    assert!(!after.goals.contains_key("goal_revive_during_create"));
    assert!(error.contains("明确未创建目标会话"), "{error}");
    assert!(
        after.sessions[revive_source]
            .get_extra("handoff_owner")
            .is_none_or(|v| v.is_null())
    );
}

#[test]
fn l06_section18_concurrent_update_267() {
    let (fx, _server, state) = section18_fixture("18-267");
    let home = &fx.home;
    let paths = fx.paths();
    let concurrent_source = "session_concurrent_goal_update";
    session_with_wire(&fx, concurrent_source);
    let concurrent_goal_id = home.state().sessions[concurrent_source]
        .goal_id()
        .expect("default goal id")
        .to_string();
    let args = api_args(concurrent_source, "并发目标更新不得被晚到失败覆盖");
    record_switch_call(home, concurrent_source, &args);
    {
        let mut guard = state.lock().unwrap();
        guard.mode = "create-reject-concurrent".to_string();
        guard.mode_source = concurrent_source.to_string();
    }
    let error = err_text(tool_request_window_switch(&paths, &args));
    let after = home.state();
    // 267: 晚到失败回滚不得覆盖并发目标更新
    assert_eq!(
        after.goals[&concurrent_goal_id].get("title"),
        Some(&json!("并发更新标题"))
    );
    assert_eq!(
        after.sessions[concurrent_source].get_extra("goal_title"),
        Some(&json!("并发更新标题"))
    );
    assert_eq!(after.sessions[concurrent_source].status.as_str(), "active");
    assert!(error.contains("目标字段存在后续变更，未覆盖"), "{error}");
}

#[test]
fn l06_section18_missing_handoff_record_268() {
    let (fx, _server, state) = section18_fixture("18-268");
    let home = &fx.home;
    let paths = fx.paths();
    let removed_source = "session_oncreated_record_missing";
    session_with_wire(&fx, removed_source);
    let original_goal = home.state().sessions[removed_source]
        .goal_id()
        .map(str::to_string);
    let args = with_extra(
        api_args(removed_source, "创建后交接记录缺失"),
        json!({"goal_id": "goal_oncreated_missing"}),
    );
    record_switch_call(home, removed_source, &args);
    {
        let mut guard = state.lock().unwrap();
        guard.mode = "create-remove-handoff".to_string();
        guard.mode_source = removed_source.to_string();
    }
    let error = err_text(tool_request_window_switch(&paths, &args));
    let after = home.state();
    // 268: 创建后注册证据缺失时如实报告且仍恢复来源
    assert!(error.contains("registration_preserved=false"), "{error}");
    assert!(error.contains("登记错误：交接 "), "{error}");
    assert!(error.contains(" 在恢复目标注册时被裁剪"), "{error}");
    assert_eq!(
        after.sessions[removed_source].goal_id().map(str::to_string),
        original_goal
    );
    assert!(
        !after
            .sessions
            .values()
            .any(|sess| sess.goal_id() == Some("goal_oncreated_missing")),
        "no session may stay bound to the missing goal"
    );
    assert!(
        after
            .handoffs
            .iter()
            .all(|h| h.get("goal_id") != Some(&json!("goal_oncreated_missing"))),
        "the fake server pruned the handoff record"
    );
    assert!(error.contains(
        "（目标会话 session_api_regression_target_1 已创建或结果不明；registration_preserved=false"
    ));
}

#[test]
fn l06_section18_mcp_disconnect_269_270() {
    let (fx, _server, state) = section18_fixture("18-269");
    let home = &fx.home;
    let paths = fx.paths();
    for disconnect_mode in ["drop-create", "drop-prompt"] {
        let source = format!("session_mcp_{disconnect_mode}");
        let goal_id = format!("goal_mcp_{disconnect_mode}");
        session_with_wire(&fx, &source);
        let original = home.state().sessions[&source].goal_id().map(str::to_string);
        let args = with_extra(
            api_args(&source, &format!("完整MCP {disconnect_mode}")),
            json!({"goal_id": goal_id}),
        );
        record_switch_call(home, &source, &args);
        {
            let mut guard = state.lock().unwrap();
            guard.mode = disconnect_mode.to_string();
            guard.mode_source = source.clone();
        }
        let error = err_text(tool_request_window_switch(&paths, &args));
        let after = home.state();
        let record = after
            .handoffs
            .iter()
            .find(|h| {
                h.get("from") == Some(&json!(source)) && h.get("goal_id") == Some(&json!(goal_id))
            })
            .expect("record")
            .clone();
        if disconnect_mode == "drop-create" {
            // 269: 完整 MCP create 断连后来源恢复且记录 unknown
            assert!(
                error.contains("（创建结果不明；请先查看会话列表，勿盲目重试）"),
                "{error}"
            );
            assert_eq!(record.get("launch_outcome"), Some(&json!("unknown")));
            assert!(record.get("to").is_none_or(Value::is_null));
            assert_eq!(after.sessions[&source].status.as_str(), "active");
            assert_eq!(
                after.sessions[&source].goal_id().map(str::to_string),
                original
            );
            assert!(!after.goals.contains_key(&goal_id));
        } else {
            // 270: 完整 MCP prompt 断连后来源恢复且目标注册保留
            let to = record
                .get("to")
                .and_then(Value::as_str)
                .expect("record.to")
                .to_string();
            assert_eq!(record.get("launch_outcome"), Some(&json!("needs_recovery")));
            assert_eq!(after.sessions[&source].status.as_str(), "active");
            assert_eq!(
                after.sessions[&source].goal_id().map(str::to_string),
                original
            );
            assert_eq!(after.sessions[&to].goal_id(), Some(goal_id.as_str()));
            assert_eq!(
                after.goals[&goal_id].get("last_session_id"),
                Some(&json!(to))
            );
            assert!(error.contains("registration_preserved=true"), "{error}");
        }
    }
}

#[test]
fn l06_section18_cross_handoff_race_271_272() {
    let (fx, _server, state) = section18_fixture("18-271");
    let home = &fx.home;
    let paths = fx.paths();
    let cross_source = "session_cross_handoff_race";
    session_with_wire(&fx, cross_source);
    let h1_args = with_extra(
        api_args(cross_source, "H1 较旧交接迟到失败"),
        json!({"goal_id": "goal_H1_slow_failure", "goal_title": "H1慢失败"}),
    );
    record_switch_call(home, cross_source, &h1_args);
    {
        let mut guard = state.lock().unwrap();
        guard.mode = "cross-handoff".to_string();
        guard.mode_source = cross_source.to_string();
    }
    let paths_h1 = paths.clone();
    let h1_args_clone = h1_args.clone();
    let h1_handle = thread::spawn(move || tool_request_window_switch(&paths_h1, &h1_args_clone));
    wait_until(&paths, 5000, "H1 launching", |s| {
        s.handoffs.iter().any(|h| {
            h.get("goal_id") == Some(&json!("goal_H1_slow_failure"))
                && h.get("status") == Some(&json!("launching"))
        })
    });
    revive_via_user_prompt(&fx, cross_source);
    let h2_args = with_extra(
        api_args(cross_source, "H2 较新交接先成功"),
        json!({"goal_id": "goal_H2_success", "goal_title": "H2快成功"}),
    );
    record_switch_call(home, cross_source, &h2_args);
    let paths_h2 = paths.clone();
    let h2_args_clone = h2_args.clone();
    let h2_handle = thread::spawn(move || tool_request_window_switch(&paths_h2, &h2_args_clone));
    let h1_result = h1_handle.join().expect("h1 thread");
    let h2_result = h2_handle.join().expect("h2 thread");
    assert!(h1_result.is_err(), "{:?}", h1_result);
    assert!(h2_result.is_ok(), "{:?}", h2_result.map(|v| v.to_string()));
    let cross_state = home.state();
    let h1_record = cross_state
        .handoffs
        .iter()
        .find(|h| h.get("goal_id") == Some(&json!("goal_H1_slow_failure")))
        .expect("h1 record")
        .clone();
    let h2_record = cross_state
        .handoffs
        .iter()
        .find(|h| h.get("goal_id") == Some(&json!("goal_H2_success")))
        .expect("h2 record")
        .clone();
    let h2_to = h2_record
        .get("to")
        .and_then(Value::as_str)
        .unwrap()
        .to_string();
    // 271: H2 较新成功交接收拢来源后 H1 迟到失败不得复活旧窗
    assert_eq!(h1_record.get("status"), Some(&json!("failed")));
    assert_eq!(h1_record.get("launch_outcome"), Some(&json!("not_created")));
    assert_eq!(h2_record.get("status"), Some(&json!("launched")));
    assert!(!h2_to.is_empty());
    assert_eq!(
        cross_state.sessions[cross_source].status.as_str(),
        "handed_off"
    );
    assert_eq!(
        cross_state.sessions[cross_source].get_extra("handoff_owner"),
        h2_record.get("id")
    );
    // 272: H1 迟到回滚不影响 H2 目标与目标会话注册
    assert_eq!(
        cross_state.sessions[&h2_to].goal_id(),
        Some("goal_H2_success")
    );
    assert_eq!(
        cross_state.goals["goal_H2_success"].get("last_session_id"),
        Some(&json!(h2_to))
    );
    assert_eq!(
        cross_state.sessions[cross_source].goal_id(),
        Some("goal_H2_success")
    );
    assert!(!cross_state.goals.contains_key("goal_H1_slow_failure"));
}

#[test]
fn l06_section18_double_failure_273_274() {
    let (fx, _server, state) = section18_fixture("18-273");
    let home = &fx.home;
    let paths = fx.paths();
    let double_source = "session_double_failure_order";
    session_with_wire(&fx, double_source);
    let double_original = home.state().sessions[double_source]
        .goal_id()
        .map(str::to_string);
    let h1_args = with_extra(
        api_args(double_source, "双失败 H1 先回滚"),
        json!({"goal_id": "goal_H1_double_failure", "goal_title": "H1双失败"}),
    );
    record_switch_call(home, double_source, &h1_args);
    {
        let mut guard = state.lock().unwrap();
        guard.mode = "double-fail".to_string();
        guard.mode_source = double_source.to_string();
    }
    let paths_h1 = paths.clone();
    let h1_args_clone = h1_args.clone();
    let h1_handle = thread::spawn(move || tool_request_window_switch(&paths_h1, &h1_args_clone));
    wait_until(&paths, 5000, "double-fail H1 launching", |s| {
        s.handoffs.iter().any(|h| {
            h.get("goal_id") == Some(&json!("goal_H1_double_failure"))
                && h.get("status") == Some(&json!("launching"))
        })
    });
    revive_via_user_prompt(&fx, double_source);
    let h2_args = with_extra(
        api_args(double_source, "双失败 H2 后回滚"),
        json!({"goal_id": "goal_H2_double_failure", "goal_title": "H2双失败"}),
    );
    record_switch_call(home, double_source, &h2_args);
    let paths_h2 = paths.clone();
    let h2_args_clone = h2_args.clone();
    let h2_handle = thread::spawn(move || tool_request_window_switch(&paths_h2, &h2_args_clone));
    let h1_result = h1_handle.join().expect("h1 thread");
    let h2_result = h2_handle.join().expect("h2 thread");
    let h1_error = err_text(h1_result);
    let h2_error = err_text(h2_result);
    let double_state = home.state();
    let after = &double_state.sessions[double_source];
    // 273: 双失败反向回滚恢复最初目标而非失败 H1 快照
    assert_eq!(after.status.as_str(), "active");
    assert_eq!(after.goal_id().map(str::to_string), double_original);
    assert!(
        after
            .get_extra("handoff_owner")
            .is_none_or(|v| v.is_null() || !lh_core::js::js_truthy(v)),
        "{:?}",
        after.get_extra("handoff_owner")
    );
    assert_ne!(after.goal_id(), Some("goal_H1_double_failure"));
    assert_ne!(after.goal_id(), Some("goal_H2_double_failure"));
    assert!(
        h1_error.contains("本地 API HTTP 400：H1 fails first"),
        "{h1_error}"
    );
    assert!(
        h2_error.contains("本地 API HTTP 400：H2 fails second"),
        "{h2_error}"
    );
    assert_eq!(double_state.current.as_deref(), Some(double_source));
    // 274: 双失败后 G1/G2 新目标注册均清理且交接保留失败审计
    assert!(!double_state.goals.contains_key("goal_H1_double_failure"));
    assert!(!double_state.goals.contains_key("goal_H2_double_failure"));
    let h1_record = double_state
        .handoffs
        .iter()
        .find(|h| h.get("goal_id") == Some(&json!("goal_H1_double_failure")))
        .expect("h1 record");
    let h2_record = double_state
        .handoffs
        .iter()
        .find(|h| h.get("goal_id") == Some(&json!("goal_H2_double_failure")))
        .expect("h2 record");
    assert_eq!(h1_record.get("status"), Some(&json!("failed")));
    assert_eq!(h2_record.get("status"), Some(&json!("failed")));
    assert_eq!(h1_record.get("launch_outcome"), Some(&json!("not_created")));
    assert_eq!(h2_record.get("launch_outcome"), Some(&json!("not_created")));
    let record_files: Vec<String> = double_state
        .handoffs
        .iter()
        .filter(|h| h.get("from") == Some(&json!(double_source)))
        .filter_map(|h| {
            h.get("record_file")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect();
    assert_eq!(record_files.len(), 2);
    for file in record_files {
        assert!(std::path::Path::new(&file).is_file(), "{file}");
    }
}
