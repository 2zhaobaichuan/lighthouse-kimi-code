//! Temporary fixture mirroring `selftest.mjs:92-205` (`buildFixture()`), with a single
//! fault-injection point in `FixtureWriter::write_file`.

use std::path::{Path, PathBuf};

use lh_core::state::empty_alerts_map;
use lh_core::{Paths, UpdateOptions, register_session, update_state_try};
use serde_json::{Map, Value, json};

use crate::selftest::support::now_ms;

pub const CONFIG_TOML: &str = "default_model = \"test/model\"\n\n[models.\"test/model\"]\nmodel = \"test/model\"\nmax_context_size = 100_000\n";

pub const ARCHIVE_TEXT: &str = "# 测试项目档案\n\n## 七 本项目所需能力（插件 / Skill / MCP）\n- Skill: test-skill（测试用）\n- MCP: test-mcp（测试用）\n\n## 八 用户长期指令与阶段目标\n- 第一阶段：完成 A 后暂停，等用户确认\n- 交付节奏：每卷写完暂停\n- 禁止事项：不要擅自改设定\n\n## 四 进度快照\n### 下一步\n- 完成 B\n\n### 等待用户拍板\n- 是否继续 C\n";

pub const SESSION_SELFTEST: &str = "session_selftest";
pub const SESSION_MEASURE: &str = "session_measure";
pub const SESSION_HOOK: &str = "session_hook";
pub const SESSION_NOGATE: &str = "session_nogate";
pub const SESSION_TWO: &str = "session_two";
pub const SESSION_UNIQUE: &str = "session_unique";
pub const CWD_HINT: &str = "C:\\Program Files\\Kimi Code";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Fault {
    #[default]
    None,
    /// Fail the N-th (0-based) fixture write with a simulated disk-full error.
    WriteFailAt(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixtureWriteError {
    pub path: String,
    pub message: String,
}

impl FixtureWriteError {
    pub fn render(&self) -> String {
        format!("夹具写入失败：{}（{}）", self.path, self.message)
    }
}

pub struct FixtureWriter {
    fault: Fault,
    writes: usize,
}

impl FixtureWriter {
    pub fn new(fault: Fault) -> Self {
        Self { fault, writes: 0 }
    }

    pub fn writes(&self) -> usize {
        self.writes
    }

    pub fn write_file(&mut self, path: &Path, bytes: &[u8]) -> Result<(), FixtureWriteError> {
        if let Fault::WriteFailAt(n) = self.fault
            && self.writes == n
        {
            self.writes += 1;
            return Err(FixtureWriteError {
                path: path.to_string_lossy().to_string(),
                message: format!("模拟磁盘满：夹具写入失败（WriteFailAt {n}）"),
            });
        }
        self.writes += 1;
        write_direct(path, bytes).map_err(|err| FixtureWriteError {
            path: path.to_string_lossy().to_string(),
            message: err.to_string(),
        })
    }

    pub fn write_text(&mut self, path: &Path, text: &str) -> Result<(), FixtureWriteError> {
        self.write_file(path, text.as_bytes())
    }

    pub fn write_json(&mut self, path: &Path, value: &Value) -> Result<(), FixtureWriteError> {
        let text = serde_json::to_string_pretty(value).map_err(|err| FixtureWriteError {
            path: path.to_string_lossy().to_string(),
            message: err.to_string(),
        })?;
        self.write_text(path, &text)
    }
}

/// Free-function form of the fixture write entry (taskbook §2.2).
pub fn write_file(
    writer: &mut FixtureWriter,
    path: &Path,
    bytes: &[u8],
) -> Result<(), FixtureWriteError> {
    writer.write_file(path, bytes)
}

/// Direct write without fault injection (check-time mutations).
pub fn write_direct(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, bytes)
}

pub fn write_text_direct(path: &Path, text: &str) -> std::io::Result<()> {
    write_direct(path, text.as_bytes())
}

pub fn write_json_direct(path: &Path, value: &Value) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(value).unwrap_or_else(|_| "null".to_string());
    write_direct(path, text.as_bytes())
}

