use std::io::Write;
use std::path::Path;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use crate::config::load_config;
use crate::error::{Error, Result};
use crate::js::{is_js_integer, js_number};
use crate::log::log;
use crate::paths::{LOCK_STALE_MS, Paths};
use crate::state::{load_state, prune_state, save_state};
use crate::time_util::{file_mtime_ms, now_ms};

const RELEASE_RETRY_BUDGET_MS: u64 = 300;

// Windows `create_new`/`remove_file` 的 os error 5/32/33 属于并发竞争/共享冲突瞬态，不直接外抛。
// acquire 的所有重试与退避睡眠均受 `now_ms() - start > timeout_ms` 上界语义约束。
// release 在 300ms 预算内每 5ms 重试，且每次删除前重新读取锁文件确认 owner 仍是本进程。
// 写锁记录失败先关闭句柄并清理半成品锁文件；陈旧锁删除失败落入统一退避而不紧自旋。
#[cfg(windows)]
fn is_transient_lock_io_error(err: &std::io::Error) -> bool {
    err.kind() == std::io::ErrorKind::AlreadyExists
        || matches!(err.raw_os_error(), Some(5 | 32 | 33))
}

#[cfg(not(windows))]
fn is_transient_lock_io_error(err: &std::io::Error) -> bool {
    err.kind() == std::io::ErrorKind::AlreadyExists
}

#[derive(Serialize)]
struct LockRecord<'a> {
    pid: u32,
    at: i64,
    owner: &'a str,
}

pub fn load_json_file(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn read_lock_pid(path: &Path) -> f64 {
    match load_json_file(path) {
        Some(lock) => match lock.get("pid") {
            Some(pid) => js_number(pid),
            None => 0.0,
        },
        None => 0.0,
    }
}

fn lock_pid_alive(pid: f64) -> bool {
    if !is_js_integer(pid) || pid <= 0.0 || pid > u32::MAX as f64 {
        return false;
    }
    pid_alive_os(pid as u32)
}

#[cfg(windows)]
fn pid_alive_os(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, GetLastError, STILL_ACTIVE,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: plain Win32 handle queries; the handle is closed before returning on every path.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return GetLastError() == ERROR_ACCESS_DENIED;
        }
        let mut code: u32 = 0;
        let ok = GetExitCodeProcess(handle, &mut code);
        CloseHandle(handle);
        ok != 0 && code == STILL_ACTIVE as u32
    }
}

#[cfg(unix)]
fn pid_alive_os(pid: u32) -> bool {
    // SAFETY: kill(pid, 0) performs only an existence/permission check.
    let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
    if rc == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(not(any(windows, unix)))]
fn pid_alive_os(_pid: u32) -> bool {
    false
}

/// `acquireStateLock` (lib.mjs:342-368). Returns the owner token or `None` on timeout.
pub fn acquire_state_lock(paths: &Paths, timeout_ms: i64) -> Result<Option<String>> {
    paths.ensure_dirs()?;
    let start = now_ms();
    let owner = Uuid::new_v4().to_string();
    let mut attempt: u32 = 0;
    loop {
        let open_res = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&paths.lock_file);
        let transient_err = match open_res {
            Ok(mut handle) => {
                let record = LockRecord {
                    pid: std::process::id(),
                    at: now_ms(),
                    owner: &owner,
                };
                let payload =
                    serde_json::to_string(&record).map_err(|err| Error::new(err.to_string()))?;
                let write_res = handle
                    .write_all(payload.as_bytes())
                    .and_then(|()| handle.flush());
                match write_res {
                    Ok(()) => return Ok(Some(owner)),
                    Err(err) => {
                        drop(handle);
                        let _ = std::fs::remove_file(&paths.lock_file);
                        if !is_transient_lock_io_error(&err) {
                            return Err(Error::new(err.to_string()));
                        }
                        err
                    }
                }
            }
            Err(err) => {
                if !is_transient_lock_io_error(&err) {
                    return Err(Error::new(err.to_string()));
                }
                err
            }
        };

        if transient_err.kind() == std::io::ErrorKind::AlreadyExists
            && let Ok(meta) = std::fs::metadata(&paths.lock_file)
            && let Some(mtime) = file_mtime_ms(&meta)
            && now_ms() - mtime > LOCK_STALE_MS
        {
            let pid = read_lock_pid(&paths.lock_file);
            if !lock_pid_alive(pid) && std::fs::remove_file(&paths.lock_file).is_ok() {
                if now_ms() - start > timeout_ms {
                    return Ok(None);
                }
                attempt = attempt.saturating_add(1);
                continue;
            }
        }
        if now_ms() - start > timeout_ms {
            return Ok(None);
        }
        let remain = (timeout_ms - (now_ms() - start)).max(1) as u64;
        let desired = if transient_err.kind() == std::io::ErrorKind::AlreadyExists {
            8 + (attempt as u64 % 13)
        } else {
            (4 + (attempt as u64 * 2).min(16)) % 13 + 2
        };
        let sleep_ms = desired.min(remain).max(1);
        attempt = attempt.saturating_add(1);
        std::thread::sleep(Duration::from_millis(sleep_ms));
    }
}

