mod l13_support;

use l13_support::*;
use serde_json::{Value, json};

fn write_wire_text(paths: &lh_core::Paths, sid: &str, agent: &str, text: &str) {
    write_session_wire(paths, sid, agent, text);
}

#[test]
fn l13_int_01_last_line_truncated_half_json() {
    let tmp = TempDir::new("int01");
    let paths = tmp.paths();

    // Variant A: broken last line after reason=completed -> only first rule fires.
    let sid_a = "session_int01_a";
    let good_lines = [
        r#"{"type":"llm.request","modelAlias":"k","time":1001}"#,
        r#"{"type":"tool.call","name":"Read","time":1002}"#,
        r#"{"type":"prompt.completed","reason":"completed","time":1003}"#,
    ];
    let mut content_a = good_lines.join("\n") + "\n";
    content_a.push_str("{\"type\":\"turn.ended\",\"reason\":\"comp");
    write_wire_text(&paths, sid_a, "main", &content_a);

    let v_a = call_dispatch(&paths, "trace_wire", &json!({"session_id": sid_a}));
    assert_eq!(v_a["ok"], json!(true));
    assert_eq!(v_a["interrupted"], json!(true));
    assert_eq!(v_a["interrupted"].as_bool(), Some(true));
    assert_eq!(v_a["last_line_parse_failed"], json!(true));
    assert_eq!(v_a["last_line_json_ok"], json!(false));
    assert_eq!(v_a["last_line_json_ok"].as_bool(), Some(false));
    assert_eq!(v_a["last_line_exists"], json!(true));
    assert_eq!(v_a["last_line_number"], json!(4));
    assert_eq!(v_a["prompt_completed_seen"], json!(true));
    assert_eq!(v_a["last_prompt_completed_reason"], json!("completed"));
    assert_eq!(v_a["prompt_completed_reason_not_completed"], json!(false));
    assert_eq!(
        v_a["interruption_reasons"],
        json!(["last_line_json_parse_failed"])
    );

    // Verify physical line number matches BufReader lines count on file (last non-empty line is line 4).
    let wp = v_a["wire_path"].as_str().unwrap();
    let raw_text = std::fs::read_to_string(wp).unwrap();
    let non_empty_line_numbers: Vec<usize> = raw_text
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim_end_matches('\r').is_empty())
        .map(|(i, _)| i + 1)
        .collect();
    assert_eq!(
        v_a["last_line_number"].as_u64().unwrap(),
        *non_empty_line_numbers.last().unwrap() as u64
    );

    // Variant B: trailing empty lines after broken line; broken line is still last non-empty line.
    let sid_b = "session_int01_b";
    let content_b = format!("{}\n\n\n", content_a);
    write_wire_text(&paths, sid_b, "main", &content_b);
    let v_b = call_dispatch(
        &paths,
        "trace_wire",
        &json!({"session_id": sid_b, "agent_id": "main"}),
    );
    assert_eq!(
        v_b["last_line_number"],
        json!(4),
        "trailing blank lines do not become last non-empty line"
    );
    assert_eq!(v_b["interrupted"], json!(true));
    assert_eq!(v_b["last_line_parse_failed"], json!(true));

    // Variant C: half JSON with trailing newline, last prompt.completed reason=failed -> both rules true in fixed order.
    let sid_c = "session_int01_c";
    let content_c = "{\"type\":\"prompt.completed\",\"reason\":\"failed\",\"time\":1}\n{\"type\":\"content.part\",\"x\":\"\n";
    write_wire_text(&paths, sid_c, "main", content_c);
    let v_c = call_dispatch(&paths, "trace_wire", &json!({"session_id": sid_c}));
    assert_eq!(v_c["interrupted"], json!(true));
    assert_eq!(v_c["last_line_parse_failed"], json!(true));
    assert_eq!(v_c["prompt_completed_reason_not_completed"], json!(true));
    assert_eq!(
        v_c["interruption_reasons"],
        json!([
            "last_line_json_parse_failed",
            "prompt_completed_reason_not_completed"
        ])
    );
    assert_eq!(v_c["last_line_number"], json!(2));

    // Formula self-consistency across all above.
    for v in [&v_a, &v_b, &v_c] {
        assert_eq!(
            v["interrupted"].as_bool().unwrap(),
            v["last_line_parse_failed"].as_bool().unwrap()
                || v["prompt_completed_reason_not_completed"]
                    .as_bool()
                    .unwrap()
        );
        assert_eq!(
            v["last_line_parse_failed"].as_bool().unwrap(),
            v["last_line_json_ok"] == json!(false)
        );
    }
}

