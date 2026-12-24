//! `deploy` / `rollback` transactions (L11a) and bounded child-process runner.
//!
//! Both commands operate purely on local directories and local native executables. They
//! never contact the host process, never restart or reload any plugin, and never run scripts.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use lh_core::Paths;
use lh_core::governance::read_state_readonly;
use lh_core::state_v4::{collect_v4_export, v4_export_required};

use crate::audit_no_node::{audit_no_node, contains_word_node_ci};
use crate::sha256::sha256_hex;

pub const DEPLOY_USAGE: &str = "用法：lighthouse-tool deploy --from <artifact-dir> --backup-to <dir> [--target <plugin-dir>] [--json]\n\
deploy 将候选包整目录部署到目标插件目录（默认 <KIMI_CODE_HOME>/plugins/managed/lighthouse），先备份到 --backup-to（须不存在或为空目录，父目录须已存在），再执行 audit-no-node、MCP 冒烟与目标内 selftest，失败自动从备份还原。\n\
配套回滚命令为 rollback。退出码：0 成功，1 运行失败，2 用法错误；--help 打印本说明。";

pub const ROLLBACK_USAGE: &str = "用法：lighthouse-tool rollback --from <backup-bundle-dir> [--target <plugin-dir>] [--export-dir <dir>] [--json]\n\
rollback 从 deploy 生成的备份包目录（含 backup-manifest.json 与 payload/）还原目标目录；--target 省略时取备份 source_target，显式给时必须一致；还原前按 v4 字段命中导出 state-v4-fields-<ts>.json 到 --export-dir（默认 <KIMI_CODE_HOME>/lighthouse/backup）。\n\
配套部署命令为 deploy。退出码：0 成功，1 运行失败，2 用法错误；--help 打印本说明。";

const EVIDENCE_ENV_VARS: [&str; 4] = [
    "L14_WRITE_EVIDENCE",
    "L13_REAL_EVIDENCE_DIR",
    "L13_CROSSCHECK_TSV_OUT",
    "L13_FI01_JSON_OUT",
];

const MCP_SMOKE_TIMEOUT_SECS: u64 = 15;
const SELFTEST_TIMEOUT_SECS: u64 = 240;

type FileTuples = Vec<(String, u64, String)>;
type BackupBundleCreated = (PathBuf, String, FileTuples);
type RestoreInnerOk = (bool, u64, Vec<String>, String);
type DeployPreflightOk = (PathBuf, PathBuf, PathBuf, FileTuples, Vec<String>);
type RollbackPreflightOk = (PathBuf, PathBuf, PathBuf, FileTuples, String, String);

#[derive(Debug)]
pub enum StdinMode {
    Null,
    WriteThenClose(Vec<u8>),
    HoldOpen,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundedOutput {
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Runs a child process with bounded lifetime and deadlock-free stdio draining.
/// Never shells out: `cmd` must already point at a concrete executable path.
pub fn run_child_bounded(
    cmd: &mut Command,
    stdin_mode: StdinMode,
    timeout: Duration,
) -> std::io::Result<BoundedOutput> {
    match &stdin_mode {
        StdinMode::Null => cmd.stdin(Stdio::null()),
        _ => cmd.stdin(Stdio::piped()),
    };
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

    let mut child = cmd.spawn()?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let out_reader = thread::spawn(move || -> Vec<u8> {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stdout_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let err_reader = thread::spawn(move || -> Vec<u8> {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });

    let mut writer_handle = None;
    let mut held_stdin = None;
    match stdin_mode {
        StdinMode::Null => {}
        StdinMode::WriteThenClose(data) => {
            let pipe = child.stdin.take();
            writer_handle = Some(thread::spawn(move || {
                if let Some(mut w) = pipe {
                    let _ = w.write_all(&data);
                    let _ = w.flush();
                }
            }));
        }
        StdinMode::HoldOpen => {
            held_stdin = child.stdin.take();
        }
    }

    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let mut exit_code: Option<i32> = None;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                exit_code = status.code();
                break;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    timed_out = true;
                    break;
                }
                thread::sleep(Duration::from_millis(35));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                timed_out = true;
                break;
            }
        }
    }
    drop(held_stdin);
    lh_core::process::join_unit_bounded(writer_handle, lh_core::process::STDIN_JOIN_GRACE_MS);
    let drain_budget = if timed_out {
        lh_core::process::PIPE_DRAIN_AFTER_KILL_GRACE_MS
    } else {
        lh_core::process::PIPE_DRAIN_NORMAL_GRACE_MS
    };
    let (stdout, stderr) =
        lh_core::process::join_readers_bounded(Some(out_reader), Some(err_reader), drain_budget);
    Ok(BoundedOutput {
        exit_code,
        timed_out,
        stdout,
        stderr,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeployOptions {
    pub from: PathBuf,
    pub backup_to: PathBuf,
    pub target: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollbackOptions {
    pub from: PathBuf,
    pub target: Option<PathBuf>,
    pub export_dir: Option<PathBuf>,
}

fn parse_strict_options(
    args: &[String],
    value_opts: &[&str],
) -> Result<BTreeMap<String, String>, String> {
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        if !arg.starts_with("--") {
            return Err(format!("不支持的位置参数或短选项：{arg}"));
        }
        if arg == "--json" {
            if map.insert(arg.to_string(), String::new()).is_some() {
                return Err("重复选项 --json".to_string());
            }
            i += 1;
            continue;
        }
        if !value_opts.contains(&arg) {
            return Err(format!("未知选项：{arg}"));
        }
        if map.contains_key(arg) {
            return Err(format!("重复选项：{arg}"));
        }
        let Some(val) = args.get(i + 1) else {
            return Err(format!("选项 {arg} 缺少值"));
        };
        if val.is_empty() || val.starts_with("--") {
            return Err(format!("选项 {arg} 的值缺失或非法（以 -- 开头）"));
        }
        map.insert(arg.to_string(), val.clone());
        i += 2;
    }
    Ok(map)
}

pub fn run_deploy_cli(args: &[String]) -> i32 {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{DEPLOY_USAGE}");
        return 0;
    }
    let map = match parse_strict_options(args, &["--from", "--backup-to", "--target"]) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("{e}\n{DEPLOY_USAGE}");
            return 2;
        }
    };
    let (Some(from), Some(backup_to)) = (map.get("--from"), map.get("--backup-to")) else {
        let missing = if !map.contains_key("--from") {
            "--from"
        } else {
            "--backup-to"
        };
        eprintln!("缺少必填选项 {missing}\n{DEPLOY_USAGE}");
        return 2;
    };
    let opts = DeployOptions {
        from: PathBuf::from(from),
        backup_to: PathBuf::from(backup_to),
        target: map.get("--target").map(PathBuf::from),
    };
    let json_flag = map.contains_key("--json");
    let (code, receipt) = execute_deploy(&opts);
    emit_receipt(&receipt, json_flag, code);
    code
}

pub fn run_rollback_cli(args: &[String]) -> i32 {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{ROLLBACK_USAGE}");
        return 0;
    }
    let map = match parse_strict_options(args, &["--from", "--target", "--export-dir"]) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("{e}\n{ROLLBACK_USAGE}");
            return 2;
        }
    };
    let Some(from) = map.get("--from") else {
        eprintln!("缺少必填选项 --from\n{ROLLBACK_USAGE}");
        return 2;
    };
    let opts = RollbackOptions {
        from: PathBuf::from(from),
        target: map.get("--target").map(PathBuf::from),
        export_dir: map.get("--export-dir").map(PathBuf::from),
    };
    let json_flag = map.contains_key("--json");
    let (code, receipt) = execute_rollback(&opts);
    emit_receipt(&receipt, json_flag, code);
    code
}

fn emit_receipt(receipt: &Value, json_flag: bool, code: i32) {
    let text = serde_json::to_string_pretty(receipt)
        .unwrap_or_else(|_| "{\"kind\":\"receipt\",\"error\":\"serialize failed\"}".to_string());
    if json_flag {
        println!("{text}");
        return;
    }
    let ok = receipt.get("ok").and_then(Value::as_bool).unwrap_or(false);
    let kind = receipt
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("receipt");
    let stage = receipt
        .get("stage")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let target = receipt.get("target").and_then(Value::as_str).unwrap_or("");
    println!(
        "{kind} ok={ok} stage={stage} target={target} exit={code} restore_verified={} rolled_back={}",
        receipt
            .get("restore_verified")
            .map(|v| v.to_string())
            .unwrap_or_else(|| "null".to_string()),
        receipt
            .get("rolled_back")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    );
    if !ok && let Some(err) = receipt.get("error").and_then(Value::as_str) {
        eprintln!("{err}");
    }
}

fn strip_verbatim_str(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        raw.to_string()
    }
}

fn forward_slashes(p: &Path) -> String {
    strip_verbatim_str(&p.to_string_lossy()).replace('\\', "/")
}

fn norm_cmp_key(p: &Path) -> String {
    let s = forward_slashes(p);
    #[cfg(windows)]
    {
        return s.to_lowercase();
    }
    #[allow(unreachable_code)]
    s
}

fn lexical_clean(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::Prefix(pre) => out.push(pre.as_os_str()),
            Component::RootDir => {
                let mut s: std::ffi::OsString = out.into_os_string();
                s.push(std::path::MAIN_SEPARATOR_STR);
                out = PathBuf::from(s);
            }
            Component::CurDir => {}
            Component::ParentDir => {
                let can_pop = out
                    .components()
                    .next_back()
                    .is_some_and(|c| matches!(c, Component::Normal(_)));
                if can_pop {
                    out.pop();
                }
            }
            Component::Normal(s) => out.push(s),
        }
    }
    out
}

fn resolve_abs_norm(p: &Path) -> Result<PathBuf, String> {
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| format!("读取当前目录失败：{e}"))?
            .join(p)
    };
    let lex = lexical_clean(&abs);
    if let Ok(c) = fs::canonicalize(&lex) {
        return Ok(PathBuf::from(strip_verbatim_str(&c.to_string_lossy())));
    }
    let mut cur = lex.as_path();
    let mut suffix: Vec<std::ffi::OsString> = Vec::new();
    loop {
        if cur.exists() {
            let base = fs::canonicalize(cur)
                .map_err(|e| format!("canonicalize {} 失败：{e}", cur.display()))?;
            let mut out = PathBuf::from(strip_verbatim_str(&base.to_string_lossy()));
            for name in suffix.iter().rev() {
                out.push(name);
            }
            return Ok(lexical_clean(&out));
        }
        match cur.file_name() {
            Some(name) => {
                suffix.push(name.to_os_string());
                cur = cur
                    .parent()
                    .ok_or_else(|| format!("路径无父目录：{}", lex.display()))?;
            }
            None => {
                return Err(format!("无法解析路径：{}", lex.display()));
            }
        }
    }
}

fn canonical_abs(p: &Path) -> Result<PathBuf, String> {
    let c = fs::canonicalize(p).map_err(|e| format!("canonicalize {} 失败：{e}", p.display()))?;
    Ok(PathBuf::from(strip_verbatim_str(&c.to_string_lossy())))
}

fn component_keys(p: &Path) -> Vec<String> {
    p.components()
        .map(|c| {
            let s = c.as_os_str().to_string_lossy().to_string();
            #[cfg(windows)]
            {
                return s.to_lowercase();
            }
            #[allow(unreachable_code)]
            s
        })
        .collect()
}

pub fn is_same_or_ancestor(ancestor: &Path, descendant: &Path) -> bool {
    let a = component_keys(ancestor);
    let d = component_keys(descendant);
    a.len() <= d.len() && a.iter().zip(d.iter()).all(|(x, y)| x == y)
}

pub fn paths_overlap(a: &Path, b: &Path) -> bool {
    is_same_or_ancestor(a, b) || is_same_or_ancestor(b, a)
}

fn is_reparse_or_symlink(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        return meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0;
    }
    #[allow(unreachable_code)]
    false
}

fn check_root_not_reparse(path: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| format!("路径不存在或不可读 {}：{e}", path.display()))?;
    if is_reparse_or_symlink(&meta) {
        return Err(format!(
            "路径本身是符号链接/reparse point：{}",
            path.display()
        ));
    }
    Ok(())
}

