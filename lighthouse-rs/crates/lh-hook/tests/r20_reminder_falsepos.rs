use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lh_core::governance::hook::is_steer_payload;
use lh_core::steer_common::{SteerTransport, TransportResult};
use lh_core::{Paths, UpdateOptions, load_config, register_session, update_state};
use lh_hook::boss_req_steer::{BossReqSteerOutcome, run_boss_req_steer_with_transport};
use lh_hook::run_hook;
use lh_hook::subagent_wait::post_tool_wait_intervention_with_transport;
use serde_json::{Value, json};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

#[derive(Default)]
struct MockTransport {
    posts: RefCell<Vec<Value>>,
}
impl SteerTransport for MockTransport {
    fn get(&self, _p: &str, _t: u64) -> TransportResult {
        TransportResult::Ok {
            status: 200,
            json: Some(json!({"code": 0, "data": {"activity": "turn"}})),
        }
    }
    fn post_json(&self, _p: &str, body: &Value, _t: u64) -> TransportResult {
        self.posts.borrow_mut().push(body.clone());
        TransportResult::Ok {
            status: 200,
            json: Some(json!({"code": 0})),
        }
    }
}

struct ReentrantTransport {
    posts: RefCell<Vec<Value>>,
    inner: RefCell<Option<BossReqSteerOutcome>>,
    paths: Paths,
    sid: String,
    inner_at_ms: i64,
    fired: std::cell::Cell<bool>,
}
impl SteerTransport for ReentrantTransport {
    fn get(&self, _p: &str, _t: u64) -> TransportResult {
        TransportResult::Ok {
            status: 200,
            json: Some(json!({"code": 0, "data": {"activity": "turn"}})),
        }
    }
    fn post_json(&self, _p: &str, body: &Value, _t: u64) -> TransportResult {
        self.posts.borrow_mut().push(body.clone());
        if !self.fired.replace(true) {
            let out = run_boss_req_steer_with_transport(
                &self.paths,
                &self.sid,
                self.inner_at_ms,
                Some(self),
            );
            *self.inner.borrow_mut() = Some(out);
        }
        TransportResult::Ok {
            status: 200,
            json: Some(json!({"code": 0})),
        }
    }
}

struct Fx {
    root: PathBuf,
    paths: Paths,
    sid: String,
    sdir: PathBuf,
    project: PathBuf,
}
impl Drop for Fx {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Fx {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "lh-r20-hook-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        let home = root.join("home");
        let project = root.join("proj");
        fs::create_dir_all(home.join("lighthouse")).unwrap();
        fs::create_dir_all(&project).unwrap();
        fs::write(home.join("config.toml"), "default_model = \"test/model\"\n\n[models.\"test/model\"]\nmodel = \"test/model\"\nmax_context_size = 100_000\n").unwrap();
        let paths = Paths::new(&home);
        fs::write(&paths.config_file, json!({"launch": "none", "governance_enabled": true, "subagent_wait_guard": true, "model_limit": 100_000}).to_string()).unwrap();
        let sid = format!("session_r20_{tag}");
        let gid = format!("goal_r20_{tag}");
        let sdir = home.join("sessions/wd_test").join(&sid);
        fs::create_dir_all(sdir.join("agents/main")).unwrap();
        fs::write(sdir.join("state.json"), json!({"id": sid, "cwd": project.to_string_lossy(), "createdAt": now_ms(), "updatedAt": now_ms(), "agents": {"main": {"type": "main"}}}).to_string()).unwrap();
        fs::write(sdir.join("agents/main/wire.jsonl"), b"").unwrap();
        let ap = project.join("archive.md").to_string_lossy().to_string();
        fs::write(&ap, "# a\n").unwrap();
        let (p2, sid_c, prj, ap_c, gid_c) = (
            paths.clone(),
            sid.clone(),
            project.to_string_lossy().to_string(),
            ap.clone(),
            gid.clone(),
        );
        update_state(&paths, &UpdateOptions::default(), move |s| {
            register_session(
                s,
                &p2,
                &sid_c,
                Some(&prj),
                "session-start",
                "disk",
                now_ms(),
            )
            .unwrap();
            if let Some(sess) = s.sessions.get_mut(&sid_c) {
                sess.set_extra("goal_id", json!(gid_c.clone()));
            }
            let g = s.goals.entry(gid_c.clone()).or_default();
            g.fields.insert("id".into(), json!(gid_c.clone()));
            g.fields.insert("status".into(), json!("active"));
            g.fields.insert("project_root".into(), json!(prj.clone()));
            g.fields.insert("archive_path".into(), json!(ap_c.clone()));
        })
        .unwrap()
        .unwrap();
        Self {
            root,
            paths,
            sid,
            sdir,
            project,
        }
    }

