mod l13_support;

use std::collections::BTreeSet;
use std::io::BufRead;
use std::path::PathBuf;

use l13_support::*;
use serde_json::{Value, json};

use lh_core::time_util::iso8601_utc_ms;

fn jsonl_of(lines: &[Value]) -> String {
    let mut s = String::new();
    for l in lines {
        s.push_str(&serde_json::to_string(l).unwrap());
        s.push('\n');
    }
    s
}

fn line_numbers_of(v: &Value) -> Vec<u64> {
    v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|it| it["line"].as_u64().unwrap())
        .collect()
}

fn expected_item_keys() -> Vec<String> {
    let mut k: Vec<String> = [
        "line",
        "byte_offset",
        "type",
        "event_type",
        "inner_event_type",
        "time_ms",
        "line_bytes",
        "line_too_long",
        "snippet",
        "snippet_truncated",
        "agent_id",
        "agent_kind",
        "evidence",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect();
    k.sort();
    k
}

#[test]
fn l13_wir_01_agent_kinds_event_types_outer_inner_exact() {
    let tmp = TempDir::new("wir01");
    let paths = tmp.paths();
    let sid = "session_wir01_l13";
    let wire_lines = vec![
        json!({"type":"context.append_loop_event","event":{"type":"tool.call","name":"Read","args":{"path":"a"}},"time":1001}),
        json!({"type":"context.append_loop_event","event":{"type":"tool.result","result":"ok"},"time":1002}),
        json!({"type":"context.append_loop_event","event":{"type":"content.part","part":{"type":"text","text":"你好"}},"time":1003}),
        json!({"type":"context.append_loop_event","event":{"type":"tool.call.extra"},"time":1004}),
        json!({"type":"tool.call","name":"Bash","time":1005}),
        json!({"type":"prompt.completed","reason":"completed","time":1006}),
        json!({"type":"turn.ended","reason":"completed","time":1007}),
    ];
    let main_wire = write_session_wire(&paths, sid, "main", &jsonl_of(&wire_lines));
    write_session_wire(
        &paths,
        sid,
        "agent-7",
        &jsonl_of(&[
            json!({"type":"context.append_loop_event","event":{"type":"tool.call","name":"Grep"},"time":2001}),
            json!({"type":"context.append_loop_event","event":{"type":"tool.result"},"time":2002}),
            json!({"type":"prompt.completed","reason":"completed","time":2003}),
        ]),
    );

    let base = json!({"session_id": sid, "max_items": 50, "max_chars": 20000});

    // Default agent_id -> main, agent_kind -> main.
    let v_main = call_dispatch(&paths, "trace_wire", &base);
    assert_eq!(v_main["ok"], json!(true));
    assert_eq!(v_main["found"], json!(true));
    assert_eq!(v_main["agent_id"], json!("main"));
    assert_eq!(v_main["agent_kind"], json!("main"));
    assert_eq!(v_main["wire_exists"], json!(true));
    assert!(
        PathBuf::from(v_main["wire_path"].as_str().unwrap()).ends_with("agents/main/wire.jsonl")
            || PathBuf::from(v_main["wire_path"].as_str().unwrap())
                .ends_with("agents\\main\\wire.jsonl")
    );
    assert_eq!(line_numbers_of(&v_main), vec![1, 2, 3, 4, 5, 6, 7]);
    for it in v_main["items"].as_array().unwrap() {
        assert_eq!(it["agent_id"], json!("main"));
        assert_eq!(it["agent_kind"], json!("main"));
        assert_eq!(keys_set(it), expected_item_keys());
    }

    let cases: Vec<(&str, Vec<u64>)> = vec![
        ("tool.call", vec![1, 5]),
        ("tool.result", vec![2]),
        ("content.part", vec![3]),
        ("prompt.completed", vec![6]),
        ("turn.ended", vec![7]),
        ("context.append_loop_event", vec![1, 2, 3, 4]),
    ];
    for (et, expected_lines) in cases {
        let mut args = base.clone();
        args["event_types"] = json!([et]);
        let v = call_dispatch(&paths, "trace_wire", &args);
        assert_eq!(v["ok"], json!(true), "event_type {et}");
        assert_eq!(line_numbers_of(&v), expected_lines, "filter {et}");
        for it in v["items"].as_array().unwrap() {
            assert!(it["type"] == json!(et) || it["inner_event_type"] == json!(et));
            if it["type"] == json!("context.append_loop_event") {
                assert_eq!(it["event_type"], it["inner_event_type"]);
            } else {
                assert_eq!(it["event_type"], it["type"]);
            }
        }
        // Ensure tool.call.extra line 4 never hit by tool.call.
        if et == "tool.call" {
            assert!(!line_numbers_of(&v).contains(&4));
        }
    }

    // Inspect type / event_type / inner_event_type triple precisely.
    let v_tc = call_dispatch(
        &paths,
        "trace_wire",
        &json!({"session_id": sid, "event_types": ["tool.call"], "max_chars": 20000}),
    );
    let items = v_tc["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["type"], json!("context.append_loop_event"));
    assert_eq!(items[0]["event_type"], json!("tool.call"));
    assert_eq!(items[0]["inner_event_type"], json!("tool.call"));
    assert_eq!(items[1]["type"], json!("tool.call"));
    assert_eq!(items[1]["event_type"], json!("tool.call"));
    assert_eq!(items[1]["inner_event_type"], Value::Null);

    // Subagent agent-7.
    let v_sub = call_dispatch(
        &paths,
        "trace_wire",
        &json!({"session_id": sid, "agent_id": "agent-7", "max_items": 50, "max_chars": 20000}),
    );
    assert_eq!(v_sub["agent_kind"], json!("subagent"));
    assert_eq!(v_sub["agent_id"], json!("agent-7"));
    assert!(v_sub["wire_path"].as_str().unwrap().contains("agent-7"));
    assert_eq!(line_numbers_of(&v_sub), vec![1, 2, 3]);
    for it in v_sub["items"].as_array().unwrap() {
        assert_eq!(it["agent_id"], json!("agent-7"));
        assert_eq!(it["agent_kind"], json!("subagent"));
    }

    // event_types normalization: [] == null == omitted; dedup preserves semantics and cursor hash.
    let v_empty_arr = call_dispatch(
        &paths,
        "trace_wire",
        &json!({"session_id": sid, "event_types": [], "max_chars": 20000}),
    );
    let v_null_arr = call_dispatch(
        &paths,
        "trace_wire",
        &json!({"session_id": sid, "event_types": null, "max_chars": 20000}),
    );
    assert_eq!(line_numbers_of(&v_empty_arr), vec![1, 2, 3, 4, 5, 6, 7]);
    assert_eq!(line_numbers_of(&v_null_arr), vec![1, 2, 3, 4, 5, 6, 7]);
    assert_same_keys(&v_empty_arr, &v_main);

    // Legacy fallback d/wire.jsonl for main when agents/main/wire.jsonl absent.
    let sid_legacy = "session_wir01_legacy";
    let legacy_dir = session_dir(&paths, sid_legacy);
    let legacy_wire = legacy_dir.join("wire.jsonl");
    write_text(
        &legacy_wire,
        "{\"type\":\"turn.ended\",\"reason\":\"completed\"}\n",
    );
    let v_leg = call_dispatch(&paths, "trace_wire", &json!({"session_id": sid_legacy}));
    assert_eq!(v_leg["wire_exists"], json!(true));
    assert_eq!(v_leg["found"], json!(true));
    assert_eq!(
        PathBuf::from(v_leg["wire_path"].as_str().unwrap()),
        legacy_wire
    );
    assert_ne!(main_wire, legacy_wire);
}

#[test]
fn l13_wir_02_keyword_time_range_and_combined_filters() {
    let tmp = TempDir::new("wir02");
    let paths = tmp.paths();
    let sid = "session_wir02_l13";
    let t1 = 1_780_000_000_100i64;
    let t2 = t1 + 100;
    let t3 = t1 + 200;
    let t4 = t1 + 300;
    let t5 = t1 + 400;

    let lines = vec![
        json!({"type":"tool.result","text":"Error ALPHA upper","time":t1}),
        json!({"type":"tool.result","text":"error beta lower","time":t2}),
        json!({"type":"tool.call","text":"Error mixed Error","time":t3}),
        json!({"type":"tool.call","text":"normal line","time":t4}),
        json!({"type":"tool.call","text":"no time field at all"}),
        json!({"type":"context.append_loop_event","event":{"type":"tool.call","time":t4,"msg":"Error nested"}}),
    ];
    write_session_wire(&paths, sid, "main", &jsonl_of(&lines));

    let lines_of = |extra: Value| -> Vec<u64> {
        let mut args = json!({"session_id": sid, "max_items": 200, "max_chars": 20000});
        for (k, v) in extra.as_object().unwrap() {
            args[k] = v.clone();
        }
        let v = call_dispatch(&paths, "trace_wire", &args);
        assert_eq!(v["ok"], json!(true));
        line_numbers_of(&v)
    };

    assert_eq!(lines_of(json!({"keyword": "Error"})), vec![1, 3, 6]);
    assert_eq!(lines_of(json!({"keyword": "error"})), vec![2]);
    assert_eq!(lines_of(json!({"keyword": ""})), vec![1, 2, 3, 4, 5, 6]);

    // Numeric closed interval [t2, t4].
    let v_num_tr = call_dispatch(
        &paths,
        "trace_wire",
        &json!({"session_id": sid, "max_items": 200, "max_chars": 20000, "time_range": {"start": t2, "end": t4}}),
    );
    assert_eq!(line_numbers_of(&v_num_tr), vec![2, 3, 4, 6]);
    assert_eq!(v_num_tr["filtered_out_no_time"], json!(1));
    for it in v_num_tr["items"].as_array().unwrap() {
        let tm = it["time_ms"].as_f64().unwrap();
        assert!(tm >= t2 as f64 && tm <= t4 as f64);
    }
    // Nested event.time surfaced in time_ms.
    let item6 = v_num_tr["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["line"] == json!(6))
        .unwrap();
    assert_eq!(item6["time_ms"], json!(t4));

    // ISO string time_range equivalent.
    let v_iso_tr = call_dispatch(
        &paths,
        "trace_wire",
        &json!({"session_id": sid, "max_items": 200, "max_chars": 20000, "time_range": {"start": iso8601_utc_ms(t2), "end": iso8601_utc_ms(t4)}}),
    );
    assert_eq!(line_numbers_of(&v_iso_tr), vec![2, 3, 4, 6]);
    assert_eq!(v_iso_tr["filtered_out_no_time"], json!(1));

    // start-only and end-only ranges.
    assert_eq!(
        lines_of(json!({"time_range": {"start": t3}})),
        vec![3, 4, 6]
    );
    assert_eq!(lines_of(json!({"time_range": {"end": t2}})), vec![1, 2]);

    // Combined AND: event_types + keyword + time_range.
    let v_comb = call_dispatch(
        &paths,
        "trace_wire",
        &json!({
            "session_id": sid, "max_items": 200, "max_chars": 20000,
            "event_types": ["tool.call"],
            "keyword": "Error",
            "time_range": {"start": t2, "end": t4}
        }),
    );
    assert_eq!(line_numbers_of(&v_comb), vec![3, 6]);
    assert_eq!(v_comb["filtered_out_no_time"], json!(1));

    // Empty time_range object / null fields normalize to None.
    assert_eq!(lines_of(json!({"time_range": {}})), vec![1, 2, 3, 4, 5, 6]);
    assert_eq!(
        lines_of(json!({"time_range": {"start": null}})),
        vec![1, 2, 3, 4, 5, 6]
    );

    // Invalid params -> ok:false, isError false via dispatch Ok.
    for bad_tr in [
        json!({"start": t5, "end": t1}),
        json!("bad"),
        json!([]),
        json!(123),
        json!({"start": "2026-02-30"}),
        json!({"start": true}),
    ] {
        let v = call_dispatch(
            &paths,
            "trace_wire",
            &json!({"session_id": sid, "time_range": bad_tr}),
        );
        assert_eq!(v["ok"], json!(false));
        assert!(
            v["rejected_reason"]
                .as_str()
                .unwrap()
                .contains("time_range")
        );
        assert_eq!(v["items"], json!([]));
        assert_eq!(v["evidence"], json!([]));
    }
    for bad_kw in [
        json!("字".repeat(257)),
        json!(123),
        json!(true),
        json!(["a"]),
    ] {
        let v = call_dispatch(
            &paths,
            "trace_wire",
            &json!({"session_id": sid, "keyword": bad_kw}),
        );
        assert_eq!(v["ok"], json!(false));
        assert!(v["rejected_reason"].as_str().unwrap().contains("keyword"));
    }
    let v_kw256 = call_dispatch(
        &paths,
        "trace_wire",
        &json!({"session_id": sid, "keyword": "字".repeat(256)}),
    );
    assert_eq!(v_kw256["ok"], json!(true));
    assert_eq!(v_kw256["found"], json!(false));

    for bad_et in [
        json!("tool.call"),
        json!(123),
        json!([""]),
        json!([123]),
        json!((0..65).map(|i| format!("t{i}")).collect::<Vec<String>>()),
        json!(["x".repeat(129)]),
    ] {
        let v = call_dispatch(
            &paths,
            "trace_wire",
            &json!({"session_id": sid, "event_types": bad_et}),
        );
        assert_eq!(v["ok"], json!(false));
        assert!(
            v["rejected_reason"]
                .as_str()
                .unwrap()
                .contains("event_types")
        );
    }
}

#[test]
fn l13_wir_03_no_full_input_bounded_and_lossless_paging() {
    let tmp = TempDir::new("wir03");
    let paths = tmp.paths();
    let sid = "session_wir03_l13";

    let mut lines = Vec::new();
    let mut expected_match_lines: Vec<u64> = Vec::new();
    for i in 0..80u64 {
        let line_no = (lines.len() + 1) as u64; // 1-based physical line number of rec
        let is_tool = i % 3 != 0; // mix inner tool.call and tool.result
        let kw = if i % 2 == 0 {
            "MARK_ALPHA"
        } else {
            "OTHER_BETA"
        };
        let rec = if is_tool {
            json!({"type":"context.append_loop_event","event":{"type":"tool.call","args":{"tag": kw, "idx": i}},"time": 1_780_000_000_000i64 + i as i64})
        } else {
            json!({"type":"context.append_loop_event","event":{"type":"tool.result","output": kw},"time": 1_780_000_000_000i64 + i as i64})
        };
        lines.push(rec);
        let is_mark_tool = is_tool && kw == "MARK_ALPHA";
        if is_mark_tool {
            expected_match_lines.push(line_no);
        }
        // Filler line inserted right after each data line.
        lines.push(json!({"type":"usage.record","tokens": 100 + i}));
    }
    assert!(expected_match_lines.len() > 10);
    let mut raw_lines = Vec::new();
    for l in &lines {
        raw_lines.push(serde_json::to_string(l).unwrap());
    }
    write_session_wire(&paths, sid, "main", &(raw_lines.join("\n") + "\n"));

    // Bogus unbounded/full params must be ignored or clamped strictly.
    let v_bogus = call_dispatch(
        &paths,
        "trace_wire",
        &json!({
            "session_id": sid,
            "event_types": ["tool.call"],
            "keyword": "MARK_ALPHA",
            "full": true, "full_text": true, "raw": true, "raw_all": true, "all": true,
            "unbounded": true, "no_limit": true, "limit": 1, "offset": 999,
            "max_items": 9999, "max_chars": 999999
        }),
    );
    assert_eq!(v_bogus["applied_max_items"], json!(200));
    assert_eq!(v_bogus["max_items_clamped"], json!(true));
    assert_eq!(v_bogus["applied_max_chars"], json!(20000));
    assert_eq!(v_bogus["max_chars_clamped"], json!(true));
    assert!(pretty_len(&v_bogus) <= 20000);
    let b_items = v_bogus["items"].as_array().unwrap();
    assert!(b_items.len() <= 200);
    assert!(!b_items.is_empty());
    for it in b_items {
        assert_eq!(
            keys_set(it),
            expected_item_keys(),
            "no whole-line/full field in items"
        );
        assert!(it["snippet"].as_str().unwrap().chars().count() <= 2000);
    }

    // Cross-page collection with full:true etc and small page size -> strict increasing lines, no dup, exact match list.
    let mut collected_lines: Vec<u64> = Vec::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0usize;
    loop {
        let mut args = json!({
            "session_id": sid,
            "event_types": ["tool.call"],
            "keyword": "MARK_ALPHA",
            "full": true, "raw": true,
            "max_items": 7, "max_chars": 3000
        });
        if let Some(c) = &cursor {
            args["cursor"] = json!(c);
        }
        let v = call_dispatch(&paths, "trace_wire", &args);
        assert_eq!(v["ok"], json!(true));
        assert!(pretty_len(&v) <= 20000);
        let sn_sum: usize = v["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|it| it["snippet"].as_str().unwrap().chars().count())
            .sum();
        assert!(sn_sum <= 3000);
        let page_lines = line_numbers_of(&v);
        for pair in page_lines.windows(2) {
            assert!(pair[0] < pair[1], "lines strictly increasing within page");
        }
        if let (Some(last_prev), Some(first_cur)) = (collected_lines.last(), page_lines.first()) {
            assert!(
                last_prev < first_cur,
                "page lines strictly increasing across pages"
            );
        }
        collected_lines.extend(page_lines);
        pages += 1;
        match v["next_cursor"].as_str() {
            Some(s) => cursor = Some(s.to_string()),
            None => break,
        }
        assert!(pages < 100);
    }
    assert!(pages > 1);
    let uniq: BTreeSet<u64> = collected_lines.iter().copied().collect();
    assert_eq!(uniq.len(), collected_lines.len(), "no duplicate lines");
    assert_eq!(
        collected_lines, expected_match_lines,
        "exact matching line sequence"
    );

    // Cross-check evidence path:line by reading real line via BufReader for one item.
    let wp = PathBuf::from(v_bogus["wire_path"].as_str().unwrap());
    let first_item = &b_items[0];
    let ev = first_item["evidence"].as_str().unwrap();
    assert_eq!(
        ev,
        format!(
            "{}:{}",
            wp.to_string_lossy(),
            first_item["line"].as_u64().unwrap()
        )
    );
    let f = std::fs::File::open(&wp).unwrap();
    let reader = std::io::BufReader::new(f);
    let target_line = first_item["line"].as_u64().unwrap() as usize;
    let line_text = reader.lines().nth(target_line - 1).unwrap().unwrap();
    assert!(line_text.contains("MARK_ALPHA"));
    let byte_off = first_item["byte_offset"].as_u64().unwrap();
    assert_eq!(
        &line_text.as_bytes()[..line_text.len().min(64)],
        &std::fs::read(&wp).unwrap()
            [byte_off as usize..(byte_off as usize + line_text.len().min(64))]
    );
}

#[test]
fn l13_wir_04_path_segment_safety_and_wire_not_found() {
    let tmp = TempDir::new("wir04");
    let paths = tmp.paths();
    let sid = "session_wir04_l13";
    write_session_wire(
        &paths,
        sid,
        "main",
        "{\"type\":\"prompt.completed\",\"reason\":\"completed\"}\n",
    );
    let normal_v = call_dispatch(&paths, "trace_wire", &json!({"session_id": sid}));

    let bad_sids = [
        "../main",
        "a/b",
        "a\\b",
        "..",
        ".",
        "C:evil",
        "c:/x",
        " leading",
        "trailing ",
        "",
        "   ",
        "a\0b",
    ];
    for bs in bad_sids {
        let before = snapshot_tree(tmp.path());
        let v = call_dispatch(&paths, "trace_wire", &json!({"session_id": bs}));
        assert_eq!(v["ok"], json!(false), "bad session_id {bs:?}");
        assert_eq!(v["items"], json!([]));
        assert_eq!(v["evidence"], json!([]));
        assert_eq!(v["found"], json!(false));
        assert!(
            v["rejected_reason"]
                .as_str()
                .unwrap()
                .contains("session_id")
        );
        assert_eq!(v["wire_path"], Value::Null);
        assert_eq!(snapshot_tree(tmp.path()), before);
    }
    let v_s_long = call_dispatch(
        &paths,
        "trace_wire",
        &json!({"session_id": "s".repeat(129)}),
    );
    assert_eq!(v_s_long["ok"], json!(false));
    for bad_v in [json!(123), Value::Null, json!(true), json!(["x"])] {
        let v = call_dispatch(&paths, "trace_wire", &json!({"session_id": bad_v}));
        assert_eq!(v["ok"], json!(false));
        assert!(
            v["rejected_reason"]
                .as_str()
                .unwrap()
                .contains("session_id")
        );
    }
    assert_eq!(
        call_dispatch(&paths, "trace_wire", &json!({}))["ok"],
        json!(false)
    );

    for bad_agent in ["..", ".", "x/y", "a\\b", "a:b", " x", "x ", "", "x\0y"] {
        let v = call_dispatch(
            &paths,
            "trace_wire",
            &json!({"session_id": sid, "agent_id": bad_agent}),
        );
        assert_eq!(v["ok"], json!(false), "bad agent_id {bad_agent:?}");
        assert_eq!(v["items"], json!([]));
        assert_eq!(v["evidence"], json!([]));
        assert!(v["rejected_reason"].as_str().unwrap().contains("agent_id"));
    }
    let v_a_num = call_dispatch(
        &paths,
        "trace_wire",
        &json!({"session_id": sid, "agent_id": 42}),
    );
    assert_eq!(v_a_num["ok"], json!(false));
    let v_a_long = call_dispatch(
        &paths,
        "trace_wire",
        &json!({"session_id": sid, "agent_id": "a".repeat(129)}),
    );
    assert_eq!(v_a_long["ok"], json!(false));

    // Legit nonexistent session_id -> ok:true, found:false, wire_exists:false, interrupted:false.
    let v_no_sess = call_dispatch(
        &paths,
        "trace_wire",
        &json!({"session_id": "session_l13_not_exist_999"}),
    );
    assert_eq!(v_no_sess["ok"], json!(true));
    assert_eq!(v_no_sess["found"], json!(false));
    assert_eq!(v_no_sess["wire_exists"], json!(false));
    assert_eq!(v_no_sess["interrupted"], json!(false));
    assert_eq!(v_no_sess["items"], json!([]));
    assert_eq!(v_no_sess["truncated"], json!(false));
    assert_eq!(v_no_sess["next_cursor"], Value::Null);
    assert_eq!(v_no_sess["evidence"], json!([]));
    assert_eq!(
        v_no_sess["note"],
        json!(lh_core::trace::TRACE_WIRE_STATUS_NOTE)
    );
    assert_eq!(v_no_sess["wire_path"], Value::Null);
    assert_same_keys(&normal_v, &v_no_sess);

    // Existing session with nonexistent agent_id -> wire_path gives preferred path, wire_exists false.
    let v_no_agent = call_dispatch(
        &paths,
        "trace_wire",
        &json!({"session_id": sid, "agent_id": "agent-9999"}),
    );
    assert_eq!(v_no_agent["ok"], json!(true));
    assert_eq!(v_no_agent["found"], json!(false));
    assert_eq!(v_no_agent["wire_exists"], json!(false));
    assert_eq!(v_no_agent["agent_kind"], json!("subagent"));
    assert_eq!(v_no_agent["interrupted"], json!(false));
    assert!(
        v_no_agent["wire_path"]
            .as_str()
            .unwrap()
            .contains("agent-9999")
    );
    assert_eq!(v_no_agent["evidence"], json!([]));
    assert_same_keys(&normal_v, &v_no_agent);

    // Bad cursor on nonexistent session -> cursor rejection before source lookup.
    let v_bad_cur = call_dispatch(
        &paths,
        "trace_wire",
        &json!({"session_id": "session_l13_not_exist_999", "cursor": "not-a-cursor"}),
    );
    assert_cursor_rejected(&v_bad_cur, "items");
}

#[test]
fn l13_wir_03_small_max_chars_cross_page_lines_no_dup_no_miss() {
    let tmp = TempDir::new("wir-small-mc");
    let paths = tmp.paths();
    let sid = "session_wir_small_mc";
    let mut lines = Vec::new();
    let mut expected_match_lines: Vec<u64> = Vec::new();
    for i in 0..70usize {
        lines.push(
            serde_json::to_string(&json!({
                "type": "tool.result",
                "i": i,
                "pad": "r".repeat(700)
            }))
            .unwrap(),
        );
        let ln = lines.len() as u64 + 1;
        expected_match_lines.push(ln);
        lines.push(
            serde_json::to_string(&json!({
                "type": "context.append_loop_event",
                "event": {"type": "tool.call", "name": "Read", "msg": format!("WIRE_SM_MARK_{i:03} {}", "界".repeat(600))},
                "time": 1_780_000_000_000i64 + i as i64
            }))
            .unwrap(),
        );
    }
    lines.push(
        r#"{"type":"prompt.completed","reason":"completed","time":1780000999999}"#.to_string(),
    );
    write_session_wire(&paths, sid, "main", &(lines.join("\n") + "\n"));

    for (mc, mi) in [(800u64, 50u64), (800, 7), (2500, 50), (2500, 200), (1, 50)] {
        let mut collected_lines: Vec<u64> = Vec::new();
        let mut cursor: Option<Value> = None;
        let mut pages = 0usize;
        loop {
            let mut args = json!({
                "session_id": sid,
                "event_types": ["tool.call"],
                "keyword": "WIRE_SM_MARK_",
                "max_items": mi,
                "max_chars": mc
            });
            if let Some(c) = &cursor {
                args["cursor"] = c.clone();
            }
            let v = call_dispatch(&paths, "trace_wire", &args);
            assert_eq!(v["ok"], json!(true));
            assert_eq!(v["applied_max_chars"], json!(mc));
            assert!(pretty_len(&v) <= 20000);
            assert_eq!(
                v["found"].as_bool(),
                Some(!v["items"].as_array().unwrap().is_empty())
            );
            assert_eq!(v["truncated"].as_bool(), Some(v["next_cursor"].is_string()));
            let pl = line_numbers_of(&v);
            for pair in pl.windows(2) {
                assert!(pair[0] < pair[1], "within-page strictly increasing");
            }
            if let (Some(&prev_last), Some(&cur_first)) = (collected_lines.last(), pl.first()) {
                assert!(prev_last < cur_first, "cross-page strictly increasing");
            }
            collected_lines.extend(pl);
            pages += 1;
            match v["next_cursor"].as_str() {
                Some(cs) => cursor = Some(json!(cs)),
                None => break,
            }
            assert!(pages < 5_000, "wire pagination terminates");
        }
        assert!(pages > 1, "mc={mc} mi={mi} multi-page: {pages}");
        assert_eq!(
            collected_lines, expected_match_lines,
            "mc={mc} mi={mi} lines exact no dup no miss"
        );
    }
}