pub fn ensure_no_symlink_tree(root: &Path) -> Result<(), String> {
    check_root_not_reparse(root)?;
    let meta = fs::symlink_metadata(root).map_err(|e| e.to_string())?;
    if !meta.is_dir() {
        return Err(format!("不是目录：{}", root.display()));
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries =
            fs::read_dir(&dir).map_err(|e| format!("读取目录失败 {}：{e}", dir.display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("目录项读取失败：{e}"))?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)
                .map_err(|e| format!("metadata {} 失败：{e}", path.display()))?;
            if is_reparse_or_symlink(&meta) {
                return Err(format!(
                    "目录树含符号链接/reparse point：{}",
                    path.display()
                ));
            }
            if meta.is_dir() {
                stack.push(path);
            } else if !meta.is_file() {
                return Err(format!("目录树含非普通文件：{}", path.display()));
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRecord {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone)]
pub struct TreeScan {
    pub files: Vec<FileRecord>,
    pub dirs: Vec<String>,
}

fn rel_forward(path: &Path, root: &Path) -> Result<String, String> {
    let rel = path
        .strip_prefix(root)
        .map_err(|e| format!("strip_prefix 失败 {}：{e}", path.display()))?;
    Ok(rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect::<Vec<_>>()
        .join("/"))
}

pub fn scan_tree(root: &Path) -> Result<TreeScan, String> {
    let meta = fs::symlink_metadata(root)
        .map_err(|e| format!("扫描根目录失败 {}：{e}", root.display()))?;
    if is_reparse_or_symlink(&meta) || !meta.is_dir() {
        return Err(format!("扫描根目录非普通目录或含链接：{}", root.display()));
    }
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).map_err(|e| format!("read_dir {}: {e}", dir.display()))? {
            let entry = entry.map_err(|e| format!("dir entry: {e}"))?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path).map_err(|e| format!("metadata: {e}"))?;
            if is_reparse_or_symlink(&meta) {
                return Err(format!("含符号链接/reparse point：{}", path.display()));
            }
            if meta.is_dir() {
                dirs.push(rel_forward(&path, root)?);
                stack.push(path);
            } else if meta.is_file() {
                let rel = rel_forward(&path, root)?;
                let bytes = fs::read(&path)
                    .map_err(|e| format!("读取文件 {} 失败：{e}", path.display()))?;
                files.push(FileRecord {
                    path: rel,
                    bytes: bytes.len() as u64,
                    sha256: sha256_hex(&bytes),
                });
            } else {
                return Err(format!("含非普通文件：{}", path.display()));
            }
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    dirs.sort();
    Ok(TreeScan { files, dirs })
}

fn compare_file_records(
    actual: &[FileRecord],
    expected: &[(String, u64, String)],
) -> (usize, usize, usize) {
    let mut missing = 0usize;
    let mut extra = 0usize;
    let mut changed = 0usize;
    let mut idx_a = 0usize;
    let mut idx_e = 0usize;
    let mut exp_sorted = expected.to_vec();
    exp_sorted.sort_by(|a, b| a.0.cmp(&b.0));
    while idx_a < actual.len() || idx_e < exp_sorted.len() {
        if idx_a >= actual.len() {
            missing += exp_sorted.len() - idx_e;
            break;
        }
        if idx_e >= exp_sorted.len() {
            extra += actual.len() - idx_a;
            break;
        }
        let a = &actual[idx_a];
        let e = &exp_sorted[idx_e];
        if a.path == e.0 {
            if a.bytes != e.1 || a.sha256 != e.2 {
                changed += 1;
            }
            idx_a += 1;
            idx_e += 1;
        } else if a.path.as_str() < e.0.as_str() {
            extra += 1;
            idx_a += 1;
        } else {
            missing += 1;
            idx_e += 1;
        }
    }
    (missing, extra, changed)
}

fn tree_diff_text(actual: &[FileRecord], expected: &[(String, u64, String)]) -> String {
    let (missing, extra, changed) = compare_file_records(actual, expected);
    let exp_map: BTreeMap<&str, (u64, &str)> = expected
        .iter()
        .map(|(p, b, s)| (p.as_str(), (*b, s.as_str())))
        .collect();
    let act_map: BTreeMap<&str, &FileRecord> =
        actual.iter().map(|r| (r.path.as_str(), r)).collect();
    let mut examples = Vec::new();
    for (p, r) in &act_map {
        if examples.len() >= 5 {
            break;
        }
        match exp_map.get(p) {
            None => examples.push(format!("extra:{p}")),
            Some(&(b_v, s_v)) => {
                if r.bytes != b_v || r.sha256 != s_v {
                    examples.push(format!("changed:{p}"));
                }
            }
        }
    }
    for (p, _, _) in expected {
        if examples.len() >= 5 {
            break;
        }
        if !act_map.contains_key(p.as_str()) {
            examples.push(format!("missing:{p}"));
        }
    }
    format!(
        "missing={missing} extra={extra} changed={changed} examples=[{}]",
        examples.join(", ")
    )
}

fn is_mz_exe(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.is_file() || is_reparse_or_symlink(&meta) || meta.len() < 2 {
        return false;
    }
    let Ok(mut f) = fs::File::open(path) else {
        return false;
    };
    let mut head = [0u8; 2];
    f.read_exact(&mut head).is_ok() && &head == b"MZ"
}

pub fn is_safe_restore_target(target: &Path, paths: &Paths) -> Result<(), String> {
    if !target.is_absolute() {
        return Err(format!("目标路径不是绝对路径：{}", target.display()));
    }
    let t = resolve_abs_norm(target)?;
    let home = resolve_abs_norm(&paths.home)?;
    let state_dir = resolve_abs_norm(&paths.state_dir)?;
    let user_home = resolve_abs_norm(&lh_core::paths::user_home_dir())?;

    let t_comps = t.components().count();
    if t_comps <= 2 || t.parent().is_none() {
        return Err(format!(
            "拒绝以文件系统根/盘符根作为还原目标：{}",
            t.display()
        ));
    }
    let t_key = norm_cmp_key(&t);
    let home_key = norm_cmp_key(&home);
    if t_key == home_key {
        return Err(format!("拒绝以 KIMI_CODE_HOME 根作为还原目标：{t_key}"));
    }
    if t_key == format!("{home_key}/plugins") || t_key == format!("{home_key}/plugins/managed") {
        return Err(format!(
            "拒绝以 plugins 或 plugins/managed 目录作为还原目标：{t_key}"
        ));
    }
    if is_same_or_ancestor(&t, &home) {
        return Err(format!(
            "拒绝以 KIMI_CODE_HOME 本身或其祖先目录作为还原目标：{}",
            t.display()
        ));
    }
    if is_same_or_ancestor(&t, &state_dir) {
        return Err(format!(
            "拒绝以 lighthouse 状态目录或其祖先作为还原目标：{}",
            t.display()
        ));
    }
    if is_same_or_ancestor(&t, &user_home) {
        return Err(format!(
            "拒绝以用户 home 或其祖先目录作为还原目标：{}",
            t.display()
        ));
    }
    Ok(())
}

fn now_ms() -> i64 {
    lh_core::time_util::now_ms()
}

fn unique_sibling_dir(parent: &Path, prefix: &str) -> Result<PathBuf, String> {
    let pid = std::process::id();
    let base_ms = now_ms();
    for attempt in 0..1000u32 {
        let candidate = parent.join(format!(
            "{prefix}-{pid}-{}-{attempt}",
            base_ms + i64::from(attempt)
        ));
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("创建临时目录 {} 失败：{e}", candidate.display())),
        }
    }
    Err(format!("无法在 {} 分配唯一临时目录", parent.display()))
}

fn remove_dir_all_retry(path: &Path, attempts: usize, delay_ms: u64) -> bool {
    for i in 0..attempts.max(1) {
        match fs::remove_dir_all(path) {
            Ok(()) => return true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return true,
            Err(_) => {
                if !path.exists() {
                    return true;
                }
                if i + 1 < attempts {
                    thread::sleep(Duration::from_millis(delay_ms));
                }
            }
        }
    }
    !path.exists()
}

fn copy_tree(src_root: &Path, dst_root: &Path) -> Result<(), String> {
    fs::create_dir_all(dst_root)
        .map_err(|e| format!("创建目标根目录 {} 失败：{e}", dst_root.display()))?;
    let scan = scan_tree(src_root)?;
    for d in &scan.dirs {
        fs::create_dir_all(dst_root.join(d.replace('/', std::path::MAIN_SEPARATOR_STR)))
            .map_err(|e| format!("创建子目录 {d} 失败：{e}"))?;
    }
    for f in &scan.files {
        let rel_native = f.path.replace('/', std::path::MAIN_SEPARATOR_STR);
        let sp = src_root.join(&rel_native);
        let dp = dst_root.join(&rel_native);
        fs::copy(&sp, &dp)
            .map_err(|e| format!("复制 {} -> {} 失败：{e}", sp.display(), dp.display()))?;
        let src_bytes = fs::read(&sp).map_err(|e| format!("复读源文件失败：{e}"))?;
        let dst_bytes = fs::read(&dp).map_err(|e| format!("复读副本失败：{e}"))?;
        if src_bytes != dst_bytes || sha256_hex(&src_bytes) != f.sha256 {
            return Err(format!("复制后逐字节/sha 不一致：{}", f.path));
        }
    }
    Ok(())
}

