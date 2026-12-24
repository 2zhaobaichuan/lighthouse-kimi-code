mod l13_support;

use std::path::PathBuf;

use l13_support::*;
use serde_json::{Value, json};

use lh_core::trace::cursor::{decode_cursor, encode_cursor};

struct CurFx {
    _tmp: TempDir,
    paths: lh_core::Paths,
    pr1: String,
    g1: &'static str,
    g2: &'static str,
    sid: &'static str,
    art_paths: Vec<Value>,
}

const TOOLS: [&str; 4] = [
    "trace_archive",
    "trace_relay",
    "trace_wire",
    "trace_artifacts",
];

fn list_key_of(t: &str) -> &'static str {
    match t {
        "trace_archive" => "sections",
        "trace_relay" | "trace_wire" | "trace_artifacts" => "items",
        _ => unreachable!(),
    }
}

fn setup_fx(tag: &str) -> CurFx {
    let tmp = TempDir::new(tag);
    let paths = tmp.paths();
    let pr_dir = tmp.path().join("proj1");
    write_text(&pr_dir.join(".lighthouse/enabled"), "");
    let pr1 = pr_dir.to_string_lossy().to_string();

    let long_body = "中文与🦀emoji混合原文内容ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789\n".repeat(1500);
    let ap1 = pr_dir.join(".lighthouse/goals/g1.md");
    let ap2 = pr_dir.join(".lighthouse/goals/g2.md");
    write_text(
        &ap1,
        &format!(
            "## 所需能力\n{long_body}\n## 用户长期指令\n{long_body}\n## 下一步\n{long_body}\n## 待拍板\n{long_body}\n"
        ),
    );
    write_text(
        &ap2,
        &format!(
            "## 所需能力\n第二目标能力 {long_body}\n## 用户长期指令\n{long_body}\n## 下一步\n第二目标下一步\n## 待拍板\n- x\n"
        ),
    );

    make_state_with_goals(
        &paths,
        json!({
            "goal_cur_g1": {"id": "goal_cur_g1", "project_root": pr1, "archive_path": ap1.to_string_lossy().to_string()},
            "goal_cur_g2": {"id": "goal_cur_g2", "project_root": pr1, "archive_path": ap2.to_string_lossy().to_string()}
        }),
    );

    // Relay sources with enough content that 3 items exceed 2000 pretty chars.
    let hp = pr_dir.join(lh_core::HANDOFF_FILENAME);
    write_text(
        &hp,
        &format!(
            "目标ID：goal_cur_g1\n{}\n",
            "交接正文填充行内容\n".repeat(120)
        ),
    );
    for i in 0..25usize {
        let p = pr_dir.join(".lighthouse/relay").join(format!("r{i:02}.md"));
        write_text(
            &p,
            &format!(
                "目标ID：goal_cur_g1\n第 {i} 条接力记录\n{}\n",
                "接力内容文字abc123\n".repeat(120)
            ),
        );
        set_file_mtime_ms(&p, 1_780_000_000_000i64 + i as i64 * 1000);
    }
    let hl = pr_dir.join(lh_core::HISTORY_LOG_FILENAME);
    write_text(&hl, "# 历史日志\n\n- 条目 1\n- 条目 2\n");

    // Wire lines with matches.
    let sid = "session_cur_w1_l13";
    let mut wl = Vec::new();
    for i in 0..40usize {
        let ty = if i % 2 == 0 {
            "tool.call"
        } else {
            "tool.result"
        };
        wl.push(
            serde_json::to_string(&json!({
                "type": "context.append_loop_event",
                "event": {"type": ty, "name": format!("t{i}"), "msg": format!("kw_alpha payload {i}")},
                "time": 1_780_000_000_000i64 + i as i64 * 50
            }))
            .unwrap(),
        );
    }
    wl.push(r#"{"type":"prompt.completed","reason":"completed","time":1780000009999}"#.to_string());
    write_session_wire(&paths, sid, "main", &(wl.join("\n") + "\n"));

    // Artifacts: 20 real files with moderately long relative segments.
    let mut art_paths = Vec::new();
    for i in 0..20usize {
        let sub = format!("artifacts_产物目录_segment_{:02}_abcdefgh", i % 4);
        let p = tmp
            .path()
            .join("artifacts_root")
            .join(&sub)
            .join(format!("item_file_{i:02}_name.txt"));
        write_text(&p, &format!("artifact body {i} {}", "x".repeat(50)));
        art_paths.push(json!(p.to_string_lossy().to_string()));
    }

    CurFx {
        _tmp: tmp,
        paths,
        pr1,
        g1: "goal_cur_g1",
        g2: "goal_cur_g2",
        sid,
        art_paths,
    }
}

fn set_file_mtime_ms(path: &std::path::Path, ms: i64) {
    let dur = std::time::Duration::from_millis(ms.unsigned_abs());
    let t = if ms >= 0 {
        std::time::UNIX_EPOCH + dur
    } else {
        std::time::UNIX_EPOCH - dur
    };
    let f = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    f.set_modified(t).unwrap();
}

fn base_args(fx: &CurFx, tool: &str) -> Value {
    match tool {
        "trace_archive" => json!({"goal_id": fx.g1, "max_chars": 4000}),
        "trace_relay" => json!({"goal_id": fx.g1, "max_items": 3, "max_chars": 4000}),
        "trace_wire" => {
            json!({"session_id": fx.sid, "event_types": ["tool.call"], "keyword": "kw_alpha", "max_items": 3})
        }
        "trace_artifacts" => {
            json!({"paths": fx.art_paths, "with_sha256": false, "max_chars": 500})
        }
        _ => unreachable!(),
    }
}

fn first_cursor(fx: &CurFx, tool: &str) -> String {
    let args = base_args(fx, tool);
    let v = call_dispatch(&fx.paths, tool, &args);
    assert_eq!(v["ok"], json!(true), "first page ok for {tool}");
    v["next_cursor"]
        .as_str()
        .unwrap_or_else(|| panic!("expected non-null next_cursor for {tool}: {v}"))
        .to_string()
}

fn with_cursor(mut args: Value, cursor: &str) -> Value {
    args["cursor"] = json!(cursor);
    args
}

#[test]
fn l13_cur_01_bad_cursor_formats_and_non_string_all_tools() {
    let fx = setup_fx("cur01");
    let wire_cur = first_cursor(&fx, "trace_wire");

    for tool in TOOLS {
        let list_key = list_key_of(tool);
        let good_cur = first_cursor(&fx, tool);
        assert!(!good_cur.starts_with('{'));
        assert!(
            good_cur
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        assert!(good_cur.len() <= 8192);
        assert!(!good_cur.contains("kw_alpha"));
        assert!(!good_cur.contains(fx.g1));
        assert!(!good_cur.contains(fx.sid));

        let mut chars: Vec<char> = good_cur.chars().collect();
        chars[10] = if chars[10] == '0' { '1' } else { '0' };
        let mutated: String = chars.into_iter().collect();

        let cross_tool_cur = if tool == "trace_wire" {
            first_cursor(&fx, "trace_archive")
        } else {
            wire_cur.clone()
        };
        let bad_cursors = vec![
            json!("not-hex"),
            json!("abc"),
            json!("00"),
            json!("deadbeef"),
            json!(mutated),
            json!("ab".repeat(5000)),
            json!(123),
            json!(true),
            json!(["x"]),
            json!({"c": 1}),
            json!(cross_tool_cur),
        ];
        assert!(bad_cursors.len() >= 6);
        for bc in bad_cursors {
            let mut args = base_args(&fx, tool);
            args["cursor"] = bc;
            let v = call_dispatch(&fx.paths, tool, &args);
            assert_cursor_rejected(&v, list_key);
        }
    }
}

#[test]
fn l13_cur_01c_position_bounds_forged_checksum_cursor() {
    let fx = setup_fx("cur01c");

    for tool in TOOLS {
        let list_key = list_key_of(tool);
        let c0 = first_cursor(&fx, tool);
        let plain = decode_cursor(&c0, tool).expect("decode genuine cursor");
        assert_eq!(plain["t"], json!(tool));

        let forged_positions: Vec<Value> = match tool {
            "trace_archive" => vec![
                json!({"si": 5, "co": 0}),
                json!({"si": 0, "co": 999_999_999}),
                json!({"si": 4, "co": 3}),
                json!({"si": -1, "co": 0}),
                json!({"si": "0", "co": 0}),
                json!({"si": 0}),
            ],
            "trace_relay" => vec![
                json!({"idx": 100_000}),
                json!({"idx": 27}),
                json!({"idx": -1}),
                json!({"idx": 1.5}),
                json!({"idx": "1"}),
                json!({}),
            ],
            "trace_wire" => {
                let wsize = call_dispatch(&fx.paths, "trace_wire", &base_args(&fx, "trace_wire"))["wire_size"].as_u64().unwrap();
                vec![
                    json!({"off": wsize + 1000}),
                    json!({"off": -5}),
                    json!({"off": "10"}),
                    json!({"off": 1.25}),
                    json!({}),
                ]
            }
            "trace_artifacts" => vec![
                json!({"idx": 20}),
                json!({"idx": 20_000}),
                json!({"idx": -1}),
                json!({"idx": "0"}),
                json!({}),
            ],
            _ => unreachable!(),
        };
        for pos in forged_positions {
            let mut obj = plain.clone();
            let obj_m = obj.as_object_mut().unwrap();
            for pk in ["si", "co", "idx", "off"] {
                obj_m.remove(pk);
            }
            for (k, v) in pos.as_object().unwrap() {
                obj_m.insert(k.clone(), v.clone());
            }
            let forged = encode_cursor(&obj).expect("encode forged");
            let v = call_dispatch(&fx.paths, tool, &with_cursor(base_args(&fx, tool), &forged));
            assert!(
                v["ok"] == json!(false),
                "forged position must be rejected for tool={tool} pos={pos}, got ok=true"
            );
            assert_cursor_rejected(&v, list_key);
        }
    }
}

#[test]
fn l13_cur_02_filter_mismatch_invalidates_and_page_size_change_ok() {
    // Archive
    {
        let fx = setup_fx("cur02-arc");
        let c = first_cursor(&fx, "trace_archive");
        for gid in [fx.g2, "goal_not_exist_cur02"] {
            let args = json!({"goal_id": gid, "max_chars": 2000, "cursor": c});
            let v = call_dispatch(&fx.paths, "trace_archive", &args);
            assert_cursor_rejected(&v, "sections");
        }
        // Changing only max_chars is OK and stays lossless.
        let mut args = base_args(&fx, "trace_archive");
        args["cursor"] = json!(c);
        args["max_chars"] = json!(3500);
        let p2 = call_dispatch(&fx.paths, "trace_archive", &args);
        assert_eq!(p2["ok"], json!(true));
        assert_eq!(p2["applied_max_chars"], json!(3500));

        // Full traversal changing page size every page.
        let mut texts = [String::new(), String::new(), String::new(), String::new()];
        let mut cur: Option<Value> = None;
        let sizes = [3600u64, 5000, 3600, 9000, 4200];
        let mut step = 0usize;
        loop {
            let mut a = json!({"goal_id": fx.g1, "max_chars": sizes[step % sizes.len()]});
            if let Some(cv) = &cur {
                a["cursor"] = cv.clone();
            }
            let v = call_dispatch(&fx.paths, "trace_archive", &a);
            assert_eq!(v["ok"], json!(true));
            for s in v["sections"].as_array().unwrap() {
                let idx = lh_core::relay::ARCHIVE_SECTION_KEYS
                    .iter()
                    .position(|k| *k == s["key"].as_str().unwrap())
                    .unwrap();
                texts[idx].push_str(s["text"].as_str().unwrap());
            }
            cur = if v["next_cursor"].is_string() {
                Some(v["next_cursor"].clone())
            } else {
                None
            };
            step += 1;
            if cur.is_none() {
                break;
            }
            assert!(step < 500);
        }
        let arc_path_v = call_dispatch(&fx.paths, "trace_archive", &json!({"goal_id": fx.g1}));
        let rc = lh_core::read_relay_context(&fx.pr1, arc_path_v["archive_path"].as_str());
        assert_eq!(texts[0], rc.capabilities);
        assert_eq!(texts[1], rc.user_directives);
        assert_eq!(texts[2], rc.next_steps);
        assert_eq!(texts[3], rc.pending_decisions);
    }

    // Relay
    {
        let fx = setup_fx("cur02-rly");
        let c = first_cursor(&fx, "trace_relay");
        let v_since = call_dispatch(
            &fx.paths,
            "trace_relay",
            &json!({"goal_id": fx.g1, "since": 1_780_000_000_500i64, "max_items": 3, "cursor": c}),
        );
        assert_cursor_rejected(&v_since, "items");
        let v_goal = call_dispatch(
            &fx.paths,
            "trace_relay",
            &json!({"goal_id": fx.g2, "max_items": 3, "cursor": c}),
        );
        assert_cursor_rejected(&v_goal, "items");

        // Also since present -> different since value invalidates.
        let mut a1 = base_args(&fx, "trace_relay");
        a1["since"] = json!(1_780_000_000_000i64);
        let p1 = call_dispatch(&fx.paths, "trace_relay", &a1);
        let c1 = p1["next_cursor"].as_str().unwrap().to_string();
        let v_s2 = call_dispatch(
            &fx.paths,
            "trace_relay",
            &json!({"goal_id": fx.g1, "since": 1_780_000_000_001i64, "cursor": c1}),
        );
        assert_cursor_rejected(&v_s2, "items");

        // Positive: change max_items & max_chars.
        let mut ok_args = base_args(&fx, "trace_relay");
        ok_args["max_items"] = json!(9);
        ok_args["max_chars"] = json!(12000);
        ok_args["cursor"] = json!(c);
        let v_ok = call_dispatch(&fx.paths, "trace_relay", &ok_args);
        assert_eq!(v_ok["ok"], json!(true));

        // Positive: equivalent normalized since (null vs omitted).
        let mut s_omit = base_args(&fx, "trace_relay");
        s_omit["cursor"] = json!(c);
        s_omit["since"] = Value::Null;
        assert_eq!(
            call_dispatch(&fx.paths, "trace_relay", &s_omit)["ok"],
            json!(true)
        );
    }

    // Wire
    {
        let fx = setup_fx("cur02-wir");
        let c = first_cursor(&fx, "trace_wire");
        let changes = vec![
            json!({"keyword": "kw_alpha_CHANGED"}),
            json!({"event_types": ["tool.result"]}),
            json!({"time_range": {"start": 1}}),
            json!({"agent_id": "agent-7"}),
            json!({"agent_id": "agent-404_missing_wire"}),
            json!({"session_id": "session_nonexistent_other_cur"}),
        ];
        for ch in changes {
            let mut args = base_args(&fx, "trace_wire");
            for (k, v) in ch.as_object().unwrap() {
                args[k] = v.clone();
            }
            args["cursor"] = json!(c);
            let v = call_dispatch(&fx.paths, "trace_wire", &args);
            assert_cursor_rejected(&v, "items");
        }

        // Positive: only max_items/max_chars change, and normalization equivalents.
        let mut p_args = base_args(&fx, "trace_wire");
        p_args["max_items"] = json!(5);
        p_args["max_chars"] = json!(6000);
        p_args["cursor"] = json!(c);
        assert_eq!(
            call_dispatch(&fx.paths, "trace_wire", &p_args)["ok"],
            json!(true)
        );

        let mut norm_args = base_args(&fx, "trace_wire");
        norm_args["cursor"] = json!(c);
        norm_args["agent_id"] = Value::Null; // default -> main
        norm_args["event_types"] = json!(["tool.call", "tool.call"]); // dedup
        norm_args["time_range"] = json!({}); // -> None
        assert_eq!(
            call_dispatch(&fx.paths, "trace_wire", &norm_args)["ok"],
            json!(true)
        );

        // Full traversal with varying max_items/max_chars -> identical line sequence.
        let collect_lines = |vary: bool| -> Vec<u64> {
            let mut out = Vec::new();
            let mut cur: Option<Value> = None;
            let mut step = 0usize;
            loop {
                let mi = if vary { [1u64, 4, 2, 7][step % 4] } else { 3 };
                let mc = if vary {
                    [3500u64, 9000, 4000, 20000][step % 4]
                } else {
                    8000
                };
                let mut a = json!({"session_id": fx.sid, "event_types": ["tool.call"], "keyword": "kw_alpha", "max_items": mi, "max_chars": mc});
                if let Some(cv) = &cur {
                    a["cursor"] = cv.clone();
                }
                let v = call_dispatch(&fx.paths, "trace_wire", &a);
                assert_eq!(v["ok"], json!(true));
                for it in v["items"].as_array().unwrap() {
                    out.push(it["line"].as_u64().unwrap());
                }
                cur = if v["next_cursor"].is_string() {
                    Some(v["next_cursor"].clone())
                } else {
                    None
                };
                step += 1;
                if cur.is_none() {
                    break;
                }
                assert!(step < 200);
            }
            out
        };
        let l_vary = collect_lines(true);
        let l_fixed = collect_lines(false);
        assert!(!l_fixed.is_empty());
        assert_eq!(l_vary, l_fixed);
    }

    // Artifacts
    {
        let fx = setup_fx("cur02-art");
        let c = first_cursor(&fx, "trace_artifacts");
        let mut swapped = fx.art_paths.clone();
        swapped.swap(0, 1);
        let v_swap = call_dispatch(
            &fx.paths,
            "trace_artifacts",
            &json!({"paths": swapped, "max_chars": 4000, "cursor": c}),
        );
        assert_cursor_rejected(&v_swap, "items");

        let mut replaced = fx.art_paths.clone();
        replaced[1] = replaced[0].clone();
        let v_rep = call_dispatch(
            &fx.paths,
            "trace_artifacts",
            &json!({"paths": replaced, "max_chars": 4000, "cursor": c}),
        );
        assert_cursor_rejected(&v_rep, "items");

        let v_sha_change = call_dispatch(
            &fx.paths,
            "trace_artifacts",
            &json!({"paths": fx.art_paths, "with_sha256": true, "max_chars": 4000, "cursor": c}),
        );
        assert_cursor_rejected(&v_sha_change, "items");

        // Positive: only max_chars changed + full path sequence identity across varying page sizes.
        let mut a_ok = base_args(&fx, "trace_artifacts");
        a_ok["max_chars"] = json!(15000);
        a_ok["cursor"] = json!(c);
        assert_eq!(
            call_dispatch(&fx.paths, "trace_artifacts", &a_ok)["ok"],
            json!(true)
        );

        let mut all_paths: Vec<Value> = Vec::new();
        let mut cur: Option<Value> = None;
        let sizes = [4000u64, 20000, 5000, 12000];
        let mut step = 0usize;
        loop {
            let mut a = json!({"paths": fx.art_paths, "with_sha256": false, "max_chars": sizes[step % sizes.len()]});
            if let Some(cv) = &cur {
                a["cursor"] = cv.clone();
            }
            let v = call_dispatch(&fx.paths, "trace_artifacts", &a);
            assert_eq!(v["ok"], json!(true));
            for it in v["items"].as_array().unwrap() {
                assert!(it.get("path_truncated").is_none());
                all_paths.push(it["path"].clone());
            }
            cur = if v["next_cursor"].is_string() {
                Some(v["next_cursor"].clone())
            } else {
                None
            };
            step += 1;
            if cur.is_none() {
                break;
            }
            assert!(step < 100);
        }
        assert_eq!(all_paths, fx.art_paths);
    }
}

#[test]
fn l13_cur_03_source_signature_changes_invalidate_all_tools() {
    // 1. Archive file appended (size+mtime change).
    {
        let fx = setup_fx("cur03-a1");
        let c = first_cursor(&fx, "trace_archive");
        let ap = call_dispatch(&fx.paths, "trace_archive", &base_args(&fx, "trace_archive"))["archive_path"].as_str().unwrap().to_string();
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().append(true).open(&ap).unwrap();
        f.write_all("\n追加的一行改变 size\n".as_bytes()).unwrap();
        drop(f);
        let v = call_dispatch(
            &fx.paths,
            "trace_archive",
            &with_cursor(base_args(&fx, "trace_archive"), &c),
        );
        assert_cursor_rejected(&v, "sections");
        assert!(v["rejected_reason"].as_str().unwrap().contains("失效"));
    }

    // 2. Archive goal.archive_path repointed in state (sig includes archive_path).
    {
        let fx = setup_fx("cur03-a2");
        let c = first_cursor(&fx, "trace_archive");
        let alt_arc = std::path::Path::new(&fx.pr1).join(".lighthouse/goals/g2.md");
        let mut st: Value =
            serde_json::from_str(&std::fs::read_to_string(&fx.paths.state_file).unwrap()).unwrap();
        st["goals"][fx.g1]["archive_path"] = json!(alt_arc.to_string_lossy().to_string());
        write_json(&fx.paths.state_file, &st);
        let v = call_dispatch(
            &fx.paths,
            "trace_archive",
            &with_cursor(base_args(&fx, "trace_archive"), &c),
        );
        assert_cursor_rejected(&v, "sections");
        assert!(v["rejected_reason"].as_str().unwrap().contains("失效"));
    }

    // 3a. Relay file content modified (size + mtime bump).
    {
        let fx = setup_fx("cur03-r1");
        let c = first_cursor(&fx, "trace_relay");
        let rf = PathBuf::from(&fx.pr1).join(".lighthouse/relay/r05.md");
        write_text(&rf, "完全不同的长度内容，显著改变文件 size 与 mtime。\n");
        set_file_mtime_ms(&rf, 1_790_000_000_000);
        let v = call_dispatch(
            &fx.paths,
            "trace_relay",
            &with_cursor(base_args(&fx, "trace_relay"), &c),
        );
        assert_cursor_rejected(&v, "items");
        assert!(v["rejected_reason"].as_str().unwrap().contains("失效"));
    }

    // 3b. New .md file added to relay directory.
    {
        let fx = setup_fx("cur03-r2");
        let c = first_cursor(&fx, "trace_relay");
        let nf = PathBuf::from(&fx.pr1).join(".lighthouse/relay/new_added_cursor_invalidate.md");
        write_text(&nf, "new file\n");
        let v = call_dispatch(
            &fx.paths,
            "trace_relay",
            &with_cursor(base_args(&fx, "trace_relay"), &c),
        );
        assert_cursor_rejected(&v, "items");
        assert!(v["rejected_reason"].as_str().unwrap().contains("失效"));
    }

    // 4. Wire file appended (size change).
    {
        let fx = setup_fx("cur03-w");
        let c = first_cursor(&fx, "trace_wire");
        let wp = call_dispatch(&fx.paths, "trace_wire", &base_args(&fx, "trace_wire"))["wire_path"]
            .as_str()
            .unwrap()
            .to_string();
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().append(true).open(&wp).unwrap();
        f.write_all(b"{\"type\":\"usage.record\",\"time\":1780000010000}\n")
            .unwrap();
        drop(f);
        let v = call_dispatch(
            &fx.paths,
            "trace_wire",
            &with_cursor(base_args(&fx, "trace_wire"), &c),
        );
        assert_cursor_rejected(&v, "items");
        assert!(v["rejected_reason"].as_str().unwrap().contains("失效"));
    }

    // 5. Artifacts later-page file modified (sig covers all paths stat).
    {
        let fx = setup_fx("cur03-art");
        let c = first_cursor(&fx, "trace_artifacts");
        let last_p = fx.art_paths.last().unwrap().as_str().unwrap();
        write_text(
            &std::path::PathBuf::from(last_p),
            "changed content length substantially longer than before",
        );
        set_file_mtime_ms(&std::path::PathBuf::from(last_p), 1_791_000_000_000);
        let v = call_dispatch(
            &fx.paths,
            "trace_artifacts",
            &with_cursor(base_args(&fx, "trace_artifacts"), &c),
        );
        assert_cursor_rejected(&v, "items");
        assert_eq!(v["executed"], json!(false));
        assert!(v["rejected_reason"].as_str().unwrap().contains("失效"));
    }
}

#[test]
fn l13_bnd_01_max_chars_and_max_items_matrix() {
    let fx = setup_fx("bnd01");

    let mc_cases: Vec<(Option<Value>, u64, bool)> = vec![
        (None, 8000, false),
        (Some(json!(null)), 8000, false),
        (Some(json!(0)), 1, true),
        (Some(json!(1)), 1, false),
        (Some(json!(1999)), 1999, false),
        (Some(json!(2000)), 2000, false),
        (Some(json!(8000)), 8000, false),
        (Some(json!(20000)), 20000, false),
        (Some(json!(999999)), 20000, true),
        (Some(json!(-10)), 1, true),
        (Some(json!(2500.7)), 2500, false),
    ];

    for tool in TOOLS {
        for (mc_in, expected_applied, expected_clamped) in &mc_cases {
            let mut args = base_args(&fx, tool);
            // Use richer fixture args to exercise non-trivial page assembly at each budget.
            match tool {
                "trace_archive" => {
                    args = json!({"goal_id": fx.g1});
                }
                "trace_relay" => {
                    args = json!({"goal_id": fx.g1});
                }
                "trace_wire" => {
                    args = json!({"session_id": fx.sid, "max_items": 50});
                }
                "trace_artifacts" => {
                    args = json!({"paths": fx.art_paths, "with_sha256": true});
                }
                _ => {}
            }
            if let Some(mcv) = mc_in {
                args["max_chars"] = mcv.clone();
            } else {
                args.as_object_mut().unwrap().remove("max_chars");
            }
            let v = call_dispatch(&fx.paths, tool, &args);
            assert_eq!(
                v["applied_max_chars"],
                json!(expected_applied),
                "{tool} mc={mc_in:?}"
            );
            assert_eq!(
                v["max_chars_clamped"],
                json!(expected_clamped),
                "{tool} mc={mc_in:?} clamped"
            );
            assert_eq!(v["ok"], json!(true), "{tool} mc={mc_in:?} ok:true");
            assert!(pretty_len(&v) <= 20000);
        }

        for bad_mc in [json!("abc"), json!(true), json!([]), json!({})] {
            let mut args = base_args(&fx, tool);
            args["max_chars"] = bad_mc.clone();
            let v = call_dispatch(&fx.paths, tool, &args);
            assert_eq!(v["ok"], json!(false));
            assert!(v["rejected_reason"].as_str().unwrap().contains("max_chars"));
            assert_eq!(v["applied_max_chars"], json!(8000));
            assert_eq!(v["max_chars_clamped"], json!(false));
            assert_eq!(v[list_key_of(tool)], json!([]));
            assert_eq!(v["next_cursor"], Value::Null);
            assert!(pretty_len(&v) <= 2000);
        }

        // Unknown bypass fields ignored on all 4 tools.
        let mut flood = base_args(&fx, tool);
        flood["full"] = json!(true);
        flood["full_text"] = json!(true);
        flood["raw"] = json!(true);
        flood["raw_all"] = json!(true);
        flood["unbounded"] = json!(true);
        flood["no_limit"] = json!(true);
        flood["limit"] = json!(1);
        flood["offset"] = json!(99999);
        flood["max_chars"] = json!(999999);
        flood["max_items"] = json!(99999);
        let vf = call_dispatch(&fx.paths, tool, &flood);
        assert_eq!(vf["applied_max_chars"], json!(20000));
        assert_eq!(vf["max_chars_clamped"], json!(true));
        assert!(pretty_len(&vf) <= 20000);
    }

    let mi_cases: Vec<(Option<Value>, u64, bool)> = vec![
        (None, 50, false),
        (Some(json!(null)), 50, false),
        (Some(json!(0)), 1, true),
        (Some(json!(1)), 1, false),
        (Some(json!(50)), 50, false),
        (Some(json!(200)), 200, false),
        (Some(json!(201)), 200, true),
        (Some(json!(99999)), 200, true),
        (Some(json!(-3)), 1, true),
    ];
    for tool in ["trace_relay", "trace_wire"] {
        for (mi_in, exp_applied, exp_clamped) in &mi_cases {
            let mut args = if tool == "trace_relay" {
                json!({"goal_id": fx.g1, "max_chars": 20000})
            } else {
                json!({"session_id": fx.sid, "max_chars": 20000})
            };
            if let Some(miv) = mi_in {
                args["max_items"] = miv.clone();
            }
            let v = call_dispatch(&fx.paths, tool, &args);
            assert_eq!(v["ok"], json!(true));
            assert_eq!(
                v["applied_max_items"],
                json!(exp_applied),
                "{tool} mi={mi_in:?}"
            );
            assert_eq!(v["max_items_clamped"], json!(exp_clamped));
            assert!(v["items"].as_array().unwrap().len() <= *exp_applied as usize);
            assert!(pretty_len(&v) <= 20000);
        }
        for bad_mi in [json!("10"), json!(true), json!([]), json!({})] {
            let mut args = if tool == "trace_relay" {
                json!({"goal_id": fx.g1})
            } else {
                json!({"session_id": fx.sid})
            };
            args["max_items"] = bad_mi;
            let v = call_dispatch(&fx.paths, tool, &args);
            assert_eq!(v["ok"], json!(false));
            assert!(v["rejected_reason"].as_str().unwrap().contains("max_items"));
            assert!(v["applied_max_items"].is_u64());
            assert!(v["max_items_clamped"].is_boolean());
        }
    }
}

#[test]
fn l13_bnd_01_all_four_tools_explicit_max_chars_2000_ok_true() {
    let fx = setup_fx("bnd01-2000");
    for tool in TOOLS {
        let args = match tool {
            "trace_archive" => json!({"goal_id": fx.g1, "max_chars": 2000}),
            "trace_relay" => json!({"goal_id": fx.g1, "max_chars": 2000}),
            "trace_wire" => json!({"session_id": fx.sid, "max_chars": 2000}),
            "trace_artifacts" => {
                json!({"paths": fx.art_paths, "with_sha256": true, "max_chars": 2000})
            }
            _ => unreachable!(),
        };
        let v = call_dispatch(&fx.paths, tool, &args);
        assert_eq!(
            v["ok"],
            json!(true),
            "{tool} max_chars:2000 must be ok:true"
        );
        assert_eq!(v["applied_max_chars"], json!(2000));
        assert_eq!(v["max_chars_clamped"], json!(false));
        assert!(pretty_len(&v) <= 20000);
        match tool {
            "trace_archive" => {
                let secs = v["sections"].as_array().unwrap();
                assert!(!secs.is_empty());
                let sum: usize = secs
                    .iter()
                    .map(|s| s["text"].as_str().unwrap().chars().count())
                    .sum();
                assert!(sum <= 2000 && sum > 0);
            }
            "trace_relay" => {
                let items = v["items"].as_array().unwrap();
                assert!(!items.is_empty());
                let sum: usize = items
                    .iter()
                    .map(|it| it["excerpt"].as_str().unwrap().chars().count())
                    .sum();
                assert!(sum <= 2000 && sum > 0);
            }
            "trace_wire" => {
                let items = v["items"].as_array().unwrap();
                assert!(!items.is_empty());
                let sum: usize = items
                    .iter()
                    .map(|it| it["snippet"].as_str().unwrap().chars().count())
                    .sum();
                assert!(sum <= 2000 && sum > 0);
            }
            "trace_artifacts" => {
                let items = v["items"].as_array().unwrap();
                assert!(!items.is_empty());
                let sum: usize = items
                    .iter()
                    .map(|it| it["path"].as_str().unwrap().chars().count())
                    .sum();
                assert!(sum <= 2000);
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn l13_bnd_01_overlong_state_paths_rejected_bounded_no_echo() {
    let cap = lh_core::trace::common::MAX_TRACE_STATE_PATH_CHARS;
    assert_eq!(cap, 4096);

    let tmp = TempDir::new("bnd-state-path-len");
    let paths = tmp.paths();

    let run_reject = |tool: &str, args: &Value, label: &str| -> Value {
        let name_val = json!(tool);
        let v = lh_core::tools::dispatch_tool(&paths, Some(&name_val), args)
            .expect("dispatch_tool Ok(Value) maps to MCP isError=false");
        assert_eq!(v["ok"], json!(false), "{label} ok:false");
        assert_eq!(v["found"], json!(false), "{label} found:false");
        if tool == "trace_archive" {
            assert_eq!(v["sections"], json!([]), "{label} sections empty");
        } else {
            assert_eq!(v["items"], json!([]), "{label} items empty");
        }
        let pc = pretty_len(&v);
        assert!(pc <= 2000, "{label} pretty {pc} <= 2000");
        let reason = v["rejected_reason"]
            .as_str()
            .expect("rejected_reason string");
        assert!(!reason.is_empty(), "{label} reason non-empty");
        assert!(!reason.contains("不存在"), "{label} reason clean");
        let compact = serde_json::to_string(&v).unwrap();
        assert!(!compact.contains("不存在"), "{label} compact clean");
        let cover = if tool == "trace_archive" {
            "archive"
        } else {
            "relay"
        };
        assert_envelope(&v, tool, cover);
        v
    };

    let pr_long = format!("D:/{}", "a".repeat(25_000));
    assert_eq!(pr_long.chars().count(), 25_003);

    make_state_with_goals(
        &paths,
        json!({"goal_f1_s1": {"id": "goal_f1_s1", "project_root": pr_long}}),
    );
    let v1 = run_reject(
        "trace_archive",
        &json!({"goal_id": "goal_f1_s1"}),
        "S1 archive pr=25003",
    );
    assert_eq!(v1["project_root"], Value::Null);
    assert_eq!(v1["archive_path"], Value::Null);
    let c1 = serde_json::to_string(&v1).unwrap();
    assert!(!c1.contains(&pr_long) && !c1.contains(&"a".repeat(200)));
    println!(
        "F1_SCENARIO S1 tool=trace_archive pr_chars=25003 ok={} found={} pretty={} project_root_null={} archive_path_null={}",
        v1["ok"],
        v1["found"],
        pretty_len(&v1),
        v1["project_root"].is_null(),
        v1["archive_path"].is_null()
    );

    make_state_with_goals(
        &paths,
        json!({"goal_f1_s2": {"id": "goal_f1_s2", "project_root": pr_long}}),
    );
    let v2 = run_reject(
        "trace_relay",
        &json!({"goal_id": "goal_f1_s2"}),
        "S2 relay pr=25003",
    );
    assert_eq!(v2["project_root"], Value::Null);
    let c2 = serde_json::to_string(&v2).unwrap();
    assert!(!c2.contains(&pr_long) && !c2.contains(&"a".repeat(200)));
    println!(
        "F1_SCENARIO S2 tool=trace_relay pr_chars=25003 ok={} found={} pretty={} project_root_null={}",
        v2["ok"],
        v2["found"],
        pretty_len(&v2),
        v2["project_root"].is_null()
    );

    make_state_with_goals(
        &paths,
        json!({"goal_f1_s3": {"id": "goal_f1_s3", "project_root": pr_long, "archive_path": "not_md.txt"}}),
    );
    let v3 = run_reject(
        "trace_archive",
        &json!({"goal_id": "goal_f1_s3"}),
        "S3 archive pr=25003+non_md",
    );
    assert_eq!(v3["project_root"], Value::Null);
    assert_eq!(v3["archive_path"], Value::Null);
    let c3 = serde_json::to_string(&v3).unwrap();
    assert!(!c3.contains(&pr_long) && !c3.contains(&"a".repeat(200)));
    println!(
        "F1_SCENARIO S3 tool=trace_archive pr_chars=25003_non_md ok={} found={} pretty={} project_root_null={} archive_path_null={}",
        v3["ok"],
        v3["found"],
        pretty_len(&v3),
        v3["project_root"].is_null(),
        v3["archive_path"].is_null()
    );

    let pr_mid = format!("D:/{}", "a".repeat(3_000));
    assert_eq!(pr_mid.chars().count(), 3_003);
    make_state_with_goals(
        &paths,
        json!({"goal_f1_s4": {"id": "goal_f1_s4", "project_root": pr_mid, "archive_path": "not_md.txt"}}),
    );
    let v4 = run_reject(
        "trace_archive",
        &json!({"goal_id": "goal_f1_s4"}),
        "S4 archive pr=3003+non_md",
    );
    assert_eq!(v4["project_root"], Value::Null);
    assert_eq!(v4["archive_path"], Value::Null);
    let c4 = serde_json::to_string(&v4).unwrap();
    assert!(!c4.contains(&pr_mid) && !c4.contains(&"a".repeat(200)));
    println!(
        "F1_SCENARIO S4 tool=trace_archive pr_chars=3003_non_md ok={} found={} pretty={} project_root_null={} archive_path_null={}",
        v4["ok"],
        v4["found"],
        pretty_len(&v4),
        v4["project_root"].is_null(),
        v4["archive_path"].is_null()
    );

    let pr_dir = tmp.path().join("proj_normal");
    write_text(&pr_dir.join(".lighthouse/enabled"), "");
    let pr_normal = pr_dir.to_string_lossy().to_string();
    let ap_long = format!("{}.md", "c".repeat(25_000));
    assert_eq!(ap_long.chars().count(), 25_003);
    make_state_with_goals(
        &paths,
        json!({"goal_f1_s5": {"id": "goal_f1_s5", "project_root": pr_normal, "archive_path": ap_long}}),
    );
    let v5 = run_reject(
        "trace_archive",
        &json!({"goal_id": "goal_f1_s5"}),
        "S5 archive ap=25003",
    );
    assert_eq!(v5["archive_path"], Value::Null);
    assert!(
        v5["project_root"]
            .as_str()
            .is_some_and(|s| s.chars().count() <= 4096)
    );
    let c5 = serde_json::to_string(&v5).unwrap();
    assert!(!c5.contains(&ap_long) && !c5.contains(&"c".repeat(200)));
    println!(
        "F1_SCENARIO S5 tool=trace_archive ap_chars=25003 ok={} found={} pretty={} project_root_null={} archive_path_null={}",
        v5["ok"],
        v5["found"],
        pretty_len(&v5),
        v5["project_root"].is_null(),
        v5["archive_path"].is_null()
    );
}
