//! L07 `setClipboard` / `findKimiExe` / `launchKimiWindow` / `psQuote` tests (T2—T5 and the
//! §4.2 extra cases). Every subprocess is a scripted `FakeRunner`; nothing touches the real
//! clipboard, PowerShell or a real window.

mod l07_support;

use l07_support::{
    FakeRunner, TempDir, decode_utf16le, ok_status, spawn_error, status_only, timed_out, utf16le,
    with_stderr, with_stdout,
};
use lh_core::cli_launch::{FIND_KIMI_PS, find_kimi_exe_with, launch_kimi_window_with, ps_quote};
use lh_core::clipboard::{PS_CLIPBOARD_SCRIPT, set_clipboard_with};
use lh_core::paths::Paths;
use lh_core::paths::join_node_path;
use lh_core::process::{CommandOutput, CommandSpec, Platform, Runner};
use serde_json::json;

const EXPECTED_PS_CLIP: &str = "[Console]::InputEncoding=[Text.Encoding]::UTF8; $v=[Console]::In.ReadToEnd(); Add-Type -AssemblyName System.Windows.Forms; for($i=0;$i -lt 5;$i++){try{[System.Windows.Forms.Clipboard]::SetText($v); exit 0}catch{try{if([System.Windows.Forms.Clipboard]::GetText() -ceq $v){exit 0}}catch{} Start-Sleep -Milliseconds 100}} exit 1";
const EXPECTED_FIND_KIMI_PS: &str = "[Console]::OutputEncoding=[Text.Encoding]::UTF8; (Get-Command kimi -ErrorAction SilentlyContinue | Select-Object -First 1).Source";

fn args(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

fn make_home(tag: &str) -> (TempDir, Paths) {
    let tmp = TempDir::new(tag);
    let paths = tmp.paths();
    (tmp, paths)
}

// ---------- setClipboard: Windows ----------

#[test]
fn l07_t1_windows_clip_utf16le_success() {
    let (_tmp, paths) = make_home("clip-t1");
    let fake = FakeRunner::new(vec![ok_status()]);
    let text = "交接提示🚀 L07 中文\n第二行";
    assert!(set_clipboard_with(
        &paths,
        Platform::Windows,
        "clip.exe",
        &fake,
        text
    ));
    let calls = fake.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0],
        CommandSpec {
            program: "clip.exe".to_string(),
            args: Vec::new(),
            stdin: Some(utf16le(text)),
            timeout_ms: 5000,
            windows_hide: true,
        }
    );
    let stdin = calls[0].stdin.as_ref().unwrap();
    assert_ne!(&stdin[..2], &[0xFF, 0xFE], "no UTF-16LE BOM");
    assert_ne!(&stdin[..2], &[0xFE, 0xFF], "no UTF-16BE BOM");
    assert_eq!(decode_utf16le(stdin), text);
    // U+1F680 encodes to the surrogate pair D83D DE80 → bytes 3D D8 80 DE (LE).
    assert!(
        stdin.windows(4).any(|w| w == [0x3D, 0xD8, 0x80, 0xDE]),
        "emoji surrogate pair bytes missing"
    );
    assert_eq!(_tmp.log_text(), "", "success must not log");
}

