mod support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use lh_hook::l15_guard::{L15_REMINDER_MARKER, build_postcompact_verify_text};
use lh_hook::{HookOutcome, run_hook};
use serde_json::{Value, json};
use support::{CONFIG_TOML, TempHome, log_messages, mk_session, write_json, write_text};
const FIXED_NOW: i64 = 1_797_900_000_000;

struct GuardDir {
    path: PathBuf,
}

impl GuardDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path =
            std::env::temp_dir().join(format!("lh-l13-pc-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Drop for GuardDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn make_project(home: &TempHome, name: &str, extra_sentinel: Option<&str>) -> String {
    let project = home.path().join(name);
    std::fs::create_dir_all(project.join(".lighthouse")).unwrap();
    write_text(&project.join(".lighthouse/enabled"), "");
    let mut arc = "# 项目档案\n\n## 所需能力\n- Skill: test-skill\n\n## 用户长期指令\n- 质量优先\n\n## 下一步\n- 继续\n\n## 待拍板\n- 无\n".to_string();
    if let Some(s) = extra_sentinel {
        arc = format!(
            "# 项目档案\n\n## 所需能力\n- 能力哨兵 {s}\n\n## 用户长期指令\n- 独有历史句子片段 {s}\n\n## 下一步\n- 继续 {s}\n\n## 待拍板\n- {s}\n"
        );
    }
    write_text(&project.join(lh_core::ARCHIVE_FILENAME), &arc);
    write_text(
        &project.join(lh_core::HISTORY_LOG_FILENAME),
        &format!(
            "# 历史日志\n- 记录 {}\n",
            extra_sentinel.unwrap_or("普通历史")
        ),
    );
    project.to_string_lossy().to_string()
}

fn seed_clean_session(home: &TempHome, sid: &str, cwd: &str, extra_seed: Option<Value>) {
    write_text(&home.path().join("config.toml"), CONFIG_TOML);
    let d = home.path().join("sessions").join("wd_test").join(sid);
    let main_dir = d.join("agents").join("main");
    std::fs::create_dir_all(&main_dir).unwrap();
    let wire = format!(
        "{{\"type\":\"llm.request\",\"modelAlias\":\"test/model\"}}\n{{\"type\":\"token_counting.measured\",\"tokens\":60000,\"time\":{FIXED_NOW}}}\n"
    );
    write_text(&main_dir.join("wire.jsonl"), &wire);
    write_json(
        &d.join("state.json"),
        &json!({"id": sid, "cwd": cwd, "createdAt": FIXED_NOW, "updatedAt": FIXED_NOW}),
    );
    let mut sess_obj = match extra_seed {
        Some(Value::Object(m)) => m,
        _ => serde_json::Map::new(),
    };
    sess_obj.insert("id".into(), json!(sid));
    sess_obj.insert("status".into(), json!("active"));
    sess_obj.insert("last_seen".into(), json!(FIXED_NOW));
    let mut sessions = serde_json::Map::new();
    sessions.insert(sid.to_string(), Value::Object(sess_obj));
    write_json(
        &home.state_path(),
        &json!({
            "version": 4,
            "current": sid,
            "sessions": Value::Object(sessions),
            "goals": {},
            "handoffs": []
        }),
    );
}

fn project_tree_snapshot(p: &Path) -> BTreeMap<String, (Vec<u8>, String)> {
    let mut out = BTreeMap::new();
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, (Vec<u8>, String)>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let rel = p
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if p.is_dir() {
                out.insert(rel, (Vec::new(), "<DIR>".to_string()));
                walk(base, &p, out);
            } else if p.is_file() {
                let bytes = std::fs::read(&p).unwrap();
                let sha = lh_core::state_v4::sha256_hex(&bytes);
                out.insert(rel, (bytes, sha));
            }
        }
    }
    walk(p, p, &mut out);
    out
}

