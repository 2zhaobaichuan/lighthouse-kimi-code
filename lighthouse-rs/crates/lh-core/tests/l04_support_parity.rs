//! L04 support parity: capabilities, relay records, subagent read side, caller matchers and
//! the S2 serialization checks (P2-L03R-03).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lh_core::caller::{
    CallerMatcher, find_recent_tool_call, is_adopt_tool_name, is_defer_tool_name,
    is_switch_tool_name,
};
use lh_core::capabilities::list_available_capabilities;
use lh_core::js::{slice_last_utf16, slice_utf16, utf16_len};
use lh_core::paths::{HANDOFF_FILENAME, Paths, join_node_path};
use lh_core::relay::{RelaySections, read_relay_context};
use lh_core::relay_record::{
    ConsumeFileOptions, RelayRecordOptions, UpdateRelayRecord, new_handoff_id, update_relay_record,
    write_consume_file, write_relay_record,
};
use lh_core::state::{Session, State, load_state, save_state};
use lh_core::subagents::{
    SUBAGENT_WIRE_ACTIVE_MS, inspect_subagent_termination, list_agent_wires, output_agent_ids,
    read_agent_call_proofs, read_agent_lifecycle, read_tail, reconcile_subagent_markers,
    running_subagents, subagent_markers,
};
use lh_core::{archive::measure_archive, measure::js_num_value};
use serde_json::{Value, json};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "lh-l04-core-{tag}-{}-{stamp}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
    fn path(&self) -> &Path {
        &self.path
    }
    fn s(&self) -> String {
        self.path.to_string_lossy().to_string()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn write_text(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("mkdir");
    }
    std::fs::write(path, content).expect("write");
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn session_dir(paths: &Paths, session_id: &str) -> PathBuf {
    join_node_path(&paths.sessions_dir(), &["wd_test", session_id])
}

fn agent_wire(paths: &Paths, session_id: &str, agent: &str) -> PathBuf {
    join_node_path(
        &session_dir(paths, session_id),
        &["agents", agent, "wire.jsonl"],
    )
}

fn append_line(path: &Path, value: &Value) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("mkdir");
    }
    let mut existing = std::fs::read_to_string(path).unwrap_or_default();
    existing.push_str(&serde_json::to_string(value).unwrap());
    existing.push('\n');
    std::fs::write(path, existing).expect("append");
}

fn write_lifecycle(
    paths: &Paths,
    session_id: &str,
    agent: &str,
    start: i64,
    terminal: Option<&str>,
) {
    let mut records = vec![json!({"type": "agent.turn.started", "time": start})];
    match terminal {
        Some("completed") => {
            records
                .push(json!({"type": "agent.turn.ended", "outcome": "done", "time": start + 1000}));
            records.push(json!({"type": "turn.ended", "reason": "completed", "agentId": agent, "time": start + 1001}));
        }
        Some("cancelled") => {
            records.push(json!({"type": "turn.cancel", "reason": "user_cancelled", "agentId": agent, "time": start + 1000}));
            records.push(
                json!({"type": "agent.turn.ended", "outcome": "aborted", "time": start + 1001}),
            );
            records.push(json!({"type": "turn.ended", "reason": "cancelled", "agentId": agent, "time": start + 1002}));
        }
        Some("error") => {
            records.push(
                json!({"type": "agent.turn.ended", "outcome": "error", "time": start + 1000}),
            );
            records.push(json!({"type": "turn.ended", "reason": "error", "agentId": agent, "time": start + 1001}));
        }
        _ => {}
    }
    let content: Vec<String> = records
        .iter()
        .map(|r| serde_json::to_string(r).unwrap())
        .collect();
    write_text(
        &agent_wire(paths, session_id, agent),
        &(content.join("\n") + "\n"),
    );
}

fn tool_call_record(name: &str, args: Value, time: i64) -> Value {
    json!({
        "type": "context.append_loop_event",
        "agentId": "main",
        "event": {
            "type": "tool.call",
            "uuid": "u",
            "turnId": "0",
            "step": 1,
            "toolCallId": "t",
            "name": name,
            "args": args,
        },
        "time": time,
    })
}

// ---------------------------------------------------------------- S2 serialization

#[test]
fn s2_relay_sections_serialize_work_line_and_intent() {
    let tmp = TempDir::new("sections");
    let root = tmp.s();
    let plain_archive = join_node_path(tmp.path(), &["plain.md"]);
    write_text(
        &plain_archive,
        "# 档案\n\n## 七 本项目所需能力\n- Skill: test-skill\n\n## 八 用户长期指令与阶段目标\n- 第一阶段\n\n## 四 进度快照\n### 下一步\n- 完成 B\n\n### 等待用户拍板\n- 是否继续 C\n",
    );
    let relay = read_relay_context(&root, Some(&plain_archive.to_string_lossy()));
    let sections: RelaySections = relay.to_sections();
    let value = serde_json::to_value(&sections).expect("serialize sections");
    assert_eq!(
        value,
        json!({
            "capabilities": "- Skill: test-skill",
            "user_directives": "- 第一阶段",
            "next_steps": "### 下一步\n- 完成 B\n\n### 等待用户拍板\n- 是否继续 C",
            "pending_decisions": "- 是否继续 C",
            "work_line": "",
            "handoff_intent": ""
        })
    );
    // `Value` sorts keys; the serialized struct keeps declaration order.
    let section_text = serde_json::to_string(&sections).expect("to_string sections");
    assert!(
        section_text.starts_with("{\"capabilities\":\"- Skill: test-skill\",\"user_directives\":\"- 第一阶段\",\"next_steps\":"),
        "{section_text}"
    );
    assert!(
        section_text.ends_with("\"work_line\":\"\",\"handoff_intent\":\"\"}"),
        "{section_text}"
    );

    let labeled_archive = join_node_path(tmp.path(), &["labeled.md"]);
    write_text(
        &labeled_archive,
        "# 档案\n\n## 当前工作线\n当前工作线：toolchain\n接管意图：continue\n\n## 七 本项目所需能力\n- Skill: a\n\n## 八 用户长期指令与阶段目标\n- b\n",
    );
    let relay2 = read_relay_context(&root, Some(&labeled_archive.to_string_lossy()));
    assert_eq!(relay2.work_line, Some(lh_core::WorkLine::Toolchain));
    assert_eq!(relay2.handoff_intent.as_deref(), Some("continue"));
    let value2 = serde_json::to_value(relay2.to_sections()).expect("serialize sections 2");
    assert_eq!(value2["work_line"], json!("toolchain"));
    assert_eq!(value2["handoff_intent"], json!("continue"));
    assert_eq!(value2["capabilities"], json!("- Skill: a"));
    assert_eq!(value2["user_directives"], json!("- b"));
    assert_eq!(value2["next_steps"], json!(""));
    assert_eq!(value2["pending_decisions"], json!(""));
}

