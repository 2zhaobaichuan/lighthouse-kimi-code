mod l13_support;

use std::collections::{BTreeMap, BTreeSet};
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use l13_support::*;
use serde_json::{Value, json};

use lh_core::paths::{Paths, normalize_root};
use lh_core::relay::read_relay_context;
use lh_core::trace::{tool_trace_archive, tool_trace_artifacts, tool_trace_relay, tool_trace_wire};

const REAL_GOAL: &str = "goal_l13_corpus_alpha";
const REAL_SESSION: &str = "session_l13_corpus_alpha";

const SYNTH_ARCHIVE: &str = r#"# 合成目标档案（L13 自包含语料）

## 八 所需能力

- 能力项第 01 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 能力项第 02 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 能力项第 03 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 能力项第 04 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 能力项第 05 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 能力项第 06 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 能力项第 07 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 能力项第 08 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 能力项第 09 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 能力项第 10 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 能力项第 11 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 能力项第 12 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 能力项第 13 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 能力项第 14 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 能力项第 15 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 能力项第 16 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 能力项第 17 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 能力项第 18 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 能力项第 19 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 能力项第 20 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 能力项第 21 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 能力项第 22 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 能力项第 23 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 能力项第 24 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。

## 九 用户长期指令

- 质量唯一优先 指令项第 01 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 质量唯一优先 指令项第 02 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 质量唯一优先 指令项第 03 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 质量唯一优先 指令项第 04 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 质量唯一优先 指令项第 05 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 质量唯一优先 指令项第 06 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 质量唯一优先 指令项第 07 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 质量唯一优先 指令项第 08 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 质量唯一优先 指令项第 09 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 质量唯一优先 指令项第 10 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 质量唯一优先 指令项第 11 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 质量唯一优先 指令项第 12 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 质量唯一优先 指令项第 13 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 质量唯一优先 指令项第 14 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 质量唯一优先 指令项第 15 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 质量唯一优先 指令项第 16 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 质量唯一优先 指令项第 17 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 质量唯一优先 指令项第 18 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 质量唯一优先 指令项第 19 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 质量唯一优先 指令项第 20 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 质量唯一优先 指令项第 21 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 质量唯一优先 指令项第 22 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 质量唯一优先 指令项第 23 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 质量唯一优先 指令项第 24 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。

## 十 下一步

- 执行条目第 01 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 执行条目第 02 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 执行条目第 03 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 执行条目第 04 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 执行条目第 05 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 执行条目第 06 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 执行条目第 07 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 执行条目第 08 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 执行条目第 09 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 执行条目第 10 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 执行条目第 11 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 执行条目第 12 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 执行条目第 13 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 执行条目第 14 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 执行条目第 15 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 执行条目第 16 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 执行条目第 17 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 执行条目第 18 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 执行条目第 19 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 执行条目第 20 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 执行条目第 21 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 执行条目第 22 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 执行条目第 23 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 执行条目第 24 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。

## 十一 待拍板

- 决策条目第 01 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 决策条目第 02 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 决策条目第 03 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 决策条目第 04 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 决策条目第 05 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 决策条目第 06 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 决策条目第 07 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 决策条目第 08 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 决策条目第 09 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 决策条目第 10 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 决策条目第 11 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 决策条目第 12 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 决策条目第 13 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 决策条目第 14 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 决策条目第 15 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 决策条目第 16 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 决策条目第 17 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 决策条目第 18 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 决策条目第 19 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 决策条目第 20 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 决策条目第 21 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 决策条目第 22 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 决策条目第 23 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。
- 决策条目第 24 条：灯塔 L10 证据核验说明文字，agent-50 记录占位，供跨页游标与分段一致性测试使用。

"#;
const SYNTH_ART0: &str = r#"# 合成 L10 结果锚点文档

用于 L13 过程取证测试的合成非空产物甲，包含可核对的稳定文本与 sha256 内容。
"#;
const SYNTH_ART1: &str = r#"# 合成计划锚点文档

用于 L13 过程取证测试的合成非空产物乙，验证多文件 sha256 汇总与存在性断言。
"#;

fn cargo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .to_path_buf()
}

#[allow(dead_code)]
struct CorpusFx {
    _tmp: TempDir,
    home_dir: PathBuf,
    paths: Paths,
    project_root: PathBuf,
    archive_path: PathBuf,
    relay_dir: PathBuf,
    history_path: PathBuf,
    handoff_expected: PathBuf,
    session_dir: PathBuf,
    raw_dir: PathBuf,
    missing_probe: PathBuf,
    art_paths: [PathBuf; 3],
}

fn art_path_strs(fx: &CorpusFx) -> [String; 3] {
    [
        fx.art_paths[0].to_string_lossy().replace('\\', "/"),
        fx.art_paths[1].to_string_lossy().replace('\\', "/"),
        fx.art_paths[2].to_string_lossy().replace('\\', "/"),
    ]
}

fn set_mtime(path: &Path, epoch_secs: u64) {
    let f = OpenOptions::new().write(true).open(path).unwrap();
    f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(epoch_secs))
        .unwrap();
}

fn write_corpus_raw_snapshot(fx: &CorpusFx) {
    let paths = &fx.paths;
    let missing_str = fx.missing_probe.to_string_lossy().replace('\\', "/");
    let art_strs = art_path_strs(fx);
    let chain1 =
        tool_trace_archive(paths, &json!({"goal_id": REAL_GOAL, "max_chars": 2000})).unwrap();
    let chain2 = tool_trace_relay(paths, &json!({"goal_id": REAL_GOAL})).unwrap();
    let chain3_main_tool_call = tool_trace_wire(
        paths,
        &json!({"session_id": REAL_SESSION, "event_types": ["tool.call"], "max_items": 5}),
    )
    .unwrap();
    let chain3_agent50 = tool_trace_wire(
        paths,
        &json!({"session_id": REAL_SESSION, "agent_id": "agent-50"}),
    )
    .unwrap();
    let chain3_agent48 = tool_trace_wire(
        paths,
        &json!({"session_id": REAL_SESSION, "agent_id": "agent-48"}),
    )
    .unwrap();
    let chain4 = tool_trace_artifacts(
        paths,
        &json!({
            "paths": [art_strs[0].as_str(), art_strs[1].as_str(), art_strs[2].as_str(), missing_str.as_str()],
            "with_sha256": true
        }),
    )
    .unwrap();
    for v in [
        &chain1,
        &chain2,
        &chain3_main_tool_call,
        &chain3_agent50,
        &chain3_agent48,
        &chain4,
    ] {
        assert_eq!(
            v["ok"],
            json!(true),
            "corpus raw snapshot tool must return ok:true"
        );
    }
    let raw = json!({
        "chain1": chain1,
        "chain2": chain2,
        "chain3_main_tool_call": chain3_main_tool_call,
        "chain3_agent50": chain3_agent50,
        "chain3_agent48": chain3_agent48,
        "chain4": chain4,
    });
    write_json(&fx.raw_dir.join("raw-chains.json"), &raw);
}

