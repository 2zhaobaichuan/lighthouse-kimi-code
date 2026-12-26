//! Project-relative path normalization and prefix matching (pure string logic).

use crate::scope::ScopeLimits;

pub const BACKUP_DIR_PREFIX: &str = ".lighthouse/backup";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathReject {
    pub reason: &'static str,
}

fn reject(reason: &'static str) -> Result<String, PathReject> {
    Err(PathReject { reason })
}

/// Normalize one project-relative path to forward slashes, dropping `.` segments and duplicate
/// slashes while keeping a trailing `/` for directory declarations. Rejects empty strings,
/// absolute paths, UNC paths, Windows drive letters and any `..` segment.
pub fn normalize_relative_path(raw: &str) -> Result<String, PathReject> {
    if raw.trim().is_empty() {
        return reject("空串");
    }
    if raw.starts_with("\\\\") || raw.starts_with("//") {
        return reject("UNC");
    }
    if raw.starts_with('/') || raw.starts_with('\\') {
        return reject("绝对路径");
    }
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return reject("盘符");
    }
    let unified = raw.replace('\\', "/");
    let trailing_slash = unified.ends_with('/');
    let mut segments: Vec<&str> = Vec::new();
    for seg in unified.split('/') {
        match seg {
            "" | "." => {}
            ".." => return reject(".."),
            other => segments.push(other),
        }
    }
    if segments.is_empty() {
        return reject("空串");
    }
    let mut out = segments.join("/");
    if trailing_slash {
        out.push('/');
    }
    Ok(out)
}

/// True when the normalized path is the controlled backup directory or lies beneath it.
pub fn check_backup_dir_forbidden(path: &str) -> bool {
    let lower = path.to_ascii_lowercase().replace('\\', "/");
    if lower == BACKUP_DIR_PREFIX || lower == format!("{BACKUP_DIR_PREFIX}/") {
        return true;
    }
    lower.starts_with(&format!("{BACKUP_DIR_PREFIX}/"))
}

fn cmp_key(s: &str) -> std::borrow::Cow<'_, str> {
    if cfg!(windows) {
        let m = normalize_msys_drive_path(s.trim(), true);
        std::borrow::Cow::Owned(m.replace('\\', "/").to_lowercase())
    } else {
        std::borrow::Cow::Borrowed(s)
    }
}

/// Strips trailing `/` and `\` separators while keeping root paths (`/`, `C:/`) non-empty.
pub(crate) fn strip_trailing_seps_keep_root(s: &str) -> &str {
    let b = s.as_bytes();
    let mut end = b.len();
    let min_len = if b.len() >= 3 && b[1] == b':' && (b[2] == b'/' || b[2] == b'\\') {
        3
    } else if b.first() == Some(&b'/') || b.first() == Some(&b'\\') {
        1
    } else {
        0
    };
    while end > min_len && (b[end - 1] == b'/' || b[end - 1] == b'\\') {
        end -= 1;
    }
    &s[..end]
}

/// Single-source path equality for write-scope accounting (case-insensitive and slash-normalized
/// on Windows; non-root trailing `/` and `\` ignored so `outdir/` equals `outdir`).
pub fn check_paths_equal(a: &str, b: &str) -> bool {
    cmp_key(strip_trailing_seps_keep_root(a)) == cmp_key(strip_trailing_seps_keep_root(b))
}

/// True when a normalized scope path is an absolute path form (outside the project root).
pub fn check_is_absolute_scope_path(p: &str) -> bool {
    let bytes = p.as_bytes();
    (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':') || p.starts_with('/')
}

