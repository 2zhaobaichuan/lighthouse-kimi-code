//! `--real`: read-only inspection of the real environment (mirrors selftest.mjs:47-78).
//!
//! Read-only-ness is guaranteed by only calling read-only helpers: `Paths::from_env`,
//! `load_config`/`load_state` only when the `lighthouse/` dir / state file already exist,
//! `build_config(None)`/`State::empty()` otherwise, plus `resolve_session_cwd`,
//! `measure_session`, `read_relay_context`, `find_server_instances`, `std::fs::metadata`.
//! No `log()`, `update_state`, `ensure_dirs`, temporary dir or process-env change.

use lh_core::api::find_server_instances;
use lh_core::config::{Config, build_config, load_config};
use lh_core::goal::goal_for_session;
use lh_core::js::format_js_number;
use lh_core::measure::measure_session;
use lh_core::paths::Paths;
use lh_core::relay::read_relay_context;
use lh_core::sessions::resolve_session_cwd;
use lh_core::state::{State, load_state};
use lh_core::time_util::now_ms;
use lh_core::tools::support::get_current_session;
use serde_json::{Value, json};

use crate::selftest::{Options, RunOutcome};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RealCheck {
    pub name: &'static str,
    pub ok: bool,
    pub detail: String,
}

fn load_config_read_only(paths: &Paths) -> Result<Config, String> {
    if paths.state_dir.is_dir() {
        load_config(paths).map_err(|err| err.message().to_string())
    } else {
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

fn push_check(
    checks: &mut Vec<RealCheck>,
    lines: &mut Vec<String>,
    json_mode: bool,
    name: &'static str,
    ok: bool,
    detail: &str,
) {
    checks.push(RealCheck {
        name,
        ok,
        detail: detail.to_string(),
    });
    if !json_mode {
        let tag = if ok { "PASS" } else { "FAIL" };
        if detail.is_empty() {
            lines.push(format!("  {tag}  {name}"));
        } else {
            lines.push(format!("  {tag}  {name}  ({detail})"));
        }
    }
}

pub fn run_real(opts: &Options) -> RunOutcome {
    let paths = Paths::from_env();
    let home = paths.home.clone();
    let home_str = home.to_string_lossy().to_string();
    let mut checks: Vec<RealCheck> = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    if !opts.json {
        lines.push("== 真实环境只读检查 ==".to_string());
    }

    let home_ok = home.is_dir();
    push_check(
        &mut checks,
        &mut lines,
        opts.json,
        "KIMI_CODE_HOME 可读",
        home_ok,
        &home_str,
    );
    let config_toml = paths.config_toml();
    push_check(
        &mut checks,
        &mut lines,
        opts.json,
        "config.toml 可读",
        config_toml.exists(),
        "",
    );

    let cfg = match load_config_read_only(&paths) {
        Ok(cfg) => cfg,
        Err(err) => {
            push_check(
                &mut checks,
                &mut lines,
                opts.json,
                "config 可加载",
                false,
                &err,
            );
            Config::default()
        }
    };
    if !opts.json {
        lines.push(format!(
            "  config = {}",
            serde_json::to_string(&cfg).unwrap_or_else(|_| "null".to_string())
        ));
    }

    let state = match load_state_read_only(&paths) {
        Ok(state) => state,
        Err(err) => {
            push_check(
                &mut checks,
                &mut lines,
                opts.json,
                "state 可加载",
                false,
                &err,
            );
            State::empty()
        }
    };
    if !opts.json {
        lines.push(format!(
            "  state  = {} sessions={} handoffs={}",
            lh_core::normalize_node_path(&paths.state_file.to_string_lossy()),
            state.sessions.len(),
            state.handoffs.len()
        ));
    }

    let current = get_current_session(&state);
    if let Some((id, sess)) = current {
        let cwd = resolve_session_cwd(&paths, &id);
        let measure_input = sess.measure.as_ref().map(|m| Value::Object(m.clone()));
        let m = measure_session(&paths, &id, &cfg, measure_input.as_ref(), now_ms());
        let cwd_display = cwd.clone().unwrap_or_else(|| "(未知)".to_string());
        if !opts.json {
            lines.push(format!(
                "  current= {id} cwd= {cwd_display} status= {}",
                sess.status.as_str()
            ));
        }
        let measured_json = match &m {
            Some(mm) => serde_json::to_string(&json!({
                "tokens": mm.tokens,
                "pct": mm.pct,
                "limit": mm.limit,
                "known": mm.limit_known,
                "model": mm.model,
            }))
            .unwrap_or_else(|_| "null".to_string()),
            None => "null".to_string(),
        };
        if !opts.json {
            lines.push(format!("  measured= {measured_json}"));
        }
        let measure_detail = match &m {
            Some(mm) => format!("{} tokens", format_js_number(mm.tokens)),
            None => "无 token 事件".to_string(),
        };
        push_check(
            &mut checks,
            &mut lines,
            opts.json,
            "当前会话可测量",
            m.is_some(),
            &measure_detail,
        );
        push_check(
            &mut checks,
            &mut lines,
            opts.json,
            "当前会话 cwd 可解析",
            cwd.is_some(),
            cwd.as_deref().unwrap_or(""),
        );
        if let Some(cwd) = &cwd {
            let goal = goal_for_session(&state, &id);
            let archive = goal.get("archive_path").and_then(Value::as_str);
            let relay = read_relay_context(cwd, archive);
            if !opts.json {
                lines.push(format!(
                    "  relay  = {}",
                    json!({
                        "archive": relay.archive_exists,
                        "capabilities_missing": relay.capabilities_missing,
                        "user_directives_missing": relay.user_directives_missing,
                    })
                ));
            }
        }
    } else if !opts.json {
        lines.push("  current = (无)".to_string());
    }

    let instances = find_server_instances(&paths, now_ms()).len();
    if !opts.json {
        lines.push(format!("  fresh server instances = {instances}"));
    }
    let log_size = std::fs::metadata(&paths.log_file)
        .map(|meta| meta.len())
        .unwrap_or(0);
    if !opts.json {
        lines.push(format!("  monitor.log size = {log_size}"));
    }

    let pass = checks.iter().filter(|c| c.ok).count();
    let fail = checks.len() - pass;
    let exit_code = if fail > 0 { 1 } else { 0 };
    let stdout = if opts.json {
        let items: Vec<Value> = checks
            .iter()
            .map(|c| json!({"name": c.name, "ok": c.ok, "detail": c.detail}))
            .collect();
        let value = json!({
            "mode": "real",
            "pass": pass,
            "fail": fail,
            "checks": items,
            "home": home_str,
        });
        format!("{}\n", serde_json::to_string(&value).unwrap_or_default())
    } else {
        lines.push(format!("结果：PASS {pass} / FAIL {fail}"));
        format!("{}\n", lines.join("\n"))
    };
    RunOutcome {
        exit_code,
        stdout,
        stderr: String::new(),
    }
}
