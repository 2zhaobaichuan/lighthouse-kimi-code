#![allow(dead_code)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

pub const TOOL_BIN: &str = env!("CARGO_BIN_EXE_lighthouse-tool");
pub const CONFIG_TOML: &str = "default_model = \"test/model\"\n\n[models.\"test/model\"]\nmodel = \"test/model\"\nmax_context_size = 100_000\n";

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn write_text(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent");
    }
    std::fs::write(path, content).expect("write file");
}

pub fn write_json(path: &Path, value: &lh_cli::serde_json::Value) {
    write_text(
        path,
        &lh_cli::serde_json::to_string_pretty(value).expect("json"),
    );
}

pub fn archive_text(marker: &str) -> String {
    format!(
        "# {marker}\n\n## 七 本项目所需能力\n- Skill: test-skill\n\n## 八 用户长期指令与阶段目标\n- {marker} 完成后暂停\n\n## 四 进度快照\n### 下一步\n- 继续{marker}\n"
    )
}

/// Writes `<home>/sessions/wd_test/<id>/state.json` and `agents/main/wire.jsonl`.
pub fn mk_session(home: &Path, id: &str, cwd: &str, tokens: Option<i64>) -> PathBuf {
    let now = now_ms();
    let root = home.join("sessions").join("wd_test").join(id);
    let main = root.join("agents").join("main");
    std::fs::create_dir_all(&main).expect("create session dir");
    let mut wire = String::new();
    wire.push_str(
        &lh_cli::serde_json::json!({"type": "llm.request", "modelAlias": "test/model"}).to_string(),
    );
    wire.push('\n');
    if let Some(tokens) = tokens {
        wire.push_str(
            &lh_cli::serde_json::json!({"type": "token_counting.measured", "tokens": tokens, "time": now})
                .to_string(),
        );
        wire.push('\n');
    }
    std::fs::write(main.join("wire.jsonl"), wire).expect("write wire");
    std::fs::write(
        root.join("state.json"),
        lh_cli::serde_json::json!({"id": id, "cwd": cwd, "createdAt": now, "updatedAt": now})
            .to_string(),
    )
    .expect("write session state");
    main.join("wire.jsonl")
}

pub struct Run {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Run {
    pub fn combined(&self) -> String {
        format!("{}{}", self.stdout, self.stderr)
    }
}

pub struct TestHome {
    path: PathBuf,
}

impl TestHome {
    pub fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path =
            std::env::temp_dir().join(format!("lh-l08-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(path.join("lighthouse")).expect("create lighthouse dir");
        std::fs::create_dir_all(path.join("sessions").join("wd_test")).expect("create sessions");
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn s(&self) -> String {
        self.path.to_string_lossy().to_string()
    }

    pub fn rel(&self, rel: &str) -> PathBuf {
        self.path.join(rel)
    }

    pub fn write(&self, rel: &str, content: &str) {
        write_text(&self.path.join(rel), content);
    }

    pub fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.path.join(rel)).unwrap_or_default()
    }

    pub fn run(&self, args: &[&str]) -> Run {
        self.run_full(args, None, &[], None)
    }

    pub fn run_env(&self, args: &[&str], extra_env: &[(&str, &str)]) -> Run {
        self.run_full(args, None, extra_env, None)
    }

    pub fn run_stdin(&self, args: &[&str], input: &str) -> Run {
        self.run_full(args, Some(input), &[], None)
    }

    pub fn run_in(&self, cwd: &Path, args: &[&str]) -> Run {
        self.run_full(args, None, &[], Some(cwd))
    }

    fn run_full(
        &self,
        args: &[&str],
        input: Option<&str>,
        extra_env: &[(&str, &str)],
        cwd: Option<&Path>,
    ) -> Run {
        let mut command = Command::new(TOOL_BIN);
        command
            .args(args)
            .env("KIMI_CODE_HOME", &self.path)
            .env("LIGHTHOUSE_NO_CLIPBOARD", "1")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in extra_env {
            command.env(key, value);
        }
        if let Some(cwd) = cwd {
            command.current_dir(cwd);
        }
        if input.is_some() {
            command.stdin(Stdio::piped());
        } else {
            command.stdin(Stdio::null());
        }
        let mut child = command.spawn().expect("spawn lighthouse-tool");
        if let Some(text) = input {
            let mut stdin = child.stdin.take().expect("stdin");
            let _ = stdin.write_all(text.as_bytes());
            let _ = stdin.flush();
        }
        let out = child.wait_with_output().expect("wait lighthouse-tool");
        Run {
            status: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }
}

impl Drop for TestHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Healthy fixture: config.toml + config.json + project archive + session `s1` registered via
/// the real `hook user-prompt-submit` (so state.json/current/goal are produced by product code).
pub fn healthy_home(tag: &str) -> (TestHome, PathBuf, String) {
    let home = TestHome::new(tag);
    let project = home.path().join("project");
    std::fs::create_dir_all(project.join(".lighthouse")).expect("project dirs");
    write_text(&project.join(".lighthouse").join("enabled"), "");
    write_text(
        &project.join(lh_core_archive_filename()),
        &archive_text("测试项目"),
    );
    home.write("config.toml", CONFIG_TOML);
    home.write("lighthouse/config.json", "{\"launch\":\"none\"}\n");
    let project_s = project.to_string_lossy().to_string();
    mk_session(home.path(), "s1", &project_s, Some(60000));
    let payload = lh_cli::serde_json::json!({"session_id": "s1"}).to_string();
    let run = home.run_stdin(&["hook", "user-prompt-submit"], &payload);
    assert_eq!(run.status, 0, "hook fixture failed: {}", run.stderr);
    (home, project, project_s)
}

fn lh_core_archive_filename() -> &'static str {
    "【灯塔协议】接手必读.md"
}

/// Recursive snapshot of (relative path, size, mtime nanos), excluding files under `skip`.
pub fn snapshot(root: &Path) -> Vec<(String, u64, u128)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            let path = entry.path();
            if ft.is_dir() {
                stack.push(path);
            } else if ft.is_file() {
                let meta = entry.metadata().ok();
                let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
                let mtime = meta
                    .as_ref()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                let rel = path
                    .strip_prefix(root)
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_default();
                out.push((rel, size, mtime));
            }
        }
    }
    out.sort();
    out
}

/// Snapshot of file names + sizes (mtime-independent, for read-only checks after our own reads).
pub fn file_list(root: &Path) -> Vec<(String, u64)> {
    snapshot(root)
        .into_iter()
        .map(|(rel, size, _)| (rel, size))
        .collect()
}
