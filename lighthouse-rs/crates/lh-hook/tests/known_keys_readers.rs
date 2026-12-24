//! KNOWN_KEYS real behavior readers matrix (Temp isolated homes, per-key A/B config.json loads).
//!
//! Mapping table (`配置键 | 真实消费函数/模块 | 本测试行为对照证明`):
//! 1. threshold | lh-hook/src/guard.rs `hook_guard` soft/stop `over` 判定 | `run_hook` user-prompt-submit 在 70% 下 A=0.5 写 alerts.soft/last_soft_pct 而 B=0.9 不写
//! 2. model_limit | lh-core/src/measure.rs `measure_session` / `resolve_model_limit` | `measure_session` 同 100k tokens 下 A=100k 与 B=500k 产出不同 pct/limit
//! 3. launch | lh-core/src/tools/switch.rs `tool_request_window_switch_with` `cfg.launch` 分支 | dry-run 下 A=api 因无本地实例预检报错而 B=cli 返回 dry_run ok
//! 4. enforce | lh-hook/src/guard.rs stop `persistent = cfg.enforce == EveryTurn || band >= 1` | 同 session 第二次 stop（+25s）A=once exit 0 而 B=every-turn exit 2
//! 5. relay_require_context | lh-core/src/tools/switch.rs `pkg.missing && cfg.relay_require_context` 闸 | 缺能力/指令 dry-run A=true 报「接力包缺少必要内容」而 B=false 放行 Ok
//! 6. excluded_paths | lh-core/src/paths.rs `project_enabled`/`project_excluded` + switch.rs 排除闸 | config.json excluded_paths 含项目路径时 `project_enabled` false 且 switch dry-run 拒，空数组时 true/Ok
//! 7. reminder_step_pct | lh-hook/src/l15_guard.rs `run_l15_with_transport` `cfg.reminder_step_pct` -> band_for_stamp | mock transport 在 pct=62% 下 step 5 写 l15_last_steer_band=2 而 step 10 写 1
//! 8. freshness_ms | lh-core/src/measure.rs `fresh_window` / `fresh` | 测量 age=10s 在 freshness 5s 下 `fresh=false`、60s 下 `fresh=true`
//! 9. wire_active_ms | lh-core/src/measure.rs `active_window` / `wire_active` | wire mtime 与事件 age=20s 在窗口 5s 下 `wire_active=false`、60s 下 `true`
//! 10. production_wire_active_ms | 无运行时代码消费者（09 L00 人工现场核对 D8 判据 2 人工查表参数；mcp-server.mjs:33 activeSessions 固定用 lib.LIVE_SESSION_MS 过滤 s.last_seen，2.8.0 fixture 全目录 0 命中） | 五要素正式关闭（合理边界非欠账）：由 kr_production_wire_active_ms_config_surface_formal_closure 钉死 config.json→load_config→serde_json::to_value 外部输出面/默认值/positive_floor 回退，kr_known_keys_exact_set_of_28 守卫 28 键全集
//! 11. stale_remind_ms | lh-hook/src/guard.rs `stale_warn` `age >= cfg.stale_remind_ms` | age=660s 的 busy stale 会话在阈值 700s 下不提醒、600s 下 user-prompt-submit 输出 stale 提醒并写 measure_invalid_count=1
//! 12. stale_block_ms | lh-hook/src/guard.rs `stale_block` `age >= cfg.stale_block_ms` | age=1260s 的 busy stale 会话在阈值 1500s 下 stop exit 0、1200s 下 stop exit 2 且含 stale 阻断标题
//! 13. stale_remind_interval_ms | lh-hook/src/guard.rs `(now-last_at) >= cfg.stale_remind_interval_ms` | 两次提醒间隔 100s 在 interval 200s 下第二次被抑制（count 仍 1）、50s 下第二次提醒成功（count=2）
//! 14. unknown_limit_warn_tokens | lh-hook/src/guard.rs `mm.tokens >= cfg.unknown_limit_warn_tokens` | limit_known=false 且 tokens=50k 在阈值 100k 下不写 unknown_limit 警告、10k 下写 alerts.unknown_limit=true
//! 15. log_max_bytes | lh-core/src/log.rs `rotate_log_if_needed` `meta.len() < cfg.log_max_bytes` | 写同样多条日志在 1MiB 下无滚动文件、256B 下产生 `monitor.log.N` 滚动文件
//! 16. log_keep | lh-core/src/log.rs `keep = cfg.log_keep.clamp(1,20)` 滚动重命名 | 固定小 max_bytes 触发多次滚动后 keep=1 仅剩 1 个滚动文件、keep=3 保留 3 个
//! 17. state_lock_timeout_ms | lh-core/src/lock.rs `update_state` `opts.timeout_ms=None` 取 `cfg.state_lock_timeout_ms` | 持锁 250ms 期间 timeout_ms=None 在 config 40ms 下返回 Ok(None)、1500ms 下等到释放返回 Ok(Some)
//! 18. api_timeout_ms | lh-core/src/api.rs `api_call` `opts.timeout_ms=None` 取 `cfg.api_timeout_ms` | 本地延迟 250ms HTTP 响应在 config 80ms 下 `api_call` 超时 Err、2000ms 下 Ok
//! 19. api_attempts | lh-core/src/api.rs `launch_kimi_session` `cfg.api_attempts.clamp(1,5)` 循环上限 | `launch_kimi_session` 在 profile 可重试失败下 api_attempts=1 与 4 产生精确不同的 profile POST 次数与停止尝试序号错误
//! 20. governance_enabled | lh-core/src/tools/mod.rs `dispatch_tool` `cfg.governance_enabled` 门控 | `get_governance_state` 在 true 下返回 Ok envelope、false 下按未知工具 Err 拒绝
//! 21. intent_gate | lh-core/src/governance `tool_record_intent_review` 模式短路 | config `off` 对 error+continue 返回 gate=off 且不写 intent；同 material_gap+continue+assumptions 在 ask 下 gate=ask 而 self_fill 下 gate=self_fill_continue 且 ok
//! 22. intent_gate_ask_budget | `record_intent_review` 会话 `asks_remaining` 预算 | budget=1 第 2 次 ask 被拒（ok:false），budget=3 第 2 次 ask 仍 ok:true（剩余 1）
//! 23. intent_gate_scope_default | `record_intent_review` `mode_action` 省略 scope 时 `cfg.intent_gate_scope_default` | 省略 scope 的 self_fill 在 session 默认下只写会话 intent.mode 不改 config.json，在 global 默认下改写 config.json intent_gate
//! 24. write_scope_enforce | lh-core/src/governance/hook.rs `strict_enforcement_active` PreToolUse 分支 | 已声明 src/ scope 后对越界 Write PreToolUse：strict 下 `run_hook` exit 2 而 advisory 下 exit 0
//! 25. autonomy | lh-core/src/governance/scope.rs `tool_begin_write_batch` `check_batch_purpose_enabled` 与 `autonomy.max_files` | config `autonomy.cleanup/refactor/bugfix` false 时对应 purpose 批次 ok:false、true 时 ok:true；`max_files` 1 vs 5 对 2 文件批次产生 ok:false vs ok:true
//! 26. deny_actions | lh-core/src/governance/hook.rs `check_deny_action(..., &cfg.deny_actions)` | `run_hook` Bash `npm publish`（仅 hook 检查不执行）在含 publish 下 exit 2、空数组下非 2；默认 6 项含 delete_non_temp
//! 27. trace_enabled | lh-core/src/tools/mod.rs `dispatch_tool` `read_trace_enabled` 门控 | `trace_wire` 在 true 下返回正常 envelope Ok、false 下按未知工具 Err
//! 28. continuation_enabled | lh-core/src/tools/mod.rs `dispatch_tool` `read_continuation_enabled` 与 `tool_record_continuation_directive` | 真实 caller wire 凭据 grant 在 true 下 ok:true 且 goals continuation active、false 下按未知工具 Err 且不写 continuation

mod support;

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use lh_core::config::{DEFAULT_DENY_ACTIONS, KNOWN_KEYS, load_config};
use lh_core::governance::scope_state::{ScopeSnapshot, ScopeState, write_scope};
use lh_core::tools::switch::{SwitchRuntime, tool_request_window_switch_with};
use lh_core::{
    Goal, Paths, Session, State, UpdateOptions, acquire_state_lock, load_state, measure_session,
    register_session, release_state_lock, save_state, update_state,
};
use lh_hook::l15_guard::run_l15_with_transport;
use lh_hook::l15_http::{L15Transport, TransportResult};
use lh_hook::run_hook;
use serde_json::{Value, json};

use support::{basic_home, mk_session, mk_session_alias, now_ms, project_dir};

