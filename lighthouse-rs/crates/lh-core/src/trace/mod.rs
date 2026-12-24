mod archive;
mod artifacts;
pub mod common;
pub mod cursor;
mod relay;
pub mod wire;

use serde_json::Value;

use crate::paths::Paths;

pub const TRACE_TOOL_NAMES: [&str; 4] = [
    "trace_archive",
    "trace_relay",
    "trace_wire",
    "trace_artifacts",
];

pub const TRACE_NOT_FOUND_NOTE: &str =
    "当前查询条件下未命中可返回证据；请核对过滤条件、目标或路径，并可用其它 trace 工具交叉取证。";

pub const TRACE_WIRE_STATUS_NOTE: &str = "interrupted 由两条机械规则给出：最后一条非空行 JSON 解析失败，或最近一次 prompt.completed 的 reason 不是 completed（含尚无 prompt.completed 记录）；仍在运行中的会话也可能满足第二条，请结合 wire mtime 与其它工具交叉核对。";

pub fn is_trace_tool(name: &str) -> bool {
    TRACE_TOOL_NAMES.contains(&name)
}

pub fn read_trace_enabled(paths: &Paths) -> bool {
    crate::governance::read_config_readonly(paths).trace_enabled
}

pub fn tool_trace_archive(paths: &Paths, args: &Value) -> crate::error::Result<Value> {
    archive::tool_trace_archive(paths, args)
}

pub fn tool_trace_relay(paths: &Paths, args: &Value) -> crate::error::Result<Value> {
    relay::tool_trace_relay(paths, args)
}

pub fn tool_trace_wire(paths: &Paths, args: &Value) -> crate::error::Result<Value> {
    wire::tool_trace_wire(paths, args)
}

pub fn tool_trace_artifacts(paths: &Paths, args: &Value) -> crate::error::Result<Value> {
    artifacts::tool_trace_artifacts(paths, args)
}