fn move_entry_robust(src: &Path, dst: &Path) -> Result<(), String> {
    let mut last_err = String::new();
    for attempt in 0..5 {
        match fs::rename(src, dst) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = e.to_string();
                if attempt < 4 {
                    thread::sleep(Duration::from_millis(30));
                }
            }
        }
    }
    let meta = fs::symlink_metadata(src)
        .map_err(|e| format!("移动失败且源不可读 {}：{last_err}（{e}）", src.display()))?;
    if meta.is_dir() && !is_reparse_or_symlink(&meta) {
        fs::create_dir_all(dst)
            .map_err(|e| format!("在隔离区重建目录 {} 失败：{e}", dst.display()))?;
        let entries: Vec<PathBuf> = fs::read_dir(src)
            .map_err(|e| format!("读取目录 {} 失败：{e}", src.display()))?
            .map(|e| {
                e.map(|x| x.path())
                    .map_err(|err| format!("目录项错误：{err}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut errs = Vec::new();
        for child in entries {
            let name = child
                .file_name()
                .map(|n| n.to_os_string())
                .ok_or_else(|| format!("条目无文件名：{}", child.display()))?;
            if let Err(e) = move_entry_robust(&child, &dst.join(name)) {
                errs.push(e);
            }
        }
        if !errs.is_empty() {
            return Err(format!(
                "目录 {} 部分子项移动失败：{}",
                src.display(),
                errs.join("；")
            ));
        }
        finish_moved_dir_remove(fs::remove_dir(src), src, &last_err)
    } else {
        Err(format!("文件级 rename 失败 {}：{last_err}", src.display()))
    }
}

fn finish_moved_dir_remove(
    res: std::io::Result<()>,
    src: &Path,
    rename_err: &str,
) -> Result<(), String> {
    match res {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!(
            "移除已搬空的旧目录 {} 失败：{e}（rename 原因：{rename_err}）",
            src.display()
        )),
    }
}

fn move_children_into(from_dir: &Path, to_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(to_dir).map_err(|e| format!("目标目录 {} 不可写：{e}", to_dir.display()))?;
    let entries: Vec<PathBuf> = fs::read_dir(from_dir)
        .map_err(|e| format!("读取目录 {} 失败：{e}", from_dir.display()))?
        .map(|e| {
            e.map(|x| x.path())
                .map_err(|err| format!("目录项错误：{err}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    for src in entries {
        let name = src
            .file_name()
            .map(|n| n.to_os_string())
            .ok_or_else(|| format!("条目无文件名：{}", src.display()))?;
        let dst = to_dir.join(name);
        match fs::rename(&src, &dst) {
            Ok(()) => {}
            Err(rename_err) => {
                let meta = fs::symlink_metadata(&src).map_err(|e| e.to_string())?;
                if meta.is_dir() && !is_reparse_or_symlink(&meta) {
                    copy_tree(&src, &dst)?;
                    fs::remove_dir_all(&src).map_err(|e| {
                        format!(
                            "rename 失败后复制完成但清理源目录失败 {}：{e}（{rename_err}）",
                            src.display()
                        )
                    })?;
                } else {
                    return Err(format!(
                        "移动顶层条目 {} -> {} 失败：{rename_err}",
                        src.display(),
                        dst.display()
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Creates a backup bundle rooted at `backup_to`: `payload/` + `backup-manifest.json`.
/// On failure, removes everything this call wrote and restores `backup_to` to its prior
/// nonexistent or pre-existing empty state. Returns `(manifest_path, manifest_sha256, files)`.
pub fn create_backup_bundle(
    target: &Path,
    from_artifact: &Path,
    backup_to: &Path,
) -> Result<BackupBundleCreated, String> {
    check_root_not_reparse(target)?;
    ensure_no_symlink_tree(target)?;
    let target_version = {
        let text = fs::read_to_string(target.join("kimi.plugin.json"))
            .map_err(|e| format!("读取目标 kimi.plugin.json 失败：{e}"))?;
        let v: Value =
            serde_json::from_str(&text).map_err(|e| format!("目标 manifest JSON 解析失败：{e}"))?;
        if !v.is_object() {
            return Err("目标 kimi.plugin.json 不是 JSON 对象".to_string());
        }
        v.get("version")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "目标 manifest version 缺失或非字符串".to_string())?
            .to_string()
    };
    let source_target = forward_slashes(&canonical_abs(target)?);
    let from_artifact_abs = forward_slashes(&resolve_abs_norm(from_artifact)?);

    let (leaf_created, backup_norm) = prepare_backup_leaf(backup_to)?;

    let inner = (|| -> Result<BackupBundleCreated, String> {
        let payload_dir = backup_norm.join("payload");
        fs::create_dir(&payload_dir).map_err(|e| format!("创建 payload 目录失败：{e}"))?;
        copy_tree(target, &payload_dir)?;
        let payload_scan = scan_tree(&payload_dir)?;
        let target_scan = scan_tree(target)?;
        let expected_tuples: Vec<(String, u64, String)> = target_scan
            .files
            .iter()
            .map(|r| (r.path.clone(), r.bytes, r.sha256.clone()))
            .collect();
        if payload_scan.dirs != target_scan.dirs
            || compare_file_records(&payload_scan.files, &expected_tuples) != (0, 0, 0)
        {
            return Err(format!(
                "payload 备份与源目标树不一致：{}",
                tree_diff_text(&payload_scan.files, &expected_tuples)
            ));
        }
        let files_json: Vec<Value> = payload_scan
            .files
            .iter()
            .map(|r| json!({"path": r.path, "bytes": r.bytes, "sha256": r.sha256}))
            .collect();
        let manifest = json!({
            "kind": "lighthouse-plugin-backup",
            "format_version": 1,
            "created_at": now_ms(),
            "source_target": source_target,
            "from_artifact": from_artifact_abs,
            "target_original_version": target_version,
            "files": files_json,
        });
        let text = serde_json::to_string_pretty(&manifest)
            .map_err(|e| format!("序列化 backup-manifest 失败：{e}"))?;
        let manifest_text = format!("{text}\n");
        let manifest_path = backup_norm.join("backup-manifest.json");
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&manifest_path)
            .map_err(|e| format!("创建 backup-manifest.json 失败：{e}"))?;
        f.write_all(manifest_text.as_bytes())
            .map_err(|e| format!("写入 backup-manifest.json 失败：{e}"))?;
        f.flush()
            .map_err(|e| format!("flush backup-manifest 失败：{e}"))?;
        drop(f);

        let disk_manifest_bytes =
            fs::read(&manifest_path).map_err(|e| format!("回读 backup-manifest.json 失败：{e}"))?;
        let disk_manifest: Value = serde_json::from_str(
            std::str::from_utf8(&disk_manifest_bytes).map_err(|e| e.to_string())?,
        )
        .map_err(|e| format!("回读 backup-manifest JSON 失败：{e}"))?;
        let (manifest_files, _) = parse_manifest_files(&disk_manifest)?;
        let payload_rescan = scan_tree(&payload_dir)?;
        let exp_tuples: Vec<(String, u64, String)> = manifest_files
            .iter()
            .map(|m| (m.path.clone(), m.bytes, m.sha256.clone()))
            .collect();
        if compare_file_records(&payload_rescan.files, &exp_tuples) != (0, 0, 0)
            || exp_tuples != expected_tuples
        {
            return Err(format!(
                "落盘后 payload 复核与 manifest 不一致：{}",
                tree_diff_text(&payload_rescan.files, &exp_tuples)
            ));
        }
        let manifest_sha = sha256_hex(&disk_manifest_bytes);
        Ok((manifest_path, manifest_sha, expected_tuples))
    })();

    match inner {
        Ok(v) => Ok(v),
        Err(e) => {
            cleanup_backup_dir(&backup_norm, leaf_created);
            Err(e)
        }
    }
}

fn prepare_backup_leaf(backup_to: &Path) -> Result<(bool, PathBuf), String> {
    match fs::symlink_metadata(backup_to) {
        Ok(meta) => {
            if is_reparse_or_symlink(&meta) || !meta.is_dir() {
                return Err(format!(
                    "backup_to 已存在但不是普通目录（或为符号链接）：{}",
                    backup_to.display()
                ));
            }
            let mut it = fs::read_dir(backup_to).map_err(|e| format!("backup_to 读取失败：{e}"))?;
            if it.next().is_some() {
                return Err(format!(
                    "backup_to 已存在且非空，拒绝写入：{}",
                    backup_to.display()
                ));
            }
            Ok((false, canonical_abs(backup_to)?))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let abs_input = if backup_to.is_absolute() {
                backup_to.to_path_buf()
            } else {
                std::env::current_dir()
                    .map_err(|e| e.to_string())?
                    .join(backup_to)
            };
            let abs_lex = lexical_clean(&abs_input);
            let parent = abs_lex
                .parent()
                .ok_or_else(|| format!("backup_to 无父目录：{}", backup_to.display()))?;
            let leaf_ok = abs_lex.file_name().map(|n| !n.is_empty()).unwrap_or(false);
            if !leaf_ok {
                return Err(format!("backup_to 叶名非法：{}", backup_to.display()));
            }
            let pmeta = fs::symlink_metadata(parent)
                .map_err(|e| format!("backup_to 父目录不存在：{}（{e}）", parent.display()))?;
            if is_reparse_or_symlink(&pmeta) || !pmeta.is_dir() {
                return Err(format!(
                    "backup_to 父目录不是普通目录：{}",
                    parent.display()
                ));
            }
            fs::create_dir(&abs_lex)
                .map_err(|e| format!("创建 backup_to 叶子目录失败 {}：{e}", abs_lex.display()))?;
            Ok((true, canonical_abs(&abs_lex)?))
        }
        Err(e) => Err(format!("backup_to 元数据读取失败：{e}")),
    }
}

fn cleanup_backup_dir(backup_norm: &Path, leaf_created: bool) {
    let payload = backup_norm.join("payload");
    let _ = remove_dir_all_retry(&payload, 5, 40);
    let _ = fs::remove_file(backup_norm.join("backup-manifest.json"));
    let _ = fs::remove_file(backup_norm.join("deploy-receipt.json"));
    if leaf_created {
        let _ = remove_dir_all_retry(backup_norm, 5, 40);
    }
}

fn restore_target_from_payload(
    target: &Path,
    payload_dir: &Path,
    expected_files: &[(String, u64, String)],
) -> RestoreOutcome {
    match restore_inner(target, payload_dir, expected_files) {
        Ok((verified, count, pending, detail)) => RestoreOutcome {
            restore_verified: verified,
            restored_file_count: count,
            quarantine_cleanup_pending: pending,
            detail,
        },
        Err(e) => RestoreOutcome {
            restore_verified: false,
            restored_file_count: 0,
            quarantine_cleanup_pending: Vec::new(),
            detail: e,
        },
    }
}

struct RestoreOutcome {
    restore_verified: bool,
    restored_file_count: u64,
    quarantine_cleanup_pending: Vec<String>,
    detail: String,
}

fn restore_inner(
    target: &Path,
    payload_dir: &Path,
    expected_files: &[(String, u64, String)],
) -> Result<RestoreInnerOk, String> {
    let parent = target
        .parent()
        .ok_or_else(|| format!("target 无父目录：{}", target.display()))?
        .to_path_buf();
    let payload_scan = scan_tree(payload_dir)?;
    let mut exp_tuples: Vec<(String, u64, String)> = payload_scan
        .files
        .iter()
        .map(|r| (r.path.clone(), r.bytes, r.sha256.clone()))
        .collect();
    exp_tuples.sort_by(|a, b| a.0.cmp(&b.0));
    let mut exp_sorted = expected_files.to_vec();
    exp_sorted.sort_by(|a, b| a.0.cmp(&b.0));
    if exp_tuples != exp_sorted {
        return Err("payload 当前内容与 expected_files 不一致，拒绝继续还原".to_string());
    }

    let staging = unique_sibling_dir(&parent, ".lh-restore-stage")?;
    if let Err(e) = copy_tree(payload_dir, &staging) {
        let _ = remove_dir_all_retry(&staging, 5, 40);
        return Ok((
            false,
            0,
            Vec::new(),
            format!("staging 复制失败（target 未动）：{e}"),
        ));
    }
    let stage_scan = match scan_tree(&staging) {
        Ok(s) => s,
        Err(e) => {
            let _ = remove_dir_all_retry(&staging, 5, 40);
            return Ok((
                false,
                0,
                Vec::new(),
                format!("staging 扫描失败（target 未动）：{e}"),
            ));
        }
    };
    if compare_file_records(&stage_scan.files, &exp_tuples) != (0, 0, 0) {
        let detail = format!(
            "staging 与 payload 不一致：{}",
            tree_diff_text(&stage_scan.files, &exp_tuples)
        );
        let _ = remove_dir_all_retry(&staging, 5, 40);
        return Ok((false, 0, Vec::new(), detail));
    }

    let quarantine = match unique_sibling_dir(&parent, ".lh-rollback-quarantine") {
        Ok(q) => q,
        Err(e) => {
            let _ = remove_dir_all_retry(&staging, 5, 40);
            return Ok((false, 0, Vec::new(), e));
        }
    };

    let mut notes: Vec<String> = Vec::new();
    let target_entries: Vec<PathBuf> = match fs::read_dir(target) {
        Ok(it) => it.filter_map(|e| e.ok().map(|x| x.path())).collect(),
        Err(e) => {
            notes.push(format!("读取 target 顶层失败：{e}"));
            Vec::new()
        }
    };
    for entry in target_entries {
        if let Some(name) = entry.file_name()
            && let Err(e) = move_entry_robust(&entry, &quarantine.join(name))
        {
            notes.push(format!("移旧入隔离失败：{e}"));
        }
    }
    if let Err(e) = move_children_into(&staging, target) {
        notes.push(format!("从 staging 移入新内容出现错误：{e}"));
    }
    let _ = remove_dir_all_retry(&staging, 5, 40);

    // Remove any extra files left in target that are not part of payload, then empty extra dirs.
    if let Ok(cur_scan) = scan_tree(target) {
        let exp_paths: std::collections::BTreeSet<&str> =
            exp_tuples.iter().map(|(p, _, _)| p.as_str()).collect();
        for f in &cur_scan.files {
            if !exp_paths.contains(f.path.as_str()) {
                let src = target.join(f.path.replace('/', std::path::MAIN_SEPARATOR_STR));
                let dst = quarantine.join(format!("extra-{}", f.path.replace('/', "__")));
                if fs::rename(&src, &dst).is_err() {
                    let _ = fs::remove_file(&src);
                }
            }
        }
        if let Ok(after_files) = scan_tree(target) {
            let mut extra_dirs: Vec<&String> = after_files
                .dirs
                .iter()
                .filter(|d| !payload_scan.dirs.contains(*d))
                .collect();
            extra_dirs.sort_by_key(|d| std::cmp::Reverse(d.len()));
            for d in extra_dirs {
                if let Err(e) =
                    fs::remove_dir(target.join(d.replace('/', std::path::MAIN_SEPARATOR_STR)))
                {
                    notes.push(format!("清理多余空目录 {d} 失败：{e}"));
                }
            }
        }
    }

    let verify_scan = scan_tree(target);
    let (verified, restored_count, mut detail) = match verify_scan {
        Ok(s) => {
            let cmp = compare_file_records(&s.files, &exp_tuples);
            let dirs_ok = s.dirs == payload_scan.dirs;
            let ok = cmp == (0, 0, 0) && dirs_ok;
            let mut d = format!(
                "还原核对：{}，dirs_equal={}，期望文件数={}",
                tree_diff_text(&s.files, &exp_tuples),
                dirs_ok,
                exp_tuples.len()
            );
            if !notes.is_empty() {
                d.push_str(&format!("；过程备注：{}", notes.join(" | ")));
            }
            let cnt = if ok {
                s.files.len() as u64
            } else {
                s.files
                    .iter()
                    .filter(|f| exp_tuples.iter().any(|e| e.0 == f.path))
                    .count() as u64
            };
            (ok, cnt, d)
        }
        Err(e) => (false, 0, format!("还原后扫描 target 失败：{e}")),
    };

    let mut pending = Vec::new();
    if !remove_dir_all_retry(&quarantine, 6, 50) {
        pending.push(forward_slashes(&quarantine));
    }
    if !remove_dir_all_retry(&staging, 3, 30) {
        pending.push(forward_slashes(&staging));
    }
    if !notes.is_empty() && !verified {
        detail.push_str("（详见备注）");
    }
    pending.sort();
    pending.dedup();
    Ok((verified, restored_count, pending, detail))
}

fn resolve_inside_package(root_canon: &Path, rel_slash: &str) -> Result<PathBuf, String> {
    if rel_slash.is_empty() || rel_slash.starts_with('/') || rel_slash.contains('\\') {
        return Err(format!("相对路径格式非法：{rel_slash}"));
    }
    let mut p = root_canon.to_path_buf();
    for seg in rel_slash.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." || seg.contains(':') {
            return Err(format!("相对路径含非法分段：{rel_slash}"));
        }
        p.push(seg);
    }
    Ok(p)
}

fn resolve_hook_exe(root_canon: &Path, cmd: &str) -> Result<PathBuf, String> {
    let raw_tok = cmd
        .split_whitespace()
        .next()
        .ok_or_else(|| "hook command 为空".to_string())?;
    let token = if raw_tok.starts_with('"') && raw_tok.ends_with('"') && raw_tok.len() >= 2 {
        &raw_tok[1..raw_tok.len() - 1]
    } else {
        raw_tok
    };
    let rel_part = if let Some(rest) = token.strip_prefix(".\\bin\\") {
        rest.replace('\\', "/")
    } else if let Some(rest) = token.strip_prefix("%KIMI_PLUGIN_ROOT%") {
        let trimmed = rest.trim_start_matches(['\\', '/']);
        if trimmed.is_empty() {
            return Err(format!("hook 命令未指向具体 exe：{cmd}"));
        }
        trimmed.replace('\\', "/")
    } else {
        return Err(format!("hook command 首 token 前缀不支持：{token}"));
    };
    let rel_with_bin = if rel_part.starts_with("bin/") {
        rel_part
    } else if token.starts_with(".\\bin\\") {
        format!("bin/{rel_part}")
    } else {
        rel_part
    };
    let joined = resolve_inside_package(root_canon, &rel_with_bin)?;
    if !joined.exists() {
        return Err(format!("hook exe 不存在：{}", joined.display()));
    }
    let canon = canonical_abs(&joined)?;
    if !is_same_or_ancestor(root_canon, &canon) {
        return Err(format!("hook exe 越出包目录：{}", canon.display()));
    }
    let name_ok = canon
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase().ends_with(".exe"))
        .unwrap_or(false);
    if !name_ok || !is_mz_exe(&canon) {
        return Err(format!(
            "hook exe 非 .exe 或非 MZ 可执行文件：{}",
            canon.display()
        ));
    }
    Ok(canon)
}

fn verify_candidate_extra(root: &Path, manifest: &Value) -> Result<(), String> {
    let root_canon = canonical_abs(root)?;
    let bin_dir = root_canon.join("bin");
    let bmeta = fs::symlink_metadata(&bin_dir).map_err(|e| format!("bin/ 不可读：{e}"))?;
    if !bmeta.is_dir() || is_reparse_or_symlink(&bmeta) {
        return Err("候选包 bin/ 缺失或非目录".to_string());
    }
    let mut names: Vec<String> = Vec::new();
    for entry in fs::read_dir(&bin_dir).map_err(|e| format!("bin/ 读取失败：{e}"))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let ft = fs::symlink_metadata(entry.path()).map_err(|e| e.to_string())?;
        if !ft.is_file() || is_reparse_or_symlink(&ft) {
            return Err(format!(
                "bin/ 含非普通文件或子目录：{}",
                entry.path().display()
            ));
        }
        names.push(entry.file_name().to_string_lossy().to_string());
    }
    names.sort();
    let mut expected = vec![
        "lighthouse-mcp.exe".to_string(),
        "lighthouse-tool.exe".to_string(),
    ];
    expected.sort();
    if names != expected {
        return Err(format!(
            "bin/ 直接子文件集合必须精确为 2 个 exe：实测 {names:?}"
        ));
    }
    for name in &expected {
        if !is_mz_exe(&bin_dir.join(name)) {
            return Err(format!("bin/{name} 为空或非 MZ 可执行文件"));
        }
    }

    let servers = manifest
        .get("mcpServers")
        .and_then(Value::as_object)
        .filter(|m| !m.is_empty())
        .ok_or_else(|| "mcpServers 必须为非空对象".to_string())?;
    for (name, server) in servers {
        let cmd = server
            .get("command")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("mcpServers.{name}.command 非字符串"))?;
        let Some(rel) = cmd.strip_prefix("./") else {
            return Err(format!("mcpServers.{name}.command 不以 ./ 开头：{cmd}"));
        };
        let target = resolve_inside_package(&root_canon, rel)?;
        if !target.exists() {
            return Err(format!("mcpServers.{name}.command 目标不存在：{cmd}"));
        }
        let canon = canonical_abs(&target)?;
        if !is_same_or_ancestor(&root_canon, &canon) || !is_mz_exe(&canon) {
            return Err(format!(
                "mcpServers.{name}.command 目标非包内 MZ 文件：{cmd}"
            ));
        }
        if let Some(args_v) = server.get("args") {
            let arr = args_v
                .as_array()
                .ok_or_else(|| format!("mcpServers.{name}.args 存在时必须是数组"))?;
            for a in arr {
                let s = a
                    .as_str()
                    .ok_or_else(|| format!("mcpServers.{name}.args 元素必须为字符串"))?;
                let low = s.to_ascii_lowercase();
                if low.contains(".mjs") || low.contains(".js") || contains_word_node_ci(s) {
                    return Err(format!(
                        "mcpServers.{name}.args 含脚本运行时或脚本文件参数：{s}"
                    ));
                }
            }
        }
    }

    let hooks = manifest
        .get("hooks")
        .and_then(Value::as_array)
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "hooks 必须为非空数组".to_string())?;
    for (idx, h) in hooks.iter().enumerate() {
        let cmd = h
            .get("command")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("hooks[{idx}].command 非字符串"))?;
        resolve_hook_exe(&root_canon, cmd).map_err(|e| format!("hooks[{idx}] 预检失败：{e}"))?;
    }

    let cmd_dir = root_canon.join("commands");
    let cmeta = fs::symlink_metadata(&cmd_dir).map_err(|e| format!("commands/ 不可读：{e}"))?;
    if !cmeta.is_dir() || is_reparse_or_symlink(&cmeta) {
        return Err("候选包 commands/ 不是目录".to_string());
    }
    Ok(())
}

struct DeployBuilder {
    ok: bool,
    stage: String,
    target: String,
    from: String,
    backup_dir: String,
    backup_manifest_sha256: Option<String>,
    audit_pass: Option<u64>,
    audit_fail: Option<u64>,
    mcp_smoke_ok: bool,
    mcp_tool_count: Option<u64>,
    selftest_pass: Option<u64>,
    selftest_fail: Option<u64>,
    selftest_tail: Option<String>,
    rolled_back: bool,
    restore_verified: Option<bool>,
    restart_required: bool,
    quarantine_cleanup_pending: Vec<String>,
    error: Option<String>,
}

impl DeployBuilder {
    fn to_json(&self) -> Value {
        json!({
            "kind": "lighthouse-deploy-receipt",
            "format_version": 1,
            "ok": self.ok,
            "stage": self.stage,
            "target": self.target,
            "from": self.from,
            "backup_dir": self.backup_dir,
            "backup_manifest_sha256": self.backup_manifest_sha256,
            "audit_pass": self.audit_pass,
            "audit_fail": self.audit_fail,
            "mcp_smoke_ok": self.mcp_smoke_ok,
            "mcp_tool_count": self.mcp_tool_count,
            "selftest_pass": self.selftest_pass,
            "selftest_fail": self.selftest_fail,
            "selftest_tail": self.selftest_tail,
            "rolled_back": self.rolled_back,
            "restore_verified": self.restore_verified,
            "restart_required": self.restart_required,
            "host_reloaded": false,
            "quarantine_cleanup_pending": self.quarantine_cleanup_pending,
            "error": self.error,
        })
    }
}

fn tail_chars(text: &str, max_chars: usize) -> String {
    let rev: Vec<char> = text.chars().rev().take(max_chars).collect();
    rev.into_iter().rev().collect()
}

fn clean_child_env(cmd: &mut Command, home: &Path) {
    cmd.env("KIMI_CODE_HOME", home)
        .env("LIGHTHOUSE_NO_CLIPBOARD", "1");
    for k in EVIDENCE_ENV_VARS {
        cmd.env_remove(k);
    }
}

fn mcp_smoke_check(target: &Path) -> Result<u64, String> {
    let manifest_text = fs::read_to_string(target.join("kimi.plugin.json"))
        .map_err(|e| format!("读取 target manifest 失败：{e}"))?;
    let manifest: Value =
        serde_json::from_str(&manifest_text).map_err(|e| format!("manifest JSON 失败：{e}"))?;
    let servers = manifest
        .get("mcpServers")
        .and_then(Value::as_object)
        .filter(|m| !m.is_empty())
        .ok_or_else(|| "mcpServers 为空".to_string())?;
    let server: &Value = match servers.get("lighthouse-assistant") {
        Some(v) => v,
        None => servers
            .iter()
            .next()
            .map(|(_, v)| v)
            .ok_or_else(|| "mcpServers 无可用项".to_string())?,
    };
    let cmd_str = server
        .get("command")
        .and_then(Value::as_str)
        .ok_or_else(|| "mcp command 非字符串".to_string())?;
    let Some(rel) = cmd_str.strip_prefix("./") else {
        return Err(format!("mcp command 不以 ./ 开头：{cmd_str}"));
    };
    let exe = target.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
    if !is_mz_exe(&exe) {
        return Err(format!("mcp exe 不存在或非 MZ：{}", exe.display()));
    }
    let mut args: Vec<String> = Vec::new();
    if let Some(arr) = server.get("args").and_then(Value::as_array) {
        for a in arr {
            args.push(
                a.as_str()
                    .ok_or_else(|| "mcp args 含非字符串".to_string())?
                    .to_string(),
            );
        }
    }

    let base_tmp = std::env::temp_dir();
    let home = unique_sibling_dir(&base_tmp, "lh-deploy-mcp-home")?;
    let cwd = match unique_sibling_dir(&base_tmp, "lh-deploy-mcp-cwd") {
        Ok(d) => d,
        Err(e) => {
            if !remove_dir_all_retry(&home, 3, 30) {
                eprintln!(
                    "警告：自检/冒烟临时 home 目录清理未完成：{}",
                    home.display()
                );
            }
            return Err(e);
        }
    };

    let input = concat!(
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2024-11-05\",\"capabilities\":{},\"clientInfo\":{\"name\":\"lh-deploy-check\",\"version\":\"1\"}}}\n",
        "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\",\"params\":{}}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\",\"params\":{}}\n"
    )
    .as_bytes()
    .to_vec();

    let mut cmd = Command::new(&exe);
    cmd.args(&args).current_dir(&cwd);
    clean_child_env(&mut cmd, &home);
    let run_res = run_child_bounded(
        &mut cmd,
        StdinMode::WriteThenClose(input),
        Duration::from_secs(MCP_SMOKE_TIMEOUT_SECS),
    );
    if !remove_dir_all_retry(&home, 5, 50) {
        eprintln!(
            "警告：自检/冒烟临时 home 目录清理未完成：{}",
            home.display()
        );
    }
    if !remove_dir_all_retry(&cwd, 5, 50) {
        eprintln!("警告：自检/冒烟临时 cwd 目录清理未完成：{}", cwd.display());
    }
    let out = run_res.map_err(|e| format!("MCP smoke 启动子进程失败：{e}"))?;

    if out.timed_out {
        return Err(format!(
            "MCP smoke 超时 {}s 已终止子进程",
            MCP_SMOKE_TIMEOUT_SECS
        ));
    }
    if out.exit_code != Some(0) {
        return Err(format!(
            "MCP smoke 退出码 {:?}，stderr：{}",
            out.exit_code,
            tail_chars(&String::from_utf8_lossy(&out.stderr), 300)
        ));
    }
    let stdout_str =
        std::str::from_utf8(&out.stdout).map_err(|e| format!("MCP stdout 非 UTF-8：{e}"))?;
    let mut resp1: Option<Value> = None;
    let mut resp2: Option<Value> = None;
    for line in stdout_str.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let v: Value = serde_json::from_str(t)
            .map_err(|e| format!("MCP stdout 含非 JSON 行（{e}）：{}", tail_chars(t, 120)))?;
        if v.get("id").and_then(Value::as_u64) == Some(1) {
            resp1 = Some(v);
        } else if v.get("id").and_then(Value::as_u64) == Some(2) {
            resp2 = Some(v);
        }
    }
    let r1 = resp1.ok_or_else(|| "MCP smoke 未收到 id=1 响应".to_string())?;
    let r2 = resp2.ok_or_else(|| "MCP smoke 未收到 id=2 响应".to_string())?;
    let name_ok = r1
        .get("result")
        .and_then(|r| r.get("serverInfo"))
        .and_then(|s| s.get("name"))
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty());
    let ver_ok = r1
        .get("result")
        .and_then(|r| r.get("serverInfo"))
        .and_then(|s| s.get("version"))
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty());
    if !name_ok || !ver_ok {
        return Err(format!("MCP initialize serverInfo 不完整：{r1}"));
    }
    let tools = r2
        .get("result")
        .and_then(|r| r.get("tools"))
        .and_then(Value::as_array)
        .ok_or_else(|| format!("MCP tools/list 缺少 result.tools 数组：{r2}"))?;
    if tools.is_empty()
        || !tools
            .iter()
            .all(|t| t.get("name").and_then(Value::as_str).is_some())
    {
        return Err("MCP tools 为空或存在缺 name 的条目".to_string());
    }
    Ok(tools.len() as u64)
}