    fn append_main(&self, v: &Value) {
        let p = self.sdir.join("agents/main/wire.jsonl");
        let mut s = fs::read_to_string(&p).unwrap_or_default();
        s.push_str(&format!("{}\n", v));
        fs::write(p, s).unwrap();
    }

    fn tool_call(&self, tcid: &str, name: &str, args: Value, turn: &str, step: i64, t: i64) {
        self.append_main(&json!({
            "type": "context.append_loop_event", "agentId": "main", "time": t,
            "event": {"type": "tool.call", "toolCallId": tcid, "name": name, "args": args, "turnId": turn, "step": step, "stepUuid": format!("su-{turn}-{step}")}
        }));
    }

    fn write_agent_running(&self, aid: &str, t: i64) {
        let p = self.sdir.join("agents").join(aid).join("wire.jsonl");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, format!("{}\n", json!({"type": "turn.prompt", "origin": {"kind": "system_trigger", "name": "subagent"}, "time": t}))).unwrap();
    }

    fn add_marker(&self, name: &str, at: i64) {
        let sid = self.sid.clone();
        update_state(&self.paths, &UpdateOptions::default(), move |s| {
            if let Some(sess) = s.sessions.get_mut(&sid) {
                sess.subagents
                    .insert(name.to_string(), json!({"started_at": at, "count": 1}));
            }
        })
        .unwrap()
        .unwrap();
    }

    fn post(
        &self,
        tool: &str,
        tcid: &str,
        mock: &MockTransport,
        now: i64,
    ) -> Option<lh_hook::HookOutcome> {
        let cfg = load_config(&self.paths).unwrap();
        let payload = json!({"session_id": self.sid, "tool_name": tool, "tool_call_id": tcid, "tool_output": "ok"});
        post_tool_wait_intervention_with_transport(
            &self.paths,
            &self.sid,
            &cfg,
            &payload,
            now,
            Some(mock),
        )
        .unwrap()
    }
}

#[test]
fn r20_foreground_parallel_sibling_does_not_trigger_wait_guard() {
    let fx = Fx::new("fgpar");
    let t0 = now_ms() - 1_000;
    fx.tool_call("tc_edit", "Edit", json!({"path": "a.md"}), "4", 14, t0);
    fx.tool_call(
        "tool_SNohxvzzuNjNC2MEW3zuKOTF",
        "Agent",
        json!({"subagent_type": "explore", "prompt": "x"}),
        "4",
        14,
        t0 + 2,
    );
    fx.append_main(&json!({"type": "subagent.spawned", "subagentId": "agent-0", "subagentName": "explore", "parentToolCallId": "tool_SNohxvzzuNjNC2MEW3zuKOTF", "runInBackground": false, "time": t0 + 5}));
    fx.write_agent_running("agent-0", t0 + 6);
    fx.add_marker("explore", t0 + 6);

    let mock = MockTransport::default();
    let out = fx.post("Edit", "tc_edit", &mock, t0 + 150);
    assert!(
        out.is_none(),
        "foreground subagent in same parallel batch must never trigger wait guard: {out:?}"
    );
    assert!(
        mock.posts.borrow().is_empty(),
        "zero steer POSTs for foreground subagent"
    );
}

