#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lh_core::{ARCHIVE_FILENAME, Session, State, default_goal_archive};
use serde_json::Value;

pub const T0: i64 = 1_700_000_000_000;

static COUNTER: AtomicU64 = AtomicU64::new(0);

pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    pub fn new(tag: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path =
            std::env::temp_dir().join(format!("lh-l03-{tag}-{}-{stamp}-{n}", std::process::id()));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn str(&self) -> String {
        self.path.to_string_lossy().to_string()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

pub fn write_text(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent dir");
    }
    std::fs::write(path, content).expect("write file");
}

pub fn session_with(cwd: Option<&str>, extra: &[(&str, Value)]) -> Session {
    let mut sess = Session::default();
    if let Some(cwd) = cwd {
        sess.set_extra("cwd", Value::String(cwd.to_string()));
    }
    for (key, value) in extra {
        sess.set_extra(key, value.clone());
    }
    sess
}

pub fn state_with_session(session_id: &str, sess: Session) -> State {
    let mut state = State::empty();
    state.sessions.insert(session_id.to_string(), sess);
    state
}

pub fn default_archive_in(root: &str, session_id: &str) -> String {
    let id = lh_core::default_goal_id(session_id);
    default_goal_archive(root, &id)
        .expect("default goal archive")
        .to_string_lossy()
        .to_string()
}

pub const SELFTEST_SECTION3_ARCHIVE: &str = "# 测试项目档案\n\n## 七 本项目所需能力（插件 / Skill / MCP）\n- Skill: test-skill（测试用）\n- MCP: test-mcp（测试用）\n\n## 八 用户长期指令与阶段目标\n- 第一阶段：完成 A 后暂停，等用户确认\n- 交付节奏：每卷写完暂停\n- 禁止事项：不要擅自改设定\n\n## 四 进度快照\n### 下一步\n- 完成 B\n\n### 等待用户拍板\n- 是否继续 C\n";

pub const TEMPLATE: &str = include_str!("../fixtures/archive-template.md");

pub fn archive_path_in(root: &str) -> String {
    lh_core::join_node_path(Path::new(root), &[ARCHIVE_FILENAME])
        .to_string_lossy()
        .to_string()
}