/// `releaseStateLock` (lib.mjs:370-375): only the owner may delete the lock file.
pub fn release_state_lock(paths: &Paths, owner: &str) {
    let start = std::time::Instant::now();
    loop {
        if let Some(lock) = load_json_file(&paths.lock_file) {
            if lock.get("owner").and_then(Value::as_str) != Some(owner) {
                return;
            }
            match std::fs::remove_file(&paths.lock_file) {
                Ok(()) => return,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
                Err(e) if is_transient_lock_io_error(&e) => {}
                Err(e) => {
                    log(paths, &format!("state lock release remove failed: {e}"));
                    return;
                }
            }
        } else if !paths.lock_file.exists() {
            return;
        }
        if start.elapsed() >= Duration::from_millis(RELEASE_RETRY_BUDGET_MS) {
            log(
                paths,
                "state lock release remove failed after retry (transient os error)",
            );
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdateOptions {
    pub timeout_ms: Option<i64>,
    pub required: bool,
}

struct StateLockGuard<'a> {
    paths: &'a Paths,
    owner: String,
}

impl Drop for StateLockGuard<'_> {
    fn drop(&mut self) {
        release_state_lock(self.paths, &self.owner);
    }
}

/// `updateState` (lib.mjs:379-397): lock → load → prune → mutate → prune → save → release.
/// Lock release is guarded by RAII so panics unwinding out of `mutator` never strand `state.lock`.
/// Returns `Ok(None)` when a non-required caller hits a lock timeout (fail-open).
pub fn update_state<T, F>(paths: &Paths, opts: &UpdateOptions, mutator: F) -> Result<Option<T>>
where
    F: FnOnce(&mut crate::state::State) -> T,
{
    let cfg = load_config(paths)?;
    let timeout = opts.timeout_ms.unwrap_or(cfg.state_lock_timeout_ms as i64);
    let Some(owner) = acquire_state_lock(paths, timeout)? else {
        if opts.required {
            return Err(Error::new(
                "状态文件锁超时：另一个灯塔进程长时间占用 state.lock",
            ));
        }
        log(paths, "state lock timeout; skip update");
        return Ok(None);
    };
    let _guard = StateLockGuard { paths, owner };
    let mut state = load_state(paths)?;
    prune_state(&mut state, now_ms());
    let result = mutator(&mut state);
    prune_state(&mut state, now_ms());
    save_state(paths, &state)?;
    Ok(Some(result))
}

/// Like [`update_state`], but the mutator may fail: an `Err` aborts before `save_state`, so
/// the on-disk state is left untouched (the lock is still released, including on panic unwind).
pub fn update_state_try<T, F>(paths: &Paths, opts: &UpdateOptions, mutator: F) -> Result<Option<T>>
where
    F: FnOnce(&mut crate::state::State) -> Result<T>,
{
    let cfg = load_config(paths)?;
    let timeout = opts.timeout_ms.unwrap_or(cfg.state_lock_timeout_ms as i64);
    let Some(owner) = acquire_state_lock(paths, timeout)? else {
        if opts.required {
            return Err(Error::new(
                "状态文件锁超时：另一个灯塔进程长时间占用 state.lock",
            ));
        }
        log(paths, "state lock timeout; skip update");
        return Ok(None);
    };
    let _guard = StateLockGuard { paths, owner };
    let mut state = load_state(paths)?;
    prune_state(&mut state, now_ms());
    let result = mutator(&mut state)?;
    prune_state(&mut state, now_ms());
    save_state(paths, &state)?;
    Ok(Some(result))
}
