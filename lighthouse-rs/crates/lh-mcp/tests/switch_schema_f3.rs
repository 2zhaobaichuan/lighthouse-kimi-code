use serde_json::json;

#[test]
fn state_manifest_schema_type_allows_null() {
    let tools = lh_mcp::tools_value();
    let arr = tools.as_array().expect("tools array");
    let tool = arr
        .iter()
        .find(|t| t["name"] == json!("request_window_switch"))
        .expect("request_window_switch tool");
    let ty = &tool["inputSchema"]["properties"]["state_manifest"]["type"];
    assert_eq!(
        ty,
        &json!(["object", "null"]),
        "state_manifest type must allow null"
    );
}

#[test]
fn tools_count_17_and_other_schema_fields_unchanged() {
    let tools = lh_mcp::tools_for_flags(true, true, true);
    let arr = tools.as_array().expect("tools array");
    assert_eq!(arr.len(), 17);
    let sw = arr
        .iter()
        .find(|t| t["name"] == json!("request_window_switch"))
        .expect("request_window_switch in 17 tools");
    assert_eq!(
        sw["inputSchema"]["properties"]["expected_current_handoff_id"]["type"],
        json!("string")
    );
    let desc = sw["inputSchema"]["properties"]["state_manifest"]["description"]
        .as_str()
        .unwrap_or("");
    assert!(
        desc.contains("legacy_unverified"),
        "description unchanged: {desc}"
    );
}
