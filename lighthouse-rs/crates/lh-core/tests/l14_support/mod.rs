#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use lh_core::continuation::CONTINUATION_TOOL_NAME;
use lh_core::process::Platform;
use lh_core::tools::{SwitchRuntime, tool_request_window_switch_with};
use lh_core::{Paths, tool_get_context_status, tool_get_relay_context};
use serde_json::{Value, json};

use crate::l06_support::{
    L06Fixture, add_registered_session, append_tool_call, append_user_prompt, default_goal_id,
    mk_session, record_switch_call, write_text,
};
use crate::l07_support::FakeRunner;

static SEQ: AtomicU64 = AtomicU64::new(0);

pub const GRANT_TOOL: &str = "record_continuation_directive";
pub const PREFIXED_CONT_TOOL: &str =
    "mcp__plugin-lighthouse_lighthouse-assistant__record_continuation_directive";
pub const RULE2_MSG: &str = "跨目标持续指令写入被拒绝：goal_id 与当前会话绑定目标不一致";

pub fn next_seq() -> u64 {
    SEQ.fetch_add(1, Ordering::SeqCst)
}

pub fn archive_text_with_wl(wl: &str) -> String {
    format!(
        "# L14 测试目标档案\n\n- 工作线：{wl}\n\n## 七 本项目所需能力（插件 / Skill / MCP）\n- Skill: test-skill（测试用）\n- MCP: test-mcp（测试用）\n\n## 八 用户长期指令与阶段目标\n- 完成 A 后按阶段目标推进\n\n## 四 进度快照\n### 下一步\n- 继续完成下一步 B\n\n### 等待用户拍板\n- 是否批准方案 C\n"
    )
}

pub struct L14Fixture {
    pub fx: L06Fixture,
    pub sid: String,
    pub gid: String,
    pub archive: PathBuf,
    pub archive_str: String,
}

impl L14Fixture {
    pub fn new(tag: &str) -> Self {
        Self::new_with_wl(tag, "toolchain")
    }

    pub fn new_with_wl(tag: &str, archive_wl: &str) -> Self {
        let fx = L06Fixture::new(&format!("l14-{tag}"));
        // Isolate orthogonal R13 module B boss-requirement gate: these tests verify continuation/switch mechanics.
        fx.home
            .write_config(&json!({"launch": "none", "boss_requirement_guard": false}));
        let sid = format!("session_l14_{tag}");
        mk_session(&fx.home, &sid, &fx.project, Some(1000));
        add_registered_session(&fx.home, &sid, &fx.project);
        let gid = default_goal_id(&sid);
        let archive = PathBuf::from(
            fx.home.read_state_json()["goals"][&gid]["archive_path"]
                .as_str()
                .expect("archive_path")
                .to_string(),
        );
        write_text(&archive, &archive_text_with_wl(archive_wl));
        Self {
            archive_str: archive.to_string_lossy().to_string(),
            fx,
            sid,
            gid,
            archive,
        }
    }

    pub fn paths(&self) -> Paths {
        self.fx.home.paths()
    }

    pub fn project_root(&self) -> PathBuf {
        PathBuf::from(&self.fx.project)
    }

    pub fn governance_dir(&self) -> PathBuf {
        self.project_root().join(".lighthouse").join("governance")
    }

    pub fn set_config(&self, v: &Value) {
        // Keep orthogonal R13 module B boss-requirement gate isolated across config overrides too.
        let mut merged = v.clone();
        if let Some(obj) = merged.as_object_mut() {
            obj.entry("boss_requirement_guard")
                .or_insert(Value::Bool(false));
        }
        self.fx.home.write_config(&merged);
    }

    /// Pure JSON grant-args constructor: builds parameters only and NEVER writes `main/wire.jsonl`.
    /// Positive cases that need quote verification must explicitly call `seed_quote_as_user_prompt`
    /// (or `l06_support::append_user_prompt`) beforehand.
    pub fn grant_args(&self, quote: &str) -> Value {
        json!({
            "session_id": self.sid,
            "goal_id": self.gid,
            "action": "grant",
            "mode": "until_done",
            "scope": ["production", "toolchain", "maintenance", "research", "mixed"],
            "stop_conditions": ["goal_complete", "quota_exhausted"],
            "source_quote": quote,
        })
    }

