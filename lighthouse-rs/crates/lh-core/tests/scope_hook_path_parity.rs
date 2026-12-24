mod common;

use std::path::{Path, PathBuf};

use common::TempDir;
use lh_core::governance::scope_state::{
    ScopeState, Violation, current_out_of_scope_paths, current_unbatched_write_paths, read_scope,
    write_scope,
};
use lh_core::governance::{
    hook_post_tool_use_sess, hook_pre_tool_use, hook_user_prompt_governance, project_root_from_cwd,
};
use lh_core::{Paths, Session, State, load_config, load_state, save_state};
use serde_json::{Value, json};

struct Fx {
    tmp: TempDir,
    paths: Paths,
    session_cwd: PathBuf,
    sid: String,
}

impl Fx {
    fn new(tag: &str, enforce: &str) -> Self {
        let tmp = TempDir::new(tag);
        let home = tmp.path().to_path_buf();
        let paths = Paths::new(&home);
        let project = home.join("proj");
        let session_cwd = project.join("sub");
        std::fs::create_dir_all(project.join(".lighthouse")).unwrap();
        std::fs::write(project.join(".lighthouse/enabled"), "").unwrap();
        std::fs::create_dir_all(session_cwd.join("src")).unwrap();
        std::fs::create_dir_all(&paths.state_dir).unwrap();
        std::fs::write(
            &paths.config_file,
            json!({"launch":"none","governance_enabled":true,"write_scope_enforce":enforce})
                .to_string(),
        )
        .unwrap();
        let sid = "session_parity".to_string();
        let session_dir = home.join("sessions").join("wd_test").join(&sid);
        std::fs::create_dir_all(session_dir.join("agents/main")).unwrap();
        let cwd_s = session_cwd.to_string_lossy().to_string();
        std::fs::write(
            session_dir.join("state.json"),
            json!({"id": sid, "cwd": cwd_s, "createdAt": 1, "updatedAt": 1}).to_string(),
        )
        .unwrap();
        let mut state = State::empty();
        let mut sess = Session::default();
        sess.set_extra("cwd", Value::String(cwd_s));
        sess.set_extra("cwd_source", Value::String("disk".into()));
        state.sessions.insert(sid.clone(), sess);
        state.current = Some(sid.clone());
        save_state(&paths, &state).unwrap();
        Fx {
            tmp,
            paths,
            session_cwd,
            sid,
        }
    }

    fn call(&self, name: &str, mut args: Value) -> Value {
        args.as_object_mut()
            .unwrap()
            .entry("session_id")
            .or_insert(json!(self.sid));
        lh_core::tools::dispatch_tool(&self.paths, Some(&Value::String(name.to_string())), &args)
            .expect("dispatch")
    }

    fn root(&self) -> PathBuf {
        project_root_from_cwd(&self.session_cwd.to_string_lossy())
    }

    fn pre_post(&self, payload: &Value, now: i64) {
        let root = self.root();
        let cfg = load_config(&self.paths).unwrap();
        let st = load_state(&self.paths).unwrap();
        let pre =
            hook_pre_tool_use(&self.paths, &st, &self.sid, &root, &cfg, payload, now).unwrap();
        assert!(!pre.block, "pre must not block: {}", pre.stderr);
        let mut st2 = load_state(&self.paths).unwrap();
        let sess = st2.sessions.get_mut(&self.sid).unwrap();
        hook_post_tool_use_sess(
            sess,
            &root,
            Some(&self.session_cwd.to_string_lossy()),
            payload,
            now + 1,
        );
        save_state(&self.paths, &st2).unwrap();
    }

    fn unresolved(&self) -> Vec<Value> {
        let st = load_state(&self.paths).unwrap();
        let sc = read_scope(st.sessions.get(&self.sid).unwrap()).unwrap_or_default();
        sc.violations
            .iter()
            .filter(|v| !v.resolved)
            .map(|v| json!({"kind": v.kind, "detail": v.detail}))
            .collect()
    }