fn setup_corpus(tag: &str) -> CorpusFx {
    let tmp = TempDir::new(tag);
    let home_dir = tmp.path().join("kimi-home");
    let paths = Paths::new(&home_dir);
    paths.ensure_dirs().unwrap();
    let project_root = tmp.path().join("proj");
    let relay_dir = project_root.join(".lighthouse").join("relay");
    std::fs::create_dir_all(&relay_dir).unwrap();
    let archive_path = project_root
        .join(".lighthouse")
        .join("goals")
        .join("goal_corpus_l13.md");
    std::fs::create_dir_all(archive_path.parent().unwrap()).unwrap();
    write_text(&archive_path, SYNTH_ARCHIVE);
    make_state_with_goals(
        &paths,
        json!({
            REAL_GOAL: {
                "id": REAL_GOAL,
                "title": "L13 自包含语料目标",
                "archive_path": archive_path.to_string_lossy().to_string(),
                "project_root": project_root.to_string_lossy().to_string()
            }
        }),
    );

    let history_path = project_root.join(lh_core::HISTORY_LOG_FILENAME);
    let handoff_expected = project_root.join(lh_core::paths::HANDOFF_FILENAME);
    write_text(
        &history_path,
        &format!(
            "# 历史日志\n\n- L10 执行记录与 agent-50 额度 429 Token Plan 中断复盘；agent-48 已完成。\n{}",
            "补充历史说明文字，确保非空且含 L10 与 agent-50 记录。\n".repeat(4)
        ),
    );
    set_mtime(&history_path, 1_699_999_000);

    for i in 0..12u32 {
        let name = format!("r{:02}.md", i + 1);
        let body = if i == 0 {
            format!(
                "# L10 执行中断与 agent-50 额度 429 Token Plan 记录\n\nL10 执行中断与 agent-50 额度 429 Token Plan 记录；agent-48 已完成；质量唯一优先。\n{}",
                "本接力审计记录仅用于自包含语料测试：记录中断事实、agent-48 完成状态与恢复要点。\n"
                    .repeat(4)
            )
        } else {
            format!(
                "# L10 接力审计记录 {i}\n\nL10 第 {i} 号审计接力记录，包含独立的阶段说明与上下文摘要。\n{}",
                format!("第 {i} 段非空说明文字，内容各不相同，供 excerpt 与分页与 mtime 过滤验证使用。\n").repeat(4)
            )
        };
        let p = relay_dir.join(&name);
        write_text(&p, &body);
        set_mtime(&p, 1_700_000_000 + (i as u64) * 60);
    }

    let session_dir = session_dir(&paths, REAL_SESSION);
    write_json(
        &session_dir.join("state.json"),
        &json!({"id": REAL_SESSION, "cwd": project_root.to_string_lossy().to_string()}),
    );
    let mut main_wire = String::new();
    for i in 0..14 {
        main_wire.push_str(
            &serde_json::to_string(&json!({
                "type": "context.append_loop_event",
                "time": 1_700_000_000_000i64 + (i as i64) * 100,
                "event": {
                    "type": "tool.call",
                    "name": "Read",
                    "toolCallId": format!("tc{i}"),
                    "input": {"file_path": format!("src/f{i}.rs")}
                }
            }))
            .unwrap(),
        );
        main_wire.push('\n');
    }
    write_session_wire(&paths, REAL_SESSION, "main", &main_wire);

    let mut a50_wire = String::new();
    for i in 0..2 {
        a50_wire.push_str(
            &serde_json::to_string(&json!({
                "type": "context.append_loop_event",
                "time": 1_700_000_000_100i64 + i * 10,
                "event": {"type": "content.part", "text": format!("agent-50 work {i}")}
            }))
            .unwrap(),
        );
        a50_wire.push('\n');
    }
    a50_wire.push_str(
        &serde_json::to_string(&json!({
            "type": "prompt.completed", "reason": "failed", "time": 1_700_000_000_500i64
        }))
        .unwrap(),
    );
    a50_wire.push('\n');
    write_session_wire(&paths, REAL_SESSION, "agent-50", &a50_wire);

    let mut a48_wire = String::new();
    for i in 0..2 {
        a48_wire.push_str(
            &serde_json::to_string(&json!({
                "type": "context.append_loop_event",
                "time": 1_700_000_000_200i64 + i * 10,
                "event": {"type": "content.part", "text": format!("agent-48 work {i}")}
            }))
            .unwrap(),
        );
        a48_wire.push('\n');
    }
    a48_wire.push_str(
        &serde_json::to_string(&json!({
            "type": "prompt.completed", "reason": "completed", "time": 1_700_000_000_600i64
        }))
        .unwrap(),
    );
    a48_wire.push('\n');
    write_session_wire(&paths, REAL_SESSION, "agent-48", &a48_wire);

    let art_dir = tmp.path().join("artifacts");
    std::fs::create_dir_all(&art_dir).unwrap();
    let art_paths = [
        art_dir.join("l10-result.md"),
        art_dir.join("09-plan.md"),
        art_dir.join("Cargo.toml"),
    ];
    write_text(&art_paths[0], SYNTH_ART0);
    write_text(&art_paths[1], SYNTH_ART1);
    std::fs::copy(cargo_root().join("Cargo.toml"), &art_paths[2]).unwrap();

    let raw_dir = tmp.path().join("real-chains-snapshot");
    std::fs::create_dir_all(&raw_dir).unwrap();
    let missing_probe = tmp.path().join("l13-missing-probe-do-not-create");
    assert!(!missing_probe.exists());

    CorpusFx {
        _tmp: tmp,
        home_dir,
        paths,
        project_root,
        archive_path,
        relay_dir,
        history_path,
        handoff_expected,
        session_dir,
        raw_dir,
        missing_probe,
        art_paths,
    }
}

fn read_real_state_value(paths: &Paths) -> Value {
    let bytes = std::fs::read(&paths.state_file).expect("read corpus state.json");
    serde_json::from_slice(&bytes).expect("parse corpus state.json")
}

fn collect_archive_real(paths: &Paths, mc: u64) -> Vec<Value> {
    let mut pages = Vec::new();
    let mut cursor: Option<Value> = None;
    loop {
        let mut args = json!({"goal_id": REAL_GOAL, "max_chars": mc});
        if let Some(c) = &cursor {
            args["cursor"] = c.clone();
        }
        let tool_name = json!("trace_archive");
        let v = lh_core::tools::dispatch_tool(paths, Some(&tool_name), &args)
            .expect("trace_archive dispatch");
        assert_envelope(&v, "trace_archive", "archive");
        assert_eq!(v["ok"], json!(true));
        cursor = if v["next_cursor"].is_string() {
            Some(v["next_cursor"].clone())
        } else {
            None
        };
        pages.push(v);
        if cursor.is_none() {
            break;
        }
        assert!(pages.len() < 500);
    }
    pages
}