    /// Explicitly records a real user prompt (`origin.clientMetadata[0].display_text` host shape)
    /// containing `quote` into `main/wire.jsonl` for positive quote-verification cases.
    pub fn seed_quote_as_user_prompt(&self, quote: &str) {
        if !quote.trim().is_empty() {
            append_user_prompt(&self.fx.home, &self.sid, quote);
        }
    }

    /// Records the main wire `tool.call` proof (caller check only; never seeds user prompt text).
    pub fn grant_tool(&self, args: &Value) -> Value {
        append_tool_call(&self.fx.home, &self.sid, GRANT_TOOL, args, "main");
        lh_core::continuation::tool_record_continuation_directive(&self.paths(), args)
            .expect("grant tool call returns Ok")
    }

    pub fn call_tool_raw(
        &self,
        args: &Value,
        agent: &str,
        tool_name: &str,
    ) -> lh_core::Result<Value> {
        if !agent.is_empty() {
            append_tool_call(&self.fx.home, &self.sid, tool_name, args, agent);
        }
        lh_core::continuation::tool_record_continuation_directive(&self.paths(), args)
    }

    pub fn switch_args(&self, wl: &str, hi: &str, dry: bool) -> Value {
        let n = next_seq();
        json!({
            "session_id": self.sid,
            "handoff_prompt": format!("## 当前进度\n已完成 L14 步骤 {n}。\n## 下一步\n直接执行 L14 下一步验证动作 {n}，读取证据文件。"),
            "required_capabilities": "- Skill: test-skill",
            "user_directives": "- 本轮临时指令：按交接下一步推进。",
            "work_line": wl,
            "handoff_intent": hi,
            "dry_run": dry,
        })
    }

    pub fn switch_with_runtime(&self, args: &Value, runner: &FakeRunner) -> lh_core::Result<Value> {
        record_switch_call(&self.fx.home, &self.sid, args);
        let runtime = SwitchRuntime {
            platform: Platform::current(),
            runner,
            clip_command: "clip.exe",
            clipboard_disabled: true,
        };
        let out = tool_request_window_switch_with(&self.paths(), args, &runtime);
        assert!(
            runner.calls().is_empty(),
            "launch=none + clipboard_disabled must not run external commands"
        );
        out
    }

    pub fn switch(&self, args: &Value) -> Value {
        let runner = FakeRunner::new(vec![]);
        self.switch_with_runtime(args, &runner)
            .expect("switch should succeed")
    }

    pub fn get_status(&self, extra: &Value) -> Value {
        let mut m = serde_json::Map::new();
        m.insert("session_id".into(), Value::String(self.sid.clone()));
        if let Some(o) = extra.as_object() {
            for (k, v) in o {
                m.insert(k.clone(), v.clone());
            }
        }
        tool_get_context_status(&self.paths(), &Value::Object(m)).expect("get_context_status")
    }

    pub fn get_relay_ctx(&self) -> Value {
        tool_get_relay_context(&self.paths(), &json!({"session_id": self.sid}))
            .expect("get_relay_context")
    }

    pub fn get_gov_state(&self) -> Value {
        lh_core::tools::dispatch_tool(
            &self.paths(),
            Some(&Value::String("get_governance_state".into())),
            &json!({"session_id": self.sid}),
        )
        .expect("get_governance_state")
    }

    pub fn state_json_bytes(&self) -> Vec<u8> {
        std::fs::read(self.fx.home.state_path()).expect("read state.json bytes")
    }

    pub fn cont_in_state(&self) -> Option<Value> {
        self.fx.home.read_state_json()["goals"][&self.gid]
            .get("continuation")
            .cloned()
    }

    pub fn audit_files(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        if let Ok(rd) = std::fs::read_dir(self.governance_dir()) {
            for e in rd.flatten() {
                if e.path().is_file() {
                    out.push(e.path());
                }
            }
        }
        out.sort();
        out
    }

    pub fn consume_path(&self) -> PathBuf {
        self.fx.consume_path()
    }
}

pub fn dir_file_count(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .map(|rd| rd.flatten().filter(|e| e.path().is_file()).count())
        .unwrap_or(0)
}

pub fn cont_tool_value_name() -> Value {
    Value::String(CONTINUATION_TOOL_NAME.to_string())
}