struct SelftestCheck {
    pass: Option<u64>,
    fail: Option<u64>,
    tail: String,
    error: Option<String>,
}

fn selftest_check(target: &Path) -> SelftestCheck {
    let tool_exe = target.join("bin").join("lighthouse-tool.exe");
    let base_tmp = std::env::temp_dir();
    let home = match unique_sibling_dir(&base_tmp, "lh-deploy-st-home") {
        Ok(d) => d,
        Err(e) => {
            return SelftestCheck {
                pass: None,
                fail: None,
                tail: String::new(),
                error: Some(e),
            };
        }
    };
    let cwd = match unique_sibling_dir(&base_tmp, "lh-deploy-st-cwd") {
        Ok(d) => d,
        Err(e) => {
            if !remove_dir_all_retry(&home, 3, 30) {
                eprintln!(
                    "警告：自检/冒烟临时 home 目录清理未完成：{}",
                    home.display()
                );
            }
            return SelftestCheck {
                pass: None,
                fail: None,
                tail: String::new(),
                error: Some(e),
            };
        }
    };

    let mut cmd = Command::new(&tool_exe);
    cmd.arg("selftest").current_dir(&cwd);
    clean_child_env(&mut cmd, &home);
    let run_res = run_child_bounded(
        &mut cmd,
        StdinMode::Null,
        Duration::from_secs(SELFTEST_TIMEOUT_SECS),
    );
    if !remove_dir_all_retry(&home, 5, 50) {
        eprintln!(
            "警告：自检/冒烟临时 home 目录清理未完成：{}",
            home.display()
        );
    }
    if !remove_dir_all_retry(&cwd, 5, 50) {
        eprintln!("警告：自检/冒烟临时 cwd 目录清理未完成：{}", cwd.display());
    }
    let out = match run_res {
        Ok(o) => o,
        Err(e) => {
            return SelftestCheck {
                pass: None,
                fail: None,
                tail: String::new(),
                error: Some(format!("selftest 子进程启动失败：{e}")),
            };
        }
    };

    let stdout_s = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr_s = String::from_utf8_lossy(&out.stderr).into_owned();
    let mut combined = stdout_s.clone();
    if !stderr_s.is_empty() {
        combined.push('\n');
        combined.push_str(&stderr_s);
    }
    let tail = tail_chars(combined.trim(), 500);

    let result_lines: Vec<&str> = stdout_s
        .lines()
        .filter(|l| l.trim().starts_with("结果："))
        .collect();
    let mut parsed_summary: Option<(u64, u64)> = None;
    let mut parse_note = String::new();
    if result_lines.len() == 1 {
        let t = result_lines[0].trim();
        if let Some(rest) = t.strip_prefix("结果：PASS ") {
            if let Some((p_s, f_s)) = rest.split_once(" / FAIL ") {
                match (p_s.parse::<u64>(), f_s.parse::<u64>()) {
                    (Ok(p), Ok(f)) => parsed_summary = Some((p, f)),
                    _ => parse_note = "汇总行数字解析失败".to_string(),
                }
            } else {
                parse_note = "汇总行缺少 / FAIL 分隔".to_string();
            }
        } else {
            parse_note = "汇总行不是 结果：PASS 开头".to_string();
        }
    } else {
        parse_note = format!("汇总行数量={}（应为 1）", result_lines.len());
    }

    match (out.timed_out, out.exit_code, parsed_summary) {
        (false, Some(0), Some((p, f))) if p > 0 && f == 0 => SelftestCheck {
            pass: Some(p),
            fail: Some(f),
            tail,
            error: None,
        },
        (timed_out, code, summary) => {
            let summary_desc = match summary {
                Some((p, f)) => format!("解析汇总 pass={p} fail={f}"),
                None => parse_note,
            };
            SelftestCheck {
                pass: summary.map(|x| x.0),
                fail: summary.map(|x| x.1),
                tail: tail.clone(),
                error: Some(format!(
                    "selftest 自检失败：timed_out={timed_out} exit_code={code:?} {summary_desc}；输出尾部：{tail}"
                )),
            }
        }
    }
}