#[test]
fn l07_t2_windows_clip_fails_powershell_fallback_succeeds() {
    assert_eq!(PS_CLIPBOARD_SCRIPT, EXPECTED_PS_CLIP);
    let (tmp, paths) = make_home("clip-t2");
    let fake = FakeRunner::new(vec![with_stderr(Some(1), "boom\r\n"), ok_status()]);
    let text = "回退提示词 with 'quotes'";
    assert!(set_clipboard_with(
        &paths,
        Platform::Windows,
        "clip.exe",
        &fake,
        text
    ));
    let calls = fake.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].program, "clip.exe");
    assert_eq!(calls[0].stdin, Some(utf16le(text)));
    assert_eq!(calls[0].timeout_ms, 5000);
    assert!(calls[0].windows_hide);
    assert_eq!(
        calls[1],
        CommandSpec {
            program: "powershell.exe".to_string(),
            args: args(&[
                "-NoProfile",
                "-NonInteractive",
                "-STA",
                "-Command",
                EXPECTED_PS_CLIP,
            ]),
            stdin: Some(text.as_bytes().to_vec()),
            timeout_ms: 8000,
            windows_hide: true,
        }
    );
    let log = tmp.log_text();
    assert!(
        log.contains("setClipboard clip.exe failed: exit 1 boom"),
        "{log}"
    );
    assert!(
        log.contains("setClipboard: PowerShell fallback succeeded"),
        "{log}"
    );
    assert!(!log.contains("setClipboard PowerShell failed"), "{log}");
}

#[test]
fn l07_t3_windows_both_fail_returns_false_with_both_logs() {
    let (tmp, paths) = make_home("clip-t3");
    let fake = FakeRunner::new(vec![
        with_stderr(Some(1), "boom"),
        with_stderr(Some(2), "bad\r\n"),
    ]);
    assert!(!set_clipboard_with(
        &paths,
        Platform::Windows,
        "clip.exe",
        &fake,
        "都失败"
    ));
    let calls = fake.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].program, "powershell.exe");
    let log = tmp.log_text();
    assert!(
        log.contains("setClipboard clip.exe failed: exit 1 boom"),
        "{log}"
    );
    assert!(
        log.contains("setClipboard PowerShell failed: exit 2 bad"),
        "{log}"
    );
    assert!(!log.contains("fallback succeeded"), "{log}");
}

#[test]
fn l07_windows_null_status_logs_exit_null_and_custom_clip_command() {
    let (tmp, paths) = make_home("clip-null");
    let fake = FakeRunner::new(vec![
        timed_out("my-clip.exe"),
        spawn_error("program not found"),
    ]);
    assert!(!set_clipboard_with(
        &paths,
        Platform::Windows,
        "my-clip.exe",
        &fake,
        "null 状态"
    ));
    let calls = fake.calls();
    assert_eq!(calls[0].program, "my-clip.exe");
    assert_eq!(calls[1].program, "powershell.exe");
    let log = tmp.log_text();
    assert!(
        log.contains("setClipboard clip.exe failed: exit null \n"),
        "{log}"
    );
    assert!(
        log.contains("setClipboard PowerShell failed: exit null \n"),
        "{log}"
    );
}

#[test]
fn l07_f5_timeout_outputs_return_false_without_hanging() {
    let (tmp, paths) = make_home("clip-f5");
    let fake = FakeRunner::new(vec![status_only(1), timed_out("powershell.exe")]);
    assert!(!set_clipboard_with(
        &paths,
        Platform::Windows,
        "clip.exe",
        &fake,
        "超时"
    ));
    let log = tmp.log_text();
    assert!(
        log.contains("setClipboard PowerShell failed: exit null"),
        "{log}"
    );
}

struct PanicRunner;

impl Runner for PanicRunner {
    fn run(&self, _spec: &CommandSpec) -> CommandOutput {
        panic!("boom runner");
    }
}

#[test]
fn l07_set_clipboard_catches_internal_error_and_logs_failure() {
    let (tmp, paths) = make_home("clip-panic");
    // Silence the default panic hook for this deliberately-panicking runner so the caught
    // panic does not look like a test failure in raw `--nocapture` output.
    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let result = set_clipboard_with(
        &paths,
        Platform::Windows,
        "clip.exe",
        &PanicRunner,
        "触发 catch",
    );
    std::panic::set_hook(previous_hook);
    assert!(!result);
    let log = tmp.log_text();
    assert!(log.contains("setClipboard failed: boom runner"), "{log}");
}

// ---------- setClipboard: macOS / Linux ----------