/// Maps Git Bash / MSYS `/c/...` and Cygwin `/cygdrive/c/...` drive prefixes to `C:/...` when
/// `windows_style` is true. Only a single ASCII letter segment right after `/` (or `/cygdrive/`) is
/// treated as a drive, so `/tmp/...`, `/dev/null`, `/usr/...` and UNC `//...` are never misread as
/// drive letters. Non-matching inputs are borrowed unchanged.
pub fn normalize_msys_drive_path(raw: &str, windows_style: bool) -> std::borrow::Cow<'_, str> {
    if !windows_style {
        return std::borrow::Cow::Borrowed(raw);
    }
    let s = raw.trim();
    if let Some(rest) = s.strip_prefix("/cygdrive/") {
        let bytes = rest.as_bytes();
        if !bytes.is_empty()
            && bytes[0].is_ascii_alphabetic()
            && (bytes.len() == 1 || bytes[1] == b'/')
        {
            let drive = bytes[0].to_ascii_uppercase() as char;
            let tail = &rest[1..];
            return std::borrow::Cow::Owned(if tail.is_empty() {
                format!("{drive}:/")
            } else {
                format!("{drive}:{tail}")
            });
        }
        return std::borrow::Cow::Borrowed(raw);
    }
    if let Some(rest) = s.strip_prefix('/') {
        if rest.starts_with('/') {
            return std::borrow::Cow::Borrowed(raw);
        }
        let bytes = rest.as_bytes();
        if !bytes.is_empty()
            && bytes[0].is_ascii_alphabetic()
            && (bytes.len() == 1 || bytes[1] == b'/')
        {
            let drive = bytes[0].to_ascii_uppercase() as char;
            let tail = &rest[1..];
            return std::borrow::Cow::Owned(if tail.is_empty() {
                format!("{drive}:/")
            } else {
                format!("{drive}:{tail}")
            });
        }
    }
    std::borrow::Cow::Borrowed(raw)
}

/// Splits an absolute path (drive or `/` rooted) into `(root_prefix, segments, trailing_slash)`
/// with pure lexical `.` / `..` folding and uppercase drive letter; rejects UNC and drive-relative.
fn fold_absolute_segments(raw: &str) -> Result<(String, Vec<String>, bool), PathReject> {
    let mapped = normalize_msys_drive_path(raw.trim(), cfg!(windows));
    let unified = mapped.trim().replace('\\', "/");
    if unified.starts_with("//") {
        return Err(PathReject { reason: "UNC" });
    }
    let trailing_slash = unified.ends_with('/');
    let (root_prefix, rest): (String, &str) = if unified.starts_with('/') {
        ("/".to_string(), unified.trim_start_matches('/'))
    } else {
        let bytes = unified.as_bytes();
        if bytes.len() < 3
            || !bytes[0].is_ascii_alphabetic()
            || bytes[1] != b':'
            || bytes[2] != b'/'
        {
            return Err(PathReject {
                reason: "绝对路径"
            });
        }
        let drive = unified[..1].to_ascii_uppercase() + ":/";
        (drive, unified[2..].trim_start_matches('/'))
    };
    let mut segs: Vec<String> = Vec::new();
    for seg in rest.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if segs.pop().is_none() {
                    return Err(PathReject { reason: ".." });
                }
            }
            other => segs.push(other.to_string()),
        }
    }
    Ok((root_prefix, segs, trailing_slash))
}

fn format_folded_scope(
    root_p: &str,
    segs_p: &[String],
    trail_p: bool,
    project_root: &str,
) -> Result<String, PathReject> {
    let (root_r, segs_r, _) = fold_absolute_segments(project_root)?;

    if !segs_p.is_empty() && segs_p.len() >= segs_r.len() {
        let prefix_match = segs_p[..segs_r.len()]
            .iter()
            .zip(segs_r.iter())
            .all(|(a, b)| check_paths_equal(a, b))
            && check_paths_equal(root_p, &root_r);
        if prefix_match {
            let rel_segs = &segs_p[segs_r.len()..];
            if rel_segs.is_empty() {
                return Err(PathReject { reason: "空串" });
            }
            let mut rel = rel_segs.join("/");
            if trail_p {
                rel.push('/');
            }
            return Ok(rel);
        }
    }

    let mut abs = if segs_p.is_empty() {
        root_p.to_string()
    } else {
        format!("{}{}", root_p, segs_p.join("/"))
    };
    if trail_p && !abs.ends_with('/') {
        abs.push('/');
    }
    Ok(abs)
}

