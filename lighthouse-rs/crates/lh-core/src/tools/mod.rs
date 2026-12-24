//! MCP tool implementations (mcp-server.mjs:216-1349). All domain logic lives here; the
//! `lh-mcp` crate only speaks JSON-RPC.

pub mod adopt;
pub mod defer;
pub mod monitor;
pub mod relay_ctx;
pub mod status;
pub mod support;
pub mod switch;

use serde_json::Value;

use crate::error::{Error, Result};
use crate::paths::Paths;

use self::support::template_string;

pub use adopt::tool_adopt_handoff;
pub use defer::tool_defer_handoff;
pub use monitor::tool_get_monitor_state;
pub use relay_ctx::tool_get_relay_context;
pub use status::tool_get_context_status;
pub use switch::{SwitchRuntime, tool_request_window_switch, tool_request_window_switch_with};

/// `tools/call` name dispatch (mcp-server.mjs:1535-1545); unknown tools become an ordinary
/// tool error with text `未知工具：<name>`. Governance tools are gated by
/// `config.governance_enabled` and fall back to the same unknown-tool error when disabled.
pub fn dispatch_tool(paths: &Paths, name: Option<&Value>, args: &Value) -> Result<Value> {
    if let Some(n) = name.and_then(Value::as_str)
        && crate::governance::is_governance_tool(n)
    {
        let cfg = crate::governance::read_config_readonly(paths);
        if !cfg.governance_enabled {
            return Err(Error::new(format!("未知工具：{}", template_string(name))));
        }
        return match n {
            "record_intent_review" => crate::governance::tool_record_intent_review(paths, args),
            "declare_write_scope" => crate::governance::tool_declare_write_scope(paths, args),
            "begin_write_batch" => crate::governance::tool_begin_write_batch(paths, args),
            "record_scope_evidence" => crate::governance::tool_record_scope_evidence(paths, args),
            "record_task_induction" => crate::governance::tool_record_task_induction(paths, args),
            "get_governance_state" => crate::governance::tool_get_governance_state(paths, args),
            _ => Err(Error::new(format!("未知工具：{}", template_string(name)))),
        };
    }
    if let Some(n) = name.and_then(Value::as_str)
        && crate::trace::is_trace_tool(n)
    {
        if !crate::trace::read_trace_enabled(paths) {
            return Err(Error::new(format!("未知工具：{}", template_string(name))));
        }
        return match n {
            "trace_archive" => crate::trace::tool_trace_archive(paths, args),
            "trace_relay" => crate::trace::tool_trace_relay(paths, args),
            "trace_wire" => crate::trace::tool_trace_wire(paths, args),
            "trace_artifacts" => crate::trace::tool_trace_artifacts(paths, args),
            _ => Err(Error::new(format!("未知工具：{}", template_string(name)))),
        };
    }
    if let Some(n) = name.and_then(Value::as_str)
        && crate::continuation::is_continuation_tool(n)
    {
        if !crate::continuation::read_continuation_enabled(paths) {
            return Err(Error::new(format!("未知工具：{}", template_string(name))));
        }
        return crate::continuation::tool_record_continuation_directive(paths, args);
    }
    match name.and_then(Value::as_str) {
        Some("get_context_status") => tool_get_context_status(paths, args),
        Some("get_monitor_state") => tool_get_monitor_state(paths),
        Some("get_relay_context") => tool_get_relay_context(paths, args),
        Some("adopt_handoff") => tool_adopt_handoff(paths, args),
        Some("defer_handoff") => tool_defer_handoff(paths, args),
        Some("request_window_switch") => tool_request_window_switch(paths, args),
        _ => Err(Error::new(format!("未知工具：{}", template_string(name)))),
    }
}