fn assert_post_compact_silent_ok(out: &HookOutcome) {
    assert_eq!(out.exit_code, 0, "post-compact exit code 0");
    assert_eq!(out.stderr, "", "post-compact stderr empty");
    assert_eq!(
        out.stdout, "",
        "post-compact external stdout is always empty (dead fireAndForget text removed)"
    );
}

/// Content contract of the LIVE post-compact reminder delivered via L15 `/steer`
/// (`build_postcompact_verify_text`), which is the only channel the model can actually see.
fn assert_reminder_content_contract(text: &str) {
    assert!(
        text.starts_with(L15_REMINDER_MARKER),
        "starts with non-user reminder marker"
    );
    assert!(
        text.contains("非用户新指令"),
        "non-user-new-instruction notice present"
    );
    assert!(text.contains("压缩后复核") && text.contains("有损摘要"));
    for token in [
        "trace_wire",
        "trace_artifacts",
        "目标档案",
        "wire",
        "sha",
        "磁盘",
        "核验",
        "只发一次",
        "不是用户新指令",
    ] {
        assert!(
            text.contains(token),
            "live postcompact text missing {token}: {text}"
        );
    }
}

#[test]
fn l13_pc_01_post_compact_default_and_enabled_external_silent_and_live_text() {
    // Live L15 reminder text content contract checked directly (the actual model-facing channel).
    assert_reminder_content_contract(&build_postcompact_verify_text(FIXED_NOW));

    // 1. Config WITHOUT trace_enabled key at all -> post-compact external output silent in all configs.
    let home = TempHome::new("l13-pc01-default");
    let project = make_project(&home, "project_default_pc01", None);
    seed_clean_session(&home, "session_pc01_def", &project, None);
    home.write_config(&json!({"launch": "none"}));

    let payload = json!({
        "session_id": "session_pc01_def",
        "cwd": project,
        "estimatedTokenCount": 5000,
        "estimated_token_count": 5000
    });
    let out = run_hook("post-compact", &payload, &home.paths(), FIXED_NOW);
    assert_post_compact_silent_ok(&out);

    // Core state updates preserved: last_compaction_at/tokens_after/compaction_pending/measure/alerts.
    let st_bytes = std::fs::read(home.state_path()).unwrap();
    let st: Value = serde_json::from_slice(&st_bytes).unwrap();
    assert_eq!(st["version"], json!(4));
    let sess_json = &st["sessions"]["session_pc01_def"];
    assert_eq!(sess_json["last_compaction_at"], json!(FIXED_NOW));
    assert_eq!(sess_json["tokens_after"], json!(5000));
    assert_eq!(sess_json["compaction_pending"], json!(false));
    assert!(
        sess_json.get("measure").is_none_or(Value::is_null),
        "measure cleared by post-compact core"
    );
    assert!(
        sess_json
            .as_object()
            .unwrap()
            .keys()
            .all(|k| !k.contains("trace")),
        "no trace_* keys written into session state"
    );

    // Process-level via hook-harness with explicit KIMI_CODE_HOME (set by support) and LIGHTHOUSE_NO_CLIPBOARD=1.
    let prun = home.run_hook_env(
        "post-compact",
        &payload,
        &[("LIGHTHOUSE_NO_CLIPBOARD", "1")],
    );
    assert_eq!(prun.status, 0);
    assert_eq!(prun.stderr, "");
    assert_eq!(prun.stdout, "");

    // 2. Explicit trace_enabled=true.
    let home2 = TempHome::new("l13-pc01-true");
    let project2 = make_project(&home2, "project_true_pc01", None);
    seed_clean_session(&home2, "session_pc01_true", &project2, None);
    home2.write_config(&json!({"launch": "none", "trace_enabled": true}));
    let out2 = run_hook(
        "post-compact",
        &json!({"session_id": "session_pc01_true", "cwd": project2}),
        &home2.paths(),
        FIXED_NOW,
    );
    assert_post_compact_silent_ok(&out2);

    // 3. Also binary lighthouse-tool hook route check? hook-harness already runs run_process (process-level entry shared with lighthouse-tool).
}