#[test]
fn l07_macos_pbcopy_success_and_failure() {
    let (tmp, paths) = make_home("clip-mac");
    let fake = FakeRunner::new(vec![ok_status(), status_only(1)]);
    let text = "mac 文本";
    assert!(set_clipboard_with(
        &paths,
        Platform::MacOs,
        "clip.exe",
        &fake,
        text
    ));
    assert!(!set_clipboard_with(
        &paths,
        Platform::MacOs,
        "clip.exe",
        &fake,
        text
    ));
    let calls = fake.calls();
    assert_eq!(calls.len(), 2);
    for call in &calls {
        assert_eq!(
            call,
            &CommandSpec {
                program: "pbcopy".to_string(),
                args: Vec::new(),
                stdin: Some(text.as_bytes().to_vec()),
                timeout_ms: 5000,
                windows_hide: false,
            }
        );
    }
    assert_eq!(tmp.log_text(), "", "macOS path never logs");
}

#[test]
fn l07_linux_wl_copy_then_xclip_fallback() {
    let (tmp, paths) = make_home("clip-linux");
    let text = "linux 文本";
    // wl-copy succeeds: xclip is never tried.
    let fake = FakeRunner::new(vec![ok_status()]);
    assert!(set_clipboard_with(
        &paths,
        Platform::Linux,
        "clip.exe",
        &fake,
        text
    ));
    let calls = fake.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0],
        CommandSpec {
            program: "wl-copy".to_string(),
            args: Vec::new(),
            stdin: Some(text.as_bytes().to_vec()),
            timeout_ms: 5000,
            windows_hide: false,
        }
    );

    // wl-copy non-zero → xclip -selection clipboard.
    let fake = FakeRunner::new(vec![status_only(1), ok_status()]);
    assert!(set_clipboard_with(
        &paths,
        Platform::Linux,
        "clip.exe",
        &fake,
        text
    ));
    let calls = fake.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].program, "xclip");
    assert_eq!(calls[1].args, args(&["-selection", "clipboard"]));
    assert_eq!(calls[1].stdin, Some(text.as_bytes().to_vec()));
    assert_eq!(calls[1].timeout_ms, 5000);
    assert!(!calls[1].windows_hide);

    // wl-copy spawn error (status None) → still tries xclip.
    let fake = FakeRunner::new(vec![spawn_error("program not found"), ok_status()]);
    assert!(set_clipboard_with(
        &paths,
        Platform::Linux,
        "clip.exe",
        &fake,
        text
    ));
    assert_eq!(fake.calls().len(), 2);

    // Both fail → false.
    let fake = FakeRunner::new(vec![status_only(1), with_stderr(None, "no display")]);
    assert!(!set_clipboard_with(
        &paths,
        Platform::Linux,
        "clip.exe",
        &fake,
        text
    ));
    assert_eq!(fake.calls().len(), 2);
    assert_eq!(tmp.log_text(), "", "linux path never logs");
}

// ---------- findKimiExe ----------

#[test]
fn l07_find_kimi_exe_local_file_wins_without_runner_call() {
    let (tmp, paths) = make_home("find-local");
    let bin = tmp.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("kimi.exe"), b"MZ").unwrap();
    let expected = join_node_path(&paths.home, &["bin", "kimi.exe"])
        .to_string_lossy()
        .to_string();
    let fake = FakeRunner::new(vec![]);
    assert_eq!(find_kimi_exe_with(&paths, &fake), expected);
    assert!(fake.calls().is_empty());

    // A directory named kimi.exe is not a file → falls through to the PowerShell probe.
    let (tmp2, paths2) = make_home("find-local-dir");
    std::fs::create_dir_all(tmp2.path().join("bin").join("kimi.exe")).unwrap();
    let fake = FakeRunner::new(vec![with_stdout(Some(0), "")]);
    assert_eq!(find_kimi_exe_with(&paths2, &fake), "kimi");
    assert_eq!(fake.calls().len(), 1);
}

