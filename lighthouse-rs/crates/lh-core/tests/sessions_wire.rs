mod l02_support;

use std::path::PathBuf;

use l02_support::*;
use lh_core::paths::{Paths, join_node_path};
use lh_core::wire::{
    TokenAcc, collect_newest_token, is_main_agent_event, latest_wire_event, read_range,
    scan_backward, scan_forward, token_amount_of,
};
use lh_core::{clear_session_dir_cache, find_session_dir, find_wire_file, resolve_session_cwd};
use serde_json::json;

// ---------------------------------------------------------------- findSessionDir / findWireFile
#[test]
fn find_session_dir_empty_missing_and_nested_wire_preference() {
    let tmp = TempDir::new("lsd");
    let paths = Paths::new(tmp.path());
    assert_eq!(find_session_dir(&paths, ""), None);
    assert_eq!(find_session_dir(&paths, "session_nope"), None);
    std::fs::create_dir_all(paths.sessions_dir()).unwrap();
    assert_eq!(find_session_dir(&paths, "session_nope"), None);

    // Both agents/main/wire.jsonl and legacy wire.jsonl exist -> nested wins.
    let s1 = "session_both";
    let d1 = session_dir(&paths, "wd_test", s1);
    let main1 = join_node_path(&d1, &["agents", "main"]);
    std::fs::create_dir_all(&main1).unwrap();
    let nested = join_node_path(&main1, &["wire.jsonl"]);
    std::fs::write(&nested, "{}\n").unwrap();
    std::fs::write(join_node_path(&d1, &["wire.jsonl"]), "{}\n").unwrap();
    assert_eq!(find_session_dir(&paths, s1), Some(d1.clone()));
    assert_eq!(find_wire_file(&paths, s1), Some(nested));

    // Only legacy wire.jsonl -> legacy path.
    let s2 = "session_legacy";
    let d2 = session_dir(&paths, "wd_other", s2);
    std::fs::create_dir_all(&d2).unwrap();
    let legacy = join_node_path(&d2, &["wire.jsonl"]);
    std::fs::write(&legacy, "{}\n").unwrap();
    assert_eq!(find_wire_file(&paths, s2), Some(legacy));

    // Session dir exists but has no wire -> None.
    let s3 = "session_nowire";
    std::fs::create_dir_all(session_dir(&paths, "wd_test", s3)).unwrap();
    assert_eq!(find_wire_file(&paths, s3), None);
}

#[test]
fn find_session_dir_cache_invalidation() {
    clear_session_dir_cache();
    let tmp = TempDir::new("lsd-cache");
    let paths = Paths::new(tmp.path());
    let sid = "session_cached";
    let ws1_dir = session_dir(&paths, "ws1", sid);
    std::fs::create_dir_all(&ws1_dir).unwrap();
    let first = find_session_dir(&paths, sid).expect("found under ws1");
    assert_eq!(first, ws1_dir);

    // Cache hit: adding another ws dir must not replace the cached entry while it exists.
    let ws2_dir = session_dir(&paths, "ws2", sid);
    std::fs::create_dir_all(&ws2_dir).unwrap();
    assert_eq!(find_session_dir(&paths, sid), Some(ws1_dir.clone()));

    // Removing the cached directory invalidates it; the session is re-discovered under ws2.
    std::fs::remove_dir_all(&ws1_dir).unwrap();
    assert_eq!(find_session_dir(&paths, sid), Some(ws2_dir));

    // Removing it too -> None (stale cache entry dropped).
    std::fs::remove_dir_all(session_dir(&paths, "ws2", sid)).unwrap();
    assert_eq!(find_session_dir(&paths, sid), None);
}

