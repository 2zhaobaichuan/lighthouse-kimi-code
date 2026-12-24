use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use lh_cli::audit_no_node::audit_no_node;
use lh_cli::deploy::{StdinMode, create_backup_bundle, run_child_bounded, verify_rehearsal_dir};
use lh_cli::package::build_windows_package;
use lh_cli::serde_json::{self, Value, json};
use lh_cli::sha256::sha256_hex;

#[allow(dead_code)]
#[path = "../../../tests/fixtures/node280_ref.rs"]
mod node280_ref;

const FORMAL_MANIFEST_SHA: &str =
    "62fcfedbec46eafaa9e9f8e2185ed1d95fb08503f473fd5db5c6facd2ebe2f72";
const FORMAL_SYSTEM_SHA: &str = "fa7155574f9d8c6d7ba221066019b286aa7b636c5d1efd33a2b441b2c413c7fb";
const FORMAL_LIB_MJS_SHA: &str = "5575139d33ebec932c4d856fa2b5114aa3a3953996e2c7dc99683b9eb0d33e41";

const EVIDENCE_KEYS: [&str; 4] = [
    "L14_WRITE_EVIDENCE",
    "L13_REAL_EVIDENCE_DIR",
    "L13_CROSSCHECK_TSV_OUT",
    "L13_FI01_JSON_OUT",
];

static SERIAL_FULL_DEPLOY: Mutex<()> = Mutex::new(());

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let p = std::env::temp_dir().join(format!("lh-l11a-dpl-{tag}-{}-{n}", std::process::id()));
        fs::create_dir_all(&p).expect("create temp root");
        Self(p)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct KillChildGuard(Option<Child>);

impl KillChildGuard {
    fn kill_now(&mut self) {
        if let Some(mut c) = self.0.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Drop for KillChildGuard {
    fn drop(&mut self) {
        self.kill_now();
    }
}

fn tool_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_lighthouse-tool"))
}

fn mcp_bin() -> PathBuf {
    let p = tool_bin()
        .parent()
        .expect("tool bin parent")
        .join("lighthouse-mcp.exe");
    assert!(p.is_file(), "lighthouse-mcp.exe 必须存在：{}", p.display());
    p
}

fn formal_dir() -> PathBuf {
    cargo_root().join("tests/fixtures/lighthouse")
}

fn cargo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("lighthouse-rs root")
        .to_path_buf()
}

fn rel_string(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect::<Vec<_>>()
        .join("/")
}

fn copy_tree(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).expect("create dst");
    for entry in fs::read_dir(src).expect("read_dir").flatten() {
        let p = entry.path();
        let target = dst.join(entry.file_name());
        if p.is_dir() {
            copy_tree(&p, &target);
        } else {
            fs::copy(&p, &target).expect("copy file");
        }
    }
}

fn hash_map(root: &Path) -> BTreeMap<String, (u64, String)> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).expect("read_dir").flatten() {
            let p = entry.path();
            let meta = fs::symlink_metadata(&p).expect("meta");
            assert!(
                !meta.file_type().is_symlink(),
                "hash_map 遇符号链接：{}",
                p.display()
            );
            if meta.is_dir() {
                stack.push(p);
            } else if meta.is_file() {
                let b = fs::read(&p).expect("read file");
                out.insert(rel_string(&p, root), (b.len() as u64, sha256_hex(&b)));
            }
        }
    }
    out
}

fn snapshot_with_links(root: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).expect("read_dir").flatten() {
            let p = entry.path();
            let meta = fs::symlink_metadata(&p).expect("meta");
            let key = rel_string(&p, root);
            if meta.file_type().is_symlink() {
                out.insert(
                    key,
                    format!("link:{}", fs::read_link(&p).unwrap().display()),
                );
            } else if meta.is_dir() {
                stack.push(p);
            } else if meta.is_file() {
                out.insert(key, format!("file:{}", sha256_hex(&fs::read(&p).unwrap())));
            }
        }
    }
    out
}

fn file_list_shallow_or_tree(root: &Path) -> Vec<(String, u64)> {
    hash_map(root)
        .into_iter()
        .map(|(p, (b, _))| (p, b))
        .collect()
}

fn lh_temp_leftovers(parent: &Path) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(parent)
        .expect("read parent for .lh leftovers")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with(".lh-"))
        .collect();
    out.sort();
    out
}

fn build_artifact(tmp: &Path, tag: &str) -> PathBuf {
    let out = tmp.join(tag);
    build_windows_package(&formal_dir(), tool_bin().parent().unwrap(), &out)
        .expect("build_windows_package");
    out
}

fn tool_command(home: &Path, cwd: &Path, args: &[String]) -> Command {
    let mut cmd = Command::new(tool_bin());
    cmd.args(args)
        .current_dir(cwd)
        .env("KIMI_CODE_HOME", home)
        .env("LIGHTHOUSE_NO_CLIPBOARD", "1");
    for k in EVIDENCE_KEYS {
        cmd.env_remove(k);
    }
    cmd
}

struct RunOut {
    code: i32,
    timed_out: bool,
    raw_stdout: Vec<u8>,
    raw_stderr: Vec<u8>,
    stdout: String,
    stderr: String,
}