#[test]
fn r20_background_subagent_counts_one_and_only_flags_later_step_not_spawn_batch() {
    let fx = Fx::new("bg");
    let t0 = now_ms() - 1_000;
    fx.tool_call("tc_sib", "Bash", json!({"command": "ls"}), "4", 14, t0);
    fx.tool_call(
        "tc_agent",
        "Agent",
        json!({"subagent_type": "coder", "run_in_background": true, "prompt": "x"}),
        "4",
        14,
        t0 + 2,
    );
    fx.append_main(&json!({"type": "subagent.spawned", "subagentId": "agent-0", "subagentName": "coder", "parentToolCallId": "tc_agent", "runInBackground": true, "time": t0 + 5}));
    fx.write_agent_running("agent-0", t0 + 6);
    fx.add_marker("coder", t0 + 6);

    let mock = MockTransport::default();
    let out_same = fx.post("Bash", "tc_sib", &mock, t0 + 150);
    assert!(
        out_same.is_none(),
        "same-batch sibling of background Agent spawn is not dry-wait spinning: {out_same:?}"
    );
    assert!(mock.posts.borrow().is_empty());

    fx.tool_call(
        "tc_later",
        "Bash",
        json!({"command": "ls"}),
        "4",
        15,
        t0 + 2_000,
    );
    let out_later = fx.post("Bash", "tc_later", &mock, t0 + 2_200);
    assert!(
        out_later.is_some(),
        "later-step non-whitelist tool while background subagent runs should trigger guard"
    );
    let all_text = format!(
        "{} {}",
        out_later.as_ref().map(|o| o.stdout.as_str()).unwrap_or(""),
        mock.posts
            .borrow()
            .last()
            .map(|v| v.to_string())
            .unwrap_or_default()
    );
    assert!(
        all_text.contains("1 个后台子代理（agent-0）"),
        "guidance must name exactly 1 subagent agent-0: {all_text}"
    );
}

#[test]
fn r20_stale_delayed_wait_prompt_gets_live_recheck_without_stacked_reminders() {
    let fx = Fx::new("upsrecheck");
    let stale_text = "【灯塔子代理等待保护 · 非用户输入】你（主会话）刚在 3 个后台子代理（agent-0、call:tool_X、explore）运行期间调用了非白名单工具 Edit。子代理尚未返回反馈；按老板规则主窗口必须停止继续干活。";
    let out = run_hook(
        "user-prompt-submit",
        &json!({"session_id": fx.sid, "cwd": fx.project.to_string_lossy(), "prompt": stale_text, "is_steer": false}),
        &fx.paths,
        now_ms(),
    );
    assert_eq!(out.exit_code, 0);
    assert!(
        out.stdout.contains("送达复核") && out.stdout.contains("已失效"),
        "stale wait prompt after subagents done must get supersede line: {}",
        out.stdout
    );
    assert!(
        !out.stdout.contains("意图闸提醒") && !out.stdout.contains("写集治理待处理"),
        "guard prompt must not stack intent/write-scope reminders: {}",
        out.stdout
    );

    assert!(is_steer_payload(
        &json!({"prompt": stale_text, "is_steer": false})
    ));
    assert!(is_steer_payload(
        &json!({"prompt": "x", "prompt_id": "lh-wait-abc"})
    ));
    assert!(is_steer_payload(
        &json!({"prompt": "x", "origin": {"clientMetadata": [{"lighthouse_guard": "boss_requirement_guard"}]}})
    ));
    assert!(!is_steer_payload(
        &json!({"prompt": "老板真实输入：帮我改代码", "is_steer": false})
    ));
}

#[test]
fn r20_delivery_recheck_keeps_live_background_subagent_when_running() {
    let fx2 = Fx::new("upsrunning");
    let t1 = now_ms() - 500;
    fx2.write_agent_running("agent-9", t1);
    fx2.add_marker("agent-9", t1);
    let out2 = run_hook(
        "user-prompt-submit",
        &json!({"session_id": fx2.sid, "cwd": fx2.project.to_string_lossy(), "prompt": "【灯塔子代理等待保护 · 非用户输入】旧提醒", "is_steer": false}),
        &fx2.paths,
        now_ms(),
    );
    assert!(
        out2.stdout.contains("1 个后台子代理") && out2.stdout.contains("agent-9"),
        "live running background subagent must be named with accurate count: {}",
        out2.stdout
    );
}