/// Single-source write-set path normalization for canonical storage and absolute inputs.
/// Project-relative inputs stay project-relative (via `normalize_relative_path`); absolute inputs
/// (including MSYS `/c/...` on Windows) are lexically normalized and converted to a project-relative
/// path when inside `project_root`, otherwise returned as a normalized absolute path (`C:/...` or
/// `/...`). `project_root` must be an absolute path. For MCP `declare`/`begin`/`record` inputs
/// relative to `base_cwd` (rejecting `..`) use `normalize_scope_input_path`; for Pre/Post hook tool
/// write targets (folding `..` lexically) use `normalize_hook_target_path`.
pub fn normalize_scope_path(raw: &str, project_root: &str) -> Result<String, PathReject> {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    let is_drive_or_root = trimmed.starts_with('/')
        || trimmed.starts_with('\\')
        || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':');
    if !is_drive_or_root {
        return normalize_relative_path(trimmed);
    }

    let (root_p, segs_p, trail_p) = fold_absolute_segments(trimmed)?;
    format_folded_scope(&root_p, &segs_p, trail_p, project_root)
}

/// Single-source resolution for MCP `declare`/`begin`/`record` path inputs. Relative `raw` is
/// anchored at `base_cwd` (the session working directory) and must pass `normalize_relative_path`
/// (so `..` segments are rejected in declarations); absolute (including MSYS `/c/...`) and
/// root-relative inputs are anchored lexically, never via the MCP process cwd. Output format is
/// identical to `normalize_scope_path` (project-relative inside `project_root`, normalized `C:/...`
/// absolute outside), so stored `scope.paths` stay comparable.
pub fn normalize_scope_input_path(
    raw: &str,
    base_cwd: &str,
    project_root: &str,
) -> Result<String, PathReject> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return reject("空串");
    }
    let mapped = normalize_msys_drive_path(trimmed, cfg!(windows));
    let m = mapped.trim();
    let b = m.as_bytes();
    let has_drive_colon = b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':';
    if has_drive_colon {
        return normalize_scope_path(m, project_root);
    }
    if m.starts_with('/') || m.starts_with('\\') {
        let base_mapped = normalize_msys_drive_path(base_cwd.trim(), cfg!(windows));
        let base_u = base_mapped.trim().replace('\\', "/");
        let bb = base_u.as_bytes();
        if (m.starts_with('/') || m.starts_with('\\'))
            && !(m.starts_with("//") || m.starts_with("\\\\"))
            && bb.len() >= 3
            && bb[0].is_ascii_alphabetic()
            && bb[1] == b':'
            && bb[2] == b'/'
        {
            let drive_root = base_u[..3].to_string();
            let rest = m.trim_start_matches(['/', '\\']);
            return normalize_scope_path(&format!("{drive_root}{rest}"), project_root);
        }
        return normalize_scope_path(m, project_root);
    }

    let rel = normalize_relative_path(trimmed)?;
    let base_mapped = normalize_msys_drive_path(base_cwd.trim(), cfg!(windows));
    let base_u = base_mapped.trim().replace('\\', "/");
    let base_trim = base_u.trim_end_matches('/');
    if base_trim.is_empty() {
        return normalize_scope_path(&rel, project_root);
    }
    normalize_scope_path(&format!("{base_trim}/{rel}"), project_root)
}

/// Normalize and validate a declaration path list. Relative paths resolve against `base_cwd`;
/// absolute paths normalize to project-relative or project-external absolute form. Rejects backup
/// directory entries; returns normalized paths in input order.
pub fn check_declare_paths(
    raw_paths: &[String],
    base_cwd: &str,
    project_root: &str,
) -> Result<Vec<String>, String> {
    let mut out = Vec::with_capacity(raw_paths.len());
    for raw in raw_paths {
        let normalized = match normalize_scope_input_path(raw, base_cwd, project_root) {
            Ok(p) => p,
            Err(err) => return Err(format!("路径不合法：{raw}（{}）", err.reason)),
        };
        if check_backup_dir_forbidden(&normalized) {
            return Err(format!("备份目录不得出现在 paths：{normalized}"));
        }
        out.push(normalized);
    }
    Ok(out)
}