fn run_tool_full(
    args: &[String],
    home: &Path,
    cwd: &Path,
    extra_env: &[(&str, &str)],
    timeout_secs: u64,
) -> RunOut {
    fs::create_dir_all(cwd).expect("create cwd");
    let mut cmd = tool_command(home, cwd, args);
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let o = run_child_bounded(&mut cmd, StdinMode::Null, Duration::from_secs(timeout_secs))
        .expect("spawn lighthouse-tool");
    RunOut {
        code: o.exit_code.unwrap_or(-1),
        timed_out: o.timed_out,
        raw_stdout: o.stdout.clone(),
        raw_stderr: o.stderr.clone(),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

fn run_tool(args: &[&str], home: &Path, cwd: &Path) -> RunOut {
    let owned: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    run_tool_full(&owned, home, cwd, &[], 120)
}

fn deploy_json(
    art: &Path,
    backup: &Path,
    target: &Path,
    home: &Path,
    cwd: &Path,
) -> (RunOut, Value) {
    let args: Vec<String> = vec![
        "deploy".into(),
        "--from".into(),
        art.to_string_lossy().into_owned(),
        "--backup-to".into(),
        backup.to_string_lossy().into_owned(),
        "--target".into(),
        target.to_string_lossy().into_owned(),
        "--json".into(),
    ];
    let r = run_tool_full(&args, home, cwd, &[], 280);
    assert!(!r.timed_out, "deploy 子进程超时；stderr={}", r.stderr);
    let v: Value = serde_json::from_str(&r.stdout).unwrap_or_else(|e| {
        panic!(
            "deploy stdout 非单一 JSON（{e}）：{}\nstderr={}",
            r.stdout, r.stderr
        )
    });
    (r, v)
}

fn rollback_json(
    from: &Path,
    target_opt: Option<&Path>,
    export_opt: Option<&Path>,
    home: &Path,
    cwd: &Path,
) -> (RunOut, Value) {
    let mut args: Vec<String> = vec![
        "rollback".into(),
        "--from".into(),
        from.to_string_lossy().into_owned(),
    ];
    if let Some(t) = target_opt {
        args.push("--target".into());
        args.push(t.to_string_lossy().into_owned());
    }
    if let Some(e) = export_opt {
        args.push("--export-dir".into());
        args.push(e.to_string_lossy().into_owned());
    }
    args.push("--json".into());
    let r = run_tool_full(&args, home, cwd, &[], 120);
    assert!(!r.timed_out, "rollback 子进程超时");
    let v: Value = serde_json::from_str(&r.stdout).unwrap_or_else(|e| {
        panic!(
            "rollback stdout 非单一 JSON（{e}）：{}\nstderr={}",
            r.stdout, r.stderr
        )
    });
    (r, v)
}

fn compile_fixture_exe(dir: &Path, name: &str, source: &str) -> PathBuf {
    fs::create_dir_all(dir).expect("create fixture dir");
    let src = dir.join(format!("{name}.rs"));
    let exe = dir.join(format!("{name}.exe"));
    fs::write(&src, source).expect("write fixture rs");
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string());
    let out = Command::new(rustc)
        .arg("--edition=2021")
        .arg("-C")
        .arg("debuginfo=0")
        .arg(&src)
        .arg("-o")
        .arg(&exe)
        .env("LIGHTHOUSE_NO_CLIPBOARD", "1")
        .output()
        .expect("spawn rustc");
    assert!(
        out.status.success(),
        "rustc 编译夹具 {name} 失败：{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(exe.is_file());
    exe
}

fn make_trap_node(tmp: &Path) -> (PathBuf, PathBuf) {
    let trap_dir = tmp.join("trap-bin");
    let marker = tmp.join("NODE_TRAP_FIRED.marker");
    let marker_lit = marker.to_string_lossy().replace('\\', "/");
    let source = format!(
        "fn main() {{ let _ = std::fs::write({marker_lit:?}, b\"NODE_TRAP_FIRED\"); std::process::exit(99); }}"
    );
    let _trap_exe = compile_fixture_exe(&trap_dir, "node", &source);
    (trap_dir, marker)
}

fn poisoned_path_with_trap(trap_dir: &Path) -> String {
    let orig = std::env::var_os("PATH").unwrap_or_default();
    format!("{};{}", trap_dir.display(), orig.to_string_lossy())
}

fn write_state_v4_continuation(home: &Path, version: u64, quote: &str) -> Value {
    let cont = json!({
        "directive_id": "0123456789abcdef",
        "goal_id": "g1",
        "status": "active",
        "mode": "until_done",
        "scope": ["toolchain"],
        "stop_conditions": ["goal_complete", "quota_exhausted"],
        "source_quote": quote,
        "source_session_id": "s-main",
        "issued_at": 1_700_000_000_000u64,
    });
    let state = json!({
        "version": version,
        "current": null,
        "sessions": {},
        "goals": {
            "g1": {"id": "g1", "title": "目标1", "continuation": cont},
            "g2": {"id": "g2", "title": "目标2", "generation": 2}
        },
        "handoffs": []
    });
    let dir = home.join("lighthouse");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("state.json"),
        format!("{}\n", serde_json::to_string_pretty(&state).unwrap()),
    )
    .unwrap();
    cont
}

fn prepare_rollback_fixture(
    tmp: &Path,
    tag: &str,
    art: &Path,
) -> (PathBuf, PathBuf, BTreeMap<String, (u64, String)>) {
    let target = tmp.join(format!("{tag}-target"));
    copy_tree(&formal_dir(), &target);
    let orig_node_map = hash_map(&target);
    let from_artifact = tmp.join(format!("{tag}-art-src"));
    copy_tree(art, &from_artifact);
    let backup = tmp.join(format!("{tag}-backup"));
    create_backup_bundle(&target, &from_artifact, &backup).expect("create_backup_bundle");

    // Now turn target into a Rust candidate state (10 files) so rollback really replaces content.
    for entry in fs::read_dir(&target).unwrap().flatten() {
        let p = entry.path();
        if p.is_dir() {
            fs::remove_dir_all(&p).unwrap();
        } else {
            fs::remove_file(&p).unwrap();
        }
    }
    copy_tree(art, &target);
    assert_eq!(hash_map(&target), hash_map(art));
    (target, backup, orig_node_map)
}

#[test]
fn l11a_mft03_extra_deploy_precheck_args_hooks_and_symlink() {
    let tmp = TempDir::new("mft03");
    let art = build_artifact(tmp.path(), "base-art");
    let home = tmp.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let cwd = tmp.path().join("cwd");

    // 1. Pure string args ["node"] must fail ONLY at deploy's extra args check (audit-no-node stays 7/7).
    let bad_args = tmp.path().join("bad-args-node");
    copy_tree(&art, &bad_args);
    let mp = bad_args.join("kimi.plugin.json");
    let mut mv: Value = serde_json::from_str(&fs::read_to_string(&mp).unwrap()).unwrap();
    mv["mcpServers"]["lighthouse-assistant"]["args"] = json!(["node"]);
    fs::write(&mp, serde_json::to_string_pretty(&mv).unwrap()).unwrap();
    let a_args = audit_no_node(&bad_args);
    assert_eq!(
        (a_args.pass, a_args.fail),
        (7, 0),
        "args 纯字符串不应被 audit 第1/2项抓到（否则不是补检立功）"
    );

    // args ["./extra.mjs"] without any .mjs file on disk: also caught by deploy extra args check.
    let bad_args_mjs = tmp.path().join("bad-args-mjs");
    copy_tree(&art, &bad_args_mjs);
    let mp2 = bad_args_mjs.join("kimi.plugin.json");
    let mut mv2: Value = serde_json::from_str(&fs::read_to_string(&mp2).unwrap()).unwrap();
    mv2["mcpServers"]["lighthouse-assistant"]["args"] = json!(["./extra.mjs"]);
    fs::write(&mp2, serde_json::to_string_pretty(&mv2).unwrap()).unwrap();
    assert_eq!(
        audit_no_node(&bad_args_mjs).pass,
        7,
        "无实体 .mjs 文件时 audit 第1项不红"
    );

    // hook exe nonexistent .\bin\nope.exe: audit-no-node item 5 only checks prefix so stays 7/7.
    let bad_hook = tmp.path().join("bad-hook-nope");
    copy_tree(&art, &bad_hook);
    let mh = bad_hook.join("kimi.plugin.json");
    let mut mhv: Value = serde_json::from_str(&fs::read_to_string(&mh).unwrap()).unwrap();
    mhv["hooks"][0]["command"] = json!(r".\bin\nope.exe hook post-tool-use");
    fs::write(&mh, serde_json::to_string_pretty(&mhv).unwrap()).unwrap();
    assert_eq!(
        audit_no_node(&bad_hook).pass,
        7,
        "audit 第5项不核 hook exe 是否存在"
    );

    for (case_art, expect_err_kw) in [
        (&bad_args, "args"),
        (&bad_args_mjs, "args"),
        (&bad_hook, "hook"),
    ] {
        let target = tmp.path().join(format!(
            "target-{}",
            case_art.file_name().unwrap().to_string_lossy()
        ));
        copy_tree(&formal_dir(), &target);
        let pre = hash_map(&target);
        let bk = tmp.path().join(format!(
            "bk-{}",
            case_art.file_name().unwrap().to_string_lossy()
        ));
        let (r, v) = deploy_json(case_art, &bk, &target, &home, &cwd);
        assert_eq!(r.code, 1, "stdout={} stderr={}", r.stdout, r.stderr);
        assert_eq!(v["ok"], false);
        assert_eq!(v["stage"], "preflight");
        assert_eq!(v["rolled_back"], false);
        let err = v["error"].as_str().unwrap_or("");
        assert!(
            err.contains(expect_err_kw),
            "错误原因应指向 {expect_err_kw} 补检：{err}"
        );
        assert_eq!(hash_map(&target), pre, "预检拒绝后 target 必须零变化");
        assert!(!bk.exists(), "预检失败不得创建 backup_to：{}", bk.display());
    }

    // Symlink injection (file symlink and directory symlink into candidate and target).
    #[cfg(windows)]
    {
        use std::os::windows::fs::{symlink_dir, symlink_file};
        let outside = tmp.path().join("outside-with-mjs");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("evil.mjs"), b"outside").unwrap();

        let sym_art = tmp.path().join("art-with-symlink");
        copy_tree(&art, &sym_art);
        let link_path = sym_art.join("linked-dir");
        let mut symlink_created = false;
        match symlink_dir(&outside, &link_path) {
            Ok(()) => symlink_created = true,
            Err(e1) => {
                eprintln!("symlink_dir 权限/平台原因未创建（{e1}），尝试文件 symlink");
                match symlink_file(outside.join("evil.mjs"), sym_art.join("linked.mjs")) {
                    Ok(()) => {
                        // linked.mjs is skipped by walk_files; ensure deploy catches symlink itself.
                        symlink_created = true;
                    }
                    Err(e2) => eprintln!(
                        "SKIP symlink subcase: symlink_dir err={e1}; symlink_file err={e2}"
                    ),
                }
            }
        }
        if symlink_created {
            let t_sym = tmp.path().join("target-for-sym-art");
            copy_tree(&formal_dir(), &t_sym);
            let pre = hash_map(&t_sym);
            let bk_sym = tmp.path().join("bk-sym");
            let (r, v) = deploy_json(&sym_art, &bk_sym, &t_sym, &home, &cwd);
            assert_eq!(r.code, 1, "含 symlink 候选必须预检拒绝：{v}");
            assert_eq!(v["stage"], "preflight");
            assert_eq!(hash_map(&t_sym), pre);
            assert!(!bk_sym.exists());

            // Symlink inside payload of a rollback backup must also be rejected.
            let (rb_target, rb_bk, _) = prepare_rollback_fixture(tmp.path(), "sym-rb", &art);
            let payload_link = rb_bk.join("payload/linked-outside-dir");
            if symlink_dir(&outside, &payload_link).is_ok() {
                let t_pre = hash_map(&rb_target);
                let (_rr, rv) = rollback_json(&rb_bk, Some(&rb_target), None, &home, &cwd);
                assert_eq!(rv["ok"], false);
                assert_eq!(rv["stage"], "preflight");
                assert_eq!(hash_map(&rb_target), t_pre);
            }
        }

        // Symlink on --target itself must be rejected.
        let real_target = tmp.path().join("real-target-for-link");
        copy_tree(&formal_dir(), &real_target);
        let target_link = tmp.path().join("target-link");
        if symlink_dir(&real_target, &target_link).is_ok() {
            let bk = tmp.path().join("bk-target-link");
            let (r, v) = deploy_json(&art, &bk, &target_link, &home, &cwd);
            assert_eq!(r.code, 1);
            assert_eq!(v["stage"], "preflight");
            assert!(!bk.exists());
        }
    }
}

#[test]
fn l11a_aud01_intent_purity_and_static_no_network_no_stub() {
    let tmp = TempDir::new("aud01");
    let home = tmp.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let intent_path = cargo_root().join("crates/lh-intent");
    let args: Vec<String> = vec![
        "audit-intent-purity".into(),
        intent_path.to_string_lossy().into_owned(),
        "--json".into(),
    ];
    let r = run_tool_full(&args, &home, &tmp.path().join("cwd"), &[], 60);
    assert_eq!(r.code, 0, "stdout={} stderr={}", r.stdout, r.stderr);
    let v: Value = serde_json::from_str(&r.stdout).expect("purity json");
    assert_eq!(v["ok"], true);
    assert_eq!(v["violations"].as_array().map(|a| a.len()), Some(0));
    assert!(v["files_scanned"].as_u64().unwrap_or(0) > 0);
    eprintln!(
        "audit-intent-purity files_scanned={} pub_fns={}",
        v["files_scanned"], v["pub_fns"]
    );

    let base = cargo_root().join("crates/lh-cli");
    let files = [
        (base.join("src/deploy.rs"), false),
        (base.join("src/package.rs"), true),
        (base.join("examples/build_package.rs"), false),
    ];
    for (path, allow_readme_kimi_boundary) in files {
        let text = fs::read_to_string(&path).expect("read source");
        for bad in [
            "TcpStream",
            "reqwest",
            "server.token",
            "/api/",
            "reloadPlugins",
            ":disable",
            ":enable",
            "todo!",
            "unimplemented!",
            "powershell",
            "python",
            "Command::new(\"node\")",
            "Command::new(\"cmd\")",
            "Command::new(\"cmd.exe\")",
            "Command::new(\"sh\")",
            "Command::new(\"bash\")",
            "Command::new(\"kimi.exe\")",
            ".arg(\"kimi.exe\")",
            "C:/Users",
            "C:\\Users",
        ] {
            assert!(!text.contains(bad), "{} 含禁止子串 {bad}", path.display());
        }
        if allow_readme_kimi_boundary {
            assert_eq!(text.matches("kimi.exe").count(), 1);
            assert!(text.contains("`kimi.exe` 自身对脚本命令的内置解释器兜底行为"));
        } else {
            assert_eq!(text.matches("kimi.exe").count(), 0);
        }
        let prod = text.split("\n#[cfg(test)]").next().unwrap_or("");
        assert!(
            !prod.contains(".unwrap()"),
            "{} 生产代码含 .unwrap()",
            path.display()
        );
        assert!(
            !prod.contains(".expect("),
            "{} 生产代码含 .expect(",
            path.display()
        );
        assert!(
            !prod.contains("panic!("),
            "{} 生产代码含 panic!(",
            path.display()
        );
    }
}

#[test]
fn l11a_aud02_deploy_and_rollback_zero_node_process() {
    let _serial = SERIAL_FULL_DEPLOY.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = TempDir::new("aud02");
    let art = build_artifact(tmp.path(), "art");
    let (trap_dir, trap_marker) = make_trap_node(tmp.path());

    // Sanity: trap itself is executable and writes the marker when run.
    let direct = run_child_bounded(
        &mut Command::new(trap_dir.join("node.exe")),
        StdinMode::Null,
        Duration::from_secs(10),
    )
    .unwrap();
    assert_eq!(direct.exit_code, Some(99));
    assert!(
        trap_marker.is_file(),
        "陷阱自检：直接运行 trap 必须写标记文件"
    );
    fs::remove_file(&trap_marker).unwrap();

    let target = tmp.path().join("target");
    copy_tree(&formal_dir(), &target);
    let orig_map = hash_map(&target);
    let backup = tmp.path().join("bk");
    let home = tmp.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let cwd = tmp.path().join("cwd");
    let path_env = poisoned_path_with_trap(&trap_dir);

    let dargs: Vec<String> = vec![
        "deploy".into(),
        "--from".into(),
        art.to_string_lossy().into_owned(),
        "--backup-to".into(),
        backup.to_string_lossy().into_owned(),
        "--target".into(),
        target.to_string_lossy().into_owned(),
        "--json".into(),
    ];
    let dr = run_tool_full(&dargs, &home, &cwd, &[("PATH", &path_env)], 280);
    assert!(!dr.timed_out, "deploy 子进程超时");
    assert_eq!(
        dr.code, 0,
        "deploy stdout={} stderr={}",
        dr.stdout, dr.stderr
    );
    assert!(
        !trap_marker.exists(),
        "deploy 成功路径不得启动 PATH 上的 node 陷阱"
    );

    fs::write(target.join("stray-after-rust.txt"), b"change").unwrap();
    let rargs: Vec<String> = vec![
        "rollback".into(),
        "--from".into(),
        backup.to_string_lossy().into_owned(),
        "--target".into(),
        target.to_string_lossy().into_owned(),
        "--json".into(),
    ];
    let rr = run_tool_full(&rargs, &home, &cwd, &[("PATH", &path_env)], 120);
    assert_eq!(
        rr.code, 0,
        "rollback stdout={} stderr={}",
        rr.stdout, rr.stderr
    );
    assert!(
        !trap_marker.exists(),
        "rollback 还原验证不得启动 PATH 上的 node 陷阱"
    );
    assert_eq!(
        hash_map(&target),
        orig_map,
        "rollback 后目录逐文件 sha 与 2.8.0 原包全等（验证仅由 sha 完成）"
    );
}