#[test]
fn resolve_session_cwd_trusts_state_json() {
    let tmp = TempDir::new("cwd");
    let paths = Paths::new(tmp.path());
    let sid = "session_cwd";
    let dir = session_dir(&paths, "wd", sid);
    let main = join_node_path(&dir, &["agents", "main"]);
    std::fs::create_dir_all(&main).unwrap();
    std::fs::write(join_node_path(&main, &["wire.jsonl"]), "{}\n").unwrap();

    std::fs::write(
        join_node_path(&dir, &["state.json"]),
        json!({"id": sid, "cwd": "  /proj/x  "}).to_string(),
    )
    .unwrap();
    assert_eq!(
        resolve_session_cwd(&paths, sid),
        Some("/proj/x".to_string())
    );

    std::fs::write(
        join_node_path(&dir, &["state.json"]),
        json!({"id": sid, "cwd": "\u{FEFF}/proj/bom\u{FEFF}"}).to_string(),
    )
    .unwrap();
    assert_eq!(
        resolve_session_cwd(&paths, sid),
        Some("/proj/bom".to_string())
    );

    for bad in [
        json!({"id": sid, "cwd": "   "}).to_string(),
        json!({"id": sid, "cwd": 5}).to_string(),
        json!({"id": sid}).to_string(),
        "{ broken".to_string(),
    ] {
        std::fs::write(join_node_path(&dir, &["state.json"]), bad).unwrap();
        assert_eq!(resolve_session_cwd(&paths, sid), None);
    }
    std::fs::remove_file(join_node_path(&dir, &["state.json"])).unwrap();
    assert_eq!(resolve_session_cwd(&paths, sid), None);
    assert_eq!(resolve_session_cwd(&paths, "session_missing"), None);
}

#[test]
fn paths_forward_slash_home_normalized_like_node_join() {
    let tmp = TempDir::new("slash");
    let raw_home = tmp.path().to_string_lossy().replace('\\', "/");
    let paths = Paths::new(raw_home);
    let wire = create_session(&paths, "wd", "session_slash", "{}\n");
    let as_string = wire.to_string_lossy().to_string();
    #[cfg(windows)]
    assert!(
        !as_string.contains('/'),
        "Node path.join emits backslashes: {as_string}"
    );
    assert_eq!(
        find_wire_file(&paths, "session_slash"),
        Some(PathBuf::from(as_string))
    );
}

#[test]
fn iso8601_utc_ms_matches_to_iso_string_zero_and_negative() {
    use lh_core::time_util::iso8601_utc_ms;
    assert_eq!(iso8601_utc_ms(0), "1970-01-01T00:00:00.000Z");
    assert_eq!(iso8601_utc_ms(-1), "1969-12-31T23:59:59.999Z");
    assert_eq!(iso8601_utc_ms(-1500), "1969-12-31T23:59:58.500Z");
    assert_eq!(iso8601_utc_ms(-86_400_000), "1969-12-31T00:00:00.000Z");
    assert_eq!(
        iso8601_utc_ms(1_700_000_000_123),
        "2023-11-14T22:13:20.123Z"
    );
    // `new Date(ms)` TimeClip truncates fractional milliseconds toward zero.
    assert_eq!((-0.5_f64) as i64, 0);
    assert_eq!((-1500.9_f64) as i64, -1500);
    assert_eq!(iso8601_utc_ms(-1500), "1969-12-31T23:59:58.500Z");
}

// ---------------------------------------------------------------- readRange
#[test]
fn read_range_bounds_and_lossy_utf8() {
    let tmp = TempDir::new("rr");
    let p = tmp.path().join("ascii.txt");
    std::fs::write(&p, b"0123456789").unwrap();
    assert_eq!(read_range(&p, 0, 10), "0123456789");
    assert_eq!(read_range(&p, 2, 5), "234");
    assert_eq!(read_range(&p, 5, 5), "");
    assert_eq!(read_range(&p, 7, 3), "");
    assert_eq!(read_range(&p, 8, 100), "89");
    assert_eq!(read_range(&p, 100, 200), "");
    assert_eq!(read_range(&tmp.path().join("missing.txt"), 0, 10), "");

    let lossy = tmp.path().join("bad.bin");
    std::fs::write(&lossy, b"ab\xFF\xFEcd").unwrap();
    assert_eq!(read_range(&lossy, 0, 6), "ab\u{FFFD}\u{FFFD}cd");
    // Truncated multi-byte sequence at end -> one replacement.
    std::fs::write(&lossy, b"a\xE4\xB8").unwrap();
    assert_eq!(read_range(&lossy, 0, 3), "a\u{FFFD}");
    // Overlong sequence: 3 replacements (WHATWG maximal-subpart rule).
    std::fs::write(&lossy, b"\xE0\x80\x80").unwrap();
    assert_eq!(read_range(&lossy, 0, 3), "\u{FFFD}\u{FFFD}\u{FFFD}");
    // UTF-8 encoded surrogate: 3 replacements.
    std::fs::write(&lossy, b"\xED\xA0\x80").unwrap();
    assert_eq!(read_range(&lossy, 0, 3), "\u{FFFD}\u{FFFD}\u{FFFD}");
    // Valid three-byte char split by the range end -> one replacement.
    std::fs::write(&lossy, "中".as_bytes()).unwrap();
    assert_eq!(read_range(&lossy, 0, 2), "\u{FFFD}");
    assert_eq!(read_range(&lossy, 0, 3), "中");
}

