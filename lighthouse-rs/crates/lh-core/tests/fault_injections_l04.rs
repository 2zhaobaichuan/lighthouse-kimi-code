//! L04 core-level fault injections: cli launch failure / api preflight (cli dry-run and
//! no-proof gates rewritten for L06/L07), handoff file write failure and rollback, size gate /
//! prompt limits, and the `update_state_try` zero-change guarantee.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

mod l07_support;

use l07_support::{FakeRunner, runtime, tool_request_window_switch, with_stderr, with_stdout};
use lh_core::lock::{UpdateOptions, update_state_try};
use lh_core::paths::{HANDOFF_FILENAME, Paths, join_node_path};
use lh_core::process::Platform;
use lh_core::state::{Session, State, load_state, save_state};
use lh_core::tools::switch::tool_request_window_switch_with;
use serde_json::{Value, json};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// State view that ignores v4 lazy migration defaults (`version`, `goals[].generation`,
/// `handoffs[].generation`, `handoffs[].legacy_unverified`) and the R09 `sessions[sid].dry_run`
/// record, so a dry-run can be asserted to change nothing else. Head fields
/// (`current_handoff_id` / `current_generation` / `head_revision`) and `superseded_by` /
/// `superseded_at` stay in the view so a dry-run that moved them would be caught.
fn dry_run_view(paths: &Paths, sid: &str) -> Value {
    let loaded = load_state(paths).unwrap();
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

const SESSION: &str = "session_l04_fault";
const SWITCH_TOOL: &str = "mcp__plugin-lighthouse_lighthouse-assistant__request_wi_7e90185c";

struct Fixture {
    tmp: PathBuf,
    paths: Paths,
    project: String,
}

impl Fixture {
    fn new(tag: &str, archive: Option<&str>) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp = std::env::temp_dir().join(format!(
            "lh-l04-fault-{tag}-{}-{stamp}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(tmp.join("lighthouse")).unwrap();
        let paths = Paths::new(&tmp);
        std::fs::write(&paths.config_file, json!({"launch": "none"}).to_string()).unwrap();
        std::fs::write(
            paths.config_toml(),
            "default_model = \"test/model\"\n\n[models.\"test/model\"]\nmodel = \"test/model\"\nmax_context_size = 100_000\n",
        )
        .unwrap();
        let project_dir = tmp.join("project");
        std::fs::create_dir_all(project_dir.join(".lighthouse")).unwrap();
        std::fs::write(project_dir.join(".lighthouse").join("enabled"), "").unwrap();
        if let Some(text) = archive {
            std::fs::write(project_dir.join(lh_core::ARCHIVE_FILENAME), text).unwrap();
        }
        let project = project_dir.to_string_lossy().to_string();
        let sess_dir = join_node_path(&paths.sessions_dir(), &["wd_test", SESSION]);
        std::fs::create_dir_all(sess_dir.join("agents").join("main")).unwrap();
        std::fs::write(
            sess_dir.join("state.json"),
            json!({"id": SESSION, "cwd": project}).to_string(),
        )
        .unwrap();
        std::fs::write(
            sess_dir.join("agents").join("main").join("wire.jsonl"),
            format!(
                "{}\n",
                json!({"type": "llm.request", "modelAlias": "test/model"})
            ),
        )
        .unwrap();
        let mut state = State::empty();
        let mut sess = Session::default();
        sess.set_extra("cwd", Value::String(project.clone()));
        sess.set_extra("cwd_source", json!("disk"));
        sess.set_extra("last_seen", json!(now_ms()));
        state.sessions.insert(SESSION.to_string(), sess);
        state.current = Some(SESSION.to_string());
        save_state(&paths, &state).unwrap();
        Self {
            tmp,
            paths,
            project,
        }
    }

    fn record_switch(&self, args: &Value) {
        let record = json!({
            "type": "context.append_loop_event",
            "agentId": "main",
            "event": {
                "type": "tool.call",
                "uuid": "u",
                "turnId": "0",
                "step": 1,
                "toolCallId": "t",
                "name": SWITCH_TOOL,
                "args": args,
            },
            "time": now_ms(),
        });
        let wire = join_node_path(
            &self.paths.sessions_dir(),
            &["wd_test", SESSION, "agents", "main", "wire.jsonl"],
        );
        let mut text = std::fs::read_to_string(&wire).unwrap_or_default();
        text.push_str(&record.to_string());
        text.push('\n');
        std::fs::write(&wire, text).unwrap();
    }

    fn consume_path(&self) -> PathBuf {
        join_node_path(Path::new(&self.project), &[HANDOFF_FILENAME])
    }

    fn relay_dir(&self) -> PathBuf {
        join_node_path(Path::new(&self.project), &[".lighthouse", "relay"])
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.tmp);
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn base_args(prompt: &str) -> Value {
    json!({
        "session_id": SESSION,
        "handoff_prompt": prompt,
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 完成后暂停",
        "work_line": "toolchain",
        "handoff_intent": "await_user",
    })
}

fn err_text(result: lh_core::Result<Value>) -> String {
    match result {
        Ok(v) => panic!("expected error, got {v}"),
        Err(e) => e.message().to_string(),
    }
}

#[test]
fn launch_api_and_cli_fail_closed_state_bytes_unchanged() {
    let fx = Fixture::new(
        "apicli",
        Some(
            "# 档案\n\n## 七 本项目所需能力\n- Skill: test-skill\n\n## 八 用户长期指令与阶段目标\n- 第一阶段\n",
        ),
    );
    // L07：launch=cli 不再在入口 fail-closed。没有主会话调用凭据时在 assert_main_caller
    // 拒绝（零变更）；有凭据时 dry-run 成功（裁剪板禁用 runtime 下 clipboard_set=false）；
    // 正式 cli 路径在下方 api 段之后用注入 FakeRunner 验证失败回滚（不调用真实 PowerShell）。
    // launch=api 进入预检（无实例时预检失败、零变更）。
    std::fs::write(&fx.paths.config_file, json!({"launch": "cli"}).to_string()).unwrap();
    let before = std::fs::read(&fx.paths.state_file).unwrap();
    let mut dry = base_args("api/cli 边界");
    dry["dry_run"] = json!(true);
    let mut formal = base_args("api/cli 边界");
    formal["dry_run"] = json!(false);
    let caller_proof_error = "拒绝交班：已短暂等待 wire.jsonl 落盘，仍无法从会话记录确认本次调用来自主会话。请核对本窗口 session_id 并重试；若这是子代理调用，请停止——子代理不得交班/暂停/绑定灯塔目标。";
    assert_eq!(
        err_text(tool_request_window_switch(&fx.paths, &dry)),
        caller_proof_error
    );
    assert_eq!(
        err_text(tool_request_window_switch(&fx.paths, &formal)),
        caller_proof_error
    );
    assert_eq!(
        err_text(tool_request_window_switch(
            &fx.paths,
            &json!({"session_id": SESSION, "handoff_prompt": ""})
        )),
        "handoff_prompt 不能为空：请传入要在新窗口执行的完整交接提示词。"
    );
    assert_eq!(std::fs::read(&fx.paths.state_file).unwrap(), before);
    assert!(!fx.relay_dir().exists());
    assert!(!fx.consume_path().exists());

    // cli dry-run with caller proof: succeeds; only sessions[sid].dry_run is recorded (R09),
    // no handoff/status/goal change; clipboard stays disabled.
    let state_view_before_dry = dry_run_view(&fx.paths, SESSION);
    fx.record_switch(&dry);
    let dry_out = tool_request_window_switch(&fx.paths, &dry).expect("cli dry-run ok");
    assert_eq!(dry_out["ok"], json!(true));
    assert_eq!(dry_out["dry_run"], json!(true));
    assert_eq!(dry_out["mode"], json!("cli"));
    assert_eq!(dry_out["clipboard_set"], json!(false));
    assert_eq!(
        dry_out["preflight"],
        json!({"checked": true, "server": false})
    );
    assert_eq!(
        dry_out["next_steps"][1],
        json!("提示词未写入剪贴板；请使用 handoff_preview 或正式交接生成的文件。")
    );
    assert_eq!(dry_run_view(&fx.paths, SESSION), state_view_before_dry);
    let dry_state = load_state(&fx.paths).unwrap();
    assert!(
        dry_state.sessions[SESSION]
            .get_extra("dry_run")
            .and_then(|d| d.get("prompt_revision"))
            .and_then(Value::as_str)
            .is_some_and(|s| s.starts_with("sha256:"))
    );
    assert!(!fx.relay_dir().exists());
    assert!(!fx.consume_path().exists());

    std::fs::write(&fx.paths.config_file, json!({"launch": "api"}).to_string()).unwrap();
    let before_api = std::fs::read(&fx.paths.state_file).unwrap();
    fx.record_switch(&dry);
    let api_dry_expected = "api 交班预检失败：未发现运行中的 Kimi Code 本地服务（无新鲜实例心跳）；api 模式已拒绝启动。 未进入交班预留，未改交班状态或目标绑定，未创建新会话。";
    assert_eq!(
        err_text(tool_request_window_switch(&fx.paths, &dry)),
        api_dry_expected
    );
    assert_eq!(
        err_text(tool_request_window_switch(
            &fx.paths,
            &json!({"session_id": SESSION, "handoff_prompt": ""})
        )),
        "handoff_prompt 不能为空：请传入要在新窗口执行的完整交接提示词。"
    );
    assert_eq!(std::fs::read(&fx.paths.state_file).unwrap(), before_api);
    assert!(!fx.relay_dir().exists());
    assert!(!fx.consume_path().exists());
    let state = load_state(&fx.paths).unwrap();
    assert!(state.handoffs.is_empty());
    assert_eq!(state.sessions[SESSION].status.as_str(), "active");

    // api 正式路径：本次不再在入口拒绝，而是走到 launch 预检失败 → not_created。
    fx.record_switch(&formal);
    let formal_error = err_text(tool_request_window_switch(&fx.paths, &formal));
    assert!(
        formal_error.contains(
            "新会话/窗口启动失败：未发现运行中的 Kimi Code 本地服务（无新鲜实例心跳）；api 模式已拒绝启动。。来源会话身份与状态已恢复"
        ),
        "{formal_error}"
    );
    assert!(
        formal_error
            .contains("（明确未创建目标会话；人工兜底可使用本条正式交接ID，勿使用 dry-run ID）"),
        "{formal_error}"
    );
    assert!(fx.relay_dir().exists());
    assert!(!fx.consume_path().exists(), "api 模式不写消费文件");
    let after = load_state(&fx.paths).unwrap();
    assert_eq!(after.sessions[SESSION].status.as_str(), "active");
    assert_eq!(after.handoffs.len(), 1);
    assert_eq!(
        after.handoffs[0].get("status").and_then(Value::as_str),
        Some("failed")
    );
    assert_eq!(
        after.handoffs[0]
            .get("launch_outcome")
            .and_then(Value::as_str),
        Some("not_created")
    );
    assert_eq!(
        after.handoffs[0].get("method").and_then(Value::as_str),
        Some("api")
    );
    assert_eq!(after.handoffs[0].get("to"), Some(&Value::Null));
    // Reserve writes `handoff_file: null`, then prep sets it to recordFile for api mode.
    assert_eq!(
        after.handoffs[0].get("handoff_file"),
        after.handoffs[0].get("record_file")
    );
    assert!(
        after.handoffs[0]
            .get("record_file")
            .is_some_and(Value::is_string)
    );

    // cli 正式路径（L07）：注入 FakeRunner 让 Start-Process 失败 → 回滚、清理消费文件、
    // 记录 method=cli / launch_outcome=unknown，全程不调用真实 PowerShell。
    std::fs::write(&fx.paths.config_file, json!({"launch": "cli"}).to_string()).unwrap();
    fx.record_switch(&formal);
    // First call: findKimiExe PowerShell probe (empty stdout → "kimi"); second: Start-Process fails.
    let fake = FakeRunner::new(vec![
        with_stdout(Some(0), ""),
        with_stderr(Some(1), "boom\r\n"),
    ]);
    let cli_runtime = runtime(Platform::Windows, &fake, true);
    let cli_error = err_text(tool_request_window_switch_with(
        &fx.paths,
        &formal,
        &cli_runtime,
    ));
    assert_eq!(fake.calls().len(), 2);
    assert!(
        cli_error.starts_with(
            "新会话/窗口启动失败：boom。来源会话身份与状态已恢复，消费文件已清理（交接ID：h_"
        ),
        "{cli_error}"
    );
    assert!(cli_error.contains("；审计记录："), "{cli_error}");
    assert!(
        cli_error.contains("；提示词未写入剪贴板，请读取审计记录："),
        "{cli_error}"
    );
    assert!(
        cli_error.ends_with("）（创建结果不明；请先查看会话列表，勿盲目重试）"),
        "{cli_error}"
    );
    assert!(!fx.consume_path().exists(), "cli 失败必须清理消费文件");
    let after_cli = load_state(&fx.paths).unwrap();
    assert_eq!(after_cli.sessions[SESSION].status.as_str(), "active");
    assert_eq!(after_cli.handoffs.len(), 2);
    let cli_rec = after_cli
        .handoffs
        .iter()
        .find(|h| h.get("method") == Some(&json!("cli")))
        .expect("cli handoff record");
    assert_eq!(
        cli_rec.get("status").and_then(Value::as_str),
        Some("failed")
    );
    assert_eq!(
        cli_rec.get("launch_outcome").and_then(Value::as_str),
        Some("unknown")
    );
    assert_eq!(cli_rec.get("error").and_then(Value::as_str), Some("boom"));
    assert!(cli_rec.get("record_file").is_some_and(Value::is_string));
}

#[test]
fn record_file_write_failure_rolls_back_state() {
    let fx = Fixture::new(
        "rollback",
        Some(
            "# 档案\n\n## 七 本项目所需能力\n- Skill: test-skill\n\n## 八 用户长期指令与阶段目标\n- 第一阶段\n",
        ),
    );
    // Put a directory where the consume file would be written: write_consume_file fails.
    std::fs::create_dir_all(fx.consume_path()).unwrap();
    let args = base_args("文件失败回滚");
    fx.record_switch(&args);
    let message = err_text(tool_request_window_switch(&fx.paths, &args));
    assert!(message.starts_with("交接文件准备失败："), "{message}");
    assert!(message.contains("（交接ID：h_"), "{message}");
    assert!(message.contains("；来源会话身份与状态已回滚"), "{message}");
    assert!(!message.contains("状态回滚也失败"), "{message}");

    let state = load_state(&fx.paths).unwrap();
    let sess = &state.sessions[SESSION];
    assert_eq!(sess.status.as_str(), "active");
    assert!(sess.get_extra("handoff_owner").is_none());
    assert_eq!(sess.get_extra("goal_id"), Some(&Value::Null));
    assert_eq!(sess.get_extra("goal_title"), Some(&Value::Null));
    assert_eq!(sess.get_extra("goal_objective"), Some(&Value::Null));
    assert_eq!(sess.get_extra("goal_archive"), Some(&Value::Null));
    assert!(state.goals.is_empty(), "reserved goal removed on rollback");
    assert_eq!(state.current.as_deref(), Some(SESSION));
    assert_eq!(state.handoffs.len(), 1);
    let rec = &state.handoffs[0];
    assert_eq!(rec.get("status"), Some(&json!("failed")));
    assert_eq!(rec.get("launch_outcome"), Some(&json!("not_created")));
    assert_eq!(rec.get("to"), Some(&Value::Null));
    assert_eq!(rec.get("record_file"), Some(&Value::Null));
    assert!(rec.get("failed_at").and_then(Value::as_f64).unwrap() > 0.0);
    let raw_error = rec
        .get("error")
        .and_then(Value::as_str)
        .unwrap()
        .to_string();
    assert!(!raw_error.is_empty());
    assert!(
        message.contains(&raw_error),
        "message={message} raw={raw_error}"
    );
    assert_eq!(
        message,
        format!(
            "交接文件准备失败：{raw_error}（交接ID：{}）；来源会话身份与状态已回滚",
            rec.get("id").and_then(Value::as_str).unwrap()
        )
    );
    assert!(
        fx.relay_dir().is_dir(),
        "audit record was created before the failure"
    );
    let records: Vec<String> = std::fs::read_dir(fx.relay_dir())
        .unwrap()
        .flatten()
        .map(|e| std::fs::read_to_string(e.path()).unwrap_or_default())
        .collect();
    assert!(
        records
            .iter()
            .any(|t| t.contains("<!-- 交接状态：failed；错误：")),
        "{records:?}"
    );
    assert!(
        fx.consume_path().is_dir(),
        "consume path directory untouched"
    );
    let leftovers: Vec<String> = std::fs::read_dir(&fx.project)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.contains(".tmp-"))
        .collect();
    assert!(leftovers.is_empty(), "no temp leftovers: {leftovers:?}");
}

#[test]
fn size_gate_oversize_and_prompt_limits() {
    // 1) goal archive budget: 14,001 is warn (allowed by default); 16,001 is err rejected,
    //    allowed with allow_oversize. Non-goal archive keeps 14,001 err rejection.
    let fx = Fixture::new("sizegate", None);
    let goal_archive =
        lh_core::default_goal_archive(&fx.project, &lh_core::default_goal_id(SESSION)).unwrap();
    std::fs::create_dir_all(goal_archive.parent().unwrap()).unwrap();
    std::fs::write(&goal_archive, "a".repeat(14001)).unwrap();
    let mut warn_args = base_args("体量闸");
    warn_args["dry_run"] = json!(true);
    fx.record_switch(&warn_args);
    let warn_out = tool_request_window_switch(&fx.paths, &warn_args)
        .expect("14001 goal archive is warn and must pass without allow_oversize");
    assert_eq!(warn_out["dry_run"], json!(true));
    assert_eq!(
        warn_out["relay_package"]["size_report"]["verdict"],
        json!("warn")
    );
    assert_eq!(
        warn_out["relay_package"]["size_report"]["archive"]["budget"],
        json!({"ok": 12000, "warn": 16000, "label": "目标档案"})
    );
    let warn_advice: Vec<String> = warn_out["relay_package"]["size_report"]["advice"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert_eq!(warn_advice.len(), 1);
    assert!(
        !warn_advice[0].contains("历史日志")
            && !warn_advice[0].contains("移入")
            && !warn_advice[0].contains("5–6"),
        "warn advice must not push log rotation: {warn_advice:?}"
    );

    std::fs::write(&goal_archive, "a".repeat(16001)).unwrap();
    let mut args = base_args("体量闸");
    args["dry_run"] = json!(true);
    fx.record_switch(&args);
    let gate_error = err_text(tool_request_window_switch(&fx.paths, &args));
    assert!(
        gate_error.starts_with("交接被拒绝（体量闸）：以下文件超出预算上限。\n"),
        "{gate_error}"
    );
    assert!(gate_error.contains("目标档案 16001"), "{gate_error}");
    assert!(
        gate_error.contains("体量：目标档案 16001／看板 0／接力包 3 字符。"),
        "{gate_error}"
    );
    assert!(
        gate_error.contains("确认必须超长时传 allow_oversize=true。"),
        "{gate_error}"
    );
    assert!(!gate_error.contains("日志轮转到历史文件"), "{gate_error}");
    let mut allow_args = args.clone();
    allow_args["allow_oversize"] = json!(true);
    fx.record_switch(&allow_args);
    let out = tool_request_window_switch(&fx.paths, &allow_args).expect("allow_oversize passes");
    assert_eq!(out["dry_run"], json!(true));
    assert_eq!(out["relay_package"]["size_report"]["verdict"], json!("err"));
    assert_eq!(
        out["relay_package"]["size_report"]["archive"]["chars"],
        json!(16001)
    );
    assert_eq!(
        out["relay_package"]["size_report"]["archive"]["budget"]["label"],
        json!("目标档案")
    );
    let warnings = out["relay_package"]["warnings"].as_array().unwrap();
    assert!(
        warnings
            .iter()
            .any(|w| w.as_str().unwrap().starts_with("体量：目标档案 16001 字符")),
        "{warnings:?}"
    );
    assert!(
        warnings
            .iter()
            .any(|w| w.as_str().unwrap().contains("剪贴板未写入"))
    );

    // Non-goal custom archive path under project keeps 8000/14000 budget and 14,001 err rejection.
    let plain_archive = Path::new(&fx.project).join("plain-archive.md");
    std::fs::write(&plain_archive, "c".repeat(14001)).unwrap();
    let mut plain_args = base_args("体量闸");
    plain_args["dry_run"] = json!(true);
    plain_args["goal_archive"] = json!(plain_archive.to_string_lossy().to_string());
    fx.record_switch(&plain_args);
    let plain_err = err_text(tool_request_window_switch(&fx.paths, &plain_args));
    assert!(plain_err.contains("接手必读 14001"), "{plain_err}");
    assert!(
        plain_err.contains("体量：接手必读 14001／看板 0／"),
        "{plain_err}"
    );

    // 2) prompt length hard cap and relay size warning (no archive)
    let fx2 = Fixture::new("prompts", None);
    let too_long = "p".repeat(20001);
    let too_long_args = base_args(&too_long);
    assert_eq!(
        err_text(tool_request_window_switch(&fx2.paths, &too_long_args)),
        "handoff_prompt 过长（>20000 字符，2.3 上限），请精简；完整细节应写入接手必读.md 或单独的任务文件，接力包只留结论、路径与禁止事项。（这是防失控硬上限，allow_oversize 也不能绕过；请先拆分或瘦身。）"
    );
    let warn_prompt = "q".repeat(8001);
    let mut warn_args = base_args(&warn_prompt);
    warn_args["dry_run"] = json!(true);
    fx2.record_switch(&warn_args);
    let warn_out = tool_request_window_switch(&fx2.paths, &warn_args).expect("8001 allowed");
    assert_eq!(warn_out["dry_run"], json!(true));
    let ww = warn_out["relay_package"]["warnings"].as_array().unwrap();
    assert!(
        ww.iter().any(|w| w.as_str().unwrap()
            == "接力包 8001 字符已超建议值 8000（预算 ≤8000）：细节请移入档案或任务文件，交接词只留结论、路径、禁止事项。"),
        "{ww:?}"
    );
    assert!(
        ww.iter()
            .any(|w| w.as_str().unwrap().starts_with("体量：接力包 8001 字符")),
        "{ww:?}"
    );

    // 3) final prompt block hard cap (80000)
    let mut huge = base_args(&"z".repeat(19999));
    huge["required_capabilities"] = json!(format!("- Skill: {}", "a".repeat(70000)));
    huge["allow_oversize"] = json!(true);
    huge["dry_run"] = json!(true);
    fx2.record_switch(&huge);
    let huge_error = err_text(tool_request_window_switch(&fx2.paths, &huge));
    assert!(huge_error.starts_with("接力包过长（"), "{huge_error}");
    assert!(
        huge_error.ends_with("字符）：请精简 handoff_prompt 或档案章节（上限 80000）。"),
        "{huge_error}"
    );
}

#[test]
fn update_state_try_error_leaves_disk_state_unchanged() {
    let fx = Fixture::new("ustate", None);
    let before = std::fs::read(&fx.paths.state_file).unwrap();
    let failed: lh_core::Result<Option<()>> = update_state_try(
        &fx.paths,
        &UpdateOptions {
            timeout_ms: None,
            required: true,
        },
        |state| -> lh_core::Result<()> {
            state
                .sessions
                .get_mut(SESSION)
                .unwrap()
                .set_extra("touched", json!(true));
            Err(lh_core::Error::new("boom"))
        },
    );
    assert!(failed.is_err());
    assert_eq!(failed.unwrap_err().message(), "boom");
    assert_eq!(std::fs::read(&fx.paths.state_file).unwrap(), before);
    let state = load_state(&fx.paths).unwrap();
    assert!(state.sessions[SESSION].get_extra("touched").is_none());

    let ok: lh_core::Result<Option<&'static str>> = update_state_try(
        &fx.paths,
        &UpdateOptions {
            timeout_ms: None,
            required: true,
        },
        |state| -> lh_core::Result<&'static str> {
            state
                .sessions
                .get_mut(SESSION)
                .unwrap()
                .set_extra("touched", json!(true));
            Ok("done")
        },
    );
    assert_eq!(ok.unwrap(), Some("done"));
    let state2 = load_state(&fx.paths).unwrap();
    assert_eq!(
        state2.sessions[SESSION].get_extra("touched"),
        Some(&json!(true))
    );
    assert_ne!(std::fs::read(&fx.paths.state_file).unwrap(), before);
}
