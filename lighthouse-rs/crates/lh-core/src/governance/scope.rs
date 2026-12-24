//! `declare_write_scope`, `begin_write_batch`, `record_scope_evidence` orchestration; VCS/backup
//! reversibility lives in `super::scope_backup`.

use std::cell::RefCell;
use std::collections::BTreeMap;

use lh_intent::{
    BatchInput, BatchPurpose, BatchStateSnapshot, EvidenceBatchSnapshot, EvidenceInput,
    EvidenceTestInput, LimitsPatch, ReduceTo, ScopeLimits, TaskBoundaryAction,
    check_batch_purpose_enabled, check_begin_write_batch, check_declared_entries,
    check_extend_count, check_extend_reason, check_extend_reference, check_limits_tighten,
    check_scope_evidence, check_task_boundary, check_write_scope_declare, check_write_scope_extend,
    count_budget_totals, normalize_batch_purpose,
};
use serde_json::{Map, Value, json};

use crate::config::{Config, load_config};
use crate::error::{Error, Result};
use crate::lock::{UpdateOptions, update_state_try};
use crate::paths::Paths;
use crate::quote_verify::verify_authorization_quote;
use crate::state::{Session, State, load_state};
use crate::time_util::now_ms;
use crate::tools::support::resolve_target_session;

use super::scope_backup;
use super::scope_state::{
    BatchRecord, BudgetUsed, LimitsJson, ScopeSnapshot, ScopeState, Violation, read_scope,
    write_scope,
};
use super::{effective_enforcement, new_batch_id, new_scope_id, new_task_id, session_project_root};

fn reject_scope(reason: String, scope: Option<&ScopeState>) -> Value {
    let mut map = Map::new();
    map.insert("ok".into(), Value::Bool(false));
    map.insert("rejected_reason".into(), Value::String(reason));
    map.insert("violations".into(), Value::Array(Vec::new()));
    if let Some(sc) = scope {
        if let Some(task) = &sc.task_id {
            map.insert("task_id".into(), Value::String(task.clone()));
        }
        if let Some(scope_id) = &sc.scope_id {
            map.insert("scope_id".into(), Value::String(scope_id.clone()));
        }
    }
    Value::Object(map)
}

fn nonneg_u64(value: Option<&Value>) -> Option<u64> {
    let v = value?;
    if v.is_null() {
        return None;
    }
    let n = v.as_f64()?;
    if n.is_finite() && n >= 0.0 && n.fract() == 0.0 && n <= u64::MAX as f64 {
        Some(n as u64)
    } else {
        None
    }
}

fn string_list_field(
    value: Option<&Value>,
    field: &str,
) -> std::result::Result<Vec<String>, String> {
    match value {
        Some(Value::Array(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item.as_str() {
                    Some(s) => out.push(s.to_string()),
                    None => return Err(format!("{field} 必须是字符串数组（含非字符串元素）")),
                }
            }
            Ok(out)
        }
        _ => Err(format!("{field} 必须是字符串数组")),
    }
}

fn opt_string_field(
    value: Option<&Value>,
    field: &str,
) -> std::result::Result<Option<String>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("{field} 必须是字符串或 null")),
    }
}

fn parse_limits_patch(value: Option<&Value>) -> std::result::Result<LimitsPatch, String> {
    let Some(v) = value else {
        return Ok(LimitsPatch::default());
    };
    if v.is_null() {
        return Ok(LimitsPatch::default());
    }
    let Some(obj) = v.as_object() else {
        return Err("limits 字段非法：必须是对象".to_string());
    };
    let mut patch = LimitsPatch::default();
    let keys = [
        "max_files",
        "max_loc",
        "task_total_files",
        "task_total_loc",
        "max_scope_extensions",
    ];
    for key in keys {
        let Some(raw) = obj.get(key) else {
            continue;
        };
        if raw.is_null() {
            continue;
        }
        let Some(n) = nonneg_u64(Some(raw)) else {
            return Err(format!("limits 字段非法：{key} 必须是非负整数"));
        };
        match key {
            "max_files" => patch.max_files = Some(n),
            "max_loc" => patch.max_loc = Some(n),
            "task_total_files" => patch.task_total_files = Some(n),
            "task_total_loc" => patch.task_total_loc = Some(n),
            "max_scope_extensions" => patch.max_scope_extensions = Some(n),
            _ => {}
        }
    }
    Ok(patch)
}

fn scope_limits_from_config(cfg: &Config) -> ScopeLimits {
    ScopeLimits {
        max_files: cfg.autonomy.max_files,
        max_loc: cfg.autonomy.max_loc,
        task_total_files: cfg.autonomy.task_total_files,
        task_total_loc: cfg.autonomy.task_total_loc,
        max_scope_extensions: cfg.autonomy.max_scope_extensions,
    }
}

fn all_scope_paths(scopes: &BTreeMap<String, ScopeSnapshot>) -> Vec<Vec<String>> {
    scopes.values().map(|s| s.paths.clone()).collect()
}

fn session_base_cwd(paths: &Paths, session_id: &str, sess: &Session, project_root: &str) -> String {
    crate::tools::support::session_cwd_of(paths, session_id, sess)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| project_root.to_string())
}

fn union_paths(existing: &[String], append: &[String]) -> Vec<String> {
    let mut out = existing.to_vec();
    for p in append {
        if !out.iter().any(|x| lh_intent::check_paths_equal(x, p)) {
            out.push(p.clone());
        }
    }
    out
}

fn distinct_string_count<'a>(values: impl Iterator<Item = &'a str>) -> u64 {
    let mut seen: Vec<&str> = Vec::new();
    for v in values {
        if !seen.contains(&v) {
            seen.push(v);
        }
    }
    seen.len() as u64
}

