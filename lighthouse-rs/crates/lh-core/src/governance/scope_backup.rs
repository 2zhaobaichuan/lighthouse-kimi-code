//! VCS status probing and directory backup / verification / tmp cleanup / retention for
//! `declare_write_scope` reversibility computation (split out of `governance/scope.rs`, logic unchanged).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::config::{Autonomy, Config, VcsRequirement};
use crate::log::log;
use crate::paths::Paths;
use crate::state_v4::sha256_hex;

fn git_clean(kimi_paths: &Paths, project_root: &Path) -> bool {
    let inside = Command::new("git")
        .arg("-C")
        .arg(project_root)
        .arg("rev-parse")
        .arg("--is-inside-work-tree")
        .env("KIMI_CODE_HOME", &kimi_paths.home)
        .env("LIGHTHOUSE_NO_CLIPBOARD", "1")
        .stdin(Stdio::null())
        .output();
    let Ok(inside) = inside else {
        return false;
    };
    if !inside.status.success() {
        return false;
    }
    if String::from_utf8_lossy(&inside.stdout).trim() != "true" {
        return false;
    }
    let status = Command::new("git")
        .arg("-C")
        .arg(project_root)
        .arg("status")
        .arg("--porcelain")
        .env("KIMI_CODE_HOME", &kimi_paths.home)
        .env("LIGHTHOUSE_NO_CLIPBOARD", "1")
        .stdin(Stdio::null())
        .output();
    let Ok(status) = status else {
        return false;
    };
    status.status.success() && String::from_utf8_lossy(&status.stdout).trim().is_empty()
}

fn format_backup_ts(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000);
    let odt =
        time::OffsetDateTime::from_unix_timestamp(secs).unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}-{:03}",
        odt.year(),
        u8::from(odt.month()),
        odt.day(),
        odt.hour(),
        odt.minute(),
        odt.second(),
        millis
    )
}

fn is_ts_dir_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.len() != 19 {
        return false;
    }
    let dashes = [8usize, 15usize];
    for (idx, b) in bytes.iter().enumerate() {
        if dashes.contains(&idx) {
            if *b != b'-' {
                return false;
            }
        } else if !b.is_ascii_digit() {
            return false;
        }
    }
    true
}

fn path_has_segment(rel: &str, segment: &str) -> bool {
    rel.split('/').any(|s| s == segment)
}

fn is_backup_excluded(rel: &str, autonomy: &Autonomy) -> bool {
    if lh_intent::check_backup_dir_forbidden(rel) {
        return true;
    }
    if path_has_segment(rel, "node_modules") || path_has_segment(rel, ".git") {
        return true;
    }
    for pattern in &autonomy.backup_exclude {
        if pattern.is_empty() {
            continue;
        }
        if rel.starts_with(pattern.as_str()) || path_has_segment(rel, pattern) {
            return true;
        }
    }
    false
}

fn rel_slash(path: &Path, root: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    let parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    Some(parts.join("/"))
}

fn walk_files(current: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(current) else {
        return;
    };
    let mut list: Vec<_> = entries.flatten().collect();
    list.sort_by_key(|e| e.file_name());
    for entry in list {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            walk_files(&entry.path(), out);
        } else if ft.is_file() {
            out.push(entry.path());
        }
    }
}

struct SourceCollection {
    files: Vec<(String, PathBuf)>,
    excluded: Vec<String>,
}

/// Backup key relative to backup tmp dir. External absolute files map under `_external/<drive>/...`
/// so `tmp_dir.join(rel)` never resolves back to an absolute path and overwrites the source file.
fn source_key_for(path: &Path, project_root: &Path) -> Option<String> {
    if let Some(rel) = rel_slash(path, project_root) {
        return Some(rel);
    }
    let abs_slash = path.to_string_lossy().replace('\\', "/");
    let mut segs: Vec<String> = abs_slash
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|s| s.trim_end_matches(':').to_string())
        .collect();
    if segs.is_empty() {
        return None;
    }
    let first = segs.remove(0);
    if first.is_empty() {
        return None;
    }
    let mut out = format!("_external/{first}");
    for s in segs {
        if !s.is_empty() {
            out.push('/');
            out.push_str(&s);
        }
    }
    Some(out)
}

