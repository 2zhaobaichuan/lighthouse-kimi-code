mod l13_support;

use std::collections::BTreeSet;

use l13_support::*;
use serde_json::{Map, Value, json};

use lh_core::config::{Config, DEFAULT_TRACE_ENABLED, KNOWN_KEYS, build_config};
use lh_core::trace::{TRACE_NOT_FOUND_NOTE, read_trace_enabled};

#[test]
fn l13_cfg_01_trace_enabled_config_contract_and_parity_kept() {
    assert_eq!(KNOWN_KEYS.len(), 28);
    assert!(KNOWN_KEYS.contains(&"trace_enabled"));
    assert!(
        KNOWN_KEYS.contains(&"continuation_enabled"),
        "L14 key exists in KNOWN_KEYS"
    );
    let default_trace_flag: bool = DEFAULT_TRACE_ENABLED;
    assert!(default_trace_flag);
    assert!(Config::default().trace_enabled);

    let v = serde_json::to_value(Config::default()).unwrap();
    let obj = v.as_object().unwrap();
    assert_eq!(obj.len(), 28);
    assert_eq!(obj.get("trace_enabled"), Some(&json!(true)));
    assert!(Config::default().extra.get("trace_enabled").is_none());
    assert!(!Config::default().extra.contains_key("continuation_enabled"));

    for raw in [
        json!(true),
        json!("false"),
        json!("0"),
        json!(0),
        json!(1),
        Value::Null,
        json!({}),
        json!([]),
    ] {
        let mut m = Map::new();
        m.insert("trace_enabled".into(), raw.clone());
        let cfg = build_config(Some(m)).unwrap();
        assert!(
            cfg.trace_enabled,
            "only literal false disables: input {raw}"
        );
        assert!(!cfg.extra.contains_key("trace_enabled"));
    }
    let mut missing_map = Map::new();
    missing_map.insert("launch".into(), json!("none"));
    assert!(build_config(Some(missing_map)).unwrap().trace_enabled);

    let mut false_map = Map::new();
    false_map.insert("trace_enabled".into(), json!(false));
    assert!(!build_config(Some(false_map)).unwrap().trace_enabled);

    // read_trace_enabled uses read-only config path: corrupt config -> default true, no dir creation, no writeback.
    let tmp = TempDir::new("cfg01-ro");
    let paths = tmp.paths();
    assert!(!paths.state_dir.exists());
    assert!(read_trace_enabled(&paths));
    assert!(
        !paths.state_dir.exists(),
        "read_trace_enabled must not create state_dir"
    );
    write_text(&paths.config_file, "{ bad config json");
    assert!(read_trace_enabled(&paths));
    assert_eq!(
        std::fs::read_to_string(&paths.config_file).unwrap(),
        "{ bad config json"
    );
    assert!(!paths.lock_file.exists());

    write_json(&paths.config_file, &json!({"trace_enabled": false}));
    assert!(!read_trace_enabled(&paths));

    // Original 26 key assertions still present in config_parity.rs.
    let src = include_str!("config_parity.rs");
    let start = src
        .find("fn defaults_for_all_27_keys()")
        .expect("27 keys test fn exists");
    let tail = &src[start..];
    let end = tail.find("\n#[test]").unwrap_or(tail.len());
    let body = &tail[..end];
    for field in [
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
    ] {
        assert!(body.contains(field), "defaults test still checks {field}");
    }
    for orig_fn in [
        "host_existing_001_threshold_default_0_5",
        "host_existing_002_model_limit_default_null",
        "host_existing_003_launch_none_accepted",
        "host_existing_004_reminder_step_pct_default_5",
        "host_existing_007_threshold_50_normalized_to_0_5",
        "host_existing_159_config_corrupt_fail_closed",
        "governance_enabled_only_literal_false_disables",
    ] {
        assert!(
            src.contains(orig_fn),
            "original parity test {orig_fn} retained"
        );
    }
}