    fn ups_lines(&self) -> Vec<String> {
        let mut st = load_state(&self.paths).unwrap();
        let cfg = load_config(&self.paths).unwrap();
        let sess = st.sessions.get_mut(&self.sid).unwrap();
        let lines = hook_user_prompt_governance(
            sess,
            &cfg,
            &json!({"session_id": self.sid, "prompt": "继续"}),
            lh_core::time_util::now_ms(),
        );
        save_state(&self.paths, &st).unwrap();
        lines
    }

    fn has_pending_reminder(&self) -> bool {
        self.ups_lines()
            .iter()
            .any(|l| l.contains("写集治理待处理"))
    }
}

fn write_payload(sid: &str, cwd: Option<&Path>, rel: &str) -> Value {
    let mut m = serde_json::Map::new();
    m.insert("session_id".into(), json!(sid));
    if let Some(c) = cwd {
        m.insert("cwd".into(), json!(c.to_string_lossy()));
    }
    m.insert("tool_name".into(), json!("Write"));
    m.insert("tool_input".into(), json!({"path": rel}));
    Value::Object(m)
}

#[test]
fn subdir_relative_parity_across_declare_begin_hooks_record() {
    for enforce in ["advisory", "strict"] {
        let fx = Fx::new(&format!("parity-{enforce}"), enforce);
        let decl = fx.call("declare_write_scope", json!({"paths": ["src/"]}));
        assert_eq!(decl["ok"], json!(true), "{decl}");
        assert!(
            decl["paths"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p == "sub/src/"),
            "{decl}"
        );
        let begin = fx.call(
            "begin_write_batch",
            json!({
                "task_id": decl["task_id"], "scope_id": decl["scope_id"], "batch_index": 1,
                "estimated_files": 2, "estimated_loc": 40, "paths": ["src/a.rs"]
            }),
        );
        assert_eq!(begin["ok"], json!(true), "{begin}");
        for (has_cwd, rel) in [(true, "src/a.rs"), (false, "src/b.rs")] {
            let cwd = if has_cwd {
                Some(fx.session_cwd.as_path())
            } else {
                None
            };
            fx.pre_post(
                &write_payload(&fx.sid, cwd, rel),
                lh_core::time_util::now_ms(),
            );
            assert_eq!(
                fx.unresolved(),
                Vec::<Value>::new(),
                "enforce={enforce} has_cwd={has_cwd}"
            );
        }
        let rec = fx.call(
            "record_scope_evidence",
            json!({
                "task_id": decl["task_id"], "batch_id": begin["batch_id"],
                "files_changed": ["src/a.rs"], "loc_changed": 4,
                "tests": [{"path": "sub/src/a.rs", "result": "pass", "command": "assert parity"}]
            }),
        );
        assert_eq!(rec["ok"], json!(true), "{rec}");
        assert!(!fx.has_pending_reminder());
    }
}

#[test]
fn unbatched_relative_write_settles_and_ups_self_clears() {
    let fx = Fx::new("unbatched-rel", "advisory");
    let decl = fx.call("declare_write_scope", json!({"paths": ["src/"]}));
    assert_eq!(decl["ok"], json!(true));
    fx.pre_post(
        &write_payload(&fx.sid, None, "src/late.rs"),
        lh_core::time_util::now_ms(),
    );
    let unb: Vec<Value> = fx
        .unresolved()
        .into_iter()
        .filter(|v| v["kind"] == "unbatched_write")
        .collect();
    assert_eq!(unb.len(), 1, "expected one real unbatched_write: {unb:?}");
    assert!(
        fx.has_pending_reminder(),
        "real debt must trigger UPS reminder"
    );
    std::thread::sleep(std::time::Duration::from_millis(5));
    let begin = fx.call(
        "begin_write_batch",
        json!({
            "task_id": decl["task_id"], "scope_id": decl["scope_id"], "batch_index": 1,
            "estimated_files": 1, "estimated_loc": 10, "paths": ["src/late.rs"]
        }),
    );
    assert_eq!(begin["ok"], json!(true), "{begin}");
    let rec = fx.call(
        "record_scope_evidence",
        json!({
            "task_id": decl["task_id"], "batch_id": begin["batch_id"],
            "files_changed": ["src/late.rs"], "loc_changed": 3,
            "tests": [{"path": "sub/src/late.rs", "result": "pass", "command": "assert settled"}]
        }),
    );
    assert_eq!(rec["ok"], json!(true), "{rec}");
    assert_eq!(fx.unresolved(), Vec::<Value>::new());
    assert!(
        !fx.has_pending_reminder(),
        "UPS reminder must self-clear once settled"
    );
}

