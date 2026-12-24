#![allow(dead_code)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lh_core::paths::{Paths, join_node_path};
use lh_core::{Config, MeasureResult, measure_session};
use serde_json::{Value, json};

pub const T1: i64 = 1_700_000_000_000;
pub const T2: i64 = 1_700_000_005_000;
pub const T3: i64 = 1_700_000_010_000;

pub const CONFIG_TOML: &str = "default_model = \"test/model\"\n\n[models.\"test/model\"]\nmodel = \"test/model\"\nmax_context_size = 100_000\n";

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
            std::env::temp_dir().join(format!("lh-l02-{tag}-{}-{stamp}-{n}", std::process::id()));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

pub fn paths_with_models_config(tmp: &TempDir) -> Paths {
    let paths = Paths::new(tmp.path());
    std::fs::write(paths.config_toml(), CONFIG_TOML).expect("write config.toml");
    paths
}

pub fn session_dir(paths: &Paths, ws: &str, session_id: &str) -> PathBuf {
    join_node_path(&paths.sessions_dir(), &[ws, session_id])
}

pub fn main_wire_path(paths: &Paths, ws: &str, session_id: &str) -> PathBuf {
    join_node_path(
        &session_dir(paths, ws, session_id),
        &["agents", "main", "wire.jsonl"],
    )
}

pub fn create_session_bytes(
    paths: &Paths,
    ws: &str,
    session_id: &str,
    cwd: &str,
    wire: &[u8],
) -> PathBuf {
    let dir = session_dir(paths, ws, session_id);
    let main = join_node_path(&dir, &["agents", "main"]);
    std::fs::create_dir_all(&main).expect("mkdir wire dir");
    let wire_path = join_node_path(&main, &["wire.jsonl"]);
    std::fs::write(&wire_path, wire).expect("write wire");
    std::fs::write(
        join_node_path(&dir, &["state.json"]),
        json!({"id": session_id, "cwd": cwd, "createdAt": T1, "updatedAt": T1}).to_string(),
    )
    .expect("write state");
    wire_path
}

pub fn create_session(paths: &Paths, ws: &str, session_id: &str, wire: &str) -> PathBuf {
    create_session_bytes(paths, ws, session_id, "/proj", wire.as_bytes())
}

pub fn json_line(value: Value) -> String {
    let mut s = value.to_string();
    s.push('\n');
    s
}

pub fn measured_line(tokens: Value, time: i64) -> String {
    json_line(json!({"type":"token_counting.measured","tokens":tokens,"time":time}))
}

pub fn measured_agent_line(agent: &str, tokens: Value, time: i64) -> String {
    json_line(json!({"type":"token_counting.measured","agentId":agent,"tokens":tokens,"time":time}))
}

pub fn turn_recorded_line(tokens: Value, time: i64) -> String {
    json_line(
        json!({"type":"token_counting.turn_recorded","agentId":"main","turnId":1,"tokens":tokens,"time":time}),
    )
}

pub fn usage_line(
    model: &str,
    input_other: Value,
    output: Value,
    cache_read: Value,
    cache_creation: Value,
    time: i64,
) -> String {
    json_line(json!({
        "type":"usage.record",
        "agentId":"main",
        "model":model,
        "usage":{
            "inputOther":input_other,
            "output":output,
            "inputCacheRead":cache_read,
            "inputCacheCreation":cache_creation
        },
        "time":time
    }))
}

pub fn llm_request_line(alias: &str) -> String {
    json_line(json!({"type":"llm.request","modelAlias":alias}))
}

pub fn tool_result_line(repeat_char: char, count: usize) -> String {
    let mut s = String::with_capacity(count + 64);
    s.push_str("{\"type\":\"tool.result\",\"text\":\"");
    s.extend(std::iter::repeat_n(repeat_char, count));
    s.push_str("\"}\n");
    s
}

pub fn tool_result_line_of_len(total: usize, repeat_char: char) -> String {
    let prefix = "{\"type\":\"tool.result\",\"text\":\"";
    let suffix = "\"}\n";
    let pad = total - prefix.len() - suffix.len();
    let mut s = String::with_capacity(total);
    s.push_str(prefix);
    s.extend(std::iter::repeat_n(repeat_char, pad));
    s.push_str(suffix);
    s
}

pub fn append_str(path: &Path, text: &str) {
    append_bytes(path, text.as_bytes());
}

pub fn append_bytes(path: &Path, bytes: &[u8]) {
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .open(path)
        .expect("open append");
    f.write_all(bytes).expect("append");
}

pub fn measure_no_cache(paths: &Paths, sid: &str, now_ms: i64) -> Option<MeasureResult> {
    measure_session(paths, sid, &Config::default(), None, now_ms)
}

pub fn measure_with_cache(
    paths: &Paths,
    sid: &str,
    cache: &Value,
    now_ms: i64,
) -> Option<MeasureResult> {
    measure_session(paths, sid, &Config::default(), Some(cache), now_ms)
}

pub fn cache_of(r: &MeasureResult) -> Value {
    r.cache.to_value()
}
