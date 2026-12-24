//! `psQuote` / `findKimiExe` / `launchKimiWindow` (lib.mjs:1412-1458).

use std::path::Path;

use serde_json::{Map, Value};

use crate::js::js_trim;
use crate::log::log;
use crate::paths::{Paths, is_absolute_path, join_node_path};
use crate::process::{CommandSpec, Platform, Runner, SYSTEM_RUNNER, status_str};

/// The PowerShell probe used by `findKimiExe` (lib.mjs:1419-1420), concatenated verbatim.
pub const FIND_KIMI_PS: &str = "[Console]::OutputEncoding=[Text.Encoding]::UTF8; (Get-Command kimi -ErrorAction SilentlyContinue | Select-Object -First 1).Source";

/// `psQuote(s)` (lib.mjs:1412): single-quote a PowerShell string, doubling embedded quotes.
pub fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Result of `launchKimiWindow(cwd)` (lib.mjs:1430-1458). `kimi` is `None` when the launch
/// was refused before `findKimiExe` ran (Node omits the `kimi` key in those objects).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowLaunch {
    pub ok: bool,
    pub error: Option<String>,
    pub kimi: Option<String>,
    pub cwd: String,
}

impl WindowLaunch {
    /// JSON object with the same key existence as the Node return objects.
    pub fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("ok".into(), Value::Bool(self.ok));
        if let Some(error) = &self.error {
            map.insert("error".into(), Value::String(error.clone()));
        }
        if let Some(kimi) = &self.kimi {
            map.insert("kimi".into(), Value::String(kimi.clone()));
        }
        map.insert("cwd".into(), Value::String(self.cwd.clone()));
        Value::Object(map)
    }
}

/// `findKimiExe()` (lib.mjs:1414-1426) using the real system runner.
pub fn find_kimi_exe(paths: &Paths) -> String {
    find_kimi_exe_with(paths, &SYSTEM_RUNNER)
}

/// `findKimiExe()`: `<HOME>/bin/kimi.exe` when it is a regular file, otherwise ask PowerShell
/// for the first existing line of `(Get-Command kimi).Source`, otherwise `"kimi"`.
pub fn find_kimi_exe_with(paths: &Paths, runner: &dyn Runner) -> String {
    let local = join_node_path(&paths.home, &["bin", "kimi.exe"]);
    let local_str = local.to_string_lossy().to_string();
    if std::fs::metadata(&local)
        .map(|meta| meta.is_file())
        .unwrap_or(false)
    {
        return local_str;
    }
    // where.exe prints GBK on Chinese Windows; PowerShell is forced to UTF-8 instead.
    let out = runner.run(&CommandSpec {
        program: "powershell.exe".to_string(),
        args: ["-NoProfile", "-NonInteractive", "-Command", FIND_KIMI_PS]
            .iter()
            .map(|arg| arg.to_string())
            .collect(),
        stdin: None,
        timeout_ms: 8000,
        windows_hide: false,
    });
    let stdout = String::from_utf8_lossy(&out.stdout);
    for line in stdout.split('\n') {
        let candidate = js_trim(line);
        if !candidate.is_empty() && Path::new(candidate).exists() {
            return candidate.to_string();
        }
    }
    "kimi".to_string()
}

/// `launchKimiWindow(cwd)` (lib.mjs:1430-1458) using the real platform and runner.
pub fn launch_kimi_window(paths: &Paths, cwd: &str) -> WindowLaunch {
    launch_kimi_window_with(paths, Platform::current(), &SYSTEM_RUNNER, cwd)
}

/// `launchKimiWindow(cwd)`: Windows-only; opens an independent console window running kimi in
/// `cwd` through PowerShell `Start-Process`. Other platforms fail explicitly.
pub fn launch_kimi_window_with(
    paths: &Paths,
    platform: Platform,
    runner: &dyn Runner,
    cwd: &str,
) -> WindowLaunch {
    if platform != Platform::Windows {
        return WindowLaunch {
            ok: false,
            error: Some(
                "cli 模式目前仅支持 Windows；请改用 launch=\"api\" 或 launch=\"none\"。"
                    .to_string(),
            ),
            kimi: None,
            cwd: cwd.to_string(),
        };
    }
    if cwd.is_empty() || !is_absolute_path(cwd) {
        return WindowLaunch {
            ok: false,
            error: Some(format!(
                "拒绝启动：项目目录不是绝对路径（{}）",
                if cwd.is_empty() { "空" } else { cwd }
            )),
            kimi: None,
            cwd: cwd.to_string(),
        };
    }
    let is_dir = std::fs::metadata(cwd)
        .map(|meta| meta.is_dir())
        .unwrap_or(false);
    if !is_dir {
        return WindowLaunch {
            ok: false,
            error: Some(format!("拒绝启动：项目目录不存在（{cwd}）")),
            kimi: None,
            cwd: cwd.to_string(),
        };
    }

    let kimi = find_kimi_exe_with(paths, runner);
    let ps = format!(
        "Start-Process -FilePath cmd.exe -ArgumentList '/k',{} -WorkingDirectory {}",
        ps_quote(&format!("\"{kimi}\"")),
        ps_quote(cwd)
    );
    let out = runner.run(&CommandSpec {
        program: "powershell.exe".to_string(),
        args: ["-NoProfile", "-NonInteractive", "-Command", &ps]
            .iter()
            .map(|arg| arg.to_string())
            .collect(),
        stdin: None,
        timeout_ms: 15000,
        windows_hide: false,
    });
    if out.status == Some(0) {
        log(paths, &format!("launchKimiWindow ok: {kimi} cwd= {cwd}"));
        return WindowLaunch {
            ok: true,
            error: None,
            kimi: Some(kimi),
            cwd: cwd.to_string(),
        };
    }
    let stderr_text = String::from_utf8_lossy(&out.stderr);
    let stderr_trim = js_trim(&stderr_text).to_string();
    let err = if !stderr_trim.is_empty() {
        stderr_trim
    } else if let Some(error) = out.error.filter(|error| !error.is_empty()) {
        error
    } else {
        format!("PowerShell 退出码 {}", status_str(out.status))
    };
    log(paths, &format!("launchKimiWindow failed: {err}"));
    WindowLaunch {
        ok: false,
        error: Some(err),
        kimi: Some(kimi),
        cwd: cwd.to_string(),
    }
}
