use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

use crate::config::Config;
use crate::error::{Error, Result};

pub const STATE_VERSION: u64 = 4;
pub const LOCK_STALE_MS: i64 = 15_000;
pub const SUBAGENT_TTL_MS: i64 = 7_200_000;
pub const PROJECT_META_DIR: &str = ".lighthouse";
pub const HANDOFF_FILENAME: &str = "【灯塔协议】交接提示词.md";
pub const ARCHIVE_FILENAME: &str = "【灯塔协议】接手必读.md";
pub const RELAY_ENABLED_MARKER: &str = ".lighthouse/enabled";
pub const RELAY_DISABLED_MARKER: &str = ".lighthouse/disabled";

/// `<project_root>/.lighthouse/governance` (L10 audit full-text directory).
pub fn governance_dir(project_root: &Path) -> PathBuf {
    project_root.join(PROJECT_META_DIR).join("governance")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub home: PathBuf,
    pub state_dir: PathBuf,
    pub state_file: PathBuf,
    pub lock_file: PathBuf,
    pub config_file: PathBuf,
    pub log_file: PathBuf,
}

impl Paths {
    pub fn new(home: impl Into<PathBuf>) -> Self {
        let home = home.into();
        let state_dir = home.join("lighthouse");
        Self {
            state_file: state_dir.join("state.json"),
            lock_file: state_dir.join("state.lock"),
            config_file: state_dir.join("config.json"),
            log_file: state_dir.join("monitor.log"),
            state_dir,
            home,
        }
    }

    /// `KIMI_CODE_HOME` when set and non-empty, otherwise `<user home>/.kimi-code`.
    pub fn from_env() -> Self {
        match std::env::var("KIMI_CODE_HOME") {
            Ok(v) if !v.is_empty() => Self::new(PathBuf::from(v)),
            _ => Self::new(user_home_dir().join(".kimi-code")),
        }
    }

    pub fn ensure_dirs(&self) -> Result<()> {
        if read_only_mode() {
            return Ok(());
        }
        std::fs::create_dir_all(&self.state_dir)?;
        Ok(())
    }

    /// `path.join(HOME, 'sessions')` (lib.mjs:34), Node-normalized separators.
    pub fn sessions_dir(&self) -> PathBuf {
        join_node_path(&self.home, &["sessions"])
    }

    /// `path.join(HOME, 'config.toml')` (lib.mjs:448), Node-normalized separators.
    pub fn config_toml(&self) -> PathBuf {
        join_node_path(&self.home, &["config.toml"])
    }
}

/// Normalize a path string the way Node's `path.join` emits it: `.` segments dropped,
/// `..` collapsed, duplicate separators collapsed, `/` turned into `\` on Windows.
pub fn normalize_node_path(raw: &str) -> String {
    #[cfg(windows)]
    {
        let (prefix, rest) = if raw.starts_with("\\\\") || raw.starts_with("//") {
            let mut it = raw[2..].splitn(3, ['\\', '/']);
            let server = it.next().unwrap_or("");
            let share = it.next().unwrap_or("");
            let rest = it.next().unwrap_or("");
            (format!("\\\\{server}\\{share}"), rest.to_string())
        } else if raw.len() >= 2
            && raw.as_bytes()[0].is_ascii_alphabetic()
            && raw.as_bytes()[1] == b':'
        {
            (raw[..2].to_string(), raw[2..].to_string())
        } else if raw.starts_with('\\') || raw.starts_with('/') {
            ("\\".to_string(), raw.to_string())
        } else {
            (String::new(), raw.to_string())
        };
        let mut segs: Vec<&str> = Vec::new();
        for seg in rest.split(['\\', '/']) {
            match seg {
                "" | "." => {}
                ".." => {
                    segs.pop();
                }
                s => segs.push(s),
            }
        }
        if prefix.is_empty() && segs.is_empty() {
            return ".".to_string();
        }
        let mut out = prefix;
        for s in segs {
            if !out.is_empty() && !out.ends_with('\\') {
                out.push('\\');
            }
            out.push_str(s);
        }
        out
    }
    #[cfg(not(windows))]
    {
        let absolute = raw.starts_with('/');
        let mut segs: Vec<&str> = Vec::new();
        for seg in raw.split('/') {
            match seg {
                "" | "." => {}
                ".." => {
                    segs.pop();
                }
                s => segs.push(s),
            }
        }
        if absolute {
            format!("/{}", segs.join("/"))
        } else if segs.is_empty() {
            ".".to_string()
        } else {
            segs.join("/")
        }
    }
}