// ---------------------------------------------------------------- tokenAmountOf / isMainAgentEvent
#[test]
fn token_amount_of_ladder_and_usage_sum() {
    let a = token_amount_of(&json!({"type":"token_counting.measured","tokens":60000})).unwrap();
    assert_eq!((a.tokens, a.source), (60000.0, "measured"));
    let b =
        token_amount_of(&json!({"type":"token_counting.turn_recorded","tokens":70000})).unwrap();
    assert_eq!((b.tokens, b.source), (70000.0, "turn_recorded"));
    // usage.record carrying a numeric tokens field takes the tokens branch -> "measured".
    let quirk = token_amount_of(&json!({
        "type":"usage.record","tokens":123,"usage":{"inputOther":900}
    }))
    .unwrap();
    assert_eq!((quirk.tokens, quirk.source), (123.0, "measured"));
    let float = token_amount_of(&json!({"type":"token_counting.measured","tokens":123.5})).unwrap();
    assert_eq!(float.tokens, 123.5);

    assert!(token_amount_of(&json!({"type":"token_counting.measured","tokens":0})).is_none());
    assert!(token_amount_of(&json!({"type":"token_counting.measured","tokens":-5})).is_none());
    assert!(token_amount_of(&json!({"type":"token_counting.measured","tokens":"60000"})).is_none());
    let four = token_amount_of(&json!({
        "type":"usage.record",
        "usage":{"inputOther":14054,"output":917,"inputCacheRead":60160,"inputCacheCreation":10}
    }))
    .unwrap();
    assert_eq!((four.tokens, four.source), (75141.0, "usage"));
    let strings = token_amount_of(&json!({
        "type":"usage.record",
        "usage":{"inputOther":"5000","output":"100.5","inputCacheRead":null,"inputCacheCreation":"abc"}
    }))
    .unwrap();
    assert_eq!((strings.tokens, strings.source), (5100.5, "usage"));
    assert!(
        token_amount_of(&json!({
            "type":"usage.record","usage":{"inputOther":0,"output":-4,"inputCacheRead":null}
        }))
        .is_none()
    );
    assert!(token_amount_of(&json!({"type":"usage.record","usage":[1,2]})).is_none());
    assert!(token_amount_of(&json!({"type":"usage.record","usage":"x"})).is_none());
    assert!(token_amount_of(&json!(null)).is_none());
    assert!(token_amount_of(&json!("x")).is_none());
    assert!(token_amount_of(&json!([1, 2])).is_none());
}

#[test]
fn is_main_agent_event_rules() {
    assert!(is_main_agent_event(&json!({"type":"x"})));
    assert!(is_main_agent_event(&json!({"type":"x","agentId":"main"})));
    assert!(is_main_agent_event(&json!({"type":"x","agentId":""})));
    assert!(is_main_agent_event(&json!({"type":"x","agentId":5})));
    assert!(is_main_agent_event(&json!({"type":"x","agentId":null})));
    assert!(!is_main_agent_event(
        &json!({"type":"x","agentId":"agent-1"})
    ));
    assert!(!is_main_agent_event(&json!({"type":"x","agentId":"sub"})));
}

