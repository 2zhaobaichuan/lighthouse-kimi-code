//! `diagnose [--json]` — read-only environment diagnostics (no ensure_dirs / log / lock /
//! update_state / file creation).

use lh_core::api::find_server_instances;
use lh_core::config::{Config, build_config, load_config};
use lh_core::paths::Paths;
use lh_core::state::{State, load_state};
use lh_core::time_util::now_ms;
use serde_json::{Value, json};

use crate::PLUGIN_VERSION;

pub const USAGE: &str = "用法：lighthouse-tool diagnose [--json]";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: &'static str,
    pub ok: bool,
    pub detail: String,
}

fn one_line(text: &str) -> String {
    text.replace(['\r', '\n'], " ")
}

fn load_config_read_only(paths: &Paths) -> Result<Config, String> {
    if paths.state_dir.is_dir() {
        load_config(paths).map_err(|err| err.message().to_string())
    } else {
        // No `lighthouse/` dir means no config.json; build_config(None) is what load_config
        // would return, without creating directories.
        build_config(None).map_err(|err| err.message().to_string())
    }
}

fn load_state_read_only(paths: &Paths) -> Result<State, String> {
    if paths.state_file.exists() {
        load_state(paths).map_err(|err| err.message().to_string())
    } else {
        Ok(State::empty())
    }
}

pub fn collect(paths: &Paths) -> (Vec<Check>, bool) {
    let mut checks: Vec<Check> = Vec::new();

    let home_ok = paths.home.is_dir();
    checks.push(Check {
        name: "home",
        ok: home_ok,
        detail: paths.home.display().to_string(),
    });

    let config_toml_path = paths.config_toml();
    let config_toml_ok = config_toml_path.exists();
    checks.push(Check {
        name: "config_toml",
        ok: config_toml_ok,
        detail: if config_toml_ok {
            config_toml_path.display().to_string()
        } else {
            format!("{}（缺失）", config_toml_path.display())
        },
    });

    let (config_ok, config_detail) = match load_config_read_only(paths) {
        Ok(cfg) => (
            true,
            format!(
                "launch={} threshold={} enforce={}",
                cfg.launch.as_str(),
                cfg.threshold,
                cfg.enforce.as_str()
            ),
        ),
        Err(err) => (false, one_line(&err)),
    };
    checks.push(Check {
        name: "config",
        ok: config_ok,
        detail: config_detail,
    });

    let (state_ok, state_detail) = match load_state_read_only(paths) {
        Ok(state) => (
            true,
            format!(
                "sessions={} handoffs={} version={}",
                state.sessions.len(),
                state.handoffs.len(),
                state.version
            ),
        ),
        Err(err) => (false, one_line(&err)),
    };
    checks.push(Check {
        name: "state",
        ok: state_ok,
        detail: state_detail,
    });

    let log_bytes = std::fs::metadata(&paths.log_file)
        .map(|m| m.len())
        .unwrap_or(0);
    checks.push(Check {
        name: "log",
        ok: true,
        detail: log_bytes.to_string(),
    });

    let lock_present = paths.lock_file.exists();
    checks.push(Check {
        name: "lock",
        ok: true,
        detail: if lock_present { "present" } else { "absent" }.to_string(),
    });

    let instances = find_server_instances(paths, now_ms()).len();
    checks.push(Check {
        name: "server_instances",
        ok: true,
        detail: instances.to_string(),
    });

    let ok = config_ok && state_ok;
    (checks, ok)
}

pub fn report_json(checks: &[Check], ok: bool, home: &str) -> Value {
    let items: Vec<Value> = checks
        .iter()
        .map(|c| json!({"name": c.name, "ok": c.ok, "detail": c.detail}))
        .collect();
    json!({
        "ok": ok,
        "home": home,
        "checks": items,
        "version": PLUGIN_VERSION,
    })
}

pub fn run(args: &[String]) -> i32 {
    let mut json_flag = false;
    for arg in args {
        if arg == "--json" {
            if json_flag {
                eprintln!("{USAGE}");
                return 2;
            }
            json_flag = true;
        } else {
            eprintln!("{USAGE}");
            return 2;
        }
    }
    let paths = Paths::from_env();
    let (checks, ok) = collect(&paths);
    if json_flag {
        println!(
            "{}",
            serde_json::to_string_pretty(&report_json(&checks, ok, &paths.home.to_string_lossy()))
                .unwrap_or_else(|_| "{}".to_string())
        );
    } else {
        for c in &checks {
            let tag = if c.ok { "OK" } else { "FAIL" };
            println!("[{tag}] {} {}", c.name, one_line(&c.detail));
        }
        println!("diagnose：{}", if ok { "ok" } else { "fail" });
    }
    if ok { 0 } else { 1 }
}