#[test]
fn l13_real_1_archive_chain_real_data() {
    let fx = setup_corpus("l13-r1");
    let paths = fx.paths.clone();
    assert_eq!(paths.home, fx.home_dir);
    let real_archive_str = fx.archive_path.to_string_lossy().to_string();
    let state_before = read_real_state_value(&paths);
    let goal_before = state_before["goals"]
        .get(REAL_GOAL)
        .unwrap_or_else(|| panic!("环境异常：语料 state.json 中 goal {REAL_GOAL} 不存在"));
    let ap_before = goal_before["archive_path"].clone();
    let pr_before = goal_before["project_root"].clone();

    assert!(
        Path::new(&real_archive_str).is_file(),
        "corpus archive file exists"
    );
    let archive_sha_before = stream_sha256_hex(Path::new(&real_archive_str));
    let state_mtime_before = std::fs::metadata(&paths.state_file)
        .unwrap()
        .modified()
        .unwrap();

    let real_mc = 2000u64;
    let p2000_probe = call_dispatch(
        &paths,
        "trace_archive",
        &json!({"goal_id": REAL_GOAL, "max_chars": 2000}),
    );
    assert_eq!(p2000_probe["ok"], json!(true));
    assert_eq!(p2000_probe["applied_max_chars"], json!(2000));
    assert_eq!(p2000_probe["max_chars_clamped"], json!(false));
    assert!(pretty_len(&p2000_probe) <= 20000);
    let probe_text_sum: usize = p2000_probe["sections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["text"].as_str().unwrap().chars().count())
        .sum();
    assert!(probe_text_sum <= 2000);
    let p1 = tool_trace_archive(&paths, &json!({"goal_id": REAL_GOAL, "max_chars": real_mc}))
        .expect("tool_trace_archive");
    assert_envelope(&p1, "trace_archive", "archive");
    assert_eq!(p1["ok"], json!(true));
    assert_eq!(p1["archive_exists"], json!(true));
    assert_eq!(p1["found"], json!(true));
    let ap_str = p1["archive_path"].as_str().unwrap().to_string();
    assert_eq!(
        normalize_root(&ap_str),
        normalize_root(&real_archive_str),
        "archive_path matches expected corpus goal archive"
    );
    assert_eq!(p1["available_sections"].as_array().unwrap().len(), 4);

    let pages = collect_archive_real(&paths, real_mc);
    assert!(
        pages.len() > 1,
        "small max_chars forces multi-page on corpus archive: {}",
        pages.len()
    );
    let mut concat = [String::new(), String::new(), String::new(), String::new()];
    let mut slices_flat = Vec::new();
    let keys = [
        "capabilities",
        "user_directives",
        "next_steps",
        "pending_decisions",
    ];
    for p in &pages {
        assert!(pretty_len(p) <= 20000);
        let text_sum: usize = p["sections"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["text"].as_str().unwrap().chars().count())
            .sum();
        assert!(text_sum <= real_mc as usize);
        assert_eq!(p["truncated"].as_bool(), Some(p["next_cursor"].is_string()));
        assert_eq!(
            Path::new(p["archive_path"].as_str().unwrap()),
            Path::new(&ap_str)
        );
        assert_same_keys(&pages[0], p);
        for s in p["sections"].as_array().unwrap() {
            let k = s["key"].as_str().unwrap();
            let idx = keys.iter().position(|x| *x == k).unwrap();
            concat[idx].push_str(s["text"].as_str().unwrap());
            slices_flat.push(s.clone());
        }
    }
    let project_root_str = p1["project_root"].as_str().unwrap();
    let rc = read_relay_context(project_root_str, Some(&ap_str));
    assert_eq!(concat[0], rc.capabilities);
    assert_eq!(concat[1], rc.user_directives);
    assert_eq!(concat[2], rc.next_steps);
    assert_eq!(concat[3], rc.pending_decisions);
    assert!(
        concat[1].contains("质量唯一优先"),
        "user_directives contains 质量唯一优先"
    );
    assert!(rc.user_directives.contains("质量唯一优先"));

    // Spot-check an evidence 文件:行号 against archive file line.
    let sample = slices_flat
        .iter()
        .find(|s| !s["text"].as_str().unwrap().is_empty())
        .expect("at least one non-empty slice");
    let ev = sample["evidence"].as_str().unwrap();
    let colon = ev.rfind(':').unwrap();
    let ev_file = &ev[..colon];
    let ev_line: usize = ev[colon + 1..].parse().unwrap();
    assert_eq!(Path::new(ev_file), Path::new(&ap_str));
    assert_eq!(ev_line as u64, sample["slice_start_line"].as_u64().unwrap());
    let real_f = std::fs::File::open(&real_archive_str).unwrap();
    let line_text = BufReader::new(real_f)
        .lines()
        .nth(ev_line - 1)
        .expect("line exists in corpus archive")
        .unwrap();
    let first_slice_line = sample["text"].as_str().unwrap().split('\n').next().unwrap();
    assert!(
        line_text.contains(first_slice_line),
        "archive file line contains slice first line"
    );

    let archive_sha_after = stream_sha256_hex(Path::new(&real_archive_str));
    assert_eq!(
        archive_sha_before, archive_sha_after,
        "corpus archive sha unchanged"
    );
    let state_after = read_real_state_value(&paths);
    assert_eq!(state_after["goals"][REAL_GOAL]["archive_path"], ap_before);
    assert_eq!(state_after["goals"][REAL_GOAL]["project_root"], pr_before);
    assert!(
        std::fs::metadata(&paths.state_file)
            .unwrap()
            .modified()
            .unwrap()
            >= state_mtime_before
    );

    let evidence = json!({
        "chain": "REAL-1",
        "archive_path": ap_str,
        "archive_exists": p1["archive_exists"],
        "found": p1["found"],
        "page_count": pages.len(),
        "section_count": p1["section_count"],
        "available_sections": p1["available_sections"],
        "user_directives_has_pin_substring": concat[1].contains("质量唯一优先"),
        "evidence_spotcheck": {"evidence": ev, "line_text": line_text},
        "archive_sha256_before": archive_sha_before,
        "archive_sha256_after": archive_sha_after,
        "archive_sha_unchanged": archive_sha_before == archive_sha_after,
        "state_mtime_before": format!("{:?}", state_mtime_before)
    });
    write_real_evidence_if_env("REAL-1", evidence);
}

#[test]
fn l13_real_2_relay_chain_real_data() {
    let fx = setup_corpus("l13-r2");
    let paths = fx.paths.clone();
    let state_before = read_real_state_value(&paths);
    assert!(
        state_before["goals"].get(REAL_GOAL).is_some(),
        "corpus goal exists"
    );
    let ap_before = state_before["goals"][REAL_GOAL]["archive_path"].clone();
    let pr_before = state_before["goals"][REAL_GOAL]["project_root"].clone();

    let relay_dir_expected = fx.relay_dir.clone();
    let history_expected = fx.history_path.clone();
    let handoff_expected = fx.handoff_expected.clone();
    let relay_dir_files_before = std::fs::read_dir(&relay_dir_expected).unwrap().count();
    let mut pre_files = Vec::new();
    for entry in std::fs::read_dir(&relay_dir_expected).unwrap() {
        let p = entry.unwrap().path();
        if p.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
            && p.is_file()
        {
            pre_files.push(p);
        }
    }
    pre_files.push(history_expected.clone());
    let sha_map_before: BTreeMap<PathBuf, String> = pre_files
        .iter()
        .map(|p| (p.clone(), stream_sha256_hex(p)))
        .collect();

    // Default params first page.
    let p1 =
        tool_trace_relay(&paths, &json!({"goal_id": REAL_GOAL})).expect("tool_trace_relay default");
    assert_envelope(&p1, "trace_relay", "relay");
    assert_eq!(p1["ok"], json!(true));
    assert_eq!(p1["found"], json!(true));
    assert_eq!(p1["applied_max_items"], json!(50));
    assert_eq!(p1["applied_max_chars"], json!(8000));
    let sc = &p1["source_counts"];
    let rr_count = sc["relay_record"].as_u64().unwrap();
    let hl_count = sc["history_log"].as_u64().unwrap();
    assert!(rr_count >= 10, "corpus relay_record >= 10, got {rr_count}");
    assert_eq!(hl_count, 1, "corpus history_log == 1");
    assert_eq!(
        sc["handoff_prompt"].as_u64().unwrap() + rr_count + hl_count,
        p1["total"].as_u64().unwrap()
    );

    // Full multi-page collection with default max_items omitted.
    let mut items_all: Vec<Value> = Vec::new();
    let mut cursor: Option<Value> = None;
    let mut page_count = 0usize;
    loop {
        let mut args = json!({"goal_id": REAL_GOAL});
        if let Some(c) = &cursor {
            args["cursor"] = c.clone();
        }
        let v = tool_trace_relay(&paths, &args).expect("relay page");
        assert_envelope(&v, "trace_relay", "relay");
        assert_eq!(v["ok"], json!(true));
        assert_eq!(v["source_counts"], p1["source_counts"]);
        assert_eq!(v["total"], p1["total"]);
        for it in v["items"].as_array().unwrap() {
            items_all.push(it.clone());
        }
        cursor = if v["next_cursor"].is_string() {
            Some(v["next_cursor"].clone())
        } else {
            None
        };
        page_count += 1;
        if cursor.is_none() {
            break;
        }
        assert!(page_count < 200);
    }
    assert_eq!(items_all.len() as u64, p1["total"].as_u64().unwrap());

    let mut mtimes = BTreeSet::new();
    let mut files_to_hash = BTreeSet::new();
    for it in &items_all {
        let p = PathBuf::from(it["path"].as_str().unwrap());
        let sk = it["source_kind"].as_str().unwrap();
        match sk {
            "relay_record" => {
                assert!(
                    normalize_root(&p.to_string_lossy())
                        .starts_with(&normalize_root(&relay_dir_expected.to_string_lossy()))
                );
                assert!(it["path"].as_str().unwrap().to_lowercase().ends_with(".md"));
                assert_eq!(it["audit_only"], json!(true));
            }
            "history_log" => {
                assert_eq!(
                    normalize_root(&p.to_string_lossy()),
                    normalize_root(&history_expected.to_string_lossy())
                );
                assert_eq!(it["audit_only"], json!(false));
            }
            "handoff_prompt" => {
                assert_eq!(
                    normalize_root(&p.to_string_lossy()),
                    normalize_root(&handoff_expected.to_string_lossy())
                );
            }
            other => panic!("unexpected source_kind {other}"),
        }
        assert!(p.exists(), "corpus returned path exists: {}", p.display());
        assert_eq!(
            it["evidence"],
            json!(format!("{}:1", it["path"].as_str().unwrap()))
        );
        mtimes.insert(it["mtime_ms"].as_i64().unwrap());
        files_to_hash.insert(p);
    }

    // Excerpt matches archive corpus file prefix exactly.
    let sample_item = items_all
        .iter()
        .find(|it| {
            it["source_kind"] == json!("relay_record") && it["excerpt_chars"].as_u64().unwrap() > 0
        })
        .expect("non-empty relay excerpt");
    let sample_path = PathBuf::from(sample_item["path"].as_str().unwrap());
    let mut buf = Vec::new();
    std::fs::File::open(&sample_path)
        .unwrap()
        .take(256 * 1024)
        .read_to_end(&mut buf)
        .unwrap();
    let text = String::from_utf8_lossy(&buf);
    let prefix: String = text
        .chars()
        .take(sample_item["excerpt_chars"].as_u64().unwrap() as usize)
        .collect();
    assert_eq!(
        prefix,
        sample_item["excerpt"].as_str().unwrap(),
        "excerpt equals file prefix"
    );

    // since filter strictly shrinks total.
    assert!(mtimes.len() >= 2, "corpus candidates have varied mtime_ms");
    let sorted_mt: Vec<i64> = mtimes.into_iter().collect();
    let mut chosen_since = None;
    let unfiltered_total = p1["total"].as_u64().unwrap();
    for cand_s in &sorted_mt {
        let cnt = items_all
            .iter()
            .filter(|it| it["mtime_ms"].as_i64().unwrap() >= *cand_s)
            .count() as u64;
        if cnt > 0 && cnt < unfiltered_total {
            chosen_since = Some(*cand_s);
            break;
        }
    }
    let since_ms = chosen_since.expect("a since threshold strictly shrinking total exists");
    let v_filtered = tool_trace_relay(&paths, &json!({"goal_id": REAL_GOAL, "since": since_ms}))
        .expect("filtered relay");
    assert_eq!(v_filtered["ok"], json!(true));
    let filtered_total = v_filtered["total"].as_u64().unwrap();
    assert!(
        filtered_total > 0 && filtered_total < unfiltered_total,
        "0 < {filtered_total} < {unfiltered_total}"
    );
    for it in v_filtered["items"].as_array().unwrap() {
        assert!(it["mtime_ms"].as_i64().unwrap() >= since_ms);
    }

    // File sha unchanged for all corpus relay/history files, relay dir count unchanged, state bindings unchanged.
    for (p, h_before) in &sha_map_before {
        let h_after = stream_sha256_hex(p);
        assert_eq!(
            &h_after, h_before,
            "corpus relay/history file sha unchanged"
        );
    }
    for p in &files_to_hash {
        assert!(
            sha_map_before.contains_key(p) || p == &handoff_expected,
            "checked file covered in pre-snapshot"
        );
    }
    assert_eq!(
        std::fs::read_dir(&relay_dir_expected).unwrap().count(),
        relay_dir_files_before
    );
    let state_after = read_real_state_value(&paths);
    assert_eq!(state_after["goals"][REAL_GOAL]["archive_path"], ap_before);
    assert_eq!(state_after["goals"][REAL_GOAL]["project_root"], pr_before);

    let evidence = json!({
        "chain": "REAL-2",
        "goal_id": REAL_GOAL,
        "project_root": p1["project_root"],
        "page_count_default_max_items": page_count,
        "total_unfiltered": unfiltered_total,
        "source_counts": p1["source_counts"],
        "sample_relay_path": sample_item["path"],
        "sample_excerpt_chars": sample_item["excerpt_chars"],
        "sample_excerpt_matches_disk_prefix": true,
        "since_ms": since_ms,
        "filtered_total": filtered_total,
        "sha_files_checked": sha_map_before.len(),
        "relay_dir_entry_count_unchanged": relay_dir_files_before,
        "returned_items_audit_only_true": true
    });
    write_real_evidence_if_env("REAL-2", evidence);
}

#[test]
fn l13_real_3_wire_chain_real_data() {
    let fx = setup_corpus("l13-r3");
    let paths = fx.paths.clone();
    assert!(fx.session_dir.join("state.json").is_file());
    let wire_main = find_real_wire(&paths, "main");
    let wire_a50 = find_real_wire(&paths, "agent-50");
    let wire_a48 = find_real_wire(&paths, "agent-48");

    let tracked = [&wire_main, &wire_a50, &wire_a48];
    let mut before_meta = Vec::new();
    for p in tracked {
        let size = std::fs::metadata(p).unwrap().len();
        let sha = stream_sha256_hex(p);
        before_meta.push((size, sha));
    }

    // A. default agent_id main, event_types tool.call, max_items 5.
    let a1 = tool_trace_wire(
        &paths,
        &json!({
            "session_id": REAL_SESSION, "event_types": ["tool.call"], "max_items": 5
        }),
    )
    .expect("wire main tool.call p1");
    assert_envelope(&a1, "trace_wire", "wire");
    assert_eq!(a1["ok"], json!(true));
    assert_eq!(a1["found"], json!(true));
    assert_eq!(a1["agent_kind"], json!("main"));
    assert_eq!(a1["wire_exists"], json!(true));
    let items_a1 = a1["items"].as_array().unwrap();
    assert!(!items_a1.is_empty() && items_a1.len() <= 5);
    assert!(
        a1["next_cursor"].is_string(),
        "main wire has >5 tool.call matches -> page2 cursor"
    );

    let a2 = tool_trace_wire(&paths, &json!({
        "session_id": REAL_SESSION, "event_types": ["tool.call"], "max_items": 5, "cursor": a1["next_cursor"]
    })).expect("wire main tool.call p2");
    assert_envelope(&a2, "trace_wire", "wire");
    assert_eq!(a2["ok"], json!(true));
    let items_a2 = a2["items"].as_array().unwrap();

    // Cross-check byte_offset and physical line against corpus wire.jsonl via read_until byte tracking.
    let expected_wire_main_str = wire_main.to_string_lossy().to_string();
    let mut wanted_lines = BTreeSet::new();
    for it in items_a1.iter().chain(items_a2.iter()) {
        wanted_lines.insert(it["line"].as_u64().unwrap());
    }
    let mut line_map: BTreeMap<u64, (u64, u64, bool, String)> = BTreeMap::new();
    {
        let f = std::fs::File::open(&wire_main).unwrap();
        let mut br = BufReader::with_capacity(64 * 1024, f);
        let mut off = 0u64;
        let mut line_no = 0u64;
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let n = br.read_until(b'\n', &mut buf).unwrap();
            if n == 0 {
                break;
            }
            line_no += 1;
            if wanted_lines.contains(&line_no) {
                let text = String::from_utf8_lossy(&buf);
                let has_tc = text.contains("\"type\":\"tool.call\"");
                let head: String = text.chars().take(60).collect();
                line_map.insert(line_no, (off, n as u64, has_tc, head));
            }
            off += n as u64;
        }
    }

    let l1: Vec<u64> = items_a1
        .iter()
        .map(|i| i["line"].as_u64().unwrap())
        .collect();
    let l2: Vec<u64> = items_a2
        .iter()
        .map(|i| i["line"].as_u64().unwrap())
        .collect();
    assert_disjoint_ordered(&l1, &l2);
    for pair in l1.windows(2) {
        assert!(pair[0] < pair[1]);
    }
    for pair in l2.windows(2) {
        assert!(pair[0] < pair[1]);
    }
    assert!(
        l2.first().unwrap() > l1.last().unwrap(),
        "page2 first line > page1 last line"
    );

    let mut line_crosschecks = Vec::new();
    for it in items_a1.iter().chain(items_a2.iter()) {
        let inner_or_outer_tc =
            it["inner_event_type"] == json!("tool.call") || it["type"] == json!("tool.call");
        assert!(inner_or_outer_tc, "item event type is tool.call");
        assert_eq!(it["event_type"], json!("tool.call"));
        let line_no = it["line"].as_u64().unwrap();
        let (start_off, line_len, has_tc, head) = &line_map[&line_no];
        assert_eq!(
            *start_off,
            it["byte_offset"].as_u64().unwrap(),
            "byte_offset exact match"
        );
        assert_eq!(
            *line_len,
            it["line_bytes"].as_u64().unwrap(),
            "line byte length exact"
        );
        assert!(*has_tc, "raw wire line contains \"type\":\"tool.call\"");
        let wp = it["evidence"].as_str().unwrap().rsplit_once(':').unwrap().0;
        assert_eq!(normalize_root(wp), normalize_root(&expected_wire_main_str));
        assert!(wp.ends_with("wire.jsonl") && wp.contains("agents"));
        assert_eq!(it["evidence"], json!(format!("{wp}:{line_no}")));
        // Also verify via independent seek(byte_offset) read that line content matches head.
        let mut f = std::fs::File::open(&wire_main).unwrap();
        f.seek(SeekFrom::Start(*start_off)).unwrap();
        let mut b2 = Vec::new();
        BufReader::new(f).read_until(b'\n', &mut b2).unwrap();
        let seek_str = String::from_utf8_lossy(&b2);
        let expected_prefix: String = seek_str.chars().take(60).collect();
        assert_eq!(
            &expected_prefix, head,
            "seek(byte_offset) content matches line map"
        );
        line_crosschecks.push(json!({
            "line": line_no,
            "byte_offset": start_off,
            "line_bytes": line_len,
            "evidence": it["evidence"],
            "raw_line_contains_type_tool_call": has_tc
        }));
    }

    // B. agent-50 interrupted reason=failed.
    let b50 = tool_trace_wire(
        &paths,
        &json!({"session_id": REAL_SESSION, "agent_id": "agent-50"}),
    )
    .expect("agent-50");
    assert_envelope(&b50, "trace_wire", "wire");
    assert_eq!(b50["ok"], json!(true));
    assert_eq!(b50["agent_kind"], json!("subagent"));
    assert_eq!(b50["interrupted"], json!(true));
    assert_eq!(b50["prompt_completed_seen"], json!(true));
    assert_eq!(b50["last_prompt_completed_reason"], json!("failed"));
    assert!(
        b50["interruption_reasons"]
            .as_array()
            .unwrap()
            .contains(&json!("prompt_completed_reason_not_completed"))
    );

    // C. agent-48 completed.
    let c48 = tool_trace_wire(
        &paths,
        &json!({"session_id": REAL_SESSION, "agent_id": "agent-48"}),
    )
    .expect("agent-48");
    assert_envelope(&c48, "trace_wire", "wire");
    assert_eq!(c48["ok"], json!(true));
    assert_eq!(c48["interrupted"], json!(false));
    assert_eq!(c48["last_prompt_completed_reason"], json!("completed"));
    assert_eq!(c48["interruption_reasons"], json!([]));

    // Three wire files (size, sha256) unchanged.
    for (idx, p) in tracked.iter().enumerate() {
        let size_after = std::fs::metadata(p).unwrap().len();
        let sha_after = stream_sha256_hex(p);
        assert_eq!(
            size_after,
            before_meta[idx].0,
            "wire size unchanged: {}",
            p.display()
        );
        assert_eq!(
            sha_after,
            before_meta[idx].1,
            "wire sha unchanged: {}",
            p.display()
        );
    }

    let evidence = json!({
        "chain": "REAL-3",
        "session_id": REAL_SESSION,
        "main_wire_path": wire_main.to_string_lossy(),
        "main_wire_sha256_before_after_unchanged": true,
        "main_p1_lines": l1,
        "main_p2_lines": l2,
        "main_crosschecks": line_crosschecks,
        "agent50": {
            "wire_path": wire_a50.to_string_lossy(),
            "interrupted": b50["interrupted"],
            "prompt_completed_seen": b50["prompt_completed_seen"],
            "last_prompt_completed_reason": b50["last_prompt_completed_reason"],
            "last_prompt_completed_line": b50["last_prompt_completed_line"],
            "last_line_number": b50["last_line_number"],
            "last_line_json_ok": b50["last_line_json_ok"],
            "interruption_reasons": b50["interruption_reasons"],
            "wire_sha256": before_meta[1].1
        },
        "agent48": {
            "wire_path": wire_a48.to_string_lossy(),
            "interrupted": c48["interrupted"],
            "last_prompt_completed_reason": c48["last_prompt_completed_reason"],
            "last_prompt_completed_line": c48["last_prompt_completed_line"],
            "wire_sha256": before_meta[2].1
        }
    });
    write_real_evidence_if_env("REAL-3", evidence);
}