#[test]
fn l13_zw_01_full_tree_snapshot_unchanged_across_all_call_types() {
    let tmp = TempDir::new("zw01");
    let paths = tmp.paths();
    let pr_dir = tmp.path().join("proj");
    write_text(&pr_dir.join(".lighthouse/enabled"), "");
    let ap = pr_dir.join(".lighthouse/goals/g.md");
    write_text(
        &ap,
        &format!(
            "## 所需能力\n{}\n## 用户长期指令\n- 指令甲\n## 下一步\n{}\n## 待拍板\n- 无\n",
            "能力原文\n".repeat(1500),
            "步骤\n".repeat(1500)
        ),
    );
    let pr_str = pr_dir.to_string_lossy().to_string();
    make_state_with_goals(
        &paths,
        json!({
            "goal_zw": {"id": "goal_zw", "project_root": pr_str, "archive_path": ap.to_string_lossy().to_string()}
        }),
    );
    write_json(
        &paths.config_file,
        &json!({"trace_enabled": true, "governance_enabled": true}),
    );
    // Put a valid .bak copy in advance as well.
    let bak = lh_core::with_suffix(&paths.state_file, ".bak");
    std::fs::copy(&paths.state_file, &bak).unwrap();

    write_text(
        &pr_dir.join(lh_core::HANDOFF_FILENAME),
        "目标ID：goal_zw\n交接内容\n",
    );
    write_text(&pr_dir.join(lh_core::HISTORY_LOG_FILENAME), "# 历史\n");
    for i in 0..6usize {
        write_text(
            &pr_dir.join(".lighthouse/relay").join(format!("{i}.md")),
            &format!("接力 {i} {}", "内容\n".repeat(200)),
        );
    }
    let wire_p = write_session_wire(
        &paths,
        "session_zw_1",
        "main",
        "{\"type\":\"tool.call\",\"x\":1}\n{\"type\":\"prompt.completed\",\"reason\":\"completed\"}\n",
    );
    assert!(wire_p.exists());
    assert!(!paths.lock_file.exists());
    assert!(!paths.log_file.exists());

    let art_p = pr_dir.join("artifact_out.bin");
    write_bytes(&art_p, b"\x00\xff\x01binary");
    let art_str = art_p.to_string_lossy().to_string();

    // Phase 1: normal + full multi-page traversals + found:false + rejections + bad cursors.
    let before = snapshot_tree(tmp.path());
    assert!(
        !before
            .keys()
            .any(|k| k.contains("state.lock") || k.contains("monitor.log"))
    );

    let base_args_for = |tool: &str| -> Value {
        match tool {
            "trace_archive" => json!({"goal_id": "goal_zw", "max_chars": 4000}),
            "trace_relay" => json!({"goal_id": "goal_zw", "max_items": 2}),
            "trace_wire" => json!({"session_id": "session_zw_1", "max_items": 1}),
            "trace_artifacts" => {
                json!({"paths": [art_str, tmp.str_path("proj/none_a.txt"), tmp.str_path("proj/none_b.txt")], "with_sha256": true, "max_chars": 2000})
            }
            _ => unreachable!(),
        }
    };

    for tool in [
        "trace_archive",
        "trace_relay",
        "trace_wire",
        "trace_artifacts",
    ] {
        let list_key = if tool == "trace_archive" {
            "sections"
        } else {
            "items"
        };
        // Full multi-page traversal.
        let mut cursor: Option<Value> = None;
        let mut pages = 0;
        loop {
            let mut a = base_args_for(tool);
            if let Some(c) = &cursor {
                a["cursor"] = c.clone();
            }
            let v = call_dispatch(&paths, tool, &a);
            assert_eq!(v["ok"], json!(true));
            cursor = if v["next_cursor"].is_string() {
                Some(v["next_cursor"].clone())
            } else {
                None
            };
            pages += 1;
            if cursor.is_none() || pages > 50 {
                break;
            }
        }
        // found:false normal responses
        let nf_args = match tool {
            "trace_archive" => json!({"goal_id": "goal_not_here"}),
            "trace_relay" => json!({"goal_id": "goal_not_here"}),
            "trace_wire" => {
                json!({"session_id": "session_zw_1", "keyword": "NEVER_MATCH_THIS_KEYWORD_ZZZ"})
            }
            "trace_artifacts" => {
                json!({"paths": [tmp.str_path("missing_one"), tmp.str_path("missing_two")]})
            }
            _ => unreachable!(),
        };
        let v_nf = call_dispatch(&paths, tool, &nf_args);
        assert_eq!(v_nf["found"], json!(false));
        assert_eq!(v_nf["ok"], json!(true));
        assert_found_false_clean_strict(&v_nf);

        // Param rejections
        let bad_param = match tool {
            "trace_archive" => json!({"goal_id": ""}),
            "trace_relay" => json!({"goal_id": "goal_zw", "since": "昨天"}),
            "trace_wire" => json!({"session_id": "../escape"}),
            "trace_artifacts" => json!({"paths": "bad"}),
            _ => unreachable!(),
        };
        assert_eq!(call_dispatch(&paths, tool, &bad_param)["ok"], json!(false));

        // Bad cursors and filter mismatch
        for bad_c in ["zzzz-not-hex", "00", "abcdef"] {
            let mut a = base_args_for(tool);
            a["cursor"] = json!(bad_c);
            let v = call_dispatch(&paths, tool, &a);
            assert_eq!(v["ok"], json!(false));
            assert_eq!(v[list_key], json!([]));
        }
        let good_c = call_dispatch(&paths, tool, &base_args_for(tool));
        if good_c["next_cursor"].is_string() {
            let mut changed = base_args_for(tool);
            changed["cursor"] = good_c["next_cursor"].clone();
            if tool == "trace_archive" {
                changed["goal_id"] = json!("goal_other");
            } else if tool == "trace_relay" {
                changed["since"] = json!(1);
            } else if tool == "trace_wire" {
                changed["keyword"] = json!("other_kw");
            } else {
                changed["with_sha256"] = json!(true);
            }
            assert_eq!(call_dispatch(&paths, tool, &changed)["ok"], json!(false));
        }
    }
    let over200: Vec<Value> = (0..205).map(|i| json!(format!("p{i}"))).collect();
    assert_eq!(
        call_dispatch(&paths, "trace_artifacts", &json!({"paths": over200}))["executed"],
        json!(false)
    );

    let after_p1 = snapshot_tree(tmp.path());
    assert_eq!(
        after_p1, before,
        "ZW-01 phase1 tree sha/bytes/mtime/paths identical"
    );
    assert!(
        !after_p1
            .keys()
            .any(|k| k.contains(".lighthouse/governance")),
        "no governance dir created"
    );
    assert!(!tmp.path().to_string_lossy().is_empty());

    // Phase 2: corrupt main state -> .bak fallback, still zero writes to main/.bak/tree.
    std::fs::write(&paths.state_file, b"{corrupt main state!!").unwrap();
    let before_bak_phase = snapshot_tree(tmp.path());
    let v_arc_bak = call_dispatch(
        &paths,
        "trace_archive",
        &json!({"goal_id": "goal_zw", "max_chars": 4000}),
    );
    assert_eq!(v_arc_bak["ok"], json!(true));
    assert_eq!(v_arc_bak["found"], json!(true));
    let v_rly_bak = call_dispatch(&paths, "trace_relay", &json!({"goal_id": "goal_zw"}));
    assert_eq!(v_rly_bak["ok"], json!(true));
    assert_eq!(v_rly_bak["found"], json!(true));
    let v_wir_bak = call_dispatch(&paths, "trace_wire", &json!({"session_id": "session_zw_1"}));
    assert_eq!(v_wir_bak["ok"], json!(true));
    let v_art_bak = call_dispatch(&paths, "trace_artifacts", &json!({"paths": [art_str]}));
    assert_eq!(v_art_bak["ok"], json!(true));
    assert_eq!(
        snapshot_tree(tmp.path()),
        before_bak_phase,
        "bak fallback zero write"
    );
    assert_eq!(
        std::fs::read(&paths.state_file).unwrap(),
        b"{corrupt main state!!"
    );

    // Phase 3: corrupt config JSON -> read_trace_enabled defaults true, config not rewritten.
    std::fs::write(&paths.config_file, b"not valid json {{{").unwrap();
    let before_cfg_phase = snapshot_tree(tmp.path());
    let v_cfg_corrupt = call_dispatch(&paths, "trace_artifacts", &json!({"paths": [art_str]}));
    assert_eq!(v_cfg_corrupt["ok"], json!(true));
    assert_eq!(snapshot_tree(tmp.path()), before_cfg_phase);

    // Extra governance dir absence assertion.
    let gov_dir = pr_dir.join(".lighthouse/governance");
    assert!(!gov_dir.exists(), "no .lighthouse/governance created");
}