/// `path.join(base, ...parts)` with Node-compatible normalization.
pub fn join_node_path(base: &Path, parts: &[&str]) -> PathBuf {
    let mut raw = base.to_string_lossy().to_string();
    for part in parts {
        if !raw.is_empty() && !raw.ends_with('\\') && !raw.ends_with('/') {
            raw.push(std::path::MAIN_SEPARATOR);
        }
        raw.push_str(part);
    }
    PathBuf::from(normalize_node_path(&raw))
}

pub fn read_only_mode() -> bool {
    std::env::var_os("LIGHTHOUSE_READ_ONLY").is_some_and(|v| v == "1")
}

pub fn user_home_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(v) = std::env::var_os("USERPROFILE")
            && !v.is_empty()
        {
            return PathBuf::from(v);
        }
        if let (Some(drive), Some(path)) =
            (std::env::var_os("HOMEDRIVE"), std::env::var_os("HOMEPATH"))
        {
            let mut joined = drive;
            joined.push(path);
            if !joined.is_empty() {
                return PathBuf::from(joined);
            }
        }
        if let Some(v) = std::env::var_os("HOME")
            && !v.is_empty()
        {
            return PathBuf::from(v);
        }
        PathBuf::new()
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default()
    }
}

// ---------- lexical path resolution ----------

pub fn is_absolute_path(p: &str) -> bool {
    #[cfg(windows)]
    {
        let b = p.as_bytes();
        if b.is_empty() {
            return false;
        }
        if b[0] == b'/' || b[0] == b'\\' {
            return true;
        }
        b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && (b[2] == b'/' || b[2] == b'\\')
    }
    #[cfg(not(windows))]
    {
        p.starts_with('/')
    }
}

pub fn resolve_path(p: &str) -> PathBuf {
    let base = std::env::current_dir().unwrap_or_else(|_| PathBuf::from(fallback_cwd()));
    resolve_from(p, &base)
}

pub fn resolve_from(p: &str, base: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        normalize_lexical_windows(p, base)
    }
    #[cfg(not(windows))]
    {
        normalize_lexical_unix(p, base)
    }
}

fn fallback_cwd() -> &'static str {
    #[cfg(windows)]
    {
        "C:\\"
    }
    #[cfg(not(windows))]
    {
        "/"
    }
}

#[cfg(windows)]
fn split_windows_root(p: &str) -> (String, String) {
    let bytes = p.as_bytes();
    if p.starts_with("\\\\") || p.starts_with("//") {
        let rest = &p[2..];
        let mut parts = rest.splitn(3, ['\\', '/']);
        let server = parts.next().unwrap_or("");
        let share = parts.next().unwrap_or("");
        let remainder = parts.next().unwrap_or("");
        return (format!("\\\\{server}\\{share}\\"), remainder.to_string());
    }
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let drive = &p[..2];
        let after = &p[2..];
        return (format!("{drive}\\"), after.to_string());
    }
    (String::new(), p.to_string())
}

#[cfg(windows)]
fn split_segments(rest: &str) -> Vec<String> {
    rest.split(['\\', '/'])
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(windows)]
fn normalize_lexical_windows(p: &str, base: &Path) -> PathBuf {
    let base_str = base.to_string_lossy().to_string();
    let (base_root, base_rest) = split_windows_root(&base_str);
    let base_root = if base_root.is_empty() {
        "C:\\".to_string()
    } else {
        base_root
    };
    let mut segs = split_segments(&base_rest);
    let (root, rest) = if is_absolute_path(p) {
        let (r, rr) = split_windows_root(p);
        segs.clear();
        (if r.is_empty() { base_root.clone() } else { r }, rr)
    } else {
        (base_root.clone(), p.to_string())
    };
    for seg in split_segments(&rest) {
        match seg.as_str() {
            "." => {}
            ".." => {
                segs.pop();
            }
            s => segs.push(s.to_string()),
        }
    }
    let mut out = root;
    out.push_str(&segs.join("\\"));
    PathBuf::from(out)
}

#[cfg(not(windows))]
fn normalize_lexical_unix(p: &str, base: &Path) -> PathBuf {
    let base_str = base.to_string_lossy().to_string();
    let rest = if p.starts_with('/') {
        p.to_string()
    } else {
        format!("{base_str}/{p}")
    };
    let mut segs: Vec<&str> = Vec::new();
    for seg in rest.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                segs.pop();
            }
            s => segs.push(s),
        }
    }
    if segs.is_empty() {
        PathBuf::from("/")
    } else {
        PathBuf::from(format!("/{}", segs.join("/")))
    }
}

