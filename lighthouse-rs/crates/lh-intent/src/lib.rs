//! L10 governance pure logic (zero IO, zero dependencies).
//!
//! 只做结构校验，不做自然语言判定；语义归模型，插件只校验枚举/引用/计数/环/路径前缀。
//! 本 crate 只接受结构化字段（枚举名、id、路径、数值），不读取用户消息正文，也不对任何
//! 自然语言做关键词、打分、匹配或分类。

pub mod blacklist;
pub mod command_parse;
pub mod enums;
pub mod induction;
pub mod intent;
pub mod paths;
pub mod scope;

pub use blacklist::{
    DENY_ACTION_NAMES, check_deny_action, check_is_temp_delete_path, check_is_write_tool,
    check_matches_deny_action, normalize_deny_action, normalize_tool_name,
};
pub use command_parse::{
    BashWriteScan, check_bash_changes_directory, check_bash_write_scan, normalize_shell_segments,
};
pub use enums::{
    Classification, Decision, DialogueMode, GapCode, Gate, IntentGateConfig, IntentMode, ScopeKind,
    check_is_normal_budget_code, check_is_three_code, normalize_classification, normalize_decision,
    normalize_dialogue_mode, normalize_gap_code, normalize_gap_code_str, normalize_gate,
    normalize_gate_config, normalize_gate_str, normalize_intent_mode, normalize_scope_kind,
};
pub use induction::{
    DedupeMapItem, ExcludedItem, ExplicitConstraintItem, InductionInput, InductionOutcome,
    InductionTask, InferredItem, MissingItem, VerbatimItem, check_induction, detect_cycle_edges,
};
pub use intent::{
    AdjudicationInput, AssumptionInput, ConstraintInput, IntentGapInput, IntentReviewContext,
    IntentReviewInput, IntentReviewOutcome, PreservedInput, TaskInput, check_intent_review,
    normalize_effective_mode,
};
pub use paths::{
    PathReject, check_backup_dir_forbidden, check_declare_paths, check_is_absolute_scope_path,
    check_path_in_scope, check_paths_equal, count_concrete_declared_files,
    normalize_hook_target_path, normalize_msys_drive_path, normalize_parent_domain,
    normalize_relative_path, normalize_scope_input_path, normalize_scope_path, path_prefix_within,
};
pub use scope::{
    BatchCheckOutcome, BatchInput, BatchPurpose, BatchStateSnapshot, EvidenceBatchSnapshot,
    EvidenceInput, EvidenceOutcome, EvidenceTestInput, LimitsPatch, OUT_OF_SCOPE_DETAIL_PREFIX,
    ReduceTo, ScopeLimits, SettledFileRecord, TaskBoundaryAction, UNBATCHED_DETAIL_PREFIX,
    ViolationResolutionItem, WriteDeclareOutcome, check_batch_purpose_enabled,
    check_begin_write_batch, check_declared_entries, check_extend_count, check_extend_reason,
    check_extend_reference, check_is_stop_blocking_violation_kind, check_limits_tighten,
    check_scope_evidence, check_task_boundary, check_write_scope_declare, check_write_scope_extend,
    count_budget_totals, normalize_batch_purpose, normalize_violation_resolutions,
};