#[test]
fn l07_find_kimi_exe_powershell_stdout_lines() {
    assert_eq!(FIND_KIMI_PS, EXPECTED_FIND_KIMI_PS);
    let (tmp, paths) = make_home("find-ps");
    let first = tmp.path().join("first kimi.exe");
    let second = tmp.path().join("second-kimi.exe");
    std::fs::write(&first, b"MZ").unwrap();
    std::fs::write(&second, b"MZ").unwrap();
    let first_s = first.to_string_lossy().to_string();
    let second_s = second.to_string_lossy().to_string();
    let missing = tmp.path().join("missing.exe").to_string_lossy().to_string();
    let stdout = format!("\r\n  \r\n\t{missing}\r\n{first_s}\r\n{second_s}\r\n");
    let fake = FakeRunner::new(vec![with_stdout(Some(0), &stdout)]);
    assert_eq!(find_kimi_exe_with(&paths, &fake), first_s);
    let calls = fake.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0],
        CommandSpec {
            program: "powershell.exe".to_string(),
            args: args(&[
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                EXPECTED_FIND_KIMI_PS
            ]),
            stdin: None,
            timeout_ms: 8000,
            windows_hide: false,
        }
    );

    // Non-zero exit status still parses stdout (Node `r.stdout || ''`).
    let fake = FakeRunner::new(vec![with_stdout(Some(1), &format!("{second_s}\n"))]);
    assert_eq!(find_kimi_exe_with(&paths, &fake), second_s);

    // Nothing exists / empty output / spawn error → "kimi".
    let fake = FakeRunner::new(vec![with_stdout(Some(0), &format!("{missing}\r\n"))]);
    assert_eq!(find_kimi_exe_with(&paths, &fake), "kimi");
    let fake = FakeRunner::new(vec![with_stdout(Some(0), "")]);
    assert_eq!(find_kimi_exe_with(&paths, &fake), "kimi");
    let fake = FakeRunner::new(vec![spawn_error("program not found")]);
    assert_eq!(find_kimi_exe_with(&paths, &fake), "kimi");
}

#[test]
fn l07_find_kimi_exe_trims_utf8_bom_like_js_trim() {
    let (tmp, paths) = make_home("find-ps-bom");
    let first = tmp.path().join("bom-first-kimi.exe");
    let second = tmp.path().join("bom-second-kimi.exe");
    std::fs::write(&first, b"MZ").unwrap();
    std::fs::write(&second, b"MZ").unwrap();
    let first_s = first.to_string_lossy().to_string();
    let second_s = second.to_string_lossy().to_string();
    let missing = tmp
        .path()
        .join("missing-bom.exe")
        .to_string_lossy()
        .to_string();

    // JS String.prototype.trim() strips U+FEFF (Rust str::trim() does not). PowerShell 5.1 may
    // emit a UTF-8 BOM on redirected stdout, so a BOM-prefixed first line must still resolve to
    // the existing path, returned without the BOM.
    let bom_stdout = format!("\u{feff}{first_s}\r\n{second_s}\r\n");
    let fake = FakeRunner::new(vec![with_stdout(Some(0), &bom_stdout)]);
    assert_eq!(find_kimi_exe_with(&paths, &fake), first_s);

    // BOM mixed with whitespace on both ends is trimmed the same way.
    let bom_wrapped = format!("\u{feff}  {first_s}  \u{feff}\r\n");
    let fake = FakeRunner::new(vec![with_stdout(Some(0), &bom_wrapped)]);
    assert_eq!(find_kimi_exe_with(&paths, &fake), first_s);

    // A BOM-only line trims to empty and is skipped; the next valid line is returned.
    let bom_only = format!("\u{feff}\r\n{second_s}\r\n");
    let fake = FakeRunner::new(vec![with_stdout(Some(0), &bom_only)]);
    assert_eq!(find_kimi_exe_with(&paths, &fake), second_s);

    // A BOM-prefixed nonexistent path is skipped and the lookup still falls back to "kimi".
    let bom_missing = format!("\u{feff}{missing}\r\n");
    let fake = FakeRunner::new(vec![with_stdout(Some(0), &bom_missing)]);
    assert_eq!(find_kimi_exe_with(&paths, &fake), "kimi");
}

