//! `status [--session <id>] [--json]` — CLI wrapper around the MCP status tools.

use lh_core::{Paths, tool_get_context_status, tool_get_monitor_state};
use serde_json::{Value, json};

pub const USAGE: &str = "用法：lighthouse-tool status [--session <id>] [--json]";

fn json_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "(无)".to_string(),
        other => other.to_string(),
    }
}

pub fn run(args: &[String]) -> i32 {
    let mut session: Option<String> = None;
    let mut json_flag = false;
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--session" => {
                let Some(value) = args.get(i + 1) else {
                    eprintln!("{USAGE}");
                    return 2;
                };
                if value.starts_with("--") {
                    eprintln!("{USAGE}");
                    return 2;
                }
                session = Some(value.clone());
                i += 2;
            }
            "--json" => {
                json_flag = true;
                i += 1;
            }
            _ => {
                eprintln!("{USAGE}");
                return 2;
            }
        }
    }
    let paths = Paths::from_env();
    let tool_args = match &session {
        Some(id) => json!({"session_id": id}),
        None => json!({}),
    };
    let context = match tool_get_context_status(&paths, &tool_args) {
        Ok(value) => value,
        Err(err) => {
            eprintln!("status 错误：{}", err.message());
            return 1;
        }
    };
    let monitor = match tool_get_monitor_state(&paths) {
        Ok(value) => value,
        Err(err) => {
            eprintln!("status 错误：{}", err.message());
            return 1;
        }
    };
    if json_flag {
        let out = json!({"context": context, "monitor": monitor});
        println!(
            "{}",
            serde_json::to_string_pretty(&out).unwrap_or_else(|_| "{}".to_string())
        );
        return 0;
    }
    let session_id = context
        .get("session_id")
        .map(json_text)
        .unwrap_or_else(|| "(无)".to_string());
    let status = context
        .get("status")
        .map(json_text)
        .unwrap_or_else(|| "(无)".to_string());
    let goal_id = context
        .get("goal_id")
        .map(json_text)
        .unwrap_or_else(|| "(无)".to_string());
    let log_size = monitor.get("log_size").and_then(Value::as_u64).unwrap_or(0);
    println!("session_id={session_id}");
    println!("status={status}");
    println!("goal_id={goal_id}");
    println!("log_size={log_size}");
    if let Some(measured) = context.get("measured").filter(|v| v.is_object()) {
        let tokens = measured.get("tokens").map(json_text).unwrap_or_default();
        let pct = measured.get("pct").map(json_text).unwrap_or_default();
        let model = measured.get("model").map(json_text).unwrap_or_default();
        println!("measured_tokens={tokens}");
        println!("measured_pct={pct}");
        println!("measured_model={model}");
    }
    let healthy = context.get("healthy").map(json_text).unwrap_or_default();
    println!("healthy={healthy}");
    let cwd = context.get("cwd").map(json_text).unwrap_or_default();
    println!("cwd={cwd}");
    println!(
        "project_enabled={}",
        json_text(context.get("project_enabled").unwrap_or(&Value::Null))
    );
    0
}