#[test]
fn l11a_aud03_bounded_child_normal_timeout_and_large_io() {
    let tmp = TempDir::new("aud03");
    let fix = tmp.path().join("fixtures");

    // 1. Exact short output byte completeness (exit code 7 preserved, stderr not mixed into stdout).
    let hello = compile_fixture_exe(
        &fix,
        "hello",
        "fn main() { use std::io::Write; let mut o = std::io::stdout(); o.write_all(b\"HELLO_BOUNDED\\n\").unwrap(); o.flush().unwrap(); let mut e = std::io::stderr(); e.write_all(b\"ERR_LINE\\n\").unwrap(); e.flush().unwrap(); std::process::exit(7); }",
    );
    let mut hc = Command::new(&hello);
    hc.current_dir(tmp.path());
    let h = run_child_bounded(&mut hc, StdinMode::Null, Duration::from_secs(10)).unwrap();
    assert!(!h.timed_out);
    assert_eq!(h.exit_code, Some(7));
    assert_eq!(h.stdout, b"HELLO_BOUNDED\n");
    assert_eq!(h.stderr, b"ERR_LINE\n");

    // 2a. Timeout against real lighthouse-mcp.exe with caller-held open stdin pipe (child blocks on stdin).
    let mut mcp_cmd = Command::new(mcp_bin());
    mcp_cmd
        .current_dir(tmp.path())
        .env("KIMI_CODE_HOME", tmp.path().join("mcp-home"))
        .env("LIGHTHOUSE_NO_CLIPBOARD", "1");
    let start = Instant::now();
    let m = run_child_bounded(
        &mut mcp_cmd,
        StdinMode::HoldOpen,
        Duration::from_millis(1500),
    )
    .unwrap();
    let elapsed = start.elapsed();
    assert!(
        m.timed_out,
        "stdin 保持打开不输入时 lighthouse-mcp 应超时未自行退出"
    );
    assert!(
        elapsed < Duration::from_secs(10),
        "超时 kill 必须在 10s 内返回，实测 {elapsed:?}"
    );
    assert!(
        elapsed >= Duration::from_millis(1200),
        "不应在超时阈值前提前误判：{elapsed:?}"
    );

    // 2b. Timeout against a 30s sleeper exe gets killed promptly.
    let sleeper = compile_fixture_exe(
        &fix,
        "sleeper",
        "fn main() { std::thread::sleep(std::time::Duration::from_secs(30)); }",
    );
    let mut sc = Command::new(&sleeper);
    sc.current_dir(tmp.path());
    let start2 = Instant::now();
    let s = run_child_bounded(&mut sc, StdinMode::Null, Duration::from_millis(500)).unwrap();
    assert!(s.timed_out);
    assert!(start2.elapsed() < Duration::from_secs(5));

    // 3. Large simultaneous stdout+stderr flood (2 MiB each = 4 MiB total) does not deadlock or lose bytes.
    let emit = compile_fixture_exe(
        &fix,
        "emit",
        "fn main() { use std::io::Write; let buf = [b'x'; 1024]; for i in 0..2048u32 { let ch = b'a' + (i % 26) as u8; let block = [ch; 1024]; std::io::stdout().write_all(&block).unwrap(); std::io::stderr().write_all(&buf).unwrap(); } std::io::stdout().flush().unwrap(); std::io::stderr().flush().unwrap(); }",
    );
    let mut ec = Command::new(&emit);
    ec.current_dir(tmp.path());
    let e = run_child_bounded(&mut ec, StdinMode::Null, Duration::from_secs(30)).unwrap();
    assert!(!e.timed_out, "4MB 双管道输出不应超时死锁");
    assert_eq!(e.exit_code, Some(0));
    assert_eq!(e.stdout.len(), 2 * 1024 * 1024);
    assert_eq!(e.stderr.len(), 2 * 1024 * 1024);

    let mut expected_out = Vec::with_capacity(2 * 1024 * 1024);
    for i in 0..2048u32 {
        expected_out.extend(std::iter::repeat_n(b'a' + (i % 26) as u8, 1024));
    }
    assert_eq!(
        sha256_hex(&e.stdout),
        sha256_hex(&expected_out),
        "stdout 2MB 内容逐字节全等"
    );
    assert_eq!(
        sha256_hex(&e.stderr),
        sha256_hex(&vec![b'x'; 2 * 1024 * 1024]),
        "stderr 2MB 内容逐字节全等"
    );
}

#[test]
fn l11a_cli01_process_usage_help_and_preflight_json() {
    let tmp = TempDir::new("cli01");
    let home = tmp.path().join("home");
    fs::create_dir_all(home.join("lighthouse")).unwrap();
    fs::write(home.join("lighthouse/sentinel-home.txt"), b"home").unwrap();
    let cwd = tmp.path().join("cwd");
    fs::create_dir_all(&cwd).unwrap();
    fs::write(cwd.join("sentinel.txt"), b"cwd").unwrap();
    let home_before = file_list_shallow_or_tree(&home);
    let cwd_before = file_list_shallow_or_tree(&cwd);

    let cases: Vec<Vec<&str>> = vec![
        vec!["deploy", "--from", "a", "--backup-to"],
        vec!["deploy", "--from", "a", "--from", "b", "--backup-to", "bk"],
        vec!["deploy", "--from", "a", "--backup-to", "bk", "--target"],
        vec![
            "deploy",
            "--from",
            "a",
            "--backup-to",
            "bk",
            "--target",
            "t1",
            "--target",
            "t2",
        ],
        vec![
            "deploy",
            "--json",
            "--json",
            "--from",
            "a",
            "--backup-to",
            "bk",
        ],
        vec!["deploy", "--from", "", "--backup-to", "bk"],
        vec!["deploy", "--from", "--weird", "--backup-to", "bk"],
        vec![
            "deploy",
            "--from",
            "a",
            "--backup-to",
            "bk",
            "--export-dir",
            "x",
        ],
        vec!["deploy", "--from", "a", "--backup-to", "bk", "positional"],
        vec!["rollback", "--from", "a", "--backup-to", "bk"],
        vec!["rollback", "--from", "a", "--target", "t", "--target", "t2"],
        vec!["rollback", "--from", "a", "--json", "--bogus"],
        vec!["rollback", "--from", "--json"],
        vec!["rollback", "--export-dir", "exp"],
    ];
    for c in cases {
        for add_json in [false, true] {
            let mut full: Vec<String> = c.iter().map(|s| s.to_string()).collect();
            if add_json {
                full.push("--json".into());
            }
            let r = run_tool_full(&full, &home, &cwd, &[], 20);
            assert_eq!(
                r.code, 2,
                "args={full:?} code={} stdout={}",
                r.code, r.stdout
            );
            assert!(
                r.raw_stdout.is_empty(),
                "用法错误 stdout 必须为空（含 --json）args={full:?} stdout={}",
                r.stdout
            );
            assert!(!r.raw_stderr.is_empty(), "stderr 必须非空 args={full:?}");
        }
    }
    assert_eq!(
        file_list_shallow_or_tree(&home),
        home_before,
        "usage exit 2 后 home 文件树不变"
    );
    assert_eq!(
        file_list_shallow_or_tree(&cwd),
        cwd_before,
        "usage exit 2 后 cwd 不变"
    );

    for help_args in [
        vec!["deploy", "--help"],
        vec!["deploy", "--from", "x", "--help", "--bogus"],
        vec!["deploy", "-h"],
        vec!["rollback", "--help"],
        vec!["rollback", "-h", "--json"],
    ] {
        let full: Vec<String> = help_args.iter().map(|s| s.to_string()).collect();
        let r = run_tool_full(&full, &home, &cwd, &[], 20);
        assert_eq!(r.code, 0, "args={full:?}");
        assert!(r.stderr.is_empty(), "help stderr={}", r.stderr);
        assert!(
            r.stdout.contains("--from") && r.stdout.contains("用法"),
            "stdout={}",
            r.stdout
        );
        assert!(!r.stdout.contains("尚未实现"));
    }
    assert_eq!(file_list_shallow_or_tree(&home), home_before);
    assert_eq!(file_list_shallow_or_tree(&cwd), cwd_before);

    let miss_from = tmp.path().join("missing-from");
    let miss_bk = tmp.path().join("missing-bk");
    let dargs: Vec<String> = vec![
        "deploy".into(),
        "--from".into(),
        miss_from.to_string_lossy().into_owned(),
        "--backup-to".into(),
        miss_bk.to_string_lossy().into_owned(),
        "--json".into(),
    ];
    let r = run_tool_full(&dargs, &home, &cwd, &[], 20);
    assert_eq!(r.code, 1);
    let v: Value = serde_json::from_str(&r.stdout).expect("pure json on exit 1");
    assert_eq!(v["ok"], false);
    assert_eq!(v["stage"], "preflight");
    assert_eq!(v["rolled_back"], false);
    assert!(!miss_bk.exists());
    assert!(!home.join("plugins").exists(), "默认 target 不被创建");
    assert_eq!(file_list_shallow_or_tree(&home), home_before);
    assert_eq!(file_list_shallow_or_tree(&cwd), cwd_before);
}