// ---------- launchKimiWindow ----------

fn simple_launch_fixture(tag: &str) -> (TempDir, Paths, String, String) {
    let tmp = TempDir::new(tag);
    let home = tmp.path().join("home");
    let project = tmp.path().join("project");
    std::fs::create_dir_all(home.join("bin")).unwrap();
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(home.join("bin").join("kimi.exe"), b"MZ").unwrap();
    let paths = Paths::new(&home);
    let kimi = join_node_path(&paths.home, &["bin", "kimi.exe"])
        .to_string_lossy()
        .to_string();
    let project_s = project.to_string_lossy().to_string();
    (tmp, paths, kimi, project_s)
}

#[test]
fn l07_t4_launch_non_windows_refuses_explicitly_without_running_runner() {
    let (_tmp, paths, _kimi, project) = simple_launch_fixture("launch-nonwin");
    for platform in [Platform::Linux, Platform::MacOs] {
        let fake = FakeRunner::new(vec![]);
        let result = launch_kimi_window_with(&paths, platform, &fake, &project);
        assert!(!result.ok);
        assert_eq!(
            result.error.as_deref(),
            Some("cli 模式目前仅支持 Windows；请改用 launch=\"api\" 或 launch=\"none\"。")
        );
        assert_eq!(result.kimi, None);
        assert_eq!(result.cwd, project);
        assert_eq!(
            result.to_json(),
            json!({
                "ok": false,
                "error": "cli 模式目前仅支持 Windows；请改用 launch=\"api\" 或 launch=\"none\"。",
                "cwd": project,
            })
        );
        assert!(
            result.to_json().as_object().unwrap().get("kimi").is_none(),
            "kimi key must be absent before findKimiExe"
        );
        assert!(fake.calls().is_empty());
    }
}

#[test]
fn l07_launch_cwd_validation_messages() {
    let (tmp, paths, _kimi, _project) = simple_launch_fixture("launch-cwd");
    let fake = FakeRunner::new(vec![]);
    let empty = launch_kimi_window_with(&paths, Platform::Windows, &fake, "");
    assert!(!empty.ok);
    assert_eq!(
        empty.error.as_deref(),
        Some("拒绝启动：项目目录不是绝对路径（空）")
    );
    assert_eq!(empty.kimi, None);
    assert_eq!(
        empty.to_json(),
        json!({"ok": false, "error": "拒绝启动：项目目录不是绝对路径（空）", "cwd": ""})
    );

    let relative = launch_kimi_window_with(&paths, Platform::Windows, &fake, "relative/dir");
    assert!(!relative.ok);
    assert_eq!(
        relative.error.as_deref(),
        Some("拒绝启动：项目目录不是绝对路径（relative/dir）")
    );
    assert_eq!(relative.kimi, None);
    assert_eq!(
        relative.to_json(),
        json!({"ok": false, "error": "拒绝启动：项目目录不是绝对路径（relative/dir）", "cwd": "relative/dir"})
    );

    let missing_dir = tmp.path().join("no-such-dir").to_string_lossy().to_string();
    let expected_missing = format!("拒绝启动：项目目录不存在（{missing_dir}）");
    let missing = launch_kimi_window_with(&paths, Platform::Windows, &fake, &missing_dir);
    assert!(!missing.ok);
    assert_eq!(missing.error.as_deref(), Some(expected_missing.as_str()));
    assert_eq!(missing.kimi, None);
    assert_eq!(
        missing.to_json(),
        json!({"ok": false, "error": expected_missing, "cwd": missing_dir})
    );
    assert!(fake.calls().is_empty());
}

