//! Selftest subprocess & JSON-RPC support (mirrors selftest.mjs:207-242 and helpers).

pub mod fake_server;
pub mod wire;

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

pub fn now_ms() -> i64 {
    lh_core::time_util::now_ms()
}

pub fn exe_name(stem: &str) -> String {
    if cfg!(windows) {
        format!("{stem}.exe")
    } else {
        stem.to_string()
    }
}

fn search_ancestors(start: &Path, file_name: &str, depth: usize) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let mut dir = Some(start);
    for _ in 0..=depth {
        match dir {
            Some(d) => {
                candidates.push(d.join(file_name));
                dir = d.parent();
            }
            None => break,
        }
    }
    candidates
}

/// Locates the `lighthouse-tool` executable: itself when running as the tool, otherwise a
/// sibling / ancestor directory (covers `target/debug/lighthouse-tool(.exe)` and cargo's
/// `target/debug/build/<pkg>/<hash>/out/<test>.exe`).
pub fn resolve_tool_exe() -> Result<PathBuf, String> {
    let name = exe_name("lighthouse-tool");
    let current =
        std::env::current_exe().map_err(|err| format!("无法确定当前可执行文件：{err}"))?;
    if current.file_name().and_then(|n| n.to_str()) == Some(name.as_str()) {
        return Ok(current);
    }
    let Some(parent) = current.parent() else {
        return Err("找不到 lighthouse-tool 可执行文件（当前可执行文件无父目录）".to_string());
    };
    let candidates = search_ancestors(parent, &name, 6);
    for candidate in &candidates {
        if candidate.is_file() {
            return Ok(candidate.clone());
        }
    }
    Err(format!(
        "找不到 lighthouse-tool 可执行文件（已查找：{}；请先 cargo build --workspace）",
        candidates
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join("；")
    ))
}

/// Locates `lighthouse-mcp` next to the tool executable (or in an ancestor directory).
pub fn resolve_mcp_exe(tool_exe: &Path) -> Result<PathBuf, String> {
    let name = exe_name("lighthouse-mcp");
    let Some(parent) = tool_exe.parent() else {
        return Err(format!("找不到 {name} 可执行文件（tool 无父目录）"));
    };
    let candidates = search_ancestors(parent, &name, 2);
    for candidate in &candidates {
        if candidate.is_file() {
            return Ok(candidate.clone());
        }
    }
    Err(format!(
        "找不到 {name} 可执行文件（已查找：{}；请先 cargo build --workspace）",
        candidates
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join("；")
    ))
}

#[derive(Debug, Clone, Default)]
pub struct CmdOutput {
    pub status: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
}

/// Spawns a subprocess with piped stdio, feeds `input` on a writer thread, drains stdout/stderr
/// on reader threads, and waits with a bounded deadline (kill on timeout).
pub fn run_command(
    exe: &Path,
    args: &[&str],
    input: Option<&[u8]>,
    envs: &[(&str, &str)],
    timeout_ms: u64,
) -> std::io::Result<CmdOutput> {
    let mut command = Command::new(exe);
    command
        .args(args)
        .envs(envs.iter().cloned())
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let writer = if let Some(bytes) = input {
        let mut stdin = child.stdin.take().expect("stdin pipe");
        let data = bytes.to_vec();
        Some(thread::spawn(move || {
            let _ = stdin.write_all(&data);
            let _ = stdin.flush();
        }))
    } else {
        None
    };
    let mut stdout_pipe = child.stdout.take().expect("stdout pipe");
    let stdout_thread = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe.read_to_end(&mut buf);
        buf
    });
    let mut stderr_pipe = child.stderr.take().expect("stderr pipe");
    let stderr_thread = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr_pipe.read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut status: Option<i32> = None;
    let mut timed_out = false;
    loop {
        match child.try_wait() {
            Ok(Some(exit)) => {
                status = exit.code();
                break;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    if let Ok(exit) = child.wait() {
                        status = exit.code();
                    }
                    timed_out = true;
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }
            Err(_) => break,
        }
    }
    if let Some(handle) = writer {
        let _ = handle.join();
    }
    let stdout = stdout_thread
        .join()
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    let stderr = stderr_thread
        .join()
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    Ok(CmdOutput {
        status,
        stdout,
        stderr,
        timed_out,
    })
}