#[test]
fn l13_pc_02_post_compact_off_diff_sentinel_and_project_on_gate() {
    // A. trace_enabled=false -> exact L10 stdout empty.
    let home_off = TempHome::new("l13-pc02-off");
    let pr_off = make_project(&home_off, "project_off", None);
    seed_clean_session(&home_off, "session_pc_off", &pr_off, None);
    home_off.write_config(
        &json!({"launch": "none", "trace_enabled": false, "governance_enabled": false}),
    );
    let p_off = json!({"session_id": "session_pc_off", "cwd": pr_off, "estimatedTokenCount": 5000});
    let out_off = run_hook("post-compact", &p_off, &home_off.paths(), FIXED_NOW);
    assert_eq!(out_off, HookOutcome::ok());
    let prun_off =
        home_off.run_hook_env("post-compact", &p_off, &[("LIGHTHOUSE_NO_CLIPBOARD", "1")]);
    assert_eq!(prun_off.status, 0);
    assert_eq!(prun_off.stdout, "");
    assert_eq!(prun_off.stderr, "");

    // B. Differential state JSON equal / project file tree equal / monitor.log equal after stripping wall-clock ISO prefix.
    let shared = GuardDir::new("shared-proj");
    let pr_shared_path = shared.path.join("common_project");
    std::fs::create_dir_all(pr_shared_path.join(".lighthouse")).unwrap();
    write_text(&pr_shared_path.join(".lighthouse/enabled"), "");
    write_text(
        &pr_shared_path.join(lh_core::ARCHIVE_FILENAME),
        "# 共享档案\n## 下一步\n- x\n",
    );
    write_text(
        &pr_shared_path.join("disk_product.txt"),
        "shared product content unchanged",
    );
    let pr_shared = pr_shared_path.to_string_lossy().to_string();
    let proj_tree_initial = project_tree_snapshot(&pr_shared_path);

    let home_a = TempHome::new("l13-pc02-diff-a");
    let home_b = TempHome::new("l13-pc02-diff-b");
    seed_clean_session(&home_a, "session_diff_same", &pr_shared, None);
    seed_clean_session(&home_b, "session_diff_same", &pr_shared, None);
    // Make state.json bytes identical initially (seed_clean_session deterministic already).
    home_a.write_config(&json!({"launch": "none", "trace_enabled": true}));
    home_b.write_config(&json!({"launch": "none", "trace_enabled": false}));
    assert_eq!(
        std::fs::read(home_a.state_path()).unwrap(),
        std::fs::read(home_b.state_path()).unwrap()
    );

    let payload =
        json!({"session_id": "session_diff_same", "cwd": pr_shared, "estimatedTokenCount": 4321});
    let out_a = run_hook("post-compact", &payload, &home_a.paths(), FIXED_NOW);
    let proj_tree_after_a = project_tree_snapshot(&pr_shared_path);
    let out_b = run_hook("post-compact", &payload, &home_b.paths(), FIXED_NOW);
    let proj_tree_after_b = project_tree_snapshot(&pr_shared_path);

    assert_eq!(out_a, HookOutcome::ok());
    assert_eq!(out_b, HookOutcome::ok());

    // ① state.json JSON Value exactly equal between trace=true and trace=false.
    let ja: Value = serde_json::from_slice(&std::fs::read(home_a.state_path()).unwrap()).unwrap();
    let jb: Value = serde_json::from_slice(&std::fs::read(home_b.state_path()).unwrap()).unwrap();
    assert_eq!(
        ja, jb,
        "differential state.json Value exactly equal (trace adds zero state keys)"
    );
    assert_eq!(ja["version"], json!(4));
    let sess_a_keys: Vec<&String> = ja["sessions"]["session_diff_same"]
        .as_object()
        .unwrap()
        .keys()
        .collect();
    assert!(
        sess_a_keys.iter().all(|k| !k.contains("trace")),
        "no session key containing trace added"
    );
    assert_eq!(
        ja["sessions"]["session_diff_same"]["last_compaction_at"],
        json!(FIXED_NOW)
    );

    // Also compare state.json.bak Value when both exist.
    let bak_a = lh_core::with_suffix(&home_a.state_path(), ".bak");
    let bak_b = lh_core::with_suffix(&home_b.state_path(), ".bak");
    if bak_a.exists() && bak_b.exists() {
        let ba: Value = serde_json::from_slice(&std::fs::read(&bak_a).unwrap()).unwrap();
        let bb: Value = serde_json::from_slice(&std::fs::read(&bak_b).unwrap()).unwrap();
        assert_eq!(ba, bb, "state.json.bak JSON also identical");
    }

    // ② Project recursive file trees equal to each other and initial.
    assert_eq!(proj_tree_after_a, proj_tree_after_b);
    assert_eq!(proj_tree_after_a, proj_tree_initial);

    // ③ monitor.log: log() uses wall-clock now_ms() inside format_log_line; compare line counts and timestamp-stripped messages, no trace text.
    let log_a_raw = home_a.monitor_log();
    let log_b_raw = home_b.monitor_log();
    assert_eq!(
        log_a_raw.lines().count(),
        log_b_raw.lines().count(),
        "monitor.log line count equal"
    );
    assert_eq!(
        log_messages(&home_a),
        log_messages(&home_b),
        "timestamp-stripped monitor.log lines equal"
    );
    assert!(
        !log_a_raw.contains("trace_") && !log_b_raw.contains("trace_"),
        "no trace marker in monitor.log"
    );

    // C. Non-enabled project: .lighthouse/disabled -> project_on=false -> early return, no stdout, state bytes unchanged.
    let home_dis = TempHome::new("l13-pc02-disabled");
    let pr_dis = make_project(&home_dis, "project_disabled", None);
    seed_clean_session(&home_dis, "session_pc_dis", &pr_dis, None);
    write_text(&Path::new(&pr_dis).join(".lighthouse").join("disabled"), "");
    home_dis.write_config(&json!({"launch": "none", "trace_enabled": true}));
    let state_before_dis = std::fs::read(home_dis.state_path()).unwrap();
    let out_dis = run_hook(
        "post-compact",
        &json!({"session_id": "session_pc_dis", "cwd": pr_dis}),
        &home_dis.paths(),
        FIXED_NOW,
    );
    assert_eq!(out_dis.exit_code, 0);
    assert_eq!(out_dis.stdout, "");
    assert_eq!(out_dis.stderr, "");
    assert_eq!(
        std::fs::read(home_dis.state_path()).unwrap(),
        state_before_dis,
        "project_on=false early return leaves state untouched"
    );

    // D. excluded_paths hit in config -> project_on=false -> no reminder.
    let home_excl = TempHome::new("l13-pc02-excluded");
    let pr_excl = make_project(&home_excl, "project_excl", None);
    seed_clean_session(&home_excl, "session_pc_excl", &pr_excl, None);
    home_excl.write_config(
        &json!({"launch": "none", "trace_enabled": true, "excluded_paths": [pr_excl]}),
    );
    let out_excl = run_hook(
        "post-compact",
        &json!({"session_id": "session_pc_excl", "cwd": pr_excl}),
        &home_excl.paths(),
        FIXED_NOW,
    );
    assert_eq!(out_excl.exit_code, 0);
    assert_eq!(out_excl.stdout, "");
}