#[test]
fn l07_t5_ps_quote_and_command_with_chinese_space_single_quote() {
    assert_eq!(ps_quote("D:\\项目 中文\\it's"), "'D:\\项目 中文\\it''s'");
    assert_eq!(ps_quote("plain"), "'plain'");
    assert_eq!(ps_quote("a''b"), "'a''''b'");
    assert_eq!(ps_quote(""), "''");

    let tmp = TempDir::new("launch-quote");
    let home = tmp.path().join("项目 中文's");
    let project_dir = tmp.path().join("项目 工作 'A'");
    std::fs::create_dir_all(home.join("bin")).unwrap();
    std::fs::create_dir_all(&project_dir).unwrap();
    std::fs::write(home.join("bin").join("kimi.exe"), b"MZ").unwrap();
    let paths = Paths::new(&home);
    let kimi = join_node_path(&paths.home, &["bin", "kimi.exe"])
        .to_string_lossy()
        .to_string();
    let project = project_dir.to_string_lossy().to_string();
    assert!(kimi.contains("项目 中文's"));
    assert!(project.contains("项目 工作 'A'"));

    let fake = FakeRunner::new(vec![ok_status()]);
    let result = launch_kimi_window_with(&paths, Platform::Windows, &fake, &project);
    assert!(result.ok, "{result:?}");
    assert_eq!(result.error, None);
    assert_eq!(result.kimi, Some(kimi.clone()));
    assert_eq!(result.cwd, project);
    assert_eq!(
        result.to_json(),
        json!({"ok": true, "kimi": kimi, "cwd": project})
    );
    let expected_ps = format!(
        "Start-Process -FilePath cmd.exe -ArgumentList '/k',{} -WorkingDirectory {}",
        ps_quote(&format!("\"{kimi}\"")),
        ps_quote(&project)
    );
    // Single quotes inside the kimi path and the working directory are doubled by psQuote.
    assert!(expected_ps.contains("项目 中文''s"), "{expected_ps}");
    assert!(expected_ps.contains("'A''"), "{expected_ps}");
    let calls = fake.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0],
        CommandSpec {
            program: "powershell.exe".to_string(),
            args: args(&["-NoProfile", "-NonInteractive", "-Command", &expected_ps]),
            stdin: None,
            timeout_ms: 15000,
            windows_hide: false,
        }
    );
    let log = tmp_log_for(&home);
    assert!(
        log.contains(&format!("launchKimiWindow ok: {kimi} cwd= {project}")),
        "{log}"
    );

    // kimi resolved from PowerShell stdout also keeps the quoting rules.
    let tmp2 = TempDir::new("launch-quote-ps");
    let project2_dir = tmp2.path().join("工作 目录");
    let found_dir = tmp2.path().join("找到 的's");
    std::fs::create_dir_all(&project2_dir).unwrap();
    std::fs::create_dir_all(&found_dir).unwrap();
    let found_exe = found_dir.join("kimi.exe");
    std::fs::write(&found_exe, b"MZ").unwrap();
    let found_s = found_exe.to_string_lossy().to_string();
    let project2 = project2_dir.to_string_lossy().to_string();
    let home2 = tmp2.path().join("empty-home");
    std::fs::create_dir_all(&home2).unwrap();
    let paths2 = Paths::new(&home2);
    let fake2 = FakeRunner::new(vec![
        with_stdout(Some(0), &format!("{found_s}\r\n")),
        ok_status(),
    ]);
    let result2 = launch_kimi_window_with(&paths2, Platform::Windows, &fake2, &project2);
    assert!(result2.ok, "{result2:?}");
    assert_eq!(result2.kimi, Some(found_s.clone()));
    let calls2 = fake2.calls();
    assert_eq!(calls2.len(), 2);
    assert_eq!(
        calls2[0].args,
        args(&[
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            EXPECTED_FIND_KIMI_PS
        ])
    );
    let expected_ps2 = format!(
        "Start-Process -FilePath cmd.exe -ArgumentList '/k',{} -WorkingDirectory {}",
        ps_quote(&format!("\"{found_s}\"")),
        ps_quote(&project2)
    );
    assert!(expected_ps2.contains("找到 的''s"), "{expected_ps2}");
    assert_eq!(
        calls2[1].args,
        args(&["-NoProfile", "-NonInteractive", "-Command", &expected_ps2])
    );
    assert_eq!(calls2[1].timeout_ms, 15000);
    assert!(!calls2[1].windows_hide);
    assert_eq!(
        result2.to_json(),
        json!({"ok": true, "kimi": found_s, "cwd": project2})
    );
}