/// Actual `(files, loc)` of a settled batch record from its evidence payload.
fn settled_evidence_totals(batch: &BatchRecord) -> (u64, u64) {
    let Some(ev) = batch.evidence.as_ref() else {
        return (batch.actual_paths.len() as u64, 0);
    };
    let files = ev
        .get("files_changed")
        .and_then(Value::as_array)
        .map(|arr| distinct_string_count(arr.iter().filter_map(Value::as_str)))
        .unwrap_or_else(|| batch.actual_paths.len() as u64);
    let loc = ev.get("loc_changed").and_then(Value::as_u64).unwrap_or(0);
    (files, loc)
}

/// Single source of truth for `budget_used` rollups (`files`/`loc` = cumulative settled actual;
/// `task_total_files`/`task_total_loc` = settled actual + open batch estimates). Preserves
/// `extensions` and `declared_file_entries`.
fn recompute_scope_budget(scope: &mut ScopeState) {
    let rows: Vec<(bool, u64, u64)> = scope
        .batches
        .iter()
        .map(|b| {
            if b.status == "settled" {
                let (f, l) = settled_evidence_totals(b);
                (true, f, l)
            } else {
                (false, b.estimated_files, b.estimated_loc)
            }
        })
        .collect();
    let (sf, sl, tf, tl) = count_budget_totals(&rows);
    scope.budget_used.files = sf;
    scope.budget_used.loc = sl;
    scope.budget_used.task_total_files = tf;
    scope.budget_used.task_total_loc = tl;
}

