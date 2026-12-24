//! Session discovery: `findSessionDir` (process cache + invalidation), `resolveSessionCwd`,
//! `findWireFile` (lib.mjs:505-550).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock};

use serde_json::Value;

use crate::js::js_trim;
use crate::paths::{Paths, join_node_path};

type CacheKey = (String, String);

static SESSION_DIR_CACHE: OnceLock<Mutex<HashMap<CacheKey, PathBuf>>> = OnceLock::new();

fn session_cache() -> &'static Mutex<HashMap<CacheKey, PathBuf>> {
    SESSION_DIR_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock_cache() -> MutexGuard<'static, HashMap<CacheKey, PathBuf>> {
    session_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Test helper: drop every cached session directory.
pub fn clear_session_dir_cache() {
    lock_cache().clear();
}

/// `findSessionDir` (lib.mjs:507-527): `<SESSIONS_DIR>/<ws>/<sessionId>` directory lookup,
/// cached per (sessions root, session_id); a missing/non-directory cache entry is re-discovered.
pub fn find_session_dir(paths: &Paths, session_id: &str) -> Option<PathBuf> {
    if session_id.is_empty() {
        return None;
    }
    let sessions_dir = paths.sessions_dir();
    let key = (
        sessions_dir.to_string_lossy().to_string(),
        session_id.to_string(),
    );
    let cached = lock_cache().get(&key).cloned();
    if let Some(dir) = cached {
        if std::fs::metadata(&dir)
            .map(|meta| meta.is_dir())
            .unwrap_or(false)
        {
            return Some(dir);
        }
        lock_cache().remove(&key);
    }
    let entries = std::fs::read_dir(&sessions_dir).ok()?;
    let entries: Vec<_> = entries.flatten().collect();
    for entry in entries {
        let is_dir = entry
            .file_type()
            .map(|file_type| file_type.is_dir())
            .unwrap_or(false);
        if !is_dir {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let candidate = join_node_path(&sessions_dir, &[name.as_ref(), session_id]);
        if std::fs::metadata(&candidate)
            .map(|meta| meta.is_dir())
            .unwrap_or(false)
        {
            lock_cache().insert(key, candidate.clone());
            return Some(candidate);
        }
    }
    None
}

/// `resolveSessionCwd` (lib.mjs:531-537): only trusts `<session dir>/state.json` `cwd`.
pub fn resolve_session_cwd(paths: &Paths, session_id: &str) -> Option<String> {
    let dir = find_session_dir(paths, session_id)?;
    let state_path = join_node_path(&dir, &["state.json"]);
    let bytes = std::fs::read(&state_path).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let parsed: Value = serde_json::from_str(&text).ok()?;
    let cwd = parsed.get("cwd")?.as_str()?;
    let trimmed = js_trim(cwd);
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// `findWireFile` (lib.mjs:539-550): prefers `agents/main/wire.jsonl`, then `wire.jsonl`.
pub fn find_wire_file(paths: &Paths, session_id: &str) -> Option<PathBuf> {
    let dir = find_session_dir(paths, session_id)?;
    let candidates = [
        join_node_path(&dir, &["agents", "main", "wire.jsonl"]),
        join_node_path(&dir, &["wire.jsonl"]),
    ];
    candidates.into_iter().find(|candidate| {
        std::fs::metadata(candidate)
            .map(|meta| meta.is_file())
            .unwrap_or(false)
    })
}