fn collect_source_files(
    project_root: &Path,
    declared: &[String],
    autonomy: &Autonomy,
) -> SourceCollection {
    let mut candidates: Vec<PathBuf> = Vec::new();
    for declaration in declared {
        let target = if lh_intent::check_is_absolute_scope_path(declaration) {
            PathBuf::from(declaration.trim_end_matches('/'))
        } else {
            project_root.join(declaration)
        };
        if declaration.ends_with('/') {
            if target.is_dir() {
                walk_files(&target, &mut candidates);
            }
        } else if target.is_file() {
            candidates.push(target);
        }
    }
    let mut files: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut excluded: Vec<String> = Vec::new();
    for path in candidates {
        let Some(rel) = source_key_for(&path, project_root) else {
            continue;
        };
        if is_backup_excluded(&rel, autonomy) {
            if !excluded.contains(&rel) {
                excluded.push(rel);
            }
            continue;
        }
        files.entry(rel).or_insert(path);
    }
    excluded.sort();
    SourceCollection {
        files: files.into_iter().collect(),
        excluded,
    }
}

fn hash_sources(
    files: &[(String, PathBuf)],
) -> std::result::Result<(BTreeMap<String, String>, String), String> {
    let mut hashes: BTreeMap<String, String> = BTreeMap::new();
    for (rel, abs) in files {
        let bytes = std::fs::read(abs).map_err(|e| format!("读取源文件失败：{rel}（{e}）"))?;
        hashes.insert(rel.clone(), sha256_hex(&bytes));
    }
    let mut material = String::new();
    for (rel, sha) in &hashes {
        material.push_str(rel);
        material.push('\0');
        material.push_str(sha);
        material.push('\n');
    }
    let digest = sha256_hex(material.as_bytes());
    Ok((hashes, digest))
}

fn cleanup_dir(path: &Path) {
    let _ = std::fs::remove_dir_all(path);
}

fn apply_backup_retention(backup_root: &Path, keep: u64) {
    let Ok(entries) = std::fs::read_dir(backup_root) else {
        return;
    };
    let mut names: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if is_ts_dir_name(&name) && entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            names.push(name);
        }
    }
    names.sort();
    let keep_n = keep.max(1) as usize;
    if names.len() > keep_n {
        let remove_count = names.len() - keep_n;
        for name in names.into_iter().take(remove_count) {
            let _ = std::fs::remove_dir_all(backup_root.join(name));
        }
    }
}

#[derive(Debug)]
enum BackupAttemptError {
    Changed,
    Fatal(String),
}

/// Runs one backup attempt body against `tmp_dir`; any error cleans `tmp_dir` up first so no
/// `.tmp` directory is left behind on early exits (copy, verify, manifest, recheck, rename).
fn cleanup_tmp_on_error<T, E>(
    tmp_dir: &Path,
    f: impl FnOnce() -> std::result::Result<T, E>,
) -> std::result::Result<T, E> {
    match f() {
        Ok(value) => Ok(value),
        Err(err) => {
            cleanup_dir(tmp_dir);
            Err(err)
        }
    }
}

/// Re-hashes the collected source set after copying. A read error (source deleted or
/// unreadable) or any digest/hash mismatch counts as changed so the caller retries once.
fn recheck_sources_matches(
    files: &[(String, PathBuf)],
    source_hashes: &BTreeMap<String, String>,
    source_digest: &str,
) -> bool {
    let Ok(recheck) = hash_sources(files) else {
        return false;
    };
    if recheck.0 != *source_hashes || recheck.1 != source_digest {
        return false;
    }
    files.iter().all(|(rel, abs)| match std::fs::read(abs) {
        Ok(bytes) => source_hashes
            .get(rel)
            .map(|h| *h == sha256_hex(&bytes))
            .unwrap_or(false),
        Err(_) => false,
    })
}