pub fn write_json_compact(path: &Path, value: &Value) -> std::io::Result<()> {
    let text = serde_json::to_string(value).unwrap_or_else(|_| "null".to_string());
    write_direct(path, text.as_bytes())
}

pub fn append_json_line(path: &Path, value: &Value) -> std::io::Result<()> {
    use std::io::Write as _;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let mut handle = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    handle.write_all(value.to_string().as_bytes())?;
    handle.write_all(b"\n")?;
    Ok(())
}

pub fn ssess_entry(now: i64) -> Value {
    json!({
        "cwd": null,
        "cwd_source": null,
        "cwd_hint": CWD_HINT,
        "first_seen": now,
        "last_seen": now,
        "status": "active",
        "alerts": Value::Object(empty_alerts_map()),
        "measure": null,
        "id_announced": false,
        "skip_until": 0,
        "skip_reason": null,
    })
}

/// `mkSession(id, cwd, tokens = 60000)` (selftest.mjs:104-114). Returns the main wire path.
pub fn mk_session(
    writer: &mut FixtureWriter,
    home: &Path,
    id: &str,
    cwd: &str,
    tokens: Option<i64>,
) -> Result<PathBuf, FixtureWriteError> {
    let dir = home
        .join("sessions")
        .join("wd_test")
        .join(id)
        .join("agents")
        .join("main");
    let now = now_ms();
    let mut wire = String::new();
    wire.push_str(&json!({"type": "llm.request", "modelAlias": "test/model"}).to_string());
    wire.push('\n');
    if let Some(tokens) = tokens {
        wire.push_str(
            &json!({"type": "token_counting.measured", "tokens": tokens, "time": now}).to_string(),
        );
        wire.push('\n');
    }
    let wire_path = dir.join("wire.jsonl");
    writer.write_text(&wire_path, &wire)?;
    let state_path = home
        .join("sessions")
        .join("wd_test")
        .join(id)
        .join("state.json");
    writer.write_text(
        &state_path,
        &json!({"id": id, "cwd": cwd, "createdAt": now, "updatedAt": now}).to_string(),
    )?;
    Ok(wire_path)
}

pub struct Fixture {
    pub home: PathBuf,
    pub paths: Paths,
    pub project: String,
    pub empty_project: String,
    pub unique_project: String,
    pub main_wire: PathBuf,
}

