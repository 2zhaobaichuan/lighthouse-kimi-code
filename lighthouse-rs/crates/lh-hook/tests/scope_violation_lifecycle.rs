use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lh_core::governance::scope_state::{
    ScopeSnapshot, ScopeState, Violation, read_scope, write_scope,
};
use lh_core::governance::{
    tool_begin_write_batch, tool_declare_write_scope, tool_get_governance_state,
    tool_record_scope_evidence,
};
use lh_core::{Paths, UpdateOptions, load_state, update_state};
use lh_hook::{HookOutcome, run_hook};
use serde_json::{Value, json};

const SID: &str = "session_viol_repro";

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

struct TempDir(PathBuf);
static SEED: AtomicU64 = AtomicU64::new(0);
impl TempDir {
    fn new(tag: &str) -> Self {
        let n = SEED.fetch_add(1, Ordering::SeqCst);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p = std::env::temp_dir().join(format!(
            "lh-viol-life-{tag}-{}-{stamp}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct GovHome {
    _tmp: TempDir,
    paths: Paths,
    project_str: String,
}

impl GovHome {
    fn new(tag: &str) -> Self {
        Self::with_enforce(tag, "strict", json!({}))
    }

    fn with_enforce(tag: &str, enforce: &str, mut cfg_extra: Value) -> Self {
        let tmp = TempDir::new(tag);
        let home = tmp.0.clone();
        std::fs::create_dir_all(home.join("lighthouse")).unwrap();
        std::fs::create_dir_all(home.join("sessions").join("wd_test")).unwrap();
        std::fs::write(
            home.join("config.toml"),
            "default_model = \"test/model\"\n\n[models.\"test/model\"]\nmodel = \"test/model\"\nmax_context_size = 100_000\n",
        )
        .unwrap();
        let mut cfg = json!({
            "launch": "none", "governance_enabled": true, "write_scope_enforce": enforce,
            "threshold": 0.99, "reminder_step_pct": 5.0, "model_limit": 100_000,
        });
        if let Some(obj) = cfg_extra.as_object_mut() {
            let base = cfg.as_object_mut().unwrap();
            for (k, v) in obj.iter() {
                base.insert(k.clone(), v.clone());
            }
        }
        let paths = Paths::new(&home);
        std::fs::write(
            &paths.config_file,
            serde_json::to_string_pretty(&cfg).unwrap(),
        )
        .unwrap();

        let project = home.join("project");
        std::fs::create_dir_all(project.join(".lighthouse")).unwrap();
        std::fs::write(project.join(".lighthouse").join("enabled"), "").unwrap();
        std::fs::write(project.join(lh_core::ARCHIVE_FILENAME), "# 测试档案\n").unwrap();
        let project_str = project.to_string_lossy().to_string();
        let now = now_ms();

        let sdir = home.join("sessions").join("wd_test").join(SID);
        std::fs::create_dir_all(sdir.join("agents").join("main")).unwrap();
        std::fs::write(
            sdir.join("state.json"),
            json!({"id":SID,"cwd":project_str,"createdAt":now,"updatedAt":now}).to_string(),
        )
        .unwrap();
        std::fs::write(
            sdir.join("agents").join("main").join("wire.jsonl"),
            format!(
                "{}\n{}\n",
                json!({"type":"llm.request","modelAlias":"test/model","time":now - 100}),
                json!({"type":"token_counting.measured","tokens":1000,"time":now})
            ),
        )
        .unwrap();

        let p2 = paths.clone();
        let prj = project_str.clone();
        update_state(&paths, &UpdateOptions::default(), move |s| {
            lh_core::register_session(s, &p2, SID, Some(&prj), "session-start", "disk", now)
                .unwrap();
            if let Some(sess) = s.sessions.get_mut(SID) {
                sess.set_extra("id_announced", Value::Bool(true));
            }
        })
        .unwrap()
        .unwrap();

        let mut h = Self {
            _tmp: tmp,
            paths,
            project_str,
        };
        h.seed_scope();
        h
    }

    fn seed_scope(&mut self) {
        let now = now_ms();
        update_state(&self.paths, &UpdateOptions::default(), |s| {
            let sess = s.sessions.get_mut(SID).unwrap();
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
        .unwrap();
    }

    fn patch_scope<F: FnOnce(&mut ScopeState)>(&self, f: F) {
        update_state(&self.paths, &UpdateOptions::default(), |s| {
            let sess = s.sessions.get_mut(SID).unwrap();
            let mut sc = read_scope(sess).unwrap_or_default();
            f(&mut sc);
            write_scope(sess, &sc);
        })
        .unwrap();
    }

    fn seed_user_text(&self, text: &str) {
        let wire = self
            .paths
            .home
            .join("sessions")
            .join("wd_test")
            .join(SID)
            .join("agents")
            .join("main")
            .join("wire.jsonl");
        let mut content = std::fs::read_to_string(&wire).unwrap_or_default();
        content.push_str(
            &json!({
                "type": "turn.prompt", "time": now_ms(),
                "origin": {"kind": "user", "display_text": text},
                "input": [{"type": "text", "text": text}],
            })
            .to_string(),
        );
        content.push('\n');
        std::fs::write(&wire, content).unwrap();
    }

    fn scope_json(&self) -> Value {
        load_state(&self.paths)
            .unwrap()
            .sessions
            .get(SID)
            .and_then(|s| s.get_extra("scope"))
            .cloned()
            .unwrap_or(Value::Null)
    }

    fn violations(&self) -> Vec<Value> {
        self.scope_json()["violations"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    fn run(&self, channel: &str, payload: &Value) -> HookOutcome {
        run_hook(channel, payload, &self.paths, now_ms())
    }

    fn write_pre(&self) -> HookOutcome {
        self.write_pre_path("src/a.txt")
    }

    fn write_pre_path(&self, file: &str) -> HookOutcome {
        self.run(
            "pre-tool-use",
            &json!({
                "hook_event_name":"PreToolUse","session_id":SID,"cwd":self.project_str,
                "tool_name":"Write","tool_input":{"file_path":file,"content":"x"},
            }),
        )
    }

    fn bash_pre(&self, cmd: &str) -> HookOutcome {
        self.run(
            "pre-tool-use",
            &json!({
                "hook_event_name":"PreToolUse","session_id":SID,"cwd":self.project_str,
                "tool_name":"Bash","tool_input":{"command":cmd},
            }),
        )
    }

    fn write_post(&self) -> HookOutcome {
        self.run(
            "post-tool-use",
            &json!({
                "hook_event_name":"PostToolUse","session_id":SID,"cwd":self.project_str,
                "tool_name":"Write","tool_input":{"file_path":"src/a.txt","content":"x"},"tool_output":"ok",
            }),
        )
    }

    fn stop(&self) -> HookOutcome {
        self.run(
            "stop",
            &json!({"hook_event_name":"Stop","session_id":SID,"cwd":self.project_str}),
        )
    }

    fn ups(&self) -> HookOutcome {
        self.ups_with("用户继续输入一句话", false)
    }

    fn ups_with(&self, prompt: &str, is_steer: bool) -> HookOutcome {
        self.run(
            "user-prompt-submit",
            &json!({
                "hook_event_name":"UserPromptSubmit","session_id":SID,"cwd":self.project_str,
                "prompt":prompt,"is_steer":is_steer,
            }),
        )
    }

    fn produce_unbatched(&self) -> Vec<Value> {
        let _ = self.write_pre();
        let _ = self.write_post();
        self.violations()
            .into_iter()
            .filter(|v| v["kind"] == "unbatched_write")
            .collect()
    }
}

// ---------------------------------------------------------------- collected viol (original assertions preserved)

#[test]
fn r_viol_01_unbatched_write_resolved_after_compliant_batch_evidence() {
    let h = GovHome::new("viol1");
    let unb_before = h.produce_unbatched();
    assert!(
        !unb_before.is_empty(),
        "pre/post hook must produce unbatched_write violation"
    );

    let b = tool_begin_write_batch(
        &h.paths,
        &json!({
            "session_id": SID, "task_id": "task_seed", "scope_id": "ws_seed",
            "batch_index": 1, "estimated_files": 1, "estimated_loc": 10, "paths": ["src/a.txt"],
        }),
    )
    .unwrap();
    assert_eq!(
        b["ok"],
        json!(true),
        "begin_write_batch covering path must succeed: {b}"
    );
    let bid = b["batch_id"].as_str().unwrap().to_string();

    let _ = h.write_pre();
    let _ = h.write_post();
    let ev = tool_record_scope_evidence(
        &h.paths,
        &json!({
            "session_id": SID, "task_id": "task_seed", "batch_id": bid,
            "files_changed": ["src/a.txt"], "loc_changed": 10,
            "tests": [{"path":"src/a.txt","result":"pass","command":"cargo test"}],
        }),
    )
    .unwrap();
    assert_eq!(ev["ok"], json!(true), "settle must succeed: {ev}");

    let sc_after = h.scope_json();
    let gov_viols = tool_get_governance_state(&h.paths, &json!({"session_id": SID})).unwrap()["scope"]
        ["violations"]
        .clone();
    let unb_after: Vec<&Value> = sc_after["violations"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| v["kind"] == "unbatched_write")
        .collect();
    let resolved_flags: Vec<Value> = unb_after.iter().map(|v| v["resolved"].clone()).collect();
    let gov_unb_resolved: Vec<Value> = gov_viols
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| v["kind"] == "unbatched_write")
        .map(|v| v["resolved"].clone())
        .collect();

    assert!(
        !unb_after.is_empty(),
        "unbatched_write record still present"
    );
    assert!(
        resolved_flags.iter().all(|r| *r == json!(true)),
        "prior unbatched_write covering same path must be resolved=true after compliant batch + evidence settle"
    );
    assert_eq!(gov_unb_resolved.len(), resolved_flags.len());
    assert!(
        !gov_unb_resolved.is_empty() && gov_unb_resolved.iter().all(|r| *r == json!(true)),
        "gov view agrees all unbatched_write entries resolved=true (strict Pre audit + Post entry): {gov_unb_resolved:?}"
    );
    // ScopeState::current_unbatched_write_paths also returns empty.
    let st = load_state(&h.paths).unwrap();
    let sc = read_scope(st.sessions.get(SID).unwrap()).unwrap();
    assert!(lh_core::governance::scope_state::current_unbatched_write_paths(&sc).is_empty());
}

#[test]
fn r_viol_02_strict_stop_does_not_block_when_downgraded_advisory() {
    let h = GovHome::new("viol2");
    let unb = h.produce_unbatched();
    assert!(!unb.is_empty());
    let sc = h.scope_json();
    assert_eq!(
        sc["downgraded_advisory"],
        json!(true),
        "push_violation sets downgraded_advisory=true"
    );
    let unresolved_cnt = sc["violations"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| v["resolved"] == json!(false))
        .count();
    assert!(
        unresolved_cnt > 0,
        "unbatched_write remains unresolved in state"
    );

    let s1 = h.stop();
    assert_ne!(
        s1.exit_code, 2,
        "strict Stop must not exit-2 block once downgraded_advisory=true"
    );
    assert_eq!(s1.exit_code, 0);
    assert!(
        s1.stdout.is_empty() && s1.stderr.is_empty(),
        "non-block Stop has no stdout/stderr"
    );
}

#[test]
fn r_viol_03_strict_stop_not_reblocked_after_ups_when_downgraded() {
    let h = GovHome::new("viol3");
    let _ = h.produce_unbatched();

    let s1 = h.stop();
    let once_after_s1 = h.scope_json()["stop_violation_blocked_once"].clone();
    let s2_same_turn = h.stop();
    let once_after_s2 = h.scope_json()["stop_violation_blocked_once"].clone();

    let ups = h.ups();
    let once_after_ups = h.scope_json()["stop_violation_blocked_once"].clone();

    let s3_next_turn = h.stop();

    assert_eq!(
        s1.exit_code, 0,
        "first Stop with downgraded_advisory=true exits 0"
    );
    assert_eq!(
        s2_same_turn.exit_code, 0,
        "same-turn second Stop also exits 0"
    );
    assert!(s1.stdout.is_empty() && s2_same_turn.stdout.is_empty());
    assert_ne!(
        s3_next_turn.exit_code, 2,
        "same unresolved violation must not re-block Stop after self-downgrade"
    );
    assert_eq!(
        once_after_s1,
        json!(false),
        "downgraded Stop did not consume flag"
    );
    assert_eq!(once_after_s2, json!(false));
    assert_eq!(ups.exit_code, 0);
    assert_eq!(once_after_ups, json!(false));
}

// ---------------------------------------------------------------- expanded lifecycle tests

#[test]
fn strict_non_downgraded_stop_blocks_once_and_converges_after_scope_legalization() {
    let h = GovHome::new("strict-once");
    h.patch_scope(|sc| {
        sc.downgraded_advisory = false;
        sc.stop_violation_blocked_once = false;
        sc.violations.push(Violation {
            kind: "out_of_scope".to_string(),
            detail: "写集越界路径：other/b.rs".to_string(),
            at: now_ms(),
            batch_id: None,
            resolved: false,
        });
        // Non-blocking kinds present alongside (loc_deviation info item + estimate_exceeded state
        // record) must never independently trigger Stop block.
        sc.violations.push(Violation {
            kind: "loc_deviation".to_string(),
            detail: "loc 偏差仅信息记录".to_string(),
            at: now_ms(),
            batch_id: Some("batch_x".into()),
            resolved: false,
        });
        sc.violations.push(Violation {
            kind: "estimate_exceeded".to_string(),
            detail: "估计超量仅信息记录".to_string(),
            at: now_ms(),
            batch_id: Some("batch_x".into()),
            resolved: false,
        });
    });

    let s1 = h.stop();
    assert_eq!(
        s1.exit_code, 2,
        "strict non-downgraded Stop blocks on unresolved blocking violation: {}",
        s1.stderr
    );
    assert!(s1.stdout.is_empty());
    assert!(s1.stderr.contains("declare_write_scope"));
    assert!(s1.stderr.contains("begin_write_batch"));
    assert!(s1.stderr.contains("record_scope_evidence"));
    assert!(!s1.stderr.contains("extend_write_scope"));
    assert!(
        !s1.stderr.contains("estimate_exceeded"),
        "stderr no longer lists estimate_exceeded as Stop blocking kind"
    );
    assert_eq!(h.scope_json()["stop_violation_blocked_once"], json!(true));

    let s2 = h.stop();
    assert_eq!(s2.exit_code, 0, "same turn second Stop not blocked again");
    assert!(s2.stdout.is_empty() && s2.stderr.is_empty());

    // UPS resets per-turn flag but violation is still unresolved -> next Stop would block again if still unresolved.
    let up = h.ups();
    assert_eq!(up.exit_code, 0);
    assert_eq!(h.scope_json()["stop_violation_blocked_once"], json!(false));

    // Legalize other/b.rs into scope.paths via declare_write_scope -> reconcile resolves out_of_scope.
    let decl = tool_declare_write_scope(
        &h.paths,
        &json!({"session_id": SID, "paths": ["src/", "other/b.rs"]}),
    )
    .unwrap();
    assert_eq!(decl["ok"], json!(true), "{decl}");
    let sc = h.scope_json();
    for v in sc["violations"].as_array().unwrap() {
        if v["kind"] == "out_of_scope" {
            assert_eq!(
                v["resolved"],
                json!(true),
                "out_of_scope resolved once path in scope"
            );
        } else if v["kind"] == json!("loc_deviation") {
            assert_eq!(
                v["resolved"],
                json!(true),
                "loc_deviation converges to resolved:true info item on reconcile"
            );
        } else {
            assert_eq!(
                v["resolved"],
                json!(false),
                "estimate_exceeded retains its estimate deviation state (not washed)"
            );
        }
    }
    // Even after another UPS resets flags, Stop is NOT blocked because only non-blocking kinds remain unresolved.
    let _ = h.ups();
    let s_after = h.stop();
    assert_eq!(
        s_after.exit_code, 0,
        "only loc_deviation/estimate_exceeded unresolved -> Stop clean: {}",
        s_after.stderr
    );
    assert!(s_after.stdout.is_empty() && s_after.stderr.is_empty());
}

#[test]
fn restore_enforcement_e2e_requires_real_quote_and_clears_downgrade() {
    let h = GovHome::new("restore-e2e");
    h.patch_scope(|sc| {
        sc.push_violation(Violation {
            kind: "out_of_scope".to_string(),
            detail: "写集越界路径：other/r.rs".to_string(),
            at: now_ms(),
            batch_id: None,
            resolved: false,
        });
        sc.downgraded_advisory = true;
    });

    // Fake quote rejected -> downgraded_advisory stays true and no scope write.
    let fake = tool_declare_write_scope(
        &h.paths,
        &json!({
            "session_id": SID, "paths": ["src/"], "restore_enforcement": true,
            "user_quote": "伪造的恢复严格授权原话",
        }),
    )
    .unwrap();
    assert_eq!(fake["ok"], json!(false));
    assert_eq!(h.scope_json()["downgraded_advisory"], json!(true));

    // Real user quote in wire -> restore_enforcement clears downgraded_advisory=false without opening new task.
    let rq = "用户明确批准恢复 strict 强制写集拦截";
    h.seed_user_text(rq);
    let ok = tool_declare_write_scope(
        &h.paths,
        &json!({
            "session_id": SID, "paths": ["src/"], "restore_enforcement": true, "user_quote": rq,
        }),
    )
    .unwrap();
    assert_eq!(ok["ok"], json!(true), "{ok}");
    assert_eq!(h.scope_json()["downgraded_advisory"], json!(false));
    assert_eq!(
        ok["task_id"],
        json!("task_seed"),
        "restore_enforcement alone reuses current task_id (no new task)"
    );
}

#[test]
fn pre_advisory_silent_and_next_ups_reminder_self_clears() {
    let h = GovHome::with_enforce("adv-silent", "advisory", json!({}));
    let p1 = h.write_pre_path("other/x.rs");
    assert_eq!(p1.exit_code, 0);
    assert!(
        p1.stdout.is_empty() && p1.stderr.is_empty(),
        "Pre non-block stdout/stderr both empty"
    );
    let p2 = h.write_pre_path("src/unbatched.rs");
    assert_eq!(p2.exit_code, 0);
    assert!(p2.stdout.is_empty() && p2.stderr.is_empty());
    let unb = h
        .violations()
        .into_iter()
        .filter(|v| v["kind"] == "unbatched_write")
        .collect::<Vec<_>>();
    assert!(!unb.is_empty());

    // Next real UPS carries pending write-set reminder with counts; steer UPS does not.
    let up_steer = h.ups_with("steer 注入文本", true);
    assert!(!up_steer.stdout.contains("写集治理待处理"));
    let up1 = h.ups();
    assert!(
        up1.stdout.contains("写集治理待处理"),
        "UPS delivers pending scope reminder: {}",
        up1.stdout
    );
    assert!(
        up1.stdout.contains("out_of_scope 1 项") && up1.stdout.contains("unbatched_write 1 项")
    );

    // Resolve out_of_scope via declare including path; resolve unbatched via compliant batch + evidence.
    let decl = tool_declare_write_scope(
        &h.paths,
        &json!({"session_id": SID, "paths": ["src/", "other/x.rs"]}),
    )
    .unwrap();
    assert_eq!(decl["ok"], json!(true));
    let b = tool_begin_write_batch(
        &h.paths,
        &json!({
            "session_id": SID, "task_id": decl["task_id"], "scope_id": decl["scope_id"],
            "batch_index": 1, "estimated_files": 1, "estimated_loc": 5, "paths": ["src/unbatched.rs"],
        }),
    )
    .unwrap();
    assert_eq!(b["ok"], json!(true), "{b}");
    let bid = b["batch_id"].as_str().unwrap();
    let ev = tool_record_scope_evidence(
        &h.paths,
        &json!({
            "session_id": SID, "task_id": decl["task_id"], "batch_id": bid,
            "files_changed": ["src/unbatched.rs"], "loc_changed": 5,
            "tests": [{"path":"src/unbatched.rs","result":"pass","command":"cargo test"}],
        }),
    )
    .unwrap();
    assert_eq!(ev["ok"], json!(true));
    let up2 = h.ups();
    assert!(
        !up2.stdout.contains("写集治理待处理"),
        "UPS reminder self-clears once violations resolved: {}",
        up2.stdout
    );
}

#[test]
fn deny_actions_and_delete_hard_blocks_and_batch_delete_exemption() {
    let h = GovHome::new("deny-hard");
    h.patch_scope(|sc| sc.downgraded_advisory = true);

    // Hard deny NEVER exempted by downgraded_advisory or advisory mode.
    assert_eq!(h.bash_pre("git push origin main").exit_code, 2);
    assert_eq!(h.bash_pre("git status && git push").exit_code, 2);
    assert_eq!(h.bash_pre("git status").exit_code, 0);

    // Non-temp delete without confirmed batch -> exit 2 with C-level guidance; temp delete -> exit 0.
    let rm = h.bash_pre("rm -rf src/a.txt");
    assert_eq!(rm.exit_code, 2);
    assert!(rm.stdout.is_empty());
    for token in [
        "C 级",
        "begin_write_batch",
        "delete_confirmation_quote",
        "delete_non_temp",
    ] {
        assert!(
            rm.stderr.contains(token),
            "delete stderr missing {token}: {}",
            rm.stderr
        );
    }
    assert_eq!(h.bash_pre("rm -rf /tmp/scratch").exit_code, 0);
    assert_eq!(h.bash_pre("rm -rf old.log.tmp").exit_code, 0);

    // All deny_action violations are resolved:true audit events; after clearing downgrade Stop stays 0.
    let scope_v = h.violations();
    let deny_v: Vec<&Value> = scope_v
        .iter()
        .filter(|v| v["kind"].as_str().unwrap_or("").starts_with("deny_action:"))
        .collect();
    assert!(deny_v.len() >= 3);
    assert!(deny_v.iter().all(|v| v["resolved"] == json!(true)));
    h.patch_scope(|sc| sc.downgraded_advisory = false);
    assert_eq!(
        h.stop().exit_code,
        0,
        "deny_action resolved audit events alone never block Stop"
    );

    // Confirmed batch path delete exemption: real user delete quote + paths covering target + purpose enabled.
    let h2 = GovHome::new("del-exempt");
    let q = "用户批准删除本批申报的 src/old.txt 文件";
    h2.seed_user_text(q);
    let b = tool_begin_write_batch(
        &h2.paths,
        &json!({
            "session_id": SID, "task_id": "task_seed", "scope_id": "ws_seed",
            "batch_index": 1, "estimated_files": 1, "estimated_loc": 10, "paths": ["src/old.txt"],
            "purpose": "cleanup", "delete_confirmation_quote": q,
        }),
    )
    .unwrap();
    assert_eq!(b["ok"], json!(true), "{b}");

    // rm on declared delete path in confirmed batch -> exempt exit 0, no deny violation added.
    let ok_rm = h2.bash_pre("rm src/old.txt");
    assert_eq!(
        ok_rm.exit_code, 0,
        "confirmed batch delete must be exempt: {}",
        ok_rm.stderr
    );
    // rm on a path NOT in batch paths -> still exit 2.
    assert_eq!(h2.bash_pre("rm src/not_in_batch.txt").exit_code, 2);
    // delete_file tool on batch path -> exempt; on other path -> blocked.
    let del_tool_ok = h2.run(
        "pre-tool-use",
        &json!({"hook_event_name":"PreToolUse","session_id":SID,"cwd":h2.project_str,
                "tool_name":"delete_file","tool_input":{"path":"src/old.txt"}}),
    );
    assert_eq!(del_tool_ok.exit_code, 0);
    let del_tool_no = h2.run(
        "pre-tool-use",
        &json!({"hook_event_name":"PreToolUse","session_id":SID,"cwd":h2.project_str,
                "tool_name":"delete_file","tool_input":{"path":"src/other.rs"}}),
    );
    assert_eq!(del_tool_no.exit_code, 2);
    let denies_for_delete: Vec<Value> = h2
        .violations()
        .into_iter()
        .filter(|v| v["kind"] == json!("deny_action:delete_non_temp"))
        .collect();
    assert_eq!(
        denies_for_delete.len(),
        2,
        "only the 2 unexempted deletes recorded deny_action:delete_non_temp"
    );

    // Autonomy purpose switch turned off after batch seed disables exemption (pure purpose check inside exemption).
    h2.patch_scope(|sc| {
        if let Some(b0) = sc.batches.first_mut() {
            b0.purpose = "bugfix".to_string();
            b0.delete_confirmed = true;
        }
    });
    // Default autonomy bugfix is true -> still exempt for bugfix purpose.
    assert_eq!(h2.bash_pre("rm src/old.txt").exit_code, 0);
    // Write autonomy.bugfix=false in config -> bugfix purpose exemption disabled -> blocked again.
    let mut cfg: Value =
        serde_json::from_str(&std::fs::read_to_string(&h2.paths.config_file).unwrap()).unwrap();
    cfg["autonomy"] = json!({"bugfix": false});
    std::fs::write(
        &h2.paths.config_file,
        serde_json::to_string_pretty(&cfg).unwrap(),
    )
    .unwrap();
    assert_eq!(
        h2.bash_pre("rm src/old.txt").exit_code,
        2,
        "purpose autonomy switch false disables delete exemption"
    );
}

#[test]
fn bash_write_paths_scope_checks_and_unparsed_strict_block() {
    // Advisory: Bash redirect targets audited into out_of_scope / unbatched_write without blocking or stdout.
    let h = GovHome::with_enforce("bash-adv", "advisory", json!({}));
    let o1 = h.bash_pre("echo x > other/bash_out.txt");
    assert_eq!(o1.exit_code, 0);
    assert!(o1.stdout.is_empty() && o1.stderr.is_empty());
    assert_eq!(h.bash_pre("echo y > src/bash_in.txt").exit_code, 0);
    let sc = h.scope_json();
    let details: Vec<&str> = sc["violations"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v["detail"].as_str())
        .collect();
    assert!(
        details.iter().any(|d| d.contains("other/bash_out.txt")),
        "{details:?}"
    );
    assert!(
        details.iter().any(|d| d.contains("src/bash_in.txt")),
        "{details:?}"
    );

    // Strict: Bash out-of-scope redirect blocks exit 2; unparsed variable redirect blocks exit 2 and logs bash_unparsed_write.
    let hs = GovHome::with_enforce("bash-strict", "strict", json!({}));
    let p1 = hs.bash_pre("echo x > other/strict_bash.txt");
    assert_eq!(
        p1.exit_code, 2,
        "strict Bash out-of-scope write blocks: {}",
        p1.stderr
    );
    assert!(p1.stderr.contains("declare_write_scope") && p1.stdout.is_empty());

    // Restore non-downgraded state for unparsed test (fresh home).
    let hs2 = GovHome::with_enforce("bash-strict-unp", "strict", json!({}));
    let u1 = hs2.bash_pre("echo x > $f");
    assert_eq!(
        u1.exit_code, 2,
        "strict unparsed redirect blocks exit 2: {}",
        u1.stderr
    );
    assert!(u1.stderr.contains("无法静态解析") && u1.stderr.contains("begin_write_batch"));
    assert!(
        hs2.scope_json()["ledger"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == json!("bash_unparsed_write"))
    );
}

mod fix1_regression_tests {
    use super::*;

    fn open_delete_batch(
        h: &GovHome,
        quote: &str,
        paths: Value,
        batch_index: u64,
        scope_id: &str,
        task_id: &str,
    ) -> Value {
        h.seed_user_text(quote);
        tool_begin_write_batch(
            &h.paths,
            &json!({
                "session_id": super::SID, "task_id": task_id, "scope_id": scope_id,
                "batch_index": batch_index, "estimated_files": 1, "estimated_loc": 10,
                "paths": paths, "delete_confirmation_quote": quote,
            }),
        )
        .unwrap()
    }

    #[test]
    fn fix1_p1_3_delete_exempt_combo_and_purpose_gate_hook() {
        let h = GovHome::new("fix1-del-combo");
        let q = "用户明确批准删除 src/foo.txt 这个旧文件";
        let b = open_delete_batch(&h, q, json!(["src/foo.txt"]), 1, "ws_seed", "task_seed");
        assert_eq!(b["ok"], json!(true), "{b}");
        h.patch_scope(|sc| sc.downgraded_advisory = false);

        let mut issues = Vec::new();
        for cmd in [
            "rm src/foo.txt > other/x.txt",
            "rm src/foo.txt && echo evil > other/chained.txt",
            "rm src/foo.txt && echo hi > $TARGET_F",
        ] {
            let pre = h.bash_pre(cmd);
            if pre.exit_code != 2 {
                issues.push(format!(
                    "strict exempt combo bypassed: {cmd} exit={} stderr={}",
                    pre.exit_code, pre.stderr
                ));
            }
        }
        let push_chain = h.bash_pre("rm src/foo.txt && git push");
        if push_chain.exit_code != 2 || !push_chain.stderr.contains("git_push") {
            issues.push(format!(
                "rm + git push must exit 2 on git_push: {push_chain:?}"
            ));
        }
        let pure_rm = h.bash_pre("rm src/foo.txt");
        if pure_rm.exit_code != 0 {
            issues.push(format!("single exempt rm must exit 0: {pure_rm:?}"));
        }
        let exempt_oos_unb = h
            .violations()
            .into_iter()
            .filter(|v| {
                (v["kind"] == json!("out_of_scope") || v["kind"] == json!("unbatched_write"))
                    && v["detail"].as_str().unwrap_or("").contains("src/foo.txt")
            })
            .count();
        if exempt_oos_unb != 0 {
            issues.push(format!(
                "single exempt rm src/foo.txt produced oos/unbatched records: {exempt_oos_unb}"
            ));
        }
        let del_denies = h
            .violations()
            .into_iter()
            .filter(|v| v["kind"] == json!("deny_action:delete_non_temp"))
            .count();
        if del_denies != 0 {
            issues.push(format!(
                "exempt rm recorded deny_action:delete_non_temp: {del_denies}"
            ));
        }

        // open_batch_id cleared while confirmed delete batch still open -> still found via open batches.
        h.patch_scope(|sc| sc.open_batch_id = None);
        let pre_open_ptr_cleared = h.bash_pre("rm src/foo.txt");
        if pre_open_ptr_cleared.exit_code != 0 {
            issues.push(format!(
                "open confirmed batch should exempt even if open_batch_id stale None: exit={}",
                pre_open_ptr_cleared.exit_code
            ));
        }

        let ha = GovHome::with_enforce("fix1-del-adv", "advisory", json!({}));
        let qa = "用户明确批准删除 src/foo.txt 这个旧文件";
        let ba = open_delete_batch(&ha, qa, json!(["src/foo.txt"]), 1, "ws_seed", "task_seed");
        assert_eq!(ba["ok"], json!(true), "{ba}");
        let pa = ha.bash_pre("rm src/foo.txt > other/adv.txt");
        if pa.exit_code != 0 || !pa.stdout.is_empty() || !pa.stderr.is_empty() {
            issues.push(format!(
                "advisory exempt combo Pre must be silent exit 0: {pa:?}"
            ));
        }
        let adv_oos_pre = ha
            .violations()
            .iter()
            .filter(|v| {
                v["kind"] == json!("out_of_scope")
                    && v["resolved"] == json!(false)
                    && v["detail"].as_str().unwrap_or("").contains("other/adv.txt")
            })
            .count();
        if adv_oos_pre != 1 {
            issues.push(format!(
                "advisory Pre must record oos for other/adv.txt before Post, got {adv_oos_pre}"
            ));
        }
        let _ = ha.run(
            "post-tool-use",
            &json!({"hook_event_name":"PostToolUse","session_id":super::SID,"cwd":ha.project_str,
                    "tool_name":"Bash","tool_input":{"command":"rm src/foo.txt > other/adv.txt"},"tool_output":"ok"}),
        );
        let after_sc = ha.scope_json();
        let adv_oos_post = after_sc["violations"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter(|v| {
                        v["kind"] == json!("out_of_scope")
                            && v["detail"].as_str().unwrap_or("").contains("other/adv.txt")
                    })
                    .count()
            })
            .unwrap_or(0);
        let b_act = after_sc["batches"][0]["actual_paths"].clone();
        if adv_oos_post != 1 {
            issues.push(format!(
                "oos count for other/adv.txt after Post expected 1, got {adv_oos_post}"
            ));
        }
        if b_act
            .as_array()
            .map(|a| a.iter().any(|p| p == "other/adv.txt"))
            .unwrap_or(false)
        {
            issues.push(format!(
                "out-of-scope other/adv.txt entered batch actual_paths: {b_act}"
            ));
        }

        // Two open confirmed batches covering different files do NOT combine to exempt cross-batch delete.
        let hm = GovHome::new("fix1-del-multib");
        let q1 = "用户明确批准删除 src/foo.txt 文件";
        let q2 = "用户明确批准删除 src/bar.txt 文件";
        let b1 = open_delete_batch(&hm, q1, json!(["src/foo.txt"]), 1, "ws_seed", "task_seed");
        let _b2 = open_delete_batch(&hm, q2, json!(["src/bar.txt"]), 2, "ws_seed", "task_seed");
        let bid1 = b1["batch_id"].as_str().unwrap_or("").to_string();
        hm.patch_scope(move |sc| {
            sc.open_batch_id = Some(bid1.clone());
        });
        assert_eq!(
            hm.bash_pre("rm src/foo.txt src/bar.txt").exit_code,
            2,
            "no single batch covers both delete targets"
        );

        // Autonomy purpose switch false disables exemption.
        let qc = "用户明确批准删除 src/c.txt 清理文件";
        let hc_on = GovHome::with_enforce(
            "fix1-del-auton",
            "strict",
            json!({"autonomy": {"cleanup": true}}),
        );
        hc_on.seed_user_text(qc);
        let bc_on = tool_begin_write_batch(
            &hc_on.paths,
            &json!({"session_id": super::SID, "task_id": "task_seed", "scope_id": "ws_seed",
                    "batch_index": 1, "estimated_files": 1, "estimated_loc": 10,
                    "paths": ["src/c.txt"], "purpose": "cleanup", "delete_confirmation_quote": qc}),
        )
        .unwrap();
        assert_eq!(bc_on["ok"], json!(true), "{bc_on}");
        std::fs::write(
            &hc_on.paths.config_file,
            json!({"launch":"none","governance_enabled":true,"write_scope_enforce":"strict","autonomy":{"cleanup":false}}).to_string(),
        ).unwrap();
        assert_eq!(
            hc_on.bash_pre("rm src/c.txt").exit_code,
            2,
            "purpose autonomy switch off disables delete exemption"
        );

        assert!(issues.is_empty(), "delete exemption issues: {issues:#?}");
    }

    #[test]
    fn fix1_p2_1_blocked_deny_does_not_downgrade_strict() {
        let h = GovHome::new("fix1-deny-nodown");
        let deny_pre = h.bash_pre("git push origin main");
        let sc_after_deny = h.scope_json();
        let w_after = h.write_pre_path("other/after_deny.rs");
        let sc_after_w = h.scope_json();

        assert_eq!(deny_pre.exit_code, 2);
        assert_eq!(
            sc_after_deny["downgraded_advisory"],
            json!(false),
            "blocked deny_action audit must not set downgraded_advisory"
        );
        assert!(
            sc_after_deny["violations"]
                .as_array()
                .map(|arr| arr
                    .iter()
                    .any(|v| v["kind"] == json!("deny_action:git_push")
                        && v["resolved"] == json!(true)))
                .unwrap_or(false)
        );
        assert_eq!(
            w_after.exit_code, 2,
            "strict out-of-scope Write still exit 2 after blocked deny: {}",
            w_after.stderr
        );
        assert_eq!(
            sc_after_w["downgraded_advisory"],
            json!(false),
            "strict Pre block itself must not self-downgrade"
        );
    }

    #[test]
    fn fix1_p2_1_loc_deviation_resolved_info_not_degrading() {
        let h = GovHome::new("fix1-locdev-info");
        let b = tool_begin_write_batch(
            &h.paths,
            &json!({"session_id": super::SID, "task_id": "task_seed", "scope_id": "ws_seed",
                    "batch_index": 1, "estimated_files": 1, "estimated_loc": 10, "paths": ["src/a.txt"]}),
        ).unwrap();
        assert_eq!(b["ok"], json!(true), "{b}");
        let bid = b["batch_id"].as_str().unwrap_or("").to_string();
        let ev = tool_record_scope_evidence(
            &h.paths,
            &json!({"session_id": super::SID, "task_id": "task_seed", "batch_id": bid,
                    "files_changed": ["src/a.txt"], "loc_changed": 500,
                    "tests": [{"path":"t.rs","result":"pass","command":"cargo test"}]}),
        )
        .unwrap();
        let sc = h.scope_json();
        let gov = tool_get_governance_state(&h.paths, &json!({"session_id": super::SID})).unwrap();
        let locs: Vec<&Value> = sc["violations"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter(|v| v["kind"] == json!("loc_deviation"))
                    .collect()
            })
            .unwrap_or_default();

        assert_eq!(ev["ok"], json!(true), "{ev}");
        assert!(!locs.is_empty(), "loc_deviation info item recorded");
        assert!(
            locs.iter().all(|v| v["resolved"] == json!(true)),
            "state loc_deviation all resolved:true: {locs:?}"
        );
        assert!(
            ev["violations"]
                .as_array()
                .map(|arr| arr.iter().any(|v| v["kind"] == json!("loc_deviation")
                    && v["resolved"] == json!(true)
                    && v["detail"].as_str().map(|s| !s.is_empty()).unwrap_or(false)))
                .unwrap_or(false),
            "returned violations contains resolved loc_deviation with detail: {ev}"
        );
        assert_eq!(
            sc["downgraded_advisory"],
            json!(false),
            "loc_deviation must not downgrade"
        );
        assert_eq!(
            gov["enforcement"],
            json!("strict"),
            "enforcement stays strict"
        );
        assert!(
            sc["ledger"]
                .as_array()
                .map(|arr| arr
                    .iter()
                    .any(|e| e["kind"] == json!("evidence") && e["loc_deviation"] == json!(true)))
                .unwrap_or(false),
            "settle ledger truthfully records loc_deviation:true"
        );
    }

    #[test]
    fn fix1_p2_1_restore_enforcement_unavailable_keeps_degrade() {
        let h = GovHome::with_enforce(
            "fix1-restore-unavail",
            "strict",
            json!({"autonomy": {"vcs_requirement": "never_check"}}),
        );
        let d1 = tool_declare_write_scope(
            &h.paths,
            &json!({"session_id": super::SID, "paths": ["src/"]}),
        )
        .unwrap();
        assert_eq!(d1["ok"], json!(true), "{d1}");
        assert_eq!(d1["vcs_state"], json!("unavailable"));
        let task_id = d1["task_id"].clone();
        assert_eq!(h.scope_json()["downgraded_advisory"], json!(true));

        let rq = "用户明确要求恢复 strict 强制执行";
        h.seed_user_text(rq);
        let r_unavail = tool_declare_write_scope(
            &h.paths,
            &json!({"session_id": super::SID, "paths": ["src/"], "restore_enforcement": true, "user_quote": rq}),
        ).unwrap();
        assert_eq!(r_unavail["ok"], json!(true), "{r_unavail}");
        assert_eq!(
            h.scope_json()["downgraded_advisory"],
            json!(true),
            "unavailable vcs keeps safety downgrade despite restore quote"
        );
        assert_eq!(h.scope_json()["task_id"], task_id);

        std::fs::write(
            &h.paths.config_file,
            json!({"launch":"none","governance_enabled":true,"write_scope_enforce":"strict"})
                .to_string(),
        )
        .unwrap();
        let r_backup = tool_declare_write_scope(
            &h.paths,
            &json!({"session_id": super::SID, "paths": ["src/"], "restore_enforcement": true, "user_quote": rq}),
        ).unwrap();
        assert_eq!(r_backup["ok"], json!(true), "{r_backup}");
        assert_eq!(r_backup["vcs_state"], json!("backup_verified"));
        assert_eq!(
            h.scope_json()["downgraded_advisory"],
            json!(false),
            "recoverable vcs allows restore false"
        );
        assert_eq!(
            h.scope_json()["task_id"],
            task_id,
            "task_id unchanged by restore"
        );
    }

    #[test]
    fn fix1_p2_3_strict_pre_blocked_no_ghost_and_self_serve_recovery() {
        let h = GovHome::new("fix1-no-ghost");
        let mut issues = Vec::new();
        for _round in 0..2 {
            h.patch_scope(|sc| sc.downgraded_advisory = false);
            let w_in = h.write_pre_path("src/never_in.txt");
            if w_in.exit_code != 2
                || !w_in.stderr.contains("begin_write_batch")
                || !w_in.stderr.contains("record_scope_evidence")
                || !w_in.stdout.is_empty()
            {
                issues.push(format!("strict unbatched Pre outcome mismatch: {w_in:?}"));
            }
            h.patch_scope(|sc| sc.downgraded_advisory = false);
            let w_out = h.write_pre_path("other/never_out.txt");
            if w_out.exit_code != 2
                || !w_out.stderr.contains("declare_write_scope")
                || !w_out.stderr.contains("extend_of")
                || w_out.stderr.contains("extend_write_scope")
            {
                issues.push(format!("strict oos Pre outcome mismatch: {w_out:?}"));
            }
            h.patch_scope(|sc| sc.downgraded_advisory = false);
            let u_bash = h.bash_pre("echo hi > $UNPARSED_TARGET");
            if u_bash.exit_code != 2
                || !u_bash.stderr.contains("begin_write_batch")
                || !u_bash.stdout.is_empty()
            {
                issues.push(format!(
                    "strict unparsed Bash Pre outcome mismatch: {u_bash:?}"
                ));
            }
        }
        let sc = h.scope_json();
        let unres = sc["violations"]
            .as_array()
            .map(|arr| arr.iter().filter(|v| v["resolved"] == json!(false)).count())
            .unwrap_or(usize::MAX);
        if unres != 0 {
            issues.push(format!(
                "strict Pre blocked items left unresolved violations: {unres} ({sc})"
            ));
        }
        if sc["downgraded_advisory"] != json!(false) {
            issues.push("strict Pre blocks changed downgraded_advisory".to_string());
        }
        let st_disk = load_state(&h.paths).unwrap();
        if let Some(sc_disk) = read_scope(st_disk.sessions.get(super::SID).unwrap())
            && (!lh_core::governance::scope_state::current_out_of_scope_paths(&sc_disk).is_empty()
                || !lh_core::governance::scope_state::current_unbatched_write_paths(&sc_disk)
                    .is_empty())
        {
            issues.push("l10-gov current_out_of_scope/current_unbatched helpers non-empty after strict Pre blocks".to_string());
        }
        if !sc["ledger"]
            .as_array()
            .map(|arr| {
                arr.iter().any(|e| {
                    e["kind"] == json!("bash_unparsed_write") && e["strict"] == json!(true)
                })
            })
            .unwrap_or(false)
        {
            issues.push("bash_unparsed_write strict ledger missing".to_string());
        }
        if !sc["ledger"]
            .as_array()
            .map(|arr| {
                arr.iter().any(|e| {
                    e["kind"] == json!("pre_tool_use_out_of_scope")
                        && e["strict"] == json!(true)
                        && e["blocked_before_exec"] == json!(true)
                })
            })
            .unwrap_or(false)
        {
            issues.push(
                "pre_tool_use_out_of_scope strict blocked_before_exec ledger missing".to_string(),
            );
        }
        let up = h.ups();
        if up.stdout.contains("写集治理待处理")
            || up.stdout.contains("never_in.txt")
            || up.stdout.contains("never_out.txt")
        {
            issues.push(format!("UPS emitted ghost pending reminder: {}", up.stdout));
        }

        // Self-service recovery via declare/begin without user quote.
        let b1 = tool_begin_write_batch(
            &h.paths,
            &json!({"session_id": super::SID, "task_id": "task_seed", "scope_id": "ws_seed",
                    "batch_index": 1, "estimated_files": 1, "estimated_loc": 10, "paths": ["src/never_in.txt"]}),
        ).unwrap();
        if b1["ok"] != json!(true) {
            issues.push(format!("self-serve begin b1 failed: {b1}"));
        }
        let ok_in = h.write_pre_path("src/never_in.txt");
        if ok_in.exit_code != 0 || !ok_in.stdout.is_empty() || !ok_in.stderr.is_empty() {
            issues.push(format!(
                "after begin, in-scope batched Write Pre must pass clean: {ok_in:?}"
            ));
        }
        let d2 = tool_declare_write_scope(
            &h.paths,
            &json!({"session_id": super::SID, "paths": ["src/", "other/never_out.txt"]}),
        )
        .unwrap();
        if d2["ok"] != json!(true) {
            issues.push(format!("self-serve declare failed: {d2}"));
        } else {
            let next_idx = h.scope_json()["next_batch_index"].as_u64().unwrap_or(2);
            let b2 = tool_begin_write_batch(
                &h.paths,
                &json!({"session_id": super::SID, "task_id": d2["task_id"], "scope_id": d2["scope_id"],
                        "batch_index": next_idx, "estimated_files": 1, "estimated_loc": 10, "paths": ["other/never_out.txt"]}),
            ).unwrap();
            if b2["ok"] != json!(true) {
                issues.push(format!("self-serve begin b2 failed: {b2}"));
            }
            let ok_out = h.write_pre_path("other/never_out.txt");
            if ok_out.exit_code != 0 || !ok_out.stdout.is_empty() || !ok_out.stderr.is_empty() {
                issues.push(format!(
                    "after declare+begin, Write Pre must pass clean: {ok_out:?}"
                ));
            }
        }
        assert!(
            issues.is_empty(),
            "strict Pre no-ghost / self-serve issues: {issues:#?}"
        );
    }

    #[test]
    fn fix1_p2_2_sed_and_quoted_redirect_hook_pre_post() {
        let h = GovHome::new("fix1-sed-hook");
        let mut issues = Vec::new();
        for cmd in [
            "sed -i -e 's/a/b/' other/e1.txt",
            "sed --in-place 's/a/b/' other/e2.txt",
            "sed -i -f s.sed other/e3.txt",
        ] {
            let pre = h.bash_pre(cmd);
            if pre.exit_code != 2 {
                issues.push(format!(
                    "strict Pre sed variant should exit 2: {cmd} -> {pre:?}"
                ));
            }
        }
        let q = h.bash_pre("echo \">\" Cargo.lock");
        if q.exit_code != 0 || !q.stdout.is_empty() || !q.stderr.is_empty() {
            issues.push(format!("echo quoted > Cargo.lock must not block: {q:?}"));
        }

        let b = tool_begin_write_batch(
            &h.paths,
            &json!({"session_id": super::SID, "task_id": "task_seed", "scope_id": "ws_seed",
                    "batch_index": 1, "estimated_files": 1, "estimated_loc": 10, "paths": ["src/sed_in.txt"]}),
        ).unwrap();
        assert_eq!(b["ok"], json!(true), "{b}");
        for cmd in [
            "sed -i -f s.sed src/sed_in.txt",
            "sed -i -e 's/a/b/' src/sed_in.txt",
            "sed --in-place 's/a/b/' src/sed_in.txt",
        ] {
            let _ = h.run(
                "post-tool-use",
                &json!({"hook_event_name":"PostToolUse","session_id":super::SID,"cwd":h.project_str,
                        "tool_name":"Bash","tool_input":{"command":cmd},"tool_output":"ok"}),
            );
        }
        let sc = h.scope_json();
        let act = sc["batches"][0]["actual_paths"].clone();
        if act.as_array().map(|a| a.len()).unwrap_or(0) != 1 {
            issues.push(format!(
                "Post sed variants must only record the single target once: {act}"
            ));
        }
        if !act
            .as_array()
            .map(|a| a.iter().any(|p| p == "src/sed_in.txt"))
            .unwrap_or(false)
            || act
                .as_array()
                .map(|a| a.iter().any(|p| p == "s.sed"))
                .unwrap_or(false)
        {
            issues.push(format!("Post sed actual_paths wrong: {act}"));
        }
        assert!(
            issues.is_empty(),
            "sed/quoted redirect hook issues: {issues:#?}"
        );
    }

    #[test]
    fn fix1_p1_4_blacklist_valued_flags_hook_strict_pre() {
        let h = GovHome::new("fix1-flag-hook");
        let mut blocked_fail = Vec::new();
        for cmd in [
            "npm --registry https://registry.example.com publish",
            "git --git-dir /tmp push",
            "git --work-tree /tmp/w push",
            "npm --prefix ./subpkg publish",
            "cargo --manifest-path sub/Cargo.toml publish",
            "pnpm --filter mypkg publish",
            "npm -C subpkg publish",
            "cargo --manifest-path sub/Cargo.toml add serde",
            "npm --prefix subpkg install lodash",
        ] {
            let o = h.bash_pre(cmd);
            if o.exit_code != 2 || !o.stdout.is_empty() {
                blocked_fail.push(format!("{cmd} -> exit={}", o.exit_code));
            }
        }
        assert!(
            blocked_fail.is_empty(),
            "hook strict Pre missed valued-flag deny commands: {blocked_fail:#?}"
        );
    }

    #[test]
    fn fix1_p2_2_bare_install_flags_hook_not_blocked() {
        let h = GovHome::new("fix1-bare-hook");
        for cmd in [
            "npm install --registry https://registry.example.com",
            "npm install --prefix ./sub",
        ] {
            let o = h.bash_pre(cmd);
            assert_eq!(
                o.exit_code, 0,
                "bare install with valued flag must not be hard denied: {o:?}"
            );
            assert!(o.stdout.is_empty() && o.stderr.is_empty());
        }
    }

    #[test]
    fn fix1_control_hook_strict_baseline() {
        let hd = GovHome::new("fix1-hook-ctl-deny");
        assert_eq!(hd.bash_pre("git push origin main").exit_code, 2);
        let h = GovHome::new("fix1-hook-ctl");
        assert_eq!(h.write_pre_path("src/no_batch.txt").exit_code, 2);
        assert_eq!(h.bash_pre("git status").exit_code, 0);
        assert_eq!(h.bash_pre("cat .env").exit_code, 0);
        assert_eq!(h.bash_pre("ls .env").exit_code, 0);
        assert_eq!(h.bash_pre("echo \"git push\"").exit_code, 0);
    }
}