static SEQ: AtomicU64 = AtomicU64::new(0);
const SWITCH_TOOL_NAME: &str = "mcp__plugin-lighthouse_lighthouse-assistant__request_wi_7e90185c";
const RECORD_INTENT_TOOL_NAME: &str =
    "mcp__plugin-lighthouse_lighthouse-assistant__record_in_-31e93e2c";

fn no_clip_rt() -> SwitchRuntime<'static> {
    let mut rt = SwitchRuntime::production();
    rt.clipboard_disabled = true;
    rt
}

fn append_wire_record(paths: &Paths, sid: &str, agent: &str, rec: &Value) {
    let p = paths
        .home
        .join("sessions")
        .join("wd_test")
        .join(sid)
        .join("agents")
        .join(agent)
        .join("wire.jsonl");
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&p)
        .unwrap();
    f.write_all(serde_json::to_string(rec).unwrap().as_bytes())
        .unwrap();
    f.write_all(b"\n").unwrap();
}

fn seed_tool_call(paths: &Paths, sid: &str, name: &str, args: &Value) {
    append_wire_record(
        paths,
        sid,
        "main",
        &json!({
            "type": "context.append_loop_event",
            "agentId": "main",
            "time": now_ms(),
            "event": {
                "type": "tool.call",
                "uuid": format!("u-{}", SEQ.fetch_add(1, Ordering::SeqCst)),
                "toolCallId": format!("tc-{}", SEQ.fetch_add(1, Ordering::SeqCst)),
                "name": name,
                "args": args,
            }
        }),
    );
}

fn seed_user_prompt(paths: &Paths, sid: &str, text: &str) {
    append_wire_record(
        paths,
        sid,
        "main",
        &json!({
            "type": "turn.prompt",
            "agentId": "main",
            "time": now_ms(),
            "origin": {"kind": "user", "clientMetadata": [{"display_text": text}]},
            "input": [{"type": "text", "text": text}],
            "promptId": format!("mp_{}", SEQ.fetch_add(1, Ordering::SeqCst)),
            "turnId": now_ms(),
            "trigger": "normal",
        }),
    );
}

struct GovFx {
    _tmp: PathBuf,
    paths: Paths,
    project: PathBuf,
    sid: String,
}

impl GovFx {
    fn new(tag: &str, cfg_extra: Value) -> Self {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "lh-kr-gov-{tag}-{}-{stamp}-{n}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        let paths = Paths::new(&root);
        paths.ensure_dirs().unwrap();
        let project = root.join("project");
        fs::create_dir_all(project.join(".lighthouse")).unwrap();
        fs::write(project.join(".lighthouse").join("enabled"), b"").unwrap();
        fs::write(
            project.join(lh_core::ARCHIVE_FILENAME),
            b"# archive\n\n## 1. other\nplain text\n",
        )
        .unwrap();
        let sid = format!("session_kr_{}", SEQ.fetch_add(1, Ordering::SeqCst));
        let sdir = root.join("sessions").join("wd_test").join(&sid);
        fs::create_dir_all(sdir.join("agents").join("main")).unwrap();
        fs::write(
            sdir.join("state.json"),
            serde_json::to_string(&json!({"id": sid, "cwd": project.to_string_lossy(), "createdAt": 1, "updatedAt": 1})).unwrap(),
        )
        .unwrap();
        let mut state = State::empty();
        let mut sess = Session::default();
        sess.set_extra("cwd", Value::String(project.to_string_lossy().to_string()));
        sess.set_extra("cwd_source", Value::String("disk".into()));
        sess.set_extra("last_seen", Value::from(now_ms()));
        sess.set_extra("id_announced", Value::Bool(true));
        state.sessions.insert(sid.clone(), sess);
        state.current = Some(sid.clone());
        save_state(&paths, &state).unwrap();

        let mut cfg = json!({"launch": "none", "governance_enabled": true, "model_limit": 100_000});
        if let Some(obj) = cfg_extra.as_object() {
            for (k, v) in obj {
                cfg[k] = v.clone();
            }
        }
        fs::write(
            &paths.config_file,
            serde_json::to_string_pretty(&cfg).unwrap(),
        )
        .unwrap();
        Self {
            _tmp: root,
            paths,
            project,
            sid,
        }
    }

    fn write_cfg(&self, v: &Value) {
        fs::write(
            &self.paths.config_file,
            serde_json::to_string_pretty(v).unwrap(),
        )
        .unwrap();
    }

    fn read_cfg_json(&self) -> Value {
        serde_json::from_str(&fs::read_to_string(&self.paths.config_file).unwrap()).unwrap()
    }

    fn project_str(&self) -> String {
        self.project.to_string_lossy().to_string()
    }

    fn call(&self, name: &str, mut args: Value) -> Value {
        if let Some(obj) = args.as_object_mut() {
            obj.entry("session_id".to_string())
                .or_insert_with(|| Value::String(self.sid.clone()));
        }
        let name_v = Value::String(name.to_string());
        lh_core::tools::dispatch_tool(&self.paths, Some(&name_v), &args).expect("dispatch ok")
    }

    fn intent_extra(&self) -> Option<Value> {
        load_state(&self.paths).unwrap().sessions[&self.sid]
            .get_extra("intent")
            .cloned()
    }
}

impl Drop for GovFx {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self._tmp);
    }
}

fn tasks_one() -> Value {
    json!([{"id": "T1", "text": "完成任务", "acceptance": ["done"], "constraints": []}])
}

fn write_main_wire_with_token(
    paths: &Paths,
    sid: &str,
    tokens: i64,
    event_time: i64,
    set_mtime_to: Option<i64>,
) -> PathBuf {
    let p = paths
        .home
        .join("sessions")
        .join("wd_test")
        .join(sid)
        .join("agents")
        .join("main")
        .join("wire.jsonl");
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    let text = format!(
        "{}\n{}\n",
        json!({"type": "llm.request", "modelAlias": "test/model", "time": event_time}),
        json!({"type": "token_counting.measured", "tokens": tokens, "time": event_time})
    );
    fs::write(&p, text).unwrap();
    if let Some(mt) = set_mtime_to {
        let f = fs::OpenOptions::new().write(true).open(&p).unwrap();
        f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_millis(mt as u64))
            .unwrap();
    }
    p
}

fn setup_guard_session(
    home: &support::TempHome,
    sid: &str,
    tokens: i64,
    alias: &str,
) -> (Paths, String, PathBuf) {
    let paths = home.paths();
    let project = project_dir(home);
    let now = now_ms();
    let wire = if alias == "test/model" {
        mk_session(home, sid, &project, Some(tokens))
    } else {
        mk_session_alias(home, sid, &project, alias, Some(tokens))
    };
    update_state(&paths, &UpdateOptions::default(), |s| {
        register_session(s, &paths, sid, Some(&project), "session-start", "disk", now).unwrap();
        if let Some(sess) = s.sessions.get_mut(sid) {
            sess.set_extra("id_announced", Value::Bool(true));
            sess.set_extra("last_seen", Value::from(now));
        }
        s.current = Some(sid.to_string());
    })
    .unwrap()
    .unwrap();
    (paths, project, wire)
}

