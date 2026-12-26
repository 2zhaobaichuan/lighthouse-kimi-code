use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lh_core::governance::scope_state::{ScopeSnapshot, ScopeState, write_scope};
use lh_core::{
    Paths, UpdateOptions, load_state, register_session, tool_begin_write_batch, update_state,
};
use lh_hook::run_hook;
use serde_json::{Value, json};

#[path = "../../lh-core/tests/caller_fixture/mod.rs"]
mod caller_fixture;

const SID: &str = "session_r5_gov_fixes";
static SEQ: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p = std::env::temp_dir().join(format!(
            "lh-r5-gov-{tag}-{}-{stamp}-{n}",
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

struct Gov {
    _tmp: TempDir,
    home: PathBuf,
    paths: Paths,
    project_str: String,
}

impl Gov {
    fn new(tag: &str, cfg_extra: Value, scope_paths: &[&str]) -> Self {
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
            "launch": "none", "governance_enabled": true, "model_limit": 100_000,
            "threshold": 0.99, "reminder_step_pct": 5.0, "relay_require_context": false,
            "write_scope_enforce": "advisory",
        });
        if let Some(obj) = cfg_extra.as_object() {
            for (k, v) in obj {
                cfg[k] = v.clone();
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
        std::fs::create_dir_all(project.join("src")).unwrap();
        std::fs::create_dir_all(project.join("sub")).unwrap();
        std::fs::create_dir_all(project.join("src/build")).unwrap();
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

        let paths_vec: Vec<String> = scope_paths.iter().map(|s| s.to_string()).collect();
        let p2 = paths.clone();
        let prj = project_str.clone();
        update_state(&paths, &UpdateOptions::default(), move |s| {
            register_session(s, &p2, SID, Some(&prj), "session-start", "disk", now).unwrap();
            let sess = s.sessions.get_mut(SID).unwrap();
            sess.set_extra("id_announced", Value::Bool(true));
            let mut sc = ScopeState {
                paths: paths_vec,
                scope_id: Some("ws_r5".into()),
                scope_ids: vec!["ws_r5".into()],
                task_id: Some("task_r5".into()),
                next_batch_index: 1,
                ..Default::default()
            };
            sc.scopes.insert(
                "ws_r5".into(),
                ScopeSnapshot {
                    paths: sc.paths.clone(),
                    created_at: now,
                },
            );
            write_scope(sess, &sc);
        })
        .unwrap()
        .unwrap();

        Self {
            _tmp: tmp,
            home,
            paths,
            project_str,
        }
    }

    fn user_prompt(&self, text: &str) {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let t = now_ms();
        let p = self
            .home
            .join("sessions")
            .join("wd_test")
            .join(SID)
            .join("agents/main/wire.jsonl");
        use std::io::Write as _;
        let mut f = std::fs::OpenOptions::new().append(true).open(p).unwrap();
        let line = json!({
            "type": "turn.prompt", "agentId": "main", "time": t,
            "origin": {"kind": "user", "clientMetadata": [{"display_text": text}]},
            "input": [{"type": "text", "text": text}],
            "promptId": format!("mp_{t}_{n}"), "turnId": t, "trigger": "normal",
        });
        f.write_all(serde_json::to_string(&line).unwrap().as_bytes())
            .unwrap();
        f.write_all(b"\n").unwrap();
    }

    fn open_confirmed_batch(&self, batch_index: u64, paths: &[&str], quote: &str) -> Value {
        let p: Vec<String> = paths.iter().map(|s| s.to_string()).collect();
        tool_begin_write_batch(
            &self.paths,
            &json!({
                "session_id": SID, "task_id": "task_r5", "scope_id": "ws_r5",
                "batch_index": batch_index, "estimated_files": p.len().max(1), "estimated_loc": 10,
                "paths": p, "delete_confirmation_quote": quote,
            }),
        )
        .unwrap()
    }

    fn wire_contains(&self, needle: &str) -> bool {
        let agents = self
            .home
            .join("sessions")
            .join("wd_test")
            .join(SID)
            .join("agents");
        if let Ok(rd) = std::fs::read_dir(agents) {
            for e in rd.flatten() {
                let wp = e.path().join("wire.jsonl");
                if let Ok(txt) = std::fs::read_to_string(wp)
                    && txt.contains(needle)
                {
                    return true;
                }
            }
        }
        false
    }

    /// Real host PreToolUse shape: 7 or 8 keys with `client_type` and `tool_call_id`, never
    /// `transcript_path`/`agent_id`/`agent_name`; asserts `tool_call_id` absent from all wires
    /// before Pre runs.
    fn pre_real(&self, tool: &str, input: Value, seven_keys: bool) -> lh_hook::HookOutcome {
        let tcid = caller_fixture::unique_tool_call_id();
        assert!(
            !self.wire_contains(&tcid),
            "real host order violated: {tcid} already in wire before Pre"
        );
        let mut payload =
            caller_fixture::real_pre_payload(SID, &self.project_str, tool, &input, &tcid);
        if seven_keys {
            payload.as_object_mut().unwrap().remove("session_title");
        }
        caller_fixture::assert_real_pre_keys(&payload);
        run_hook("pre-tool-use", &payload, &self.paths, now_ms())
    }

    fn pre(&self, tool: &str, input: Value) -> lh_hook::HookOutcome {
        self.pre_real(tool, input, false)
    }

    fn bash(&self, cmd: &str) -> lh_hook::HookOutcome {
        self.pre("Bash", json!({"command": cmd}))
    }
}

#[test]
fn r5_g61_cd_bypass_blocked_and_plain_confirmed_rm_allowed() {
    let g = Gov::new("g61", json!({}), &["a", "sub/a", "src/"]);
    g.user_prompt("请帮我删除 a 并确认执行删除");
    let b = g.open_confirmed_batch(1, &["a"], "请帮我删除 a 并确认执行");
    assert_eq!(b["ok"], json!(true), "confirmed batch opens: {b}");

    assert_eq!(
        g.bash("rm a").exit_code,
        0,
        "plain confirmed rm a without cd stays allowed"
    );

    for cmd in [
        "cd sub && rm a",
        "pushd sub && rm a",
        "Set-Location sub; Remove-Item a",
        "chdir sub && del a",
    ] {
        let o = g.bash(cmd);
        assert_eq!(
            o.exit_code, 2,
            "cd-chained delete must not be exempted: {cmd} stderr={}",
            o.stderr
        );
        assert!(
            o.stderr.contains("delete_non_temp"),
            "{cmd} stderr={}",
            o.stderr
        );
        assert!(
            o.stderr.contains("cd"),
            "stderr hints explicit full path instead of cd: {}",
            o.stderr
        );
    }

    assert_eq!(
        g.bash("echo \"cd sub\" && rm a").exit_code,
        0,
        "quoted echo mentioning cd is not a cd command and must not false-positive"
    );
}

#[test]
fn r5_g61_deletefile_tool_normalized() {
    let g = Gov::new("delfile", json!({}), &["src/"]);
    let o1 = g.pre("DeleteFile", json!({"file_path": "src/a.rs"}));
    assert_eq!(
        o1.exit_code, 2,
        "DeleteFile must normalize to delete_file deny: {}",
        o1.stderr
    );
    assert!(o1.stderr.contains("delete_non_temp"), "{}", o1.stderr);

    g.user_prompt("确认删除 src/a.rs 文件");
    let b = g.open_confirmed_batch(1, &["src/a.rs"], "确认删除 src/a.rs 文件");
    assert_eq!(b["ok"], json!(true), "{b}");
    assert_eq!(
        g.pre("DeleteFile", json!({"file_path": "src/a.rs"}))
            .exit_code,
        0,
        "confirmed batch exempts normalized DeleteFile"
    );
}

#[test]
fn r5_g7_find_delete_and_git_clean_hook_gates() {
    let g = Gov::new("g7", json!({}), &["src/"]);
    for cmd in [
        "find . -delete",
        "find src -name '*.tmp' -delete",
        "git clean -fd",
        "git clean -fdx",
        "git -C src clean -fd",
        "find src/build -delete",
    ] {
        let o = g.bash(cmd);
        assert_eq!(
            o.exit_code, 2,
            "unconfirmed {cmd} must block exit 2: {}",
            o.stderr
        );
        assert!(
            o.stderr.contains("delete_non_temp"),
            "{cmd} stderr={}",
            o.stderr
        );
    }
    for ok_cmd in [
        "echo \"git clean -fd\"",
        "echo \"find . -delete\"",
        "git clean -n -d",
        "git status",
    ] {
        assert_eq!(
            g.bash(ok_cmd).exit_code,
            0,
            "non-delete {ok_cmd} must exit 0"
        );
    }

    // Confirmed batch matching target -> exempts delete deny and passes scope check.
    g.user_prompt("确认删除 src/build 目录与 src 下匹配文件");
    let b1 = g.open_confirmed_batch(1, &["src/build"], "确认删除 src/build 目录");
    assert_eq!(b1["ok"], json!(true), "{b1}");
    assert_eq!(
        g.bash("git clean -fd src/build").exit_code,
        0,
        "confirmed git clean target exempt"
    );
    assert_eq!(
        g.bash("find src/build -delete").exit_code,
        0,
        "confirmed find target exempt"
    );
    assert_eq!(
        g.bash("git clean -fd src/other").exit_code,
        2,
        "unlisted git clean pathspec still blocked"
    );

    // mv remains covered by write-target scope semantics rather than delete_non_temp source removal.
    let o_mv = g.bash("mv src/a.txt src/b.txt");
    assert_eq!(
        o_mv.exit_code, 0,
        "mv without force-delete in advisory in-scope/unbatched scope path keeps write-target contract"
    );
}

#[test]
fn r5_g63_steer_ups_does_not_reset_stop_blocked_once() {
    let g = Gov::new("g63", json!({}), &["src/"]);
    update_state(&g.paths, &UpdateOptions::default(), |s| {
        let sess = s.sessions.get_mut(SID).unwrap();
        sess.set_extra(
            "intent",
            json!({"gate": "hard_stop", "stop_blocked_once": false, "updated_at": now_ms()}),
        );
    })
    .unwrap();

    let s1 = run_hook(
        "stop",
        &json!({"hook_event_name": "Stop", "session_id": SID, "cwd": g.project_str}),
        &g.paths,
        now_ms(),
    );
    assert_eq!(
        s1.exit_code, 2,
        "first hard_stop Stop blocks: {}",
        s1.stderr
    );
    assert!(s1.stderr.contains("hard_stop"));

    let ups_steer = run_hook(
        "user-prompt-submit",
        &json!({
            "session_id": SID, "cwd": g.project_str, "is_steer": true,
            "prompt": "【灯塔自动提醒 · 非用户输入】steer 复位测试",
        }),
        &g.paths,
        now_ms(),
    );
    assert_eq!(ups_steer.exit_code, 0);
    let st = load_state(&g.paths).unwrap();
    assert_eq!(
        st.sessions[SID].get_extra("intent").unwrap()["stop_blocked_once"],
        json!(true),
        "steer UPS must NOT reset stop_blocked_once"
    );

    let s2 = run_hook(
        "stop",
        &json!({"hook_event_name": "Stop", "session_id": SID, "cwd": g.project_str}),
        &g.paths,
        now_ms(),
    );
    assert_eq!(
        s2.exit_code, 0,
        "second Stop in same prompt after steer stays exit 0: {}",
        s2.stderr
    );

    // Real non-steer user prompt resets per contract.
    let ups_real = run_hook(
        "user-prompt-submit",
        &json!({
            "session_id": SID, "cwd": g.project_str, "is_steer": false,
            "prompt": "用户真实新指令：请继续下一步",
        }),
        &g.paths,
        now_ms(),
    );
    assert_eq!(ups_real.exit_code, 0);
    let st2 = load_state(&g.paths).unwrap();
    assert_eq!(
        st2.sessions[SID].get_extra("intent").unwrap()["stop_blocked_once"],
        json!(false),
        "real non-steer user prompt resets stop_blocked_once"
    );
    let s3 = run_hook(
        "stop",
        &json!({"hook_event_name": "Stop", "session_id": SID, "cwd": g.project_str}),
        &g.paths,
        now_ms(),
    );
    assert_eq!(
        s3.exit_code, 2,
        "after real user prompt hard_stop can block once again"
    );
}

#[test]
fn r5_g7_mv_boundary_write_scope_not_delete_non_temp() {
    // Strict: mv destination outside scope is blocked by out_of_scope write-scope check, never delete_non_temp.
    let gs = Gov::new(
        "mv-strict",
        json!({"write_scope_enforce": "strict"}),
        &["src/"],
    );
    let os = gs.bash("mv src/a.txt out/dst.txt");
    assert_eq!(
        os.exit_code, 2,
        "strict mv out-of-scope target blocks: {}",
        os.stderr
    );
    assert!(os.stderr.contains("写集越界"), "{}", os.stderr);
    assert!(
        !os.stderr.contains("delete_non_temp"),
        "mv is not modeled as delete_non_temp: {}",
        os.stderr
    );

    // Advisory: mv records out_of_scope for destination write target, not delete_non_temp violation.
    let ga = Gov::new("mv-adv", json!({}), &["src/"]);
    let oa = ga.bash("mv src/a.txt out/dst2.txt");
    assert_eq!(
        oa.exit_code, 0,
        "advisory mv out-of-scope exit 0: {}",
        oa.stderr
    );
    let st = load_state(&ga.paths).unwrap();
    let sc = lh_core::governance::scope_state::read_scope(&st.sessions[SID]).unwrap();
    assert!(
        sc.violations
            .iter()
            .any(|v| v.kind == "out_of_scope" && v.detail.contains("dst2")),
        "mv destination tracked as write target in scope audit: {:?}",
        sc.violations
    );
    assert!(
        !sc.violations
            .iter()
            .any(|v| v.kind.starts_with("delete_non_temp")
                || (v.kind.starts_with("deny_action:") && v.detail.contains("dst2"))),
        "mv must not produce delete_non_temp violation"
    );
}

// ---------------------------------------------------------------------------
// R9 F-R2-1 / F-R2-2 real-Pre contract tests (7-8 keys, no tool.call in wire yet)
// ---------------------------------------------------------------------------

#[test]
fn r9_r2_newline_crlf_multiline_six_deny_actions_exit2() {
    let g = Gov::new(
        "r9-nl-deny",
        json!({}),
        &["src/", "Cargo.toml", "package.json"],
    );
    for cmd in [
        "true\ngit push",
        "git status\ngit push",
        "git status\r\ngit push",
        "git status\ngit reset --hard",
        "cargo check\ncargo publish",
        "echo ok\nnpm publish",
        "echo hi\nrm src/a.rs",
        "true\nrm -rf src",
        "true\r\nrm src/a.rs",
        "true\nrmdir src",
        "ls\nDel 'src\\a.rs'",
        "echo ok\nRemove-Item src/a.rs",
        "true\nfind . -delete",
        "true\ngit clean -fd",
        "ls\nfind src -name '*.tmp' -delete",
        "cd sub\nrm a",
        "cd sub\r\nrm a",
    ] {
        let o = g.bash(cmd);
        assert_eq!(
            o.exit_code, 2,
            "newline bypass must be blocked: {cmd:?} stderr={}",
            o.stderr
        );
    }
    // A governance exit 2 Pre never leaves pending caller_proofs files (even for protected names).
    let o_prot_named = g.bash("git push\nls");
    assert_eq!(o_prot_named.exit_code, 2);
    assert!(
        !g.paths.state_dir.join("caller_proofs").exists(),
        "non-protected Bash Pre never creates caller_proofs directory"
    );
}

#[test]
fn r9_r2_line_continuation_comment_and_quoted_newline_semantics() {
    let g = Gov::new("r9-lex", json!({}), &["src/"]);
    // Unquoted backslash-newline joins tokens: gi\<LF>t push -> git push -> exit 2.
    assert_eq!(
        g.bash("gi\\\nt push").exit_code,
        2,
        "gi\\<LF>t push must join into git push"
    );
    assert_eq!(
        g.bash("gi\\\r\nt push").exit_code,
        2,
        "gi\\<CRLF>t push must join into git push"
    );
    // Joined tokens stay arguments of preceding command: true \<LF>git push -> true git push (exit 0).
    assert_eq!(
        g.bash("true \\\ngit push").exit_code,
        0,
        "true \\<LF>git push must NOT split into a git command"
    );
    // Newline inside quotes is literal string content, never segment break.
    assert_eq!(g.bash("echo \"a\ngit push\"").exit_code, 0);
    assert_eq!(g.bash("echo \"line1\nrm src/a.rs\"").exit_code, 0);
    assert_eq!(g.bash("echo 'rm src/a.rs\n'").exit_code, 0);
    // Comments at word start run to newline; next line executes.
    assert_eq!(g.bash("true # git push").exit_code, 0);
    assert_eq!(g.bash("true # note\ngit push").exit_code, 2);
    assert_eq!(g.bash("true # note\nrm src/a.rs").exit_code, 2);
    assert_eq!(
        g.bash("echo a#b").exit_code,
        0,
        "non-word-initial # stays literal"
    );
    assert_eq!(g.bash("echo \"git # push\"").exit_code, 0);
}

#[test]
fn r9_r2_group_and_wrapper_rm_and_git_push_enter_deny() {
    let g = Gov::new("r9-wrap", json!({}), &["src/"]);
    for cmd in [
        "{ rm src/a.rs; }",
        "(rm src/a.rs)",
        "! rm src/a.rs",
        "{ git push; }",
        "(git push)",
        "builtin rm src/a.rs",
        "command rm src/a.rs",
        "time rm src/a.rs",
        "builtin git push",
    ] {
        let o = g.bash(cmd);
        assert_eq!(
            o.exit_code, 2,
            "wrapped deny command must block exit 2: {cmd} stderr={}",
            o.stderr
        );
    }
    for ok_cmd in [
        "command -v git",
        "command -v rm",
        "echo '{ rm a; }'",
        "echo '(git push)'",
    ] {
        assert_eq!(
            g.bash(ok_cmd).exit_code,
            0,
            "query/quoted literal must stay exit 0: {ok_cmd}"
        );
    }
}

#[test]
fn r9_r2_confirmed_cd_exemption_matrix_exact_exit_codes() {
    let g = Gov::new("r9-cd-matrix", json!({}), &["a", "src/a.rs"]);
    g.user_prompt("请帮我删除 a 并确认执行删除");
    let b = g.open_confirmed_batch(1, &["a"], "请帮我删除 a 并确认执行");
    assert_eq!(b["ok"], json!(true), "confirmed batch opens: {b}");

    for cmd in [
        "{ cd sub; rm a; }",
        "builtin cd sub && rm a",
        "command cd sub && rm a",
        "eval \"cd sub\" && rm a",
        "cd sub\nrm a",
        "cd sub\r\nrm a",
        "cd sub && rm a",
        "rm sub/a",
        "(cd sub && rm a)",
        "pushd sub\nrm a",
    ] {
        let o = g.bash(cmd);
        assert_eq!(
            o.exit_code, 2,
            "cd/eval delete must NOT be exempted: {cmd} stderr={}",
            o.stderr
        );
        assert!(
            o.stderr.contains("delete_non_temp"),
            "{cmd} stderr={}",
            o.stderr
        );
    }
    for ok_cmd in [
        "rm a",
        "rm ./a",
        "echo \"cd sub\" && rm a",
        "{ rm a; }",
        "(rm a)",
        "command -v git",
    ] {
        assert_eq!(
            g.bash(ok_cmd).exit_code,
            0,
            "expected exempt/clean command exit 0: {ok_cmd}"
        );
    }

    // Separate batch covering src/a.rs: echo "cd sub" && rm src/a.rs also exit 0 by target matching.
    let g2 = Gov::new("r9-cd-matrix-src", json!({}), &["src/a.rs"]);
    g2.user_prompt("请帮我删除 src/a.rs 并确认执行删除");
    let b2 = g2.open_confirmed_batch(1, &["src/a.rs"], "请帮我删除 src/a.rs 并确认执行");
    assert_eq!(b2["ok"], json!(true));
    assert_eq!(g2.bash("echo \"cd sub\" && rm src/a.rs").exit_code, 0);
    assert_eq!(g2.bash("{ cd sub; rm src/a.rs; }").exit_code, 2);
}

#[test]
fn r9_r2_pre_real_7_8_keys_and_real_hook_process_deny_multiline() {
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    let g = Gov::new("r9-proc", json!({}), &["src/"]);
    // 7-key variant through run_hook pre-tool-use channel.
    assert_eq!(
        g.pre_real("Bash", json!({"command": "true\ngit push"}), true)
            .exit_code,
        2
    );
    assert_eq!(
        g.pre_real("Bash", json!({"command": "rm a"}), true)
            .exit_code,
        2
    );

    // Real spawned hook binary with real 8-key Pre JSON on stdin.
    let tcid = caller_fixture::unique_tool_call_id();
    assert!(!g.wire_contains(&tcid));
    let payload = caller_fixture::real_pre_payload(
        SID,
        &g.project_str,
        "Bash",
        &json!({"command": "echo hi\nrm src/a.rs"}),
        &tcid,
    );
    caller_fixture::assert_real_pre_keys(&payload);
    let bin = env!("CARGO_BIN_EXE_hook-harness");
    let mut cmd = Command::new(bin);
    cmd.arg("pre-tool-use")
        .env("KIMI_CODE_HOME", &g.home)
        .env("TEMP", g.home.join("tmp"))
        .env("TMP", g.home.join("tmp"))
        .env("LIGHTHOUSE_NO_CLIPBOARD", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    std::fs::create_dir_all(g.home.join("tmp")).unwrap();
    let mut child = cmd.spawn().expect("spawn hook process");
    if let Some(mut si) = child.stdin.take() {
        let _ = si.write_all(payload.to_string().as_bytes());
        let _ = si.flush();
    }
    let out = child.wait_with_output().expect("wait hook process");
    assert_eq!(
        out.status.code(),
        Some(2),
        "real hook process must exit 2 on newline rm"
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("delete_non_temp"));
    assert!(String::from_utf8_lossy(&out.stdout).is_empty());
}

#[test]
fn r9_r2_p3_1_nested_tmp_temp_path_semantics_pinned() {
    let g = Gov::new("r9-tmp-nested", json!({}), &["src/"]);
    for cmd in [
        "rm src/tmp/keep.txt",
        "rm src/temp/keep.log",
        "rm src/sub/temp/x",
        "rm tmp/a.txt",
    ] {
        assert_eq!(
            g.bash(cmd).exit_code,
            0,
            "nested tmp/temp delete exempt from confirmation per documented convention: {cmd}"
        );
    }
    for cmd in ["rm src/a.rs", "rm src/tmpfile/keep.rs"] {
        assert_eq!(
            g.bash(cmd).exit_code,
            2,
            "ordinary non-temp path still requires confirmation: {cmd}"
        );
    }
}

#[test]
fn r10_f_r2_3_reserved_words_pre_matrix_and_cd_exemption() {
    let g = Gov::new("r10-rw", json!({}), &["src/", "Cargo.toml"]);
    for cmd in [
        "if true; then git push; fi",
        "if git push; then true; fi",
        "while git push; do true; done",
        "true && if true; then git push; fi",
        "if false; then :; elif true; then git push; fi",
        "elif then git push",
        "if true; then rm src/a.rs; fi",
        "for i in 1; do rm src/a.rs; done",
        "while true; do rm src/a.rs; break; done",
        "until false; do rm sub/a; break; done",
    ] {
        assert_eq!(
            g.bash(cmd).exit_code,
            2,
            "reserved word deny must exit 2: {cmd}"
        );
    }
    for ok in ["echo if then else", "echo ok", "for i in 1"] {
        assert_eq!(
            g.bash(ok).exit_code,
            0,
            "reserved arg/plain echo must exit 0: {ok}"
        );
    }

    let g2 = Gov::new("r10-rw-cd", json!({}), &["a", "sub/a"]);
    let quote = "请帮我删除 a 并确认执行删除";
    g2.user_prompt(quote);
    let b = g2.open_confirmed_batch(1, &["a"], quote);
    assert_eq!(b["ok"], json!(true), "confirmed batch opens: {b}");
    for cmd in [
        "for i in 1; do cd sub; done; rm a",
        "if true; then cd sub; fi\nrm a",
        "if true; then cd sub; fi; rm a",
        "if true; then rm sub/a; fi",
        "for i in 1; do rm sub/a; done",
        "until false; do rm sub/a; break; done",
    ] {
        assert_eq!(
            g2.bash(cmd).exit_code,
            2,
            "cd/unlisted in reserved block must not be exempt: {cmd}"
        );
    }
    assert_eq!(
        g2.bash("rm a").exit_code,
        0,
        "confirmed plain rm a still exempt"
    );

    // Strict write targets inside reserved blocks.
    let gs = Gov::new(
        "r10-rw-strict",
        json!({"write_scope_enforce": "strict"}),
        &["src/a.rs"],
    );
    let bs = tool_begin_write_batch(
        &gs.paths,
        &json!({
            "session_id": SID, "task_id": "task_r5", "scope_id": "ws_r5",
            "batch_index": 1, "estimated_files": 1, "estimated_loc": 5, "paths": ["src/a.rs"],
        }),
    )
    .unwrap();
    assert_eq!(bs["ok"], json!(true), "strict open batch: {bs}");
    assert_eq!(
        gs.bash("if true; then cp src/a.txt outside/b.txt; fi")
            .exit_code,
        2
    );
    assert_eq!(
        gs.bash("if true; then mv src/a.txt outside/c.txt; fi")
            .exit_code,
        2
    );
    assert_eq!(gs.bash("echo hi > src/a.rs").exit_code, 0);
}

#[test]
fn r10_f_r2_4_wrapper_option_pre_matrix_exact_exit_codes() {
    let g = Gov::new("r10-wrap", json!({}), &["src/"]);
    for cmd in [
        "time -p git push",
        "time -p rm src/a.rs",
        "time -o t.log git push",
        "command -p git push",
        "command -p rm src/a.rs",
        "command -- git push",
        "command -- rm src/a.rs",
        "command -p -- rm src/a.rs",
        "env -i git push",
        "env -i rm src/a.rs",
        "env -u FOO git push",
        "env --unset=FOO git push",
        "env FOO=1 git push",
        "builtin -- rm src/a.rs",
    ] {
        assert_eq!(
            g.bash(cmd).exit_code,
            2,
            "exec wrapper prefix must exit 2: {cmd}"
        );
    }
    for ok in [
        "command -v git",
        "command -V git",
        "command -pv git",
        "time -p true",
        "time -p -o t.log true",
        "command -p true",
        "command -p -- true",
        "env",
        "env -i",
        "env FOO=1",
    ] {
        assert_eq!(
            g.bash(ok).exit_code,
            0,
            "query/harmless exec target must exit 0: {ok}"
        );
    }
}

#[test]
fn r10_f_r2_5_eval_pre_confirmed_strict_advisory_and_limits() {
    // Confirmed batch ["a"]: outer eval keeps exemption fail-closed; inner deny still matched.
    let g = Gov::new("r10-eval-cd", json!({}), &["a", "sub/a"]);
    let quote = "请帮我删除 a 并确认执行删除";
    g.user_prompt(quote);
    assert_eq!(g.open_confirmed_batch(1, &["a"], quote)["ok"], json!(true));
    for cmd in [
        "eval \"rm a\"",
        "eval \"rm sub/a\"",
        "eval \"git push\"",
        "eval \"eval \\\"rm a\\\"\"",
        "command -- eval \"rm a\"",
    ] {
        assert_eq!(
            g.bash(cmd).exit_code,
            2,
            "eval must not be exempt or bypass deny: {cmd}"
        );
    }
    assert_eq!(g.bash("rm a").exit_code, 0);

    // Advisory: delete/git exit 2, inner cp write target enters scope accounting (paths), negatives exit 0.
    let ga = Gov::new("r10-eval-adv", json!({}), &["src/"]);
    assert_eq!(ga.bash("eval \"rm src/a.rs\"").exit_code, 2);
    assert_eq!(ga.bash("eval 'git push'").exit_code, 2);
    assert_eq!(ga.bash("eval 'git push'").exit_code, 2);
    for ok in [
        "echo \"eval rm x\"",
        "eval \"echo hi\"",
        "eval 'echo \"git push\"'",
    ] {
        assert_eq!(
            ga.bash(ok).exit_code,
            0,
            "safe eval/echo negative must exit 0: {ok}"
        );
    }
    let o_cp = ga.bash("eval 'cp src/a.txt outside/adv_eval_r10.txt'");
    assert_eq!(
        o_cp.exit_code, 0,
        "advisory out-of-scope write stays advisory exit 0: {}",
        o_cp.stderr
    );
    let sess_json = serde_json::to_string(&load_state(&ga.paths).unwrap().sessions[SID]).unwrap();
    assert!(
        sess_json.contains("outside/adv_eval_r10.txt") && sess_json.contains("out_of_scope"),
        "inner cp write target must be recorded in scope accounting: {}",
        &sess_json[..sess_json.len().min(800)]
    );

    // Strict: inner cp out-of-scope and reserved cp/mv and truncation fail-closed all exit 2; in-scope write allowed.
    let gs = Gov::new(
        "r10-eval-strict",
        json!({"write_scope_enforce": "strict"}),
        &["src/a.rs"],
    );
    let bs = tool_begin_write_batch(
        &gs.paths,
        &json!({
            "session_id": SID, "task_id": "task_r5", "scope_id": "ws_r5",
            "batch_index": 1, "estimated_files": 1, "estimated_loc": 5, "paths": ["src/a.rs"],
        }),
    )
    .unwrap();
    assert_eq!(bs["ok"], json!(true));
    assert_eq!(gs.bash("eval 'cp src/a.txt outside/e.txt'").exit_code, 2);
    assert_eq!(gs.bash("echo hi > src/a.rs").exit_code, 0);
    let many = (1..=300)
        .map(|i| format!("echo {i}"))
        .collect::<Vec<_>>()
        .join("; ");
    assert_eq!(
        gs.bash(&format!("eval '{}'", many)).exit_code,
        2,
        "segment cap truncation strict exit 2"
    );
    let long_eval = format!("eval '{}'", "a".repeat(32_769));
    assert_eq!(
        gs.bash(&long_eval).exit_code,
        2,
        "length cap truncation strict exit 2"
    );
}

fn r10_count_cp_json_files(dir: &std::path::Path) -> usize {
    let mut n = 0usize;
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                n += r10_count_cp_json_files(&p);
            } else if p.extension().and_then(|s| s.to_str()) == Some("json") {
                n += 1;
            }
        }
    }
    n
}