#[test]
fn r20_boss_req_atomic_claim_blocks_reentrant_concurrent_send() {
    let fx = Fx::new("atomic");
    let fx_sid = fx.sid.clone();
    let t0 = now_ms();
    {
        let mut main = String::new();
        main.push_str(&format!("{}\n", json!({"type": "turn.prompt", "origin": {"kind": "user"}, "input": [{"type": "text", "text": "老板第一条未核实需求"}], "time": t0 - 100})));
        fs::write(fx.sdir.join("agents/main/wire.jsonl"), main).unwrap();
    }
    let transport = ReentrantTransport {
        posts: RefCell::new(Vec::new()),
        inner: RefCell::new(None),
        paths: fx.paths.clone(),
        sid: fx_sid,
        inner_at_ms: t0 + 30,
        fired: std::cell::Cell::new(false),
    };
    let outer = run_boss_req_steer_with_transport(&fx.paths, &fx.sid, t0, Some(&transport));
    assert_eq!(outer, BossReqSteerOutcome::SentOk);
    assert_eq!(
        transport.posts.borrow().len(),
        1,
        "concurrent process entering during HTTP POST must NOT send a duplicate (old code released lock before claim)"
    );
    assert_eq!(
        *transport.inner.borrow(),
        Some(BossReqSteerOutcome::Skipped),
        "re-entrant concurrent caller must see claimed sidecar and return Skipped"
    );
}

fn boss_sc(paths: &Paths) -> Value {
    let dir = paths.state_dir.join("boss_req_steer");
    let p = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().and_then(|s| s.to_str()) == Some("json"))
        .unwrap();
    serde_json::from_str(&fs::read_to_string(p).unwrap()).unwrap()
}
fn ok_get() -> TransportResult {
    TransportResult::Ok {
        status: 200,
        json: Some(json!({"code": 0, "data": {"activity": "turn"}})),
    }
}
fn ok_post() -> TransportResult {
    TransportResult::Ok {
        status: 200,
        json: Some(json!({"code": 0})),
    }
}

struct TimeoutFirst {
    posts: RefCell<usize>,
}
impl SteerTransport for TimeoutFirst {
    fn get(&self, _p: &str, _t: u64) -> TransportResult {
        ok_get()
    }
    fn post_json(&self, _p: &str, _b: &Value, _t: u64) -> TransportResult {
        let mut n = self.posts.borrow_mut();
        *n += 1;
        if *n == 1 {
            TransportResult::Timeout
        } else {
            ok_post()
        }
    }
}

#[test]
fn r20_timeout_unknown_delivery_never_reposts_same_batch_or_compact() {
    let fx = Fx::new("tout");
    let t = now_ms();
    fs::write(fx.sdir.join("agents/main/wire.jsonl"), format!("{}\n", json!({"type": "turn.prompt", "origin": {"kind": "user"}, "input": [{"type": "text", "text": "老板超时批次需求"}], "time": t - 10}))).unwrap();
    let tr = TimeoutFirst {
        posts: RefCell::new(0),
    };
    assert_eq!(
        run_boss_req_steer_with_transport(&fx.paths, &fx.sid, t, Some(&tr)),
        BossReqSteerOutcome::TimeoutAfterSend
    );
    assert_eq!(
        run_boss_req_steer_with_transport(&fx.paths, &fx.sid, t + 30_000, Some(&tr)),
        BossReqSteerOutcome::Skipped
    );
    assert_eq!(
        *tr.posts.borrow(),
        1,
        "timed-out batch must not repost after 30s backoff"
    );

    let fx2 = Fx::new("toutcmp");
    fs::write(fx2.sdir.join("agents/main/wire.jsonl"), format!("{}\n", json!({"type": "turn.prompt", "origin": {"kind": "user"}, "input": [{"type": "text", "text": "老板压缩重投批次需求"}], "time": t - 10}))).unwrap();
    let sid = fx2.sid.clone();
    update_state(&fx2.paths, &UpdateOptions::default(), move |s| {
        if let Some(se) = s.sessions.get_mut(&sid) {
            se.set_extra("boss_req_compact_pending", json!(true));
        }
    })
    .unwrap();
    let tr2 = TimeoutFirst {
        posts: RefCell::new(0),
    };
    assert_eq!(
        run_boss_req_steer_with_transport(&fx2.paths, &fx2.sid, t, Some(&tr2)),
        BossReqSteerOutcome::TimeoutAfterSend
    );
    for dt in [1_000, 30_000, 60_000] {
        assert_eq!(
            run_boss_req_steer_with_transport(&fx2.paths, &fx2.sid, t + dt, Some(&tr2)),
            BossReqSteerOutcome::Skipped,
            "compact timeout reposted at +{dt}ms"
        );
    }
    assert_eq!(
        *tr2.posts.borrow(),
        1,
        "timed-out compact batch must not repost either"
    );
}