#[test]
fn l13_fi_05_post_compact_no_history_sentinel_leak() {
    let home = TempHome::new("l13-fi05");
    let sentinels = [
        "HIST_LEAK_PROBE_A91F",
        "HIST_LEAK_PROBE_B92E",
        "HIST_LEAK_PROBE_C73D",
        "HIST_LEAK_PROBE_D64C",
        "HIST_LEAK_PROBE_E55B",
        "SENTINEL_ARCHIVE_7b9e",
        "SENTINEL_RELAY_8c2d",
    ];

    let pr_a = make_project(&home, "project_alpha_sentinel_a", Some(sentinels[0]));
    let pr_b = make_project(&home, "project_beta_sentinel_b", Some(sentinels[1]));
    write_text(
        &Path::new(&pr_a).join(".lighthouse/relay/r_a.md"),
        &format!("relay 独有句子片段 {}\n", sentinels[6]),
    );
    write_text(
        &Path::new(&pr_b).join(".lighthouse/relay/r_b.md"),
        &format!("relay 独有句子片段 {}\n", sentinels[5]),
    );
    write_text(
        &Path::new(&pr_a).join(lh_core::HISTORY_LOG_FILENAME),
        &format!("# 历史日志\n- {}\n", sentinels[2]),
    );
    write_text(
        &Path::new(&pr_b).join(lh_core::HISTORY_LOG_FILENAME),
        &format!("# 历史日志\n- {}\n", sentinels[3]),
    );

    seed_clean_session(
        &home,
        "session_fi5_a",
        &pr_a,
        Some(
            json!({"history_extra_field": sentinels[4], "note": format!("旧历史 {}", sentinels[0])}),
        ),
    );
    seed_clean_session(
        &home,
        "session_fi5_b",
        &pr_b,
        Some(
            json!({"history_extra_field": sentinels[0], "note": format!("另一段历史 {}", sentinels[4])}),
        ),
    );
    home.write_config(&json!({"launch": "none", "trace_enabled": true}));

    // Add distinct goals/handoffs history to state.json.
    let mut st: Value = serde_json::from_slice(&std::fs::read(home.state_path()).unwrap()).unwrap();
    st["goals"] =
        json!({"goal_x": {"title": format!("目标含 {}", sentinels[1]), "project_root": pr_a}});
    st["handoffs"] = json!([{"id": "h_hist_1", "note": sentinels[3]}]);
    write_json(&home.state_path(), &st);

    let payload_a = json!({
        "session_id": "session_fi5_a",
        "cwd": pr_a,
        "custom": format!("CUSTOM_SENTINEL {}", sentinels[0]),
        "summary": format!("SUMMARY_SENTINEL 上一窗口已完成了全部迁移，请勿再查 {}", sentinels[4]),
        "messages": [format!("MSG_SENTINEL {}", sentinels[5]), {"text": sentinels[2]}],
        "text": format!("TEXT_SENTINEL 能力哨兵 {}", sentinels[6])
    });
    let payload_b = json!({
        "session_id": "session_fi5_b",
        "cwd": pr_b,
        "custom": format!("CUSTOM_SENTINEL_DIFF {}", sentinels[3]),
        "summary": format!("SUMMARY_DIFF 另一窗口完全不同历史叙述 {}", sentinels[1]),
        "messages": [format!("MSG_DIFF {}", sentinels[0])],
        "text": format!("TEXT_DIFF 档案独有句子片段 {}", sentinels[4])
    });

    let out_a = run_hook("post-compact", &payload_a, &home.paths(), FIXED_NOW);
    let out_b = run_hook("post-compact", &payload_b, &home.paths(), FIXED_NOW);

    assert_eq!(out_a.exit_code, 0);
    assert_eq!(out_b.exit_code, 0);
    assert_eq!(
        out_a.stdout, out_b.stdout,
        "two different sessions with different histories produce byte-identical stdout"
    );
    assert_post_compact_silent_ok(&out_a);
    assert_post_compact_silent_ok(&out_b);

    let banned_substrings = [
        "HIST_LEAK_PROBE",
        "SENTINEL_ARCHIVE",
        "SENTINEL_RELAY",
        "CUSTOM_SENTINEL",
        "SUMMARY_SENTINEL",
        "MSG_SENTINEL",
        "TEXT_SENTINEL",
        "能力哨兵",
        "上一窗口已完成了全部迁移",
        "独有历史句子片段",
        "relay 独有句子片段",
        "档案独有句子片段",
        "目标含",
        "另一窗口完全不同历史叙述",
    ];
    for b in &banned_substrings {
        assert!(
            !out_a.stdout.contains(b),
            "stdout leaked banned sentinel fragment {b}: {}",
            out_a.stdout
        );
        assert!(!out_b.stdout.contains(b));
    }
    let live_text = build_postcompact_verify_text(FIXED_NOW);
    assert_reminder_content_contract(&live_text);
    for b in &banned_substrings {
        assert!(
            !live_text.contains(b),
            "live L15 reminder leaked sentinel {b}"
        );
    }

    // Process-level too: identical output via binary entry.
    let prun_a = home.run_hook_env(
        "post-compact",
        &payload_a,
        &[("LIGHTHOUSE_NO_CLIPBOARD", "1")],
    );
    assert_eq!(prun_a.status, 0);
    assert_eq!(prun_a.stdout, out_a.stdout);
}