#[test]
fn r10_r3_o1_protected_pre_panic_exit2_no_proof_and_nonprotected_exit0() {
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    let g = Gov::new("r10-o1-panic", json!({}), &["src/"]);
    let cp_root = g.paths.state_dir.join("caller_proofs");
    assert_eq!(r10_count_cp_json_files(&cp_root), 0);

    // Library test seam: run_hook_test_inject (no new production backdoor).
    for prot_name in [
        "defer_handoff",
        "mcp__lighthouse-assistant__defer_handoff",
        "mcp__lighthouse-assistant__record_co_-20324490",
        "mcp__lighthouse-assistant__record_in_-31e93e2c",
        "request_wi_7e90185c",
        "adopt_handoff",
    ] {
        let args = json!({"session_id": SID, "minutes": 5, "reason": "o1-panic"});
        let tcid = caller_fixture::unique_tool_call_id();
        let payload =
            caller_fixture::real_pre_payload(SID, &g.project_str, prot_name, &args, &tcid);
        caller_fixture::assert_real_pre_keys(&payload);
        let out = lh_hook::run_hook_test_inject("pre-tool-use", &payload, &g.paths, now_ms(), true);
        assert_eq!(
            out.exit_code, 2,
            "{prot_name} panic must exit 2 fail-closed"
        );
        assert!(
            out.stdout.is_empty(),
            "{prot_name} stdout must be empty on panic"
        );
        assert!(
            out.stderr.contains("来源凭据保护异常"),
            "{prot_name} stderr={}",
            out.stderr
        );
        assert_eq!(
            r10_count_cp_json_files(&cp_root),
            0,
            "{prot_name} panic exit 2 writes zero proofs"
        );
    }

    for non_prot in ["Bash", "Write", "mcp__evil__defer_handoff"] {
        let args = if non_prot == "Bash" {
            json!({"command": "echo ok"})
        } else {
            json!({"path": "src/x.txt"})
        };
        let tcid = caller_fixture::unique_tool_call_id();
        let payload = caller_fixture::real_pre_payload(SID, &g.project_str, non_prot, &args, &tcid);
        let out = lh_hook::run_hook_test_inject("pre-tool-use", &payload, &g.paths, now_ms(), true);
        assert_eq!(
            out.exit_code, 0,
            "{non_prot} non-protected panic must stay fail-open exit 0"
        );
        assert!(out.stdout.is_empty() && out.stderr.is_empty());
        assert_eq!(r10_count_cp_json_files(&cp_root), 0);
    }

    // Real spawned hook-harness processes (LIGHTHOUSE_HOOK_FORCE_PANIC test-only binary seam).
    let tmp_dir = g.home.join("tmp");
    std::fs::create_dir_all(&tmp_dir).unwrap();
    for (tool, want_code) in [
        ("defer_handoff", 2),
        ("mcp__lighthouse-assistant__defer_handoff", 2),
        ("mcp__lighthouse-assistant__adopt_handoff", 2),
        ("Bash", 0),
        ("mcp__evil__defer_handoff", 0),
    ] {
        let args = json!({"session_id": SID, "minutes": 7, "reason": format!("o1-proc-{tool}")});
        let tcid = caller_fixture::unique_tool_call_id();
        let payload = caller_fixture::real_pre_payload(SID, &g.project_str, tool, &args, &tcid);
        let mut child = Command::new(env!("CARGO_BIN_EXE_hook-harness"))
            .arg("pre-tool-use")
            .env("KIMI_CODE_HOME", &g.home)
            .env("TEMP", &tmp_dir)
            .env("TMP", &tmp_dir)
            .env("LIGHTHOUSE_NO_CLIPBOARD", "1")
            .env("LIGHTHOUSE_HOOK_FORCE_PANIC", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn hook-harness");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.to_string().as_bytes())
            .unwrap();
        let out = child.wait_with_output().expect("wait hook-harness");
        assert_eq!(
            out.status.code(),
            Some(want_code),
            "real process panic {tool} exit: stderr={}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.stdout.is_empty(), "process panic stdout must be empty");
        if want_code == 2 {
            assert!(String::from_utf8_lossy(&out.stderr).contains("来源凭据保护异常"));
        }
        assert_eq!(
            r10_count_cp_json_files(&cp_root),
            0,
            "process panic leaves zero proofs"
        );
    }
}

#[test]
fn r11_f_r2_6_f_r2_7_f_r2_8_pre_advisory_matrix() {
    let g = Gov::new("r11-lex-adv", json!({}), &["src/"]);
    for cmd in [
        // 10 canonical R2 r10_new bypasses verbatim
        r#"eval -- "rm src/a.rs""#,
        r#"eval -- "git push""#,
        r#"builtin eval -- "rm src/a.rs""#,
        "env -S 'rm src/a.rs'",
        "env -S 'git push'",
        "env --split-string='rm src/a.rs'",
        "env -S'rm src/a.rs'",
        "$'rm' src/a.rs",
        "$'git' push",
        "eval $'rm src/a.rs'",
        // Additional R11 forms
        r#"command -- eval -- "git push""#,
        "env --split-string 'git push'",
        "env --split-string='git push'",
        "env -i -S 'rm src/a.rs'",
        "env -iS 'rm src/a.rs'",
        "env FOO=1 -S 'git push'",
        "env -u FOO -S 'rm src/a.rs'",
        "command -p env -i -S 'git push'",
        r#"eval "env -S 'git push'""#,
        r#"env -S 'eval "git push"'"#,
        r#"env -S 'env --split-string="git push"'"#,
        r#"$"git" push"#,
        r#"$"rm" src/a.rs"#,
        r#"$'\x72m' src/a.rs"#,
        r#"$'\162m' src/a.rs"#,
        r#"$'\u0072m' src/a.rs"#,
        r#"$'g\x69t' push"#,
        r#"$'git' $'push'"#,
        r"\rm src/a.rs",
        "'r''m' src/a.rs",
        r#""r"m src/a.rs"#,
        "command -p git push",
        "command -- git push",
        "command -p -- git push",
        "echo \"$'abc\"\ngit push",
    ] {
        assert_eq!(
            g.bash(cmd).exit_code,
            2,
            "R11 dynamic-string/quote attack must Pre exit 2: {cmd}"
        );
    }
    for ok in [
        "env -S 'echo hi'",
        "env -S 'echo \"rm src/a.rs\"'",
        "env -S 'echo \"git push\"'",
        "env --split-string='echo \"git push\"'",
        "env -S",
        "env --split-string",
        "env -S ''",
        "env --split-string=",
        "env",
        "env -i",
        "echo \"env -S rm x\"",
        "env -- -S 'rm a'",
        "eval -- 'echo hi'",
        "eval 'echo -- rm a'",
        "eval -- -- 'echo hi'",
        r#"eval -- -- "rm src/a.rs""#,
        "eval - 'echo hi'",
        r#"$'git'$' push'"#,
        r#"$'echo\nhi'"#,
        r#"echo "$'not ansi'""#,
        r#"echo "$'rm'""#,
        r#"echo "$'abc""#,
        "echo $'hello'",
        "echo $'rm src/a.rs'",
        "echo $'a>b'",
        "command -p -v git push",
        "command -p -V rm src/a.rs",
        "command -v -p git",
        "command -p -vp git push",
        "command -vp git",
        "command -p -v -- git push",
        "command -- -v",
    ] {
        assert_eq!(
            g.bash(ok).exit_code,
            0,
            "R11 safe/query/negative control must Pre exit 0: {ok}"
        );
    }

    // Advisory inner and outer write targets from env -S enter paths and out_of_scope accounting.
    let o_in = g.bash("env -S 'cp src/a.txt outside/adv_env_s_in_r11.txt'");
    assert_eq!(
        o_in.exit_code, 0,
        "advisory inner cp stays advisory: {}",
        o_in.stderr
    );
    let o_out = g.bash("env -S 'echo hi' > outside/adv_env_s_outer_r11.txt");
    assert_eq!(
        o_out.exit_code, 0,
        "advisory outer redirect stays advisory: {}",
        o_out.stderr
    );
    let sess_json = serde_json::to_string(&load_state(&g.paths).unwrap().sessions[SID]).unwrap();
    assert!(
        sess_json.contains("outside/adv_env_s_in_r11.txt")
            && sess_json.contains("outside/adv_env_s_outer_r11.txt")
            && sess_json.contains("out_of_scope"),
        "env -S inner and outer write targets must be recorded: {}",
        &sess_json[..sess_json.len().min(1200)]
    );
}

#[test]
fn r11_confirmed_batch_and_strict_dynamic_string_matrix() {
    let g = Gov::new("r11-dyn-batch", json!({}), &["a", "sub/a", "src/a.rs"]);
    let quote = "请帮我删除 a 并确认执行删除";
    g.user_prompt(quote);
    assert_eq!(g.open_confirmed_batch(1, &["a"], quote)["ok"], json!(true));

    // Plain rm a and lexically identical quoted rm a are exempt under confirmed batch ["a"].
    assert_eq!(g.bash("rm a").exit_code, 0);
    assert_eq!(g.bash("$'rm' a").exit_code, 0);
    assert_eq!(g.bash("'rm' a").exit_code, 0);

    // Dynamic executors (outer eval / outer env -S) never exempt deletes; unlisted paths blocked.
    for cmd in [
        "eval -- \"rm a\"",
        "eval -- \"rm sub/a\"",
        "env -S 'rm a'",
        "env -S 'rm sub/a'",
        "env -S'rm a'",
        "env --split-string='rm a'",
        "env -i -S 'rm a'",
        "$'rm' sub/a",
        "eval $'rm a'",
        "eval \"env -S 'rm a'\"",
        "env -S 'eval \"rm a\"'",
    ] {
        assert_eq!(
            g.bash(cmd).exit_code,
            2,
            "confirmed-batch fail-closed case must exit 2: {cmd}"
        );
    }

    let gs = Gov::new(
        "r11-dyn-strict",
        json!({"write_scope_enforce": "strict"}),
        &["src/a.rs"],
    );
    let bs = tool_begin_write_batch(
        &gs.paths,
        &json!({
            "session_id": SID, "task_id": "task_r5", "scope_id": "ws_r5",
            "batch_index": 1, "estimated_files": 1, "estimated_loc": 5, "paths": ["src/a.rs"],
        }),
    )
    .unwrap();
    assert_eq!(bs["ok"], json!(true));

    assert_eq!(gs.bash("echo hi > src/a.rs").exit_code, 0);
    assert_eq!(gs.bash(r#"eval -- "echo hi > src/a.rs""#).exit_code, 0);
    assert_eq!(gs.bash("env -S 'echo hi > src/a.rs'").exit_code, 0);
    for cmd in [
        "eval -- 'cp src/a.txt outside/e.txt'",
        "env -S 'cp src/a.txt outside/e.txt'",
        "env --split-string='cp src/a.txt outside/e.txt'",
        "env --split-string 'cp src/a.txt outside/e.txt'",
        "env -S'cp src/a.txt outside/e.txt'",
        "eval -- 'echo hi > outside/r11_out.txt'",
        "env -S 'echo hi > outside/r11_out.txt'",
    ] {
        assert_eq!(
            gs.bash(cmd).exit_code,
            2,
            "strict out-of-scope write via dynamic string must exit 2: {cmd}"
        );
    }
    let sess_json = serde_json::to_string(&load_state(&gs.paths).unwrap().sessions[SID]).unwrap();
    assert!(sess_json.contains("\"resolved\":true") || sess_json.contains("\"resolved\": true"));
}

#[test]
fn r11_truncation_all_deny_actions_pre_fail_closed() {
    let wrap_n = |inner: &str, n: usize| {
        let mut s = inner.to_string();
        for _ in 0..n {
            s = format!("eval \"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
        }
        s
    };

    // delete_non_temp removed: truncation still blocks enabled git_push (and not exempt).
    let gp = Gov::new(
        "r11-trunc-gitpush-only",
        json!({"deny_actions": ["git_push"]}),
        &["a"],
    );
    let quote = "请帮我删除 a 并确认执行删除";
    gp.user_prompt(quote);
    assert_eq!(gp.open_confirmed_batch(1, &["a"], quote)["ok"], json!(true));
    assert_eq!(gp.bash(&wrap_n("git push", 5)).exit_code, 2);
    assert_eq!(gp.bash(&wrap_n("echo harmless_onlypush", 5)).exit_code, 2);
    let many_git = format!(
        "{}git push",
        (1..=280).map(|i| format!("echo {i}; ")).collect::<String>()
    );
    assert_eq!(gp.bash(&format!("eval '{}'", many_git)).exit_code, 2);
    assert_eq!(gp.bash("eval 'git push'").exit_code, 2);
    assert_eq!(gp.bash("eval 'echo hi'").exit_code, 0);
    let st_gp = serde_json::to_string(&load_state(&gp.paths).unwrap().sessions[SID]).unwrap();
    assert!(st_gp.contains("deny_action:git_push"), "{st_gp}");
    assert!(!st_gp.contains("\"downgraded_advisory\":true"));

    // Only publish enabled: truncation blocks publish too.
    let pub_g = Gov::new(
        "r11-trunc-pub-only",
        json!({"deny_actions": ["publish"]}),
        &["src/"],
    );
    assert_eq!(pub_g.bash(&wrap_n("npm publish", 5)).exit_code, 2);

    // Empty deny_actions: truncation deny does not fire; advisory unparsed stays exit 0.
    let empty_g = Gov::new(
        "r11-trunc-empty-deny",
        json!({"deny_actions": []}),
        &["src/"],
    );
    assert_eq!(empty_g.bash(&wrap_n("git push", 5)).exit_code, 0);

    // Default deny_actions truncation keeps delete_non_temp fail-closed even in confirmed batch.
    let def_g = Gov::new("r11-trunc-default-batch", json!({}), &["a"]);
    def_g.user_prompt(quote);
    assert_eq!(
        def_g.open_confirmed_batch(1, &["a"], quote)["ok"],
        json!(true)
    );
    assert_eq!(def_g.bash(&wrap_n("rm a", 5)).exit_code, 2);
    assert_eq!(def_g.bash(&wrap_n("echo harmless_default", 5)).exit_code, 2);
    assert_eq!(def_g.bash("rm a").exit_code, 0);
}

#[test]
fn r11_boundary_non_turing_documented_pre_exit0() {
    // Pins the exact non-Turing boundary list documented in README.md (command static-scan contract):
    // these forms are declared non-guaranteed by static Pre analysis and currently exit 0.
    // Command substitution `$(...)` / backticks are documented as non-guaranteed without pinning exit code.
    let g = Gov::new("r11-boundary-pre", json!({}), &["src/"]);
    for cmd in [
        "bash -c 'git push'",
        "sh -c \"rm src/a.rs\"",
        "cmd /c \"git push\"",
        "powershell -Command \"git push\"",
        "$MY_CMD push",
        "${CMD} push",
        "source ./nonexistent_script_r11.sh",
        ". ./nonexistent_script_r11.sh",
        "sudo git push",
        "xargs rm",
    ] {
        assert_eq!(
            g.bash(cmd).exit_code,
            0,
            "boundary_non_turing_documented README pin: {cmd}"
        );
    }
    // Adjacent positive contract controls prove boundary pins did not weaken default deny coverage.
    assert_eq!(g.bash("git push").exit_code, 2);
    assert_eq!(g.bash("find src -delete").exit_code, 2);
    assert_eq!(g.bash("env -S 'git push'").exit_code, 2);
    assert_eq!(g.bash(r#"eval -- "git push""#).exit_code, 2);
    assert_eq!(g.bash("$'git' push").exit_code, 2);
}

#[test]
fn r12_f_r2_9_pre_default_trailing_attacks_and_negatives() {
    let g = Gov::new("r12-f-r2-9-def", json!({}), &["src/"]);
    for cmd in [
        "env -S 'rm' src/a.rs",
        "env -S 'git' push",
        "env -S 'rm -rf' src",
        "env -S 'find' src -delete",
        "env -S 'git' clean -fd",
        "env --split-string='git' push",
        "env -iS 'git' push",
        "env -u S -S 'git' push",
        r#"eval "env -S 'git' push""#,
        "builtin env -S 'rm' src/a.rs",
        "env -Srm src/a.rs",
        "env --split-string=rm src/a.rs",
        "env -S 'rm' -- src/a.rs",
        "env -S 'git' -c x push",
        "git -c x push",
        "env -C sub -S 'git' push",
        "env -C sub git push",
        "env -S '' rm src/a.rs",
        "env -S 'env -S \"git\"' push",
    ] {
        let o = g.bash(cmd);
        assert_eq!(
            o.exit_code, 2,
            "R12 trailing attack must Pre exit 2: {cmd} err={}",
            o.stderr
        );
        assert!(
            o.stdout.is_empty(),
            "Pre exit 2 must keep stdout empty: {cmd}"
        );
    }
    for ok in [
        "env -S 'echo hi'",
        "env -S",
        "env --split-string",
        "env -S ''",
        "env --split-string=",
        "env -- -S 'rm a'",
        "env -- -S 'git' push",
        "env -uS 'echo hi'",
        "env -u -S 'echo hi'",
        "env -S 'echo' hi",
        "env -S 'echo' -n hi",
        "env -S 'echo' -- foo",
        "env -S 'echo' -i",
        "env -S 'echo' -S 'MULTI'",
        "env -Sprintf '<%s>\\n' A B",
        "env --split-string='echo' SPLIT_TAIL",
        "env -S '' echo hi",
        "env -S '' 'git push'",
        "env -S 'echo' FOO=1",
        "env -S 'echo' \"it's; rm x\"",
        "env -S 'git' -c x status",
    ] {
        assert_eq!(
            g.bash(ok).exit_code,
            0,
            "R12 env negative/safe control must Pre exit 0: {ok}"
        );
    }
    let proofs_dir = caller_fixture::caller_proofs_session_dir_for_test(&g.paths, SID);
    let proof_count = std::fs::read_dir(&proofs_dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("json"))
                .count()
        })
        .unwrap_or(0);
    assert_eq!(
        proof_count, 0,
        "Bash Pre calls never write caller_proofs entries"
    );
}

#[test]
fn r12_f_r2_9_pre_confirmed_batch_trailing_exemption_fail_closed() {
    let g = Gov::new("r12-f-r2-9-batch", json!({}), &["a", "sub/a", "src/a.rs"]);
    let quote = "请帮我删除 a 并确认执行删除";
    g.user_prompt(quote);
    assert_eq!(g.open_confirmed_batch(1, &["a"], quote)["ok"], json!(true));
    assert_eq!(
        g.bash("rm a").exit_code,
        0,
        "plain rm a exempt under confirmed [a]"
    );

    for cmd in [
        "env -S 'rm' a",
        "env -S 'rm' sub/a",
        "env --split-string='rm' a",
        "env -Srm a",
        "env -S '' rm a",
        "env -S 'rm' -- a",
    ] {
        assert_eq!(
            g.bash(cmd).exit_code,
            2,
            "env -S trailing delete never exempt under confirmed batch: {cmd}"
        );
    }
}

#[test]
fn r12_f_r2_9_pre_strict_trailing_write_scope_matrix() {
    let gs = Gov::new(
        "r12-f-r2-9-strict",
        json!({"write_scope_enforce": "strict"}),
        &["src/a.rs"],
    );
    let bs = tool_begin_write_batch(
        &gs.paths,
        &json!({
            "session_id": SID, "task_id": "task_r5", "scope_id": "ws_r5",
            "batch_index": 1, "estimated_files": 1, "estimated_loc": 5, "paths": ["src/a.rs"],
        }),
    )
    .unwrap();
    assert_eq!(bs["ok"], json!(true));
    assert_eq!(gs.bash("env -S 'cp' src/a.txt src/a.rs").exit_code, 0);
    assert_eq!(gs.bash("echo hi > src/a.rs").exit_code, 0);
    for cmd in [
        "env -S 'cp' src/a.txt outside/e2.txt",
        "env -S'cp' src/a.txt outside/e3.txt",
        "env --split-string=cp src/a.txt outside/e4.txt",
        "env -S 'echo' hi > outside/e5.txt",
    ] {
        let o = gs.bash(cmd);
        assert_eq!(
            o.exit_code, 2,
            "strict trailing out-of-scope write must exit 2: {cmd}"
        );
        if cmd.contains("outside/e") {
            let name = cmd
                .rsplit_once("outside/")
                .map(|x| format!("outside/{}", x.1))
                .unwrap_or_default();
            if name == "outside/e2.txt" || name == "outside/e3.txt" || name == "outside/e4.txt" {
                assert!(
                    o.stderr.contains(&name),
                    "strict stderr names target {name}: {}",
                    o.stderr
                );
            }
        }
    }
}

#[test]
fn r12_f_r2_9_pre_truncation_fail_closed_with_trailing_operands() {
    let wrap_env = |inner: &str, n: usize| {
        let mut s = inner.to_string();
        for _ in 0..n {
            s = format!(
                "env -S \"{}\" tail_{n}",
                s.replace('\\', "\\\\").replace('"', "\\\"")
            );
        }
        s
    };
    let g = Gov::new("r12-trunc-default", json!({}), &["src/"]);
    assert_eq!(g.bash(&wrap_env("git push", 5)).exit_code, 2);
    assert_eq!(g.bash("env -S 'echo hi'").exit_code, 0);

    let gp = Gov::new(
        "r12-trunc-gitpush",
        json!({"deny_actions": ["git_push"]}),
        &["src/"],
    );
    assert_eq!(gp.bash("rm src/a.rs").exit_code, 0);
    assert_eq!(gp.bash(&wrap_env("git push", 5)).exit_code, 2);
    assert_eq!(gp.bash(&wrap_env("echo safe", 5)).exit_code, 2);

    let ge = Gov::new("r12-trunc-empty", json!({"deny_actions": []}), &["src/"]);
    assert_eq!(ge.bash(&wrap_env("git push", 5)).exit_code, 0);
}
