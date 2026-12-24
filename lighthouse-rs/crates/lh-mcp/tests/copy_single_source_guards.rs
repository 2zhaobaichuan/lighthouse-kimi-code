//! F2 single-source copy, C-9 zero-residue and fake-tool-name guards (B0-3).

mod support;

use std::fs;
use std::path::Path;

use serde_json::{Value, json};

fn find_tool<'a>(tools: &'a Value, name: &str) -> &'a Value {
    tools
        .as_array()
        .expect("tools array")
        .iter()
        .find(|t| t.get("name").and_then(Value::as_str) == Some(name))
        .unwrap_or_else(|| panic!("tool {name} not found"))
}

fn prop_desc<'a>(tool: &'a Value, prop: &str) -> &'a str {
    tool["inputSchema"]["properties"][prop]["description"]
        .as_str()
        .unwrap_or_else(|| panic!("missing description for prop {prop}"))
}

fn collect_descriptions(v: &Value, out: &mut Vec<Value>) {
    match v {
        Value::Object(map) => {
            for (k, val) in map {
                if k == "description" {
                    out.push(val.clone());
                }
                collect_descriptions(val, out);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_descriptions(item, out);
            }
        }
        _ => {}
    }
}

#[test]
fn c9_no_legacy_workline_markers_in_mcp_and_relay_hint() {
    let tools = lh_mcp::tools_value();
    let sw = find_tool(tools, "request_window_switch");
    let cont = find_tool(tools, "record_continuation_directive");

    let sw_desc = sw["description"].as_str().unwrap();
    let wl_desc = prop_desc(sw, "work_line");
    let hi_desc = prop_desc(sw, "handoff_intent");
    let os_desc = prop_desc(sw, "allow_oversize");

    let fx = support::selftest_fixture("f2copyguard");
    let ctx = lh_core::tool_get_relay_context(
        &fx.home.paths(),
        &json!({"session_id": support::SESSION_SELFTEST}),
    )
    .expect("tool_get_relay_context must succeed on seeded fixture");
    let hint = ctx["hint"].as_str().expect("hint string");

    let banned = [
        "禁止让新窗口顺推项目生产",
        "若本窗口改的是技能/插件/脚本",
        "只有确实在做项目生产",
        "工作线不是 `production`",
    ];
    // Non-vacuity control: the matcher detects a known legacy string.
    assert!(banned[0].len() > 4 && "禁止让新窗口顺推项目生产".contains(banned[0]));

    let work_sources = [
        ("switch_desc", sw_desc),
        ("work_line_desc", wl_desc),
        ("handoff_intent_desc", hi_desc),
        ("relay_hint", hint),
    ];
    for (name, text) in work_sources {
        assert!(!text.trim().is_empty(), "{name} empty");
        for b in banned {
            assert!(!text.contains(b), "{name} contains C-9 ban {b:?}: {text}");
        }
        assert!(
            !text.contains("工作线不是 production，或接管意图"),
            "{name} unquoted C-9"
        );
        assert!(
            text.contains("resume_decision"),
            "{name} missing resume_decision"
        );
        assert!(text.contains("允许域"), "{name} missing 允许域");
    }

    for token in [
        "request_window_switch",
        "work_line",
        "handoff_intent",
        "新窗口仍需逐项确认",
        "proceed=true",
        "proceed=false",
        "default_ask",
        "ok",
        "warn",
        "err",
        "sizes.advice",
    ] {
        assert!(hint.contains(token), "hint missing {token}");
    }
    assert!(
        !hint.contains("改的是技能/插件/档案"),
        "hint still has legacy prefix"
    );

    assert!(
        os_desc.contains("12,000") || os_desc.contains("12000"),
        "allow_oversize desc missing goal ok budget"
    );
    assert!(
        os_desc.contains("16,000") || os_desc.contains("16000"),
        "allow_oversize desc missing goal warn budget"
    );
    assert!(
        os_desc.contains("8,000") || os_desc.contains("8000"),
        "allow_oversize desc missing non-goal budget"
    );

    let cont_desc = cont["description"].as_str().unwrap();
    let quote_desc = prop_desc(cont, "source_quote");
    for (name, text) in [
        ("continuation_desc", cont_desc),
        ("source_quote_desc", quote_desc),
    ] {
        assert!(
            !text.contains("只做结构校验"),
            "{name} still says structure-only"
        );
        assert!(text.contains("机械"), "{name} missing 机械");
        assert!(text.contains("子串"), "{name} missing 子串");
        assert!(text.contains("原话"), "{name} missing 原话");
    }
    assert!(
        cont_desc.contains("quote_verify") || cont_desc.contains("原话核验"),
        "cont desc mentions quote_verify"
    );
}

#[test]
fn all_tool_descriptions_non_empty() {
    let tools = lh_mcp::tools_value();
    let arr = tools.as_array().expect("tools array");
    assert_eq!(arr.len(), 17, "MCP tool count must stay 17");
    let mut descs = Vec::new();
    for t in arr {
        let top = t.get("description").expect("tool has description");
        assert!(
            top.is_string() && !top.as_str().unwrap().trim().is_empty(),
            "empty tool description on {t}"
        );
        collect_descriptions(&t["inputSchema"], &mut descs);
    }
    assert!(
        descs.len() >= 40,
        "expected >=40 schema descriptions, got {}",
        descs.len()
    );
    for d in &descs {
        assert!(d.is_string(), "description must be string: {d}");
        assert!(
            !d.as_str().unwrap().trim().is_empty(),
            "blank description found: {d}"
        );
    }
}

fn collect_rs_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else {
        panic!("cannot read src dir {}", dir.display());
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_rs_files(&p, out);
        } else if p.extension().and_then(|s| s.to_str()) == Some("rs") {
            out.push(p);
        }
    }
}

#[test]
fn no_fake_tool_name_extend_write_scope_in_src_and_schema() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap();
    let crates_dir = root.join("crates");
    let mut src_files = Vec::new();
    for crate_name in [
        "lh-cli",
        "lh-core",
        "lh-hook",
        "lh-intent",
        "lh-mcp",
        "lh-tool",
    ] {
        let src = crates_dir.join(crate_name).join("src");
        assert!(src.is_dir(), "missing src dir {}", src.display());
        collect_rs_files(&src, &mut src_files);
    }
    assert!(
        src_files.len() >= 40,
        "expected >=40 src .rs files, got {}",
        src_files.len()
    );
    let fake = concat!("extend_", "write_scope");
    for f in &src_files {
        let text = fs::read_to_string(f).unwrap();
        assert!(!text.contains(fake), "fake tool name in {}", f.display());
    }
    let schema_text = serde_json::to_string(lh_mcp::tools_value()).unwrap();
    assert!(!schema_text.contains(fake), "fake tool name in MCP schema");
    assert!(
        schema_text.contains("declare_write_scope"),
        "real tool name missing"
    );
}