/// `normalizeRoot` (lib.mjs:1278-1282): resolve → collapse `[\\/]+` to `/` → strip one trailing `/`
/// → lowercase on Windows.
pub fn normalize_root(p: &str) -> String {
    let resolved = resolve_path(p).to_string_lossy().to_string();
    let mut out = String::with_capacity(resolved.len());
    let mut last_sep = false;
    for ch in resolved.chars() {
        if ch == '\\' || ch == '/' {
            if !last_sep {
                out.push('/');
                last_sep = true;
            }
        } else {
            out.push(ch);
            last_sep = false;
        }
    }
    if out.ends_with('/') {
        out.pop();
    }
    if cfg!(windows) {
        out = out.to_lowercase();
    }
    out
}

#[cfg(windows)]
fn path_key(p: &Path) -> Vec<String> {
    let s = p.to_string_lossy().to_string();
    let (root, rest) = split_windows_root(&s);
    let mut out = vec![root.to_lowercase()];
    for seg in split_segments(&rest) {
        out.push(seg.to_lowercase());
    }
    out
}

#[cfg(not(windows))]
fn path_key(p: &Path) -> Vec<String> {
    let s = p.to_string_lossy().to_string();
    let mut out = vec!["/".to_string()];
    for seg in s.split('/').filter(|x| !x.is_empty()) {
        out.push(seg.to_string());
    }
    out
}

/// `pathWithin` (lib.mjs:1870-1873): same prefix semantics as Node `path.relative`.
pub fn path_within(parent: &Path, candidate: &Path) -> bool {
    let p = resolve_path(&parent.to_string_lossy());
    let c = resolve_path(&candidate.to_string_lossy());
    let pk = path_key(&p);
    let ck = path_key(&c);
    if pk.len() > ck.len() {
        return false;
    }
    pk.iter().zip(ck.iter()).all(|(a, b)| a == b)
}

// ---------- project root / enablement ----------

pub fn find_project_root(cwd: &str) -> Option<PathBuf> {
    if cwd.is_empty() {
        return None;
    }
    let start = resolve_path(cwd);
    let mut current = start.clone();
    loop {
        if current.join(RELAY_DISABLED_MARKER).is_file() {
            return None;
        }
        if current.join(ARCHIVE_FILENAME).is_file() {
            return Some(current);
        }
        if current.join(RELAY_ENABLED_MARKER).is_file() {
            return Some(current);
        }
        match current.parent() {
            Some(parent) if parent != current.as_path() => {
                current = parent.to_path_buf();
            }
            _ => return Some(start),
        }
    }
}

pub fn project_excluded(cwd: &str, cfg: &Config) -> Option<PathBuf> {
    if cwd.is_empty() {
        return None;
    }
    let target = resolve_path(cwd);
    cfg.excluded_paths
        .iter()
        .find(|p| path_within(p, &target))
        .cloned()
}

pub fn project_enabled(cwd: &str, cfg: &Config) -> bool {
    !cwd.is_empty() && find_project_root(cwd).is_some() && project_excluded(cwd, cfg).is_none()
}

// ---------- goal identity ----------

pub fn default_goal_id(session_id: &str) -> String {
    format!("goal_{}", session_id.trim())
}

fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

pub fn goal_slug(id: &str) -> String {
    let normalized: String = id.nfkd().collect();
    let mut slug = String::with_capacity(normalized.len());
    let mut in_dash = false;
    for ch in normalized.chars() {
        if ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' || ch == '-' {
            slug.push(ch);
            in_dash = false;
        } else if !in_dash {
            slug.push('-');
            in_dash = true;
        }
    }
    let trimmed = slug.trim_matches(|c| c == '-' || c == '.');
    let cut: String = trimmed.chars().take(64).collect();
    if cut.is_empty() {
        "goal".to_string()
    } else {
        cut
    }
}

/// `defaultGoalArchive` (lib.mjs:1209-1218): NFKD → disallowed runs to `-` → trim `[-.]`
/// → 64 chars → `sha256(id)` first 12 hex.
pub fn default_goal_archive(project_root: &str, goal_id: &str) -> Result<PathBuf> {
    let id = goal_id.trim();
    if id.is_empty() {
        return Err(Error::new("分配目标档案前必须有 goal_id。"));
    }
    let slug = goal_slug(id);
    let digest = sha256_hex(id.as_bytes());
    let short = &digest[..12];
    let root = resolve_path(project_root);
    Ok(root
        .join(PROJECT_META_DIR)
        .join("goals")
        .join(format!("{slug}-{short}.md")))
}