#[test]
fn l13_zw_02_missing_state_dir_not_created_and_static_write_scan() {
    // Static scan over src/trace for all write/mkdir/load_state/etc substrings.
    let hits = scan_trace_src_for_patterns(WRITE_FORBIDDEN_PATTERNS);
    assert!(
        hits.is_empty(),
        "write forbidden patterns found in src/trace: {hits:?}"
    );

    // Negative self-proof that scanner is not vacuously green.
    let fake1 =
        "fn evil(p: &Path) { std::fs::write(p, b\"x\").unwrap(); fs::create_dir_all(p).unwrap(); }";
    let f1 = find_forbidden_patterns(fake1, WRITE_FORBIDDEN_PATTERNS);
    assert!(f1.contains(&"fs::write".to_string()));
    assert!(f1.contains(&"create_dir".to_string()));
    let fake2 = "fn evil2(p: &Path) { let f = std::fs::File::create(p); paths.ensure_dirs(); }";
    let f2 = find_forbidden_patterns(fake2, WRITE_FORBIDDEN_PATTERNS);
    assert!(f2.contains(&"File::create".to_string()));
    assert!(f2.contains(&".ensure_dirs(".to_string()));
    let fake3 = "fn evil3(p: &Paths) { let _ = load_state(p); let _ = fs::read(\"a\"); }";
    let f3 = find_forbidden_patterns(fake3, WRITE_FORBIDDEN_PATTERNS);
    assert!(f3.contains(&"load_state".to_string()));
    assert!(f3.contains(&"fs::read(".to_string()));

    // Runtime: home exists, state_dir absent, wire & artifact files exist OUTSIDE state_dir.
    let tmp = TempDir::new("zw02");
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let paths = lh_core::Paths::new(&home);
    assert!(!paths.state_dir.exists());

    let ext_file = tmp.path().join("outside_artifact.txt");
    write_text(&ext_file, "external file content");
    let wire_p = write_session_wire(
        &paths,
        "session_zw02_s",
        "main",
        "{\"type\":\"prompt.completed\",\"reason\":\"completed\"}\n",
    );
    assert!(wire_p.starts_with(&home));
    assert!(!paths.state_dir.exists(), "setup must not create state_dir");

    let home_entries_before: BTreeSet<String> = std::fs::read_dir(&home)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    let snap_before = snapshot_tree(tmp.path());

    for _round in 0..3 {
        let v_arc = call_dispatch(&paths, "trace_archive", &json!({"goal_id": "goal_x"}));
        assert_eq!(v_arc["ok"], json!(true));
        assert_eq!(v_arc["found"], json!(false));

        let v_rly = call_dispatch(&paths, "trace_relay", &json!({"goal_id": "goal_x"}));
        assert_eq!(v_rly["ok"], json!(true));
        assert_eq!(v_rly["found"], json!(false));

        let v_wir = call_dispatch(
            &paths,
            "trace_wire",
            &json!({"session_id": "session_zw02_s"}),
        );
        assert_eq!(v_wir["ok"], json!(true));
        assert_eq!(v_wir["found"], json!(true));

        let v_art = call_dispatch(
            &paths,
            "trace_artifacts",
            &json!({"paths": [ext_file.to_string_lossy().to_string()]}),
        );
        assert_eq!(v_art["ok"], json!(true));
        assert_eq!(v_art["found"], json!(true));

        // Bad params and bad cursors too.
        assert_eq!(
            call_dispatch(&paths, "trace_archive", &json!({"goal_id": ""}))["ok"],
            json!(false)
        );
        assert_eq!(
            call_dispatch(
                &paths,
                "trace_wire",
                &json!({"session_id": "..", "cursor": "bad"})
            )["ok"],
            json!(false)
        );
        assert_eq!(
            call_dispatch(
                &paths,
                "trace_relay",
                &json!({"goal_id": "g", "cursor": "badhex"})
            )["ok"],
            json!(false)
        );
        assert_eq!(
            call_dispatch(&paths, "trace_artifacts", &json!({"paths": [1, 2]}))["ok"],
            json!(false)
        );
    }

    assert!(
        !paths.state_dir.exists(),
        "state_dir still not created after many calls"
    );
    let home_entries_after: BTreeSet<String> = std::fs::read_dir(&home)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(
        home_entries_before, home_entries_after,
        "tmp HOME immediate children identical"
    );
    assert_eq!(
        snapshot_tree(tmp.path()),
        snap_before,
        "whole tmp tree unchanged"
    );

    // Even when home dir itself is missing, tools do not create home or state_dir.
    let ghost_home = tmp.path().join("ghost_home_xyz");
    let ghost_paths = lh_core::Paths::new(&ghost_home);
    let _ = call_dispatch(&ghost_paths, "trace_archive", &json!({"goal_id": "g"}));
    let _ = call_dispatch(&ghost_paths, "trace_relay", &json!({"goal_id": "g"}));
    let _ = call_dispatch(
        &ghost_paths,
        "trace_wire",
        &json!({"session_id": "s_ghost"}),
    );
    let _ = call_dispatch(
        &ghost_paths,
        "trace_artifacts",
        &json!({"paths": [ext_file.to_string_lossy().to_string()]}),
    );
    assert!(!ghost_home.exists(), "ghost home never created");
    assert_eq!(snapshot_tree(tmp.path()), snap_before);
}