#[test]
fn msys_bash_and_legacy_violation_heal_via_official_paths() {
    if !cfg!(windows) {
        return;
    }
    let fx = Fx::new("msys-legacy", "advisory");
    let ext_file = fx.tmp.path().join("outside_ext").join("e.txt");
    std::fs::create_dir_all(ext_file.parent().unwrap()).unwrap();
    let ext_s = ext_file.to_string_lossy().replace('\\', "/");
    let src_abs = fx
        .session_cwd
        .join("src")
        .to_string_lossy()
        .replace('\\', "/");
    let msys_src = format!("/{}{}", src_abs[..1].to_lowercase(), &src_abs[2..]);
    let quote = "老板授权修改外部测试文件";
    let wire_line = format!(
        "{{\"type\":\"turn.prompt\",\"time\":1700000000000,\"origin\":{{\"kind\":\"user\",\"display_text\":{}}},\"input\":[{{\"type\":\"text\",\"text\":{}}}]}}\n",
        json!(quote),
        json!(quote)
    );
    std::fs::write(
        fx.tmp
            .path()
            .join("sessions/wd_test/session_parity/agents/main/wire.jsonl"),
        wire_line,
    )
    .unwrap();
    let decl = fx.call(
        "declare_write_scope",
        json!({"paths": [format!("{msys_src}/"), ext_s], "user_quote": quote}),
    );
    assert_eq!(decl["ok"], json!(true), "{decl}");
    assert!(
        decl["paths"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p == "sub/src/"),
        "{decl}"
    );
    let begin = fx.call(
        "begin_write_batch",
        json!({
            "task_id": decl["task_id"], "scope_id": decl["scope_id"], "batch_index": 1,
            "estimated_files": 2, "estimated_loc": 20, "paths": ["src/b.txt"]
        }),
    );
    assert_eq!(begin["ok"], json!(true));
    let cmd = format!("printf x > {msys_src}/b.txt");
    fx.pre_post(
        &json!({"session_id": fx.sid, "tool_name": "Bash", "tool_input": {"command": cmd}}),
        lh_core::time_util::now_ms(),
    );
    assert_eq!(
        fx.unresolved(),
        Vec::<Value>::new(),
        "MSYS /c/ Bash write must resolve into canonical scope"
    );

    let mut st = load_state(&fx.paths).unwrap();
    let sess = st.sessions.get_mut(&fx.sid).unwrap();
    let mut sc = read_scope(sess).unwrap();
    let in_scope_lag = "sub/src/lag_in_scope.txt".to_string();
    let in_scope_backslash = "sub/src\\lag_backslash.txt".to_string();
    let outside_real = "C:/u/secret.txt".to_string();
    for detail_p in [&in_scope_lag, &in_scope_backslash, &outside_real] {
        sc.violations.push(Violation {
            kind: "out_of_scope".into(),
            detail: format!("写集越界路径：{detail_p}"),
            at: 1,
            batch_id: None,
            resolved: false,
        });
    }
    write_scope(sess, &sc);
    save_state(&fx.paths, &st).unwrap();
    assert_eq!(fx.unresolved().len(), 3);
    assert!(
        fx.has_pending_reminder(),
        "genuinely outside violation must keep UPS reminder visible"
    );
    let st_after = load_state(&fx.paths).unwrap();
    let sc_after = read_scope(st_after.sessions.get(&fx.sid).unwrap()).unwrap();
    for p in [&in_scope_lag, &in_scope_backslash] {
        let v = sc_after
            .violations
            .iter()
            .find(|v| v.detail == format!("写集越界路径：{p}"))
            .unwrap_or_else(|| panic!("missing violation for {p}"));
        assert!(
            v.resolved,
            "in-scope path {p} must converge to resolved:true"
        );
    }
    let outside_v = sc_after
        .violations
        .iter()
        .find(|v| v.detail.contains("secret.txt"))
        .expect("outside violation retained");
    assert!(
        !outside_v.resolved,
        "C:/u/secret.txt must never be washed into U:/ or resolved"
    );
    assert_eq!(
        current_out_of_scope_paths(&sc_after),
        vec![outside_real.clone()],
        "current_out_of_scope_paths must report original outside path verbatim"
    );
}