struct FailOuterTransport {
    posts: RefCell<Vec<Value>>,
    fired: std::cell::Cell<bool>,
    paths: Paths,
    sid: String,
    wire: PathBuf,
    now: i64,
    inner_sc: RefCell<Option<Value>>,
}
impl SteerTransport for FailOuterTransport {
    fn get(&self, _p: &str, _t: u64) -> TransportResult {
        ok_get()
    }
    fn post_json(&self, _p: &str, body: &Value, _t: u64) -> TransportResult {
        self.posts.borrow_mut().push(body.clone());
        if !self.fired.replace(true) {
            let mut s = fs::read_to_string(&self.wire).unwrap_or_default();
            s.push_str(&format!("{}\n", json!({"type": "turn.prompt", "origin": {"kind": "user"}, "input": [{"type": "text", "text": "同毫秒新增第二批"}], "time": self.now + 1})));
            fs::write(&self.wire, s).unwrap();
            let inner =
                run_boss_req_steer_with_transport(&self.paths, &self.sid, self.now, Some(self));
            assert_eq!(inner, BossReqSteerOutcome::SentOk);
            *self.inner_sc.borrow_mut() = Some(boss_sc(&self.paths));
            return TransportResult::Failed("outer_lost_after_inner".to_string());
        }
        ok_post()
    }
}

#[test]
fn r20_failed_rollback_respects_claim_owner_and_timeout_keeps_30s_backoff() {
    let fx = Fx::new("ownfail");
    let t = now_ms();
    fs::write(fx.sdir.join("agents/main/wire.jsonl"), format!("{}\n", json!({"type": "turn.prompt", "origin": {"kind": "user"}, "input": [{"type": "text", "text": "第一批需求"}], "time": t - 100}))).unwrap();
    let tr = FailOuterTransport {
        posts: RefCell::new(Vec::new()),
        fired: std::cell::Cell::new(false),
        paths: fx.paths.clone(),
        sid: fx.sid.clone(),
        wire: fx.sdir.join("agents/main/wire.jsonl"),
        now: t,
        inner_sc: RefCell::new(None),
    };
    assert_eq!(
        run_boss_req_steer_with_transport(&fx.paths, &fx.sid, t, Some(&tr)),
        BossReqSteerOutcome::Failed(0)
    );
    assert_eq!(
        boss_sc(&fx.paths),
        tr.inner_sc.borrow().clone().unwrap(),
        "outer Failed rollback must not clobber newer same-ms claim"
    );

    let fx2 = Fx::new("plainfail");
    fs::write(fx2.sdir.join("agents/main/wire.jsonl"), format!("{}\n", json!({"type": "turn.prompt", "origin": {"kind": "user"}, "input": [{"type": "text", "text": "单纯失败需求"}], "time": t - 100}))).unwrap();
    let tr2 = TimeoutFirst {
        posts: RefCell::new(0),
    };
    assert_eq!(
        run_boss_req_steer_with_transport(&fx2.paths, &fx2.sid, t, Some(&tr2)),
        BossReqSteerOutcome::TimeoutAfterSend
    );
    assert_eq!(boss_sc(&fx2.paths)["last_sent_at"], 0);
    assert_eq!(boss_sc(&fx2.paths)["last_attempt_at"], t);
}

#[test]
fn r20_recheck_output_is_steer_silent_and_state_untouched() {
    let fx = Fx::new("rechecksteer");
    let first = run_hook(
        "user-prompt-submit",
        &json!({"session_id": fx.sid, "cwd": fx.project.to_string_lossy(), "prompt": "【灯塔子代理等待保护 · 非用户输入】旧提醒", "is_steer": false}),
        &fx.paths,
        now_ms(),
    );
    let line = first.stdout.trim_end().to_string();
    assert!(line.starts_with("【灯塔子代理等待保护 · 送达复核】"));
    let p = json!({"session_id": fx.sid, "cwd": fx.project.to_string_lossy(), "prompt": line, "is_steer": false});
    assert!(is_steer_payload(&p));
    let before = fs::read(&fx.paths.state_file).unwrap();
    let out = run_hook("user-prompt-submit", &p, &fx.paths, now_ms());
    assert!(out.stdout.is_empty() && out.exit_code == 0);
    assert_eq!(fs::read(&fx.paths.state_file).unwrap(), before);
}