/// Effective task cumulative limits shared by `begin_write_batch`, `record_scope_evidence` and
/// Post `task_total_exceeded`: base `scope.effective_limits` plus, for every settled batch with
/// `evidence.over_budget_confirmed == true`, its actual totals from `settled_evidence_totals(b)`
/// (the same counter used by `recompute_scope_budget`). Neither global config nor
/// `scope.effective_limits` nor `budget_used` is mutated by reading this value: `budget_used`
/// continues to report settled actual + open estimates truthfully, while a confirmed overrun
/// widens the task budget basis so the user-confirmed excess is not double-charged.
pub(crate) fn effective_scope_limits(scope: &ScopeState) -> ScopeLimits {
    let mut limits = scope.effective_limits.to_limits();
    let mut confirmed_extra_files = 0u64;
    let mut confirmed_extra_loc = 0u64;
    for b in &scope.batches {
        if b.status != "settled" {
            continue;
        }
        let confirmed = b
            .evidence
            .as_ref()
            .and_then(|ev| ev.get("over_budget_confirmed"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if confirmed {
            let (f, l) = settled_evidence_totals(b);
            confirmed_extra_files = confirmed_extra_files.saturating_add(f);
            confirmed_extra_loc = confirmed_extra_loc.saturating_add(l);
        }
    }
    limits.task_total_files = limits
        .task_total_files
        .saturating_add(confirmed_extra_files);
    limits.task_total_loc = limits.task_total_loc.saturating_add(confirmed_extra_loc);
    limits
}

struct DeclareParsed {
    raw_paths: Vec<String>,
    task_id: Option<String>,
    extend_of: Option<String>,
    reason: Option<String>,
    user_quote: Option<String>,
    new_task_approved: bool,
    restore_enforcement: bool,
    limits: LimitsPatch,
}

fn parse_declare(args: &Value) -> std::result::Result<DeclareParsed, String> {
    let raw_paths = string_list_field(args.get("paths"), "paths")?;
    let task_id = opt_string_field(args.get("task_id"), "task_id")?
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let extend_of = opt_string_field(args.get("extend_of"), "extend_of")?
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let reason = opt_string_field(args.get("reason"), "reason")?;
    let user_quote = opt_string_field(args.get("user_quote"), "user_quote")?;
    let new_task_approved = matches!(
        args.get("new_task_approved_by_user"),
        Some(Value::Bool(true))
    );
    let restore_enforcement = matches!(args.get("restore_enforcement"), Some(Value::Bool(true)));
    let limits = parse_limits_patch(args.get("limits"))?;
    Ok(DeclareParsed {
        raw_paths,
        task_id,
        extend_of,
        reason,
        user_quote,
        new_task_approved,
        restore_enforcement,
        limits,
    })
}

fn snapshot_scope_value(sess: &Session) -> Value {
    sess.extra.get("scope").cloned().unwrap_or(Value::Null)
}

/// MCP entry: `declare_write_scope`.
pub fn tool_declare_write_scope(paths: &Paths, args: &Value) -> Result<Value> {
    let state = load_state(paths)?;
    let (session_id, sess) = resolve_target_session(&state, args.get("session_id"))?;
    let cfg = load_config(paths)?;
    let scope_opt = read_scope(&sess);
    let parsed = match parse_declare(args) {
        Ok(p) => p,
        Err(err) => return Ok(reject_scope(err, scope_opt.as_ref())),
    };
    let project_root = match session_project_root(paths, &session_id, &sess) {
        Some(root) => root,
        None => {
            return Ok(reject_scope(
                "无法确定项目根（会话缺少 cwd）".to_string(),
                scope_opt.as_ref(),
            ));
        }
    };
    let project_root_str = project_root.to_string_lossy().to_string();
    let base_cwd_str = session_base_cwd(paths, &session_id, &sess, &project_root_str);
    let normalized_paths =
        match check_write_scope_declare(&parsed.raw_paths, &base_cwd_str, &project_root_str) {
            Ok(p) => p,
            Err(err) => return Ok(reject_scope(err, scope_opt.as_ref())),
        };
    if normalized_paths
        .iter()
        .any(|p| lh_intent::check_is_absolute_scope_path(p))
    {
        let quote = parsed.user_quote.as_deref().unwrap_or("");
        let verified = !quote.trim().is_empty()
            && verify_authorization_quote(paths, &state, &session_id, quote).is_ok();
        if !verified {
            return Ok(reject_scope(
                "项目外路径须老板明确授权：paths 含项目外绝对路径，须提供通过原话核验的真实用户消息 user_quote"
                    .to_string(),
                scope_opt.as_ref(),
            ));
        }
    }

    let current_task_id = scope_opt
        .as_ref()
        .and_then(|s| s.task_id.clone())
        .filter(|t| !t.is_empty());
    let first = current_task_id.is_none();
    let config_limits = scope_limits_from_config(&cfg);
    let current_limits = match &scope_opt {
        Some(sc) if !first => sc.effective_limits.to_limits(),
        _ => config_limits,
    };
    let quote_nonempty = parsed
        .user_quote
        .as_deref()
        .map(|q| !q.trim().is_empty())
        .unwrap_or(false);
    let opens_new_task = !first && parsed.new_task_approved && quote_nonempty;
    let limits_base = if first || opens_new_task {
        &config_limits
    } else {
        &current_limits
    };
    let effective_limits = match check_limits_tighten(&config_limits, limits_base, &parsed.limits) {
        Ok(l) => l,
        Err(err) => return Ok(reject_scope(err, scope_opt.as_ref())),
    };
    // user_quote is a new-task credential only when new_task_approved_by_user=true; otherwise it
    // serves project-external path or restore_enforcement authorization (verified separately above).
    let boundary_quote = if parsed.new_task_approved {
        parsed.user_quote.as_deref()
    } else {
        None
    };
    let action = match check_task_boundary(
        first,
        current_task_id.as_deref(),
        parsed.task_id.as_deref(),
        parsed.new_task_approved,
        boundary_quote,
    ) {
        Ok(a) => a,
        Err(err) => return Ok(reject_scope(err, scope_opt.as_ref())),
    };

    // Pre-check authorization quotes BEFORE any scope/backup construction or IO backup work.
    if action == TaskBoundaryAction::OpenNewTask {
        let quote = parsed.user_quote.as_deref().unwrap_or("");
        if let Err(reason) = verify_authorization_quote(paths, &state, &session_id, quote) {
            return Ok(reject_scope(
                format!("开新任务授权原话核验未通过：{reason}"),
                scope_opt.as_ref(),
            ));
        }
    }
    if parsed.restore_enforcement {
        let quote = parsed.user_quote.as_deref().unwrap_or("");
        if let Err(reason) = verify_authorization_quote(paths, &state, &session_id, quote) {
            return Ok(reject_scope(
                format!("恢复 strict 强制（restore_enforcement）原话核验未通过：{reason}"),
                scope_opt.as_ref(),
            ));
        }
    }

    let now = now_ms();
    let old_scope = scope_opt.clone();
    let scope_ids_old: Vec<String> = old_scope
        .as_ref()
        .map(|s| s.scope_ids.clone())
        .unwrap_or_default();
    let scopes_old: BTreeMap<String, ScopeSnapshot> = old_scope
        .as_ref()
        .map(|s| s.scopes.clone())
        .unwrap_or_default();
    let extensions_old = old_scope
        .as_ref()
        .map(|s| s.budget_used.extensions)
        .unwrap_or(0);

    let mut scope = old_scope.clone().unwrap_or_default();
    let scope_id_new = new_scope_id();
    let kind;

    match action {
        TaskBoundaryAction::ReuseCurrent => {
            if let Some(extend_of) = parsed.extend_of.as_deref() {
                if let Err(err) = check_extend_reference(extend_of, &scope_ids_old) {
                    return Ok(reject_scope(err, scope_opt.as_ref()));
                }
                if !scopes_old.contains_key(extend_of) {
                    return Ok(reject_scope(
                        format!("extend_of 指向的 scope_id 不存在：{extend_of}"),
                        scope_opt.as_ref(),
                    ));
                }
                if let Err(err) = check_extend_reason(parsed.reason.as_deref()) {
                    return Ok(reject_scope(err, scope_opt.as_ref()));
                }
                let existing_paths = scopes_old
                    .get(extend_of)
                    .map(|s| s.paths.clone())
                    .unwrap_or_default();
                let inside_append: Vec<String> = normalized_paths
                    .iter()
                    .filter(|p| !lh_intent::check_is_absolute_scope_path(p))
                    .cloned()
                    .collect();
                if !inside_append.is_empty()
                    && let Err(err) = check_write_scope_extend(&existing_paths, &inside_append)
                {
                    return Ok(reject_scope(err, scope_opt.as_ref()));
                }
                if let Err(err) =
                    check_extend_count(extensions_old, effective_limits.max_scope_extensions)
                {
                    return Ok(reject_scope(err, scope_opt.as_ref()));
                }
                let new_paths = union_paths(&existing_paths, &normalized_paths);
                let existing_all = all_scope_paths(&scopes_old);
                let declared = match check_declared_entries(
                    &existing_all,
                    &new_paths,
                    effective_limits.task_total_files,
                ) {
                    Ok(n) => n,
                    Err(err) => return Ok(reject_scope(err, scope_opt.as_ref())),
                };
                scope.scopes.insert(
                    scope_id_new.clone(),
                    ScopeSnapshot {
                        paths: new_paths.clone(),
                        created_at: now,
                    },
                );
                scope.scope_ids.push(scope_id_new.clone());
                scope.scope_id = Some(scope_id_new.clone());
                scope.paths = new_paths;
                scope.effective_limits = LimitsJson::from_limits(&effective_limits);
                scope.budget_used.declared_file_entries = declared;
                scope.budget_used.extensions = extensions_old + 1;
                kind = "extend";
            } else {
                let existing_all = all_scope_paths(&scopes_old);
                let declared = match check_declared_entries(
                    &existing_all,
                    &normalized_paths,
                    effective_limits.task_total_files,
                ) {
                    Ok(n) => n,
                    Err(err) => return Ok(reject_scope(err, scope_opt.as_ref())),
                };
                scope.scopes.insert(
                    scope_id_new.clone(),
                    ScopeSnapshot {
                        paths: normalized_paths.clone(),
                        created_at: now,
                    },
                );
                scope.scope_ids.push(scope_id_new.clone());
                scope.scope_id = Some(scope_id_new.clone());
                scope.paths = normalized_paths.clone();
                scope.effective_limits = LimitsJson::from_limits(&effective_limits);
                scope.budget_used.declared_file_entries = declared;
                kind = "declare";
            }
        }
        TaskBoundaryAction::IssueFirstTask | TaskBoundaryAction::OpenNewTask => {
            let is_new_task = action == TaskBoundaryAction::OpenNewTask;
            let declared = match check_declared_entries(
                &[],
                &normalized_paths,
                effective_limits.task_total_files,
            ) {
                Ok(n) => n,
                Err(err) => return Ok(reject_scope(err, scope_opt.as_ref())),
            };
            let task_id_new = new_task_id();
            if is_new_task {
                scope.violations.clear();
                scope.stop_violation_blocked_once = false;
            }
            scope.task_id = Some(task_id_new);
            scope.scope_id = Some(scope_id_new.clone());
            scope.scope_ids = vec![scope_id_new.clone()];
            scope.scopes.clear();
            scope.scopes.insert(
                scope_id_new.clone(),
                ScopeSnapshot {
                    paths: normalized_paths.clone(),
                    created_at: now,
                },
            );
            scope.paths = normalized_paths.clone();
            scope.effective_limits = LimitsJson::from_limits(&effective_limits);
            scope.budget_used = BudgetUsed {
                files: 0,
                loc: 0,
                extensions: 0,
                task_total_files: 0,
                task_total_loc: 0,
                declared_file_entries: declared,
            };
            scope.next_batch_index = 1;
            scope.open_batch_id = None;
            scope.batches.clear();
            scope.vcs_state = None;
            scope.backup_path = None;
            kind = if is_new_task {
                "new_task"
            } else {
                "first_declare"
            };
        }
    }

    let (vcs_state, backup_path) =
        scope_backup::compute_reversibility(paths, &project_root, &cfg, &scope.paths, now);
    if vcs_state == "unavailable" {
        scope.downgraded_advisory = true;
    } else if parsed.restore_enforcement {
        scope.downgraded_advisory = false;
    }
    scope.vcs_state = Some(vcs_state);
    scope.backup_path = backup_path;
    recompute_scope_budget(&mut scope);
    scope.reconcile_violations();
    scope.updated_at = now;
    let ledger_entry = json!({
        "kind": kind,
        "task_id": scope.task_id,
        "scope_id": scope.scope_id,
        "paths": scope.paths,
        "extend_of": parsed.extend_of,
        "reason": parsed.reason,
        "new_task_approved_by_user": parsed.new_task_approved,
        "restore_enforcement": parsed.restore_enforcement,
        "user_quote": parsed.user_quote,
        "extensions": scope.budget_used.extensions,
        "declared_file_entries": scope.budget_used.declared_file_entries,
        "task_total_files": scope.budget_used.task_total_files,
        "task_total_loc": scope.budget_used.task_total_loc,
        "at": now,
    });
    scope.push_ledger(ledger_entry);

    let snapshot_value = snapshot_scope_value(&sess);
    let captured_conflict: RefCell<bool> = RefCell::new(false);
    let scope_for_write = scope.clone();
    let sid_for_write = session_id.clone();
    let opts = UpdateOptions {
        timeout_ms: None,
        required: true,
    };
    let update_result = update_state_try(paths, &opts, |state: &mut State| -> Result<()> {
        let current_value = state
            .sessions
            .get(&sid_for_write)
            .map(|s| s.extra.get("scope").cloned().unwrap_or(Value::Null))
            .unwrap_or(Value::Null);
        if current_value != snapshot_value {
            *captured_conflict.borrow_mut() = true;
            return Err(Error::new("scope-concurrent-change"));
        }
        let Some(sess_mut) = state.sessions.get_mut(&sid_for_write) else {
            return Err(Error::new("scope-session-missing"));
        };
        write_scope(sess_mut, &scope_for_write);
        Ok(())
    });
    match update_result {
        Ok(Some(())) => {}
        Ok(None) => return Err(Error::new("状态更新失败：未获得状态锁")),
        Err(err) => {
            if *captured_conflict.borrow() {
                return Ok(reject_scope(
                    "并发冲突：状态已变化，请重试".to_string(),
                    scope_opt.as_ref(),
                ));
            }
            return Err(err);
        }
    }

    let unresolved_violations: Vec<Value> = scope
        .violations
        .iter()
        .filter(|v| !v.resolved)
        .map(Violation::to_value)
        .collect();
    Ok(json!({
        "ok": true,
        "scope_id": scope.scope_id,
        "paths": scope.paths,
        "violations": unresolved_violations,
        "task_id": scope.task_id,
        "effective_limits": scope.effective_limits.to_value(),
        "budget_used": scope.budget_used,
        "vcs_state": scope.vcs_state,
        "backup_path": scope.backup_path,
    }))
}

// ------------------------------------------------------------------ begin_write_batch

#[allow(clippy::too_many_arguments)]
fn batch_response(
    ok: bool,
    batch_id: Option<&str>,
    limits: &LimitsJson,
    before: (u64, u64, u64),
    after: (u64, u64, u64),
    rejected_reason: Option<String>,
    must_reduce_to: Option<&ReduceTo>,
    enforcement: &str,
) -> Value {
    json!({
        "ok": ok,
        "batch_id": batch_id,
        "effective_limits": limits.to_value(),
        "budget_before": {
            "task_total_files": before.0,
            "task_total_loc": before.1,
            "extensions": before.2,
        },
        "budget_after_estimate": {
            "task_total_files": after.0,
            "task_total_loc": after.1,
            "extensions": after.2,
        },
        "rejected_reason": rejected_reason,
        "must_reduce_to": must_reduce_to.map(|r| json!({
            "estimated_files": r.estimated_files,
            "estimated_loc": r.estimated_loc,
        })),
        "enforcement": enforcement,
    })
}

/// MCP entry: `begin_write_batch`.
pub fn tool_begin_write_batch(paths: &Paths, args: &Value) -> Result<Value> {
    let state = load_state(paths)?;
    let (session_id, sess) = resolve_target_session(&state, args.get("session_id"))?;
    let cfg = load_config(paths)?;
    let mut scope_opt = read_scope(&sess);
    let limits = scope_opt
        .as_ref()
        .map(|s| s.effective_limits.clone())
        .unwrap_or_else(|| LimitsJson::from_autonomy(&cfg.autonomy));
    let enforcement = effective_enforcement(&cfg, scope_opt.as_ref()).to_string();
    let before = match &scope_opt {
        Some(sc) => (
            sc.budget_used.task_total_files,
            sc.budget_used.task_total_loc,
            sc.budget_used.extensions,
        ),
        None => (0, 0, 0),
    };

    let fail_parse = |reason: String, est_files: u64, est_loc: u64| -> Value {
        let after = (
            before.0.saturating_add(est_files),
            before.1.saturating_add(est_loc),
            before.2,
        );
        batch_response(
            false,
            None,
            &limits,
            before,
            after,
            Some(reason),
            None,
            &enforcement,
        )
    };

    let task_id = match opt_string_field(args.get("task_id"), "task_id") {
        Ok(Some(s)) => s.trim().to_string(),
        Ok(None) => String::new(),
        Err(err) => return Ok(fail_parse(format!("任务参数非法：{err}"), 0, 0)),
    };
    let scope_id = match opt_string_field(args.get("scope_id"), "scope_id") {
        Ok(Some(s)) => s.trim().to_string(),
        Ok(None) => String::new(),
        Err(err) => return Ok(fail_parse(format!("任务参数非法：{err}"), 0, 0)),
    };
    let Some(batch_index) = nonneg_u64(args.get("batch_index")) else {
        return Ok(fail_parse(
            "batch_index 字段非法：必须是非负整数".to_string(),
            0,
            0,
        ));
    };
    let Some(estimated_files) = nonneg_u64(args.get("estimated_files")) else {
        return Ok(fail_parse(
            "estimated_files 字段非法：必须是非负整数".to_string(),
            0,
            0,
        ));
    };
    let Some(estimated_loc) = nonneg_u64(args.get("estimated_loc")) else {
        return Ok(fail_parse(
            "estimated_loc 字段非法：必须是非负整数".to_string(),
            estimated_files,
            0,
        ));
    };
    let raw_paths = match string_list_field(args.get("paths"), "paths") {
        Ok(v) => v,
        Err(err) => return Ok(fail_parse(err, estimated_files, estimated_loc)),
    };
    let project_root_str = session_project_root(paths, &session_id, &sess)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    let base_cwd_str = session_base_cwd(paths, &session_id, &sess, &project_root_str);
    let mut normalized_paths: Vec<String> = Vec::new();
    let mut invalid_paths: Vec<String> = Vec::new();
    for raw in &raw_paths {
        match lh_intent::normalize_scope_input_path(raw, &base_cwd_str, &project_root_str) {
            Ok(p) => normalized_paths.push(p),
            Err(_) => invalid_paths.push(raw.clone()),
        }
    }
    let reason = opt_string_field(args.get("reason"), "reason").unwrap_or(None);

    let purpose = match args.get("purpose") {
        None | Some(Value::Null) => BatchPurpose::TaskProduct,
        Some(Value::String(s)) => match normalize_batch_purpose(s) {
            Some(p) => p,
            None => {
                return Ok(fail_parse(
                    format!("purpose 非法（{s}）：只能是 task_product|refactor|cleanup|bugfix"),
                    estimated_files,
                    estimated_loc,
                ));
            }
        },
        Some(_) => {
            return Ok(fail_parse(
                "purpose 字段非法：必须是字符串或 null（task_product|refactor|cleanup|bugfix）"
                    .to_string(),
                estimated_files,
                estimated_loc,
            ));
        }
    };
    let purpose_autonomy_enabled = check_batch_purpose_enabled(
        purpose,
        cfg.autonomy.cleanup,
        cfg.autonomy.refactor,
        cfg.autonomy.bugfix,
    );
    let delete_confirmation_quote = match opt_string_field(
        args.get("delete_confirmation_quote"),
        "delete_confirmation_quote",
    ) {
        Ok(q) => q,
        Err(err) => return Ok(fail_parse(err, estimated_files, estimated_loc)),
    };
    // Any provided string (even empty/whitespace) counts as a confirmation attempt so an empty
    // string cannot masquerade as "no confirmation".
    let has_delete_quote = delete_confirmation_quote.is_some();
    let delete_quote_verified = has_delete_quote
        && verify_authorization_quote(
            paths,
            &state,
            &session_id,
            delete_confirmation_quote.as_deref().unwrap_or(""),
        )
        .is_ok();

    if let Some(sc) = scope_opt.as_mut() {
        sc.reconcile_violations();
    }
    let has_unresolved_task_total_exceeded = scope_opt
        .as_ref()
        .map(|sc| {
            sc.violations
                .iter()
                .any(|v| !v.resolved && v.kind == "task_total_exceeded")
        })
        .unwrap_or(false);
    let rule_limits = scope_opt
        .as_ref()
        .map(effective_scope_limits)
        .unwrap_or_else(|| limits.to_limits());
    let snapshot = BatchStateSnapshot {
        current_task_id: scope_opt.as_ref().and_then(|s| s.task_id.clone()),
        scope_ids: scope_opt
            .as_ref()
            .map(|s| s.scope_ids.clone())
            .unwrap_or_default(),
        scopes: scope_opt
            .as_ref()
            .map(|s| {
                s.scopes
                    .iter()
                    .map(|(k, v)| (k.clone(), v.paths.clone()))
                    .collect()
            })
            .unwrap_or_default(),
        next_batch_index: scope_opt.as_ref().map(|s| s.next_batch_index).unwrap_or(1),
        limits: rule_limits,
        used_task_total_files: before.0,
        used_task_total_loc: before.1,
        extensions_used: before.2,
        has_unresolved_task_total_exceeded,
    };
    let input = BatchInput {
        task_id,
        scope_id,
        batch_index,
        estimated_files,
        estimated_loc,
        paths: normalized_paths.clone(),
        invalid_paths,
        purpose,
        purpose_autonomy_enabled,
        has_delete_quote,
        delete_quote_verified,
    };
    let outcome = check_begin_write_batch(&input, &snapshot);
    let after = (
        before.0.saturating_add(estimated_files),
        before.1.saturating_add(estimated_loc),
        before.2,
    );
    if !outcome.ok {
        return Ok(batch_response(
            false,
            None,
            &limits,
            before,
            after,
            outcome.rejected_reason,
            outcome.must_reduce_to.as_ref(),
            &enforcement,
        ));
    }

    let Some(old_scope) = scope_opt.clone() else {
        return Ok(fail_parse(
            "scope_id 不存在：当前会话尚无 scope".to_string(),
            estimated_files,
            estimated_loc,
        ));
    };
    let batch_id = new_batch_id();
    let now = now_ms();
    let mut scope = old_scope;
    scope.next_batch_index = snapshot.next_batch_index.saturating_add(1);
    scope.open_batch_id = Some(batch_id.clone());
    scope.batches.push(BatchRecord {
        batch_id: batch_id.clone(),
        batch_index,
        scope_id: input.scope_id.clone(),
        paths: normalized_paths.clone(),
        estimated_files,
        estimated_loc,
        actual_paths: Vec::new(),
        evidence: None,
        status: "open".to_string(),
        purpose: purpose.to_string(),
        delete_confirmed: has_delete_quote && delete_quote_verified,
        created_at: now,
    });
    recompute_scope_budget(&mut scope);
    scope.reconcile_violations();
    scope.updated_at = now;
    scope.push_ledger(json!({
        "kind": "begin_batch",
        "batch_id": batch_id,
        "batch_index": batch_index,
        "task_id": input.task_id,
        "scope_id": input.scope_id,
        "estimated_files": estimated_files,
        "estimated_loc": estimated_loc,
        "paths": normalized_paths,
        "purpose": purpose.to_string(),
        "delete_confirmed": has_delete_quote && delete_quote_verified,
        "reason": reason,
        "at": now,
    }));
    let after_commit = (
        scope.budget_used.task_total_files,
        scope.budget_used.task_total_loc,
        scope.budget_used.extensions,
    );

    let snapshot_value = snapshot_scope_value(&sess);
    let captured_conflict: RefCell<bool> = RefCell::new(false);
    let scope_for_write = scope.clone();
    let sid_for_write = session_id.clone();
    let opts = UpdateOptions {
        timeout_ms: None,
        required: true,
    };
    let update_result = update_state_try(paths, &opts, |state: &mut State| -> Result<()> {
        let current_value = state
            .sessions
            .get(&sid_for_write)
            .map(|s| s.extra.get("scope").cloned().unwrap_or(Value::Null))
            .unwrap_or(Value::Null);
        if current_value != snapshot_value {
            *captured_conflict.borrow_mut() = true;
            return Err(Error::new("scope-concurrent-change"));
        }
        let Some(sess_mut) = state.sessions.get_mut(&sid_for_write) else {
            return Err(Error::new("scope-session-missing"));
        };
        write_scope(sess_mut, &scope_for_write);
        Ok(())
    });
    match update_result {
        Ok(Some(())) => {}
        Ok(None) => return Err(Error::new("状态更新失败：未获得状态锁")),
        Err(err) => {
            if *captured_conflict.borrow() {
                return Ok(batch_response(
                    false,
                    None,
                    &limits,
                    before,
                    after,
                    Some("并发冲突：状态已变化，请重试".to_string()),
                    None,
                    &enforcement,
                ));
            }
            return Err(err);
        }
    }

    Ok(batch_response(
        true,
        Some(&batch_id),
        &limits,
        before,
        after_commit,
        None,
        None,
        &enforcement,
    ))
}

// ------------------------------------------------------------------ record_scope_evidence

fn evidence_response(
    ok: bool,
    violations: Vec<Value>,
    requires_c_level: bool,
    rejected_reason: Option<String>,
) -> Value {
    json!({
        "ok": ok,
        "violations": violations,
        "requires_c_level": requires_c_level,
        "rejected_reason": rejected_reason,
    })
}

fn parse_evidence_tests(
    value: Option<&Value>,
) -> std::result::Result<Vec<(String, String, String)>, String> {
    let Some(v) = value else {
        return Err("tests 必须是数组".to_string());
    };
    if v.is_null() {
        return Err("tests 必须是数组".to_string());
    }
    let Some(items) = v.as_array() else {
        return Err("tests 必须是数组".to_string());
    };
    let mut out = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            return Err(format!("tests[{idx}] 必须是对象"));
        };
        let path = match obj.get("path") {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(s)) => s.clone(),
            Some(_) => return Err(format!("tests[{idx}].path 必须是字符串")),
        };
        let result = match obj.get("result") {
            Some(Value::String(s)) => {
                let lowered = s.trim().to_ascii_lowercase();
                if lowered == "pass" || lowered == "fail" || lowered == "missing" {
                    lowered
                } else {
                    return Err(format!(
                        "tests[{idx}].result 非法：必须是 pass|fail|missing"
                    ));
                }
            }
            _ => {
                return Err(format!(
                    "tests[{idx}].result 非法：必须是 pass|fail|missing"
                ));
            }
        };
        let command = match obj.get("command") {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(s)) => s.clone(),
            Some(_) => return Err(format!("tests[{idx}].command 必须是字符串")),
        };
        out.push((path, result, command));
    }
    Ok(out)
}