fn write_deploy_receipt_to<W: std::io::Write>(mut w: W, receipt: &Value) -> Result<(), String> {
    let s = serde_json::to_string_pretty(receipt)
        .map_err(|e| format!("序列化 deploy-receipt 失败：{e}"))?;
    w.write_all(format!("{s}\n").as_bytes())
        .map_err(|e| format!("write_all deploy-receipt.json 失败：{e}"))?;
    w.flush()
        .map_err(|e| format!("flush deploy-receipt.json 失败：{e}"))?;
    Ok(())
}

fn write_deploy_receipt_file(backup_norm: &Path, receipt: &Value) -> Result<(), String> {
    let p = backup_norm.join("deploy-receipt.json");
    let mut f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&p)
        .map_err(|e| format!("打开 deploy-receipt.json 失败 {}：{e}", p.display()))?;
    write_deploy_receipt_to(&mut f, receipt)
}

fn receipt_result_from_write(
    base_receipt: Value,
    base_ok: bool,
    base_err: Option<&str>,
    wr: Result<(), String>,
) -> (i32, Value) {
    match wr {
        Ok(()) => (if base_ok { 0 } else { 1 }, base_receipt),
        Err(e) => {
            let mut v = base_receipt;
            let err_text = match base_err.filter(|s| !s.is_empty()) {
                Some(orig) => format!("{orig}；回执落盘失败：{e}"),
                None => format!("deploy-receipt.json 落盘失败：{e}"),
            };
            if let Some(map) = v.as_object_mut() {
                map.insert("ok".into(), Value::Bool(false));
                map.insert("receipt_file_error".into(), Value::String(e));
                map.insert("error".into(), Value::String(err_text));
            }
            (1, v)
        }
    }
}

// 目标替换与自检已完成，回执落盘失败不反向破坏已验证目标（不触发额外 restore）；
// 但经 receipt_result_from_write 统一返回退出码 1、ok:false，并在 JSON 写明 receipt_file_error/error。
fn finish_with_receipt_file(b: &DeployBuilder, backup_norm: &Path) -> (i32, Value) {
    let base = b.to_json();
    let wr = write_deploy_receipt_file(backup_norm, &base);
    receipt_result_from_write(base, b.ok, b.error.as_deref(), wr)
}

fn verify_tree_dirs_and_files(
    scan: &TreeScan,
    expected_files: &[(String, u64, String)],
    expected_dirs: &[String],
) -> Result<(), String> {
    if compare_file_records(&scan.files, expected_files) != (0, 0, 0) {
        return Err(tree_diff_text(&scan.files, expected_files));
    }
    if scan.dirs.as_slice() != expected_dirs {
        return Err(format!(
            "目录集合不一致：实际 dirs={:?}，候选 dirs={:?}",
            scan.dirs, expected_dirs
        ));
    }
    Ok(())
}