#[test]
fn s2_measure_archive_serialize_shape_three_grades() {
    // ok grade: archive + board present, relay empty
    let tmp = TempDir::new("measure-ok");
    let root = tmp.s();
    let archive = join_node_path(tmp.path(), &["档案.md"]);
    write_text(&archive, "abc");
    let board = join_node_path(tmp.path(), &["00_项目状态", "进度看板.md"]);
    write_text(&board, "看板");
    let m = measure_archive(&root, "hi", Some(&archive.to_string_lossy()));
    assert_eq!(m.verdict.as_str(), "ok");
    let v = serde_json::to_value(&m).expect("serialize measure_archive ok");
    assert_eq!(
        v,
        json!({
            "archive": {
                "path": archive.to_string_lossy(),
                "exists": true,
                "chars": 3,
                "bytes": 3,
                "budget": {"ok": 8000, "warn": 14000, "label": "接手必读"},
                "grade": "ok"
            },
            "board": {
                "path": board.to_string_lossy(),
                "exists": true,
                "chars": 2,
                "bytes": 6,
                "budget": {"ok": 6000, "warn": 10000, "label": "进度看板"},
                "grade": "ok"
            },
            "relay": {
                "chars": 2,
                "budget": {"ok": 8000, "warn": 16000, "label": "接力包"},
                "grade": "ok"
            },
            "total_chars": 7,
            "verdict": "ok",
            "advice": []
        })
    );
    // `serde_json::Value` sorts keys; the direct serialization keeps declaration order.
    let text = serde_json::to_string(&m).expect("to_string");
    assert!(text.starts_with("{\"archive\":{\"path\":"), "{text}");
    assert!(
        text.contains(
            "\"budget\":{\"ok\":8000,\"warn\":14000,\"label\":\"接手必读\"},\"grade\":\"ok\"}"
        ),
        "{text}"
    );
    assert!(text.contains("\"board\":{\"path\":"), "{text}");
    assert!(text.contains("\"relay\":{\"chars\":2,\"budget\":{\"ok\":8000,\"warn\":16000,\"label\":\"接力包\"},\"grade\":\"ok\"}"), "{text}");
    assert!(
        text.contains("\"total_chars\":7,\"verdict\":\"ok\",\"advice\":[]}"),
        "{text}"
    );

    // warn grade: archive 9000 chars, board missing (path null)
    let tmp_w = TempDir::new("measure-warn");
    let root_w = tmp_w.s();
    let archive_w = join_node_path(tmp_w.path(), &["档案.md"]);
    write_text(&archive_w, &"a".repeat(9000));
    let mw = measure_archive(&root_w, "", Some(&archive_w.to_string_lossy()));
    assert_eq!(mw.verdict.as_str(), "warn");
    let vw = serde_json::to_value(&mw).expect("serialize warn");
    assert_eq!(vw["archive"]["grade"], json!("warn"));
    assert_eq!(vw["archive"]["chars"], json!(9000));
    assert_eq!(vw["board"]["path"], json!(null));
    assert_eq!(vw["board"]["exists"], json!(false));
    assert_eq!(vw["board"]["chars"], json!(0));
    assert_eq!(vw["board"]["grade"], json!("ok"));
    assert_eq!(vw["relay"]["grade"], json!("ok"));
    assert_eq!(vw["verdict"], json!("warn"));
    let advice = vw["advice"].as_array().unwrap();
    assert_eq!(advice.len(), 1);
    assert!(advice[0].as_str().unwrap().contains("接手必读 9000 字符"));
    assert!(
        advice[0]
            .as_str()
            .unwrap()
            .contains("【灯塔协议】历史日志.md")
    );

    // err grade: relay prompt 16001 chars
    let tmp_e = TempDir::new("measure-err");
    let root_e = tmp_e.s();
    let archive_e = join_node_path(tmp_e.path(), &["档案.md"]);
    write_text(&archive_e, "abc");
    let over = "b".repeat(16001);
    let me = measure_archive(&root_e, &over, Some(&archive_e.to_string_lossy()));
    assert_eq!(me.verdict.as_str(), "err");
    let ve = serde_json::to_value(&me).expect("serialize err");
    assert_eq!(ve["relay"]["chars"], json!(16001));
    assert_eq!(ve["relay"]["grade"], json!("err"));
    assert_eq!(
        ve["relay"]["budget"],
        json!({"ok": 8000, "warn": 16000, "label": "接力包"})
    );
    assert_eq!(ve["verdict"], json!("err"));
    assert_eq!(ve["total_chars"], json!(16001 + 3));
    let advice_e = ve["advice"].as_array().unwrap();
    assert_eq!(advice_e.len(), 1);
    assert!(advice_e[0].as_str().unwrap().contains("接力包 16001 字符"));

    // UTF-16 relay chars + integer JSON numbers
    let mut boundary = String::new();
    boundary.push_str(&"a".repeat(8000));
    let mb = measure_archive(&root_e, &boundary, Some(&archive_e.to_string_lossy()));
    assert_eq!(
        serde_json::to_value(&mb).unwrap()["relay"]["grade"],
        json!("ok")
    );
    boundary.push('a');
    let mb2 = measure_archive(&root_e, &boundary, Some(&archive_e.to_string_lossy()));
    assert_eq!(
        serde_json::to_value(&mb2).unwrap()["relay"]["grade"],
        json!("warn")
    );
    let mb3 = measure_archive(
        &root_e,
        &"a".repeat(14001),
        Some(&archive_e.to_string_lossy()),
    );
    assert_eq!(
        serde_json::to_value(&mb3).unwrap()["relay"]["grade"],
        json!("warn")
    );
    assert_eq!(
        serde_json::to_value(&mb3).unwrap()["verdict"],
        json!("warn")
    );
    let mb4 = measure_archive(
        &root_e,
        &"a".repeat(16001),
        Some(&archive_e.to_string_lossy()),
    );
    assert_eq!(serde_json::to_value(&mb4).unwrap()["verdict"], json!("err"));
    assert_eq!(js_num_value(60.0), json!(60));
    let _ = slice_utf16("ab", 5);
    let _ = slice_last_utf16("ab", 5);
    let _ = utf16_len("ab");
}