#[test]
fn l11a_dpl01_rbk01_rel01_full_cycle_space_cn() {
    let _serial = SERIAL_FULL_DEPLOY.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = TempDir::new("dpl01-cycle");
    let art = build_artifact(tmp.path(), "art");
    let art_map = hash_map(&art);

    let parent = tmp.path().join("managed space 含中文");
    fs::create_dir_all(&parent).unwrap();
    let target = parent.join("lighthouse");
    copy_tree(&formal_dir(), &target);
    let orig_map = hash_map(&target);
    let orig_count = orig_map.len() as u64;
    assert_eq!(orig_count, 12);

    let home = tmp.path().join("home");
    fs::create_dir_all(home.join("lighthouse")).unwrap();
    let state_bytes = b"{\"version\":3,\"sessions\":{},\"goals\":{},\"handoffs\":[]}\n";
    fs::write(home.join("lighthouse/state.json"), state_bytes).unwrap();
    let cwd = tmp.path().join("caller-cwd");

    // ---- Positive deploy on space+Chinese target path (DPL-01 + REL-01) ----
    let b1 = tmp.path().join("backup-pos-1");
    let (dr, dj) = deploy_json(&art, &b1, &target, &home, &cwd);
    assert_eq!(dr.code, 0, "stdout={} stderr={}", dr.stdout, dr.stderr);
    assert_eq!(dj["kind"], "lighthouse-deploy-receipt");
    assert_eq!(dj["format_version"], 1);
    assert_eq!(dj["ok"], true);
    assert_eq!(dj["stage"], "done");
    assert_eq!(dj["rolled_back"], false);
    assert!(dj["restore_verified"].is_null());
    assert_eq!(dj["audit_pass"], 7);
    assert_eq!(dj["audit_fail"], 0);
    assert_eq!(dj["mcp_smoke_ok"], true);
    assert_eq!(dj["mcp_tool_count"], 17);
    assert_eq!(dj["selftest_pass"], 302);
    assert_eq!(dj["selftest_fail"], 0);
    assert_eq!(dj["restart_required"], true);
    assert_eq!(dj["host_reloaded"], false);
    assert_eq!(dj["quarantine_cleanup_pending"], json!([]));
    assert!(dj["error"].is_null());

    assert_eq!(
        hash_map(&target),
        art_map,
        "target 必须与候选 10 文件 sha 全等"
    );
    assert!(!target.join("assistant").exists());
    assert!(!target.join("hooks").exists());

    assert_eq!(
        hash_map(&b1.join("payload")),
        orig_map,
        "payload 必须等于部署前 2.8.0 原树"
    );
    let bm_bytes = fs::read(b1.join("backup-manifest.json")).unwrap();
    let bm_sha_before = sha256_hex(&bm_bytes);
    let bm: Value = serde_json::from_slice(&bm_bytes).unwrap();
    assert_eq!(bm["kind"], "lighthouse-plugin-backup");
    assert_eq!(bm["format_version"], 1);
    assert_eq!(bm["target_original_version"], "2.8.0");
    let bm_files = bm["files"].as_array().unwrap();
    assert_eq!(bm_files.len(), orig_count as usize);
    for entry in bm_files {
        let p = entry["path"].as_str().unwrap();
        let actual = orig_map.get(p).expect("manifest path in orig");
        assert_eq!(entry["bytes"].as_u64().unwrap(), actual.0);
        assert_eq!(entry["sha256"].as_str().unwrap(), actual.1);
    }

    let receipt_disk_bytes =
        fs::read(b1.join("deploy-receipt.json")).expect("deploy-receipt.json 存在");
    let receipt_disk: Value = serde_json::from_slice(&receipt_disk_bytes).unwrap();
    assert_eq!(
        receipt_disk, dj,
        "落盘 deploy-receipt.json 必须与 stdout JSON 字段全等"
    );

    let mut root_entries: Vec<String> = fs::read_dir(&b1)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    root_entries.sort();
    assert_eq!(
        root_entries,
        vec!["backup-manifest.json", "deploy-receipt.json", "payload"]
    );
    assert!(
        lh_temp_leftovers(&parent).is_empty(),
        "target 同级不得有 .lh-* 残留"
    );

    // External independent checks on target binaries (fresh temp KIMI_CODE_HOME).
    let ext_home = tmp.path().join("ext-home");
    fs::create_dir_all(&ext_home).unwrap();
    let t_tool = target.join("bin/lighthouse-tool.exe");
    let t_s = target.to_string_lossy().into_owned();
    let ext_audit_args: Vec<String> = vec!["audit-no-node".into(), t_s.clone()];
    let mut ext_audit_cmd = Command::new(&t_tool);
    ext_audit_cmd
        .args(&ext_audit_args)
        .env("KIMI_CODE_HOME", &ext_home)
        .env("LIGHTHOUSE_NO_CLIPBOARD", "1");
    for k in EVIDENCE_KEYS {
        ext_audit_cmd.env_remove(k);
    }
    let ea =
        run_child_bounded(&mut ext_audit_cmd, StdinMode::Null, Duration::from_secs(60)).unwrap();
    assert_eq!(ea.exit_code, Some(0));
    assert!(String::from_utf8_lossy(&ea.stdout).contains("结果：7/7 通过"));

    let mcp_exe = target.join("bin/lighthouse-mcp.exe");
    let mut mcp_cmd = Command::new(&mcp_exe);
    mcp_cmd
        .current_dir(&ext_home)
        .env("KIMI_CODE_HOME", &ext_home)
        .env("LIGHTHOUSE_NO_CLIPBOARD", "1");
    for k in EVIDENCE_KEYS {
        mcp_cmd.env_remove(k);
    }
    let rpc_input = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2024-11-05\",\"capabilities\":{},\"clientInfo\":{\"name\":\"l11a-ext\",\"version\":\"1\"}}}\n{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\",\"params\":{}}\n{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\",\"params\":{}}\n".to_vec();
    let mo = run_child_bounded(
        &mut mcp_cmd,
        StdinMode::WriteThenClose(rpc_input),
        Duration::from_secs(20),
    )
    .unwrap();
    assert_eq!(
        mo.exit_code,
        Some(0),
        "mcp stderr={}",
        String::from_utf8_lossy(&mo.stderr)
    );
    let mut tool_names = BTreeSet::new();
    for line in String::from_utf8(mo.stdout).unwrap().lines() {
        if line.trim().is_empty() {
            continue;
        }
        let v: Value = serde_json::from_str(line).unwrap();
        if v.get("id").and_then(Value::as_u64) == Some(2) {
            for t in v["result"]["tools"].as_array().unwrap() {
                tool_names.insert(t["name"].as_str().unwrap().to_string());
            }
        }
    }
    assert_eq!(tool_names.len(), 17);
    assert!(tool_names.contains("record_continuation_directive"));
    assert!(tool_names.contains("trace_wire"));

    // ---- Perturb target then rollback via default source_target (RBK-01 + REL-01) ----
    fs::write(target.join("stray.txt"), b"stray garbage").unwrap();
    fs::remove_file(target.join("README.md")).unwrap();
    assert_ne!(hash_map(&target), orig_map);

    let (rr, rj) = rollback_json(&b1, None, None, &home, &cwd);
    assert_eq!(rr.code, 0, "stdout={} stderr={}", rr.stdout, rr.stderr);
    assert_eq!(rj["kind"], "lighthouse-rollback-receipt");
    assert_eq!(rj["ok"], true);
    assert_eq!(rj["stage"], "done");
    assert_eq!(rj["restore_verified"], true);
    assert_eq!(rj["restored_file_count"].as_u64().unwrap(), orig_count);
    assert_eq!(rj["host_reloaded"], false);
    assert_eq!(rj["restart_required"], true);
    assert_eq!(rj["quarantine_cleanup_pending"], json!([]));
    assert_eq!(rj["state_v4_export"]["required"], false);
    assert_eq!(rj["state_v4_export"]["exported"], false);
    assert!(rj["error"].is_null());

    assert_eq!(
        hash_map(&target),
        orig_map,
        "回滚后 target 与原始 2.8.0 目录文件集合/bytes/sha 100% 全等"
    );
    let restored_m: Value =
        serde_json::from_str(&fs::read_to_string(target.join("kimi.plugin.json")).unwrap())
            .unwrap();
    assert_eq!(
        restored_m["mcpServers"]["lighthouse-assistant"]["command"], "node",
        "仅核对字段字符串不运行"
    );

    assert_eq!(
        hash_map(&b1.join("payload")),
        orig_map,
        "回滚后 payload 不变"
    );
    assert_eq!(
        sha256_hex(&fs::read(b1.join("backup-manifest.json")).unwrap()),
        bm_sha_before
    );
    assert!(lh_temp_leftovers(&parent).is_empty());

    // Cross-command receipt consistency (REL-01).
    assert_eq!(dj["target"], rj["target"]);
    assert_eq!(dj["host_reloaded"], false);
    assert_eq!(rj["host_reloaded"], false);
    assert_eq!(
        fs::read(home.join("lighthouse/state.json")).unwrap(),
        state_bytes
    );
}

#[test]
fn l11a_dpl02_default_target_and_repeat_deploy() {
    let _serial = SERIAL_FULL_DEPLOY.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = TempDir::new("dpl02");
    let art = build_artifact(tmp.path(), "art");
    let art_map = hash_map(&art);

    let home = tmp.path().join("home");
    let default_target = home.join("plugins").join("managed").join("lighthouse");
    copy_tree(&formal_dir(), &default_target);
    fs::create_dir_all(home.join("lighthouse")).unwrap();
    let state_bytes =
        b"{\"version\":3,\"sessions\":{},\"goals\":{},\"handoffs\":[],\"sentinel\":\"keep-me\"}\n";
    let config_bytes = b"{\"launch\":\"none\"}\n";
    fs::write(home.join("lighthouse/state.json"), state_bytes).unwrap();
    fs::write(home.join("lighthouse/config.json"), config_bytes).unwrap();
    let cwd = tmp.path().join("cwd");

    // Omit --target: must default to <KIMI_CODE_HOME>/plugins/managed/lighthouse.
    let bk1 = tmp.path().join("bk1");
    let args1: Vec<String> = vec![
        "deploy".into(),
        "--from".into(),
        art.to_string_lossy().into_owned(),
        "--backup-to".into(),
        bk1.to_string_lossy().into_owned(),
        "--json".into(),
    ];
    let r1 = run_tool_full(&args1, &home, &cwd, &[], 280);
    assert_eq!(r1.code, 0, "stdout={} stderr={}", r1.stdout, r1.stderr);
    let j1: Value = serde_json::from_str(&r1.stdout).unwrap();
    assert_eq!(j1["ok"], true);
    assert_eq!(j1["selftest_pass"], 302);
    assert_eq!(hash_map(&default_target), art_map);
    assert_eq!(hash_map(&bk1.join("payload")), hash_map(&formal_dir()));

    // Repeat deploy on already-Rust target to a second backup dir.
    let bk2 = tmp.path().join("bk2");
    let args2: Vec<String> = vec![
        "deploy".into(),
        "--from".into(),
        art.to_string_lossy().into_owned(),
        "--backup-to".into(),
        bk2.to_string_lossy().into_owned(),
        "--json".into(),
    ];
    let r2 = run_tool_full(&args2, &home, &cwd, &[], 280);
    assert_eq!(r2.code, 0, "stdout={} stderr={}", r2.stdout, r2.stderr);
    let j2: Value = serde_json::from_str(&r2.stdout).unwrap();
    assert_eq!(j2["ok"], true);
    assert_eq!(j2["selftest_pass"], 302);
    assert_eq!(hash_map(&default_target), art_map);
    assert_eq!(
        hash_map(&bk2.join("payload")),
        art_map,
        "第二次备份 payload 必须等于当时（第一次部署后的 Rust）目标，而非硬编码 Node"
    );
    let p_m: Value =
        serde_json::from_str(&fs::read_to_string(bk2.join("payload/kimi.plugin.json")).unwrap())
            .unwrap();
    assert_eq!(
        p_m["mcpServers"]["lighthouse-assistant"]["command"],
        "./bin/lighthouse-mcp.exe"
    );

    assert_eq!(
        fs::read(home.join("lighthouse/state.json")).unwrap(),
        state_bytes
    );
    assert_eq!(
        fs::read(home.join("lighthouse/config.json")).unwrap(),
        config_bytes
    );
    assert!(lh_temp_leftovers(default_target.parent().unwrap()).is_empty());
}

