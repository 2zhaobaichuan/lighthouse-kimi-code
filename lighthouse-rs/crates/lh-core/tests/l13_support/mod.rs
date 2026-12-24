#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use lh_core::time_util::file_mtime_ms;
use lh_core::trace::{TRACE_NOT_FOUND_NOTE, TRACE_WIRE_STATUS_NOTE};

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
            std::env::temp_dir().join(format!("lh-l13-{tag}-{}-{stamp}-{n}", std::process::id()));
        std::fs::create_dir_all(&path).expect("create l13 temp dir");
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn paths(&self) -> lh_core::Paths {
        lh_core::Paths::new(self.path())
    }

    pub fn str_path(&self, rel: &str) -> String {
        self.path.join(rel).to_string_lossy().to_string()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

pub fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0xf) as usize] as char);
    }
    s
}

pub fn sha256_bytes_hex(bytes: &[u8]) -> String {
    hex_lower(&Sha256::digest(bytes))
}

pub fn stream_sha256_hex(path: &Path) -> String {
    let f = File::open(path).expect("open for sha256");
    let mut reader = std::io::BufReader::with_capacity(64 * 1024, f);
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf).expect("read for sha256");
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    hex_lower(&hasher.finalize())
}

pub fn write_text(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent dir");
    }
    std::fs::write(path, text.as_bytes()).expect("write text file");
}

pub fn write_bytes(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent dir");
    }
    std::fs::write(path, bytes).expect("write bytes file");
}

pub fn write_json(path: &Path, v: &Value) {
    write_text(
        path,
        &serde_json::to_string_pretty(v).expect("serialize json fixture"),
    );
}

pub fn make_state_with_goals(paths: &lh_core::Paths, goals: Value) {
    std::fs::create_dir_all(&paths.state_dir).expect("create state dir in fixture");
    write_json(
        &paths.state_file,
        &json!({
            "version": 4,
            "current": null,
            "sessions": {},
            "goals": goals,
            "handoffs": []
        }),
    );
}

pub fn session_dir(paths: &lh_core::Paths, session_id: &str) -> PathBuf {
    paths.sessions_dir().join("wd_l13").join(session_id)
}

pub fn write_session_wire(
    paths: &lh_core::Paths,
    session_id: &str,
    agent_id: &str,
    content: &str,
) -> PathBuf {
    let d = session_dir(paths, session_id);
    let p = d.join("agents").join(agent_id).join("wire.jsonl");
    write_text(&p, content);
    write_json(
        &d.join("state.json"),
        &json!({"id": session_id, "cwd": "", "createdAt": 1, "updatedAt": 1}),
    );
    p
}

pub fn pretty_len(v: &Value) -> usize {
    serde_json::to_string_pretty(v)
        .expect("pretty serialize")
        .chars()
        .count()
}

pub fn keys_set(v: &Value) -> Vec<String> {
    let mut keys: Vec<String> = v
        .as_object()
        .expect("value is object")
        .keys()
        .cloned()
        .collect();
    keys.sort();
    keys
}

pub fn assert_same_keys(a: &Value, b: &Value) {
    assert_eq!(keys_set(a), keys_set(b), "top-level key sets differ");
}