#[test]
fn l13_nl_01_static_purity_and_runtime_found_false_rules() {
    let purity_hits = scan_trace_src_for_patterns(PURITY_FORBIDDEN_PATTERNS);
    assert!(
        purity_hits.is_empty(),
        "purity patterns found in src/trace: {purity_hits:?}"
    );

    // Negative self-proofs for purity patterns.
    for (fake, expected_pat) in [
        ("let r = Regex::new(\"x\");", "Regex"),
        ("let r = RegexBuilder::new(\"x\");", "RegexBuilder"),
        ("if re.is_match(s) {}", "is_match("),
        ("let s = score(text);", "score("),
        ("let c = classify(text);", "classify("),
        ("let i = intent_of(u);", "intent_of("),
        ("if text.contains(\"不要\") {}", ".contains(\"不要"),
        ("if text.contains(\"别\") {}", ".contains(\"别"),
    ] {
        let found = find_forbidden_patterns(fake, PURITY_FORBIDDEN_PATTERNS);
        assert!(
            found.iter().any(|f| f == expected_pat),
            "negative self-proof failed for {fake} expecting {expected_pat}, got {found:?}"
        );
    }

    // Negative self-proof of runtime found:false checker via catch_unwind.
    let bad_fake = json!({"found": false, "note": "档案不存在"});
    let panicked = std::panic::catch_unwind(|| assert_found_false_clean_strict(&bad_fake));
    assert!(panicked.is_err(), "checker must reject 不存在");
    let bad_str_false = json!({"found": "false", "note": "ok text"});
    assert!(std::panic::catch_unwind(|| assert_found_false_clean_strict(&bad_str_false)).is_err());
    let bad_deleted = json!({"found": false, "note": "该档案已被删除"});
    assert!(std::panic::catch_unwind(|| assert_found_false_clean_strict(&bad_deleted)).is_err());
    assert_found_false_clean_strict(&json!({"found": false, "note": TRACE_NOT_FOUND_NOTE}));

    // Collect >=20 distinct runtime found:false responses across all 4 tools.
    let tmp = TempDir::new("nl01");
    let paths = tmp.paths();
    let pr_dir = tmp.path().join("p");
    write_text(&pr_dir.join(".lighthouse/enabled"), "");
    let pr_str = pr_dir.to_string_lossy().to_string();
    make_state_with_goals(
        &paths,
        json!({
            "goal_nl_ok": {"id": "goal_nl_ok", "project_root": pr_str, "archive_path": pr_dir.join("missing_arc.md").to_string_lossy().to_string()}
        }),
    );
    write_session_wire(
        &paths,
        "session_nl_1",
        "main",
        "{\"type\":\"prompt.completed\",\"reason\":\"failed\"}\n{\"type\":\"mcp.tools_discovered\"}\n",
    );

    let mut found_false_list: Vec<Value> = Vec::new();
    let mut push = |tool: &str, args: &Value| {
        let v = call_dispatch(&paths, tool, args);
        assert_eq!(v["found"], json!(false));
        assert_found_false_clean_strict(&v);
        found_false_list.push(v);
    };

    // archive found:false (ok:true and ok:false).
    push("trace_archive", &json!({"goal_id": "unknown_g1"}));
    push("trace_archive", &json!({"goal_id": "goal_nl_ok"})); // goal exists, archive file absent
    push("trace_archive", &json!({"goal_id": ""}));
    push("trace_archive", &json!({"goal_id": 7}));
    push(
        "trace_archive",
        &json!({"goal_id": "unknown_g1", "cursor": "bad-hex"}),
    );
    push(
        "trace_archive",
        &json!({"goal_id": "unknown_g1", "max_chars": "bad"}),
    );

    // relay found:false.
    push("trace_relay", &json!({"goal_id": "unknown_g1"}));
    push("trace_relay", &json!({"goal_id": "goal_nl_ok"})); // goal has project_root, relay files absent
    push("trace_relay", &json!({"goal_id": ""}));
    push(
        "trace_relay",
        &json!({"goal_id": "unknown_g1", "cursor": "zz"}),
    );
    push(
        "trace_relay",
        &json!({"goal_id": "unknown_g1", "max_chars": true}),
    );

    // wire found:false.
    push("trace_wire", &json!({"session_id": "session_never_l13"}));
    push(
        "trace_wire",
        &json!({"session_id": "session_nl_1", "agent_id": "agent-absent"}),
    );
    push(
        "trace_wire",
        &json!({"session_id": "session_nl_1", "keyword": "NO_SUCH_KEYWORD_98765"}),
    ); // interrupted true + found false
    push("trace_wire", &json!({"session_id": ".."}));
    push(
        "trace_wire",
        &json!({"session_id": "session_never_l13", "cursor": "abcd"}),
    );
    push(
        "trace_wire",
        &json!({"session_id": "session_never_l13", "max_items": "x"}),
    );

    // artifacts found:false.
    push(
        "trace_artifacts",
        &json!({"paths": [tmp.str_path("m1"), tmp.str_path("m2")]}),
    );
    push("trace_artifacts", &json!({"paths": []}));
    push("trace_artifacts", &json!({"paths": "not-arr"}));
    push("trace_artifacts", &json!({"paths": [123]}));
    let many: Vec<Value> = (0..201).map(|i| json!(format!("x{i}"))).collect();
    push("trace_artifacts", &json!({"paths": many}));
    push(
        "trace_artifacts",
        &json!({"paths": [tmp.str_path("m1")], "cursor": "bad"}),
    );

    assert!(
        found_false_list.len() >= 20,
        "collected {}",
        found_false_list.len()
    );
    for v in &found_false_list {
        assert_found_false_clean_strict(v);
    }
    assert_eq!(TRACE_NOT_FOUND_NOTE, lh_core::trace::TRACE_NOT_FOUND_NOTE);
}
