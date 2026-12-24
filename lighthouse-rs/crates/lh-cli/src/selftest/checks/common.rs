//! Shared helpers for the 18 check modules.

#![allow(dead_code)]

use std::path::Path;
use std::time::{Duration, SystemTime};

use lh_core::{Config, Paths, State, UpdateOptions, load_config, normalize_root, update_state};
use serde_json::{Map, Value};

use crate::selftest::fixture::{mk_session_direct, write_json_direct, write_text_direct};

pub fn load_cfg(paths: &Paths) -> Config {
    load_config(paths).unwrap_or_default()
}

pub fn write_text(path: &Path, text: &str) {
    let _ = write_text_direct(path, text);
}

pub fn write_json(path: &Path, value: &Value, pretty: bool) {
    if pretty {
        let _ = write_json_direct(path, value);
    } else {
        let text = serde_json::to_string(value).unwrap_or_else(|_| "null".to_string());
        let _ = write_text_direct(path, &text);
    }
}

pub fn read_text(path: &Path) -> String {
    std::fs::read(path)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

pub fn exists(path: &Path) -> bool {
    path.exists()
}

pub fn update_locked<F: FnOnce(&mut State)>(paths: &Paths, f: F) {
    let _ = update_state(
        paths,
        &UpdateOptions {
            timeout_ms: Some(3000),
            required: true,
        },
        f,
    );
}

pub fn set_mtime_secs_ago(path: &Path, secs: u64) {
    if let Ok(file) = std::fs::OpenOptions::new().write(true).open(path) {
        let when = SystemTime::now()
            .checked_sub(Duration::from_secs(secs))
            .unwrap_or(SystemTime::now());
        let _ = file.set_modified(when);
    }
}

pub fn set_mtime_ms_ago(path: &Path, ms: i64) {
    if let Ok(file) = std::fs::OpenOptions::new().write(true).open(path) {
        let when = SystemTime::now()
            .checked_sub(Duration::from_millis(ms.max(0) as u64))
            .unwrap_or(SystemTime::now());
        let _ = file.set_modified(when);
    }
}

pub fn archive_in(project: &str) -> String {
    lh_core::join_node_path(Path::new(project), &[lh_core::ARCHIVE_FILENAME])
        .to_string_lossy()
        .to_string()
}

pub fn handoff_in(project: &str) -> String {
    lh_core::join_node_path(Path::new(project), &[lh_core::HANDOFF_FILENAME])
        .to_string_lossy()
        .to_string()
}

pub fn same_path(a: &str, b: &str) -> bool {
    normalize_root(a) == normalize_root(b)
}

pub fn s(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

pub fn n(v: &Value, key: &str) -> Option<f64> {
    v.get(key).and_then(Value::as_f64)
}

pub fn b(v: &Value, key: &str) -> Option<bool> {
    v.get(key).and_then(Value::as_bool)
}

pub fn obj(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

pub fn mk_session(home: &Path, id: &str, cwd: &str, tokens: i64) -> std::path::PathBuf {
    mk_session_direct(home, id, cwd, Some(tokens))
}

/// `JSON.stringify`-ish number formatting for detail strings: integral floats print as integers.
pub fn num_str(v: f64) -> String {
    lh_core::js::format_js_number(v)
}

pub fn opt_num_str(v: Option<f64>) -> String {
    v.map(num_str).unwrap_or_else(|| "null".to_string())
}

pub fn truncate_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}