fn parse_mcp_stdout(stdout: &str) -> BTreeMap<String, Value> {
    let mut map = BTreeMap::new();
    for line in stdout.trim().split('\n') {
        if line.is_empty() {
            continue;
        }
        if let Ok(value) = serde_json::from_str::<Value>(line)
            && let Some(id) = value.get("id")
            && !id.is_null()
        {
            map.insert(id_key(id), value);
        }
    }
    map
}

fn id_key(id: &Value) -> String {
    match id {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

#[derive(Debug, Clone, Default)]
pub struct McpRun {
    pub map: BTreeMap<String, Value>,
    pub stdout: String,
    pub stderr: String,
    pub status: Option<i32>,
    pub timed_out: bool,
}

impl McpRun {
    pub fn resp(&self, id: i64) -> Option<&Value> {
        self.map.get(&id.to_string())
    }

    pub fn tool(&self, id: i64) -> ToolResult {
        tool_result(self.resp(id))
    }
}

/// `mcpRun(requests, extraEnv)` (selftest.mjs:207-224) over the `lighthouse-mcp` subprocess.
pub fn mcp_run(
    home: &Path,
    mcp_exe: &Path,
    requests: &[Value],
    extra_env: &[(&str, &str)],
) -> McpRun {
    let mut input = String::new();
    for request in requests {
        input.push_str(&request.to_string());
        input.push('\n');
    }
    let home_s = home.to_string_lossy().to_string();
    let mut envs: Vec<(&str, &str)> = vec![
        ("KIMI_CODE_HOME", home_s.as_str()),
        ("LIGHTHOUSE_NO_CLIPBOARD", "1"),
    ];
    envs.extend_from_slice(extra_env);
    match run_command(mcp_exe, &[], Some(input.as_bytes()), &envs, 30_000) {
        Ok(out) => McpRun {
            map: parse_mcp_stdout(&out.stdout),
            stdout: out.stdout,
            stderr: out.stderr,
            status: out.status,
            timed_out: out.timed_out,
        },
        Err(err) => McpRun {
            map: BTreeMap::new(),
            stdout: String::new(),
            stderr: err.to_string(),
            status: None,
            timed_out: false,
        },
    }
}

#[derive(Debug, Clone, Default)]
pub struct HookRun {
    pub status: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
}

/// `runHook(channel, payload)` (selftest.mjs:234-242): `lighthouse-tool hook <channel>`.
pub fn run_hook(home: &Path, tool_exe: &Path, channel: &str, payload: &Value) -> HookRun {
    let input = serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_string());
    let home_s = home.to_string_lossy().to_string();
    let envs: Vec<(&str, &str)> = vec![
        ("KIMI_CODE_HOME", home_s.as_str()),
        ("LIGHTHOUSE_NO_CLIPBOARD", "1"),
    ];
    match run_command(
        tool_exe,
        &["hook", channel],
        Some(input.as_bytes()),
        &envs,
        20_000,
    ) {
        Ok(out) => HookRun {
            status: out.status,
            stdout: out.stdout,
            stderr: out.stderr,
            timed_out: out.timed_out,
        },
        Err(err) => HookRun {
            status: None,
            stdout: String::new(),
            stderr: err.to_string(),
            timed_out: false,
        },
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolResult {
    pub is_error: bool,
    pub text: String,
    pub json: Option<Value>,
}

/// `toolResult(resp)` (selftest.mjs:226-232).
pub fn tool_result(resp: Option<&Value>) -> ToolResult {
    let Some(resp) = resp else {
        return ToolResult {
            is_error: true,
            text: "no response".to_string(),
            json: None,
        };
    };
    let text = resp
        .get("result")
        .and_then(|r| r.get("content"))
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("text"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let is_error = resp
        .get("result")
        .and_then(|r| r.get("isError"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let json = serde_json::from_str::<Value>(&text).ok();
    ToolResult {
        is_error,
        text,
        json,
    }
}

pub fn tool_call(id: i64, name: &str, args: Value) -> Value {
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {"name": name, "arguments": args}
    })
}

/// A long-lived MCP subprocess for concurrent / delayed scenarios.
pub struct McpChild {
    child: Option<Child>,
    stdin: Option<std::process::ChildStdin>,
    stdout_thread: Option<thread::JoinHandle<Vec<u8>>>,
    stderr_thread: Option<thread::JoinHandle<Vec<u8>>>,
    pub spawn_error: Option<String>,
}

impl McpChild {
    pub fn spawn(home: &Path, mcp_exe: &Path, extra_env: &[(&str, &str)]) -> Self {
        let home_s = home.to_string_lossy().to_string();
        let mut envs: Vec<(&str, &str)> = vec![
            ("KIMI_CODE_HOME", home_s.as_str()),
            ("LIGHTHOUSE_NO_CLIPBOARD", "1"),
        ];
        envs.extend_from_slice(extra_env);
        let spawned = Command::new(mcp_exe)
            .envs(envs)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        match spawned {
            Ok(mut child) => {
                let stdin = child.stdin.take();
                let mut out = child.stdout.take().expect("stdout");
                let mut err = child.stderr.take().expect("stderr");
                let stdout_thread = thread::spawn(move || {
                    let mut buf = Vec::new();
                    let _ = out.read_to_end(&mut buf);
                    buf
                });
                let stderr_thread = thread::spawn(move || {
                    let mut buf = Vec::new();
                    let _ = err.read_to_end(&mut buf);
                    buf
                });
                Self {
                    child: Some(child),
                    stdin,
                    stdout_thread: Some(stdout_thread),
                    stderr_thread: Some(stderr_thread),
                    spawn_error: None,
                }
            }
            Err(err) => Self {
                child: None,
                stdin: None,
                stdout_thread: None,
                stderr_thread: None,
                spawn_error: Some(err.to_string()),
            },
        }
    }

    pub fn send(&mut self, line: &str) {
        if let Some(stdin) = self.stdin.as_mut() {
            let _ = stdin.write_all(line.as_bytes());
            let _ = stdin.write_all(b"\n");
            let _ = stdin.flush();
        }
    }

    pub fn send_json(&mut self, value: &Value) {
        self.send(&value.to_string());
    }

    pub fn close_stdin(&mut self) {
        self.stdin.take();
    }

    pub fn finish(&mut self, timeout_ms: u64) -> CmdOutput {
        let Some(child) = self.child.as_mut() else {
            return CmdOutput {
                status: None,
                stdout: String::new(),
                stderr: self.spawn_error.clone().unwrap_or_default(),
                timed_out: false,
            };
        };
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let mut status = None;
        let mut timed_out = false;
        loop {
            match child.try_wait() {
                Ok(Some(exit)) => {
                    status = exit.code();
                    break;
                }
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        if let Ok(exit) = child.wait() {
                            status = exit.code();
                        }
                        timed_out = true;
                        break;
                    }
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
        let stdout = self
            .stdout_thread
            .take()
            .and_then(|h| h.join().ok())
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        let stderr = self
            .stderr_thread
            .take()
            .and_then(|h| h.join().ok())
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        CmdOutput {
            status,
            stdout,
            stderr,
            timed_out,
        }
    }

    pub fn finish_mcp(&mut self, timeout_ms: u64) -> McpRun {
        let out = self.finish(timeout_ms);
        McpRun {
            map: parse_mcp_stdout(&out.stdout),
            stdout: out.stdout,
            stderr: out.stderr,
            status: out.status,
            timed_out: out.timed_out,
        }
    }
}

/// Spawn one MCP child, send a single request line, close stdin, and collect the response
/// (`runMcpAsync` / `runAsync`, selftest.mjs:1559-1576, 2036-2049, 2255-2268).
pub fn mcp_call_async(home: &Path, mcp_exe: &Path, _id: i64, request: &Value) -> McpRun {
    let mut child = McpChild::spawn(home, mcp_exe, &[]);
    if let Some(err) = &child.spawn_error {
        return McpRun {
            map: BTreeMap::new(),
            stdout: String::new(),
            stderr: err.clone(),
            status: None,
            timed_out: false,
        };
    }
    child.send_json(request);
    child.close_stdin();
    child.finish_mcp(30_000)
}

/// MCP client that keeps stdin open until the response arrives (like a real MCP client).
/// Needed because the `lighthouse-mcp` binary drains in-flight requests for at most 2 s after
/// stdin EOF; Node's server waits indefinitely, and some selftest requests (API retry delay,
/// cross-handoff race) legitimately take longer than 2 s.
pub struct KeepaliveMcp {
    child: Option<Child>,
    stdin: Option<std::process::ChildStdin>,
    rx: Option<std::sync::mpsc::Receiver<String>>,
    reader: Option<thread::JoinHandle<()>>,
    err_reader: Option<thread::JoinHandle<Vec<u8>>>,
    lines: Vec<String>,
    pub spawn_error: Option<String>,
}

impl KeepaliveMcp {
    pub fn spawn(home: &Path, mcp_exe: &Path, extra_env: &[(&str, &str)]) -> Self {
        let home_s = home.to_string_lossy().to_string();
        let mut envs: Vec<(&str, &str)> = vec![
            ("KIMI_CODE_HOME", home_s.as_str()),
            ("LIGHTHOUSE_NO_CLIPBOARD", "1"),
        ];
        envs.extend_from_slice(extra_env);
        let spawned = Command::new(mcp_exe)
            .envs(envs)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        match spawned {
            Ok(mut child) => {
                let stdin = child.stdin.take();
                let stdout = child.stdout.take().expect("stdout");
                let mut stderr = child.stderr.take().expect("stderr");
                let (tx, rx) = std::sync::mpsc::channel::<String>();
                let reader = thread::spawn(move || {
                    use std::io::BufRead as _;
                    let br = std::io::BufReader::new(stdout);
                    for line in br.lines() {
                        match line {
                            Ok(l) => {
                                if tx.send(l).is_err() {
                                    break;
                                }
                            }
                            Err(_) => break,
                        }
                    }
                });
                let err_reader = thread::spawn(move || {
                    let mut buf = Vec::new();
                    let _ = stderr.read_to_end(&mut buf);
                    buf
                });
                Self {
                    child: Some(child),
                    stdin,
                    rx: Some(rx),
                    reader: Some(reader),
                    err_reader: Some(err_reader),
                    lines: Vec::new(),
                    spawn_error: None,
                }
            }
            Err(err) => Self {
                child: None,
                stdin: None,
                rx: None,
                reader: None,
                err_reader: None,
                lines: Vec::new(),
                spawn_error: Some(err.to_string()),
            },
        }
    }

    pub fn send(&mut self, request: &Value) {
        if let Some(stdin) = self.stdin.as_mut() {
            let _ = stdin.write_all(request.to_string().as_bytes());
            let _ = stdin.write_all(b"\n");
            let _ = stdin.flush();
        }
    }

    pub fn wait_for(&mut self, id: i64, timeout_ms: u64) -> Option<Value> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let target = id.to_string();
        let rx = self.rx.as_ref()?;
        loop {
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            match rx.recv_timeout(deadline - now) {
                Ok(line) => {
                    let parsed = serde_json::from_str::<Value>(&line).ok();
                    let matched = parsed
                        .as_ref()
                        .and_then(|v| v.get("id"))
                        .map(id_key)
                        .map(|k| k == target)
                        .unwrap_or(false);
                    self.lines.push(line);
                    if matched {
                        return parsed;
                    }
                }
                Err(_) => return None,
            }
        }
    }

    pub fn close_and_finish(&mut self, timeout_ms: u64) -> McpRun {
        self.stdin.take();
        if let Some(child) = self.child.as_mut() {
            let deadline = Instant::now() + Duration::from_millis(timeout_ms);
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) => {
                        if Instant::now() >= deadline {
                            let _ = child.kill();
                            let _ = child.wait();
                            break;
                        }
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        if let Some(rx) = self.rx.as_ref() {
            while let Ok(line) = rx.try_recv() {
                self.lines.push(line);
            }
        }
        let stderr = self
            .err_reader
            .take()
            .and_then(|h| h.join().ok())
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_else(|| self.spawn_error.clone().unwrap_or_default());
        let stdout = self.lines.join("\n");
        McpRun {
            map: parse_mcp_stdout(&stdout),
            stdout,
            stderr,
            status: None,
            timed_out: false,
        }
    }
}

/// One request over a keep-alive MCP client; returns the parsed response map.
pub fn mcp_call_keepalive(
    home: &Path,
    mcp_exe: &Path,
    id: i64,
    request: &Value,
    timeout_ms: u64,
) -> McpRun {
    let mut client = KeepaliveMcp::spawn(home, mcp_exe, &[]);
    if let Some(err) = &client.spawn_error {
        return McpRun {
            map: BTreeMap::new(),
            stdout: String::new(),
            stderr: err.clone(),
            status: None,
            timed_out: false,
        };
    }
    client.send(request);
    let _ = client.wait_for(id, timeout_ms);
    client.close_and_finish(5000)
}

pub fn file_exists(path: &Path) -> bool {
    path.exists()
}

pub fn read_text(path: &Path) -> String {
    std::fs::read(path)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}