/// `buildFixture()` (selftest.mjs:116-201) plus the post-register state of `session_selftest`.
pub fn build_fixture(
    writer: &mut FixtureWriter,
    home: &Path,
) -> Result<Fixture, FixtureWriteError> {
    let root = home.to_path_buf();
    let project = root.join("project").to_string_lossy().to_string();
    let empty_project = root.join("empty-project").to_string_lossy().to_string();
    let unique_project = root.join("unique-project").to_string_lossy().to_string();
    let lighthouse = root.join("lighthouse");
    std::fs::create_dir_all(&lighthouse).map_err(|err| FixtureWriteError {
        path: lighthouse.to_string_lossy().to_string(),
        message: err.to_string(),
    })?;
    std::fs::create_dir_all(root.join("sessions").join("wd_test")).map_err(|err| {
        FixtureWriteError {
            path: root
                .join("sessions")
                .join("wd_test")
                .to_string_lossy()
                .to_string(),
            message: err.to_string(),
        }
    })?;

    writer.write_text(
        &root.join("skills").join("test-skill").join("SKILL.md"),
        "# test skill\n",
    )?;
    writer.write_text(
        &root
            .join("plugins")
            .join("managed")
            .join("test-plugin")
            .join("skills")
            .join("test-skill2")
            .join("SKILL.md"),
        "# test skill 2\n",
    )?;
    writer.write_json(
        &root.join("mcp.json"),
        &json!({"mcpServers": {"test-mcp": {"command": "x"}, "lighthouse-assistant": {"command": "node"}}}),
    )?;
    writer.write_text(&root.join("config.toml"), CONFIG_TOML)?;
    writer.write_json(
        &lighthouse.join("config.json"),
        &json!({"launch": "none", "governance_enabled": false, "trace_enabled": false, "continuation_enabled": false}),
    )?;
    writer.write_text(&Path::new(&project).join(".lighthouse").join("enabled"), "")?;
    writer.write_text(
        &Path::new(&project).join(lh_core::ARCHIVE_FILENAME),
        ARCHIVE_TEXT,
    )?;

    std::fs::create_dir_all(&empty_project).map_err(|err| FixtureWriteError {
        path: empty_project.clone(),
        message: err.to_string(),
    })?;
    std::fs::create_dir_all(&unique_project).map_err(|err| FixtureWriteError {
        path: unique_project.clone(),
        message: err.to_string(),
    })?;

    mk_session(writer, &root, SESSION_SELFTEST, &project, Some(60000))?;
    let main_wire = mk_session(writer, &root, SESSION_MEASURE, &project, Some(60000))?;
    mk_session(writer, &root, SESSION_HOOK, &project, Some(60000))?;
    mk_session(writer, &root, SESSION_NOGATE, &empty_project, Some(60000))?;
    mk_session(writer, &root, SESSION_TWO, &empty_project, Some(60000))?;
    mk_session(writer, &root, SESSION_UNIQUE, &unique_project, Some(60000))?;

    let now = now_ms();
    let mut sessions = Map::new();
    for id in [
        SESSION_SELFTEST,
        SESSION_MEASURE,
        SESSION_HOOK,
        SESSION_NOGATE,
        SESSION_TWO,
        SESSION_UNIQUE,
    ] {
        sessions.insert(id.to_string(), ssess_entry(now));
    }
    let state = json!({
        "version": 1,
        "current": SESSION_SELFTEST,
        "sessions": Value::Object(sessions),
        "handoffs": [],
    });
    writer.write_json(&lighthouse.join("state.json"), &state)?;

    let paths = Paths::new(&root);
    let result = update_state_try(
        &paths,
        &UpdateOptions {
            timeout_ms: Some(3000),
            required: true,
        },
        |s| -> lh_core::Result<()> {
            register_session(
                s,
                &paths,
                SESSION_SELFTEST,
                Some(&project),
                "session-start",
                "disk",
                now,
            )
        },
    );
    match result {
        Ok(_) => {}
        Err(err) => {
            return Err(FixtureWriteError {
                path: paths.state_file.to_string_lossy().to_string(),
                message: format!("夹具注册初始会话失败：{}", err.message()),
            });
        }
    }

    Ok(Fixture {
        paths,
        home: root,
        project,
        empty_project,
        unique_project,
        main_wire,
    })
}

/// Check-time `mkSession(...)` (no fault injection).
pub fn mk_session_direct(home: &Path, id: &str, cwd: &str, tokens: Option<i64>) -> PathBuf {
    let mut writer = FixtureWriter::new(Fault::None);
    mk_session(&mut writer, home, id, cwd, tokens).unwrap_or_default()
}

pub fn default_goal_id(session_id: &str) -> String {
    format!("goal_{session_id}")
}

pub fn default_goal_archive(root: &str, goal_id: &str) -> String {
    lh_core::default_goal_archive(root, goal_id)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// `archiveText(marker)` (selftest.mjs:1819-1824).
pub fn archive_text(marker: &str) -> String {
    [
        format!("# {marker}"),
        String::new(),
        "## 七 本项目所需能力".to_string(),
        "- Skill: test-skill".to_string(),
        String::new(),
        "## 八 用户长期指令与阶段目标".to_string(),
        format!("- {marker} 完成后暂停"),
        String::new(),
        "## 四 进度快照".to_string(),
        "### 下一步".to_string(),
        format!("- 继续{marker}"),
        String::new(),
    ]
    .join("\n")
}