#[test]
fn direct_get_relay_context_sections_work_line_serialization() {
    let tmp = TempDir::new("relayctx");
    let home = tmp.path();
    std::fs::create_dir_all(home.join("lighthouse")).unwrap();
    write_text(
        &home.join("lighthouse").join("config.json"),
        &json!({"launch": "none", "relay_require_work_line": true}).to_string(),
    );
    let project = home.join("project");
    let project_s = project.to_string_lossy().to_string();
    write_text(&project.join(".lighthouse").join("enabled"), "");
    write_text(
        &project.join(lh_core::ARCHIVE_FILENAME),
        "# 档案\n\n## 当前工作线\n当前工作线：toolchain\n接管意图：await_user\n\n## 七 本项目所需能力\n- Skill: test-skill\n\n## 八 用户长期指令与阶段目标\n- 完成后暂停\n",
    );
    let paths = Paths::new(home);
    let sessions_dir = paths.sessions_dir();
    write_text(
        &join_node_path(&sessions_dir, &["wd_test", "session_s", "state.json"]),
        &json!({"id": "session_s", "cwd": project_s}).to_string(),
    );
    write_text(
        &join_node_path(
            &sessions_dir,
            &["wd_test", "session_s", "agents", "main", "wire.jsonl"],
        ),
        &format!(
            "{}\n",
            json!({"type": "llm.request", "modelAlias": "test/model"})
        ),
    );
    let mut state = State::empty();
    let mut sess = Session::default();
    sess.set_extra("cwd", Value::String(project_s.clone()));
    sess.set_extra("cwd_source", json!("disk"));
    sess.set_extra("last_seen", json!(now_ms()));
    let root_archive = project
        .join(lh_core::ARCHIVE_FILENAME)
        .to_string_lossy()
        .to_string();
    sess.set_extra("goal_id", json!("goal_session_s"));
    sess.set_extra("goal_archive", json!(root_archive));
    state.sessions.insert("session_s".into(), sess);
    save_state(&paths, &state).expect("save state");

    let result = lh_core::tool_get_relay_context(&paths, &json!({"session_id": "session_s"}))
        .expect("tool_get_relay_context");
    assert_eq!(result["project_root"], json!(project_s));
    assert_eq!(
        result["archive_path"],
        json!(project.join(lh_core::ARCHIVE_FILENAME).to_string_lossy())
    );
    let relay = read_relay_context(
        &project_s,
        Some(&project.join(lh_core::ARCHIVE_FILENAME).to_string_lossy()),
    );
    assert_eq!(
        result["sections"],
        serde_json::to_value(relay.to_sections()).unwrap()
    );
    assert_eq!(result["sections"]["work_line"], json!("toolchain"));
    assert_eq!(result["sections"]["handoff_intent"], json!("await_user"));
    assert_eq!(result["config"]["relay_require_work_line"], json!(true));
    let sizes_direct = serde_json::to_value(measure_archive(
        &project_s,
        "",
        Some(&project.join(lh_core::ARCHIVE_FILENAME).to_string_lossy()),
    ))
    .unwrap();
    assert_eq!(result["sizes"], sizes_direct);
}

// ---------------------------------------------------------------- capabilities

