//! `setClipboard` (lib.mjs:1808-1845): win32 clip.exe → PowerShell fallback; darwin pbcopy;
//! linux wl-copy → xclip.

use std::panic::AssertUnwindSafe;

use crate::js::js_trim;
use crate::log::log;
use crate::paths::Paths;
use crate::process::{CommandSpec, Platform, Runner, SYSTEM_RUNNER, status_str};

/// The PowerShell clipboard fallback script (lib.mjs:1818-1821), concatenated verbatim.
pub const PS_CLIPBOARD_SCRIPT: &str = "[Console]::InputEncoding=[Text.Encoding]::UTF8; $v=[Console]::In.ReadToEnd(); Add-Type -AssemblyName System.Windows.Forms; for($i=0;$i -lt 5;$i++){try{[System.Windows.Forms.Clipboard]::SetText($v); exit 0}catch{try{if([System.Windows.Forms.Clipboard]::GetText() -ceq $v){exit 0}}catch{} Start-Sleep -Milliseconds 100}} exit 1";

pub fn set_clipboard(paths: &Paths, text: &str) -> bool {
    set_clipboard_with(paths, Platform::current(), "clip.exe", &SYSTEM_RUNNER, text)
}

pub fn set_clipboard_with(
    paths: &Paths,
    platform: Platform,
    clip_command: &str,
    runner: &dyn Runner,
    text: &str,
) -> bool {
    // Node wraps the whole body in try/catch: any internal error logs and returns false.
    match std::panic::catch_unwind(AssertUnwindSafe(|| {
        set_clipboard_inner(paths, platform, clip_command, runner, text)
    })) {
        Ok(result) => result,
        Err(payload) => {
            let message = if let Some(s) = payload.downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = payload.downcast_ref::<String>() {
                s.clone()
            } else {
                "unknown error".to_string()
            };
            log(paths, &format!("setClipboard failed: {message}"));
            false
        }
    }
}

fn set_clipboard_inner(
    paths: &Paths,
    platform: Platform,
    clip_command: &str,
    runner: &dyn Runner,
    text: &str,
) -> bool {
    match platform {
        Platform::Windows => set_clipboard_windows(paths, clip_command, runner, text),
        Platform::MacOs => {
            let out = runner.run(&CommandSpec {
                program: "pbcopy".to_string(),
                args: Vec::new(),
                stdin: Some(text.as_bytes().to_vec()),
                timeout_ms: 5000,
                windows_hide: false,
            });
            out.status == Some(0)
        }
        Platform::Linux => {
            let attempts: [(&str, Vec<String>); 2] = [
                ("wl-copy", Vec::new()),
                (
                    "xclip",
                    vec!["-selection".to_string(), "clipboard".to_string()],
                ),
            ];
            for (program, args) in attempts {
                let out = runner.run(&CommandSpec {
                    program: program.to_string(),
                    args,
                    stdin: Some(text.as_bytes().to_vec()),
                    timeout_ms: 5000,
                    windows_hide: false,
                });
                if out.status == Some(0) {
                    return true;
                }
            }
            false
        }
    }
}

fn set_clipboard_windows(
    paths: &Paths,
    clip_command: &str,
    runner: &dyn Runner,
    text: &str,
) -> bool {
    // clip.exe accepts UTF-16LE; a BOM would become a U+FEFF in the pasted text, so none is written.
    let utf16le: Vec<u8> = text.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    let clip = runner.run(&CommandSpec {
        program: clip_command.to_string(),
        args: Vec::new(),
        stdin: Some(utf16le),
        timeout_ms: 5000,
        windows_hide: true,
    });
    if clip.status == Some(0) {
        return true;
    }
    let clip_stderr = String::from_utf8_lossy(&clip.stderr);
    let stderr_trim = js_trim(&clip_stderr).to_string();
    log(
        paths,
        &format!(
            "setClipboard clip.exe failed: exit {} {}",
            status_str(clip.status),
            stderr_trim
        ),
    );
    let ps = runner.run(&CommandSpec {
        program: "powershell.exe".to_string(),
        args: [
            "-NoProfile",
            "-NonInteractive",
            "-STA",
            "-Command",
            PS_CLIPBOARD_SCRIPT,
        ]
        .iter()
        .map(|arg| arg.to_string())
        .collect(),
        stdin: Some(text.as_bytes().to_vec()),
        timeout_ms: 8000,
        windows_hide: true,
    });
    if ps.status == Some(0) {
        log(paths, "setClipboard: PowerShell fallback succeeded");
        return true;
    }
    let ps_stderr = String::from_utf8_lossy(&ps.stderr);
    let ps_stderr_trim = js_trim(&ps_stderr).to_string();
    log(
        paths,
        &format!(
            "setClipboard PowerShell failed: exit {} {}",
            status_str(ps.status),
            ps_stderr_trim
        ),
    );
    false
}