#[test]
fn l11a_dpl03_overlap_nonempty_symlink_and_backup_safety() {
    let tmp = TempDir::new("dpl03");
    let art = build_artifact(tmp.path(), "art");
    let target = tmp.path().join("target");
    copy_tree(&formal_dir(), &target);
    let target_pre = hash_map(&target);
    let art_pre = hash_map(&art);
    let home = tmp.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let cwd = tmp.path().join("cwd");

    let run_case = |label: &str, from: &Path, target_arg: &Path, bk: &Path| {
        let bk_pre_exists = bk.exists();
        let bk_pre = if bk_pre_exists && bk.is_dir() {
            hash_map(bk)
        } else {
            BTreeMap::new()
        };
        let (r, v) = deploy_json(from, bk, target_arg, &home, &cwd);
        assert_eq!(
            r.code, 1,
            "{label} 应 exit 1：stdout={} stderr={}",
            r.stdout, r.stderr
        );
        assert_eq!(v["ok"], false, "{label}");
        assert_eq!(v["stage"], "preflight", "{label}: {v}");
        assert_eq!(v["rolled_back"], false);
        assert_eq!(hash_map(&target), target_pre, "{label} target 不得变化");
        assert_eq!(hash_map(&art), art_pre, "{label} from 不得变化");
        if !bk_pre_exists {
            assert!(!bk.exists(), "{label} 原本不存在的 backup 不应被创建");
        } else if bk.is_dir() {
            assert_eq!(hash_map(bk), bk_pre, "{label} 非空 backup 原内容不得改动");
        }
    };

    // 1. backup_to inside target
    run_case("bk-inside-target", &art, &target, &target.join("bk-inside"));
    // 2. from == target (separate copy so we also verify cand dir itself untouched)
    let cand_t = tmp.path().join("cand-as-target");
    copy_tree(&art, &cand_t);
    let ct_pre = hash_map(&cand_t);
    let r2 = run_tool(
        &[
            "deploy",
            "--from",
            cand_t.to_str().unwrap(),
            "--backup-to",
            tmp.path().join("bk2").to_str().unwrap(),
            "--target",
            cand_t.to_str().unwrap(),
            "--json",
        ],
        &home,
        &cwd,
    );
    assert_eq!(r2.code, 1);
    let j2: Value = serde_json::from_str(&r2.stdout).unwrap();
    assert_eq!(j2["stage"], "preflight");
    assert_eq!(hash_map(&cand_t), ct_pre);

    // 3. backup_to == from
    run_case("bk-eq-from", &art, &target, &art);

    // 4. backup_to exists and non-empty
    let bk_nonempty = tmp.path().join("bk-nonempty");
    fs::create_dir_all(&bk_nonempty).unwrap();
    fs::write(bk_nonempty.join("sentinel.bin"), b"KEEP SENTINEL").unwrap();
    run_case("bk-nonempty", &art, &target, &bk_nonempty);
    assert_eq!(
        fs::read(bk_nonempty.join("sentinel.bin")).unwrap(),
        b"KEEP SENTINEL"
    );
    assert_eq!(fs::read_dir(&bk_nonempty).unwrap().count(), 1);

    // 5. backup_to is a regular file
    let bk_file = tmp.path().join("bk-as-file");
    fs::write(&bk_file, b"file bytes").unwrap();
    let r5 = run_tool(
        &[
            "deploy",
            "--from",
            art.to_str().unwrap(),
            "--backup-to",
            bk_file.to_str().unwrap(),
            "--target",
            target.to_str().unwrap(),
            "--json",
        ],
        &home,
        &cwd,
    );
    assert_eq!(r5.code, 1);
    assert_eq!(fs::read(&bk_file).unwrap(), b"file bytes");

    // Extra: backup_to parent directory nonexistent -> reject
    run_case(
        "bk-parent-missing",
        &art,
        &target,
        &tmp.path().join("no-such-parent/bk"),
    );

    #[cfg(windows)]
    {
        use std::os::windows::fs::symlink_dir;
        let target_with_link = tmp.path().join("target-with-symlink");
        copy_tree(&formal_dir(), &target_with_link);
        let outside = tmp.path().join("outside-dir");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("hidden.mjs"), b"x").unwrap();
        if symlink_dir(&outside, target_with_link.join("sub-link")).is_ok() {
            let t_pre = snapshot_with_links(&target_with_link);
            let bk = tmp.path().join("bk-sym-target");
            let (r, v) = deploy_json(&art, &bk, &target_with_link, &home, &cwd);
            assert_eq!(r.code, 1);
            assert_eq!(v["stage"], "preflight");
            assert_eq!(snapshot_with_links(&target_with_link), t_pre);
            assert!(!bk.exists());
        } else {
            eprintln!("SKIP target symlink creation: insufficient privilege on this host");
        }
    }

    assert_eq!(hash_map(&target), target_pre);
    assert_eq!(hash_map(&art), art_pre);
}

#[test]
fn l11a_dpl04_bad_candidate_preflight_matrix() {
    let tmp = TempDir::new("dpl04");
    let art = build_artifact(tmp.path(), "art");
    let target = tmp.path().join("target");
    copy_tree(&formal_dir(), &target);
    let pre_target = hash_map(&target);
    let home = tmp.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let cwd = tmp.path().join("cwd");

    let pre_empty_bk = tmp.path().join("pre-existing-empty-bk");
    fs::create_dir_all(&pre_empty_bk).unwrap();

    let mut variants: Vec<PathBuf> = Vec::new();

    let va = tmp.path().join("bad-a");
    copy_tree(&art, &va);
    fs::write(va.join("x.mjs"), b"bad").unwrap();
    variants.push(va);

    let vb = tmp.path().join("bad-b");
    copy_tree(&art, &vb);
    let mut rmb = fs::read_to_string(vb.join("README.md")).unwrap();
    rmb.push_str("\n运行需要 Node.js 支持\n");
    fs::write(vb.join("README.md"), rmb).unwrap();
    variants.push(vb);

    let vc = tmp.path().join("bad-c");
    copy_tree(&art, &vc);
    fs::write(vc.join("bin/extra-note.txt"), b"plain text").unwrap();
    variants.push(vc);

    let vd = tmp.path().join("bad-d");
    copy_tree(&art, &vd);
    fs::remove_file(vd.join("bin/lighthouse-mcp.exe")).unwrap();
    variants.push(vd);

    let vd2 = tmp.path().join("bad-d2");
    copy_tree(&art, &vd2);
    let mp = vd2.join("kimi.plugin.json");
    let mut mv: Value = serde_json::from_str(&fs::read_to_string(&mp).unwrap()).unwrap();
    mv["mcpServers"]["lighthouse-assistant"]["command"] = json!("./bin/lighthouse-ghost.exe");
    fs::write(&mp, serde_json::to_string_pretty(&mv).unwrap()).unwrap();
    variants.push(vd2);

    for (i, bad) in variants.iter().enumerate() {
        let bk_missing = tmp.path().join(format!("bk-missing-{i}"));
        let (r, v) = deploy_json(bad, &bk_missing, &target, &home, &cwd);
        assert_eq!(
            r.code, 1,
            "variant {i} stdout={} stderr={}",
            r.stdout, r.stderr
        );
        assert_eq!(v["ok"], false);
        assert_eq!(v["stage"], "preflight");
        assert_eq!(v["rolled_back"], false);
        assert_eq!(hash_map(&target), pre_target, "variant {i} target 不得改动");
        assert!(
            !bk_missing.exists(),
            "variant {i} 未预建 backup_to 不得被创建"
        );

        let (r2, v2) = deploy_json(bad, &pre_empty_bk, &target, &home, &cwd);
        assert_eq!(r2.code, 1);
        assert_eq!(v2["stage"], "preflight");
        assert!(
            pre_empty_bk.exists() && fs::read_dir(&pre_empty_bk).unwrap().count() == 0,
            "预建空目录须保持空目录"
        );
        assert_eq!(hash_map(&target), pre_target);
    }
}

#[test]
fn l11a_dpl05_rel02_selftest_fail_auto_rollback() {
    let tmp = TempDir::new("dpl05");
    let art = build_artifact(tmp.path(), "art");
    let bad_art = tmp.path().join("bad-art-selftest");
    copy_tree(&art, &bad_art);

    let fx_dir = tmp.path().join("fx-src");
    let fake_tool = compile_fixture_exe(
        &fx_dir,
        "fake-tool",
        "fn main() { eprintln!(\"INJECTED_TOOL_FAIL\"); println!(\"not a summary\"); std::process::exit(1); }",
    );
    fs::copy(&fake_tool, bad_art.join("bin/lighthouse-tool.exe")).unwrap();

    // Candidate with broken selftest exe must STILL pass static audit-no-node 7/7.
    let audit = audit_no_node(&bad_art);
    assert_eq!(
        (audit.pass, audit.fail),
        (7, 0),
        "故障候选静态审计仍须 7/7：{}",
        audit.render_text()
    );

    let target = tmp.path().join("target");
    copy_tree(&formal_dir(), &target);
    let pre_map = hash_map(&target);
    let home = tmp.path().join("home");
    fs::create_dir_all(home.join("lighthouse")).unwrap();
    let st_b = b"{\"version\":4,\"sessions\":{},\"goals\":{},\"handoffs\":[]}\n";
    let cf_b = b"{\"launch\":\"none\"}\n";
    fs::write(home.join("lighthouse/state.json"), st_b).unwrap();
    fs::write(home.join("lighthouse/config.json"), cf_b).unwrap();
    let cwd = tmp.path().join("cwd");

    let bk = tmp.path().join("bk-fail");
    let (r, v) = deploy_json(&bad_art, &bk, &target, &home, &cwd);
    assert_eq!(r.code, 1, "selftest 失败必须 exit 1；stdout={}", r.stdout);
    assert_eq!(v["ok"], false);
    assert_eq!(v["stage"], "selftest");
    assert_eq!(
        v["mcp_smoke_ok"], true,
        "MCP smoke 应先于 selftest 通过：{v}"
    );
    assert_eq!(v["mcp_tool_count"], 17);
    assert_eq!(v["audit_pass"], 7);
    assert_eq!(v["audit_fail"], 0);
    assert_eq!(v["rolled_back"], true);
    assert_eq!(v["restore_verified"], true);
    assert_eq!(v["restart_required"], false);
    assert_eq!(v["host_reloaded"], false);
    assert_eq!(v["quarantine_cleanup_pending"], json!([]));
    let err_s = v["error"].as_str().unwrap_or("");
    let tail_s = v["selftest_tail"].as_str().unwrap_or("");
    assert!(
        err_s.contains("INJECTED_TOOL_FAIL") || tail_s.contains("INJECTED_TOOL_FAIL"),
        "error={err_s} tail={tail_s}"
    );
    assert!(
        tail_s.contains("INJECTED_TOOL_FAIL"),
        "selftest_tail 应保留 stderr 尾部：{tail_s}"
    );

    assert_eq!(
        hash_map(&target),
        pre_map,
        "自动回滚后 target 必须与部署前 2.8.0 全文件 sha 全等"
    );
    assert_eq!(hash_map(&bk.join("payload")), pre_map);
    assert!(
        lh_temp_leftovers(target.parent().unwrap()).is_empty(),
        "不得残留 .lh-* 临时目录"
    );

    assert_eq!(fs::read(home.join("lighthouse/state.json")).unwrap(), st_b);
    assert_eq!(fs::read(home.join("lighthouse/config.json")).unwrap(), cf_b);

    // REL-02: receipt on disk equals stdout JSON and is single object.
    let disk_receipt: Value =
        serde_json::from_slice(&fs::read(bk.join("deploy-receipt.json")).unwrap()).unwrap();
    assert_eq!(disk_receipt, v);
    assert_eq!(disk_receipt["restore_verified"], true);
}