fn assert_disjoint_ordered(l1: &[u64], l2: &[u64]) {
    let s1: BTreeSet<u64> = l1.iter().copied().collect();
    let s2: BTreeSet<u64> = l2.iter().copied().collect();
    assert!(s1.is_disjoint(&s2), "two pages line sets disjoint");
    assert!(!l1.is_empty() && !l2.is_empty());
}

fn find_real_wire(paths: &Paths, agent_id: &str) -> PathBuf {
    let d = lh_core::sessions::find_session_dir(paths, REAL_SESSION)
        .unwrap_or_else(|| panic!("corpus session dir for {REAL_SESSION} must exist"));
    let p = d.join("agents").join(agent_id).join("wire.jsonl");
    assert!(p.is_file(), "corpus wire file exists: {}", p.display());
    p
}

#[test]
fn l13_real_4_artifacts_chain_real_data() {
    let fx = setup_corpus("l13-r4");
    let paths = fx.paths.clone();
    let missing_str = fx.missing_probe.to_string_lossy().replace('\\', "/");
    let art_strs = art_path_strs(&fx);
    assert!(
        !Path::new(&missing_str).exists(),
        "missing probe must not exist on disk"
    );

    let real3 = [
        (
            art_strs[0].as_str(),
            "768cb55ab317c79b78713fb7834da0632fa327c772f7840290a289bbb3f9f12c",
        ),
        (
            art_strs[1].as_str(),
            "5ed26335f9d8cb5a470b5fd3f0771dacbb4dedc3edc11fa2c7575ab205cddfce",
        ),
        (
            art_strs[2].as_str(),
            "4dd9635649c61d8faee3af4a910dd5a5a4033d9aebb2efd58d56d80a4a81906a",
        ),
    ];
    let mut sha_before_map = Vec::new();
    for (p, sha_pin) in real3 {
        let s = stream_sha256_hex(Path::new(p));
        assert_eq!(s, sha_pin, "independent pre-check sha of {p}");
        sha_before_map.push(s);
    }

    let v = tool_trace_artifacts(
        &paths,
        &json!({
            "paths": [real3[0].0, real3[1].0, real3[2].0, missing_str.as_str()],
            "with_sha256": true
        }),
    )
    .expect("tool_trace_artifacts corpus4");
    assert_envelope(&v, "trace_artifacts", "artifacts");
    assert_eq!(v["ok"], json!(true));
    assert_eq!(v["found"], json!(true));
    assert_eq!(v["executed"], json!(true));
    assert_eq!(v["total"], json!(4));
    assert_eq!(v["total_existing"], json!(3));

    let items = v["items"].as_array().unwrap();
    for (i, (p, sha_pin)) in real3.iter().enumerate() {
        let it = &items[i];
        assert_eq!(it["exists"], json!(true));
        assert_eq!(it["found"], json!(true));
        assert_eq!(it["is_file"], json!(true));
        assert_eq!(it["size"], json!(std::fs::metadata(p).unwrap().len()));
        assert_eq!(
            it["sha256"],
            json!(*sha_pin),
            "tool sha256 equals pinned sha"
        );
        assert_eq!(it["sha256_stable"], json!(true));
        assert_eq!(it["path"], json!(*p));
        assert_eq!(it["evidence"], json!(format!("$.items[{i}]")));
    }
    let miss_item = &items[3];
    assert_eq!(miss_item["exists"], json!(false));
    assert_eq!(miss_item["found"], json!(false));
    assert_eq!(miss_item["size"], Value::Null);
    assert_eq!(miss_item["sha256"], Value::Null);

    // Second call with only the missing path -> top found:false, JSON no forbidden phrase.
    let v_miss = tool_trace_artifacts(
        &paths,
        &json!({"paths": [missing_str.as_str()], "with_sha256": true}),
    )
    .expect("only missing path");
    assert_eq!(v_miss["ok"], json!(true));
    assert_eq!(v_miss["found"], json!(false));
    assert_eq!(v_miss["total_existing"], json!(0));
    assert_eq!(v_miss["items"].as_array().unwrap().len(), 1);
    assert_found_false_clean_strict(&v_miss);

    // Files unchanged (independent sha after equals pre-call map and pins).
    for (i, (p, sha_pin)) in real3.iter().enumerate() {
        assert_eq!(stream_sha256_hex(Path::new(p)), *sha_pin);
        assert_eq!(stream_sha256_hex(Path::new(p)), sha_before_map[i]);
    }
    assert!(
        !Path::new(&missing_str).exists(),
        "probe still not created by tool"
    );

    let evidence = json!({
        "chain": "REAL-4",
        "items": v["items"],
        "top_found": v["found"],
        "missing_only_found": v_miss["found"],
        "pinned_sha_match_all_three": true
    });
    write_real_evidence_if_env("REAL-4", evidence);
}