pub fn assert_envelope(v: &Value, tool: &str, cover: &str) {
    assert!(v.is_object(), "response must be JSON object");
    assert_eq!(v["tool"], json!(tool));
    assert!(v["ok"].is_boolean(), "ok must be bool: {v}");
    assert!(v["found"].is_boolean(), "found must be bool: {v}");
    assert_eq!(v["covers"], json!([cover]));
    assert_eq!(
        v["suggested_order"],
        json!(["archive", "relay", "wire", "artifacts"])
    );
    assert_eq!(
        v["suggested_order_labels"],
        json!(["档案", "交接/接力", "轨迹", "产物"])
    );
    assert!(v["truncated"].is_boolean(), "truncated must be bool");
    assert!(
        v["next_cursor"].is_null() || v["next_cursor"].is_string(),
        "next_cursor must be string|null"
    );
    assert_eq!(
        v["truncated"].as_bool().unwrap(),
        v["next_cursor"].is_string(),
        "truncated must equal (next_cursor != null): {v}"
    );
    assert!(v["evidence"].is_array(), "evidence must be array");
    assert!(v["rejected_reason"].is_null() || v["rejected_reason"].is_string());
    let applied = v["applied_max_chars"]
        .as_u64()
        .expect("applied_max_chars integer");
    assert!((1..=20000).contains(&applied), "applied range {applied}");
    assert!(v["max_chars_clamped"].is_boolean());

    let ok = v["ok"].as_bool().unwrap();
    let found = v["found"].as_bool().unwrap();
    let compact = serde_json::to_string(v).unwrap();
    if ok {
        assert!(
            v["rejected_reason"].is_null(),
            "ok:true rejected_reason null"
        );
        assert!(
            pretty_len(v) <= 20000,
            "pretty <= 20000 hard total cap: {}",
            pretty_len(v)
        );
        let ap = applied as usize;
        match tool {
            "trace_archive" => {
                let secs = v["sections"].as_array().expect("sections array");
                let sum: usize = secs
                    .iter()
                    .map(|s| {
                        s["text"]
                            .as_str()
                            .expect("section text str")
                            .chars()
                            .count()
                    })
                    .sum();
                assert!(sum <= ap, "archive sum(text) {sum} <= applied {ap}");
                if v["next_cursor"].is_string() {
                    assert!(!secs.is_empty(), "no empty sections page with cursor");
                }
            }
            "trace_relay" => {
                let items = v["items"].as_array().expect("items array");
                let sum: usize = items
                    .iter()
                    .map(|it| it["excerpt"].as_str().expect("excerpt str").chars().count())
                    .sum();
                assert!(sum <= ap, "relay sum(excerpt) {sum} <= applied {ap}");
                for it in items {
                    assert!(
                        it["path"].as_str().is_some_and(|p| !p.is_empty()),
                        "relay item full non-empty path"
                    );
                }
                if v["next_cursor"].is_string() {
                    assert!(!items.is_empty(), "no empty items page with cursor");
                }
            }
            "trace_wire" => {
                let items = v["items"].as_array().expect("items array");
                let sum: usize = items
                    .iter()
                    .map(|it| it["snippet"].as_str().expect("snippet str").chars().count())
                    .sum();
                assert!(sum <= ap, "wire sum(snippet) {sum} <= applied {ap}");
                if v["next_cursor"].is_string() && items.is_empty() {
                    assert_eq!(
                        v["scan_budget_reached"],
                        json!(true),
                        "wire empty page with cursor only allowed on scan budget"
                    );
                }
            }
            "trace_artifacts" => {
                let items = v["items"].as_array().expect("items array");
                for it in items {
                    assert_eq!(it.as_object().unwrap().len(), 10, "10 item keys");
                    assert!(
                        it.get("path_truncated").is_none(),
                        "path_truncated key removed"
                    );
                    assert!(
                        it["path"].as_str().is_some_and(|p| !p.is_empty()),
                        "artifact item full non-empty path"
                    );
                }
                if !items.is_empty() {
                    let first_chars = items[0]["path"].as_str().unwrap().chars().count();
                    let sum: usize = items
                        .iter()
                        .map(|it| it["path"].as_str().unwrap().chars().count())
                        .sum();
                    assert!(
                        sum <= ap.max(first_chars),
                        "artifacts sum(path) {sum} <= max(applied {ap}, first {first_chars})"
                    );
                    if v["next_cursor"].is_string() {
                        assert!(!items.is_empty(), "non-empty items when cursor");
                    }
                }
            }
            _ => {}
        }
        if tool == "trace_wire" {
            assert_eq!(v["note"], json!(TRACE_WIRE_STATUS_NOTE));
        } else if found {
            assert_eq!(v["note"], Value::Null);
        } else {
            assert_eq!(v["note"], json!(TRACE_NOT_FOUND_NOTE));
        }
    } else {
        assert!(!found, "ok:false found false");
        assert!(!v["truncated"].as_bool().unwrap());
        assert!(v["next_cursor"].is_null());
        assert_eq!(v["note"], Value::Null);
        assert!(v["rejected_reason"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(pretty_len(v) <= 2000, "ok:false pretty <= 2000");
    }
    if !found {
        assert!(
            !compact.contains("不存在"),
            "found:false JSON must not contain forbidden phrase: {compact}"
        );
    }
}

pub fn call_dispatch(paths: &lh_core::Paths, tool: &str, args: &Value) -> Value {
    let name_val = json!(tool);
    let v = lh_core::tools::dispatch_tool(paths, Some(&name_val), args)
        .expect("trace dispatch returns Ok(Value)");
    let cover = match tool {
        "trace_archive" => "archive",
        "trace_relay" => "relay",
        "trace_wire" => "wire",
        "trace_artifacts" => "artifacts",
        other => panic!("unexpected trace tool {other}"),
    };
    assert_envelope(&v, tool, cover);
    v
}

pub fn assert_cursor_rejected(v: &Value, list_key: &str) {
    assert_eq!(v["ok"], json!(false), "cursor rejection ok:false: {v}");
    assert_eq!(v["found"], json!(false));
    assert_eq!(
        v[list_key],
        json!([]),
        "no partial list data on cursor reject"
    );
    assert_eq!(v["truncated"], json!(false));
    assert_eq!(v["next_cursor"], Value::Null);
    assert_eq!(v["evidence"], json!([]));
    assert_eq!(v["note"], Value::Null);
    let reason = v["rejected_reason"].as_str().expect("reason string");
    assert!(reason.contains("cursor"), "reason has cursor: {reason}");
    assert!(
        reason.contains("无效") || reason.contains("失效"),
        "reason has 无效/失效: {reason}"
    );
    assert!(pretty_len(v) <= 20000);
    assert_no_nonempty_content_strings(v);
}

fn assert_no_nonempty_content_strings(v: &Value) {
    match v {
        Value::Object(map) => {
            for (k, val) in map {
                if matches!(k.as_str(), "text" | "snippet" | "excerpt")
                    && let Some(s) = val.as_str()
                {
                    assert!(s.is_empty(), "cursor reject leaked content in {k}");
                }
                assert_no_nonempty_content_strings(val);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                assert_no_nonempty_content_strings(item);
            }
        }
        _ => {}
    }
}

pub fn assert_no_partial_data_anywhere(v: &Value) {
    assert_no_nonempty_content_strings(v);
}

pub fn snapshot_tree(root: &Path) -> BTreeMap<String, (String, u64, i64)> {
    snapshot_tree_excluding(root, &[])
}

pub fn snapshot_tree_excluding(
    root: &Path,
    exclude_rel: &[&str],
) -> BTreeMap<String, (String, u64, i64)> {
    let mut out = BTreeMap::new();
    if !root.exists() {
        return out;
    }
    walk_tree(root, root, exclude_rel, &mut out);
    out
}

fn walk_tree(
    base: &Path,
    dir: &Path,
    exclude_rel: &[&str],
    out: &mut BTreeMap<String, (String, u64, i64)>,
) {
    let entries = std::fs::read_dir(dir).expect("read_dir for snapshot");
    for entry in entries {
        let entry = entry.expect("dir entry");
        let p = entry.path();
        let rel = p
            .strip_prefix(base)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if exclude_rel.iter().any(|ex| *ex == rel) {
            continue;
        }
        let ft = entry.file_type().expect("file type");
        if ft.is_dir() {
            out.insert(rel, ("<DIR>".to_string(), 0, 0));
            walk_tree(base, &p, exclude_rel, out);
        } else if ft.is_file() {
            let meta = entry.metadata().expect("metadata");
            let mtime = file_mtime_ms(&meta).unwrap_or(0);
            let sha = stream_sha256_hex(&p);
            out.insert(rel, (sha, meta.len(), mtime));
        }
    }
}

pub const WRITE_FORBIDDEN_PATTERNS: &[&str] = &[
    "fs::write",
    "create_dir",
    "File::create",
    "OpenOptions",
    "remove_file",
    "remove_dir",
    "fs::rename",
    "set_modified",
    "set_permissions",
    ".ensure_dirs(",
    "load_state",
    "load_config(",
    "update_state",
    "save_state",
    "read_state_readonly",
    "tool_get_relay_context",
    "log::log",
    "crate::log",
    "::log(",
    "fs::read(",
    "read_to_string",
    "fs::read_to_string",
];

pub const PURITY_FORBIDDEN_PATTERNS: &[&str] = &[
    "Regex",
    "RegexBuilder",
    "regex::",
    "is_match(",
    "score(",
    "classify(",
    "intent_of(",
    "不存在",
    ".contains(\"不要",
    ".contains(\"别",
];

pub fn find_forbidden_patterns(src: &str, patterns: &[&str]) -> Vec<String> {
    patterns
        .iter()
        .filter(|p| src.contains(**p))
        .map(|s| (*s).to_string())
        .collect()
}

pub fn collect_rs_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).expect("read_dir rs files") {
            let p = entry.expect("entry").path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|e| e == "rs") {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

pub fn scan_trace_src_for_patterns(patterns: &[&str]) -> Vec<(String, Vec<String>)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/trace");
    let files = collect_rs_files(&root);
    assert!(
        files.len() >= 7,
        "expected >=7 trace rs files, got {}",
        files.len()
    );
    let mut hits = Vec::new();
    for f in files {
        let text = std::fs::read(&f).expect("read trace source for static scan");
        let text = String::from_utf8(text).expect("utf8 trace source");
        assert!(!text.trim().is_empty());
        let found = find_forbidden_patterns(&text, patterns);
        if !found.is_empty() {
            hits.push((f.to_string_lossy().to_string(), found));
        }
    }
    hits
}

pub fn assert_found_false_clean_strict(v: &Value) {
    assert_eq!(v["found"], Value::Bool(false), "found must be strict false");
    let s = serde_json::to_string(v).unwrap();
    assert!(!s.contains("不存在"), "contains forbidden phrase: {s}");
    assert!(!s.contains("已被删除"), "contains deleted assertion: {s}");
    assert!(
        !s.contains("从未存在"),
        "contains never-existed assertion: {s}"
    );
}

pub fn parse_json_line_file(path: &Path) -> Vec<Value> {
    let text = std::fs::read_to_string(path).unwrap();
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}