/// Single-source resolution for Pre/Post hook tool write targets. Anchors relative `raw` at
/// `base_cwd` (the session working directory) and performs pure lexical `.`/`..` folding without
/// rejecting interior `..` (unlike `normalize_scope_input_path`, which rejects `..` for MCP scope
/// declarations); only `..` escaping the filesystem root, UNC or drive-relative forms are rejected.
/// Output shares `format_folded_scope` with `normalize_scope_path` (project-relative inside
/// `project_root`, normalized `C:/...` or `/...` absolute outside).
pub fn normalize_hook_target_path(
    raw: &str,
    base_cwd: &str,
    project_root: &str,
) -> Result<String, PathReject> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return reject("空串");
    }
    let mapped = normalize_msys_drive_path(trimmed, cfg!(windows));
    let m = mapped.trim().replace('\\', "/");
    let b = m.as_bytes();
    let has_drive_colon = b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':';
    let base_mapped = normalize_msys_drive_path(base_cwd.trim(), cfg!(windows));
    let base_u = base_mapped.trim().replace('\\', "/");
    let bb = base_u.as_bytes();
    let base_drive_root =
        if bb.len() >= 3 && bb[0].is_ascii_alphabetic() && bb[1] == b':' && bb[2] == b'/' {
            Some(&base_u[..3])
        } else {
            None
        };
    let abs_candidate = if has_drive_colon || m.starts_with("//") {
        m.clone()
    } else if m.starts_with('/') {
        match base_drive_root {
            Some(dr) => format!("{dr}{}", m.trim_start_matches('/')),
            None => m.clone(),
        }
    } else {
        let base_trim = base_u.trim_end_matches('/');
        if base_trim.is_empty() {
            return reject("绝对路径");
        }
        format!("{base_trim}/{m}")
    };
    let (root_p, segs_p, trail_p) = fold_absolute_segments(&abs_candidate)?;
    format_folded_scope(&root_p, &segs_p, trail_p, project_root)
}

/// Prefix semantics shared by extend checks, batch membership and hook scope audits.
/// `base` is a normalized declaration: `""` is the project root, a trailing `/` is a directory,
/// anything else is a concrete file. Case-insensitive and slash-normalized on Windows.
pub fn path_prefix_within(base: &str, candidate: &str) -> bool {
    if base.is_empty() {
        return !candidate.is_empty();
    }
    let b = cmp_key(base);
    let c = cmp_key(candidate);
    if b.ends_with('/') {
        c.starts_with(b.as_ref())
    } else {
        c == b
    }
}

/// Parent domain of a declared path: a directory keeps itself; a file maps to its containing
/// directory (including the trailing slash); a root-level file maps to `""` (project root).
pub fn normalize_parent_domain(declaration: &str) -> String {
    if declaration.ends_with('/') {
        return declaration.to_string();
    }
    match declaration.rfind('/') {
        Some(idx) => declaration[..=idx].to_string(),
        None => String::new(),
    }
}

/// True when a normalized concrete file path lies inside any declared scope path.
pub fn check_path_in_scope(declared: &[String], candidate: &str) -> bool {
    if candidate.ends_with('/') || candidate.ends_with('\\') {
        return false;
    }
    declared
        .iter()
        .any(|decl| path_prefix_within(decl, candidate))
}

/// Count the distinct concrete file entries (no trailing `/`) across the given path lists,
/// deduplicated with the same `check_paths_equal` semantics used for scope membership.
pub fn count_concrete_declared_files(lists: &[&[String]]) -> usize {
    let mut seen: Vec<&str> = Vec::new();
    for list in lists {
        for p in list.iter() {
            if p.ends_with('/') {
                continue;
            }
            if !seen.iter().any(|s| check_paths_equal(s, p)) {
                seen.push(p.as_str());
            }
        }
    }
    seen.len()
}

/// Convenience for limits checks that only need the five config values.
pub fn normalize_limits_defaults() -> ScopeLimits {
    ScopeLimits {
        max_files: 12,
        max_loc: 400,
        task_total_files: 40,
        task_total_loc: 1200,
        max_scope_extensions: 3,
    }
}