struct MiniHttp {
    pub port: u16,
    calls: Arc<Mutex<Vec<(String, String)>>>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl MiniHttp {
    fn start<F>(delay_ms: u64, handler: F) -> Self
    where
        F: Fn(&str, &str) -> (u16, String) + Send + Sync + 'static,
    {
        fn find_sub(h: &[u8], needle: &[u8]) -> Option<usize> {
            h.windows(needle.len()).position(|w| w == needle)
        }
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let calls: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let calls_t = Arc::clone(&calls);
        let stop_t = Arc::clone(&stop);
        let handler = Arc::new(handler);
        let handle = std::thread::spawn(move || {
            while !stop_t.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let h = Arc::clone(&handler);
                        let c = Arc::clone(&calls_t);
                        let d = delay_ms;
                        std::thread::spawn(move || {
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                            let mut buf = Vec::new();
                            let mut tmp = [0u8; 4096];
                            loop {
                                if let Some(he) = find_sub(&buf, b"\r\n\r\n") {
                                    let head = String::from_utf8_lossy(&buf[..he]).to_string();
                                    let mut cl = 0usize;
                                    for line in head.lines() {
                                        if let Some((k, v)) = line.split_once(':')
                                            && k.eq_ignore_ascii_case("content-length")
                                        {
                                            cl = v.trim().parse().unwrap_or(0);
                                        }
                                    }
                                    while buf.len() < he + 4 + cl {
                                        match stream.read(&mut tmp) {
                                            Ok(0) | Err(_) => break,
                                            Ok(n) => buf.extend_from_slice(&tmp[..n]),
                                        }
                                    }
                                    let req_line = head.lines().next().unwrap_or("").to_string();
                                    let mut parts = req_line.split_whitespace();
                                    let method = parts.next().unwrap_or("").to_string();
                                    let path = parts.next().unwrap_or("").to_string();
                                    c.lock().unwrap().push((method.clone(), path.clone()));
                                    if d > 0 {
                                        std::thread::sleep(Duration::from_millis(d));
                                    }
                                    let (status, body) = h(&method, &path);
                                    let resp = format!(
                                        "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                        body.len()
                                    );
                                    let _ = stream.write_all(resp.as_bytes());
                                    let _ = stream.flush();
                                    return;
                                }
                                match stream.read(&mut tmp) {
                                    Ok(0) | Err(_) => return,
                                    Ok(n) => buf.extend_from_slice(&tmp[..n]),
                                }
                            }
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            port,
            calls,
            stop,
            handle: Some(handle),
        }
    }

    fn calls(&self) -> Vec<(String, String)> {
        self.calls.lock().unwrap().clone()
    }
}

impl Drop for MiniHttp {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[test]
fn kr_known_keys_exact_set_of_28() {
    let expected = [
        "threshold",
        "model_limit",
        "launch",
        "enforce",
        "relay_require_context",
        "excluded_paths",
        "reminder_step_pct",
        "freshness_ms",
        "wire_active_ms",
        "production_wire_active_ms",
        "stale_remind_ms",
        "stale_block_ms",
        "stale_remind_interval_ms",
        "unknown_limit_warn_tokens",
        "log_max_bytes",
        "log_keep",
        "state_lock_timeout_ms",
        "api_timeout_ms",
        "api_attempts",
        "governance_enabled",
        "intent_gate",
        "intent_gate_ask_budget",
        "intent_gate_scope_default",
        "write_scope_enforce",
        "autonomy",
        "deny_actions",
        "trace_enabled",
        "continuation_enabled",
    ];
    assert_eq!(KNOWN_KEYS.len(), 28);
    assert_eq!(KNOWN_KEYS, expected, "KNOWN_KEYS exact ordered 28 keys");
}

#[test]
fn kr_threshold_behavior_reader() {
    let home_a = basic_home("kr-th-a");
    home_a.write_config(&json!({"launch": "none", "governance_enabled": false, "model_limit": 100_000, "threshold": 0.5}));
    let (pa, proj, _w) = setup_guard_session(&home_a, "session_kr_th", 70_000, "test/model");
    let now = now_ms();
    let ra = run_hook(
        "user-prompt-submit",
        &json!({"session_id": "session_kr_th", "cwd": proj}),
        &pa,
        now,
    );
    assert_eq!(ra.exit_code, 0);

    let home_b = basic_home("kr-th-b");
    home_b.write_config(&json!({"launch": "none", "governance_enabled": false, "model_limit": 100_000, "threshold": 0.9}));
    let (pb, _proj_b, _w2) = setup_guard_session(&home_b, "session_kr_th", 70_000, "test/model");
    let rb = run_hook(
        "user-prompt-submit",
        &json!({"session_id": "session_kr_th", "cwd": proj}),
        &pb,
        now,
    );
    assert_eq!(rb.exit_code, 0);

    let sa = load_state(&pa).unwrap();
    let sb = load_state(&pb).unwrap();
    let al_a = &sa.sessions["session_kr_th"].alerts;
    let al_b = &sb.sessions["session_kr_th"].alerts;
    assert_eq!(
        al_a.get("soft"),
        Some(&json!(true)),
        "70% >= threshold 50% must set soft"
    );
    assert_eq!(
        al_a.get("last_soft_pct").and_then(Value::as_f64),
        Some(70.0)
    );
    assert!(
        al_b.get("soft").is_none_or(|v| v != &json!(true)),
        "70% < threshold 90% must not set soft"
    );
    assert_ne!(ra.stdout, rb.stdout);
}

#[test]
fn kr_model_limit_behavior_reader() {
    let home = basic_home("kr-ml");
    let (paths, _proj, _w) = setup_guard_session(&home, "session_kr_ml", 100_000, "test/model");
    let now = now_ms();
    home.write_config(&json!({"model_limit": 100_000}));
    let cfg_a = load_config(&paths).unwrap();
    home.write_config(&json!({"model_limit": 500_000}));
    let cfg_b = load_config(&paths).unwrap();
    let ma = measure_session(&paths, "session_kr_ml", &cfg_a, None, now).expect("measure a");
    let mb = measure_session(&paths, "session_kr_ml", &cfg_b, None, now).expect("measure b");
    assert_eq!(ma.limit, Some(100_000.0));
    assert_eq!(mb.limit, Some(500_000.0));
    assert_eq!(ma.pct, Some(100.0));
    assert_eq!(mb.pct, Some(20.0));
}

#[test]
fn kr_launch_behavior_reader() {
    let fx_a = GovFx::new("kr-launch-api", json!({"launch": "api"}));
    let fx_b = GovFx::new("kr-launch-cli", json!({"launch": "cli"}));
    for fx in [&fx_a, &fx_b] {
        let wire_p = fx
            .paths
            .home
            .join("sessions")
            .join("wd_test")
            .join(&fx.sid)
            .join("agents")
            .join("main")
            .join("wire.jsonl");
        fs::write(
            &wire_p,
            format!(
                "{}\n",
                json!({"type": "llm.request", "modelAlias": "test/model", "time": now_ms()})
            ),
        )
        .unwrap();
    }
    let args_a = json!({
        "session_id": fx_a.sid,
        "handoff_prompt": "F3 kr launch dry-run",
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 验证后暂停",
        "work_line": "toolchain",
        "handoff_intent": "await_user",
        "dry_run": true,
    });
    seed_tool_call(&fx_a.paths, &fx_a.sid, SWITCH_TOOL_NAME, &args_a);
    let res_a = tool_request_window_switch_with(&fx_a.paths, &args_a, &no_clip_rt());
    assert!(
        res_a.is_err(),
        "launch=api dry-run without local server instance must fail"
    );

    let args_b = json!({
        "session_id": fx_b.sid,
        "handoff_prompt": "F3 kr launch dry-run",
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 验证后暂停",
        "work_line": "toolchain",
        "handoff_intent": "await_user",
        "dry_run": true,
    });
    seed_tool_call(&fx_b.paths, &fx_b.sid, SWITCH_TOOL_NAME, &args_b);
    let out_b = tool_request_window_switch_with(&fx_b.paths, &args_b, &no_clip_rt())
        .expect("launch=cli dry-run ok");
    assert_eq!(out_b["mode"], json!("cli"));
    assert_eq!(out_b["dry_run"], json!(true));
}

#[test]
fn kr_enforce_behavior_reader() {
    let now = now_ms();
    let run_once_pair = |enforce: &str, tag: &str| -> (i32, i32) {
        let home = basic_home(tag);
        home.write_config(&json!({
            "launch": "none", "governance_enabled": false, "model_limit": 100_000,
            "threshold": 0.5, "reminder_step_pct": 5, "enforce": enforce
        }));
        let (paths, proj, _w) = setup_guard_session(&home, "session_kr_enf", 52_000, "test/model");
        let p1 = run_hook(
            "stop",
            &json!({"session_id": "session_kr_enf", "cwd": proj}),
            &paths,
            now,
        );
        let p2 = run_hook(
            "stop",
            &json!({"session_id": "session_kr_enf", "cwd": proj}),
            &paths,
            now + 25_000,
        );
        (p1.exit_code, p2.exit_code)
    };
    let (a1, a2) = run_once_pair("once", "kr-enf-once");
    let (b1, b2) = run_once_pair("every-turn", "kr-enf-every");
    assert_eq!(a1, 2, "first stop blocks in once");
    assert_eq!(
        a2, 0,
        "once non-persistent band 0 must not block second stop"
    );
    assert_eq!(b1, 2, "first stop blocks in every-turn");
    assert_eq!(b2, 2, "every-turn must block again after 20s gate");
}

#[test]
fn kr_relay_require_context_behavior_reader() {
    let fx = GovFx::new("kr-relayreq", json!({}));
    let base_args = json!({
        "session_id": fx.sid,
        "handoff_prompt": "F3 kr relay_require_context",
        "work_line": "toolchain",
        "handoff_intent": "await_user",
        "dry_run": true,
    });
    fx.write_cfg(
        &json!({"launch": "none", "governance_enabled": true, "relay_require_context": true}),
    );
    seed_tool_call(&fx.paths, &fx.sid, SWITCH_TOOL_NAME, &base_args);
    let res_true = tool_request_window_switch_with(&fx.paths, &base_args, &no_clip_rt());
    let err_msg = res_true
        .expect_err("relay_require_context=true must reject missing context")
        .message()
        .to_string();
    assert!(
        err_msg.contains("交接被拒绝：接力包缺少必要内容"),
        "{err_msg}"
    );

    fx.write_cfg(
        &json!({"launch": "none", "governance_enabled": true, "relay_require_context": false}),
    );
    seed_tool_call(&fx.paths, &fx.sid, SWITCH_TOOL_NAME, &base_args);
    let out_false = tool_request_window_switch_with(&fx.paths, &base_args, &no_clip_rt())
        .expect("relay_require_context=false allows");
    assert_eq!(out_false["ok"], json!(true));
}

#[test]
fn kr_excluded_paths_behavior_reader() {
    let fx = GovFx::new("kr-excl", json!({}));
    let pstr = fx.project_str();
    let args = json!({
        "session_id": fx.sid,
        "handoff_prompt": "F3 kr excluded_paths",
        "required_capabilities": "- Skill: test-skill",
        "user_directives": "- 验证后暂停",
        "work_line": "toolchain",
        "handoff_intent": "await_user",
        "dry_run": true,
    });
    fx.write_cfg(&json!({"launch": "none", "governance_enabled": true, "excluded_paths": [pstr]}));
    let cfg_excl = load_config(&fx.paths).unwrap();
    assert!(!lh_core::project_enabled(&pstr, &cfg_excl));
    assert!(lh_core::project_excluded(&pstr, &cfg_excl).is_some());
    seed_tool_call(&fx.paths, &fx.sid, SWITCH_TOOL_NAME, &args);
    let res_excl = tool_request_window_switch_with(&fx.paths, &args, &no_clip_rt());
    assert!(res_excl.is_err() && res_excl.unwrap_err().message().contains("excluded_paths"));

    fx.write_cfg(&json!({"launch": "none", "governance_enabled": true, "excluded_paths": []}));
    let cfg_open = load_config(&fx.paths).unwrap();
    assert!(lh_core::project_enabled(&pstr, &cfg_open));
    assert!(lh_core::project_excluded(&pstr, &cfg_open).is_none());
    seed_tool_call(&fx.paths, &fx.sid, SWITCH_TOOL_NAME, &args);
    let out_open = tool_request_window_switch_with(&fx.paths, &args, &no_clip_rt())
        .expect("non-excluded dry-run ok");
    assert_eq!(out_open["ok"], json!(true));
}

struct SimpleSpy {
    posts: AtomicU64,
}

impl L15Transport for SimpleSpy {
    fn get(&self, _p: &str, _t: u64) -> TransportResult {
        TransportResult::Ok {
            status: 200,
            json: Some(json!({"code": 0, "data": {"activity": "turn"}})),
        }
    }

    fn post_json(&self, _p: &str, _b: &Value, _t: u64) -> TransportResult {
        self.posts.fetch_add(1, Ordering::SeqCst);
        TransportResult::Ok {
            status: 200,
            json: Some(json!({"code": 0})),
        }
    }
}

fn run_l15_step_case(step_pct: u64, tag: &str) -> i64 {
    let home = basic_home(tag);
    let paths = home.paths();
    let sid = "session_kr_l15_step";
    let now_f = now_ms();
    home.write_config(&json!({
        "model_limit": 1_000_000, "governance_enabled": false,
        "threshold": 0.5, "reminder_step_pct": step_pct
    }));
    let sdir = paths.home.join("sessions").join("wd_test").join(sid);
    fs::create_dir_all(sdir.join("agents").join("main")).unwrap();
    fs::write(
        sdir.join("state.json"),
        serde_json::to_string(
            &json!({"id": sid, "cwd": project_dir(&home), "createdAt": now_f, "updatedAt": now_f}),
        )
        .unwrap(),
    )
    .unwrap();
    fs::write(
        sdir.join("agents").join("main").join("wire.jsonl"),
        format!(
            "{}\n{}\n",
            json!({"type": "llm.request", "modelAlias": "test/model", "time": now_f - 1100}),
            json!({"type": "token_counting.measured", "tokens": 620_000, "time": now_f - 1000})
        ),
    )
    .unwrap();
    let cwd_str = project_dir(&home);
    update_state(&paths, &UpdateOptions::default(), |s| {
        register_session(
            s,
            &paths,
            sid,
            Some(&cwd_str),
            "session-start",
            "disk",
            now_f,
        )
        .unwrap();
    })
    .unwrap()
    .unwrap();
    update_state(&paths, &UpdateOptions::default(), |s| {
        if let Some(sess) = s.sessions.get_mut(sid) {
            sess.set_extra("l15_last_steer_at", Value::from(777i64));
            sess.set_extra("l15_last_steer_band", Value::from(-1i64));
        }
    })
    .unwrap()
    .unwrap();
    let cfg = load_config(&paths).unwrap();
    let st0 = load_state(&paths).unwrap();
    let sess0 = st0.sessions.get(sid).cloned();
    let spy = SimpleSpy {
        posts: AtomicU64::new(0),
    };
    run_l15_with_transport(&paths, sid, sess0.as_ref(), &cfg, true, now_f, Some(&spy));
    assert_eq!(
        spy.posts.load(Ordering::SeqCst),
        1,
        "expected one steer POST for {tag}"
    );
    load_state(&paths).unwrap().sessions[sid]
        .get_extra("l15_last_steer_band")
        .and_then(Value::as_i64)
        .unwrap_or(-999)
}

#[test]
fn kr_reminder_step_pct_behavior_reader() {
    let band5 = run_l15_step_case(5, "kr-step5");
    let band10 = run_l15_step_case(10, "kr-step10");
    assert_eq!(band5, 2, "floor((62-50)/5) = 2");
    assert_eq!(band10, 1, "floor((62-50)/10) = 1");
}

#[test]
fn kr_freshness_ms_behavior_reader() {
    let home = basic_home("kr-fresh");
    let paths = home.paths();
    let now = now_ms();
    write_main_wire_with_token(
        &paths,
        "session_kr_fr",
        50_000,
        now - 10_000,
        Some(now - 10_000),
    );
    home.write_config(&json!({"model_limit": 100_000, "freshness_ms": 5_000}));
    let ma = measure_session(
        &paths,
        "session_kr_fr",
        &load_config(&paths).unwrap(),
        None,
        now,
    )
    .unwrap();
    home.write_config(&json!({"model_limit": 100_000, "freshness_ms": 60_000}));
    let mb = measure_session(
        &paths,
        "session_kr_fr",
        &load_config(&paths).unwrap(),
        None,
        now,
    )
    .unwrap();
    assert!(!ma.fresh, "age 10s > freshness 5s must be fresh=false");
    assert!(mb.fresh, "age 10s <= freshness 60s must be fresh=true");
}

#[test]
fn kr_wire_active_ms_behavior_reader() {
    let home = basic_home("kr-wact");
    let paths = home.paths();
    let now = now_ms();
    write_main_wire_with_token(
        &paths,
        "session_kr_wa",
        50_000,
        now - 20_000,
        Some(now - 20_000),
    );
    home.write_config(&json!({"model_limit": 100_000, "wire_active_ms": 5_000}));
    let ma = measure_session(
        &paths,
        "session_kr_wa",
        &load_config(&paths).unwrap(),
        None,
        now,
    )
    .unwrap();
    home.write_config(&json!({"model_limit": 100_000, "wire_active_ms": 60_000}));
    let mb = measure_session(
        &paths,
        "session_kr_wa",
        &load_config(&paths).unwrap(),
        None,
        now,
    )
    .unwrap();
    assert!(
        !ma.wire_active,
        "wire age 20s > window 5s must be wire_active=false"
    );
    assert!(
        mb.wire_active,
        "wire age 20s <= window 60s must be wire_active=true"
    );
}

const STALE_TITLE: &str = "【上下文测量失效，建议收拢并交班】";
const STALE_STOP_TITLE: &str = "【上下文测量持续失效，不能直接结束】";

fn mk_busy_stale(paths: &Paths, home: &support::TempHome, sid: &str, age_ms: i64, now: i64) {
    let wire = support::mk_stale_session(
        home,
        sid,
        &project_dir(home),
        10_000,
        now - age_ms,
        "test/model",
    );
    support::append_text(
        &wire,
        &(json!({"type": "turn.ended", "agentId": "main", "reason": "completed", "time": now})
            .to_string()
            + "\n"),
    );
    update_state(paths, &UpdateOptions::default(), |s| {
        register_session(
            s,
            paths,
            sid,
            Some(&project_dir(home)),
            "session-start",
            "disk",
            now,
        )
        .unwrap();
        if let Some(sess) = s.sessions.get_mut(sid) {
            sess.set_extra("id_announced", Value::Bool(true));
        }
    })
    .unwrap()
    .unwrap();
}

#[test]
fn kr_stale_remind_ms_behavior_reader() {
    let now = now_ms();
    let run_case = |remind_ms: u64, tag: &str| -> (String, Option<Value>) {
        let home = basic_home(tag);
        home.write_config(
            &json!({"launch": "none", "governance_enabled": false, "stale_remind_ms": remind_ms}),
        );
        let paths = home.paths();
        mk_busy_stale(&paths, &home, "session_kr_stale_r", 660_000, now);
        let out = run_hook(
            "user-prompt-submit",
            &json!({"session_id": "session_kr_stale_r"}),
            &paths,
            now,
        );
        assert_eq!(out.exit_code, 0);
        let cnt = load_state(&paths).unwrap().sessions["session_kr_stale_r"]
            .alerts
            .get("measure_invalid_count")
            .cloned();
        (out.stdout, cnt)
    };
    let (s_high, c_high) = run_case(700_000, "kr-sr-high");
    let (s_low, c_low) = run_case(600_000, "kr-sr-low");
    assert!(
        !s_high.contains(STALE_TITLE),
        "age 660s < stale_remind 700s must not remind"
    );
    assert_eq!(
        c_high.as_ref().and_then(Value::as_f64),
        Some(0.0),
        "no stale remind count above threshold"
    );
    assert!(
        s_low.contains(STALE_TITLE),
        "age 660s >= stale_remind 600s must remind"
    );
    assert_eq!(c_low, Some(json!(1)));
}

#[test]
fn kr_stale_block_ms_behavior_reader() {
    let now = now_ms();
    let run_case = |block_ms: u64, tag: &str| -> (i32, String, Option<Value>) {
        let home = basic_home(tag);
        home.write_config(
            &json!({"launch": "none", "governance_enabled": false, "stale_block_ms": block_ms}),
        );
        let paths = home.paths();
        mk_busy_stale(&paths, &home, "session_kr_stale_b", 1_260_000, now);
        let out = run_hook(
            "stop",
            &json!({"session_id": "session_kr_stale_b"}),
            &paths,
            now,
        );
        let blocks = load_state(&paths).unwrap().sessions["session_kr_stale_b"]
            .alerts
            .get("measure_blocks")
            .cloned();
        (out.exit_code, out.stderr, blocks)
    };
    let (e_high, _, b_high) = run_case(1_500_000, "kr-sb-high");
    let (e_low, s_low, b_low) = run_case(1_200_000, "kr-sb-low");
    assert_eq!(
        e_high, 0,
        "age 1260s < stale_block 1500s must not block stop"
    );
    assert_eq!(b_high.as_ref().and_then(Value::as_f64), Some(0.0));
    assert_eq!(e_low, 2, "age 1260s >= stale_block 1200s must block stop");
    assert!(s_low.contains(STALE_STOP_TITLE), "{s_low}");
    assert_eq!(b_low, Some(json!(1)));
}

#[test]
fn kr_stale_remind_interval_ms_behavior_reader() {
    let now = now_ms();
    let run_case = |interval_ms: u64, tag: &str| -> (i32, bool, Option<Value>) {
        let home = basic_home(tag);
        home.write_config(&json!({
            "launch": "none", "governance_enabled": false,
            "stale_remind_ms": 600_000, "stale_remind_interval_ms": interval_ms
        }));
        let paths = home.paths();
        mk_busy_stale(&paths, &home, "session_kr_stale_i", 660_000, now);
        let first = run_hook(
            "user-prompt-submit",
            &json!({"session_id": "session_kr_stale_i"}),
            &paths,
            now,
        );
        assert!(
            first.stdout.contains(STALE_TITLE),
            "first stale remind must fire"
        );
        let second = run_hook(
            "user-prompt-submit",
            &json!({"session_id": "session_kr_stale_i"}),
            &paths,
            now + 100_000,
        );
        let cnt = load_state(&paths).unwrap().sessions["session_kr_stale_i"]
            .alerts
            .get("measure_invalid_count")
            .cloned();
        (second.exit_code, second.stdout.contains(STALE_TITLE), cnt)
    };
    let (ec_long, has_long, cnt_long) = run_case(200_000, "kr-si-long");
    let (ec_short, has_short, cnt_short) = run_case(50_000, "kr-si-short");
    assert_eq!(ec_long, 0);
    assert!(
        !has_long,
        "delta 100s < interval 200s must suppress second remind"
    );
    assert_eq!(cnt_long, Some(json!(1)));
    assert_eq!(ec_short, 0);
    assert!(
        has_short,
        "delta 100s >= interval 50s must allow second remind"
    );
    assert_eq!(cnt_short, Some(json!(2)));
}

#[test]
fn kr_unknown_limit_warn_tokens_behavior_reader() {
    let run_case = |warn_tokens: u64, tag: &str| -> Option<Value> {
        let home = basic_home(tag);
        fs::write(
            home.path().join("config.toml"),
            "# no model context limits configured\n",
        )
        .unwrap();
        home.write_config(&json!({"launch": "none", "governance_enabled": false, "unknown_limit_warn_tokens": warn_tokens}));
        let (paths, _proj, _w) =
            setup_guard_session(&home, "session_kr_ul", 50_000, "unknown/alias-xyz");
        let cfg = load_config(&paths).unwrap();
        let m = measure_session(&paths, "session_kr_ul", &cfg, None, now_ms())
            .expect("measure unknown");
        assert!(
            !m.limit_known,
            "fixture must produce limit_known=false, got {m:?}"
        );
        let now = now_ms();
        let out = run_hook(
            "user-prompt-submit",
            &json!({"session_id": "session_kr_ul"}),
            &paths,
            now,
        );
        assert_eq!(out.exit_code, 0);
        load_state(&paths).unwrap().sessions["session_kr_ul"]
            .alerts
            .get("unknown_limit")
            .cloned()
    };
    assert!(
        run_case(100_000, "kr-ul-high").is_none_or(|v| v != json!(true)),
        "50k tokens < 100k threshold must not warn"
    );
    assert_eq!(
        run_case(10_000, "kr-ul-low"),
        Some(json!(true)),
        "50k tokens >= 10k threshold must warn"
    );
}

fn rotated_log_count(log_file: &Path) -> usize {
    let dir = log_file.parent().unwrap();
    let prefix = format!("{}.", log_file.file_name().unwrap().to_string_lossy());
    fs::read_dir(dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
        .count()
}

#[test]
fn kr_log_max_bytes_behavior_reader() {
    let run_case = |max_bytes: u64, tag: &str| -> (usize, bool) {
        let home = basic_home(tag);
        home.write_config(&json!({"log_max_bytes": max_bytes, "log_keep": 3}));
        let paths = home.paths();
        let msg = "x".repeat(300);
        for i in 0..10 {
            lh_core::log(&paths, &format!("{msg}{i}"));
        }
        (rotated_log_count(&paths.log_file), paths.log_file.exists())
    };
    let (c_big, exists_big) = run_case(1_048_576, "kr-logmax-big");
    let (c_small, exists_small) = run_case(256, "kr-logmax-small");
    assert!(exists_big && exists_small);
    assert_eq!(c_big, 0, "log_max_bytes=1MiB must not rotate 10 lines");
    assert!(
        c_small >= 1,
        "log_max_bytes=256B must rotate after exceeding threshold"
    );
}

#[test]
fn kr_log_keep_behavior_reader() {
    let run_case = |keep: u64, tag: &str| -> (usize, Vec<bool>) {
        let home = basic_home(tag);
        home.write_config(&json!({"log_max_bytes": 300, "log_keep": keep}));
        let paths = home.paths();
        let msg = "y".repeat(300);
        for i in 0..40 {
            lh_core::log(&paths, &format!("{msg}{i}"));
        }
        let present: Vec<bool> = (1..=4)
            .map(|i| lh_core::with_suffix(&paths.log_file, &format!(".{i}")).exists())
            .collect();
        (rotated_log_count(&paths.log_file), present)
    };
    let (n1, p1) = run_case(1, "kr-logkeep1");
    let (n3, p3) = run_case(3, "kr-logkeep3");
    assert_eq!(n1, 1, "log_keep=1 keeps exactly 1 numbered backup: {p1:?}");
    assert_eq!(p1, vec![true, false, false, false]);
    assert_eq!(n3, 3, "log_keep=3 keeps 3 numbered backups: {p3:?}");
    assert_eq!(p3, vec![true, true, true, false]);
}

#[test]
fn kr_state_lock_timeout_ms_behavior_reader() {
    let fx = GovFx::new("kr-lockto", json!({"state_lock_timeout_ms": 40}));
    let owner = acquire_state_lock(&fx.paths, 5_000)
        .unwrap()
        .expect("lock acquired");
    let p2 = fx.paths.clone();
    let holder = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        release_state_lock(&p2, &owner);
    });

    let opts = UpdateOptions {
        timeout_ms: None,
        required: false,
    };
    let start_a = Instant::now();
    let ra = update_state(&fx.paths, &opts, |_| ()).expect("update_state ok");
    let elapsed_a = start_a.elapsed();
    assert!(
        ra.is_none(),
        "config state_lock_timeout_ms=40 must give Ok(None) while lock held"
    );
    assert!(
        elapsed_a < Duration::from_millis(280),
        "short timeout must return before holder release: {elapsed_a:?}"
    );
    assert!(
        fx.paths.lock_file.exists(),
        "holder still holds lock right after short timeout"
    );

    fx.write_cfg(
        &json!({"launch": "none", "governance_enabled": true, "state_lock_timeout_ms": 1500}),
    );
    let rb = update_state(&fx.paths, &opts, |_| 77i64).expect("update_state b ok");
    assert_eq!(
        rb,
        Some(77),
        "config state_lock_timeout_ms=1500 waits and acquires after release"
    );
    holder.join().expect("holder join");
    assert!(!fx.paths.lock_file.exists(), "lock released cleanly");
}

#[test]
fn kr_api_timeout_ms_behavior_reader() {
    let server = MiniHttp::start(250, |_m, _p| {
        (200, json!({"code": 0, "data": {"ok": true}}).to_string())
    });
    let fx = GovFx::new("kr-apitimeout", json!({}));
    fs::write(fx.paths.home.join("server.token"), b"tok-kr-timeout").unwrap();
    let inst = lh_core::ServerInstance {
        host: "127.0.0.1".to_string(),
        port: server.port,
        heartbeat_at: now_ms() as f64,
        server_id: Value::Null,
    };
    let call_opts = lh_core::ApiCallOptions {
        timeout_ms: None,
        try_all: false,
        instance: Some(&inst),
    };

    fx.write_cfg(&json!({"api_timeout_ms": 80}));
    let ra = lh_core::api_call(
        &fx.paths,
        "GET",
        "/api/v1/sessions/slow",
        None,
        &call_opts,
        now_ms(),
    );
    let err_a = ra.expect_err("api_timeout_ms=80 must time out on 250ms response");
    assert!(
        err_a.message().contains("请求超时"),
        "got {}",
        err_a.message()
    );

    fx.write_cfg(&json!({"api_timeout_ms": 2_000}));
    let rb = lh_core::api_call(
        &fx.paths,
        "GET",
        "/api/v1/sessions/slow",
        None,
        &call_opts,
        now_ms(),
    );
    assert_eq!(
        rb.expect("api_timeout_ms=2000 succeeds"),
        json!({"ok": true})
    );
}

fn run_launch_attempt_case(api_attempts: u64, tag: &str) -> (usize, usize, bool, String, usize) {
    let server = MiniHttp::start(0, |m, p| {
        if m == "POST" && p == "/api/v1/sessions" {
            return (
                200,
                json!({"code": 0, "data": {"id": "child_kr_att", "workspace_id": Value::Null}})
                    .to_string(),
            );
        }
        if m == "POST" && p.ends_with("/profile") {
            return (
                200,
                json!({"code": 50001, "msg": "profile boom"}).to_string(),
            );
        }
        (200, json!({"code": 0, "data": {}}).to_string())
    });
    let fx = GovFx::new(tag, json!({}));
    fx.write_cfg(
        &json!({"launch": "api", "governance_enabled": true, "api_attempts": api_attempts}),
    );
    fs::write(fx.paths.home.join("server.token"), b"tok-kr-attempts").unwrap();
    let inst = lh_core::ServerInstance {
        host: "127.0.0.1".to_string(),
        port: server.port,
        heartbeat_at: now_ms() as f64,
        server_id: Value::Null,
    };
    let pf = lh_core::PreflightResult {
        ok: true,
        stage: None,
        outcome: None,
        error: None,
        instance: Some(inst.clone()),
        session_info: Some(
            json!({"id": "src_kr", "title": "t", "agent_config": {"model": "test/model"}}),
        ),
        model: Some("test/model".to_string()),
        model_source: Some("agent_config".to_string()),
        warnings: Vec::new(),
    };
    let cwd = fx.project_str();
    let native_cwd = lh_core::resolve_path(&cwd).to_string_lossy().to_string();
    let fwd_cwd = lh_core::normalize_cwd_for_api(&cwd);
    let cwd_n = if fwd_cwd == native_cwd { 1 } else { 2 };
    let opts = lh_core::LaunchOptions {
        session_id: "src_kr",
        cwd: &cwd,
        handoff_prompt: "F3 kr api_attempts",
        session_info: None,
        instance: Some(&inst),
        goal_title: None,
        handoff_id: None,
        preflight: Some(&pf),
        retry_delay_ms: 0,
    };
    let res = lh_core::launch_kimi_session(&fx.paths, &opts, None).expect("launch_kimi_session Ok");
    let calls = server.calls();
    let create_count = calls
        .iter()
        .filter(|(m, p)| m == "POST" && p == "/api/v1/sessions")
        .count();
    let profile_count = calls
        .iter()
        .filter(|(m, p)| m == "POST" && p.ends_with("/profile"))
        .count();
    (
        create_count,
        profile_count,
        res.ok,
        res.error.unwrap_or_default(),
        cwd_n,
    )
}

#[test]
fn kr_api_attempts_behavior_reader() {
    let (c_a, p_a, ok_a, err_a, cwd_n_a) = run_launch_attempt_case(1, "kr-att-a");
    let (c_b, p_b, ok_b, err_b, cwd_n_b) = run_launch_attempt_case(4, "kr-att-b");
    let exp_a = 1 + (cwd_n_a - 1);
    let exp_b = 4 + (cwd_n_b - 1);
    assert_eq!(
        c_a, 1,
        "first create succeeds then profile fails; create not repeated"
    );
    assert_eq!(c_b, 1);
    assert_eq!(p_a, exp_a, "api_attempts=1 profile attempts count");
    assert_eq!(p_b, exp_b, "api_attempts=4 profile attempts count");
    assert_ne!(p_a, p_b);
    assert!(!ok_a && !ok_b);
    assert!(err_a.contains(&format!("在第 {exp_a} 次尝试后")), "{err_a}");
    assert!(err_b.contains(&format!("在第 {exp_b} 次尝试后")), "{err_b}");
}

#[test]
fn kr_governance_enabled_behavior_reader() {
    let fx = GovFx::new("kr-gov-en", json!({"governance_enabled": true}));
    let name_v = Value::String("get_governance_state".to_string());
    let ok_v =
        lh_core::tools::dispatch_tool(&fx.paths, Some(&name_v), &json!({"session_id": fx.sid}))
            .expect("governance_enabled=true allows tool");
    assert!(
        ok_v.is_object(),
        "governance envelope must be object: {ok_v}"
    );

    fx.write_cfg(&json!({"governance_enabled": false}));
    let err =
        lh_core::tools::dispatch_tool(&fx.paths, Some(&name_v), &json!({"session_id": fx.sid}))
            .expect_err("governance_enabled=false rejects governance tool");
    assert!(err.message().contains("未知工具"), "got {}", err.message());
}

#[test]
fn kr_intent_gate_behavior_reader() {
    let fx_off = GovFx::new(
        "kr-ig-off",
        json!({"intent_gate": "off", "governance_enabled": true}),
    );
    let r_off = fx_off.call("record_intent_review", json!({
        "classification": "error", "decision": "continue", "scope": "session", "tasks": tasks_one()
    }));
    assert_eq!(r_off["ok"], json!(true));
    assert_eq!(r_off["gate"], json!("off"));
    assert!(
        fx_off.intent_extra().is_none(),
        "off short-circuit writes no intent state"
    );

    let cont_args = json!({
        "classification": "material_gap",
        "decision": "continue",
        "gaps": [{"code": "G-TARGET", "detail": "目标不明"}],
        "assumptions": [{"id": "A1", "text": "t", "basis": "b", "impact_if_wrong": "i"}],
        "tasks": tasks_one(),
    });
    let fx_ask = GovFx::new(
        "kr-ig-ask",
        json!({"intent_gate": "ask", "governance_enabled": true}),
    );
    let r_ask = fx_ask.call("record_intent_review", cont_args.clone());
    let fx_sf = GovFx::new(
        "kr-ig-sf",
        json!({"intent_gate": "self_fill", "governance_enabled": true}),
    );
    let r_sf = fx_sf.call("record_intent_review", cont_args);
    assert_eq!(
        r_sf["ok"],
        json!(true),
        "self_fill allows material_gap continue with assumptions: {r_sf}"
    );
    assert_eq!(r_sf["gate"], json!("self_fill_continue"));
    assert_ne!(
        r_ask["gate"],
        json!("self_fill_continue"),
        "ask mode must not take self_fill_continue"
    );
    assert!(
        r_ask["gate"] == json!("ask") || r_ask["ok"] == json!(false),
        "ask mode gate/ok must differ: {r_ask}"
    );
}

#[test]
fn kr_intent_gate_ask_budget_behavior_reader() {
    let ask_args = json!({
        "classification": "material_gap",
        "decision": "ask",
        "gaps": [{"code": "G-TARGET", "detail": "目标不明"}],
        "tasks": tasks_one(),
    });
    let fx1 = GovFx::new(
        "kr-b1",
        json!({"intent_gate": "ask", "intent_gate_ask_budget": 1, "governance_enabled": true}),
    );
    let r1_a = fx1.call("record_intent_review", ask_args.clone());
    assert_eq!(r1_a["ok"], json!(true));
    assert_eq!(r1_a["asks_remaining"]["G-TARGET"], json!(0));
    let r1_b = fx1.call("record_intent_review", ask_args.clone());
    assert_eq!(
        r1_b["ok"],
        json!(false),
        "budget=1 second ask must be rejected: {r1_b}"
    );
    assert_eq!(r1_b["asks_remaining"]["G-TARGET"], json!(0));

    let fx3 = GovFx::new(
        "kr-b3",
        json!({"intent_gate": "ask", "intent_gate_ask_budget": 3, "governance_enabled": true}),
    );
    let r3_a = fx3.call("record_intent_review", ask_args.clone());
    assert_eq!(r3_a["ok"], json!(true));
    assert_eq!(r3_a["asks_remaining"]["G-TARGET"], json!(2));
    let r3_b = fx3.call("record_intent_review", ask_args);
    assert_eq!(
        r3_b["ok"],
        json!(true),
        "budget=3 second ask still allowed: {r3_b}"
    );
    assert_eq!(r3_b["asks_remaining"]["G-TARGET"], json!(1));
}

#[test]
fn kr_intent_gate_scope_default_behavior_reader() {
    let quote = "这次授权省略 scope 切 self_fill";
    let run_case = |default_scope: &str, tag: &str| -> (bool, Value, String) {
        let fx = GovFx::new(
            tag,
            json!({
                "intent_gate": "ask", "intent_gate_scope_default": default_scope, "governance_enabled": true
            }),
        );
        let v = json!({
            "session_id": fx.sid,
            "classification": "complete",
            "decision": "continue",
            "gaps": [],
            "explicit_constraints": [],
            "preserved_verbatim": [],
            "tasks": tasks_one(),
            "mode_action": "self_fill",
            "source_quote": quote,
        });
        append_wire_record(
            &fx.paths,
            &fx.sid,
            "main",
            &json!({
                "type": "turn.prompt",
                "agentId": "main",
                "time": now_ms(),
                "origin": {"kind": "user", "display_text": quote, "clientMetadata": [{"display_text": quote}]},
                "input": [{"type": "text", "text": quote}],
                "trigger": "normal",
            }),
        );
        seed_tool_call(&fx.paths, &fx.sid, RECORD_INTENT_TOOL_NAME, &v);
        let resp = fx.call("record_intent_review", v);
        let ok = resp["ok"].as_bool().unwrap_or(false);
        let cfg_after = fx.read_cfg_json();
        let mode = load_state(&fx.paths).unwrap().sessions[&fx.sid]
            .get_extra("intent")
            .and_then(|i| i.get("mode").cloned())
            .unwrap_or(Value::Null);
        (
            ok,
            cfg_after["intent_gate"].clone(),
            mode.as_str().unwrap_or("").to_string(),
        )
    };
    let (ok_s, gate_s, mode_s) = run_case("session", "kr-scdef-session");
    let (ok_g, gate_g, mode_g) = run_case("global", "kr-scdef-global");
    assert!(
        ok_s && ok_g,
        "both self_fill scope default mode_action calls must succeed"
    );
    assert_eq!(mode_s, "self_fill");
    assert_eq!(mode_g, "self_fill");
    assert_eq!(
        gate_s,
        json!("ask"),
        "session default must NOT modify config.json intent_gate"
    );
    assert_eq!(
        gate_g,
        json!("self_fill"),
        "global default MUST write config.json intent_gate=self_fill"
    );
}

fn seed_scope_src(fx: &GovFx) {
    let now = now_ms();
    update_state(&fx.paths, &UpdateOptions::default(), |s| {
        let sess = s.sessions.get_mut(&fx.sid).unwrap();
        let mut sc = ScopeState {
            paths: vec!["src/".into()],
            scope_id: Some("ws_seed".into()),
            scope_ids: vec!["ws_seed".into()],
            task_id: Some("task_seed".into()),
            next_batch_index: 1,
            downgraded_advisory: false,
            ..Default::default()
        };
        sc.scopes.insert(
            "ws_seed".into(),
            ScopeSnapshot {
                paths: vec!["src/".into()],
                created_at: now,
            },
        );
        write_scope(sess, &sc);
    })
    .unwrap()
    .unwrap();
}

#[test]
fn kr_write_scope_enforce_behavior_reader() {
    let run_case = |mode: &str, tag: &str| -> (i32, bool) {
        let fx = GovFx::new(
            tag,
            json!({
                "governance_enabled": true, "write_scope_enforce": mode, "threshold": 0.99, "model_limit": 100_000
            }),
        );
        seed_scope_src(&fx);
        let out = run_hook(
            "pre-tool-use",
            &json!({
                "hook_event_name": "PreToolUse", "session_id": fx.sid, "cwd": fx.project_str(),
                "tool_name": "Write", "tool_input": {"file_path": "outside_kr/b.txt", "content": "x"},
            }),
            &fx.paths,
            now_ms(),
        );
        let downgraded = load_state(&fx.paths).unwrap().sessions[&fx.sid]
            .get_extra("scope")
            .and_then(|s| s.get("downgraded_advisory"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        (out.exit_code, downgraded)
    };
    let (exit_strict, down_strict) = run_case("strict", "kr-wse-strict");
    let (exit_adv, _) = run_case("advisory", "kr-wse-advisory");
    assert_eq!(
        exit_strict, 2,
        "write_scope_enforce=strict must block out-of-scope Write PreToolUse"
    );
    assert!(
        !down_strict,
        "strict PreToolUse block must not self-downgrade"
    );
    assert_eq!(
        exit_adv, 0,
        "write_scope_enforce=advisory must allow PreToolUse exit 0"
    );
}

fn run_begin_batch_case(
    autonomy_cfg: Value,
    purpose: &str,
    paths_arr: Vec<&str>,
    est_files: u64,
    tag: &str,
) -> (bool, String) {
    let fx = GovFx::new(
        tag,
        json!({
            "governance_enabled": true,
            "autonomy": autonomy_cfg,
        }),
    );
    let paths_val = json!(paths_arr);
    let decl = fx.call(
        "declare_write_scope",
        json!({
            "paths": paths_val.clone(),
        }),
    );
    assert_eq!(
        decl["ok"],
        json!(true),
        "declare_write_scope must succeed: {decl}"
    );

    let sc = load_state(&fx.paths).unwrap().sessions[&fx.sid]
        .get_extra("scope")
        .cloned()
        .expect("scope stored");
    let task_id = sc
        .get("task_id")
        .and_then(Value::as_str)
        .unwrap_or("task_kr")
        .to_string();
    let scope_id = sc
        .get("scope_id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            sc.get("scope_ids")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default();
    let batch_index = sc
        .get("next_batch_index")
        .and_then(Value::as_u64)
        .unwrap_or(1);

    let resp = fx.call(
        "begin_write_batch",
        json!({
            "task_id": task_id,
            "scope_id": scope_id,
            "batch_index": batch_index,
            "estimated_files": est_files,
            "estimated_loc": 10,
            "paths": paths_val,
            "purpose": purpose,
        }),
    );
    (
        resp["ok"].as_bool().unwrap_or(false),
        resp["rejected_reason"].as_str().unwrap_or("").to_string(),
    )
}

#[test]
fn kr_autonomy_behavior_reader() {
    for (field, purpose) in [
        ("cleanup", "cleanup"),
        ("refactor", "refactor"),
        ("bugfix", "bugfix"),
    ] {
        let mut a_on = serde_json::Map::new();
        a_on.insert(field.to_string(), json!(true));
        a_on.insert("vcs_requirement".to_string(), json!("never_check"));
        let mut a_off = serde_json::Map::new();
        a_off.insert(field.to_string(), json!(false));
        a_off.insert("vcs_requirement".to_string(), json!("never_check"));
        let (ok_on, _) = run_begin_batch_case(
            Value::Object(a_on),
            purpose,
            vec!["src/a.txt"],
            1,
            &format!("kr-aut-{purpose}-on"),
        );
        let (ok_off, reason_off) = run_begin_batch_case(
            Value::Object(a_off),
            purpose,
            vec!["src/a.txt"],
            1,
            &format!("kr-aut-{purpose}-off"),
        );
        assert!(
            ok_on,
            "autonomy.{field}=true must allow purpose {purpose} batch"
        );
        assert!(
            !ok_off,
            "autonomy.{field}=false must reject purpose {purpose} batch: {reason_off}"
        );
    }

    let (ok_small, reason_small) = run_begin_batch_case(
        json!({"max_files": 1, "vcs_requirement": "never_check"}),
        "task_product",
        vec!["src/a.txt", "src/b.txt"],
        2,
        "kr-aut-mf1",
    );
    let (ok_large, _) = run_begin_batch_case(
        json!({"max_files": 5, "vcs_requirement": "never_check"}),
        "task_product",
        vec!["src/a.txt", "src/b.txt"],
        2,
        "kr-aut-mf5",
    );
    assert!(
        !ok_small,
        "autonomy.max_files=1 must reject 2-file batch: {reason_small}"
    );
    assert!(ok_large, "autonomy.max_files=5 must allow 2-file batch");
}

#[test]
fn kr_deny_actions_behavior_reader() {
    assert_eq!(DEFAULT_DENY_ACTIONS.len(), 6);
    assert!(DEFAULT_DENY_ACTIONS.contains(&"publish"));
    assert!(DEFAULT_DENY_ACTIONS.contains(&"delete_non_temp"));

    let run_case = |deny: Value, tag: &str| -> i32 {
        let fx = GovFx::new(
            tag,
            json!({
                "governance_enabled": true, "write_scope_enforce": "advisory", "deny_actions": deny
            }),
        );
        let out = run_hook(
            "pre-tool-use",
            &json!({
                "hook_event_name": "PreToolUse", "session_id": fx.sid, "cwd": fx.project_str(),
                "tool_name": "Bash", "tool_input": {"command": "npm publish"},
            }),
            &fx.paths,
            now_ms(),
        );
        out.exit_code
    };
    assert_eq!(
        run_case(json!(["publish"]), "kr-deny-on"),
        2,
        "deny_actions with publish blocks npm publish check"
    );
    assert_ne!(
        run_case(json!([]), "kr-deny-off"),
        2,
        "deny_actions empty does not block on publish deny"
    );
}

#[test]
fn kr_trace_enabled_behavior_reader() {
    let fx = GovFx::new("kr-trace-en", json!({"trace_enabled": true}));
    let name_v = Value::String("trace_wire".to_string());
    let v = lh_core::tools::dispatch_tool(&fx.paths, Some(&name_v), &json!({"session_id": fx.sid}))
        .expect("trace_enabled=true allows trace_wire");
    assert_eq!(
        v["tool"],
        json!("trace_wire"),
        "trace envelope tool field: {v}"
    );
    assert!(v["ok"].is_boolean());

    fx.write_cfg(&json!({"trace_enabled": false}));
    let err =
        lh_core::tools::dispatch_tool(&fx.paths, Some(&name_v), &json!({"session_id": fx.sid}))
            .expect_err("trace_enabled=false rejects trace_wire");
    assert!(err.message().contains("未知工具"), "got {}", err.message());
}

fn setup_continuation_fixture(enabled: bool, tag: &str) -> (GovFx, String, Value) {
    let fx = GovFx::new(
        tag,
        json!({
            "continuation_enabled": enabled, "governance_enabled": true
        }),
    );
    let gid = format!("goal_kr_cont_{tag}");
    let pr = fx.project_str();
    let archive_s = fx
        .project
        .join(lh_core::ARCHIVE_FILENAME)
        .to_string_lossy()
        .to_string();
    update_state(&fx.paths, &UpdateOptions::default(), |s| {
        if let Some(sess) = s.sessions.get_mut(&fx.sid) {
            sess.set_extra("goal_id", json!(gid.clone()));
        }
        s.goals.insert(
            gid.clone(),
            Goal::new(json!({
                "id": gid.clone(), "project_root": pr.clone(), "archive_path": archive_s.clone(), "status": "active"
            })
            .as_object()
            .unwrap()
            .clone()),
        );
    })
    .unwrap()
    .unwrap();
    let quote = "一直推进直到本次额度耗尽或意外中断";
    let args = json!({
        "session_id": fx.sid,
        "goal_id": gid,
        "action": "grant",
        "mode": "until_done",
        "scope": ["production", "toolchain"],
        "stop_conditions": ["goal_complete", "quota_exhausted"],
        "source_quote": quote,
    });
    seed_user_prompt(&fx.paths, &fx.sid, quote);
    seed_tool_call(&fx.paths, &fx.sid, "record_continuation_directive", &args);
    (fx, gid, args)
}

#[test]
fn kr_continuation_enabled_behavior_reader() {
    let (fx_on, gid_on, args_on) = setup_continuation_fixture(true, "kr-cont-on");
    let name_v = Value::String("record_continuation_directive".to_string());
    let out_on = lh_core::tools::dispatch_tool(&fx_on.paths, Some(&name_v), &args_on)
        .expect("record_continuation_directive grant ok");
    assert_eq!(out_on["ok"], json!(true), "grant must succeed: {out_on}");
    assert_eq!(out_on["status"], json!("active"));
    let st_on = load_state(&fx_on.paths).unwrap();
    assert_eq!(
        st_on.goals[&gid_on]
            .get("continuation")
            .and_then(|c| c.get("status")),
        Some(&json!("active"))
    );

    let (fx_off, gid_off, args_off) = setup_continuation_fixture(false, "kr-cont-off");
    let res_off = lh_core::tools::dispatch_tool(&fx_off.paths, Some(&name_v), &args_off);
    assert!(
        res_off.is_err(),
        "continuation_enabled=false must reject tool"
    );
    assert!(res_off.unwrap_err().message().contains("未知工具"));
    let st_off = load_state(&fx_off.paths).unwrap();
    assert!(
        st_off.goals[&gid_off].get("continuation").is_none(),
        "disabled grant must not write continuation state"
    );
}

// 五要素正式关闭（合理设计边界非欠账）：第 10 键是 09 L00 人工现场核对 D8 判据 2 的人工查表参数。
// 09 L00 合同规定该硬门由阶段执行者现场核对；mcp-server.mjs:33 activeSessions 固定用 lib.LIVE_SESSION_MS 过滤 s.last_seen。
// 硬证据：FE/fix1/production-wire-grep-evidence.txt（src/ 仅 config.rs 解析，2.8.0 fixture 全目录 0 命中）。
// 关闭登记：FE/difference-register-f3.md 的 PWA-01 五要素正式关闭条目（主会话技术自决，提请独立总审复核）。
// 本测试走磁盘 config.json -> load_config -> serde_json::to_value 外部 JSON 面，钉死 A/B 输出差异、默认值与 positive_floor 回退。
#[test]
fn kr_production_wire_active_ms_config_surface_formal_closure() {
    let home = basic_home("kr-pwa-closure");
    let paths = home.paths();

    home.write_config(&json!({"production_wire_active_ms": 900_000}));
    let cfg_a = load_config(&paths).unwrap();
    let va = serde_json::to_value(&cfg_a).unwrap();
    assert_eq!(va.as_object().unwrap().len(), 28);
    assert_eq!(va["production_wire_active_ms"], json!(900_000));
    assert_eq!(
        va["wire_active_ms"],
        json!(lh_core::config::DEFAULT_WIRE_ACTIVE_MS)
    );

    home.write_config(&json!({"production_wire_active_ms": 300_000}));
    let cfg_b = load_config(&paths).unwrap();
    let vb = serde_json::to_value(&cfg_b).unwrap();
    assert_eq!(vb.as_object().unwrap().len(), 28);
    assert_eq!(vb["production_wire_active_ms"], json!(300_000));
    assert_ne!(
        va["production_wire_active_ms"],
        vb["production_wire_active_ms"]
    );

    home.write_config(&json!({}));
    let cfg_def = load_config(&paths).unwrap();
    let vdef = serde_json::to_value(&cfg_def).unwrap();
    assert_eq!(
        lh_core::config::DEFAULT_PRODUCTION_WIRE_ACTIVE_MS,
        1_800_000
    );
    assert_eq!(
        vdef["production_wire_active_ms"],
        json!(lh_core::config::DEFAULT_PRODUCTION_WIRE_ACTIVE_MS)
    );
    assert_eq!(vdef["production_wire_active_ms"], json!(1_800_000));

    for bad in [json!(0), json!(-5), json!("abc")] {
        home.write_config(&json!({"production_wire_active_ms": bad}));
        let cfg_bad = load_config(&paths).unwrap();
        let vbad = serde_json::to_value(&cfg_bad).unwrap();
        assert_eq!(
            vbad["production_wire_active_ms"],
            json!(1_800_000),
            "positive_floor fallback to default for {bad}"
        );
    }

    let round_trip: lh_core::config::Config = serde_json::from_value(va.clone()).unwrap();
    assert_eq!(round_trip, cfg_a);
    assert!(cfg_a.extra.get("production_wire_active_ms").is_none());
    assert_eq!(
        KNOWN_KEYS
            .iter()
            .filter(|k| **k == "production_wire_active_ms")
            .count(),
        1
    );
}
