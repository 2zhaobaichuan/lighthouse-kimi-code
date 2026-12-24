use std::io::Write;
use std::path::{Path, PathBuf};

use crate::atomic::with_suffix;
use crate::config::{Config, load_config};
use crate::paths::Paths;
use crate::time_util::{iso8601_utc_ms, now_ms};

fn numbered(log_file: &Path, index: u64) -> PathBuf {
    with_suffix(log_file, &format!(".{index}"))
}

/// `rotateLogIfNeeded` (lib.mjs:181-192).
pub fn rotate_log_if_needed(paths: &Paths, cfg: &Config) {
    let Ok(meta) = std::fs::metadata(&paths.log_file) else {
        return;
    };
    if meta.len() < cfg.log_max_bytes {
        return;
    }
    let keep = cfg.log_keep.clamp(1, 20);
    let mut i = keep;
    while i >= 2 {
        let from = numbered(&paths.log_file, i - 1);
        let to = numbered(&paths.log_file, i);
        if from.exists() {
            let _ = std::fs::rename(&from, &to);
        }
        i -= 1;
    }
    let _ = std::fs::rename(&paths.log_file, numbered(&paths.log_file, 1));
}

pub fn format_log_line(epoch_ms: i64, msg: &str) -> String {
    format!("[{}] {}\n", iso8601_utc_ms(epoch_ms), msg)
}

/// `log` (lib.mjs:194-199): never panics, append failures are swallowed.
pub fn log(paths: &Paths, msg: &str) {
    let _ = paths.ensure_dirs();
    if let Ok(cfg) = load_config(paths) {
        rotate_log_if_needed(paths, &cfg);
    }
    let line = format_log_line(now_ms(), msg);
    if let Ok(mut handle) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&paths.log_file)
    {
        let _ = handle.write_all(line.as_bytes());
    }
}