#[test]
fn l11a_dpl06_mcp_smoke_fail_auto_rollback() {
    let tmp = TempDir::new("dpl06");
    let art = build_artifact(tmp.path(), "art");
    let home = tmp.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let cwd = tmp.path().join("cwd");

    let fx_dir = tmp.path().join("fx");
    let non_mcp = compile_fixture_exe(
        &fx_dir,
        "fake-mcp-text",
        "fn main() { println!(\"NOT_MCP\"); std::process::exit(0); }",
    );
    let exit2_mcp = compile_fixture_exe(
        &fx_dir,
        "fake-mcp-exit2",
        "fn main() { std::process::exit(2); }",
    );

    for (idx, fake_exe) in [&non_mcp, &exit2_mcp].iter().enumerate() {
        let bad_art = tmp.path().join(format!("bad-art-mcp-{idx}"));
        copy_tree(&art, &bad_art);
        fs::copy(fake_exe, bad_art.join("bin/lighthouse-mcp.exe")).unwrap();
        assert_eq!(
            audit_no_node(&bad_art).pass,
            7,
            "假 mcp 静态 audit 仍须 7/7"
        );

        let target = tmp.path().join(format!("target-{idx}"));
        copy_tree(&formal_dir(), &target);
        let pre_map = hash_map(&target);
        let bk = tmp.path().join(format!("bk-mcp-{idx}"));
        let (r, v) = deploy_json(&bad_art, &bk, &target, &home, &cwd);
        assert_eq!(r.code, 1);
        assert_eq!(v["ok"], false);
        assert_eq!(v["stage"], "mcp_smoke");
        assert_eq!(v["mcp_smoke_ok"], false);
        assert!(v["mcp_tool_count"].is_null());
        assert_eq!(v["rolled_back"], true);
        assert_eq!(v["restore_verified"], true);
        assert_eq!(
            hash_map(&target),
            pre_map,
            "MCP 失败自动还原后 target 与 pre 全等"
        );
        assert!(lh_temp_leftovers(target.parent().unwrap()).is_empty());
        let err = v["error"].as_str().unwrap_or("");
        if idx == 0 {
            assert!(
                err.contains("非 JSON") || err.contains("NOT_MCP"),
                "非 JSON 输出应定位到 smoke 错误：{err}"
            );
        } else {
            assert!(
                err.contains("退出码") || err.contains("exit"),
                "exit 2 错误原因应明确：{err}"
            );
        }
    }
}