#[test]
fn real_outside_violations_never_rewritten_or_washed() {
    let mut sc = ScopeState {
        paths: vec!["x/".to_string(), "sub/x/".to_string(), "C:/u2/".to_string()],
        ..ScopeState::default()
    };
    for p in ["D:/d/Proj/x/a.txt", "C:/u/secret.txt"] {
        sc.push_violation(Violation {
            kind: "out_of_scope".into(),
            detail: format!("写集越界路径：{p}"),
            at: 10,
            batch_id: None,
            resolved: false,
        });
    }
    sc.reconcile_violations();
    assert_eq!(sc.violations.len(), 2);
    for v in &sc.violations {
        assert!(
            !v.resolved,
            "real outside violation must stay unresolved: {v:?}"
        );
    }
    assert_eq!(
        current_out_of_scope_paths(&sc),
        vec![
            "C:/u/secret.txt".to_string(),
            "D:/d/Proj/x/a.txt".to_string()
        ]
    );

    let mut msys_sc = ScopeState {
        paths: vec!["/c/Users/X/".to_string()],
        ..ScopeState::default()
    };
    msys_sc.push_violation(Violation {
        kind: "out_of_scope".into(),
        detail: "写集越界路径：C:/Users/X/a.txt".into(),
        at: 10,
        batch_id: None,
        resolved: false,
    });
    msys_sc.reconcile_violations();
    assert_eq!(
        msys_sc.violations[0].resolved,
        cfg!(windows),
        "legacy MSYS scope.paths must match canonical C:/ path on Windows via cmp_key"
    );
}

#[test]
fn current_views_match_reconciled_unresolved_set() {
    let mut sc = ScopeState {
        paths: vec!["src/".to_string()],
        ..ScopeState::default()
    };
    for (kind, detail, resolved) in [
        ("out_of_scope", "写集越界路径：other/b.rs", false),
        ("out_of_scope", "写集越界路径：src/in.rs", false),
        ("out_of_scope", "写集越界路径：other/a.rs", false),
        ("unbatched_write", "未开批写入路径：src/u2.rs", false),
        ("unbatched_write", "未开批写入路径：src/u1.rs", false),
        ("unbatched_write", "未开批写入路径：src/done.rs", true),
    ] {
        sc.push_violation(Violation {
            kind: kind.into(),
            detail: detail.into(),
            at: 5,
            batch_id: None,
            resolved,
        });
    }
    sc.reconcile_violations();
    let expected_oos: std::collections::BTreeSet<String> = sc
        .violations
        .iter()
        .filter(|v| !v.resolved && v.kind == "out_of_scope")
        .filter_map(|v| v.path_in_detail())
        .filter(|p| !lh_intent::check_path_in_scope(&sc.paths, p))
        .map(str::to_string)
        .collect();
    let expected_unb: std::collections::BTreeSet<String> = sc
        .violations
        .iter()
        .filter(|v| !v.resolved && v.kind == "unbatched_write")
        .filter_map(|v| v.path_in_detail())
        .map(str::to_string)
        .collect();
    assert_eq!(
        current_out_of_scope_paths(&sc),
        expected_oos.into_iter().collect::<Vec<_>>()
    );
    assert_eq!(
        current_unbatched_write_paths(&sc),
        expected_unb.into_iter().collect::<Vec<_>>()
    );
}

