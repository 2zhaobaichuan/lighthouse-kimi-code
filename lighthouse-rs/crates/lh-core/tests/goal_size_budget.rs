//! F2 goal archive size budget split and precise `sizes.advice` contract (B0-1).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

mod l07_support;

use l07_support::tool_request_window_switch;
use lh_core::archive::{SizeGrade, measure_archive};
use lh_core::paths::{Paths, join_node_path};
use lh_core::state::{Session, State, save_state};
use lh_core::time_util::now_ms;
use serde_json::{Value, json};

static COUNTER: AtomicU64 = AtomicU64::new(0);
const SESSION: &str = "session_f2_goal_size";
const SWITCH_TOOL: &str = "mcp__plugin-lighthouse_lighthouse-assistant__request_wi_7e90185c";

struct TempRoot(PathBuf);

impl TempRoot {
    fn new(tag: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let p = std::env::temp_dir().join(format!(
            "lh-f2-gsb-{tag}-{}-{stamp}-{n}",
            std::process::id()
        ));
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct SwitchFx {
    _tmp: TempRoot,
    paths: Paths,
    project: String,
    goal_archive: PathBuf,
}

impl SwitchFx {
    fn new(tag: &str, archive_text: &str) -> Self {
        let tmp = TempRoot::new(tag);
        let paths = Paths::new(&tmp.0);
        fs::create_dir_all(&paths.state_dir).unwrap();
        fs::write(&paths.config_file, json!({"launch": "none"}).to_string()).unwrap();
        fs::write(
            paths.config_toml(),
            "default_model = \"test/model\"\n\n[models.\"test/model\"]\nmodel = \"test/model\"\nmax_context_size = 100_000\n",
        )
        .unwrap();
        let project_dir = tmp.0.join("project");
        fs::create_dir_all(project_dir.join(".lighthouse")).unwrap();
        fs::write(project_dir.join(".lighthouse").join("enabled"), "").unwrap();
        let project = project_dir.to_string_lossy().to_string();
        let sess_dir = join_node_path(&paths.sessions_dir(), &["wd_test", SESSION]);
        fs::create_dir_all(sess_dir.join("agents").join("main")).unwrap();
        fs::write(
            sess_dir.join("state.json"),
            json!({"id": SESSION, "cwd": project}).to_string(),
        )
        .unwrap();
        fs::write(
            sess_dir.join("agents").join("main").join("wire.jsonl"),
            format!(
                "{}\n",
                json!({"type": "llm.request", "modelAlias": "test/model"})
            ),
        )
        .unwrap();
        let goal_archive =
            lh_core::default_goal_archive(&project, &lh_core::default_goal_id(SESSION)).unwrap();
        fs::create_dir_all(goal_archive.parent().unwrap()).unwrap();
        fs::write(&goal_archive, archive_text).unwrap();

        let gid = lh_core::default_goal_id(SESSION);
        let archive_str = goal_archive.to_string_lossy().to_string();
        let mut state = State::empty();
        let mut sess = Session::default();
        sess.set_extra("cwd", Value::String(project.clone()));
        sess.set_extra("cwd_source", json!("disk"));
        sess.set_extra("goal_id", json!(gid));
        sess.set_extra("goal_archive", json!(archive_str));
        sess.set_extra("last_seen", json!(now_ms()));
        state.sessions.insert(SESSION.to_string(), sess);
        state.current = Some(SESSION.to_string());
        let mut goal_fields = serde_json::Map::new();
        goal_fields.insert("id".into(), json!(gid));
        goal_fields.insert("project_root".into(), json!(project));
        goal_fields.insert("archive_path".into(), json!(archive_str));
        goal_fields.insert("status".into(), json!("active"));
        goal_fields.insert("last_session_id".into(), json!(SESSION));
        state
            .goals
            .insert(gid, lh_core::state::Goal::new(goal_fields));
        save_state(&paths, &state).unwrap();

        Self {
            _tmp: tmp,
            paths,
            project,
            goal_archive,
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
        let mut text = fs::read_to_string(&wire).unwrap_or_default();
        text.push_str(&record.to_string());
        text.push('\n');
        fs::write(&wire, text).unwrap();
    }

    fn switch_args(&self) -> Value {
        json!({
            "session_id": SESSION,
            "handoff_prompt": "继续",
            "required_capabilities": "- Skill: test-skill",
            "user_directives": "- 完成后暂停",
            "work_line": "toolchain",
            "handoff_intent": "continue",
            "dry_run": true,
        })
    }
}

fn write_archive(dir: &Path, rel: &str, text: &str) -> PathBuf {
    let p = dir.join(rel);
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(&p, text).unwrap();
    p
}

fn measure_at(cwd: &Path, path: &Path) -> lh_core::archive::ArchiveMeasurement {
    measure_archive(&cwd.to_string_lossy(), "", Some(&path.to_string_lossy()))
}

#[test]
fn goal_archive_budget_boundaries_and_label() {
    let tmp = TempRoot::new("bounds");
    let root = &tmp.0;
    for (n, expected_grade) in [
        (12000usize, SizeGrade::Ok),
        (12001, SizeGrade::Warn),
        (16000, SizeGrade::Warn),
        (16001, SizeGrade::Err),
    ] {
        let text = "x".repeat(n);
        let p = write_archive(root, ".lighthouse/goals/goal_demo.md", &text);
        let m = measure_at(root, &p);
        assert_eq!(m.archive.budget.label, "目标档案", "n={n}");
        assert_eq!(m.archive.budget.ok, 12000);
        assert_eq!(m.archive.budget.warn, 16000);
        assert_eq!(m.archive.chars, n);
        assert_eq!(m.archive.grade, expected_grade, "n={n} m={m:?}");
        if n == 12000 {
            assert_eq!(m.advice, Vec::<String>::new(), "ok advice must be empty");
            assert_eq!(m.verdict, SizeGrade::Ok);
        }
    }

    for (n, expected_grade) in [
        (8000usize, SizeGrade::Ok),
        (8001, SizeGrade::Warn),
        (14000, SizeGrade::Warn),
        (14001, SizeGrade::Err),
    ] {
        let p = write_archive(root, "【灯塔协议】接手必读.md", &"x".repeat(n));
        let m = measure_at(root, &p);
        assert_eq!(m.archive.budget.label, "接手必读");
        assert_eq!(m.archive.budget.ok, 8000);
        assert_eq!(m.archive.budget.warn, 14000);
        assert_eq!(m.archive.grade, expected_grade, "non-goal n={n}");
    }

    let custom = write_archive(root, "docs/my-goal.md", &"y".repeat(12001));
    let m_custom = measure_at(root, &custom);
    assert_eq!(m_custom.archive.budget.label, "接手必读");
    assert_eq!(m_custom.archive.budget.ok, 8000);
    assert_eq!(m_custom.archive.budget.warn, 14000);
    assert_eq!(m_custom.archive.grade, SizeGrade::Warn);
}

#[test]
fn non_goal_legacy_advice_unchanged_for_274a() {
    let tmp = TempRoot::new("legacy");
    let p = write_archive(&tmp.0, "plain-archive.md", &"x".repeat(14010));
    let m = measure_at(&tmp.0, &p);
    assert_eq!(m.archive.budget.label, "接手必读");
    assert_eq!(m.archive.grade, SizeGrade::Err);
    assert_eq!(m.advice.len(), 1);
    let a = &m.advice[0];
    assert!(a.starts_with("接手必读 14010 字符（预算 ≤8000）："), "{a}");
    assert!(a.contains("历史日志") && a.contains("5–6"), "{a}");
    assert_eq!(lh_core::SIZE_BUDGETS.archive.ok, 8000);
    assert_eq!(lh_core::SIZE_BUDGETS.board.ok, 6000);
    assert_eq!(lh_core::SIZE_BUDGETS.relay.warn, 16000);
}

/// Builds a goal archive whose `## ` sections have independently known exact UTF-16 sizes.
fn sectioned_archive(log_body: &[String], target_chars: usize) -> (String, Vec<(String, usize)>) {
    let mut bodies = [
        ("最大章节乙", "乙".repeat(500)),
        ("次大章节甲", "甲".repeat(300)),
        ("第三大章节", "丙".repeat(200)),
        ("最小章节丁", "丁".repeat(150)),
    ];
    loop {
        let mut text = String::from("# 目标档案\n\n## 进度日志\n");
        for line in log_body {
            text.push_str(line);
            text.push('\n');
        }
        text.push('\n');
        let mut expected = Vec::new();
        for (title, body) in &bodies {
            // Between section start and the next heading line, lines[s..e] are
            // ["## title", body, ""] whose "\n"-join is "## title\n{body}\n" (one trailing \n).
            let joined = format!("## {title}\n{body}\n");
            expected.push(((*title).to_string(), joined.encode_utf16().count()));
            text.push_str(&joined);
            text.push('\n');
        }
        let cur = text.encode_utf16().count();
        if cur >= target_chars {
            assert!(cur < target_chars + 1000, "padding overshot");
            return (text, expected);
        }
        let need = target_chars - cur;
        bodies[0].1.push_str(&"扩".repeat(need));
    }
}

fn assert_top3_present(advice: &str, expected: &[(String, usize)]) {
    let mut sorted = expected.to_vec();
    sorted.sort_by_key(|x| std::cmp::Reverse(x.1));
    let mut last_pos = None;
    for (title, chars) in sorted.iter().take(3) {
        let needle = format!("「{title}」 {chars} 字符");
        let pos = advice
            .find(&needle)
            .unwrap_or_else(|| panic!("missing {needle} in advice: {advice}"));
        if let Some(prev) = last_pos {
            assert!(prev < pos, "top3 order wrong in {advice}");
        }
        last_pos = Some(pos);
    }
    let fourth = &sorted[3].0;
    assert!(
        !advice.contains(fourth),
        "4th section must not be listed: {advice}"
    );
}

#[test]
fn goal_advice_warn_err_sections_and_exact_diffs() {
    let tmp = TempRoot::new("advice");
    let log6: Vec<String> = (0..6).map(|i| format!("- 日志条目{i}")).collect();
    let (warn_text, expected_w) = sectioned_archive(&log6, 12_345);
    let chars_w = warn_text.encode_utf16().count();
    let pw = write_archive(&tmp.0, ".lighthouse/goals/a.md", &warn_text);
    let mw = measure_at(&tmp.0, &pw);
    assert_eq!(mw.archive.grade, SizeGrade::Warn);
    assert_eq!(mw.verdict, SizeGrade::Warn);
    assert_eq!(
        mw.advice.len(),
        1,
        "only archive advice expected: {:?}",
        mw.advice
    );
    let aw = &mw.advice[0];
    assert!(aw.contains("目标档案"), "{aw}");
    assert!(aw.contains(&format!("{chars_w} 字符")), "{aw}");
    assert!(aw.contains("12000") && aw.contains("16000"), "{aw}");
    assert!(
        aw.contains(&format!(
            "距离回到 ok（≤12000）还差 {} 字符",
            chars_w - 12000
        )),
        "{aw}"
    );
    assert_top3_present(aw, &expected_w);
    assert!(
        !aw.contains("历史日志") && !aw.contains("移入") && !aw.contains("5–6"),
        "{aw}"
    );
    assert!(!aw.contains("intent_prompted"), "{aw}");

    let (err_text, expected_e) = sectioned_archive(&log6, 16_789);
    let chars_e = err_text.encode_utf16().count();
    let pe = write_archive(&tmp.0, ".lighthouse/goals/b.md", &err_text);
    let me = measure_at(&tmp.0, &pe);
    assert_eq!(me.archive.grade, SizeGrade::Err);
    assert_eq!(me.advice.len(), 1);
    let ae = &me.advice[0];
    assert!(ae.contains("err") && ae.contains("距离脱离 err"), "{ae}");
    assert!(
        ae.contains(&format!("还差 {} 字符", chars_e - 16000)),
        "must report exact chars-warn delta: {ae}"
    );
    assert!(
        ae.contains(&format!(
            "距离回到 ok（≤12000）还差 {} 字符",
            chars_e - 12000
        )),
        "{ae}"
    );
    assert_top3_present(ae, &expected_e);
    assert!(
        !ae.contains("历史日志") && !ae.contains("移入") && !ae.contains("5–6"),
        "{ae}"
    );

    // No ## sections fallback: plain text above warn.
    let plain = "纯文本无章节。".repeat(2000);
    let pp = write_archive(&tmp.0, ".lighthouse/goals/plain.md", &plain);
    let mp = measure_at(&tmp.0, &pp);
    assert_eq!(mp.archive.grade, SizeGrade::Warn);
    assert_eq!(mp.advice.len(), 1);
    assert!(
        mp.advice[0].contains("##") && !mp.advice[0].contains("历史日志"),
        "{}",
        mp.advice[0]
    );
}

#[test]
fn goal_advice_log_count_six_vs_seven_bullets_and_tables() {
    let tmp = TempRoot::new("logcount");
    for n in [6usize, 7] {
        let bullets: Vec<String> = (0..n).map(|i| format!("- 记录{i}")).collect();
        let (text, _) = sectioned_archive(&bullets, 12_500);
        let p = write_archive(&tmp.0, ".lighthouse/goals/bullets.md", &text);
        let m = measure_at(&tmp.0, &p);
        assert_eq!(m.advice.len(), 1);
        let a = &m.advice[0];
        if n > 6 {
            assert!(
                a.contains("历史日志") && a.contains("移入"),
                "7 bullets: {a}"
            );
            assert!(
                a.contains("7") && a.contains("1 条"),
                "should state count and excess: {a}"
            );
        } else {
            assert!(
                !a.contains("历史日志") && !a.contains("移入") && !a.contains("5–6"),
                "6 bullets: {a}"
            );
        }
    }

    for n in [6usize, 7] {
        let mut rows = vec!["| 序号 | 摘要 |".to_string(), "| --- | --- |".to_string()];
        for i in 0..n {
            rows.push(format!("| {i} | 摘要{i} |"));
        }
        let (text, _) = sectioned_archive(&rows, 12_600);
        let p = write_archive(&tmp.0, ".lighthouse/goals/table.md", &text);
        let m = measure_at(&tmp.0, &p);
        assert_eq!(m.advice.len(), 1);
        let a = &m.advice[0];
        if n > 6 {
            assert!(
                a.contains("历史日志") && a.contains("移入") && a.contains("7 条"),
                "7 table rows: {a}"
            );
        } else {
            assert!(
                !a.contains("历史日志") && !a.contains("移入") && !a.contains("5–6"),
                "6 table rows: {a}"
            );
        }
    }
}

#[test]
fn goal_budget_shared_by_relay_context_and_switch() {
    // 14,001 chars on goal archive is now warn (allowed by switch, no err advice).
    let warn_fx = SwitchFx::new("switch-warn", &"a".repeat(14001));
    let m_warn = measure_at(Path::new(&warn_fx.project), &warn_fx.goal_archive);
    assert_eq!(m_warn.archive.budget.label, "目标档案");
    assert_eq!(m_warn.archive.grade, SizeGrade::Warn);
    assert!(!m_warn.advice.is_empty());
    let j_warn = lh_core::tool_get_relay_context(&warn_fx.paths, &json!({"session_id": SESSION}))
        .expect("relay context ok");
    assert_eq!(
        j_warn["sizes"]["archive"]["budget"],
        json!({"ok": 12000, "warn": 16000, "label": "目标档案"})
    );
    assert_eq!(j_warn["sizes"]["archive"]["grade"], json!("warn"));
    let expected_sizes_w = serde_json::to_value(measure_archive(
        j_warn["project_root"].as_str().unwrap(),
        "",
        Some(j_warn["archive_path"].as_str().unwrap()),
    ))
    .unwrap();
    assert_eq!(j_warn["sizes"], expected_sizes_w);
    let mut wargs = warn_fx.switch_args();
    warn_fx.record_switch(&wargs);
    let wout = tool_request_window_switch(&warn_fx.paths, &wargs)
        .expect("14001 goal archive warn must not be rejected");
    assert_eq!(wout["dry_run"], json!(true));
    assert_eq!(
        wout["relay_package"]["size_report"]["archive"]["budget"]["label"],
        json!("目标档案")
    );
    wargs["allow_oversize"] = json!(false);

    // 16,001 chars is err: rejected with goal label & new advice, allowed with allow_oversize.
    let err_fx = SwitchFx::new("switch-err", &"b".repeat(16001));
    let m_err = measure_at(Path::new(&err_fx.project), &err_fx.goal_archive);
    assert_eq!(m_err.archive.grade, SizeGrade::Err);
    let j_err = lh_core::tool_get_relay_context(&err_fx.paths, &json!({"session_id": SESSION}))
        .expect("relay context err ok");
    assert_eq!(
        j_err["sizes"]["archive"]["budget"],
        json!({"ok": 12000, "warn": 16000, "label": "目标档案"})
    );
    assert_eq!(j_err["sizes"]["archive"]["grade"], json!("err"));
    assert_eq!(
        j_err["sizes"]["advice"],
        serde_json::to_value(&m_err.advice).unwrap()
    );

    let mut args = err_fx.switch_args();
    err_fx.record_switch(&args);
    let err = tool_request_window_switch(&err_fx.paths, &args)
        .expect_err("16001 goal archive must be rejected");
    let msg = err.message().to_string();
    assert!(
        msg.starts_with("交接被拒绝（体量闸）：以下文件超出预算上限。\n"),
        "{msg}"
    );
    assert!(
        msg.contains(&m_err.advice[0]),
        "switch must quote same advice: {msg}"
    );
    assert!(msg.contains("体量：目标档案 16001／看板 0／"), "{msg}");
    assert!(msg.contains("allow_oversize=true"), "{msg}");
    assert!(!msg.contains("日志轮转到历史文件"), "{msg}");
    assert!(!msg.contains("接手必读 16001"), "{msg}");

    args["allow_oversize"] = json!(true);
    err_fx.record_switch(&args);
    let out =
        tool_request_window_switch(&err_fx.paths, &args).expect("allow_oversize=true must pass");
    assert_eq!(out["relay_package"]["size_report"]["verdict"], json!("err"));
    assert_eq!(
        out["relay_package"]["size_report"]["archive"]["budget"]["ok"],
        json!(12000)
    );
    assert_eq!(
        out["relay_package"]["size_report"]["archive"]["budget"]["warn"],
        json!(16000)
    );
    let warnings = out["relay_package"]["warnings"].as_array().unwrap();
    assert!(
        warnings
            .iter()
            .any(|w| w.as_str().unwrap_or("").starts_with("体量：目标档案 16001")),
        "{warnings:?}"
    );
}
