use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;

use crate::error::{Error, Result};
use crate::paths::Paths;
use crate::time_util::{file_mtime_ms, now_ms};

use std::sync::atomic::{AtomicU64, Ordering};

pub const TMP_STALE_MS: i64 = 3_600_000;
pub const RENAME_MAX_RETRIES: usize = 6;
pub const RENAME_BACKOFF_STEP_MS: u64 = 15;

const RENAME_TOTAL_BUDGET_MS: u64 = 1_500;
const BAK_RENAME_BUDGET_MS: u64 = 200;
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub fn with_suffix(file: &Path, suffix: &str) -> PathBuf {
    let mut os: OsString = file.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

/// `saveJsonAtomic` (lib.mjs:214-237) plus `sync_all()` before rename (registered difference).
pub fn save_json_atomic<T: Serialize>(paths: &Paths, file: &Path, value: &T) -> Result<()> {
    save_json_atomic_with_now(paths, file, value, now_ms())
}

pub fn save_json_atomic_with_now<T: Serialize>(
    paths: &Paths,
    file: &Path,
    value: &T,
    now: i64,
) -> Result<()> {
    paths.ensure_dirs()?;
    let dir = match file.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let basename = file
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let tmp_prefix = format!("{basename}.tmp-");

    // Remove failed tmp leftovers older than 1h; fresh tmp files are kept.
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.starts_with(&tmp_prefix) {
                continue;
            }
            if let Ok(meta) = entry.metadata()
                && let Some(mtime) = file_mtime_ms(&meta)
                && now - mtime > TMP_STALE_MS
            {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    // Snapshot previous bytes before main rename so no source handle stays open across renames.
    let prev_bytes: Option<Vec<u8>> = std::fs::read(file).ok();

    let tmp = with_suffix(
        file,
        &format!(
            ".tmp-{}-{}-{}",
            std::process::id(),
            now,
            TMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ),
    );
    let json = serde_json::to_string_pretty(value).map_err(|err| Error::new(err.to_string()))?;
    let write_res = (|| -> std::io::Result<()> {
        let mut handle = std::fs::File::create(&tmp)?;
        handle.write_all(json.as_bytes())?;
        handle.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(Error::new(err.to_string()));
    }

    if let Err(err) = rename_with_budget(&tmp, file, RENAME_TOTAL_BUDGET_MS) {
        let _ = std::fs::remove_file(&tmp);
        return Err(Error::new(err.to_string()));
    }

    if let Some(prev) = prev_bytes {
        let btmp = with_suffix(
            file,
            &format!(
                ".tmp-bak-{}-{}-{}",
                std::process::id(),
                now,
                TMP_SEQ.fetch_add(1, Ordering::Relaxed)
            ),
        );
        let bw = (|| -> std::io::Result<()> {
            let mut bh = std::fs::File::create(&btmp)?;
            bh.write_all(&prev)?;
            Ok(())
        })();
        let bok = bw
            .and_then(|()| {
                rename_with_budget(&btmp, &with_suffix(file, ".bak"), BAK_RENAME_BUDGET_MS)
            })
            .is_ok();
        if !bok {
            let _ = std::fs::remove_file(&btmp);
        }
    }
    Ok(())
}

fn rename_with_budget(tmp: &Path, dst: &Path, budget_ms: u64) -> std::io::Result<()> {
    let mut attempt = 0usize;
    let start = std::time::Instant::now();
    loop {
        match std::fs::rename(tmp, dst) {
            Ok(()) => return Ok(()),
            Err(err) => {
                if attempt >= RENAME_MAX_RETRIES
                    && start.elapsed() >= Duration::from_millis(budget_ms)
                {
                    return Err(err);
                }
                let step_ms = if attempt < RENAME_MAX_RETRIES {
                    RENAME_BACKOFF_STEP_MS * (attempt as u64 + 1)
                } else {
                    (RENAME_BACKOFF_STEP_MS * (attempt as u64 + 1)).min(60)
                };
                let remain_ms = Duration::from_millis(budget_ms)
                    .saturating_sub(start.elapsed())
                    .as_millis() as u64;
                let sleep_ms = step_ms.min(remain_ms).max(1);
                std::thread::sleep(Duration::from_millis(sleep_ms));
                attempt += 1;
            }
        }
    }
}