#[test]
fn l13_int_02_prompt_completed_reason_failed_cancelled_nested() {
    let tmp = TempDir::new("int02");
    let paths = tmp.paths();

    for (idx, reason) in ["failed", "cancelled"].iter().enumerate() {
        for mode in 0..3 {
            let sid = format!("session_int02_{idx}_{mode}");
            let pc_line = match mode {
                0 => json!({"type":"prompt.completed","reason":reason,"time":100}).to_string(),
                1 => json!({"type":"prompt.completed","event":{"reason":reason},"time":100}).to_string(),
                _ => json!({"type":"context.append_loop_event","event":{"type":"prompt.completed","reason":reason},"time":100}).to_string(),
            };
            let lines = [
                "{\"type\":\"llm.request\",\"time\":1}".to_string(),
                pc_line,
                "{\"type\":\"mcp.tools_discovered\",\"serverName\":\"sqlite\",\"tools\":[{\"name\":\"read_query\"}],\"time\":200}".to_string(),
            ];
            write_wire_text(&paths, &sid, "agent-9", &(lines.join("\n") + "\n"));
            let v = call_dispatch(
                &paths,
                "trace_wire",
                &json!({"session_id": sid, "agent_id": "agent-9"}),
            );
            assert_eq!(v["ok"], json!(true));
            assert_eq!(v["agent_kind"], json!("subagent"));
            assert_eq!(v["interrupted"], json!(true), "mode {mode} reason {reason}");
            assert_eq!(v["last_line_parse_failed"], json!(false));
            assert_eq!(v["last_line_json_ok"], json!(true));
            assert_eq!(v["last_line_json_ok"].as_bool(), Some(true));
            assert_eq!(v["last_line_exists"], json!(true));
            assert_eq!(v["last_line_number"], json!(3));
            assert_eq!(v["prompt_completed_seen"], json!(true));
            assert_eq!(v["last_prompt_completed_reason"], json!(*reason));
            assert_eq!(v["last_prompt_completed_line"], json!(2));
            assert_eq!(v["prompt_completed_reason_not_completed"], json!(true));
            assert_eq!(
                v["interruption_reasons"],
                json!(["prompt_completed_reason_not_completed"])
            );
            assert!(
                v["interruption_reasons"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("prompt_completed_reason_not_completed"))
            );
        }
    }
}