#[test]
fn subagent_events_are_skipped_by_scan() {
    let tmp = TempDir::new("sub");
    let p = tmp.path().join("wire.jsonl");
    let only_sub = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_agent_line("agent-1", json!(99999), T1)
    );
    std::fs::write(&p, &only_sub).unwrap();
    assert!(scan_backward(&p, only_sub.len() as u64, 1024 * 1024, 700).is_none());
    assert!(scan_forward(&p, 0, only_sub.len() as u64).is_none());

    let with_main = format!(
        "{}{}{}{}",
        llm_request_line("test/model"),
        measured_line(json!(60000), T1),
        measured_agent_line("agent-2", json!(99999), T2),
        json_line(json!({"type":"turn.ended","agentId":"sub","time":T3}))
    );
    std::fs::write(&p, &with_main).unwrap();
    let r = scan_backward(&p, with_main.len() as u64, 1024 * 1024, 700).unwrap();
    assert_eq!(r.tokens, Some(60000.0));
    assert_eq!(r.source.as_deref(), Some("measured"));
    assert_eq!(r.time, Some(T1 as f64));
    assert_eq!(r.alias.as_deref(), Some("test/model"));
    let fwd = scan_forward(&p, 0, with_main.len() as u64).unwrap();
    assert_eq!(fwd.tokens, Some(60000.0));
}

// ---------------------------------------------------------------- collectNewestToken / alias rules
#[test]
fn collect_newest_token_alias_strict_and_loose() {
    let mut acc = TokenAcc::default();
    collect_newest_token(&llm_request_line("strict/alias"), &mut acc);
    assert_eq!(acc.alias_strict.as_deref(), Some("strict/alias"));
    assert!(acc.hit.is_none());
    assert_eq!(acc.llm_at, 0.0);

    // Spaced `"modelAlias": "x"` is not matched by the strict substring probe.
    let spaced = format!(
        "{{\"type\":\"token_counting.measured\",\"tokens\":1000,\"time\":{T1},\"modelAlias\": \"spaced/alias\"}}\n"
    );
    let mut acc2 = TokenAcc::default();
    collect_newest_token(&spaced, &mut acc2);
    assert_eq!(acc2.hit.as_ref().map(|h| h.tokens), Some(1000.0));
    assert_eq!(acc2.alias_strict, None);
    assert_eq!(acc2.alias_loose, None);

    // Loose alias comes from the `model` field of a token event.
    let usage = usage_line(
        "loose/model",
        json!(5000),
        json!(100),
        json!(0),
        json!(0),
        T2,
    );
    let mut acc3 = TokenAcc::default();
    collect_newest_token(&usage, &mut acc3);
    assert_eq!(acc3.alias_strict, None);
    assert_eq!(acc3.alias_loose.as_deref(), Some("loose/model"));
    let hit = acc3.hit.as_ref().unwrap();
    assert_eq!((hit.tokens, hit.source), (5100.0, "usage"));

    // Strict alias wins over loose alias.
    let mixed = format!("{}{}", llm_request_line("strict/alias"), usage);
    let tmp = TempDir::new("alias");
    let p = tmp.path().join("wire.jsonl");
    std::fs::write(&p, &mixed).unwrap();
    let r = scan_forward(&p, 0, mixed.len() as u64).unwrap();
    assert_eq!(r.alias.as_deref(), Some("strict/alias"));
    assert_eq!(r.source.as_deref(), Some("usage"));

    // Broken JSON line with the strict substring is ignored (no panic).
    let mut acc4 = TokenAcc::default();
    collect_newest_token("{\"modelAlias\":\"broken\n", &mut acc4);
    assert_eq!(acc4.alias_strict, None);
}

// ---------------------------------------------------------------- scanBackward chunking
#[test]
fn scan_backward_chunks_beyond_512kb() {
    let tmp = TempDir::new("sb-chunk");
    let p = tmp.path().join("wire.jsonl");
    let mut content = format!(
        "{}{}",
        llm_request_line("test/model"),
        measured_line(json!(50000), T1)
    );
    // 3 x 200KB tool.result lines: the token event is > 512KB away from EOF.
    for _ in 0..3 {
        content.push_str(&tool_result_line('x', 200_000));
    }
    assert!(content.len() > 600_000);
    std::fs::write(&p, &content).unwrap();
    let r = scan_backward(&p, content.len() as u64, 16 * 1024 * 1024, 700).unwrap();
    assert_eq!(r.tokens, Some(50000.0));
    assert_eq!(r.alias.as_deref(), Some("test/model"));
    // Time budget 0 skips the loop entirely.
    assert!(scan_backward(&p, content.len() as u64, 16 * 1024 * 1024, 0).is_none());
}