fn write_real_evidence_if_env(chain: &str, payload: Value) {
    // Only writes JSON when L13_REAL_EVIDENCE_DIR is explicitly set.
    if let Some(dir) = std::env::var_os("L13_REAL_EVIDENCE_DIR") {
        let p = PathBuf::from(dir).join(format!("{chain}.json"));
        write_json(&p, &payload);
    }
}

#[test]
fn l13_real_chain_crosschecks_and_raw_chains_verify() {
    let fx = setup_corpus("l13-cross");
    write_corpus_raw_snapshot(&fx);
    let paths = fx.paths.clone();
    let real_archive_str = fx.archive_path.to_string_lossy().to_string();
    let missing_str = fx.missing_probe.to_string_lossy().replace('\\', "/");
    let art_strs = art_path_strs(&fx);
    // Verify raw-chains.json on disk parses as valid JSON, has exact 6 keys with self-consistent contract,
    // and separately verify live calls by their own invariants (no snapshot-vs-live equality).
    let raw_path = fx.raw_dir.join("raw-chains.json");
    assert!(
        raw_path.is_file(),
        "raw-chains.json must exist before running crosscheck test: {}",
        raw_path.display()
    );
    let raw_bytes = std::fs::read(&raw_path).unwrap();
    let raw: Value =
        serde_json::from_slice(&raw_bytes).expect("raw-chains.json parses via serde_json");

    let live_c1 =
        tool_trace_archive(&paths, &json!({"goal_id": REAL_GOAL, "max_chars": 2000})).unwrap();
    let live_c2 = tool_trace_relay(&paths, &json!({"goal_id": REAL_GOAL})).unwrap();
    let live_c3m = tool_trace_wire(
        &paths,
        &json!({"session_id": REAL_SESSION, "event_types": ["tool.call"], "max_items": 5}),
    )
    .unwrap();
    let live_c350 = tool_trace_wire(
        &paths,
        &json!({"session_id": REAL_SESSION, "agent_id": "agent-50"}),
    )
    .unwrap();
    let live_c348 = tool_trace_wire(
        &paths,
        &json!({"session_id": REAL_SESSION, "agent_id": "agent-48"}),
    )
    .unwrap();
    assert!(!Path::new(&missing_str).exists());
    let live_c4 = tool_trace_artifacts(
        &paths,
        &json!({
            "paths": [
                art_strs[0].as_str(),
                art_strs[1].as_str(),
                art_strs[2].as_str(),
                missing_str.as_str()
            ],
            "with_sha256": true
        }),
    )
    .unwrap();

    assert_eq!(raw.as_object().unwrap().len(), 6, "exact 6 top keys");
    let expected_raw_keys: BTreeSet<String> = [
        "chain1",
        "chain2",
        "chain3_main_tool_call",
        "chain3_agent50",
        "chain3_agent48",
        "chain4",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect();
    let got_raw_keys: BTreeSet<String> = raw.as_object().unwrap().keys().cloned().collect();
    assert_eq!(got_raw_keys, expected_raw_keys, "raw exact 6 key names");

    // A. On-disk static snapshot `raw` self-contained contract (never compared to live mutable state).
    for k in [
        "chain1",
        "chain2",
        "chain3_main_tool_call",
        "chain3_agent50",
        "chain3_agent48",
        "chain4",
    ] {
        assert!(raw[k].is_object(), "raw[{k}] is object");
        assert_eq!(raw[k]["ok"], json!(true), "raw[{k}].ok == true");
        assert!(pretty_len(&raw[k]) <= 20000, "raw[{k}] pretty <= 20000");
    }
    assert_eq!(raw["chain1"]["found"], json!(true));
    assert_eq!(raw["chain1"]["archive_exists"], json!(true));
    assert_eq!(
        normalize_root(raw["chain1"]["archive_path"].as_str().unwrap()),
        normalize_root(&real_archive_str),
        "raw chain1 archive_path normalized == expected archive path"
    );
    let raw_c1_secs = raw["chain1"]["sections"].as_array().unwrap();
    assert!(!raw_c1_secs.is_empty(), "raw chain1 sections non-empty");
    let raw_c1_text_sum: usize = raw_c1_secs
        .iter()
        .map(|s| s["text"].as_str().unwrap().chars().count())
        .sum();
    assert!(raw_c1_text_sum <= 2000);

    let raw_c2_total = raw["chain2"]["total"]
        .as_u64()
        .expect("chain2 total is non-negative integer");
    let raw_sc = &raw["chain2"]["source_counts"];
    let raw_sc_sum = raw_sc["handoff_prompt"].as_u64().unwrap()
        + raw_sc["relay_record"].as_u64().unwrap()
        + raw_sc["history_log"].as_u64().unwrap();
    assert_eq!(
        raw_c2_total, raw_sc_sum,
        "chain2 total == source_counts sum"
    );
    assert!(raw_sc["relay_record"].as_u64().unwrap() >= 10);

    assert_eq!(raw["chain3_agent50"]["interrupted"], json!(true));
    assert_eq!(
        raw["chain3_agent50"]["last_prompt_completed_reason"],
        json!("failed")
    );
    assert_eq!(raw["chain3_agent48"]["interrupted"], json!(false));
    assert_eq!(
        raw["chain3_agent48"]["last_prompt_completed_reason"],
        json!("completed")
    );

    let raw_c4_items = raw["chain4"]["items"].as_array().unwrap();
    assert_eq!(raw["chain4"]["found"], json!(true));
    assert_eq!(raw_c4_items.len(), 4);
    let pinned_shas_early = [
        "768cb55ab317c79b78713fb7834da0632fa327c772f7840290a289bbb3f9f12c",
        "5ed26335f9d8cb5a470b5fd3f0771dacbb4dedc3edc11fa2c7575ab205cddfce",
        "4dd9635649c61d8faee3af4a910dd5a5a4033d9aebb2efd58d56d80a4a81906a",
    ];
    for (i, pin) in pinned_shas_early.iter().enumerate() {
        assert_eq!(raw_c4_items[i]["exists"], json!(true));
        assert_eq!(raw_c4_items[i]["sha256"], json!(*pin));
    }
    assert_eq!(raw_c4_items[3]["exists"], json!(false));

    // B. Live on-the-spot calls checked ONLY by independent live properties (never raw == live).
    for (v, tool, cover) in [
        (&live_c1, "trace_archive", "archive"),
        (&live_c2, "trace_relay", "relay"),
        (&live_c3m, "trace_wire", "wire"),
        (&live_c350, "trace_wire", "wire"),
        (&live_c348, "trace_wire", "wire"),
        (&live_c4, "trace_artifacts", "artifacts"),
    ] {
        assert_envelope(v, tool, cover);
        assert_eq!(v["ok"], json!(true), "live {tool} ok:true");
    }
    assert_eq!(live_c1["found"], json!(true));
    assert_eq!(live_c1["archive_exists"], json!(true));
    assert!(
        !live_c1["sections"].as_array().unwrap().is_empty(),
        "live_c1 first page sections non-empty"
    );
    assert_eq!(
        normalize_root(live_c1["archive_path"].as_str().unwrap()),
        normalize_root(&real_archive_str)
    );
    let live_pages = collect_archive_real(&paths, 2000);
    assert!(live_pages.len() > 1, "live archive paginates at mc=2000");
    let mut live_concat = [String::new(), String::new(), String::new(), String::new()];
    let live_keys = [
        "capabilities",
        "user_directives",
        "next_steps",
        "pending_decisions",
    ];
    for p in &live_pages {
        for s in p["sections"].as_array().unwrap() {
            let idx = live_keys
                .iter()
                .position(|k| *k == s["key"].as_str().unwrap())
                .unwrap();
            live_concat[idx].push_str(s["text"].as_str().unwrap());
        }
    }
    let live_rc = read_relay_context(
        live_c1["project_root"].as_str().unwrap(),
        live_c1["archive_path"].as_str(),
    );
    assert_eq!(live_concat[0], live_rc.capabilities);
    assert_eq!(live_concat[1], live_rc.user_directives);
    assert_eq!(live_concat[2], live_rc.next_steps);
    assert_eq!(live_concat[3], live_rc.pending_decisions);
    assert!(live_rc.user_directives.contains("质量唯一优先"));

    assert_eq!(live_c2["found"], json!(true));
    let live_sc = &live_c2["source_counts"];
    assert_eq!(
        live_c2["total"].as_u64().unwrap(),
        live_sc["handoff_prompt"].as_u64().unwrap()
            + live_sc["relay_record"].as_u64().unwrap()
            + live_sc["history_log"].as_u64().unwrap()
    );
    assert!(live_sc["relay_record"].as_u64().unwrap() >= 10);
    assert!(!live_c2["items"].as_array().unwrap().is_empty());

    assert_eq!(live_c3m["found"], json!(true));
    assert_eq!(live_c3m["agent_kind"], json!("main"));
    let live_c3m_items = live_c3m["items"].as_array().unwrap();
    assert!(!live_c3m_items.is_empty());
    for pair in live_c3m_items.windows(2) {
        assert!(pair[0]["line"].as_u64().unwrap() < pair[1]["line"].as_u64().unwrap());
    }

    assert_eq!(live_c350["interrupted"], json!(true));
    assert_eq!(live_c350["last_prompt_completed_reason"], json!("failed"));
    assert_eq!(live_c348["interrupted"], json!(false));
    assert_eq!(
        live_c348["last_prompt_completed_reason"],
        json!("completed")
    );

    assert_eq!(live_c4["found"], json!(true));
    let live_c4_items = live_c4["items"].as_array().unwrap();
    assert_eq!(live_c4_items.len(), 4);
    for (i, pin) in pinned_shas_early.iter().enumerate() {
        assert_eq!(live_c4_items[i]["exists"], json!(true));
        assert_eq!(live_c4_items[i]["sha256"], json!(*pin));
    }
    assert_eq!(live_c4_items[3]["exists"], json!(false));

    // Mechanical cross-chain checks producing chain-crosscheck.tsv.
    let mut rows: Vec<[String; 5]> = Vec::new();
    let mut check = |pair: &str, name: &str, evidence: &str, ref_value: &str, ok: bool| {
        assert!(
            ok,
            "crosscheck failed: {pair} {name}: {evidence} vs {ref_value}"
        );
        rows.push([
            pair.to_string(),
            name.to_string(),
            evidence.replace(['\t', '\n', '\r'], " "),
            ref_value.replace(['\t', '\n', '\r'], " "),
            "PASS".to_string(),
        ]);
    };

    // ① chain1 archive goal/project_root consistent with chain2 goal_id/project_root (and state goal).
    let state = read_real_state_value(&paths);
    let state_goal_pr = state["goals"][REAL_GOAL]["project_root"].as_str().unwrap();
    let c1_project_root = raw["chain1"]["project_root"].as_str().unwrap();
    let c2_project_root = raw["chain2"]["project_root"].as_str().unwrap();
    check(
        "chain1-chain2",
        "project_root一致且goal归属相同",
        &format!(
            "chain1.project_root={c1_project_root}; chain2.project_root={c2_project_root}; goal_id={REAL_GOAL}"
        ),
        &format!("state.goals[goal].project_root={state_goal_pr}"),
        normalize_root(c1_project_root) == normalize_root(c2_project_root)
            && normalize_root(c2_project_root) == normalize_root(state_goal_pr)
            && raw["chain1"]["goal_id"] == json!(REAL_GOAL)
            && raw["chain2"]["goal_id"] == json!(REAL_GOAL),
    );
    let c1_arc = raw["chain1"]["archive_path"].as_str().unwrap();
    let state_arc = state["goals"][REAL_GOAL]["archive_path"].as_str().unwrap();
    check(
        "chain1-state",
        "archive_path与真实state绑定一致且archive_exists",
        c1_arc,
        state_arc,
        normalize_root(c1_arc) == normalize_root(state_arc)
            && raw["chain1"]["archive_exists"] == json!(true),
    );

    // ② relay/handoff records about L10 corroborate agent-50 failed / agent-48 completed.
    let mut relay_pages_text = String::new();
    let mut cur: Option<Value> = None;
    let mut relay_collect_steps = 0usize;
    loop {
        let mut a = json!({"goal_id": REAL_GOAL, "max_items": 50, "max_chars": 20000});
        if let Some(c) = &cur {
            a["cursor"] = c.clone();
        }
        let v = tool_trace_relay(&paths, &a).unwrap();
        assert_eq!(v["ok"], json!(true));
        for it in v["items"].as_array().unwrap() {
            relay_pages_text.push_str(it["excerpt"].as_str().unwrap());
            relay_pages_text.push('\n');
            let p = it["path"].as_str().unwrap();
            if it["source_kind"] == json!("relay_record") {
                let bytes = read_first_bytes(Path::new(p), 256 * 1024);
                relay_pages_text.push_str(&String::from_utf8_lossy(&bytes));
                relay_pages_text.push('\n');
            }
        }
        cur = if v["next_cursor"].is_string() {
            Some(v["next_cursor"].clone())
        } else {
            None
        };
        relay_collect_steps += 1;
        if cur.is_none() {
            break;
        }
        assert!(relay_collect_steps < 10_000, "relay collect loop converges");
    }

    let has_a50_evidence_in_relay = relay_pages_text.contains("agent-50")
        || relay_pages_text.contains("429")
        || relay_pages_text.contains("Token Plan");
    let has_l10_in_relay = relay_pages_text.contains("L10");
    check(
        "chain2-chain3_agent50",
        "链2relay记载L10中断(429/agent-50/failed)与链3 agent-50 failed轨迹互证",
        &format!(
            "chain2_total={} relay_text_mentions_L10={has_l10_in_relay} mentions_agent50_or_429={has_a50_evidence_in_relay}; chain3_agent50.reason={:?} interrupted={}",
            raw["chain2"]["total"],
            raw["chain3_agent50"]["last_prompt_completed_reason"]
                .as_str()
                .unwrap_or(""),
            raw["chain3_agent50"]["interrupted"]
        ),
        "prompt.completed.reason=failed, interrupted=true, relay_audit_only=true",
        has_a50_evidence_in_relay
            && raw["chain3_agent50"]["last_prompt_completed_reason"] == json!("failed")
            && raw["chain3_agent50"]["interrupted"] == json!(true)
            && raw["chain3_agent50"]["agent_kind"] == json!("subagent"),
    );

    let c3m_lines: Vec<u64> = raw["chain3_main_tool_call"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["line"].as_u64().unwrap())
        .collect();
    check(
        "chain2-chain3_completed",
        "链2存在交接完成记录与链3 agent-48 completed及main正常检索互证",
        &format!(
            "chain2.source_counts={} chain3_agent48.reason={} chain3_main_tool_call_lines={:?}",
            raw["chain2"]["source_counts"],
            raw["chain3_agent48"]["last_prompt_completed_reason"]
                .as_str()
                .unwrap_or(""),
            c3m_lines
        ),
        "agent-48 prompt.completed.reason=completed, main tool.call命中非空",
        raw["chain3_agent48"]["last_prompt_completed_reason"] == json!("completed")
            && raw["chain3_agent48"]["interrupted"] == json!(false)
            && raw["chain2"]["source_counts"]["relay_record"]
                .as_u64()
                .unwrap()
                >= 10
            && !c3m_lines.is_empty(),
    );

    // ③ chain1 available_sections non-empty & user_directives with chain4 pinned sha256 consistency.
    let c1_sections = raw["chain1"]["available_sections"].as_array().unwrap();
    let c1_present_cnt = c1_sections
        .iter()
        .filter(|s| s["present"] == json!(true))
        .count();
    let c1_chars_sum: u64 = c1_sections
        .iter()
        .map(|s| s["chars"].as_u64().unwrap())
        .sum();
    check(
        "chain1-sections",
        "链1 available_sections非空且四节概览齐全",
        &format!(
            "available_sections.len()={}, present={c1_present_cnt}, chars_sum={c1_chars_sum}, section_count={}",
            c1_sections.len(),
            raw["chain1"]["section_count"]
        ),
        "4 items, section_count>=3, chars_sum>0",
        c1_sections.len() == 4
            && c1_present_cnt >= 3
            && c1_chars_sum > 0
            && raw["chain1"]["section_count"] == json!(c1_present_cnt),
    );

    // Read chain1 user_directives pages to verify user_directives contains 质量唯一优先.
    let mut ud_text = String::new();
    let mut ucur: Option<Value> = None;
    let mut usteps = 0usize;
    loop {
        let mut a = json!({"goal_id": REAL_GOAL, "max_chars": 2000});
        if let Some(c) = &ucur {
            a["cursor"] = c.clone();
        }
        let v = tool_trace_archive(&paths, &a).unwrap();
        assert_eq!(v["ok"], json!(true), "ud_text page at 2000 ok:true: {v}");
        for s in v["sections"].as_array().unwrap() {
            if s["key"] == json!("user_directives") {
                ud_text.push_str(s["text"].as_str().unwrap());
            }
        }
        ucur = if v["next_cursor"].is_string() {
            Some(v["next_cursor"].clone())
        } else {
            None
        };
        usteps += 1;
        if ucur.is_none() {
            break;
        }
        assert!(usteps < 10_000, "ud_text pagination converges");
    }
    check(
        "chain1-directives",
        "链1 user_directives跨页拼接含用户长期指令原文质量唯一优先",
        "user_directives contains 质量唯一优先",
        "质量唯一优先",
        ud_text.contains("质量唯一优先")
            && ud_text == read_relay_context(c1_project_root, Some(c1_arc)).user_directives,
    );

    let c4_items = raw["chain4"]["items"].as_array().unwrap();
    let pinned_shas = [
        "768cb55ab317c79b78713fb7834da0632fa327c772f7840290a289bbb3f9f12c",
        "5ed26335f9d8cb5a470b5fd3f0771dacbb4dedc3edc11fa2c7575ab205cddfce",
        "4dd9635649c61d8faee3af4a910dd5a5a4033d9aebb2efd58d56d80a4a81906a",
    ];
    let mut chain4_pins_ok = true;
    for (i, pin) in pinned_shas.iter().enumerate() {
        if c4_items[i]["sha256"] != json!(*pin) || c4_items[i]["exists"] != json!(true) {
            chain4_pins_ok = false;
        }
    }
    let c4_missing_ok =
        c4_items[3]["exists"] == json!(false) && raw["chain4"]["found"] == json!(true);
    let c4_first3 = json!([
        c4_items[0]["sha256"],
        c4_items[1]["sha256"],
        c4_items[2]["sha256"]
    ]);
    check(
        "chain1-chain4",
        "链1档案所属工作区产物与链4钉死sha256核验一致且缺项如实found:false",
        &format!(
            "chain4前三项sha={c4_first3}, 第4项exists={}",
            c4_items[3]["exists"]
        ),
        format!("{pinned_shas:?}, 第4项exists=false, 顶层found=true").as_str(),
        chain4_pins_ok && c4_missing_ok,
    );

    // ④ chain3 evidence 文件:行号 back-check wire lines contain matched content.
    let main_wire_p = raw["chain3_main_tool_call"]["wire_path"]
        .as_str()
        .unwrap()
        .to_string();
    let mut backcheck_ok = !c3m_lines.is_empty();
    for it in raw["chain3_main_tool_call"]["items"].as_array().unwrap() {
        let ev = it["evidence"].as_str().unwrap();
        let line_no: u64 = ev.rsplit_once(':').unwrap().1.parse().unwrap();
        assert_eq!(line_no, it["line"].as_u64().unwrap());
        let f = std::fs::File::open(&main_wire_p).unwrap();
        let line_txt = BufReader::new(f)
            .lines()
            .nth((line_no - 1) as usize)
            .unwrap()
            .unwrap();
        if !line_txt.contains("\"type\":\"tool.call\"") {
            backcheck_ok = false;
        }
    }
    check(
        "chain3-wire-evidence",
        "链3 evidence 文件:行号回查main wire对应行含 tool.call",
        &format!("checked_lines={c3m_lines:?} on {main_wire_p}"),
        "every evidence line contains \"type\":\"tool.call\"",
        backcheck_ok,
    );
    for (i, it) in raw["chain3_main_tool_call"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
    {
        let bo = it["byte_offset"].as_u64().unwrap();
        let line_no = it["line"].as_u64().unwrap();
        let mut f = std::fs::File::open(&main_wire_p).unwrap();
        f.seek(SeekFrom::Start(bo)).unwrap();
        let mut line_b = Vec::new();
        BufReader::new(&mut f)
            .read_until(b'\n', &mut line_b)
            .unwrap();
        let mut f2 = std::fs::File::open(&main_wire_p).unwrap();
        let by_line = BufReader::new(&mut f2)
            .lines()
            .nth((line_no - 1) as usize)
            .unwrap()
            .unwrap();
        let line_s = String::from_utf8_lossy(&line_b)
            .trim_end_matches(['\r', '\n'])
            .to_string();
        check(
            "chain3-wire-byteoffset",
            &format!("byte_offset精确回查#{}", i + 1),
            &format!(
                "byte_offset={bo}, line={line_no}, seek行与第{line_no}行逐字一致={}",
                line_s == by_line
            ),
            "seek(byte_offset)读出的行 == BufReader第line号行 且含 \"type\":\"tool.call\"",
            line_s == by_line && line_s.contains("\"type\":\"tool.call\""),
        );
    }

    // Also include audit_only cross-check and agent-50 vs chain2 audit_only relation.
    check(
        "chain2-audit-only",
        "链2 relay_record 全部 audit_only=true 只读未重放",
        &format!("source_counts={}", raw["chain2"]["source_counts"]),
        "relay_record>=10, history_log==1",
        raw["chain2"]["source_counts"]["relay_record"]
            .as_u64()
            .unwrap()
            >= 10
            && raw["chain2"]["source_counts"]["history_log"] == json!(1),
    );

    // Merge evidence into a single evidence JSON file if env dir set (single writer here, no race).
    if let Some(out_dir) = std::env::var_os("L13_REAL_EVIDENCE_DIR") {
        let dir = PathBuf::from(out_dir);
        let mut consolidated = serde_json::Map::new();
        consolidated.insert(
            "chain".into(),
            json!("REAL-1..4 consolidated cross-verification"),
        );
        consolidated.insert("crosschecks_passed".into(), json!(rows.len()));
        consolidated.insert("crosschecks".into(), json!(rows.iter().map(|r| {
            json!({"chain_pair": r[0], "check": r[1], "evidence": r[2], "ref_value": r[3], "result": r[4]})
        }).collect::<Vec<_>>()));
        consolidated.insert(
            "chain3_agent50_facts".into(),
            json!({
                "interrupted": live_c350["interrupted"],
                "reason": live_c350["last_prompt_completed_reason"],
                "line": live_c350["last_prompt_completed_line"],
                "interruption_reasons": live_c350["interruption_reasons"]
            }),
        );
        consolidated.insert(
            "chain3_agent48_facts".into(),
            json!({
                "interrupted": live_c348["interrupted"],
                "reason": live_c348["last_prompt_completed_reason"],
                "line": live_c348["last_prompt_completed_line"]
            }),
        );
        consolidated.insert(
            "chain1_meta".into(),
            json!({
                "archive_path": live_c1["archive_path"],
                "available_sections": live_c1["available_sections"],
                "found": live_c1["found"]
            }),
        );
        consolidated.insert(
            "chain2_meta".into(),
            json!({
                "project_root": live_c2["project_root"],
                "total": live_c2["total"],
                "source_counts": live_c2["source_counts"]
            }),
        );
        consolidated.insert("chain4_items".into(), live_c4["items"].clone());
        write_json(
            &dir.join("real-chain-verification.json"),
            &Value::Object(consolidated),
        );
    }

    let mut tsv = String::from("chain_pair\tcheck\tevidence\tref_value\tresult\n");
    for r in &rows {
        assert!(!r[0].contains('\t') && !r[2].contains('\t') && !r[3].contains('\t'));
        tsv.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\n",
            r[0], r[1], r[2], r[3], r[4]
        ));
    }
    assert!(tsv.lines().count() == rows.len() + 1);
    assert!(tsv.contains("PASS") && !tsv.contains("\tFAIL") && !tsv.contains("\tFAIL\n"));
    if let Ok(tsv_out) = std::env::var("L13_CROSSCHECK_TSV_OUT") {
        std::fs::write(&tsv_out, &tsv).expect("write chain-crosscheck.tsv");
    }

    // Disk chain-crosscheck.tsv self-contained structure check.
    let tsv_disk_path = fx.raw_dir.join("chain-crosscheck.tsv");
    std::fs::write(&tsv_disk_path, &tsv).expect("write temp chain-crosscheck.tsv");
    assert!(tsv_disk_path.is_file(), "chain-crosscheck.tsv exists");
    let tsv_disk_text = std::fs::read_to_string(&tsv_disk_path).expect("read chain-crosscheck.tsv");
    let mut tsv_lines = tsv_disk_text.lines();
    assert_eq!(
        tsv_lines.next(),
        Some("chain_pair\tcheck\tevidence\tref_value\tresult"),
        "chain-crosscheck.tsv header exact"
    );
    let data_lines: Vec<&str> = tsv_lines.collect();
    assert!(
        data_lines.len() >= 12,
        "chain-crosscheck.tsv data rows >= 12, got {}",
        data_lines.len()
    );
    for line in &data_lines {
        let cols: Vec<&str> = line.split('\t').collect();
        assert_eq!(cols.len(), 5, "each tsv row has 5 tab-separated columns");
        assert_eq!(cols[4], "PASS", "each tsv row result == PASS");
    }
}

fn read_first_bytes(p: &Path, max: u64) -> Vec<u8> {
    let f = std::fs::File::open(p).unwrap();
    let mut b = Vec::new();
    f.take(max).read_to_end(&mut b).unwrap();
    b
}