#[test]
fn hook_dotdot_relative_target_folds_into_scope_and_outside_stays_visible() {
    let fx = Fx::new("hook-dotdot", "advisory");
    let decl = fx.call("declare_write_scope", json!({"paths": ["lib/"]}));
    assert_eq!(decl["ok"], json!(true), "{decl}");
    let begin = fx.call(
        "begin_write_batch",
        json!({
            "task_id": decl["task_id"], "scope_id": decl["scope_id"], "batch_index": 1,
            "estimated_files": 1, "estimated_loc": 10, "paths": ["lib/a.rs"]
        }),
    );
    assert_eq!(begin["ok"], json!(true), "{begin}");
    fx.pre_post(
        &write_payload(&fx.sid, None, "src/../lib/a.rs"),
        lh_core::time_util::now_ms(),
    );
    assert_eq!(
        fx.unresolved(),
        Vec::<Value>::new(),
        "in-scope .. target must fold to sub/lib/a.rs and not raise out_of_scope"
    );
    let st = load_state(&fx.paths).unwrap();
    let sc = read_scope(st.sessions.get(&fx.sid).unwrap()).unwrap();
    let actual = &sc.batches[0].actual_paths;
    assert!(
        actual.iter().any(|p| p == "sub/lib/a.rs"),
        "Post must attribute folded canonical path to batch: {actual:?}"
    );
    drop(st);

    fx.pre_post(
        &write_payload(&fx.sid, None, "../../escape_outside.txt"),
        lh_core::time_util::now_ms(),
    );
    let st2 = load_state(&fx.paths).unwrap();
    let sc2 = read_scope(st2.sessions.get(&fx.sid).unwrap()).unwrap();
    let oos_paths = current_out_of_scope_paths(&sc2);
    assert_eq!(
        oos_paths.len(),
        1,
        "outside escape must be recorded once: {oos_paths:?}"
    );
    let detail_path = &oos_paths[0];
    assert!(
        !detail_path.contains("..") && detail_path.len() > 3,
        "outside escape must be stored as canonical absolute path, not raw .. string: {detail_path}"
    );
    assert!(fx.has_pending_reminder());
}

#[test]
fn empty_and_blank_write_targets_record_nothing_and_never_exempt_delete() {
    for enforce in ["advisory", "strict"] {
        let fx = Fx::new(&format!("empty-path-{enforce}"), enforce);
        let decl = fx.call("declare_write_scope", json!({"paths": ["src/"]}));
        assert_eq!(decl["ok"], json!(true));
        for (i, bad) in ["", "   "].iter().enumerate() {
            fx.pre_post(
                &write_payload(&fx.sid, None, bad),
                lh_core::time_util::now_ms() + (i as i64) * 10,
            );
        }
        let st = load_state(&fx.paths).unwrap();
        let sc = read_scope(st.sessions.get(&fx.sid).unwrap()).unwrap();
        assert!(
            sc.violations.is_empty(),
            "blank write targets must produce zero violations (incl. resolved audit): {:?}",
            sc.violations
        );
        assert!(sc.batches.iter().all(|b| b.actual_paths.is_empty()));
        drop(st);
        assert!(!fx.has_pending_reminder());

        let quote = "老板确认删除指定测试文件";
        let wire_line = format!(
            "{{\"type\":\"turn.prompt\",\"time\":1700000000000,\"origin\":{{\"kind\":\"user\",\"display_text\":{}}},\"input\":[{{\"type\":\"text\",\"text\":{}}}]}}\n",
            json!(quote),
            json!(quote)
        );
        std::fs::write(
            fx.tmp
                .path()
                .join("sessions/wd_test/session_parity/agents/main/wire.jsonl"),
            wire_line,
        )
        .unwrap();
        let decl2 = fx.call(
            "declare_write_scope",
            json!({"paths": ["src/"], "user_quote": quote}),
        );
        assert_eq!(decl2["ok"], json!(true), "{decl2}");
        let begin_del = fx.call(
            "begin_write_batch",
            json!({
                "task_id": decl2["task_id"], "scope_id": decl2["scope_id"], "batch_index": 1,
                "estimated_files": 1, "estimated_loc": 5, "paths": ["src/del_me.txt"],
                "delete_confirmation_quote": quote
            }),
        );
        assert_eq!(begin_del["ok"], json!(true), "{begin_del}");
        let st_del = load_state(&fx.paths).unwrap();
        let sc_del = read_scope(st_del.sessions.get(&fx.sid).unwrap()).unwrap();
        assert!(
            sc_del.batches.iter().any(|b| Some(b.batch_id.as_str())
                == begin_del["batch_id"].as_str()
                && b.delete_confirmed),
            "batch must be delete_confirmed in state: {begin_del}"
        );
        let cfg_del = load_config(&fx.paths).unwrap();
        let root = fx.root();
        let pre_rm = hook_pre_tool_use(
            &fx.paths,
            &st_del,
            &fx.sid,
            &root,
            &cfg_del,
            &json!({"session_id": fx.sid, "tool_name": "Bash", "tool_input": {"command": "rm '   '"}}),
            lh_core::time_util::now_ms(),
        )
        .unwrap();
        assert!(
            pre_rm.block,
            "whitespace-only rm target must NEVER be exempted by an empty rels set (enforce={enforce})"
        );
    }
}