#[test]
fn scan_backward_token_event_straddling_chunk_boundary_uses_overlap() {
    let tmp = TempDir::new("sb-overlap");
    let p = tmp.path().join("wire.jsonl");
    let token_line = measured_line(json!(61000), T1);
    let filler1 = tool_result_line_of_len(1000, 'a');
    let filler2_len = 512 * 1024 - 20;
    let filler2 = tool_result_line_of_len(filler2_len, 'b');
    let content = format!("{filler1}{token_line}{filler2}");
    std::fs::write(&p, &content).unwrap();
    let size = content.len() as u64;
    // First 512KB chunk starts 20 bytes before the token line's end (inside it),
    // so only the second chunk (with its 8KB overlap) can see the complete line.
    let r = scan_backward(&p, size, 16 * 1024 * 1024, 700).unwrap();
    assert_eq!(r.tokens, Some(61000.0));
    assert_eq!(r.source.as_deref(), Some("measured"));
}

// ---------------------------------------------------------------- latestWireEvent
#[test]
fn latest_wire_event_128kb_window_boundary() {
    let tmp = TempDir::new("lwe");
    let event = json_line(json!({"type":"llm.request","time":T1}));
    let filler_len = 131_072 - event.len();
    let p = tmp.path().join("exact.bin");
    let content = format!("{event}{}", tool_result_line_of_len(filler_len, 'x'));
    assert_eq!(content.len(), 131_072);
    std::fs::write(&p, &content).unwrap();
    let got = latest_wire_event(&p, content.len() as u64).unwrap();
    assert_eq!(got.at, T1 as f64);
    assert_eq!(got.event_type, "llm.request");

    let p2 = tmp.path().join("over.bin");
    let content2 = format!("{event}{}", tool_result_line_of_len(filler_len + 1, 'x'));
    assert_eq!(content2.len(), 131_073);
    std::fs::write(&p2, &content2).unwrap();
    assert_eq!(latest_wire_event(&p2, content2.len() as u64), None);
}

#[test]
fn latest_wire_event_skips_partial_and_invalid_lines() {
    let tmp = TempDir::new("lwe-lines");
    let p = tmp.path().join("wire.jsonl");
    let mut content = String::new();
    content.push_str(&json_line(json!({"type":"llm.request","time":T1})));
    content.push_str(&json_line(json!({"type":"turn.ended","time":T2})));
    // Half line (no newline/closing brace).
    content.push_str("{\"type\":\"token_counting.measured\",\"time\":1700000009000");
    std::fs::write(&p, &content).unwrap();
    let got = latest_wire_event(&p, content.len() as u64).unwrap();
    assert_eq!(got.at, T2 as f64);
    assert_eq!(got.event_type, "turn.ended");

    // Leading space, zero/negative time, non-numeric time, non-string type: all skipped.
    content.push('\n');
    content.push_str(" {\"type\":\"leading.space\",\"time\":1700000009000}\n");
    content.push_str("not json\n");
    content.push_str(&json_line(json!({"type":"zero","time":0})));
    content.push_str(&json_line(json!({"type":"neg","time":-5})));
    content.push_str(&json_line(json!({"type":"nan","time":"abc"})));
    content.push_str(&json_line(json!({"type":5,"time":1_700_000_009_999_i64})));
    content.push_str(&json_line(json!({"type":"z","time":"1700000006000"})));
    std::fs::write(&p, &content).unwrap();
    let got2 = latest_wire_event(&p, content.len() as u64).unwrap();
    assert_eq!(got2.at, 1_700_000_006_000.0);
    assert_eq!(got2.event_type, "z");
}