fn create_backup(
    kimi_paths: &Paths,
    project_root: &Path,
    autonomy: &Autonomy,
    declared: &[String],
    now: i64,
) -> std::result::Result<String, String> {
    let backup_root = project_root.join(&autonomy.backup_dir);
    std::fs::create_dir_all(&backup_root).map_err(|e| format!("创建备份目录失败：{e}"))?;
    for attempt in 0..2 {
        let collection = collect_source_files(project_root, declared, autonomy);
        let (source_hashes, source_digest) = hash_sources(&collection.files)?;
        let mut ts_ms = now + attempt as i64;
        let (ts, tmp_dir, final_dir) = loop {
            let candidate = format_backup_ts(ts_ms);
            let final_dir = backup_root.join(&candidate);
            let tmp_dir = backup_root.join(format!("{candidate}.tmp"));
            if !final_dir.exists() && !tmp_dir.exists() {
                break (candidate, tmp_dir, final_dir);
            }
            ts_ms += 1;
        };
        if let Err(e) = std::fs::create_dir_all(&tmp_dir) {
            return Err(format!("创建备份临时目录失败：{e}"));
        }
        let outcome = cleanup_tmp_on_error(
            &tmp_dir,
            || -> std::result::Result<String, BackupAttemptError> {
                let mut copied: Vec<String> = Vec::new();
                for (rel, abs) in &collection.files {
                    let dest = tmp_dir.join(rel);
                    if let Some(parent) = dest.parent()
                        && let Err(e) = std::fs::create_dir_all(parent)
                    {
                        return Err(BackupAttemptError::Fatal(format!(
                            "创建备份子目录失败：{rel}（{e}）"
                        )));
                    }
                    if let Err(e) = std::fs::copy(abs, &dest) {
                        return Err(BackupAttemptError::Fatal(format!(
                            "复制文件失败：{rel}（{e}）"
                        )));
                    }
                    copied.push(rel.clone());
                }
                // Verify copied files match the recorded source hashes.
                for (rel, expected) in &source_hashes {
                    let dest = tmp_dir.join(rel);
                    match std::fs::read(&dest) {
                        Ok(bytes) => {
                            if sha256_hex(&bytes) != *expected {
                                return Err(BackupAttemptError::Fatal(format!(
                                    "备份副本哈希不一致：{rel}"
                                )));
                            }
                        }
                        Err(e) => {
                            return Err(BackupAttemptError::Fatal(format!(
                                "备份副本不可读：{rel}（{e}）"
                            )));
                        }
                    }
                }
                if copied.len() != source_hashes.len() {
                    return Err(BackupAttemptError::Fatal(format!(
                        "备份文件数不一致：副本 {} != 源 {}",
                        copied.len(),
                        source_hashes.len()
                    )));
                }
                // Manifest (files + excluded + exclude patterns + digest).
                let files_json: Vec<Value> = source_hashes
                    .iter()
                    .map(|(rel, sha)| json!({"path": rel, "sha256": sha}))
                    .collect();
                let manifest = json!({
                    "ts": ts,
                    "files": files_json,
                    "excluded": collection.excluded,
                    "exclude_patterns": autonomy.backup_exclude,
                    "source_digest": source_digest,
                });
                let manifest_text = serde_json::to_string_pretty(&manifest)
                    .map_err(|e| BackupAttemptError::Fatal(format!("序列化备份清单失败：{e}")))?;
                if let Err(e) = std::fs::write(tmp_dir.join("backup-manifest.json"), manifest_text)
                {
                    return Err(BackupAttemptError::Fatal(format!("写入备份清单失败：{e}")));
                }
                // Recompute source hashes after copying: any change or read error triggers one
                // full retry.
                if !recheck_sources_matches(&collection.files, &source_hashes, &source_digest) {
                    return Err(BackupAttemptError::Changed);
                }
                if let Err(e) = std::fs::rename(&tmp_dir, &final_dir) {
                    return Err(BackupAttemptError::Fatal(format!("备份目录改名失败：{e}")));
                }
                apply_backup_retention(&backup_root, autonomy.backup_keep);
                let dir_text = autonomy.backup_dir.replace('\\', "/");
                let prefix = if dir_text.ends_with('/') {
                    dir_text
                } else {
                    format!("{dir_text}/")
                };
                let rel_path = format!("{prefix}{ts}/");
                let _ = kimi_paths;
                Ok(rel_path)
            },
        );
        match outcome {
            Ok(rel_path) => return Ok(rel_path),
            Err(BackupAttemptError::Changed) => {
                if attempt == 0 {
                    continue;
                }
                return Err("备份期间源文件发生变化，重试后仍不一致".to_string());
            }
            Err(BackupAttemptError::Fatal(err)) => return Err(err),
        }
    }
    Err("备份重试耗尽".to_string())
}