#[test]
fn pre_post_cwd_fallback_parity_when_disk_state_lacks_cwd() {
    let fx = Fx::new("cwd-fallback", "advisory");
    let session_state = fx
        .tmp
        .path()
        .join("sessions/wd_test/session_parity/state.json");
    std::fs::write(
        &session_state,
        json!({"id": fx.sid, "createdAt": 1, "updatedAt": 1}).to_string(),
    )
    .unwrap();

    let decl = fx.call("declare_write_scope", json!({"paths": ["src/"]}));
    assert_eq!(decl["ok"], json!(true), "{decl}");
    assert!(
        decl["paths"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p == "sub/src/"),
        "MCP declare must also resolve relative path via session_cwd_of fallback: {decl}"
    );
    let begin = fx.call(
        "begin_write_batch",
        json!({
            "task_id": decl["task_id"], "scope_id": decl["scope_id"], "batch_index": 1,
            "estimated_files": 1, "estimated_loc": 10, "paths": ["src/rel_cwd.rs"]
        }),
    );
    assert_eq!(begin["ok"], json!(true), "{begin}");

    let payload = write_payload(&fx.sid, None, "src/rel_cwd.rs");
    let root = fx.root();
    let cfg = load_config(&fx.paths).unwrap();
    let st = load_state(&fx.paths).unwrap();
    let pre = hook_pre_tool_use(&fx.paths, &st, &fx.sid, &root, &cfg, &payload, 10_000).unwrap();
    assert!(!pre.block, "pre must not block: {}", pre.stderr);

    let mut st2 = load_state(&fx.paths).unwrap();
    let sess = st2.sessions.get_mut(&fx.sid).unwrap();
    hook_post_tool_use_sess(sess, &root, None, &payload, 10_001);
    save_state(&fx.paths, &st2).unwrap();

    assert_eq!(
        fx.unresolved(),
        Vec::<Value>::new(),
        "Pre (session_cwd_of) and Post (extra.cwd fallback) must agree when payload cwd absent"
    );
    let st3 = load_state(&fx.paths).unwrap();
    let sc3 = read_scope(st3.sessions.get(&fx.sid).unwrap()).unwrap();
    assert!(
        sc3.batches[0]
            .actual_paths
            .iter()
            .any(|p| p == "sub/src/rel_cwd.rs"),
        "Post must record canonical sub/src/rel_cwd.rs: {:?}",
        sc3.batches[0].actual_paths
    );
}