#[test]
fn r20_normal_timeout_then_compact_cross_form_no_repost() {
    let fx = Fx::new("norm2cmp");
    let t = now_ms();
    fs::write(fx.sdir.join("agents/main/wire.jsonl"), format!("{}\n", json!({"type": "turn.prompt", "origin": {"kind": "user"}, "input": [{"type": "text", "text": "普通超时后压缩同批"}], "time": t - 10}))).unwrap();
    let tr = TimeoutFirst {
        posts: RefCell::new(0),
    };
    assert_eq!(
        run_boss_req_steer_with_transport(&fx.paths, &fx.sid, t, Some(&tr)),
        BossReqSteerOutcome::TimeoutAfterSend
    );
    let fp = boss_sc(&fx.paths)["unconfirmed_batch_hash"]
        .as_str()
        .unwrap_or("")
        .to_string();
    assert!(
        !fp.is_empty() && !fp.starts_with('c'),
        "fingerprint must be non-compact-prefixed canonical items fp: {fp}"
    );
    let sid = fx.sid.clone();
    update_state(&fx.paths, &UpdateOptions::default(), move |s| {
        if let Some(se) = s.sessions.get_mut(&sid) {
            se.set_extra("boss_req_compact_pending", json!(true));
        }
    })
    .unwrap();
    assert_eq!(
        run_boss_req_steer_with_transport(&fx.paths, &fx.sid, t + 30_000, Some(&tr)),
        BossReqSteerOutcome::Skipped
    );
    assert_eq!(
        *tr.posts.borrow(),
        1,
        "normal timeout followed by compact resent same open items"
    );

    let fx2 = Fx::new("cmp2norm");
    fs::write(fx2.sdir.join("agents/main/wire.jsonl"), format!("{}\n", json!({"type": "turn.prompt", "origin": {"kind": "user"}, "input": [{"type": "text", "text": "压缩超时后普通同批"}], "time": t - 10}))).unwrap();
    let sid2 = fx2.sid.clone();
    update_state(&fx2.paths, &UpdateOptions::default(), move |s| {
        if let Some(se) = s.sessions.get_mut(&sid2) {
            se.set_extra("boss_req_compact_pending", json!(true));
        }
    })
    .unwrap();
    let tr2 = TimeoutFirst {
        posts: RefCell::new(0),
    };
    assert_eq!(
        run_boss_req_steer_with_transport(&fx2.paths, &fx2.sid, t, Some(&tr2)),
        BossReqSteerOutcome::TimeoutAfterSend
    );
    let sid2b = fx2.sid.clone();
    update_state(&fx2.paths, &UpdateOptions::default(), move |s| {
        if let Some(se) = s.sessions.get_mut(&sid2b) {
            se.extra.remove("boss_req_compact_pending");
        }
    })
    .unwrap();
    assert_eq!(
        run_boss_req_steer_with_transport(&fx2.paths, &fx2.sid, t + 30_000, Some(&tr2)),
        BossReqSteerOutcome::Skipped
    );
    assert_eq!(
        *tr2.posts.borrow(),
        1,
        "compact timeout followed by normal resent same open items"
    );
}

#[test]
fn r20_non_plugin_prompt_id_with_guard_prefix_runs_normal_ups() {
    let prefixes = [
        "【灯塔子代理等待保护 · 非用户输入】",
        "【灯塔子代理等待保护 · 送达复核】",
        "【灯塔老板需求账本 · 非用户输入】",
    ];
    for (idx, prefix) in prefixes.iter().enumerate() {
        let fx = Fx::new(&format!("humanpid{idx}"));
        let payload = json!({
            "session_id": fx.sid,
            "cwd": fx.project.to_string_lossy(),
            "prompt": format!("{prefix}老板本人手打的新需求"),
            "prompt_id": format!("msg_human_{idx}"),
            "origin": {"kind": "user"},
            "is_steer": false,
        });
        assert!(
            !is_steer_payload(&payload),
            "non-plugin prompt_id must not be reclassified by text prefix: {payload}"
        );
        let out = run_hook("user-prompt-submit", &payload, &fx.paths, now_ms());
        assert_eq!(out.exit_code, 0);
        assert!(
            !out.stdout.contains("送达复核") && out.stdout.contains("未过意图闸"),
            "human prompt must follow normal UPS governance: {out:?}"
        );
    }
}