fn execute_deploy(opts: &DeployOptions) -> (i32, Value) {
    let paths = Paths::from_env();
    let default_target = paths
        .home
        .join("plugins")
        .join("managed")
        .join("lighthouse");
    let target_arg = opts.target.clone().unwrap_or(default_target);
    let from_raw_disp = forward_slashes(&opts.from);
    let backup_raw_disp = forward_slashes(&opts.backup_to);
    let target_raw_disp = forward_slashes(&target_arg);

    let mut b = DeployBuilder {
        ok: false,
        stage: "preflight".to_string(),
        target: target_raw_disp,
        from: from_raw_disp,
        backup_dir: backup_raw_disp,
        backup_manifest_sha256: None,
        audit_pass: None,
        audit_fail: None,
        mcp_smoke_ok: false,
        mcp_tool_count: None,
        selftest_pass: None,
        selftest_fail: None,
        selftest_tail: None,
        rolled_back: false,
        restore_verified: None,
        restart_required: false,
        quarantine_cleanup_pending: Vec::new(),
        error: None,
    };

    // ---- Stage 1: read-only preflight ----
    let preflight = (|| -> Result<DeployPreflightOk, String> {
        check_root_not_reparse(&opts.from)?;
        ensure_no_symlink_tree(&opts.from)?;
        let from_canon = canonical_abs(&opts.from)?;

        check_root_not_reparse(&target_arg)?;
        ensure_no_symlink_tree(&target_arg)?;
        let target_canon = canonical_abs(&target_arg)?;
        if target_canon.components().count() <= 2 {
            return Err("target 不能是文件系统根/盘符根".to_string());
        }
        let t_manifest_text = fs::read_to_string(target_canon.join("kimi.plugin.json"))
            .map_err(|e| format!("target/kimi.plugin.json 缺失或不可读：{e}"))?;
        let t_manifest: Value = serde_json::from_str(&t_manifest_text)
            .map_err(|e| format!("target/kimi.plugin.json JSON 解析失败：{e}"))?;
        if !t_manifest.is_object() {
            return Err("target/kimi.plugin.json 不是 JSON 对象".to_string());
        }

        if fs::symlink_metadata(&opts.backup_to).is_ok() {
            check_root_not_reparse(&opts.backup_to)?;
        }
        let backup_norm = resolve_abs_norm(&opts.backup_to)?;
        if let Ok(meta) = fs::symlink_metadata(&backup_norm) {
            if is_reparse_or_symlink(&meta) || !meta.is_dir() {
                return Err(format!(
                    "backup_to 已存在但不是普通目录：{}",
                    backup_norm.display()
                ));
            }
            let mut it =
                fs::read_dir(&backup_norm).map_err(|e| format!("backup_to 读取失败：{e}"))?;
            if it.next().is_some() {
                return Err(format!("backup_to 已存在且非空：{}", backup_norm.display()));
            }
        } else {
            let abs_lex = lexical_clean(
                &std::env::current_dir()
                    .map_err(|e| e.to_string())?
                    .join(&opts.backup_to),
            );
            let parent = abs_lex
                .parent()
                .ok_or_else(|| format!("backup_to 无父目录：{}", abs_lex.display()))?;
            let leaf_ok = abs_lex
                .file_name()
                .map(|n| n != "." && n != ".." && !n.is_empty())
                .unwrap_or(false);
            if !leaf_ok {
                return Err(format!("backup_to 叶名非法：{}", abs_lex.display()));
            }
            let pmeta = fs::symlink_metadata(parent)
                .map_err(|e| format!("backup_to 父目录不存在：{}（{e}）", parent.display()))?;
            if is_reparse_or_symlink(&pmeta) || !pmeta.is_dir() {
                return Err(format!(
                    "backup_to 父目录不是普通目录：{}",
                    parent.display()
                ));
            }
        }

        if paths_overlap(&from_canon, &target_canon) {
            return Err("--from 与 --target 路径重叠或相同".to_string());
        }
        if paths_overlap(&from_canon, &backup_norm) {
            return Err("--from 与 --backup-to 路径重叠或相同".to_string());
        }
        if paths_overlap(&target_canon, &backup_norm) {
            return Err("--target 与 --backup-to 路径重叠或相同".to_string());
        }

        let manifest_text = fs::read_to_string(from_canon.join("kimi.plugin.json"))
            .map_err(|e| format!("候选包 kimi.plugin.json 不可读：{e}"))?;
        let manifest: Value = serde_json::from_str(&manifest_text)
            .map_err(|e| format!("候选包 kimi.plugin.json JSON 解析失败：{e}"))?;
        let audit = audit_no_node(&from_canon);
        b.audit_pass = Some(audit.pass as u64);
        b.audit_fail = Some(audit.fail as u64);
        if audit.fail != 0 || audit.pass != 7 {
            return Err(format!(
                "候选包 audit-no-node 未达 7/7：pass={} fail={}",
                audit.pass, audit.fail
            ));
        }
        verify_candidate_extra(&from_canon, &manifest)?;

        let c_scan = scan_tree(&from_canon)?;
        let c_files: Vec<(String, u64, String)> = c_scan
            .files
            .iter()
            .map(|r| (r.path.clone(), r.bytes, r.sha256.clone()))
            .collect();
        let c_dirs = c_scan.dirs.clone();
        Ok((from_canon, target_canon, backup_norm, c_files, c_dirs))
    })();

    let (from_canon, target_canon, backup_norm, candidate_files, candidate_dirs) = match preflight {
        Ok(v) => v,
        Err(e) => {
            b.error = Some(e);
            let v = b.to_json();
            return (1, v);
        }
    };
    b.target = forward_slashes(&target_canon);
    b.from = forward_slashes(&from_canon);
    b.backup_dir = forward_slashes(&backup_norm);

    // ---- Stage 2: backup ----
    b.stage = "backup".to_string();
    let backup_leaf_pre_existed = backup_norm.exists();
    let (_manifest_path, manifest_sha, expected_files) =
        match create_backup_bundle(&target_canon, &from_canon, &backup_norm) {
            Ok(v) => v,
            Err(e) => {
                b.error = Some(e);
                let v = b.to_json();
                return (1, v);
            }
        };
    b.backup_manifest_sha256 = Some(manifest_sha);

    // ---- Stage 3: same-volume staging ----
    b.stage = "staging".to_string();
    let parent = match target_canon.parent() {
        Some(p) => p.to_path_buf(),
        None => {
            cleanup_backup_dir(&backup_norm, !backup_leaf_pre_existed);
            b.stage = "replace".to_string();
            b.error = Some("target 无父目录，无法同卷暂存".to_string());
            let v = b.to_json();
            return (1, v);
        }
    };
    let staging = match unique_sibling_dir(&parent, ".lh-deploy-stage") {
        Ok(s) => s,
        Err(e) => {
            cleanup_backup_dir(&backup_norm, !backup_leaf_pre_existed);
            b.stage = "replace".to_string();
            b.error = Some(e);
            let v = b.to_json();
            return (1, v);
        }
    };

    let stage3_prep = (|| -> Result<(), String> {
        copy_tree(&from_canon, &staging)?;
        let s_scan = scan_tree(&staging)?;
        if let Err(e) = verify_tree_dirs_and_files(&s_scan, &candidate_files, &candidate_dirs) {
            return Err(format!("staging 与候选不一致：{e}"));
        }
        let s_audit = audit_no_node(&staging);
        if s_audit.pass != 7 || s_audit.fail != 0 {
            return Err(format!(
                "staging audit-no-node 非 7/7：pass={}",
                s_audit.pass
            ));
        }
        Ok(())
    })();
    if let Err(e) = stage3_prep {
        let _ = remove_dir_all_retry(&staging, 5, 40);
        cleanup_backup_dir(&backup_norm, !backup_leaf_pre_existed);
        b.stage = "replace".to_string();
        b.error = Some(format!("staging 准备失败：{e}"));
        let v = b.to_json();
        return (1, v);
    }

    // ---- Stage 4: whole-content replacement ----
    b.stage = "replace".to_string();
    let quarantine = match unique_sibling_dir(&parent, ".lh-deploy-quarantine") {
        Ok(q) => q,
        Err(e) => {
            let _ = remove_dir_all_retry(&staging, 5, 40);
            return finish_deploy_auto_restore(
                &mut b,
                &target_canon,
                &backup_norm,
                &expected_files,
                &[],
                &e,
                "replace",
            );
        }
    };

    let replace_res = (|| -> Result<(), String> {
        let entries: Vec<PathBuf> = fs::read_dir(&target_canon)
            .map_err(|e| format!("读取 target 顶层失败：{e}"))?
            .map(|e| {
                e.map(|x| x.path())
                    .map_err(|err| format!("目录项错误：{err}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut errs = Vec::new();
        for entry in entries {
            if let Some(name) = entry.file_name()
                && let Err(e) = move_entry_robust(&entry, &quarantine.join(name))
            {
                errs.push(e);
            }
        }
        if !errs.is_empty() {
            return Err(format!("旧目标移入隔离目录失败：{}", errs.join("；")));
        }
        move_children_into(&staging, &target_canon)?;
        let _ = remove_dir_all_retry(&staging, 5, 40);
        let t_scan = scan_tree(&target_canon)?;
        if let Err(e) = verify_tree_dirs_and_files(&t_scan, &candidate_files, &candidate_dirs) {
            return Err(format!("替换后 target 与候选不一致：{e}"));
        }
        Ok(())
    })();

    if let Err(e) = replace_res {
        return finish_deploy_auto_restore(
            &mut b,
            &target_canon,
            &backup_norm,
            &expected_files,
            &[quarantine],
            &e,
            "replace",
        );
    }

    // ---- Stage 5: post-deploy self checks ----
    b.stage = "audit".to_string();
    let target_audit = audit_no_node(&target_canon);
    b.audit_pass = Some(target_audit.pass as u64);
    b.audit_fail = Some(target_audit.fail as u64);
    if target_audit.pass != 7 || target_audit.fail != 0 {
        return finish_deploy_auto_restore(
            &mut b,
            &target_canon,
            &backup_norm,
            &expected_files,
            &[quarantine],
            &format!(
                "target audit-no-node 非 7/7：pass={} fail={}",
                target_audit.pass, target_audit.fail
            ),
            "audit",
        );
    }
    match scan_tree(&target_canon) {
        Ok(ts) => {
            if let Err(e) = verify_tree_dirs_and_files(&ts, &candidate_files, &candidate_dirs) {
                return finish_deploy_auto_restore(
                    &mut b,
                    &target_canon,
                    &backup_norm,
                    &expected_files,
                    &[quarantine],
                    &format!("audit 阶段核对 target 与候选 sha/目录不一致：{e}"),
                    "audit",
                );
            }
        }
        Err(e) => {
            return finish_deploy_auto_restore(
                &mut b,
                &target_canon,
                &backup_norm,
                &expected_files,
                &[quarantine],
                &format!("audit 阶段扫描 target 失败：{e}"),
                "audit",
            );
        }
    }

    b.stage = "mcp_smoke".to_string();
    match mcp_smoke_check(&target_canon) {
        Ok(count) => {
            b.mcp_smoke_ok = true;
            b.mcp_tool_count = Some(count);
        }
        Err(e) => {
            b.mcp_smoke_ok = false;
            return finish_deploy_auto_restore(
                &mut b,
                &target_canon,
                &backup_norm,
                &expected_files,
                &[quarantine],
                &e,
                "mcp_smoke",
            );
        }
    }

    b.stage = "selftest".to_string();
    let st = selftest_check(&target_canon);
    b.selftest_pass = st.pass;
    b.selftest_fail = st.fail;
    b.selftest_tail = Some(st.tail);
    if let Some(err) = st.error {
        return finish_deploy_auto_restore(
            &mut b,
            &target_canon,
            &backup_norm,
            &expected_files,
            &[quarantine],
            &err,
            "selftest",
        );
    }

    // All self checks passed: clean quarantine and any leftover staging.
    b.quarantine_cleanup_pending = Vec::new();
    if !remove_dir_all_retry(&quarantine, 5, 50) {
        b.quarantine_cleanup_pending
            .push(forward_slashes(&quarantine));
    }
    if !remove_dir_all_retry(&staging, 3, 30) {
        b.quarantine_cleanup_pending.push(forward_slashes(&staging));
    }
    b.quarantine_cleanup_pending.sort();
    b.quarantine_cleanup_pending.dedup();

    b.ok = true;
    b.stage = "done".to_string();
    b.rolled_back = false;
    b.restore_verified = None;
    b.restart_required = true;
    b.error = None;
    finish_with_receipt_file(&b, &backup_norm)
}

fn finish_deploy_auto_restore(
    b: &mut DeployBuilder,
    target: &Path,
    backup_norm: &Path,
    expected_files: &[(String, u64, String)],
    extra_dirs_to_clean: &[PathBuf],
    orig_error: &str,
    failure_stage: &str,
) -> (i32, Value) {
    let payload_dir = backup_norm.join("payload");
    let ro = restore_target_from_payload(target, &payload_dir, expected_files);
    let mut pending = ro.quarantine_cleanup_pending;
    for dir in extra_dirs_to_clean {
        if !remove_dir_all_retry(dir, 6, 50) {
            pending.push(forward_slashes(dir));
        }
    }
    pending.sort();
    pending.dedup();

    b.ok = false;
    b.stage = failure_stage.to_string();
    b.rolled_back = true;
    b.restore_verified = Some(ro.restore_verified);
    b.restart_required = false;
    b.quarantine_cleanup_pending = pending;
    if ro.restore_verified {
        b.error = Some(orig_error.to_string());
    } else {
        let msg = format!(
            "{orig_error}；CRITICAL_RESTORE_FAILED：自动还原后校验未通过：{}",
            ro.detail
        );
        eprintln!("CRITICAL_RESTORE_FAILED：{msg}");
        b.error = Some(msg);
    }
    // 回执落盘失败不反向破坏已验证目标（不触发额外 restore），但整体返回 1/ok:false 并写明错误。
    finish_with_receipt_file(b, backup_norm)
}

fn parse_manifest_files(manifest: &Value) -> Result<(Vec<FileRecord>, String), String> {
    if manifest.get("kind").and_then(Value::as_str) != Some("lighthouse-plugin-backup") {
        return Err("备份 manifest kind 不是 lighthouse-plugin-backup".to_string());
    }
    if manifest.get("format_version").and_then(Value::as_u64) != Some(1) {
        return Err("备份 manifest format_version 必须为 1".to_string());
    }
    let source_target = manifest
        .get("source_target")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "备份 manifest source_target 缺失或为空".to_string())?
        .to_string();
    if !Path::new(&source_target).is_absolute() {
        return Err(format!("source_target 不是绝对路径：{source_target}"));
    }
    let arr = manifest
        .get("files")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .ok_or_else(|| "备份 manifest files 必须为非空数组".to_string())?;
    let mut out = Vec::with_capacity(arr.len());
    let mut prev_path: Option<String> = None;
    for (idx, item) in arr.iter().enumerate() {
        let obj = item
            .as_object()
            .ok_or_else(|| format!("files[{idx}] 不是对象"))?;
        let path = obj
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("files[{idx}].path 非字符串"))?;
        let bytes = obj
            .get("bytes")
            .and_then(Value::as_u64)
            .ok_or_else(|| format!("files[{idx}].bytes 必须是非负整数"))?;
        let sha = obj
            .get("sha256")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("files[{idx}].sha256 非字符串"))?;
        if path.is_empty()
            || path.starts_with('/')
            || path.starts_with('\\')
            || path.contains('\\')
            || path.contains(':')
            || path
                .split('/')
                .any(|seg| seg.is_empty() || seg == "." || seg == "..")
        {
            return Err(format!("files[{idx}].path 非法：{path}"));
        }
        if sha.len() != 64
            || !sha
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(format!("files[{idx}].sha256 非 64 位小写 hex"));
        }
        if let Some(prev) = &prev_path
            && prev.as_str() >= path
        {
            return Err(format!(
                "files[].path 未严格升序或存在重复：{prev} >= {path}"
            ));
        }
        prev_path = Some(path.to_string());
        out.push(FileRecord {
            path: path.to_string(),
            bytes,
            sha256: sha.to_string(),
        });
    }
    Ok((out, source_target))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RehearsalSummary {
    pub positive_deploy_ok: bool,
    pub positive_rollback_verified: bool,
    pub fault_stage: String,
    pub fault_rolled_back: bool,
    pub fault_restore_verified: bool,
    pub positive_diff_lines: usize,
    pub fault_diff_lines: usize,
    pub commands_count: usize,
}

/// Validates a path-B rehearsal evidence directory (used on self-contained test fixtures and
/// externally re-verified with sha256sum/diff for the delivered `rehearsal/` tree).
pub fn verify_rehearsal_dir(dir: &Path) -> Result<RehearsalSummary, String> {
    let statement_path = dir.join("path-b-statement.txt");
    let statement = fs::read_to_string(&statement_path)
        .map_err(|e| format!("缺少 path-b-statement.txt：{e}"))?;
    let first_line = statement
        .lines()
        .next()
        .unwrap_or("")
        .trim_end_matches('\r');
    if first_line != "本次未触发 reload" || !statement.contains("路径 B") {
        return Err("path-b-statement.txt 缺少首行声明或路径 B 声明".to_string());
    }

    let log = fs::read_to_string(dir.join("commands.log"))
        .map_err(|e| format!("缺少 commands.log：{e}"))?;
    let cmd_lines: Vec<&str> = log.lines().filter(|l| l.starts_with("CMD: ")).collect();
    if cmd_lines.is_empty() || !log.lines().any(|l| l.starts_with("EXIT: ")) {
        return Err("commands.log 缺少 CMD/EXIT 命令级记录".to_string());
    }
    if !cmd_lines.iter().any(|l| l.contains("deploy"))
        || !cmd_lines.iter().any(|l| l.contains("rollback"))
    {
        return Err("commands.log 未包含 deploy 与 rollback 命令".to_string());
    }
    for cmd in &cmd_lines {
        if cmd.contains("curl ") || cmd.contains("wget ") {
            return Err(format!("commands.log 出现外部网络请求命令：{cmd}"));
        }
    }

    let pos_dir = dir.join("positive-cycle");
    let pos_deploy_raw = fs::read_to_string(pos_dir.join("deploy-stdout.json"))
        .map_err(|e| format!("缺少 positive-cycle/deploy-stdout.json：{e}"))?;
    let pos_deploy: Value = serde_json::from_str(&pos_deploy_raw)
        .map_err(|e| format!("正向 deploy JSON 解析失败：{e}"))?;
    if pos_deploy.get("ok").and_then(Value::as_bool) != Some(true)
        || pos_deploy.get("host_reloaded").and_then(Value::as_bool) != Some(false)
    {
        return Err("正向 deploy 回执非 ok:true 或 host_reloaded 非 false".to_string());
    }

    let pos_rb_raw = fs::read_to_string(pos_dir.join("rollback-stdout.json"))
        .map_err(|e| format!("缺少 positive-cycle/rollback-stdout.json：{e}"))?;
    let pos_rb: Value = serde_json::from_str(&pos_rb_raw)
        .map_err(|e| format!("正向 rollback JSON 解析失败：{e}"))?;
    if pos_rb.get("ok").and_then(Value::as_bool) != Some(true)
        || pos_rb.get("restore_verified").and_then(Value::as_bool) != Some(true)
        || pos_rb.get("host_reloaded").and_then(Value::as_bool) != Some(false)
    {
        return Err(
            "正向 rollback 回执非 ok/restore_verified:true 或 host_reloaded 非 false".to_string(),
        );
    }

    let pos_diff = fs::read_to_string(pos_dir.join("rollback-vs-formal280-diff.txt"))
        .map_err(|e| format!("缺少 rollback-vs-formal280-diff.txt：{e}"))?;
    let pos_diff_lines = pos_diff.lines().filter(|l| !l.trim().is_empty()).count();

    let fault_dir = dir.join("fault-selftest-rollback");
    let fault_raw = fs::read_to_string(fault_dir.join("deploy-fail-stdout.json"))
        .map_err(|e| format!("缺少 fault-selftest-rollback/deploy-fail-stdout.json：{e}"))?;
    let fault: Value =
        serde_json::from_str(&fault_raw).map_err(|e| format!("故障 deploy JSON 解析失败：{e}"))?;
    let fault_stage = fault
        .get("stage")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let fault_rolled_back = fault
        .get("rolled_back")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let fault_restore_verified = fault
        .get("restore_verified")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let fault_diff = fs::read_to_string(fault_dir.join("restored-vs-pre-diff.txt"))
        .map_err(|e| format!("缺少 restored-vs-pre-diff.txt：{e}"))?;
    let fault_diff_lines = fault_diff.lines().filter(|l| !l.trim().is_empty()).count();

    let pos_summary = fs::read_to_string(pos_dir.join("summary.txt"))
        .map_err(|e| format!("缺少 positive-cycle/summary.txt：{e}"))?;
    let fault_summary = fs::read_to_string(fault_dir.join("summary.txt"))
        .map_err(|e| format!("缺少 fault-selftest-rollback/summary.txt：{e}"))?;
    if !pos_summary.contains("diff_lines=0") || !fault_summary.contains("diff_lines=0") {
        return Err("summary.txt 未声明 diff_lines=0".to_string());
    }

    if pos_diff_lines != 0 || fault_diff_lines != 0 {
        return Err(format!(
            "回滚 diff 非 0：positive={pos_diff_lines} fault={fault_diff_lines}"
        ));
    }
    if fault.get("ok").and_then(Value::as_bool) != Some(false)
        || fault_stage != "selftest"
        || !fault_rolled_back
        || !fault_restore_verified
    {
        return Err(
            "故障注入回执未满足 ok:false / stage:selftest / rolled_back / restore_verified"
                .to_string(),
        );
    }

    Ok(RehearsalSummary {
        positive_deploy_ok: true,
        positive_rollback_verified: true,
        fault_stage,
        fault_rolled_back,
        fault_restore_verified,
        positive_diff_lines: pos_diff_lines,
        fault_diff_lines,
        commands_count: cmd_lines.len(),
    })
}

fn execute_rollback(opts: &RollbackOptions) -> (i32, Value) {
    let paths = Paths::from_env();
    let mut state_v4 = json!({
        "state_file_exists": paths.state_file.is_file(),
        "required": false,
        "exported": false,
        "path": null,
        "state_version": null,
        "hit_fields": [],
        "sha256": null,
    });
    let mut receipt = json!({
        "kind": "lighthouse-rollback-receipt",
        "format_version": 1,
        "ok": false,
        "stage": "preflight",
        "target": opts.target.as_ref().map(|p| forward_slashes(p)).unwrap_or_default(),
        "from": forward_slashes(&opts.from),
        "backup_manifest_sha256": null,
        "restored_file_count": 0,
        "restore_verified": false,
        "state_v4_export": state_v4.clone(),
        "host_reloaded": false,
        "restart_required": false,
        "quarantine_cleanup_pending": [],
        "error": null,
    });

    let preflight = (|| -> Result<RollbackPreflightOk, String> {
        check_root_not_reparse(&opts.from)?;
        ensure_no_symlink_tree(&opts.from)?;
        let from_canon = canonical_abs(&opts.from)?;

        let manifest_path = from_canon.join("backup-manifest.json");
        let m_bytes =
            fs::read(&manifest_path).map_err(|e| format!("backup-manifest.json 不可读：{e}"))?;
        let m_sha = sha256_hex(&m_bytes);
        receipt["backup_manifest_sha256"] = Value::String(m_sha);
        let m_text =
            std::str::from_utf8(&m_bytes).map_err(|e| format!("backup-manifest 非 UTF-8：{e}"))?;
        let manifest: Value = serde_json::from_str(m_text)
            .map_err(|e| format!("backup-manifest JSON 解析失败：{e}"))?;
        let (m_files, source_target_str) = parse_manifest_files(&manifest)?;

        let payload_dir = from_canon.join("payload");
        let pmeta =
            fs::symlink_metadata(&payload_dir).map_err(|e| format!("备份 payload/ 不存在：{e}"))?;
        if !pmeta.is_dir() || is_reparse_or_symlink(&pmeta) {
            return Err("备份 payload/ 不是目录".to_string());
        }
        let p_scan = scan_tree(&payload_dir)?;
        let exp_tuples: Vec<(String, u64, String)> = m_files
            .iter()
            .map(|r| (r.path.clone(), r.bytes, r.sha256.clone()))
            .collect();
        if compare_file_records(&p_scan.files, &exp_tuples) != (0, 0, 0) {
            return Err(format!(
                "备份 payload 与 backup-manifest 不一致（拒绝回滚，目标未动）：{}",
                tree_diff_text(&p_scan.files, &exp_tuples)
            ));
        }

        let source_target_path = PathBuf::from(&source_target_str);
        if !source_target_path.is_absolute() {
            return Err("source_target 非绝对路径".to_string());
        }

        let target_path = match &opts.target {
            Some(t) => {
                check_root_not_reparse(t)?;
                let t_canon = canonical_abs(t)?;
                let src_canon = canonical_abs(&source_target_path)
                    .or_else(|_| resolve_abs_norm(&source_target_path))?;
                if norm_cmp_key(&t_canon) != norm_cmp_key(&src_canon) {
                    return Err(format!(
                        "显式 --target 与备份 source_target 不一致：target={} source_target={}",
                        t_canon.display(),
                        src_canon.display()
                    ));
                }
                t
            }
            None => source_target_path.as_path(),
        };
        check_root_not_reparse(target_path)?;
        let target_canon = canonical_abs(target_path)?;
        let tmeta = fs::symlink_metadata(&target_canon).map_err(|e| e.to_string())?;
        if !tmeta.is_dir() {
            return Err(format!(
                "target 不存在或不是目录：{}",
                target_canon.display()
            ));
        }
        ensure_no_symlink_tree(&target_canon)?;
        is_safe_restore_target(&target_canon, &paths)?;

        if paths_overlap(&from_canon, &target_canon) {
            return Err("--from（备份包根）与 --target 重叠".to_string());
        }

        let export_arg = opts
            .export_dir
            .clone()
            .unwrap_or_else(|| paths.state_dir.join("backup"));
        let export_norm = resolve_abs_norm(&export_arg)?;
        if is_same_or_ancestor(&target_canon, &export_norm) {
            return Err(format!(
                "--export-dir 不得等于或位于 target 内部：{}",
                export_norm.display()
            ));
        }
        if paths_overlap(&export_norm, &payload_dir) {
            return Err("--export-dir 不得与备份 payload 目录重叠".to_string());
        }

        Ok((
            target_canon,
            from_canon,
            payload_dir,
            exp_tuples,
            source_target_str,
            forward_slashes(&export_norm),
        ))
    })();

    let (target_canon, _from_canon, payload_dir, expected_files, _src_target, export_dir_s) =
        match preflight {
            Ok(v) => v,
            Err(e) => {
                receipt["stage"] = Value::String("preflight".to_string());
                receipt["error"] = Value::String(e);
                return (1, receipt);
            }
        };

    receipt["target"] = Value::String(forward_slashes(&target_canon));
    receipt["from"] = Value::String(forward_slashes(&opts.from));
    let export_norm = PathBuf::from(&export_dir_s);

    // ---- Stage 2: state v4 export before touching target ----
    receipt["stage"] = Value::String("state_export".to_string());
    state_v4["state_file_exists"] = Value::Bool(paths.state_file.is_file());
    match read_state_readonly(&paths) {
        Err(e) => {
            state_v4["required"] = Value::Bool(true);
            state_v4["exported"] = Value::Bool(false);
            receipt["state_v4_export"] = state_v4;
            receipt["ok"] = Value::Bool(false);
            receipt["error"] = Value::String(format!(
                "state 读取失败（主文件与备份均不可读），已在改动 target 前中止回滚：{e}"
            ));
            return (1, receipt);
        }
        Ok(state) => {
            state_v4["state_version"] = Value::from(state.version);
            let required = v4_export_required(&state);
            state_v4["required"] = Value::Bool(required);
            if required {
                let export_obj = collect_v4_export(&state, now_ms());
                let hit_fields: Vec<Value> = export_obj
                    .get("hit_fields")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                state_v4["hit_fields"] = Value::Array(hit_fields.clone());

                let write_and_verify = (|| -> Result<(String, String), String> {
                    if export_norm.exists() && !export_norm.is_dir() {
                        return Err(format!(
                            "export_dir 已存在且不是目录：{}",
                            export_norm.display()
                        ));
                    }
                    fs::create_dir_all(&export_norm).map_err(|e| {
                        format!("创建 export_dir 失败 {}：{e}", export_norm.display())
                    })?;
                    let body = format!(
                        "{}\n",
                        serde_json::to_string_pretty(&export_obj)
                            .map_err(|e| format!("导出 JSON 序列化失败：{e}"))?
                    );
                    let ts = now_ms();
                    let mut opened: Option<(PathBuf, fs::File)> = None;
                    let mut last_err = String::new();
                    for suffix_idx in 0..1000u32 {
                        let name = if suffix_idx == 0 {
                            format!("state-v4-fields-{ts}.json")
                        } else {
                            format!("state-v4-fields-{ts}-{}.json", suffix_idx + 1)
                        };
                        let candidate = export_norm.join(name);
                        match OpenOptions::new()
                            .write(true)
                            .create_new(true)
                            .open(&candidate)
                        {
                            Ok(f) => {
                                opened = Some((candidate, f));
                                break;
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                                last_err = e.to_string();
                                continue;
                            }
                            Err(e) => return Err(format!("独占创建导出文件失败：{e}")),
                        }
                    }
                    let (file_path, mut file) = opened
                        .ok_or_else(|| format!("导出文件名多次冲突，放弃写入：{last_err}"))?;
                    file.write_all(body.as_bytes())
                        .map_err(|e| format!("写入导出文件失败：{e}"))?;
                    file.flush()
                        .map_err(|e| format!("flush 导出文件失败：{e}"))?;
                    drop(file);

                    let read_bytes =
                        fs::read(&file_path).map_err(|e| format!("回读导出文件失败：{e}"))?;
                    let read_val: Value = serde_json::from_slice(&read_bytes)
                        .map_err(|e| format!("回读导出 JSON 解析失败：{e}"))?;
                    if read_val.get("state_version").and_then(Value::as_u64) != Some(state.version)
                    {
                        return Err(
                            "导出文件 state_version 与读取 state.version 不一致".to_string()
                        );
                    }
                    let rh_fields = read_val.get("hit_fields").and_then(Value::as_array);
                    if rh_fields.map(|a| a.is_empty()).unwrap_or(true)
                        || Some(&hit_fields) != rh_fields
                    {
                        return Err("导出文件 hit_fields 为空或与内存计算不一致".to_string());
                    }
                    if read_val.get("goals") != export_obj.get("goals")
                        || read_val.get("handoffs") != export_obj.get("handoffs")
                    {
                        return Err("导出文件 goals/handoffs 与源导出不一致".to_string());
                    }
                    Ok((forward_slashes(&file_path), sha256_hex(&read_bytes)))
                })();

                match write_and_verify {
                    Ok((p_str, sha)) => {
                        state_v4["exported"] = Value::Bool(true);
                        state_v4["path"] = Value::String(p_str);
                        state_v4["sha256"] = Value::String(sha);
                    }
                    Err(e) => {
                        state_v4["exported"] = Value::Bool(false);
                        state_v4["path"] = Value::Null;
                        state_v4["sha256"] = Value::Null;
                        receipt["state_v4_export"] = state_v4;
                        receipt["ok"] = Value::Bool(false);
                        receipt["error"] = Value::String(format!(
                            "state v4 字段导出失败，已在改动 target 前中止回滚：{e}"
                        ));
                        return (1, receipt);
                    }
                }
            }
        }
    }
    receipt["state_v4_export"] = state_v4;

    // ---- Stage 3: restore target and verify ----
    receipt["stage"] = Value::String("restore".to_string());
    let ro = restore_target_from_payload(&target_canon, &payload_dir, &expected_files);
    receipt["quarantine_cleanup_pending"] = Value::Array(
        ro.quarantine_cleanup_pending
            .iter()
            .map(|s| json!(s))
            .collect(),
    );
    if ro.restore_verified {
        receipt["ok"] = Value::Bool(true);
        receipt["stage"] = Value::String("done".to_string());
        receipt["restored_file_count"] = Value::from(ro.restored_file_count);
        receipt["restore_verified"] = Value::Bool(true);
        receipt["restart_required"] = Value::Bool(true);
        receipt["error"] = Value::Null;
        return (0, receipt);
    }
    receipt["ok"] = Value::Bool(false);
    receipt["restored_file_count"] = Value::from(ro.restored_file_count);
    receipt["restore_verified"] = Value::Bool(false);
    receipt["restart_required"] = Value::Bool(false);
    receipt["error"] = Value::String(format!(
        "CRITICAL_RESTORE_FAILED：回滚还原校验失败：{}",
        ro.detail
    ));
    (1, receipt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(tag: &str) -> PathBuf {
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let p = std::env::temp_dir().join(format!("lh-l11a-unit-{tag}-{}-{n}", std::process::id()));
        fs::create_dir_all(&p).expect("create unit temp root");
        p
    }

    #[test]
    fn l11a_unit_rollback_target_safety_blacklist() {
        let root = temp_root("safe-target");
        let home = root.join("home");
        let paths = Paths::new(&home);
        let drive_root = root.ancestors().next().expect("ancestors non-empty");
        // `ancestors().next()` is the immediate parent; root is last.
        let fs_root = root.ancestors().last().expect("root ancestor");
        assert!(is_safe_restore_target(fs_root, &paths).is_err());
        assert!(is_safe_restore_target(&user_home_test(), &paths).is_err());
        assert!(is_safe_restore_target(&home, &paths).is_err());
        assert!(is_safe_restore_target(&home.join("plugins"), &paths).is_err());
        assert!(is_safe_restore_target(&home.join("plugins").join("managed"), &paths).is_err());
        assert!(is_safe_restore_target(&paths.state_dir, &paths).is_err());
        // ancestor of KIMI_CODE_HOME (root temp dir containing home)
        assert!(is_safe_restore_target(&root, &paths).is_err());
        assert!(drive_root.components().count() >= 1);

        // Allowed: normal sibling plugin target and default managed plugin dir under home.
        assert!(is_safe_restore_target(&root.join("target-plugin"), &paths).is_ok());
        assert!(is_safe_restore_target(&home.join("plugins/managed/lighthouse"), &paths).is_ok());
        assert!(
            is_safe_restore_target(&root.join("relative-check").join("..").join("ok"), &paths)
                .is_ok()
        );

        let _ = fs::remove_dir_all(&root);
    }

    fn user_home_test() -> PathBuf {
        lh_core::paths::user_home_dir()
    }

    #[test]
    fn l11a_unit_overlap_and_manifest_validation() {
        let a = Path::new("/tmp/l11a-a");
        let b = Path::new("/tmp/l11a-a/sub");
        let c = Path::new("/tmp/l11a-ab");
        assert!(paths_overlap(a, b) && paths_overlap(b, a));
        assert!(!paths_overlap(a, c));

        let good_files = json!([
            {"path": "kimi.plugin.json", "bytes": 10, "sha256": "a".repeat(64)},
            {"path": "sub/x.md", "bytes": 0, "sha256": "0".repeat(64)}
        ]);
        let abs_src = std::env::temp_dir()
            .join("nonempty-abs")
            .to_string_lossy()
            .replace('\\', "/");
        let base = json!({
            "kind": "lighthouse-plugin-backup",
            "format_version": 1,
            "source_target": abs_src,
            "files": good_files
        });
        let (recs, src) = parse_manifest_files(&base).expect("valid manifest");
        assert_eq!(recs.len(), 2);
        assert_eq!(src, abs_src);

        let mut dup = base.clone();
        dup["files"] = json!([
            {"path": "a.md", "bytes": 1, "sha256": "a".repeat(64)},
            {"path": "a.md", "bytes": 1, "sha256": "a".repeat(64)}
        ]);
        assert!(parse_manifest_files(&dup).is_err());

        for bad_path in ["../escape", "/abs", "a\\b", "C:/x", "a//b", ""] {
            let mut v = base.clone();
            v["files"] = json!([{"path": bad_path, "bytes": 1, "sha256": "a".repeat(64)}]);
            assert!(
                parse_manifest_files(&v).is_err(),
                "bad path accepted: {bad_path}"
            );
        }
        let mut bad_sha = base.clone();
        bad_sha["files"] = json!([{"path": "a", "bytes": 1, "sha256": "A".repeat(64)}]);
        assert!(parse_manifest_files(&bad_sha).is_err());

        let mut empty = base.clone();
        empty["files"] = json!([]);
        assert!(parse_manifest_files(&empty).is_err());
    }

    #[test]
    fn l11a_unit_strict_option_parser() {
        let ok_args = vec![
            "--from".to_string(),
            "x".to_string(),
            "--backup-to".to_string(),
            "b".to_string(),
            "--json".to_string(),
        ];
        let m = parse_strict_options(&ok_args, &["--from", "--backup-to", "--target"]).unwrap();
        assert_eq!(m.get("--json").map(String::as_str), Some(""));
        for bad in [
            vec![
                "--from".to_string(),
                "--backup-to".to_string(),
                "b".to_string(),
            ],
            vec!["extra".to_string()],
            vec!["--bogus".to_string(), "1".to_string()],
            vec![
                "--from".to_string(),
                "a".to_string(),
                "--from".to_string(),
                "b".to_string(),
            ],
            vec!["--json".to_string(), "--json".to_string()],
        ] {
            assert!(parse_strict_options(&bad, &["--from", "--backup-to", "--target"]).is_err());
        }
    }

    #[test]
    fn l11a_unit_verify_tree_dirs_and_files_catches_empty_dir_drift() {
        let exp_files = vec![("a.txt".to_string(), 3u64, "abc".to_string())];
        let exp_dirs = vec!["sub".to_string(), "sub/empty".to_string()];
        let base = TreeScan {
            files: vec![FileRecord {
                path: "a.txt".to_string(),
                bytes: 3,
                sha256: "abc".to_string(),
            }],
            dirs: exp_dirs.clone(),
        };
        assert!(verify_tree_dirs_and_files(&base, &exp_files, &exp_dirs).is_ok());

        let mut extra = base;
        extra.dirs = vec![
            "extra/empty".to_string(),
            "sub".to_string(),
            "sub/empty".to_string(),
        ];
        let err_extra = verify_tree_dirs_and_files(&extra, &exp_files, &exp_dirs)
            .expect_err("extra empty dir must fail");
        assert!(err_extra.contains("目录集合不一致"), "{err_extra}");

        let missing = TreeScan {
            files: base_files_for_missing(&exp_files),
            dirs: vec!["sub".to_string()],
        };
        let err_missing = verify_tree_dirs_and_files(&missing, &exp_files, &exp_dirs)
            .expect_err("missing dir must fail");
        assert!(err_missing.contains("目录集合不一致"), "{err_missing}");
    }

    fn base_files_for_missing(exp: &[(String, u64, String)]) -> Vec<FileRecord> {
        exp.iter()
            .map(|(p, b, s)| FileRecord {
                path: p.clone(),
                bytes: *b,
                sha256: s.clone(),
            })
            .collect()
    }

    #[test]
    fn l11a_unit_move_entry_robust_and_remove_outcome() {
        assert!(finish_moved_dir_remove(Ok(()), Path::new("x"), "r").is_ok());
        assert!(
            finish_moved_dir_remove(
                Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
                Path::new("x"),
                "r"
            )
            .is_ok()
        );
        let denied = finish_moved_dir_remove(
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "injected denied",
            )),
            Path::new("x"),
            "rename-fail-reason",
        )
        .expect_err("denied remove_dir must return Err");
        assert!(denied.contains("移除已搬空的旧目录"), "{denied}");
        assert!(denied.contains("injected denied"), "{denied}");

        let root = std::env::temp_dir().join(format!(
            "lh-deploy-unit-move-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let src = root.join("src-dir");
        let dst = root.join("dst-dir");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("child.txt"), b"payload-bytes").unwrap();
        move_entry_robust(&src, &dst).expect("move_entry_robust ok");
        assert!(!src.exists(), "src moved away");
        assert_eq!(fs::read(dst.join("child.txt")).unwrap(), b"payload-bytes");
        let _ = fs::remove_dir_all(&root);
    }

    struct FailW;

    impl std::io::Write for FailW {
        fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("inj write"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    struct FailF;

    impl std::io::Write for FailF {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::other("inj flush"))
        }
    }

    #[test]
    fn l11a_unit_receipt_writer_propagates_write_flush_and_open_errors() {
        let v = json!({"ok": true, "stage": "done"});
        let ew = write_deploy_receipt_to(FailW, &v).expect_err("write_all must propagate");
        assert!(ew.contains("write_all"), "{ew}");
        let ef = write_deploy_receipt_to(FailF, &v).expect_err("flush must propagate");
        assert!(ef.contains("flush"), "{ef}");

        let root = std::env::temp_dir().join(format!(
            "lh-deploy-unit-receipt-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(root.join("deploy-receipt.json")).unwrap();
        let eopen = write_deploy_receipt_file(&root, &v)
            .expect_err("open on directory-named receipt must fail");
        assert!(eopen.contains("打开 deploy-receipt.json 失败"), "{eopen}");

        let good_dir = root.join("good-backup");
        fs::create_dir_all(&good_dir).unwrap();
        write_deploy_receipt_file(&good_dir, &v).expect("normal receipt write ok");
        let expected = format!("{}\n", serde_json::to_string_pretty(&v).unwrap());
        assert_eq!(
            fs::read(good_dir.join("deploy-receipt.json")).unwrap(),
            expected.as_bytes()
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn l11a_unit_receipt_result_from_write_failure_affects_exit_and_json() {
        let base = json!({"ok": true, "error": null});
        let (code, v) =
            receipt_result_from_write(base.clone(), true, None, Err("boom".to_string()));
        assert_eq!(code, 1);
        assert_eq!(v["ok"], json!(false));
        assert_eq!(v["receipt_file_error"], json!("boom"));
        assert!(v["error"].as_str().unwrap_or("").contains("boom"));

        let (_, v2) =
            receipt_result_from_write(base.clone(), false, Some("原错"), Err("boom".to_string()));
        let e2 = v2["error"].as_str().unwrap_or("");
        assert!(e2.contains("原错") && e2.contains("boom"), "{e2}");

        let (c_ok, v_ok) = receipt_result_from_write(base.clone(), true, None, Ok(()));
        assert_eq!(c_ok, 0);
        assert_eq!(v_ok, base);
        let (c_bad, v_bad) = receipt_result_from_write(base.clone(), false, None, Ok(()));
        assert_eq!(c_bad, 1);
        assert_eq!(v_bad, base);
    }
}
