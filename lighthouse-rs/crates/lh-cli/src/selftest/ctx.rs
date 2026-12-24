//! Shared selftest context: fixture paths, executables and collected check outcomes.

use std::path::{Path, PathBuf};

use lh_core::{Paths, load_state};
use serde_json::Value;

use crate::selftest::harness::CheckOutcome;
use crate::selftest::support::{
    HookRun, McpRun, ToolResult, mcp_run, run_hook, tool_call, tool_result,
};

pub struct Ctx {
    pub home: PathBuf,
    pub paths: Paths,
    pub project: String,
    pub empty_project: String,
    pub unique_project: String,
    pub main_wire: PathBuf,
    pub tool_exe: PathBuf,
    pub mcp_exe: PathBuf,
    pub results: Vec<CheckOutcome>,
}

impl Ctx {
    pub fn check(&mut self, id: &str, ok: bool, detail: impl Into<String>) {
        self.results.push(CheckOutcome {
            id: id.to_string(),
            ok,
            detail: detail.into(),
        });
    }

    /// Records `HOST-EXISTING-<n>` (3-digit) for this check.
    pub fn check_n(&mut self, n: u32, ok: bool, detail: impl Into<String>) {
        let id = format!("HOST-EXISTING-{n:03}");
        self.check(&id, ok, detail);
    }

    pub fn home_s(&self) -> String {
        self.home.to_string_lossy().to_string()
    }

    pub fn home_rel(&self, rel: &str) -> PathBuf {
        self.home.join(rel)
    }

    pub fn project_dir(&self) -> PathBuf {
        PathBuf::from(&self.project)
    }

    pub fn mcp(&self, requests: &[Value]) -> McpRun {
        mcp_run(&self.home, &self.mcp_exe, requests, &[])
    }

    pub fn mcp_env(&self, requests: &[Value], extra_env: &[(&str, &str)]) -> McpRun {
        mcp_run(&self.home, &self.mcp_exe, requests, extra_env)
    }

    /// One `tools/call` over a fresh MCP subprocess; returns `tool_result(resp)`.
    pub fn tool_call(&self, id: i64, name: &str, args: Value) -> ToolResult {
        let run = self.mcp(&[tool_call(id, name, args)]);
        tool_result(run.resp(id))
    }

    pub fn hook(&self, channel: &str, payload: &Value) -> HookRun {
        run_hook(&self.home, &self.tool_exe, channel, payload)
    }

    pub fn load_state(&self) -> lh_core::State {
        load_state(&self.paths).unwrap_or_else(|_| lh_core::State::empty())
    }

    pub fn state_path(&self) -> PathBuf {
        self.paths.state_file.clone()
    }

    pub fn config_path(&self) -> PathBuf {
        self.paths.config_file.clone()
    }

    pub fn path_s(path: &Path) -> String {
        path.to_string_lossy().to_string()
    }
}