#[test]
fn l11a_dpl07_locked_exe_m00d_either_consistent_outcome() {
    let _serial = SERIAL_FULL_DEPLOY.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = TempDir::new("dpl07");
    let art = build_artifact(tmp.path(), "art");
    let art_map = hash_map(&art);
    let home = tmp.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let cwd = tmp.path().join("cwd");
    let bk = tmp.path().join("bk-dpl07");

    let target = tmp.path().join("target-with-locked-bin");
    copy_tree(&formal_dir(), &target);
    fs::create_dir_all(target.join("bin")).unwrap();
    let locker = compile_fixture_exe(
        &tmp.path().join("locker-src"),
        "locker",
        "fn main() { std::thread::sleep(std::time::Duration::from_secs(20)); }",
    );
    let locker_in_target = target.join("bin/locker.exe");
    fs::copy(&locker, &locker_in_target).unwrap();

    let mut child = Command::new(&locker_in_target)
        .current_dir(target.join("bin"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn locker");
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        child.try_wait().unwrap().is_none(),
        "locker 必须在 deploy 期间仍在运行"
    );
    let mut guard = KillChildGuard(Some(child));

    let pre_map = hash_map(&target);
    let args: Vec<String> = vec![
        "deploy".into(),
        "--from".into(),
        art.to_string_lossy().into_owned(),
        "--backup-to".into(),
        bk.to_string_lossy().into_owned(),
        "--target".into(),
        target.to_string_lossy().into_owned(),
        "--json".into(),
    ];
    let r = run_tool_full(&args, &home, &cwd, &[], 280);
    let v: Value = serde_json::from_str(&r.stdout).expect("deploy json");
    assert!(!r.timed_out, "deploy 超时");
    let post_map = hash_map(&target);

    println!(
        "DPL07_RECEIPT stage={} ok={} rolled_back={} restore_verified={} quarantine_pending={}",
        v["stage"],
        v["ok"],
        v["rolled_back"],
        v["restore_verified"],
        v["quarantine_cleanup_pending"]
    );

    if r.code == 0 {
        assert_eq!(v["ok"], true, "成功回执须 ok:true");
        assert_eq!(v["rolled_back"], false);
        assert_eq!(
            post_map, art_map,
            "结局 A：deploy 成功时 target 必须精确等于候选 10 文件（无 locker 残留）"
        );
        assert_eq!(audit_no_node(&target).pass, 7);
        println!("DPL07_OBSERVED_BRANCH=A success with target exact candidate set");
    } else {
        assert_eq!(
            r.code, 1,
            "失败只允许 exit 1 运行失败（fail-closed 自动回滚）"
        );
        assert_eq!(v["ok"], false);
        assert_eq!(v["rolled_back"], true);
        assert_eq!(v["restore_verified"], true, "回滚校验失败一次即不通过：{v}");
        assert_eq!(
            post_map, pre_map,
            "结局 B：fail-closed 自动回滚后 target 必须与部署前快照全等"
        );
        println!("DPL07_OBSERVED_BRANCH=B fail-closed auto rollback verified");
    }

    // Either outcome must be one complete consistent state, never half-old half-new.
    assert!(post_map == art_map || post_map == pre_map);

    // Kill and reap locker before cleaning leftover quarantine.
    guard.kill_now();
    std::thread::sleep(Duration::from_millis(100));
    for leftover in lh_temp_leftovers(target.parent().unwrap()) {
        let _ = fs::remove_dir_all(target.parent().unwrap().join(&leftover));
    }
    assert!(
        lh_temp_leftovers(target.parent().unwrap()).is_empty(),
        "kill locker 后测试须清理所有临时隔离目录"
    );
}

#[test]
fn l11a_rbk02_explicit_target_match_and_mismatch() {
    let tmp = TempDir::new("rbk02");
    let art = build_artifact(tmp.path(), "art");
    let t1 = tmp.path().join("dir-a/lighthouse");
    let t2 = tmp.path().join("dir-b/lighthouse");
    copy_tree(&formal_dir(), &t1);
    copy_tree(&formal_dir(), &t2);
    let orig_t1 = hash_map(&t1);
    let bk = tmp.path().join("bk-rbk02");
    create_backup_bundle(&t1, &art, &bk).unwrap();

    // Mutate target1 to Rust state so positive rollback is non-trivial.
    fs::remove_dir_all(&t1).unwrap();
    copy_tree(&art, &t1);
    fs::write(t2.join("other-marker.txt"), b"do not touch t2").unwrap();
    let t2_pre = hash_map(&t2);

    // Positive: explicit --target equal to source_target.
    let (r1, j1) = rollback_json(&bk, Some(&t1), None, &tmp.path().join("home"), tmp.path());
    assert_eq!(r1.code, 0, "stdout={} stderr={}", r1.stdout, r1.stderr);
    assert_eq!(j1["ok"], true);
    assert_eq!(j1["restore_verified"], true);
    assert_eq!(hash_map(&t1), orig_t1);

    // Negative: explicit --target pointing to a DIFFERENT plugin dir.
    let payload_before = hash_map(&bk.join("payload"));
    let bm_sha_before = sha256_hex(&fs::read(bk.join("backup-manifest.json")).unwrap());
    let t1_pre_after = hash_map(&t1);
    let (r2, j2) = rollback_json(&bk, Some(&t2), None, &tmp.path().join("home"), tmp.path());
    assert_eq!(r2.code, 1);
    assert_eq!(j2["ok"], false);
    assert_eq!(j2["stage"], "preflight");
    assert!(j2["error"].as_str().unwrap_or("").contains("source_target"));
    assert_eq!(hash_map(&t1), t1_pre_after);
    assert_eq!(hash_map(&t2), t2_pre, "冲突 target2 不得被误盖");
    assert_eq!(hash_map(&bk.join("payload")), payload_before);
    assert_eq!(
        sha256_hex(&fs::read(bk.join("backup-manifest.json")).unwrap()),
        bm_sha_before
    );
}

#[test]
fn l11a_rbk03_v4_export_trigger_scenarios_and_no_overwrite() {
    let tmp = TempDir::new("rbk03");
    let art = build_artifact(tmp.path(), "art");

    // Scenario A: version=3 with goals[].continuation and goals[].generation.
    let home_a = tmp.path().join("homeA");
    let cont_a = write_state_v4_continuation(&home_a, 3, "一直推进场景A");
    let bak_a = b"{\"version\":3,\"sessions\":{},\"goals\":{},\"handoffs\":[]}\n";
    let cfg_a = b"{\"launch\":\"none\"}\n";
    fs::write(home_a.join("lighthouse/state.json.bak"), bak_a).unwrap();
    fs::write(home_a.join("lighthouse/config.json"), cfg_a).unwrap();
    let st_a_before = fs::read(home_a.join("lighthouse/state.json")).unwrap();

    let (t_a, bk_a, _) = prepare_rollback_fixture(tmp.path(), "scA", &art);
    let exp_a = tmp.path().join("expA");
    let (ra, ja) = rollback_json(&bk_a, Some(&t_a), Some(&exp_a), &home_a, tmp.path());
    assert_eq!(ra.code, 0, "stdout={} stderr={}", ra.stdout, ra.stderr);
    let se_a = &ja["state_v4_export"];
    assert_eq!(se_a["required"], true);
    assert_eq!(se_a["exported"], true);
    assert_eq!(se_a["state_version"], 3);
    assert_eq!(se_a["state_file_exists"], true);
    let hits_a: Vec<&str> = se_a["hit_fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(hits_a.contains(&"goals[].continuation") && hits_a.contains(&"goals[].generation"));

    let exp_path_a = PathBuf::from(se_a["path"].as_str().unwrap());
    let exp_a_canon = exp_a
        .canonicalize()
        .expect("requested export dir must exist");
    let exp_parent_a = exp_path_a
        .parent()
        .expect("export path must have parent")
        .canonicalize()
        .expect("exported file parent must exist");
    assert_eq!(
        exp_parent_a, exp_a_canon,
        "导出文件必须直接落在请求的 --export-dir 内"
    );
    let fname = exp_path_a
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_string();
    assert!(
        fname.starts_with("state-v4-fields-") && fname.ends_with(".json"),
        "filename={fname}"
    );
    let exp_bytes_a = fs::read(&exp_path_a).unwrap();
    assert_eq!(se_a["sha256"].as_str().unwrap(), sha256_hex(&exp_bytes_a));
    let exp_val_a: Value = serde_json::from_slice(&exp_bytes_a).unwrap();
    assert_eq!(exp_val_a["state_version"], 3);
    assert_eq!(exp_val_a["goals"]["g1"]["continuation"], cont_a);
    assert_eq!(exp_val_a["goals"]["g2"]["generation"], json!(2));
    assert_eq!(
        fs::read(home_a.join("lighthouse/state.json")).unwrap(),
        st_a_before
    );
    assert_eq!(
        fs::read(home_a.join("lighthouse/state.json.bak")).unwrap(),
        bak_a
    );
    assert_eq!(
        fs::read(home_a.join("lighthouse/config.json")).unwrap(),
        cfg_a
    );

    // Scenario B: version=4 but NO v4 hit fields -> no export file, required:false.
    let home_b = tmp.path().join("homeB");
    fs::create_dir_all(home_b.join("lighthouse")).unwrap();
    let plain_v4_state = "{\"version\":4,\"current\":null,\"sessions\":{},\"goals\":{\"g1\":{\"id\":\"g1\",\"title\":\"纯v3字段\"}},\"handoffs\":[]}\n".as_bytes();
    fs::write(home_b.join("lighthouse/state.json"), plain_v4_state).unwrap();
    let (t_b, bk_b, _) = prepare_rollback_fixture(tmp.path(), "scB", &art);
    let exp_b = tmp.path().join("expB");
    let (rb, jb) = rollback_json(&bk_b, Some(&t_b), Some(&exp_b), &home_b, tmp.path());
    assert_eq!(rb.code, 0, "stdout={} stderr={}", rb.stdout, rb.stderr);
    assert_eq!(jb["state_v4_export"]["required"], false);
    assert_eq!(jb["state_v4_export"]["exported"], false);
    assert!(jb["state_v4_export"]["path"].is_null());
    assert_eq!(jb["state_v4_export"]["state_version"], 4);
    let b_has_files = exp_b.exists() && fs::read_dir(&exp_b).unwrap().count() > 0;
    assert!(!b_has_files, "version=4 但无 v4 字段时不得生成导出文件");
    assert_eq!(
        fs::read(home_b.join("lighthouse/state.json")).unwrap(),
        plain_v4_state
    );

    // Scenario C: two consecutive exports with distinct content never overwrite first file.
    let home_c = tmp.path().join("homeC");
    write_state_v4_continuation(&home_c, 4, "第一次导出原话");
    let (t_c, bk_c, _) = prepare_rollback_fixture(tmp.path(), "scC", &art);
    let exp_c = tmp.path().join("expC");
    let (rc1, jc1) = rollback_json(&bk_c, Some(&t_c), Some(&exp_c), &home_c, tmp.path());
    assert_eq!(rc1.code, 0);
    let p1 = PathBuf::from(jc1["state_v4_export"]["path"].as_str().unwrap());
    let bytes1 = fs::read(&p1).unwrap();
    let sha1 = sha256_hex(&bytes1);

    let st_c2_str = String::from_utf8(fs::read(home_c.join("lighthouse/state.json")).unwrap())
        .unwrap()
        .replace("第一次导出原话", "第二次不同内容原话");
    fs::write(home_c.join("lighthouse/state.json"), st_c2_str.as_bytes()).unwrap();
    let st_c2_before_run2 = fs::read(home_c.join("lighthouse/state.json")).unwrap();

    let (rc2, jc2) = rollback_json(&bk_c, Some(&t_c), Some(&exp_c), &home_c, tmp.path());
    assert_eq!(rc2.code, 0);
    let p2 = PathBuf::from(jc2["state_v4_export"]["path"].as_str().unwrap());
    assert_ne!(p1, p2, "两次导出的路径必须不同（不覆盖）");
    assert_eq!(
        fs::read(&p1).unwrap(),
        bytes1,
        "第一次导出文件字节不得被第二次覆盖"
    );
    assert_eq!(sha256_hex(&fs::read(&p1).unwrap()), sha1);
    let e2_val: Value = serde_json::from_slice(&fs::read(&p2).unwrap()).unwrap();
    assert_eq!(
        e2_val["goals"]["g1"]["continuation"]["source_quote"],
        "第二次不同内容原话"
    );
    let e1_val: Value = serde_json::from_slice(&bytes1).unwrap();
    assert_eq!(
        e1_val["goals"]["g1"]["continuation"]["source_quote"],
        "第一次导出原话"
    );
    assert_eq!(fs::read_dir(&exp_c).unwrap().count(), 2);
    assert_eq!(
        fs::read(home_c.join("lighthouse/state.json")).unwrap(),
        st_c2_before_run2
    );
}

#[test]
fn l11a_rbk04_state_corrupt_and_export_fail_closed() {
    let tmp = TempDir::new("rbk04");
    let art = build_artifact(tmp.path(), "art");

    // 1. Corrupt state.json AND .bak -> abort before touching target.
    let home1 = tmp.path().join("home-corrupt");
    fs::create_dir_all(home1.join("lighthouse")).unwrap();
    let bad_st = b"{ broken json line\n";
    let bad_bak = b"{ broken bak line\n";
    fs::write(home1.join("lighthouse/state.json"), bad_st).unwrap();
    fs::write(home1.join("lighthouse/state.json.bak"), bad_bak).unwrap();
    let (t1, bk1, _) = prepare_rollback_fixture(tmp.path(), "rbk04-1", &art);
    let rust_map1 = hash_map(&t1);
    let exp1 = tmp.path().join("exp-corrupt");
    let (r1, j1) = rollback_json(&bk1, Some(&t1), Some(&exp1), &home1, tmp.path());
    assert_eq!(r1.code, 1, "stdout={} stderr={}", r1.stdout, r1.stderr);
    assert_eq!(j1["ok"], false);
    assert_eq!(j1["restore_verified"], false);
    assert_eq!(j1["state_v4_export"]["exported"], false);
    assert_eq!(j1["stage"], "state_export");
    assert!(j1["error"].as_str().unwrap_or("").contains("中止"));
    assert_eq!(
        hash_map(&t1),
        rust_map1,
        "state 损坏时 target 必须保持调用前 Rust 状态 sha 完全不变"
    );
    assert_eq!(
        fs::read(home1.join("lighthouse/state.json")).unwrap(),
        bad_st
    );
    assert_eq!(
        fs::read(home1.join("lighthouse/state.json.bak")).unwrap(),
        bad_bak
    );
    assert!(!exp1.exists());

    // 2. Valid active v4 state but --export-dir points to an ordinary file -> create_dir_all fails -> abort.
    let home2 = tmp.path().join("home-expfile");
    write_state_v4_continuation(&home2, 4, "导出路径是普通文件");
    let st2_before = fs::read(home2.join("lighthouse/state.json")).unwrap();
    let (t2, bk2, _) = prepare_rollback_fixture(tmp.path(), "rbk04-2", &art);
    let rust_map2 = hash_map(&t2);
    let exp_file = tmp.path().join("export-is-a-file");
    fs::write(&exp_file, b"FILE PLACEHOLDER BYTES").unwrap();
    let (r2, j2) = rollback_json(&bk2, Some(&t2), Some(&exp_file), &home2, tmp.path());
    assert_eq!(r2.code, 1);
    assert_eq!(j2["ok"], false);
    assert_eq!(j2["state_v4_export"]["exported"], false);
    assert_eq!(j2["state_v4_export"]["required"], true);
    assert_eq!(hash_map(&t2), rust_map2, "导出失败时 target 必须零改动");
    assert_eq!(
        fs::read(home2.join("lighthouse/state.json")).unwrap(),
        st2_before
    );
    assert_eq!(fs::read(&exp_file).unwrap(), b"FILE PLACEHOLDER BYTES");
}

#[test]
fn l11a_rbk05_corrupted_backup_preflight_reject() {
    let tmp = TempDir::new("rbk05");
    let art = build_artifact(tmp.path(), "art");
    let home = tmp.path().join("home");
    fs::create_dir_all(&home).unwrap();

    // Subcase A: 1-byte corruption in payload/kimi.plugin.json.
    let (t1, bk1, orig_node1) = prepare_rollback_fixture(tmp.path(), "a", &art);
    let rust_map1 = hash_map(&t1);
    let victim = bk1.join("payload/kimi.plugin.json");
    let mut vb = fs::read(&victim).unwrap();
    let last_idx = vb.len() - 1;
    vb[last_idx] = if vb[last_idx] == b' ' { b'\t' } else { b' ' };
    fs::write(&victim, &vb).unwrap();
    let bad_payload_bytes = fs::read(&victim).unwrap();
    let (_r1, j1) = rollback_json(&bk1, Some(&t1), None, &home, tmp.path());
    assert_eq!(j1["ok"], false);
    assert_eq!(j1["stage"], "preflight");
    assert_ne!(j1["restore_verified"], json!(true));
    assert_eq!(hash_map(&t1), rust_map1, "损坏备份拒滚时 target 不得被还原");
    assert_ne!(hash_map(&t1), orig_node1);
    assert_eq!(
        fs::read(&victim).unwrap(),
        bad_payload_bytes,
        "坏字节不得被悄悄修复掩盖"
    );

    // Subcase B: missing file in payload.
    let (t2, bk2, _) = prepare_rollback_fixture(tmp.path(), "b", &art);
    let rust_map2 = hash_map(&t2);
    fs::remove_file(bk2.join("payload/README.md")).unwrap();
    let (_r2, j2) = rollback_json(&bk2, Some(&t2), None, &home, tmp.path());
    assert_eq!(j2["ok"], false);
    assert_eq!(j2["stage"], "preflight");
    assert_eq!(hash_map(&t2), rust_map2);

    // Subcase C: extra unregistered file in payload.
    let (t3, bk3, _) = prepare_rollback_fixture(tmp.path(), "c", &art);
    let rust_map3 = hash_map(&t3);
    fs::write(bk3.join("payload/unregistered-extra.txt"), b"extra").unwrap();
    let (_r3, j3) = rollback_json(&bk3, Some(&t3), None, &home, tmp.path());
    assert_eq!(j3["ok"], false);
    assert_eq!(j3["stage"], "preflight");
    assert_eq!(hash_map(&t3), rust_map3);

    // Also test backup safety blacklist via CLI on target = KIMI_CODE_HOME root (forged backup pointing to home).
    let home_root_backup = tmp.path().join("forged-bk-home");
    fs::create_dir_all(home_root_backup.join("payload")).unwrap();
    let forged = json!({
        "kind": "lighthouse-plugin-backup",
        "format_version": 1,
        "created_at": 1,
        "source_target": home.to_string_lossy().replace('\\', "/"),
        "from_artifact": art.to_string_lossy().replace('\\', "/"),
        "target_original_version": "2.8.0",
        "files": [{"path": "a.txt", "bytes": 1, "sha256": sha256_hex(b"x")}],
    });
    fs::write(home_root_backup.join("payload/a.txt"), b"x").unwrap();
    fs::write(
        home_root_backup.join("backup-manifest.json"),
        serde_json::to_string_pretty(&forged).unwrap(),
    )
    .unwrap();
    let home_pre = hash_map(&home);
    let args_forge: Vec<String> = vec![
        "rollback".into(),
        "--from".into(),
        home_root_backup.to_string_lossy().into_owned(),
        "--target".into(),
        home.to_string_lossy().into_owned(),
        "--json".into(),
    ];
    let rf = run_tool_full(&args_forge, &home, tmp.path(), &[], 30);
    assert_eq!(rf.code, 1, "以 KIMI_CODE_HOME 根为 target 必须拒绝");
    assert_eq!(hash_map(&home), home_pre);
}

#[test]
fn l11a_rbk06_rollback_zero_node_and_home_tree_untouched() {
    let tmp = TempDir::new("rbk06");
    let art = build_artifact(tmp.path(), "art");
    let (trap_dir, trap_marker) = make_trap_node(tmp.path());
    let path_env = poisoned_path_with_trap(&trap_dir);

    // Case 1: explicit --export-dir outside home, state has v4 continuation.
    let home1 = tmp.path().join("home1");
    write_state_v4_continuation(&home1, 4, "rbk06 导出");
    fs::write(home1.join("config.toml"), b"default_model = \"x\"\n").unwrap();
    fs::write(
        home1.join("lighthouse/config.json"),
        b"{\"launch\":\"none\"}\n",
    )
    .unwrap();
    fs::write(
        home1.join("lighthouse/state.json.bak"),
        b"{\"version\":4,\"sessions\":{}}\n",
    )
    .unwrap();
    let home1_pre = hash_map(&home1);

    let (t1, bk1, _) = prepare_rollback_fixture(tmp.path(), "rbk06-c1", &art);
    let exp_outside = tmp.path().join("export-outside-home");
    let args1: Vec<String> = vec![
        "rollback".into(),
        "--from".into(),
        bk1.to_string_lossy().into_owned(),
        "--target".into(),
        t1.to_string_lossy().into_owned(),
        "--export-dir".into(),
        exp_outside.to_string_lossy().into_owned(),
        "--json".into(),
    ];
    let r1 = run_tool_full(&args1, &home1, tmp.path(), &[("PATH", &path_env)], 90);
    assert_eq!(r1.code, 0, "stdout={} stderr={}", r1.stdout, r1.stderr);
    let j1: Value = serde_json::from_str(&r1.stdout).unwrap();
    assert_eq!(j1["ok"], true);
    assert_eq!(j1["state_v4_export"]["exported"], true);
    assert!(
        !trap_marker.exists(),
        "rollback 全程零 Node 进程（PATH 陷阱未触发）"
    );
    assert_eq!(
        hash_map(&home1),
        home1_pre,
        "显式 export_dir 在 home 外时 home 整树除导出外零变化（连新目录也不建）"
    );
    assert_eq!(fs::read_dir(&exp_outside).unwrap().count(), 1);

    // Case 2: absent state.json -> default export dir must NOT be created in home.
    let home2 = tmp.path().join("home2-empty");
    fs::create_dir_all(&home2).unwrap();
    let home2_pre = hash_map(&home2);
    let (t2, bk2, _) = prepare_rollback_fixture(tmp.path(), "rbk06-c2", &art);
    let args2: Vec<String> = vec![
        "rollback".into(),
        "--from".into(),
        bk2.to_string_lossy().into_owned(),
        "--target".into(),
        t2.to_string_lossy().into_owned(),
        "--json".into(),
    ];
    let r2 = run_tool_full(&args2, &home2, tmp.path(), &[("PATH", &path_env)], 90);
    assert_eq!(r2.code, 0, "stdout={} stderr={}", r2.stdout, r2.stderr);
    assert_eq!(
        hash_map(&home2),
        home2_pre,
        "无 state.json 时 home 下不得创建 lighthouse/backup/governance 等目录"
    );
    assert!(!home2.join("lighthouse").exists());
    assert!(!trap_marker.exists());
}

fn make_mini_rehearsal(root: &Path) {
    fs::create_dir_all(root.join("positive-cycle")).unwrap();
    fs::create_dir_all(root.join("fault-selftest-rollback")).unwrap();
    fs::write(
        root.join("path-b-statement.txt"),
        "本次未触发 reload\n依据 09 §8.2.1 路径 B 仅在临时目录演练，完整命令见 commands.log。\n",
    )
    .unwrap();
    fs::write(
        root.join("commands.log"),
        "CMD: lighthouse-tool.exe deploy --from x --backup-to y --target z --json\nEXIT: 0\nCMD: lighthouse-tool.exe rollback --from y --json\nEXIT: 0\n",
    )
    .unwrap();
    fs::write(
        root.join("positive-cycle/deploy-stdout.json"),
        serde_json::to_string_pretty(&json!({"ok": true, "stage": "done", "host_reloaded": false}))
            .unwrap(),
    )
    .unwrap();
    fs::write(
        root.join("positive-cycle/rollback-stdout.json"),
        serde_json::to_string_pretty(
            &json!({"ok": true, "restore_verified": true, "host_reloaded": false}),
        )
        .unwrap(),
    )
    .unwrap();
    fs::write(
        root.join("positive-cycle/rollback-vs-formal280-diff.txt"),
        "",
    )
    .unwrap();
    fs::write(
        root.join("positive-cycle/summary.txt"),
        "file_count=12 diff_lines=0\n",
    )
    .unwrap();
    fs::write(
        root.join("fault-selftest-rollback/deploy-fail-stdout.json"),
        serde_json::to_string_pretty(&json!({
            "ok": false, "stage": "selftest", "rolled_back": true,
            "restore_verified": true, "host_reloaded": false
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        root.join("fault-selftest-rollback/restored-vs-pre-diff.txt"),
        "",
    )
    .unwrap();
    fs::write(
        root.join("fault-selftest-rollback/summary.txt"),
        "diff_lines=0 restored=true\n",
    )
    .unwrap();
}

#[test]
fn l11a_rel03_rehearsal_verifier_positive_and_negative() {
    let tmp = TempDir::new("rel03");

    let good = tmp.path().join("good");
    make_mini_rehearsal(&good);
    let summary = verify_rehearsal_dir(&good).expect("合法演练目录应通过核验");
    assert!(summary.positive_deploy_ok);
    assert!(summary.positive_rollback_verified);
    assert_eq!(summary.fault_stage, "selftest");
    assert!(summary.fault_rolled_back && summary.fault_restore_verified);
    assert_eq!(summary.positive_diff_lines, 0);
    assert_eq!(summary.fault_diff_lines, 0);
    assert_eq!(summary.commands_count, 2);

    // Bad 1: missing commands.log / missing required log file.
    let b1 = tmp.path().join("bad-missing-log");
    make_mini_rehearsal(&b1);
    fs::remove_file(b1.join("commands.log")).unwrap();
    assert!(
        verify_rehearsal_dir(&b1).is_err(),
        "缺 commands.log 必须拒绝"
    );
    let b1b = tmp.path().join("bad-missing-summary");
    make_mini_rehearsal(&b1b);
    fs::remove_file(b1b.join("fault-selftest-rollback/summary.txt")).unwrap();
    assert!(verify_rehearsal_dir(&b1b).is_err());

    // Bad 2: missing path B declaration or commands log lacks path-B deploy/rollback flow.
    let b2 = tmp.path().join("bad-no-pathb-decl");
    make_mini_rehearsal(&b2);
    fs::write(b2.join("path-b-statement.txt"), "本地演练\n").unwrap();
    assert!(
        verify_rehearsal_dir(&b2).is_err(),
        "缺路径 B 首行声明必须拒绝"
    );
    let b2b = tmp.path().join("bad-cmdlog-no-rollback");
    make_mini_rehearsal(&b2b);
    fs::write(
        b2b.join("commands.log"),
        "CMD: lighthouse-tool.exe deploy --from a\nEXIT: 0\n",
    )
    .unwrap();
    assert!(verify_rehearsal_dir(&b2b).is_err());

    // Bad 3: rollback sha mismatch (non-empty diff files even if summary lies).
    let b3 = tmp.path().join("bad-rollback-diff");
    make_mini_rehearsal(&b3);
    fs::write(
        b3.join("positive-cycle/rollback-vs-formal280-diff.txt"),
        "< a.md\n> changed\n",
    )
    .unwrap();
    assert!(
        verify_rehearsal_dir(&b3).is_err(),
        "正向回滚 diff 非空必须拒绝"
    );
    let b3b = tmp.path().join("bad-fault-diff");
    make_mini_rehearsal(&b3b);
    fs::write(
        b3b.join("fault-selftest-rollback/restored-vs-pre-diff.txt"),
        "+stray\n",
    )
    .unwrap();
    assert!(
        verify_rehearsal_dir(&b3b).is_err(),
        "故障自动回滚 diff 非空必须拒绝"
    );

    // Bad 4: host_reloaded=true or rolled_back=false claimed.
    let b4 = tmp.path().join("bad-reloaded-flag");
    make_mini_rehearsal(&b4);
    fs::write(
        b4.join("positive-cycle/deploy-stdout.json"),
        json!({"ok": true, "stage": "done", "host_reloaded": true}).to_string(),
    )
    .unwrap();
    assert!(
        verify_rehearsal_dir(&b4).is_err(),
        "host_reloaded=true 必须拒绝"
    );
}

#[test]
fn l11a_real1_formal_node_untouched_and_env_isolation() {
    let repo_fixture_before = hash_map(&formal_dir());
    let _mf_guard = node280_ref::materialize_node280_fixture(&formal_dir());
    let formal = _mf_guard.path();
    let f_manifest_b = fs::read(formal.join("kimi.plugin.json")).unwrap();
    assert_eq!(sha256_hex(&f_manifest_b), FORMAL_MANIFEST_SHA);
    let fm: Value = serde_json::from_slice(&f_manifest_b).unwrap();
    assert_eq!(
        fm["mcpServers"]["lighthouse-assistant"]["command"], "node",
        "正式 manifest 仍指 Node"
    );
    assert_eq!(
        sha256_hex(&fs::read(formal.join("SYSTEM.md")).unwrap()),
        FORMAL_SYSTEM_SHA
    );
    assert_eq!(
        sha256_hex(&fs::read(formal.join("assistant/lib.mjs")).unwrap()),
        FORMAL_LIB_MJS_SHA
    );

    node280_ref::verify_node280_fixture(&formal);

    // Managed plugins dir must contain lighthouse and no lighthouse-rs-probe or extra lighthouse-* dirs.
    let managed_dir = formal.parent().unwrap();
    let managed_entries: Vec<String> = fs::read_dir(managed_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with("lighthouse"))
        .collect();
    assert_eq!(
        managed_entries,
        vec!["lighthouse".to_string()],
        "不得新建任何 lighthouse 临时插件目录"
    );

    // Static check: deploy.rs / package.rs contain no hardcoded C:/Users path literal.
    let cli_src = cargo_root().join("crates/lh-cli/src");
    for name in ["deploy.rs", "package.rs"] {
        let txt = fs::read_to_string(cli_src.join(name)).unwrap();
        assert_eq!(
            txt.matches("C:/Users").count() + txt.matches("C:\\Users").count(),
            0,
            "{name} 不得硬编码用户目录"
        );
    }

    // Verify Command env isolation via get_envs() and via real child effect in temp home.
    let tmp = TempDir::new("real1");
    let home = tmp.path().join("kimi-home-temp");
    fs::create_dir_all(&home).unwrap();
    let cwd = tmp.path().join("cwd");
    fs::create_dir_all(&cwd).unwrap();
    let args: Vec<String> = vec!["hook".into(), "session-start".into()];
    let cmd = tool_command(&home, &cwd, &args);
    let envs: Vec<(String, Option<std::ffi::OsString>)> = cmd
        .get_envs()
        .map(|(k, v)| (k.to_string_lossy().to_string(), v.map(|x| x.to_os_string())))
        .collect();
    let kh = envs
        .iter()
        .find(|(k, _)| k == "KIMI_CODE_HOME")
        .expect("KIMI_CODE_HOME present");
    assert_eq!(kh.1.as_deref(), Some(home.as_os_str()));
    let nc = envs
        .iter()
        .find(|(k, _)| k == "LIGHTHOUSE_NO_CLIPBOARD")
        .expect("NO_CLIPBOARD present");
    assert_eq!(nc.1.as_deref(), Some(OsStr::new("1")));
    for ev in EVIDENCE_KEYS {
        let e = envs
            .iter()
            .find(|(k, _)| k == ev)
            .expect("evidence key env_remove present in get_envs");
        assert!(e.1.is_none(), "{ev} 必须为 env_remove(None)");
    }

    // Real child writes state into temp KIMI_CODE_HOME, never real home.
    let payload = "{\"session_id\":\"s-l11a-real1\"}";
    let mut run_cmd = tool_command(&home, &cwd, &["hook".into(), "session-start".into()]);
    let o = run_child_bounded(
        &mut run_cmd,
        StdinMode::WriteThenClose(payload.as_bytes().to_vec()),
        Duration::from_secs(20),
    )
    .unwrap();
    assert_eq!(
        o.exit_code,
        Some(0),
        "hook session-start stderr={}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(
        home.join("lighthouse/state.json").is_file(),
        "子进程状态写入 temp KIMI_CODE_HOME"
    );
    assert_eq!(
        hash_map(&formal_dir()),
        repo_fixture_before,
        "仓库 fixture 目录测试前后完全未变"
    );
}