fn tmp_log_for(home: &std::path::Path) -> String {
    std::fs::read_to_string(home.join("lighthouse").join("monitor.log")).unwrap_or_default()
}

#[test]
fn l07_launch_failure_message_precedence_and_logs() {
    let (_tmp, paths, kimi, project) = simple_launch_fixture("launch-fail");

    // stderr (trimmed) wins over r.error.
    let fake = FakeRunner::new(vec![CommandOutput {
        status: Some(1),
        stderr: b"  ps boom \r\n".to_vec(),
        error: Some("ignored error".to_string()),
        ..CommandOutput::default()
    }]);
    let out = launch_kimi_window_with(&paths, Platform::Windows, &fake, &project);
    assert!(!out.ok);
    assert_eq!(out.error.as_deref(), Some("ps boom"));
    assert_eq!(out.kimi, Some(kimi.clone()));
    assert_eq!(
        out.to_json(),
        json!({"ok": false, "error": "ps boom", "kimi": kimi, "cwd": project})
    );
    let log = tmp_log_for(&paths.home);
    assert!(log.contains("launchKimiWindow failed: ps boom"), "{log}");

    // Blank stderr → r.error.message; spawn error with status None.
    let mut err_output = with_stderr(None, " \r\n");
    err_output.error = Some("program not found".to_string());
    let fake = FakeRunner::new(vec![err_output]);
    let out = launch_kimi_window_with(&paths, Platform::Windows, &fake, &project);
    assert!(!out.ok);
    assert_eq!(out.error.as_deref(), Some("program not found"));
    assert_eq!(
        out.to_json(),
        json!({"ok": false, "error": "program not found", "kimi": kimi, "cwd": project})
    );
    let log = tmp_log_for(&paths.home);
    assert!(
        log.contains("launchKimiWindow failed: program not found"),
        "{log}"
    );

    // Both empty: status None → `PowerShell 退出码 null`; Some(5) → `PowerShell 退出码 5`.
    let fake = FakeRunner::new(vec![with_stderr(None, "")]);
    let out = launch_kimi_window_with(&paths, Platform::Windows, &fake, &project);
    assert_eq!(out.error.as_deref(), Some("PowerShell 退出码 null"));
    let fake = FakeRunner::new(vec![with_stderr(Some(5), "")]);
    let out = launch_kimi_window_with(&paths, Platform::Windows, &fake, &project);
    assert_eq!(out.error.as_deref(), Some("PowerShell 退出码 5"));

    // F5: timeout output → ok:false with the ETIMEDOUT message, no panic.
    let fake = FakeRunner::new(vec![timed_out("powershell.exe")]);
    let out = launch_kimi_window_with(&paths, Platform::Windows, &fake, &project);
    assert!(!out.ok);
    assert_eq!(
        out.error.as_deref(),
        Some("spawnSync powershell.exe ETIMEDOUT")
    );
    assert_eq!(out.kimi, Some(kimi.clone()));
    let log = tmp_log_for(&paths.home);
    assert!(
        log.contains("launchKimiWindow failed: spawnSync powershell.exe ETIMEDOUT"),
        "{log}"
    );
    assert!(
        log.contains("launchKimiWindow failed: PowerShell 退出码 null"),
        "{log}"
    );
    assert!(
        log.contains("launchKimiWindow failed: PowerShell 退出码 5"),
        "{log}"
    );
}