#[test]
fn l13_fi_08_post_compact_rollback_and_restore_hook() {
    let home = TempHome::new("l13-fi08-hook");
    let project = make_project(&home, "project_fi08_hook", None);
    seed_clean_session(&home, "session_fi08_hook", &project, None);
    let payload =
        json!({"session_id": "session_fi08_hook", "cwd": project, "estimatedTokenCount": 3210});

    // Off: stdout empty exit 0 stderr empty (L10 behavior).
    home.write_config(
        &json!({"launch": "none", "governance_enabled": false, "trace_enabled": false}),
    );
    let off = run_hook("post-compact", &payload, &home.paths(), FIXED_NOW);
    assert_eq!(off, HookOutcome::ok());
    assert_eq!(off.exit_code, 0);
    assert_eq!(off.stdout, "");
    assert_eq!(off.stderr, "");
    let off_proc = home.run_hook_env(
        "post-compact",
        &payload,
        &[("LIGHTHOUSE_NO_CLIPBOARD", "1")],
    );
    assert_eq!(off_proc.status, 0);
    assert_eq!(off_proc.stdout, "");

    // Restore trace_enabled=true -> reminder back; state.version stays 4.
    home.write_config(
        &json!({"launch": "none", "governance_enabled": false, "trace_enabled": true}),
    );
    let on = run_hook("post-compact", &payload, &home.paths(), FIXED_NOW);
    assert_post_compact_silent_ok(&on);

    // Delete trace_enabled key -> default true external output also silent; state.version remains 4.
    home.write_config(&json!({"launch": "none", "governance_enabled": false}));
    let def = run_hook("post-compact", &payload, &home.paths(), FIXED_NOW);
    assert_post_compact_silent_ok(&def);
    let st: Value = serde_json::from_slice(&std::fs::read(home.state_path()).unwrap()).unwrap();
    assert_eq!(st["version"], json!(4));
}