#[test]
fn capabilities_list_available_capabilities_filters_and_sources() {
    let tmp = TempDir::new("caps");
    let home = tmp.path();
    let paths = Paths::new(home);
    write_text(
        &home.join("mcp.json"),
        &json!({"mcpServers": {"test-mcp": {"command": "x"}, "lighthouse-assistant": {"command": "node"}, "my-lighthouse-tool": {"command": "y"}}}).to_string(),
    );
    write_text(
        &home.join("plugins/managed/test-plugin/skills/test-skill2/SKILL.md"),
        "# s2\n",
    );
    write_text(
        &home.join("plugins/managed/lighthouse/skills/secret/SKILL.md"),
        "# secret\n",
    );
    std::fs::create_dir_all(home.join("plugins/managed/no-skills-plugin")).unwrap();
    std::fs::create_dir_all(home.join("plugins/other-plugin")).unwrap();
    std::fs::create_dir_all(home.join("plugins/lighthouse")).unwrap();
    write_text(&home.join("skills/test-skill/SKILL.md"), "# s1\n");
    std::fs::create_dir_all(home.join("skills/not-a-skill")).unwrap();
    let project = home.join("project");
    write_text(&project.join(".kimi/skills/proj-skill/SKILL.md"), "# p1\n");
    write_text(
        &project.join(".agents/skills/proj-agent-skill/SKILL.md"),
        "# p2\n",
    );
    let project_s = project.to_string_lossy().to_string();

    let avail = list_available_capabilities(&paths, &project_s);
    assert_eq!(
        avail
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>(),
        vec!["mcp_servers", "plugins", "skills"]
    );
    let mcps: Vec<(&str, &str)> = avail["mcp_servers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (m["name"].as_str().unwrap(), m["source"].as_str().unwrap()))
        .collect();
    assert!(mcps.contains(&("test-mcp", "mcp.json")), "{mcps:?}");
    assert!(
        !mcps
            .iter()
            .any(|(n, _)| n.to_lowercase().contains("lighthouse")),
        "{mcps:?}"
    );
    assert_eq!(mcps.len(), 1);

    let plugins: Vec<(&str, &str)> = avail["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["name"].as_str().unwrap(), p["source"].as_str().unwrap()))
        .collect();
    assert!(plugins.contains(&("test-plugin", "managed")), "{plugins:?}");
    assert!(
        plugins.contains(&("other-plugin", "plugins")),
        "{plugins:?}"
    );
    assert!(
        !plugins
            .iter()
            .any(|(n, _)| n.eq_ignore_ascii_case("lighthouse") || *n == "managed"),
        "{plugins:?}"
    );

    let skills: Vec<(&str, &str)> = avail["skills"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["name"].as_str().unwrap(), s["source"].as_str().unwrap()))
        .collect();
    assert!(skills.contains(&("test-skill", "user")), "{skills:?}");
    assert!(
        skills.contains(&("test-skill2", "plugin:test-plugin")),
        "{skills:?}"
    );
    assert!(skills.contains(&("proj-skill", "project")), "{skills:?}");
    assert!(
        skills.contains(&("proj-agent-skill", "project")),
        "{skills:?}"
    );
    assert!(
        !skills
            .iter()
            .any(|(n, _)| *n == "secret" || *n == "not-a-skill"),
        "{skills:?}"
    );

    // corrupt or missing mcp.json -> empty mcp_servers, other lists unaffected
    write_text(&home.join("mcp.json"), "{not json");
    let avail2 = list_available_capabilities(&paths, &project_s);
    assert_eq!(avail2["mcp_servers"], json!([]));
    assert!(avail2["skills"].as_array().unwrap().len() >= 3);
    write_text(
        &home.join("mcp.json"),
        &json!({"mcpServers": ["not-an-object"]}).to_string(),
    );
    assert_eq!(
        list_available_capabilities(&paths, &project_s)["mcp_servers"],
        json!([])
    );
    std::fs::remove_file(home.join("mcp.json")).unwrap();
    let avail3 = list_available_capabilities(&paths, &project_s);
    assert_eq!(avail3["mcp_servers"], json!([]));
    // cwd empty: no project skills
    let avail4 = list_available_capabilities(&paths, "");
    assert!(
        !avail4["skills"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["source"] == "project")
    );
}

// ---------------------------------------------------------------- relay record

#[test]
fn relay_record_write_update_consume_atomic_and_handoff_id() {
    let tmp = TempDir::new("relayrec");
    let cwd = tmp.path().join("project");
    std::fs::create_dir_all(&cwd).unwrap();
    let cwd_s = cwd.to_string_lossy().to_string();
    let t = 1_700_000_000_123_i64;
    let file = write_relay_record(
        &cwd_s,
        &RelayRecordOptions {
            source_session: "session_selftest",
            target_session: None,
            handoff_id: None,
            status: "preparing",
            content: "BODY",
            extra: "EXTRA",
            now_ms: t,
        },
    )
    .expect("write record");
    let expected_path = join_node_path(
        &cwd.join(".lighthouse/relay"),
        &["2023-11-14T22-13-20-123Z-selftest.md"],
    )
    .to_string_lossy()
    .to_string();
    assert_eq!(file, expected_path);
    let expected = [
        "<!-- 灯塔接力记录：由换窗助手生成；仅作审计，禁止新窗口执行本文件。 -->",
        "<!-- 来源会话：session_selftest -->",
        "<!-- 目标会话：尚未创建 -->",
        "<!-- 交接ID：未分配 -->",
        "<!-- 交接状态：preparing -->",
        "<!-- 生成时间：2023-11-14T22:13:20.123Z -->",
        "<!-- cli/none 模式只允许消费项目根的【灯塔协议】交接提示词.md；api 模式只执行首条已注入消息。 -->",
        "EXTRA",
        "",
        "BODY",
    ]
    .join("\n")
        + "\n";
    assert_eq!(std::fs::read_to_string(&file).unwrap(), expected);

    // no extra -> no extra block
    let file2 = write_relay_record(
        &cwd_s,
        &RelayRecordOptions {
            source_session: "session_other_longer_name",
            target_session: Some("session_target"),
            handoff_id: Some("h_abc"),
            status: "launched",
            content: "X",
            extra: "",
            now_ms: t,
        },
    )
    .unwrap();
    assert!(file2.ends_with("-ger_name.md"), "{file2}");
    let t2 = std::fs::read_to_string(&file2).unwrap();
    assert!(t2.contains("<!-- 目标会话：session_target -->"));
    assert!(t2.contains("<!-- 交接ID：h_abc -->"));
    assert!(t2.contains("<!-- 交接状态：launched -->"));
    assert!(t2.contains("launched") && t2.ends_with("\nX\n"));

    // update: target session + status; error sanitizes --> and keeps status
    update_relay_record(
        Path::new(&file),
        &UpdateRelayRecord {
            target_session: Some(Some("session_new".into())),
            status: Some("launched".into()),
            error: None,
        },
    )
    .unwrap();
    let updated = std::fs::read_to_string(&file).unwrap();
    assert!(updated.contains("<!-- 目标会话：session_new -->"));
    assert!(updated.contains("<!-- 交接状态：launched -->"));
    update_relay_record(
        Path::new(&file),
        &UpdateRelayRecord {
            target_session: Some(None),
            status: Some("failed".into()),
            error: Some("bad --> arrow".into()),
        },
    )
    .unwrap();
    let updated2 = std::fs::read_to_string(&file).unwrap();
    assert!(updated2.contains("<!-- 目标会话：尚未创建 -->"));
    assert!(updated2.contains("<!-- 交接状态：failed；错误：bad — arrow -->"));
    assert!(!updated2.contains("--> arrow"));
    // error without status defaults to failed
    update_relay_record(
        Path::new(&file),
        &UpdateRelayRecord {
            target_session: None,
            status: None,
            error: Some("boom".into()),
        },
    )
    .unwrap();
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("<!-- 交接状态：failed；错误：boom -->")
    );
    // only the first matching comment line is replaced
    let multi = tmp.path().join("multi.md");
    write_text(
        &multi,
        "<!-- 目标会话：a -->\n<!-- 交接状态：x -->\n<!-- 目标会话：b -->\n",
    );
    update_relay_record(
        &multi,
        &UpdateRelayRecord {
            target_session: Some(Some("z".into())),
            status: Some("y".into()),
            error: None,
        },
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(&multi).unwrap(),
        "<!-- 目标会话：z -->\n<!-- 交接状态：y -->\n<!-- 目标会话：b -->\n"
    );
    // missing file -> Err
    let missing_path = tmp.path().join("missing.md");
    assert!(update_relay_record(&missing_path, &UpdateRelayRecord::default()).is_err());

    // consume file
    let consume = write_consume_file(
        &cwd_s,
        &ConsumeFileOptions {
            source_session: "session_selftest",
            content: "PROMPT",
            handoff_id: Some("h_1"),
            goal_id: Some("goal_A"),
            now_ms: t,
        },
    )
    .unwrap();
    let expected_consume = join_node_path(&cwd, &[HANDOFF_FILENAME])
        .to_string_lossy()
        .to_string();
    assert_eq!(consume, expected_consume);
    let consume_text = std::fs::read_to_string(&consume).unwrap();
    let expected_header = [
        "<!-- 灯塔协议交接文件：由换窗助手生成，供新窗口消费。 -->",
        &format!("<!-- 生成时间：2023-11-14T22:13:20.123Z ｜ 来源会话：session_selftest ｜ 目标目录：{cwd_s} -->"),
        "<!-- 交接ID：h_1 ｜ 目标ID：goal_A；其他目标的窗口不得消费。 -->",
        "PROMPT",
    ]
    .join("\n")
        + "\n";
    assert_eq!(consume_text, expected_header);
    let consume2 = write_consume_file(
        &cwd_s,
        &ConsumeFileOptions {
            source_session: "s",
            content: "P",
            handoff_id: None,
            goal_id: None,
            now_ms: t,
        },
    )
    .unwrap();
    let t3 = std::fs::read_to_string(&consume2).unwrap();
    assert!(t3.contains("<!-- 交接ID：未分配 ｜ 目标ID：未分配；其他目标的窗口不得消费。 -->"));
    // no temp leftovers
    let leftovers: Vec<String> = std::fs::read_dir(&cwd)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.contains(".tmp-"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");

    let id = new_handoff_id(1_700_000_000_123);
    assert!(
        id.starts_with(&format!("h_1700000000123_{}_", std::process::id())),
        "{id}"
    );
    assert_eq!(id.rsplit('_').next().unwrap().len(), 8);
    assert!(
        id.rsplit('_')
            .next()
            .unwrap()
            .chars()
            .all(|c| c.is_ascii_hexdigit())
    );
}

// ---------------------------------------------------------------- subagents read side

#[test]
fn subagents_read_side_and_reconciliation() {
    let tmp = TempDir::new("subagents");
    let paths = Paths::new(tmp.path());
    assert!(list_agent_wires(&paths, "no_session").is_empty());

    let sid = "session_sub";
    write_text(&agent_wire(&paths, sid, "main"), "{\"type\":\"x\"}\n");
    write_text(&agent_wire(&paths, sid, "agent-0"), "{\"type\":\"y\"}\n");
    let wires = list_agent_wires(&paths, sid);
    let ids: Vec<&str> = wires.iter().map(|w| w.agent_id.as_str()).collect();
    assert_eq!(ids, vec!["agent-0", "main"]);
    assert!(wires.iter().all(|w| w.size > 0 && w.mtime_ms > 0.0));
    // main missing on disk is inserted in names but filtered out (no wire file)
    let sid2 = "session_only_agent";
    write_text(&agent_wire(&paths, sid2, "agent-1"), "{}\n");
    let wires2 = list_agent_wires(&paths, sid2);
    assert_eq!(wires2.len(), 1);
    assert_eq!(wires2[0].agent_id, "agent-1");

    // read_tail
    let tail_file = tmp.path().join("tail.txt");
    write_text(&tail_file, "0123456789");
    let (text, truncated) = read_tail(&tail_file, 4);
    assert_eq!(text, "6789");
    assert!(truncated);
    let (text2, truncated2) = read_tail(&tail_file, 100);
    assert_eq!(text2, "0123456789");
    assert!(!truncated2);
    let (text3, truncated3) = read_tail(&tmp.path().join("missing-xyz"), 10);
    assert!(text3.is_empty() && !truncated3);

    // subagentMarkers TTL
    let now = now_ms();
    let mut sess = Session::default();
    sess.subagents
        .insert("alive".into(), json!({"started_at": now - 1000}));
    sess.subagents.insert(
        "expired".into(),
        json!({"started_at": now - 2 * 60 * 60 * 1000 - 1000}),
    );
    sess.subagents
        .insert("bad".into(), json!({"started_at": "x"}));
    sess.subagents.insert("notobj".into(), json!("x"));
    sess.subagents.insert("".into(), json!({"started_at": now}));
    let markers = subagent_markers(Some(&sess), now);
    assert_eq!(markers.len(), 1);
    assert_eq!(markers[0].agent_id, "alive");
    assert_eq!(markers[0].source, "marker");
    assert_eq!(markers[0].started_at, (now - 1000) as f64);
    assert!(subagent_markers(None, now).is_empty());

    // outputAgentIds
    let ids_found = output_agent_ids(&json!({
        "a": "see agent-12 and agent-12 and (agent-13)",
        "b": ["xagent-3", "agent-4beta", "agent-5", "agent-7_", "AGENT-8", "agent-"],
        "nested": {"k": ["z agent-14 z"]},
        "n": 5,
        "nil": null,
    }));
    assert_eq!(
        ids_found,
        vec!["agent-12", "agent-13", "agent-5", "agent-14"]
    );
    // depth: depth 8 included, depth 9 excluded
    let mut deep8 = Value::String("agent-88".into());
    for _ in 0..8 {
        deep8 = json!({"n": deep8});
    }
    assert_eq!(output_agent_ids(&deep8), vec!["agent-88"]);
    let mut deep9 = Value::String("agent-99".into());
    for _ in 0..9 {
        deep9 = json!({"n": deep9});
    }
    assert!(
        output_agent_ids(&deep9).is_empty(),
        "depth 9 must be skipped"
    );

    // lifecycle parsing: completed / cancelled / error / running / parse error
    let start = now_ms();
    for (agent, terminal, expected) in [
        ("agent-0", Some("completed"), "ended"),
        ("agent-1", Some("cancelled"), "ended"),
        ("agent-2", Some("error"), "ended"),
        ("agent-3", None, "running"),
    ] {
        write_lifecycle(&paths, sid, agent, start, terminal);
        let wire = list_agent_wires(&paths, sid)
            .into_iter()
            .find(|w| w.agent_id == agent)
            .unwrap();
        let lifecycle = read_agent_lifecycle(&wire);
        assert_eq!(lifecycle.state.as_str(), expected, "agent={agent}");
        assert!(!lifecycle.parse_error);
        if terminal.is_some() {
            assert!(lifecycle.last_terminal > lifecycle.last_start);
        } else {
            assert_eq!(lifecycle.last_terminal, 0.0);
            assert!(lifecycle.last_start > 0.0);
        }
    }
    let sid_bad = "session_parse_error";
    write_text(
        &agent_wire(&paths, sid_bad, "agent-x"),
        "{\"type\":\"agent.turn.started\",\"time\":5}\nnot-json\n",
    );
    let bad_wire = list_agent_wires(&paths, sid_bad)
        .into_iter()
        .next()
        .unwrap();
    let bad_lifecycle = read_agent_lifecycle(&bad_wire);
    assert_eq!(bad_lifecycle.state.as_str(), "unknown");
    assert!(bad_lifecycle.parse_error);

    // call proofs + termination: background Agent call whose agent completed
    let sid3 = "session_agent_calls";
    write_text(&agent_wire(&paths, sid3, "main"), "");
    let call_time = now_ms() - 5000;
    append_line(
        &agent_wire(&paths, sid3, "main"),
        &json!({"type": "context.append_loop_event", "agentId": "main", "time": call_time,
            "event": {"type": "tool.call", "toolCallId": "call_1", "name": "Agent",
                "args": {"subagent_type": "coder", "run_in_background": true}}}),
    );
    append_line(
        &agent_wire(&paths, sid3, "main"),
        &json!({"type": "context.append_loop_event", "agentId": "main", "time": call_time + 1002,
            "event": {"type": "tool.result", "toolCallId": "call_1",
                "result": {"output": "agent_id=agent-0\nstatus=completed", "isError": false}}}),
    );
    write_lifecycle(&paths, sid3, "agent-0", call_time, Some("completed"));
    let proofs = read_agent_call_proofs(&paths, sid3);
    assert!(proofs.complete);
    assert_eq!(proofs.calls.len(), 1);
    assert_eq!(proofs.calls[0].id, "call_1");
    assert!(proofs.calls[0].background);
    assert!(proofs.calls[0].resume.is_none());
    let result = proofs.calls[0].result.as_ref().unwrap();
    assert!(!result.is_error);
    assert_eq!(result.agent_ids, vec!["agent-0"]);
    let proof = inspect_subagent_termination(&paths, sid3);
    assert!(proof.complete);
    assert!(!proof.pending);
    assert!(proof.running.is_empty());
    assert!(proof.unknown.is_empty());
    assert_eq!(proof.latest_terminal_at, (call_time + 1002) as f64);
    let agent0 = proof
        .agents
        .iter()
        .find(|a| a.agent_id == "agent-0")
        .unwrap();
    assert_eq!(agent0.state.as_str(), "ended");
    assert_eq!(agent0.last_terminal, (call_time + 1002) as f64);

    // reconcile markers: proven -> recovered names, marker removed, last_seen updated
    let mut state = State::empty();
    let mut sess3 = Session::default();
    sess3
        .subagents
        .insert("coder".into(), json!({"started_at": call_time}));
    state.sessions.insert(sid3.to_string(), sess3);
    let reconcile_now = now_ms() + 10;
    let names = reconcile_subagent_markers(&paths, &mut state, sid3, reconcile_now);
    assert_eq!(names, vec!["coder"]);
    assert!(!state.sessions[sid3].subagents.contains_key("coder"));
    assert_eq!(
        state.sessions[sid3].get_extra("subagent_last_seen"),
        Some(&json!(reconcile_now))
    );
    // reconcile with no markers -> empty
    assert!(reconcile_subagent_markers(&paths, &mut state, sid3, reconcile_now).is_empty());

    // pending call (no result, no resume) keeps the marker blocked
    let sid4 = "session_agent_pending";
    write_text(&agent_wire(&paths, sid4, "main"), "");
    append_line(
        &agent_wire(&paths, sid4, "main"),
        &json!({"type": "context.append_loop_event", "agentId": "main", "time": now_ms(),
            "event": {"type": "tool.call", "toolCallId": "call_p", "name": "Agent",
                "args": {"subagent_type": "coder"}}}),
    );
    let mut state4 = State::empty();
    let mut sess4 = Session::default();
    sess4
        .subagents
        .insert("coder".into(), json!({"started_at": now_ms()}));
    state4.sessions.insert(sid4.to_string(), sess4);
    assert!(reconcile_subagent_markers(&paths, &mut state4, sid4, now_ms()).is_empty());
    assert!(state4.sessions[sid4].subagents.contains_key("coder"));
    let proof4 = inspect_subagent_termination(&paths, sid4);
    assert!(proof4.pending);

    // resume path: no result, resume agent already terminated
    let sid5 = "session_agent_resume";
    write_text(&agent_wire(&paths, sid5, "main"), "");
    let resume_time = now_ms() - 3000;
    append_line(
        &agent_wire(&paths, sid5, "main"),
        &json!({"type": "context.append_loop_event", "agentId": "main", "time": resume_time,
            "event": {"type": "tool.call", "toolCallId": "call_r", "name": "Agent",
                "args": {"subagent_type": "coder", "resume": "agent-7"}}}),
    );
    write_lifecycle(&paths, sid5, "agent-7", resume_time, Some("completed"));
    let proof5 = inspect_subagent_termination(&paths, sid5);
    assert!(!proof5.pending, "resume with terminated agent is terminal");
    assert!(proof5.latest_terminal_at >= (resume_time + 1000) as f64);
    let agent7 = proof5
        .agents
        .iter()
        .find(|a| a.agent_id == "agent-7")
        .unwrap();
    assert_eq!(agent7.state.as_str(), "ended");

    // isError result is terminal at result time
    let sid6 = "session_agent_error_result";
    write_text(&agent_wire(&paths, sid6, "main"), "");
    let err_time = now_ms() - 4000;
    append_line(
        &agent_wire(&paths, sid6, "main"),
        &json!({"type": "context.append_loop_event", "agentId": "main", "time": err_time,
            "event": {"type": "tool.call", "toolCallId": "call_e", "name": "AgentSwarm",
                "args": {"subagent_type": "coder", "run_in_background": true}}}),
    );
    append_line(
        &agent_wire(&paths, sid6, "main"),
        &json!({"type": "context.append_loop_event", "agentId": "main", "time": err_time + 500,
            "event": {"type": "tool.result", "toolCallId": "call_e",
                "result": {"output": "failed", "isError": true}}}),
    );
    write_lifecycle(&paths, sid6, "agent-z", err_time, None);
    let proof6 = inspect_subagent_termination(&paths, sid6);
    assert!(!proof6.pending);
    assert_eq!(proof6.latest_terminal_at, (err_time + 500) as f64);
    assert!(
        !proof6.running.is_empty(),
        "agent-z keeps running without terminal evidence"
    );

    // parse error in main wire marks proofs incomplete
    let sid7 = "session_bad_main";
    write_text(&agent_wire(&paths, sid7, "main"), "not json\n");
    let proofs7 = read_agent_call_proofs(&paths, sid7);
    assert!(!proofs7.complete);
    assert!(proofs7.calls.is_empty());
    let proofs_none = read_agent_call_proofs(&paths, "session_missing");
    assert!(!proofs_none.complete);

    // runningSubagents: recent non-ended wire -> running; ended / stale -> skipped
    let sid8 = "session_running_wire";
    let running_start = now_ms();
    write_lifecycle(&paths, sid8, "agent-a", running_start, None);
    write_lifecycle(&paths, sid8, "agent-b", running_start, Some("completed"));
    let running = running_subagents(&paths, sid8, Some(&Session::default()), now_ms());
    assert_eq!(running.len(), 1);
    assert_eq!(running[0].agent_id, "agent-a");
    assert_eq!(running[0].source, "wire");
    // stale mtime -> skipped
    let old = SystemTime::now()
        - std::time::Duration::from_secs((SUBAGENT_WIRE_ACTIVE_MS as u64 / 1000) + 60);
    let wire_a = agent_wire(&paths, sid8, "agent-a");
    std::fs::OpenOptions::new()
        .write(true)
        .open(&wire_a)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let running_stale = running_subagents(&paths, sid8, Some(&Session::default()), now_ms());
    assert!(running_stale.is_empty());
    // markers take precedence
    let mut sess_marker = Session::default();
    sess_marker
        .subagents
        .insert("coder".into(), json!({"started_at": now_ms()}));
    let running_marker = running_subagents(&paths, sid8, Some(&sess_marker), now_ms());
    assert_eq!(running_marker.len(), 1);
    assert_eq!(running_marker[0].source, "marker");
}

// ---------------------------------------------------------------- caller matchers

#[test]
fn caller_matchers_and_find_recent_tool_call() {
    assert!(is_switch_tool_name(Some(&json!(
        "mcp__plugin-lighthouse_lighthouse-assistant__request_wi_7e90185c"
    ))));
    assert!(is_switch_tool_name(Some(&json!("REQUEST_WINDOW_SWITCH"))));
    assert!(!is_switch_tool_name(Some(&json!("defer_handoff"))));
    assert!(!is_switch_tool_name(None));
    assert!(!is_switch_tool_name(Some(&json!(5))));
    assert!(is_defer_tool_name(Some(&json!("mcp__x__DEFER_HANDOFF"))));
    assert!(!is_defer_tool_name(Some(&json!("adopt_handoff"))));
    assert!(is_adopt_tool_name(Some(&json!("mcp__x__adopt_handoff"))));
    assert!(!is_adopt_tool_name(Some(&json!("defer_handoff"))));

    let tmp = TempDir::new("caller");
    let paths = Paths::new(tmp.path());
    let sid = "session_caller";
    let now = now_ms();
    let switch = "mcp__plugin-lighthouse_lighthouse-assistant__request_wi_7e90185c";
    let defer = "mcp__plugin-lighthouse_lighthouse-assistant__defer_handoff";
    let adopt = "mcp__plugin-lighthouse_lighthouse-assistant__adopt_handoff";
    write_text(&agent_wire(&paths, sid, "main"), "");

    // matching switch call (trimmed prompt + dry_run true)
    append_line(
        &agent_wire(&paths, sid, "main"),
        &tool_call_record(
            switch,
            json!({"session_id": " session_caller ", "handoff_prompt": "  继续 B  ", "dry_run": true}),
            now - 1000,
        ),
    );
    // same prompt but dry_run false must not match dry_run true
    append_line(
        &agent_wire(&paths, sid, "main"),
        &tool_call_record(
            switch,
            json!({"session_id": sid, "handoff_prompt": "继续 B", "dry_run": false}),
            now - 900,
        ),
    );
    // stale (> 10 minutes) must not match
    append_line(
        &agent_wire(&paths, sid, "main"),
        &tool_call_record(
            switch,
            json!({"session_id": sid, "handoff_prompt": "继续 B", "dry_run": true}),
            now - 20 * 60 * 1000,
        ),
    );
    // unrelated tool name
    append_line(
        &agent_wire(&paths, sid, "main"),
        &tool_call_record(
            defer,
            json!({"session_id": sid, "handoff_prompt": "继续 B", "dry_run": true}),
            now,
        ),
    );
    let matcher = CallerMatcher::Switch {
        session_id: sid.into(),
        prompt: "继续 B".into(),
        dry_run: true,
    };
    let hit =
        find_recent_tool_call(&paths, sid, &matcher, 600_000.0, 2 * 1024 * 1024).expect("hit");
    assert_eq!(hit.agent_id, "main");
    assert_eq!(hit.time, (now - 1000) as f64);
    assert_eq!(hit.tool, Some(json!(switch)));
    assert!(hit.file.ends_with("wire.jsonl"));

    // prompt fallback: same length (UTF-16) and first 200 units
    let base = "x".repeat(200);
    let wire_prompt = format!("{base}AAAA");
    let service_prompt = format!("{base}BBBB");
    append_line(
        &agent_wire(&paths, sid, "main"),
        &tool_call_record(
            switch,
            json!({"session_id": sid, "handoff_prompt": wire_prompt, "dry_run": false}),
            now,
        ),
    );
    let fallback_matcher = CallerMatcher::Switch {
        session_id: sid.into(),
        prompt: service_prompt,
        dry_run: false,
    };
    let fallback_hit =
        find_recent_tool_call(&paths, sid, &fallback_matcher, 600_000.0, 2 * 1024 * 1024)
            .expect("fallback hit");
    assert_eq!(fallback_hit.time, now as f64);
    // different length with same prefix -> no match
    let longer_matcher = CallerMatcher::Switch {
        session_id: sid.into(),
        prompt: format!("{base}BBBBB"),
        dry_run: false,
    };
    assert!(
        find_recent_tool_call(&paths, sid, &longer_matcher, 600_000.0, 2 * 1024 * 1024).is_none()
    );

    // defer matcher: reason comparison only when reason_raw is Some
    append_line(
        &agent_wire(&paths, sid, "main"),
        &tool_call_record(defer, json!({"session_id": sid, "reason": "用户叫停"}), now),
    );
    let defer_ok = CallerMatcher::Defer {
        session_id: sid.into(),
        reason_raw: Some("用户叫停".into()),
        minutes_raw: None,
    };
    assert!(find_recent_tool_call(&paths, sid, &defer_ok, 600_000.0, 2 * 1024 * 1024).is_some());
    let defer_bad = CallerMatcher::Defer {
        session_id: sid.into(),
        reason_raw: Some("别的".into()),
        minutes_raw: None,
    };
    assert!(find_recent_tool_call(&paths, sid, &defer_bad, 600_000.0, 2 * 1024 * 1024).is_none());
    let defer_any = CallerMatcher::Defer {
        session_id: sid.into(),
        reason_raw: None,
        minutes_raw: None,
    };
    assert!(find_recent_tool_call(&paths, sid, &defer_any, 600_000.0, 2 * 1024 * 1024).is_some());

    // adopt matcher
    append_line(
        &agent_wire(&paths, sid, "main"),
        &tool_call_record(
            adopt,
            json!({"session_id": sid, "handoff_id": " h_1 "}),
            now,
        ),
    );
    let adopt_ok = CallerMatcher::Adopt {
        session_id: sid.into(),
        handoff_id: "h_1".into(),
    };
    assert!(find_recent_tool_call(&paths, sid, &adopt_ok, 600_000.0, 2 * 1024 * 1024).is_some());
    let adopt_bad = CallerMatcher::Adopt {
        session_id: sid.into(),
        handoff_id: "h_2".into(),
    };
    assert!(find_recent_tool_call(&paths, sid, &adopt_bad, 600_000.0, 2 * 1024 * 1024).is_none());

    // later time wins; same time keeps the first-seen agent (sorted: agent-2 before main)
    let sid2 = "session_caller_two_agents";
    append_line(
        &agent_wire(&paths, sid2, "main"),
        &tool_call_record(
            switch,
            json!({"session_id": sid2, "handoff_prompt": "P", "dry_run": true}),
            now - 500,
        ),
    );
    append_line(
        &agent_wire(&paths, sid2, "agent-2"),
        &tool_call_record(
            switch,
            json!({"session_id": sid2, "handoff_prompt": "P", "dry_run": true}),
            now - 100,
        ),
    );
    let m2 = CallerMatcher::Switch {
        session_id: sid2.into(),
        prompt: "P".into(),
        dry_run: true,
    };
    let hit2 = find_recent_tool_call(&paths, sid2, &m2, 600_000.0, 2 * 1024 * 1024).unwrap();
    assert_eq!(hit2.agent_id, "agent-2");
    // future record beyond clock skew allowance is ignored
    append_line(
        &agent_wire(&paths, sid2, "agent-3"),
        &tool_call_record(
            switch,
            json!({"session_id": sid2, "handoff_prompt": "P", "dry_run": true}),
            now + 120_000,
        ),
    );
    let hit3 = find_recent_tool_call(&paths, sid2, &m2, 600_000.0, 2 * 1024 * 1024).unwrap();
    assert_eq!(hit3.agent_id, "agent-2");
    let _ = load_state(&paths).ok();
}