fn write_scope_with_optimistic_check(
    paths: &Paths,
    session_id: &str,
    snapshot_value: &Value,
    scope: &ScopeState,
) -> Result<std::result::Result<(), ()>> {
    let captured_conflict: RefCell<bool> = RefCell::new(false);
    let scope_for_write = scope.clone();
    let sid_for_write = session_id.to_string();
    let opts = UpdateOptions {
        timeout_ms: None,
        required: true,
    };
    let update_result = update_state_try(paths, &opts, |state: &mut State| -> Result<()> {
        let current_value = state
            .sessions
            .get(&sid_for_write)
            .map(|s| s.extra.get("scope").cloned().unwrap_or(Value::Null))
            .unwrap_or(Value::Null);
        if current_value != *snapshot_value {
            *captured_conflict.borrow_mut() = true;
            return Err(Error::new("scope-concurrent-change"));
        }
        let Some(sess_mut) = state.sessions.get_mut(&sid_for_write) else {
            return Err(Error::new("scope-session-missing"));
        };
        write_scope(sess_mut, &scope_for_write);
        Ok(())
    });
    match update_result {
        Ok(Some(())) => Ok(Ok(())),
        Ok(None) => Err(Error::new("状态更新失败：未获得状态锁")),
        Err(err) => {
            if *captured_conflict.borrow() {
                Ok(Err(()))
            } else {
                Err(err)
            }
        }
    }
}

