//! Write-scope rule checks: limits tightening, task boundary, extend boundary, batch budget
//! arithmetic, evidence settlement, budget rollups and violation resolution (pure logic).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::paths::{
    check_path_in_scope, count_concrete_declared_files, normalize_parent_domain, path_prefix_within,
};

pub const OUT_OF_SCOPE_DETAIL_PREFIX: &str = "写集越界路径：";
pub const UNBATCHED_DETAIL_PREFIX: &str = "未调用 begin_write_batch 的写集内写入：";

pub fn check_is_stop_blocking_violation_kind(kind: &str) -> bool {
    matches!(
        kind,
        "out_of_scope" | "unbatched_write" | "task_total_exceeded"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScopeLimits {
    pub max_files: u64,
    pub max_loc: u64,
    pub task_total_files: u64,
    pub task_total_loc: u64,
    pub max_scope_extensions: u64,
}

impl Default for ScopeLimits {
    fn default() -> Self {
        Self {
            max_files: 12,
            max_loc: 400,
            task_total_files: 40,
            task_total_loc: 1200,
            max_scope_extensions: 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BatchPurpose {
    #[default]
    TaskProduct,
    Refactor,
    Cleanup,
    Bugfix,
}

impl fmt::Display for BatchPurpose {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            BatchPurpose::TaskProduct => "task_product",
            BatchPurpose::Refactor => "refactor",
            BatchPurpose::Cleanup => "cleanup",
            BatchPurpose::Bugfix => "bugfix",
        };
        write!(f, "{s}")
    }
}

pub fn normalize_batch_purpose(raw: &str) -> Option<BatchPurpose> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "task_product" => Some(BatchPurpose::TaskProduct),
        "refactor" => Some(BatchPurpose::Refactor),
        "cleanup" => Some(BatchPurpose::Cleanup),
        "bugfix" => Some(BatchPurpose::Bugfix),
        _ => None,
    }
}

pub fn check_batch_purpose_enabled(
    purpose: BatchPurpose,
    cleanup: bool,
    refactor: bool,
    bugfix: bool,
) -> bool {
    match purpose {
        BatchPurpose::TaskProduct => true,
        BatchPurpose::Cleanup => cleanup,
        BatchPurpose::Refactor => refactor,
        BatchPurpose::Bugfix => bugfix,
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LimitsPatch {
    pub max_files: Option<u64>,
    pub max_loc: Option<u64>,
    pub task_total_files: Option<u64>,
    pub task_total_loc: Option<u64>,
    pub max_scope_extensions: Option<u64>,
}

/// Checks that every provided limit is `<= config` and `<= current effective`; returns the
/// merged effective limits. Any relaxation rejects the whole call with the fixed token.
pub fn check_limits_tighten(
    config: &ScopeLimits,
    current: &ScopeLimits,
    patch: &LimitsPatch,
) -> Result<ScopeLimits, String> {
    let fields: [(&str, Option<u64>, u64, u64); 5] = [
        (
            "max_files",
            patch.max_files,
            config.max_files,
            current.max_files,
        ),
        ("max_loc", patch.max_loc, config.max_loc, current.max_loc),
        (
            "task_total_files",
            patch.task_total_files,
            config.task_total_files,
            current.task_total_files,
        ),
        (
            "task_total_loc",
            patch.task_total_loc,
            config.task_total_loc,
            current.task_total_loc,
        ),
        (
            "max_scope_extensions",
            patch.max_scope_extensions,
            config.max_scope_extensions,
            current.max_scope_extensions,
        ),
    ];
    let mut relaxations: Vec<String> = Vec::new();
    for (name, requested, config_value, current_value) in fields {
        if let Some(value) = requested {
            if value > config_value {
                relaxations.push(format!("{name} 入参值 {value} > 配置值 {config_value}"));
            } else if value > current_value {
                relaxations.push(format!(
                    "{name} 入参值 {value} > 当前 effective_limits {current_value}"
                ));
            }
        }
    }
    if !relaxations.is_empty() {
        return Err(format!(
            "limits 只能收紧，不得放宽：{}",
            relaxations.join("；")
        ));
    }
    Ok(ScopeLimits {
        max_files: patch.max_files.unwrap_or(current.max_files),
        max_loc: patch.max_loc.unwrap_or(current.max_loc),
        task_total_files: patch.task_total_files.unwrap_or(current.task_total_files),
        task_total_loc: patch.task_total_loc.unwrap_or(current.task_total_loc),
        max_scope_extensions: patch
            .max_scope_extensions
            .unwrap_or(current.max_scope_extensions),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskBoundaryAction {
    IssueFirstTask,
    ReuseCurrent,
    OpenNewTask,
}

/// Rules 3/4: task_id issuance/reuse and the explicit new-task boundary.
pub fn check_task_boundary(
    first: bool,
    current_task_id: Option<&str>,
    provided_task_id: Option<&str>,
    new_task_approved: bool,
    user_quote: Option<&str>,
) -> Result<TaskBoundaryAction, String> {
    let provided = provided_task_id.filter(|t| !t.trim().is_empty());
    if first {
        if provided.is_some() {
            return Err("首次声明不得传入 task_id：task_id 由插件签发，调用方不得自给".to_string());
        }
        return Ok(TaskBoundaryAction::IssueFirstTask);
    }
    let quote_nonempty = user_quote.map(|q| !q.trim().is_empty()).unwrap_or(false);
    let requesting_new = new_task_approved || quote_nonempty;
    if requesting_new && !(new_task_approved && quote_nonempty) {
        return Err(
            "开新任务必须同时满足 new_task_approved_by_user=true 与 user_quote 为非空字符串（缺任一项即拒绝）"
                .to_string(),
        );
    }
    if new_task_approved && quote_nonempty {
        return Ok(TaskBoundaryAction::OpenNewTask);
    }
    if let Some(value) = provided {
        let current = current_task_id.unwrap_or("");
        if value != current {
            return Err(
                "task_id 与插件当前签发值不符；如要开新任务需 new_task_approved_by_user=true 且 user_quote 非空"
                    .to_string(),
            );
        }
    }
    Ok(TaskBoundaryAction::ReuseCurrent)
}

/// Normalizes and validates a declaration path list (rule 1 + rule 11).
pub fn check_write_scope_declare(
    raw_paths: &[String],
    base_cwd: &str,
    project_root: &str,
) -> Result<Vec<String>, String> {
    crate::paths::check_declare_paths(raw_paths, base_cwd, project_root)
}

/// Rules 7/8: appended paths must stay inside the parent domain of every existing declaration
/// (at least one) and must not be wider than any existing declaration.
pub fn check_write_scope_extend(existing: &[String], append: &[String]) -> Result<(), String> {
    for candidate in append {
        let mut within = false;
        for declaration in existing {
            let domain = normalize_parent_domain(declaration);
            if path_prefix_within(&domain, candidate) {
                within = true;
                break;
            }
        }
        if !within {
            return Err(format!(
                "追加路径越出已有声明边界：{candidate} 不在任何已有声明的父域内（C 级，需询问用户）"
            ));
        }
    }
    for candidate in append {
        for declaration in existing {
            if !crate::paths::check_paths_equal(declaration, candidate)
                && path_prefix_within(candidate, declaration)
            {
                return Err(format!(
                    "追加路径越出已有声明边界且宽于已有声明：{candidate} 是已有声明 {declaration} 的祖先（C 级，需询问用户）"
                ));
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct WriteDeclareOutcome {
    pub normalized_paths: Vec<String>,
}

/// Rule 5: extend_of must point at an issued scope id.
pub fn check_extend_reference(extend_of: &str, scope_ids: &[String]) -> Result<(), String> {
    if !scope_ids.iter().any(|id| id == extend_of) {
        return Err(format!("extend_of 指向的 scope_id 不存在：{extend_of}"));
    }
    Ok(())
}

/// Rule 6: extend requires a non-empty reason.
pub fn check_extend_reason(reason: Option<&str>) -> Result<(), String> {
    let ok = reason.map(|r| !r.trim().is_empty()).unwrap_or(false);
    if !ok {
        return Err("extend_of 追加必须提供非空 reason（declare_write_scope）".to_string());
    }
    Ok(())
}

/// Rule 9: extension count check before accepting another extend.
pub fn check_extend_count(extensions_used: u64, max_extensions: u64) -> Result<(), String> {
    if extensions_used >= max_extensions {
        return Err(format!(
            "扩展次数已达上限（max_scope_extensions={max_extensions}，已用 {extensions_used}；C 级，需询问用户）"
        ));
    }
    Ok(())
}

/// Rule 10: the declared concrete-file union after this call must not exceed task_total_files.
pub fn check_declared_entries(
    existing_scope_paths: &[Vec<String>],
    new_scope_paths: &[String],
    task_total_files: u64,
) -> Result<u64, String> {
    let mut lists: Vec<&[String]> = existing_scope_paths.iter().map(|v| v.as_slice()).collect();
    lists.push(new_scope_paths);
    let count = count_concrete_declared_files(&lists) as u64;
    if count > task_total_files {
        return Err(format!(
            "累计声明文件条目数 {count} 超过上限 task_total_files={task_total_files}（拆批不解除总量）"
        ));
    }
    Ok(count)
}

#[derive(Debug, Clone)]
pub struct BatchInput {
    pub task_id: String,
    pub scope_id: String,
    pub batch_index: u64,
    pub estimated_files: u64,
    pub estimated_loc: u64,
    pub paths: Vec<String>,
    /// Raw paths that failed relative-path normalization (treated as out of scope).
    pub invalid_paths: Vec<String>,
    pub purpose: BatchPurpose,
    pub purpose_autonomy_enabled: bool,
    pub has_delete_quote: bool,
    pub delete_quote_verified: bool,
}

#[derive(Debug, Clone)]
pub struct BatchStateSnapshot {
    pub current_task_id: Option<String>,
    pub scope_ids: Vec<String>,
    pub scopes: BTreeMap<String, Vec<String>>,
    pub next_batch_index: u64,
    pub limits: ScopeLimits,
    pub used_task_total_files: u64,
    pub used_task_total_loc: u64,
    pub extensions_used: u64,
    pub has_unresolved_task_total_exceeded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReduceTo {
    pub estimated_files: u64,
    pub estimated_loc: u64,
}

#[derive(Debug, Clone)]
pub struct BatchCheckOutcome {
    pub ok: bool,
    pub rejected_reason: Option<String>,
    pub must_reduce_to: Option<ReduceTo>,
}

fn batch_reject(reason: String, must_reduce_to: Option<ReduceTo>) -> BatchCheckOutcome {
    BatchCheckOutcome {
        ok: false,
        rejected_reason: Some(reason),
        must_reduce_to,
    }
}

/// The ordered `begin_write_batch` checks: rules 1-8 budget/shape checks followed by rule 9
/// (9a purpose autonomy switch, 9b delete quote verification, 9c unresolved task_total_exceeded).
/// `snapshot.limits.task_total_*` 由调用方传 `effective_scope_limits`（base effective limits plus
/// settled C-level `over_budget_confirmed` actual totals），`used_task_total_*` 传 `budget_used`
/// （settled 实际＋open 估计）。规则 6 `must_reduce_to`：设
/// `before_files = used_task_total_files`、`before_loc = used_task_total_loc`，
/// `rem_files = task_total_files.saturating_sub(before_files)`、
/// `rem_loc = task_total_loc.saturating_sub(before_loc)`。可原样照填的唯一条件为
/// `verbatim_fillable`（`rem_files >= 1 && before_loc <= task_total_loc && max_files >= 1`）：
/// 此时返回 `Some({min(rem_files,max_files), min(rem_loc,max_loc)})`，且
/// `estimated_files = min(rem_files,max_files) >= 1` 与 `before_loc + estimated_loc <= task_total_loc`
/// 均成立；两值原样照填且 `paths` 取前 `<= estimated_files` 个且非空（`1..=estimated_files` 个）
/// 文件即满足规则 5/6/8（前提规则 1–4/7/9 其它条件满足、9c 未结清超支先按 9c 结清），含
/// `before_loc == task_total_loc` 且 `max_loc=0` 时 `estimated_loc=0` 正确可填。非该条件的三类状态
/// （`rem_files == 0` 文件耗尽、`before_loc > task_total_loc` LOC 已透支、`max_files == 0`
/// 每批文件上限为 0 致非空批均超规则 5）返回的 `Some` 仅作状态摘要标记、不可直接照填
/// （`estimated_files=0` 与截断后的 `estimated_loc` 仅为状态摘要参考值）；此时跳过
/// `大于最大可放行 estimated_files` 与 `拆批` 提示，`rejected_reason` 给出 `record_scope_evidence`
/// （open 批结清/C 级真 `user_quote` 确认）与 `declare_write_scope`
/// （`new_task_approved_by_user=true`＋真 `user_quote` 开新任务重置任务预算并恢复 limits 基准）
/// 真实出路并声明 `begin_write_batch` 无 `user_quote` 入参。规则 5 拒绝时 `must_reduce_to` 仍为 `None`（不变）。
/// 9c rejects an unresolved `task_total_exceeded`; it clears via
/// `normalize_violation_resolutions` once that violation's `batch_id` reaches `settled`
/// (corrected re-settle or verified `user_quote` confirmation).
///
/// State transition table (same single-source contract as `normalize_violation_resolutions`):
/// | kind | 创建场景与初始 `resolved` | 收敛到 `resolved:true`（唯一入口 `normalize_violation_resolutions` 单向不回翻） | 置 `downgraded_advisory=true`？ | Stop `exit 2`（仅 `strict_enforcement_active` 时拦一次/回合） | `begin` 9c 拒 |
/// |---|---|---|---|---|---|
/// | `deny_action:*` | Pre 硬禁命中未执行 → `true`（detail 标已拦截未执行） | 恒 `true` | 否 | 否 | 否 |
/// | `out_of_scope` | strict Pre 拦截未执行 → `true`；advisory Pre 或 Post 实际越界写 → `false`（未解决同 path 合并） | 路径进入当前 `scope.paths`（declare/extend），或后续已结清批 `files_changed` 覆盖且 `recorded_at >= v.at` | 仅创建 `resolved:false` 时 | 是（仅未解决项） | 否（strict Pre 自身按 scope 拦） |
/// | `unbatched_write` | strict Pre 拦截未执行 → `true`；advisory Pre 或 Post 实际未批写（无 open 批归属）→ `false`（未解决同 path 合并） | 存在已结清批 `f.path==p && f.begin_at >= v.at`（后续开批且 `paths`/`files_changed` 覆盖） | 仅创建 `resolved:false` 时 | 是（仅未解决项） | 否（Pre 按 open 批归属拦） |
/// | `task_total_exceeded` | settle 实际累计超有效上限且未 quote 确认被拒 settle、或 Post 归属批预计超有效上限 → `false`（带 `batch_id`） | 该 `batch_id` 对应批已成功 `settled`（改报合规值 settle 或真 quote 确认 settle）→ `true` | 是（仅创建 `resolved:false` 时） | 是（仅未解决项） | 是（`has_unresolved_task_total_exceeded`） |
/// | `estimate_exceeded` | Post 归属批 `actual_paths.len() > estimated_files` → `false`（按 `batch_id` 更新 detail 不重复堆叠） | 保留 `item.resolved`（如实保留估计偏差记录，不由 settle 自动洗成 true） | 否 | 否（不进 Stop kind） | 否 |
/// | `loc_deviation` | settle 成功且 `loc` 超 `2×` 估计偏差 → 直接 `true`（detail 与返回 `violations` 原样列出，ledger 照写） | 恒 `true`（确认结算信息项） | 否 | 否 | 否 |
pub fn check_begin_write_batch(
    input: &BatchInput,
    snapshot: &BatchStateSnapshot,
) -> BatchCheckOutcome {
    // 1. task_id must equal the plugin-issued current task id.
    let task_ok = snapshot.current_task_id.as_deref() == Some(input.task_id.as_str())
        && !input.task_id.is_empty();
    if !task_ok {
        return batch_reject(
            format!(
                "task_id 不符：必须等于插件当前签发且在用的 task_id（收到 {}）",
                input.task_id
            ),
            None,
        );
    }
    // 2. scope_id must be issued for the current task.
    let scope_issued = snapshot.scope_ids.iter().any(|id| id == &input.scope_id);
    let Some(scope_paths) = snapshot.scopes.get(&input.scope_id) else {
        return batch_reject(format!("scope_id 不存在：{}", input.scope_id), None);
    };
    if !scope_issued {
        return batch_reject(format!("scope_id 不存在：{}", input.scope_id), None);
    }
    // 3. every path must be a concrete file inside the scope snapshot prefix.
    let mut dir_items: Vec<String> = Vec::new();
    let mut out_of_scope: Vec<String> = input.invalid_paths.clone();
    for path in &input.paths {
        if path.is_empty() || path.ends_with('/') {
            dir_items.push(path.clone());
            continue;
        }
        if !check_path_in_scope(scope_paths, path) {
            out_of_scope.push(path.clone());
        }
    }
    if !dir_items.is_empty() {
        return batch_reject(
            format!(
                "paths[] 必须给到具体文件（不得是目录声明）；越界项：[{}]",
                dir_items.join(", ")
            ),
            None,
        );
    }
    if !out_of_scope.is_empty() {
        return batch_reject(format!("paths[] 越界：{}", out_of_scope.join(", ")), None);
    }
    // 4. batch_index must equal the next expected index (1-based, monotonic).
    if input.batch_index != snapshot.next_batch_index {
        return batch_reject(
            format!(
                "batch_index 不符：期望 {}（实际 {}）",
                snapshot.next_batch_index, input.batch_index
            ),
            None,
        );
    }
    // 5. per-batch limits.
    let mut per_batch: Vec<String> = Vec::new();
    if input.estimated_files > snapshot.limits.max_files {
        per_batch.push(format!(
            "estimated_files={} 超过每批上限 max_files={}",
            input.estimated_files, snapshot.limits.max_files
        ));
    }
    if input.estimated_loc > snapshot.limits.max_loc {
        per_batch.push(format!(
            "estimated_loc={} 超过每批上限 max_loc={}",
            input.estimated_loc, snapshot.limits.max_loc
        ));
    }
    if !per_batch.is_empty() {
        return batch_reject(per_batch.join("；"), None);
    }
    // 6. task cumulative hard gate.
    let before_files = snapshot.used_task_total_files;
    let before_loc = snapshot.used_task_total_loc;
    let sum_files = before_files.saturating_add(input.estimated_files);
    let sum_loc = before_loc.saturating_add(input.estimated_loc);
    let files_over = sum_files > snapshot.limits.task_total_files;
    let loc_over = sum_loc > snapshot.limits.task_total_loc;
    if files_over || loc_over {
        let mut reasons: Vec<String> = Vec::new();
        if files_over {
            reasons.push(format!(
                "本批预计使任务累计文件数 {sum_files} 超过上限 {}（已用 {before_files} + 本批 {}）",
                snapshot.limits.task_total_files, input.estimated_files
            ));
        }
        if loc_over {
            reasons.push(format!(
                "本批预计使任务累计改动行数 {sum_loc} 超过上限 {}（已用 {before_loc} + 本批 {}）",
                snapshot.limits.task_total_loc, input.estimated_loc
            ));
        }
        let rem_files = snapshot
            .limits
            .task_total_files
            .saturating_sub(before_files);
        let rem_loc = snapshot.limits.task_total_loc.saturating_sub(before_loc);
        let reduce = ReduceTo {
            estimated_files: rem_files.min(snapshot.limits.max_files),
            estimated_loc: rem_loc.min(snapshot.limits.max_loc),
        };
        let verbatim_fillable = rem_files >= 1
            && before_loc <= snapshot.limits.task_total_loc
            && snapshot.limits.max_files >= 1;
        if verbatim_fillable {
            if input.paths.len() as u64 > reduce.estimated_files {
                reasons.push(format!(
                    "本批 paths[] 条目数 {} 大于最大可放行 estimated_files {}，须拆批并同时减少 paths[] 与 estimated_files",
                    input.paths.len(),
                    reduce.estimated_files
                ));
            }
        } else {
            let mut summary = String::new();
            if rem_files == 0 {
                summary.push_str(
                    "任务累计文件剩余额度已耗尽（must_reduce_to.estimated_files=0 为额度耗尽标记）；",
                );
            }
            if before_loc > snapshot.limits.task_total_loc {
                summary.push_str(
                    "当前任务已用累计行数（含 open 批估计占用）超过有效 task_total_loc（LOC 已透支，即使 estimated_loc=0 仍超上限）；",
                );
            }
            if snapshot.limits.max_files == 0 {
                summary.push_str(
                    "每批有效 max_files 上限为 0（任何非空批 estimated_files >= 1 均超每批上限）；",
                );
            }
            summary.push_str("上述 must_reduce_to 字段仅为状态摘要不可直接照填开非空批");
            reasons.push(summary);
            reasons.push(
                "真实可达出路（按受阻原因选择；begin_write_batch 无 user_quote 入参，切勿向 begin 传 user_quote）：① 若占用含 open 批估计且当前每批与任务上限仍允许非空批：先用 record_scope_evidence 结清/缩减 open 批实际 loc_changed 降低估计占用，或在 record_scope_evidence 附真 user_quote 做 C 级超支确认 settle；② 若已无 open 批可降、每批 max_files 有效上限已被收紧至 0 致任何非空批均超每批上限、或纯已结算实际行数已超有效上限（含 limits 收紧低于已结算值）：当前任务内 begin 无法自行解除，须经用户明确批准后调用 declare_write_scope（new_task_approved_by_user=true 并附真 user_quote 开新任务重置任务预算并恢复 limits 基准）"
                    .to_string(),
            );
        }
        return batch_reject(reasons.join("；"), Some(reduce));
    }
    // 7. extension count check (extend already incremented; begin never increments).
    if snapshot.extensions_used > snapshot.limits.max_scope_extensions {
        return batch_reject(
            format!(
                "扩展次数 {} 超过上限 max_scope_extensions={}（异常状态）",
                snapshot.extensions_used, snapshot.limits.max_scope_extensions
            ),
            None,
        );
    }
    // 8. estimated_files must be at least the original paths[] length.
    let path_count = input.paths.len() as u64;
    if input.estimated_files < path_count {
        return batch_reject(
            format!(
                "estimated_files={} 低于本批 paths[] 条目数 {}：本批至少改动 {} 个文件；请把 estimated_files 提高到 >= {}",
                input.estimated_files, path_count, path_count, path_count
            ),
            None,
        );
    }
    // 9a. category autonomy switch must be enabled for non-task_product purposes.
    if !input.purpose_autonomy_enabled {
        return batch_reject(
            "该类别自动授权已被配置关闭（对应 autonomy 开关为 false），需用户确认后再改"
                .to_string(),
            None,
        );
    }
    // 9b. delete_confirmation_quote, when provided, must pass user-quote verification.
    if input.has_delete_quote && !input.delete_quote_verified {
        return batch_reject(
            "delete_confirmation_quote 未通过用户原话核验（原话未在用户真实消息中找到）"
                .to_string(),
            None,
        );
    }
    // 9c. an unresolved task_total_exceeded violation blocks opening further batches.
    if snapshot.has_unresolved_task_total_exceeded {
        return batch_reject(
            "存在未结清的 task_total_exceeded 超支违规：请先结清当前批次并用正确实际值结算或附用户确认原话，不得继续开新批"
                .to_string(),
            None,
        );
    }
    BatchCheckOutcome {
        ok: true,
        rejected_reason: None,
        must_reduce_to: None,
    }
}

#[derive(Debug, Clone)]
pub struct EvidenceTestInput {
    pub path: String,
    pub result: String,
    pub command: String,
}

#[derive(Debug, Clone)]
pub struct EvidenceInput {
    pub task_id: String,
    pub batch_id: String,
    pub files_changed: Vec<String>,
    pub loc_changed: u64,
    pub tests: Vec<EvidenceTestInput>,
    pub user_waived_test: bool,
    pub user_quote: Option<String>,
    pub loc_factor: u64,
    pub quote_verified: bool,
}

#[derive(Debug, Clone)]
pub struct EvidenceBatchSnapshot {
    pub current_task_id: Option<String>,
    pub batch_id: String,
    pub batch_exists: bool,
    pub batch_open: bool,
    pub batch_paths: Vec<String>,
    pub estimated_loc: u64,
    pub purpose: BatchPurpose,
    pub settled_actual_files: u64,
    pub settled_actual_loc: u64,
    pub limits: ScopeLimits,
}

#[derive(Debug, Clone)]
pub struct EvidenceOutcome {
    pub ok: bool,
    pub requires_c_level: bool,
    pub rejected_reason: Option<String>,
    pub loc_deviation: bool,
    pub loc_deviation_detail: Option<String>,
    pub waived_accepted: bool,
    pub task_total_exceeded: bool,
    pub over_budget_confirmed: bool,
}

fn evidence_reject(
    requires_c_level: bool,
    reason: String,
    loc_deviation: bool,
    detail: Option<String>,
    task_total_exceeded: bool,
    over_budget_confirmed: bool,
) -> EvidenceOutcome {
    EvidenceOutcome {
        ok: false,
        requires_c_level,
        rejected_reason: Some(reason),
        loc_deviation,
        loc_deviation_detail: detail,
        waived_accepted: false,
        task_total_exceeded,
        over_budget_confirmed,
    }
}

/// Ordered `record_scope_evidence` checks:
/// 1 batch/task/open state; 2 files_changed subset of batch paths; then actual cumulative budget
/// projection (`settled actual + current actual` vs `batch.limits.task_total_*` = effective limits
/// including settled C-level confirmed extra totals; verified `user_quote` confirmation required
/// to exceed); then test pass / user_waived_test gate (waiver only for task_product with verified
/// user_quote). `loc_deviation` is computed and reported but never rejects by itself: settle records
/// it as `resolved:true` information item in state and returned `violations` and ledger.
///
/// State transition table (same single-source contract as `normalize_violation_resolutions`):
/// | kind | 创建场景与初始 `resolved` | 收敛到 `resolved:true`（唯一入口 `normalize_violation_resolutions` 单向不回翻） | 置 `downgraded_advisory=true`？ | Stop `exit 2`（仅 `strict_enforcement_active` 时拦一次/回合） | `begin` 9c 拒 |
/// |---|---|---|---|---|---|
/// | `deny_action:*` | Pre 硬禁命中未执行 → `true`（detail 标已拦截未执行） | 恒 `true` | 否 | 否 | 否 |
/// | `out_of_scope` | strict Pre 拦截未执行 → `true`；advisory Pre 或 Post 实际越界写 → `false`（未解决同 path 合并） | 路径进入当前 `scope.paths`（declare/extend），或后续已结清批 `files_changed` 覆盖且 `recorded_at >= v.at` | 仅创建 `resolved:false` 时 | 是（仅未解决项） | 否（strict Pre 自身按 scope 拦） |
/// | `unbatched_write` | strict Pre 拦截未执行 → `true`；advisory Pre 或 Post 实际未批写（无 open 批归属）→ `false`（未解决同 path 合并） | 存在已结清批 `f.path==p && f.begin_at >= v.at`（后续开批且 `paths`/`files_changed` 覆盖） | 仅创建 `resolved:false` 时 | 是（仅未解决项） | 否（Pre 按 open 批归属拦） |
/// | `task_total_exceeded` | settle 实际累计超有效上限且未 quote 确认被拒 settle、或 Post 归属批预计超有效上限 → `false`（带 `batch_id`） | 该 `batch_id` 对应批已成功 `settled`（改报合规值 settle 或真 quote 确认 settle）→ `true` | 是（仅创建 `resolved:false` 时） | 是（仅未解决项） | 是（`has_unresolved_task_total_exceeded`） |
/// | `estimate_exceeded` | Post 归属批 `actual_paths.len() > estimated_files` → `false`（按 `batch_id` 更新 detail 不重复堆叠） | 保留 `item.resolved`（如实保留估计偏差记录，不由 settle 自动洗成 true） | 否 | 否（不进 Stop kind） | 否 |
/// | `loc_deviation` | settle 成功且 `loc` 超 `2×` 估计偏差 → 直接 `true`（detail 与返回 `violations` 原样列出，ledger 照写） | 恒 `true`（确认结算信息项） | 否 | 否 | 否 |
pub fn check_scope_evidence(
    batch: &EvidenceBatchSnapshot,
    input: &EvidenceInput,
) -> EvidenceOutcome {
    // 1. batch must exist in the current task and still be open; task_id must match.
    let task_ok = batch.current_task_id.as_deref() == Some(input.task_id.as_str());
    if !batch.batch_exists {
        return evidence_reject(
            false,
            format!("batch_id 不存在：{}", input.batch_id),
            false,
            None,
            false,
            false,
        );
    }
    if !task_ok {
        return evidence_reject(
            false,
            format!(
                "batch_id {} 不存在于当前 task（task_id 不符）",
                input.batch_id
            ),
            false,
            None,
            false,
            false,
        );
    }
    if !batch.batch_open {
        return evidence_reject(
            false,
            format!("batch_id {} 已结清，不能重复提交", input.batch_id),
            false,
            None,
            false,
            false,
        );
    }
    // 2. files_changed must be a subset of the batch paths.
    let mut exceeded: Vec<String> = Vec::new();
    for changed in &input.files_changed {
        if !batch
            .batch_paths
            .iter()
            .any(|p| crate::paths::check_paths_equal(p, changed))
        {
            exceeded.push(changed.clone());
        }
    }
    if !exceeded.is_empty() {
        return evidence_reject(
            false,
            format!("files_changed 超出该批 paths：{}", exceeded.join(", ")),
            false,
            None,
            false,
            false,
        );
    }
    // loc deviation over the threshold is reported (settle records it as resolved:true info item).
    let loc = input.loc_changed as u128;
    let est = batch.estimated_loc as u128;
    let factor = input.loc_factor.max(1) as u128;
    let too_big = loc > est.saturating_mul(factor);
    let too_small = est > 0 && loc.saturating_mul(factor) < est;
    let loc_deviation = too_big || too_small;
    let detail = if loc_deviation {
        Some(format!(
            "loc_changed={} 与 estimated_loc={} 偏差超过 {}× 阈值",
            input.loc_changed, batch.estimated_loc, factor
        ))
    } else {
        None
    };

    // Projected task cumulative totals using actual values of this batch and other settled batches.
    let changed_set: BTreeSet<&str> = input.files_changed.iter().map(String::as_str).collect();
    let proj_files = batch
        .settled_actual_files
        .saturating_add(changed_set.len() as u64);
    let proj_loc = batch.settled_actual_loc.saturating_add(input.loc_changed);
    let over_total =
        proj_files > batch.limits.task_total_files || proj_loc > batch.limits.task_total_loc;
    let quote_nonblank = input
        .user_quote
        .as_deref()
        .map(|q| !q.trim().is_empty())
        .unwrap_or(false);
    let budget_confirmed = over_total && quote_nonblank && input.quote_verified;
    let task_total_exceeded = over_total;
    if over_total && !budget_confirmed {
        return evidence_reject(
            true,
            format!(
                "实际累计超过任务上限（累计文件 {proj_files}/task_total_files={}，累计行数 {proj_loc}/task_total_loc={}）：需用户确认原话 user_quote 通过核验或缩减后重报（降 C 级询问）",
                batch.limits.task_total_files, batch.limits.task_total_loc
            ),
            loc_deviation,
            detail,
            true,
            false,
        );
    }

    // Test gate: waiver requires task_product purpose and verified non-blank user_quote.
    if input.user_waived_test {
        if batch.purpose != BatchPurpose::TaskProduct {
            return evidence_reject(
                true,
                format!(
                    "purpose={}：B 级重构/清理/修 bug 不接受测试豁免（user_waived_test 仅限 purpose=task_product，降 C 级询问）",
                    batch.purpose
                ),
                loc_deviation,
                detail,
                task_total_exceeded,
                budget_confirmed,
            );
        }
        if !quote_nonblank || !input.quote_verified {
            return evidence_reject(
                true,
                "user_waived_test=true 但 user_quote 为空或未通过原话核验（降 C 级询问）"
                    .to_string(),
                loc_deviation,
                detail,
                task_total_exceeded,
                budget_confirmed,
            );
        }
    } else {
        let has_pass = input
            .tests
            .iter()
            .any(|t| t.result.trim().eq_ignore_ascii_case("pass"));
        if !has_pass {
            return evidence_reject(
                true,
                "该批没有 result=pass 的测试且未获用户豁免（降 C 级询问）".to_string(),
                loc_deviation,
                detail,
                task_total_exceeded,
                budget_confirmed,
            );
        }
    }

    EvidenceOutcome {
        ok: true,
        requires_c_level: false,
        rejected_reason: None,
        loc_deviation,
        loc_deviation_detail: detail,
        waived_accepted: input.user_waived_test,
        task_total_exceeded,
        over_budget_confirmed: budget_confirmed,
    }
}

/// Rolls up `(is_settled, actual_or_est_files, actual_or_est_loc)` rows into
/// `(settled_files, settled_loc, task_total_files, task_total_loc)`: settled totals sum settled rows
/// only; task_total sums every row (settled actual plus open estimates).
pub fn count_budget_totals(rows: &[(bool, u64, u64)]) -> (u64, u64, u64, u64) {
    let mut settled_files = 0u64;
    let mut settled_loc = 0u64;
    let mut task_total_files = 0u64;
    let mut task_total_loc = 0u64;
    for (is_settled, files, loc) in rows {
        task_total_files = task_total_files.saturating_add(*files);
        task_total_loc = task_total_loc.saturating_add(*loc);
        if *is_settled {
            settled_files = settled_files.saturating_add(*files);
            settled_loc = settled_loc.saturating_add(*loc);
        }
    }
    (settled_files, settled_loc, task_total_files, task_total_loc)
}

#[derive(Debug, Clone)]
pub struct ViolationResolutionItem {
    pub kind: String,
    pub path: Option<String>,
    pub at: i64,
    pub resolved: bool,
    pub batch_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SettledFileRecord {
    pub path: String,
    pub recorded_at: i64,
    /// Batch open timestamp (`created_at`, falling back to settle `recorded_at` for legacy records).
    pub begin_at: i64,
}

/// Pure one-way violation resolution (`resolved` never flips true → false):
/// - already `resolved` → true; `deny_action:*` → true; `loc_deviation` → true (info item);
/// - `out_of_scope` → null device path, path in `scope_paths`, or a settled file record with `path == p && recorded_at >= at`;
/// - `unbatched_write` → a settled file record with `path == p && begin_at >= at` (a batch opened no
///   earlier than the violation whose declared `paths` and settled `files_changed` cover it; `begin_at`
///   comes from batch open `created_at` so a batch opened before the violation never washes it);
/// - `task_total_exceeded` → `item.batch_id` is `Some(bid)` and `bid` is in `settled_batch_ids` (any
///   batch reaching `settled` passed `check_scope_evidence`, either within the effective task limits
///   or with verified `user_quote` C-level confirmation; `None` keeps `item.resolved`);
/// - `estimate_exceeded` and other kinds keep `item.resolved`.
///
/// State transition contract (code / doc / tests / MCP descriptions single source):
/// | kind | 创建场景与初始 `resolved` | 收敛到 `resolved:true`（唯一入口 `normalize_violation_resolutions` 单向不回翻） | 置 `downgraded_advisory=true`？ | Stop `exit 2`（仅 `strict_enforcement_active` 时拦一次/回合） | `begin` 9c 拒 |
/// |---|---|---|---|---|---|
/// | `deny_action:*` | Pre 硬禁命中未执行 → `true`（detail 标已拦截未执行） | 恒 `true` | 否 | 否 | 否 |
/// | `out_of_scope` | strict Pre 拦截未执行 → `true`；advisory Pre 或 Post 实际越界写 → `false`（未解决同 path 合并） | 路径进入当前 `scope.paths`（declare/extend），或后续已结清批 `files_changed` 覆盖且 `recorded_at >= v.at` | 仅创建 `resolved:false` 时 | 是（仅未解决项） | 否（strict Pre 自身按 scope 拦） |
/// | `unbatched_write` | strict Pre 拦截未执行 → `true`；advisory Pre 或 Post 实际未批写（无 open 批归属）→ `false`（未解决同 path 合并） | 存在已结清批 `f.path==p && f.begin_at >= v.at`（后续开批且 `paths`/`files_changed` 覆盖） | 仅创建 `resolved:false` 时 | 是（仅未解决项） | 否（Pre 按 open 批归属拦） |
/// | `task_total_exceeded` | settle 实际累计超有效上限且未 quote 确认被拒 settle、或 Post 归属批预计超有效上限 → `false`（带 `batch_id`） | 该 `batch_id` 对应批已成功 `settled`（改报合规值 settle 或真 quote 确认 settle）→ `true` | 是（仅创建 `resolved:false` 时） | 是（仅未解决项） | 是（`has_unresolved_task_total_exceeded`） |
/// | `estimate_exceeded` | Post 归属批 `actual_paths.len() > estimated_files` → `false`（按 `batch_id` 更新 detail 不重复堆叠） | 保留 `item.resolved`（如实保留估计偏差记录，不由 settle 自动洗成 true） | 否 | 否（不进 Stop kind） | 否 |
/// | `loc_deviation` | settle 成功且 `loc` 超 `2×` 估计偏差 → 直接 `true`（detail 与返回 `violations` 原样列出，ledger 照写） | 恒 `true`（确认结算信息项） | 否 | 否 | 否 |
pub fn normalize_violation_resolutions(
    items: &[ViolationResolutionItem],
    scope_paths: &[String],
    settled_files: &[SettledFileRecord],
    settled_batch_ids: &[String],
) -> Vec<bool> {
    items
        .iter()
        .map(|item| {
            if item.resolved {
                return true;
            }
            if item.kind.starts_with("deny_action:") {
                return true;
            }
            match item.kind.as_str() {
                "loc_deviation" => true,
                "out_of_scope" => match item.path.as_deref() {
                    Some(p) if crate::command_parse::is_null_device_path(p) => true,
                    Some(p) => {
                        let p_trim = crate::paths::strip_trailing_seps_keep_root(p);
                        check_path_in_scope(scope_paths, p_trim)
                            || scope_paths
                                .iter()
                                .any(|d| crate::paths::check_paths_equal(d, p))
                            || settled_files.iter().any(|f| {
                                crate::paths::check_paths_equal(&f.path, p)
                                    && f.recorded_at >= item.at
                            })
                    }
                    None => item.resolved,
                },
                "unbatched_write" => match item.path.as_deref() {
                    Some(p) => settled_files.iter().any(|f| {
                        crate::paths::check_paths_equal(&f.path, p) && f.begin_at >= item.at
                    }),
                    None => item.resolved,
                },
                "task_total_exceeded" => match item.batch_id.as_deref() {
                    Some(bid) => settled_batch_ids.iter().any(|id| id == bid),
                    None => item.resolved,
                },
                _ => item.resolved,
            }
        })
        .collect()
}