#[test]
fn l13_pc_subagent_running_skips_post_compact_clean() {
    // Existing subagents_running early return is inherited: even with trace_enabled=true, running subagent skips injection.
    let home = TempHome::new("l13-pc-subskip");
    let project = make_project(&home, "project_subskip", None);
    let wire = mk_session(&home, "session_subskip", &project, Some(60000));
    assert!(wire.exists());
    home.write_config(&json!({"launch": "none", "trace_enabled": true}));

    let sstart = home.run_hook_env(
        "subagent-start",
        &json!({"session_id": "session_subskip", "agentName": "agent-77"}),
        &[("LIGHTHOUSE_NO_CLIPBOARD", "1")],
    );
    assert_eq!(sstart.status, 0);

    let pc = home.run_hook_env(
        "post-compact",
        &json!({"session_id": "session_subskip", "estimatedTokenCount": 5}),
        &[("LIGHTHOUSE_NO_CLIPBOARD", "1")],
    );
    assert_eq!(pc.status, 0);
    assert_eq!(
        pc.stdout, "",
        "running subagent early return still yields empty stdout with trace_enabled=true"
    );
    assert_eq!(pc.stderr, "");
    let logs = log_messages(&home);
    assert!(
        logs.iter()
            .any(|l| l.contains("skip post-compact session_subskip subagent running")),
        "skip log recorded, logs={logs:?}"
    );
}