/// MCP entry: `record_scope_evidence`.
pub fn tool_record_scope_evidence(paths: &Paths, args: &Value) -> Result<Value> {
    let state = load_state(paths)?;
    let (session_id, sess) = resolve_target_session(&state, args.get("session_id"))?;
    let scope_opt = read_scope(&sess);
    let task_id = match opt_string_field(args.get("task_id"), "task_id") {
        Ok(Some(s)) => s.trim().to_string(),
        Ok(None) => String::new(),
        Err(err) => return Ok(evidence_response(false, vec![], false, Some(err))),
    };
    let batch_id = match opt_string_field(args.get("batch_id"), "batch_id") {
        Ok(Some(s)) => s.trim().to_string(),
        Ok(None) => String::new(),
        Err(err) => return Ok(evidence_response(false, vec![], false, Some(err))),
    };
    let raw_files = match string_list_field(args.get("files_changed"), "files_changed") {
        Ok(v) => v,
        Err(err) => return Ok(evidence_response(false, vec![], false, Some(err))),
    };
    let Some(loc_changed) = nonneg_u64(args.get("loc_changed")) else {
        return Ok(evidence_response(
            false,
            vec![],
            false,
            Some("loc_changed 字段非法：必须是非负整数".to_string()),
        ));
    };
    let tests = match parse_evidence_tests(args.get("tests")) {
        Ok(t) => t,
        Err(err) => return Ok(evidence_response(false, vec![], false, Some(err))),
    };
    let user_waived_test = matches!(args.get("user_waived_test"), Some(Value::Bool(true)));
    let user_quote = match opt_string_field(args.get("user_quote"), "user_quote") {
        Ok(q) => q,
        Err(err) => return Ok(evidence_response(false, vec![], false, Some(err))),
    };

    let Some(old_scope) = scope_opt.clone() else {
        return Ok(evidence_response(
            false,
            vec![],
            false,
            Some(format!("batch_id 不存在：{batch_id}（当前会话尚无 scope）")),
        ));
    };
    let project_root_str = session_project_root(paths, &session_id, &sess)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    let base_cwd_str = session_base_cwd(paths, &session_id, &sess, &project_root_str);
    let mut normalized_files: Vec<String> = Vec::new();
    for raw in &raw_files {
        let p = match lh_intent::normalize_scope_input_path(raw, &base_cwd_str, &project_root_str) {
            Ok(p) => p,
            Err(_) => raw.replace('\\', "/"),
        };
        if !normalized_files
            .iter()
            .any(|x| lh_intent::check_paths_equal(x, &p))
        {
            normalized_files.push(p);
        }
    }

    let mut settled_files_sum = 0u64;
    let mut settled_loc_sum = 0u64;
    for b in &old_scope.batches {
        if b.status == "settled" {
            let (f, l) = settled_evidence_totals(b);
            settled_files_sum = settled_files_sum.saturating_add(f);
            settled_loc_sum = settled_loc_sum.saturating_add(l);
        }
    }

    let found = old_scope
        .batches
        .iter()
        .position(|b| b.batch_id == batch_id);
    let batch_snapshot = match found {
        Some(idx) => {
            let b = &old_scope.batches[idx];
            EvidenceBatchSnapshot {
                current_task_id: old_scope.task_id.clone(),
                batch_id: batch_id.clone(),
                batch_exists: true,
                batch_open: b.status == "open",
                batch_paths: b.paths.clone(),
                estimated_loc: b.estimated_loc,
                purpose: normalize_batch_purpose(&b.purpose).unwrap_or(BatchPurpose::TaskProduct),
                settled_actual_files: settled_files_sum,
                settled_actual_loc: settled_loc_sum,
                limits: effective_scope_limits(&old_scope),
            }
        }
        None => EvidenceBatchSnapshot {
            current_task_id: old_scope.task_id.clone(),
            batch_id: batch_id.clone(),
            batch_exists: false,
            batch_open: false,
            batch_paths: Vec::new(),
            estimated_loc: 0,
            purpose: BatchPurpose::TaskProduct,
            settled_actual_files: settled_files_sum,
            settled_actual_loc: settled_loc_sum,
            limits: effective_scope_limits(&old_scope),
        },
    };
    let quote_nonblank = user_quote
        .as_deref()
        .map(|q| !q.trim().is_empty())
        .unwrap_or(false);
    let quote_verified = quote_nonblank
        && verify_authorization_quote(
            paths,
            &state,
            &session_id,
            user_quote.as_deref().unwrap_or(""),
        )
        .is_ok();
    let input = EvidenceInput {
        task_id: task_id.clone(),
        batch_id: batch_id.clone(),
        files_changed: normalized_files.clone(),
        loc_changed,
        tests: tests
            .iter()
            .map(|(p, r, c)| EvidenceTestInput {
                path: p.clone(),
                result: r.clone(),
                command: c.clone(),
            })
            .collect(),
        user_waived_test,
        user_quote: user_quote.clone(),
        loc_factor: 2,
        quote_verified,
    };
    let outcome = check_scope_evidence(&batch_snapshot, &input);
    let snapshot_value = snapshot_scope_value(&sess);
    let now = now_ms();

    if !outcome.ok {
        if outcome.task_total_exceeded && !outcome.over_budget_confirmed {
            let reason = outcome.rejected_reason.clone().unwrap_or_default();
            let mut scope = old_scope;
            if let Some(existing) = scope.violations.iter_mut().find(|v| {
                v.kind == "task_total_exceeded"
                    && !v.resolved
                    && v.batch_id.as_deref() == Some(batch_id.as_str())
            }) {
                existing.detail = reason.clone();
                existing.at = now;
            } else {
                scope.push_violation(Violation {
                    kind: "task_total_exceeded".to_string(),
                    detail: reason.clone(),
                    at: now,
                    batch_id: Some(batch_id.clone()),
                    resolved: false,
                });
            }
            scope.push_ledger(json!({
                "kind": "task_total_exceeded_rejected",
                "batch_id": batch_id,
                "task_id": task_id,
                "detail": reason,
                "at": now,
            }));
            scope.reconcile_violations();
            scope.updated_at = now;
            let batch_viols: Vec<Value> = scope
                .violations
                .iter()
                .filter(|v| v.batch_id.as_deref() == Some(batch_id.as_str()))
                .map(Violation::to_value)
                .collect();
            match write_scope_with_optimistic_check(paths, &session_id, &snapshot_value, &scope)? {
                Ok(()) => {
                    return Ok(evidence_response(
                        false,
                        batch_viols,
                        outcome.requires_c_level,
                        outcome.rejected_reason,
                    ));
                }
                Err(_) => {
                    return Ok(evidence_response(
                        false,
                        vec![],
                        false,
                        Some("并发冲突：状态已变化，请重试".to_string()),
                    ));
                }
            }
        }
        return Ok(evidence_response(
            false,
            vec![],
            outcome.requires_c_level,
            outcome.rejected_reason,
        ));
    }

    let mut scope = old_scope;
    let Some(batch_idx) = scope.batches.iter().position(|b| b.batch_id == batch_id) else {
        return Ok(evidence_response(
            false,
            vec![],
            false,
            Some(format!("batch_id 不存在：{batch_id}")),
        ));
    };
    let tests_json: Vec<Value> = tests
        .iter()
        .map(|(p, r, c)| json!({"path": p, "result": r, "command": c}))
        .collect();
    {
        let batch = &mut scope.batches[batch_idx];
        batch.status = "settled".to_string();
        let mut ev_val = json!({
            "files_changed": normalized_files,
            "loc_changed": loc_changed,
            "tests": tests_json,
            "user_waived_test": user_waived_test,
            "user_quote": user_quote,
            "recorded_at": now,
        });
        if outcome.over_budget_confirmed
            && let Some(obj) = ev_val.as_object_mut()
        {
            obj.insert("over_budget_confirmed".into(), Value::Bool(true));
        }
        batch.evidence = Some(ev_val);
    }
    if scope.open_batch_id.as_deref() == Some(batch_id.as_str()) {
        scope.open_batch_id = scope
            .batches
            .iter()
            .filter(|b| b.status == "open")
            .max_by_key(|b| b.batch_index)
            .map(|b| b.batch_id.clone());
    }
    recompute_scope_budget(&mut scope);
    if outcome.loc_deviation {
        scope.push_violation(Violation {
            kind: "loc_deviation".to_string(),
            detail: outcome.loc_deviation_detail.clone().unwrap_or_default(),
            at: now,
            batch_id: Some(batch_id.clone()),
            resolved: true,
        });
    }
    if outcome.over_budget_confirmed {
        scope.push_ledger(json!({
            "kind": "over_budget_confirmed_c_level",
            "batch_id": batch_id,
            "task_id": task_id,
            "user_quote": user_quote,
            "at": now,
        }));
    }
    scope.reconcile_violations();
    scope.updated_at = now;
    scope.push_ledger(json!({
        "kind": "evidence",
        "batch_id": batch_id,
        "task_id": task_id,
        "files_changed": normalized_files,
        "loc_changed": loc_changed,
        "user_waived_test": user_waived_test,
        "loc_deviation": outcome.loc_deviation,
        "over_budget_confirmed": outcome.over_budget_confirmed,
        "at": now,
    }));

    let batch_violations: Vec<Value> = scope
        .violations
        .iter()
        .filter(|v| v.batch_id.as_deref() == Some(batch_id.as_str()))
        .map(Violation::to_value)
        .collect();

    match write_scope_with_optimistic_check(paths, &session_id, &snapshot_value, &scope)? {
        Ok(()) => Ok(evidence_response(true, batch_violations, false, None)),
        Err(_) => Ok(evidence_response(
            false,
            vec![],
            false,
            Some("并发冲突：状态已变化，请重试".to_string()),
        )),
    }
}