pub(super) fn compute_reversibility(
    kimi_paths: &Paths,
    project_root: &Path,
    cfg: &Config,
    declared: &[String],
    now: i64,
) -> (String, Option<String>) {
    match cfg.autonomy.vcs_requirement {
        VcsRequirement::NeverCheck => ("unavailable".to_string(), None),
        VcsRequirement::RequireVcs => {
            if git_clean(kimi_paths, project_root) {
                ("vcs_clean".to_string(), None)
            } else {
                ("unavailable".to_string(), None)
            }
        }
        VcsRequirement::PreferVcs => {
            if git_clean(kimi_paths, project_root) {
                ("vcs_clean".to_string(), None)
            } else {
                match create_backup(kimi_paths, project_root, &cfg.autonomy, declared, now) {
                    Ok(rel) => ("backup_verified".to_string(), Some(rel)),
                    Err(err) => {
                        log(kimi_paths, &format!("governance backup failed: {err}"));
                        ("unavailable".to_string(), None)
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        static TEST_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = TEST_SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "lh-scope-unit-{tag}-{}-{}-{}",
            std::process::id(),
            crate::time_util::now_ms(),
            seq
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn recheck_sources_treats_deleted_or_changed_source_as_changed() {
        let root = temp_root("recheck");
        let file = root.join("a.txt");
        std::fs::write(&file, b"alpha").unwrap();
        let files: Vec<(String, PathBuf)> = vec![("a.txt".to_string(), file.clone())];
        let (hashes, digest) = hash_sources(&files).unwrap();
        assert!(recheck_sources_matches(&files, &hashes, &digest));

        // content changed between copy and recheck -> changed
        std::fs::write(&file, b"alpha-changed").unwrap();
        assert!(!recheck_sources_matches(&files, &hashes, &digest));

        // source deleted after collection: read error counts as changed
        std::fs::remove_file(&file).unwrap();
        assert!(!recheck_sources_matches(&files, &hashes, &digest));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn cleanup_tmp_on_error_removes_tmp_for_err_and_keeps_it_for_ok() {
        let root = temp_root("cleanup");
        let tmp_dir = root.join("backup.tmp");
        std::fs::create_dir_all(tmp_dir.join("src")).unwrap();
        std::fs::write(tmp_dir.join("src").join("a.rs"), b"x").unwrap();
        let err: std::result::Result<(), String> =
            cleanup_tmp_on_error(&tmp_dir, || Err("早退错误".to_string()));
        assert_eq!(err.unwrap_err(), "早退错误");
        assert!(!tmp_dir.exists(), "tmp dir must be cleaned on error");

        std::fs::create_dir_all(&tmp_dir).unwrap();
        std::fs::write(tmp_dir.join("a.rs"), b"x").unwrap();
        let ok: std::result::Result<String, BackupAttemptError> =
            cleanup_tmp_on_error(&tmp_dir, || Ok("done".to_string()));
        assert_eq!(ok.unwrap(), "done");
        assert!(tmp_dir.exists(), "tmp dir must be kept on success");

        std::fs::remove_dir_all(&root).unwrap();
    }
}