#[test]
fn l13_int_03_normal_control_no_prompt_empty_file_and_orthogonal() {
    let tmp = TempDir::new("int03");
    let paths = tmp.paths();

    // Normal control: prompt.completed reason=completed then several valid JSON lines.
    let sid_ok = "session_int03_ok";
    let ok_text = [
        "{\"type\":\"prompt.completed\",\"reason\":\"completed\",\"time\":10}",
        "{\"type\":\"turn.ended\",\"reason\":\"completed\",\"time\":11}",
        "{\"type\":\"usage.record\",\"tokens\":42,\"time\":12}",
    ]
    .join("\n")
        + "\n";
    write_wire_text(&paths, sid_ok, "main", &ok_text);
    let v_ok = call_dispatch(&paths, "trace_wire", &json!({"session_id": sid_ok}));
    assert_eq!(v_ok["interrupted"], json!(false));
    assert_eq!(v_ok["interrupted"].as_bool(), Some(false));
    assert_eq!(v_ok["interruption_reasons"], json!([]));
    assert_eq!(v_ok["last_line_parse_failed"], json!(false));
    assert_eq!(v_ok["last_line_json_ok"], json!(true));
    assert_eq!(v_ok["prompt_completed_seen"], json!(true));
    assert_eq!(v_ok["last_prompt_completed_reason"], json!("completed"));
    assert_eq!(v_ok["last_prompt_completed_line"], json!(1));
    assert_eq!(v_ok["prompt_completed_reason_not_completed"], json!(false));

    // Never any prompt.completed and last line valid JSON -> formula interrupted=true.
    let sid_nop = "session_int03_noprompt";
    write_wire_text(
        &paths,
        sid_nop,
        "main",
        "{\"type\":\"turn.ended\",\"reason\":\"completed\"}\n{\"type\":\"mcp.tools_discovered\",\"tools\":[]}\n",
    );
    let v_nop = call_dispatch(&paths, "trace_wire", &json!({"session_id": sid_nop}));
    assert_eq!(v_nop["interrupted"], json!(true));
    assert_eq!(v_nop["prompt_completed_seen"], json!(false));
    assert_eq!(v_nop["last_prompt_completed_reason"], Value::Null);
    assert_eq!(v_nop["last_prompt_completed_line"], Value::Null);
    assert_eq!(v_nop["prompt_completed_reason_not_completed"], json!(true));
    assert_eq!(v_nop["last_line_parse_failed"], json!(false));
    assert_eq!(
        v_nop["interruption_reasons"],
        json!(["prompt_completed_reason_not_completed"])
    );
    assert!(v_nop["note"].as_str().unwrap().contains("运行"));

    // Empty 0-byte file -> last_line_exists false, last_line_json_ok null, formula self-consistent.
    let sid_empty = "session_int03_empty";
    write_wire_text(&paths, sid_empty, "main", "");
    let v_empty = call_dispatch(&paths, "trace_wire", &json!({"session_id": sid_empty}));
    assert_eq!(v_empty["ok"], json!(true));
    assert_eq!(v_empty["wire_exists"], json!(true));
    assert_eq!(v_empty["last_line_exists"], json!(false));
    assert_eq!(v_empty["last_line_number"], Value::Null);
    assert_eq!(v_empty["last_line_json_ok"], Value::Null);
    assert_eq!(v_empty["last_line_parse_failed"], json!(false));
    assert_eq!(
        v_empty["prompt_completed_reason_not_completed"],
        json!(true)
    );
    assert_eq!(v_empty["interrupted"], json!(true));
    assert_eq!(v_empty["items"], json!([]));
    assert_eq!(v_empty["found"], json!(false));

    // Whitespace-only lines file -> last_line_exists false as well.
    let sid_blank = "session_int03_blank";
    write_wire_text(&paths, sid_blank, "main", "\n\n\n");
    let v_blank = call_dispatch(&paths, "trace_wire", &json!({"session_id": sid_blank}));
    assert_eq!(v_blank["last_line_exists"], json!(false));
    assert_eq!(v_blank["last_line_json_ok"], Value::Null);
    assert_eq!(v_blank["last_line_parse_failed"], json!(false));

    // Orthogonal: found:false (keyword miss, items:[]) while interrupted:true.
    let sid_ortho = "session_int03_ortho";
    write_wire_text(
        &paths,
        sid_ortho,
        "main",
        "{\"type\":\"prompt.completed\",\"reason\":\"cancelled\",\"time\":1}\n{\"type\":\"mcp.tools_discovered\",\"tools\":[]}\n",
    );
    let v_ortho = call_dispatch(
        &paths,
        "trace_wire",
        &json!({"session_id": sid_ortho, "keyword": "ZZZ_NEVER_MATCH_SENTINEL_QQQ"}),
    );
    assert_eq!(v_ortho["ok"], json!(true));
    assert_eq!(v_ortho["found"], json!(false));
    assert_eq!(v_ortho["items"], json!([]));
    assert_eq!(v_ortho["evidence"], json!([]));
    assert_eq!(v_ortho["truncated"], json!(false));
    assert_eq!(v_ortho["next_cursor"], Value::Null);
    assert_eq!(v_ortho["interrupted"], json!(true));
    assert_eq!(v_ortho["last_prompt_completed_reason"], json!("cancelled"));
    assert_eq!(
        v_ortho["note"],
        json!(lh_core::trace::TRACE_WIRE_STATUS_NOTE)
    );

    // And orthogonal found:true with interrupted:true.
    let v_both = call_dispatch(
        &paths,
        "trace_wire",
        &json!({"session_id": sid_ortho, "keyword": "mcp.tools_discovered"}),
    );
    assert_eq!(v_both["found"], json!(true));
    assert_eq!(v_both["interrupted"], json!(true));

    // And orthogonal found:true with interrupted:false.
    let v_norm_match = call_dispatch(
        &paths,
        "trace_wire",
        &json!({"session_id": sid_ok, "keyword": "usage.record"}),
    );
    assert_eq!(v_norm_match["found"], json!(true));
    assert_eq!(v_norm_match["interrupted"], json!(false));
    assert_same_keys(&v_norm_match, &v_empty);
}
