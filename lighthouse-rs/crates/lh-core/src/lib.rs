//! lh-core — Lighthouse 2.8.0 core domain and IO primitives (L01 skeleton + L02 measurement/wire).
//!
//! Scope: paths, config, state v3, atomic writes, state lock, log rotation, work-line extraction,
//! model limit resolution, session discovery, wire scanning and `measureSession`.
//! No protocol, hook or CLI code lives here.

pub mod api;
pub mod archive;
pub mod atomic;
pub mod caller;
pub mod capabilities;
pub mod cli_launch;
pub mod clipboard;
pub mod config;
pub mod continuation;
pub mod copy;
pub mod error;
pub mod goal;
pub mod governance;
pub mod js;
pub mod lock;
pub mod log;
pub mod measure;
pub mod model_limit;
pub mod paths;
pub mod process;
pub mod quote_verify;
pub mod register;
pub mod relay;
pub mod relay_record;
pub mod risk_consent;
pub mod sessions;
pub mod state;
pub mod state_v4;
pub mod steer_common;
pub mod subagents;
pub mod time_util;
pub mod tools;
pub mod trace;
pub mod wire;
pub mod workline;

/// Plugin release version single source of truth, shared by `lh-mcp`, `lh-cli`, `monitor` and `kimi.plugin.json`.
/// Distinct from state schema `STATE_VERSION` (`state.json` `version: 4`).
pub const PLUGIN_VERSION: &str = "3.0";

pub use api::{
    ApiCallOptions, ApiError, CreatedCallback, DEFAULT_LAUNCH_RETRY_DELAY_MS, EffectiveModel,
    FetchSessionInfoOptions, HttpResponse, INSTANCE_MAX_AGE_MS, LatestSessionModel, LaunchOptions,
    LaunchResult, MAX_API_RESPONSE_BYTES, ModelEvidence, PreflightOptions, PreflightResult,
    ServerInstance, api_call, api_http, encode_uri_component, fetch_session_info,
    find_server_instance, find_server_instances, launch_kimi_session, normalize_cwd_for_api,
    preflight_kimi_session, read_latest_session_model, read_latest_session_model_with,
    read_server_token, relay_session_title, resolve_effective_model,
};
pub use archive::{
    ArchiveEntry, ArchiveMeasurement, BOARD_FILENAME, GOAL_ARCHIVE_SIZE_BUDGET,
    HISTORY_LOG_FILENAME, MAX_LIVE_ENTRIES, MeasuredFile, RelaySize, RotationResult, SIZE_BUDGETS,
    SizeBudget, SizeBudgets, SizeGrade, budget_for_archive_path, find_board_file, grade_size,
    is_goal_archive_path, measure_archive, measure_file, rotate_history_log,
};
pub use atomic::{save_json_atomic, save_json_atomic_with_now, with_suffix};
pub use config::{
    Autonomy, Config, Enforce, IntentGate, IntentScope, Launch, VcsRequirement, WriteScopeEnforce,
    build_config, load_config,
};
pub use error::{Error, Result};
pub use goal::{
    UpsertGoalOptions, can_migrate_goal_to_nested_root, goal_for_session, resolve_goal_archive,
    upsert_goal,
};
pub use governance::boss_reqs::extract_requirement_user_text;
pub use governance::{
    tool_begin_write_batch, tool_declare_write_scope, tool_get_governance_state,
    tool_record_intent_review, tool_record_scope_evidence, tool_record_task_induction,
};
pub use lock::{
    UpdateOptions, acquire_state_lock, release_state_lock, update_state, update_state_try,
};
pub use log::{format_log_line, log, rotate_log_if_needed};
pub use measure::{MeasureCache, MeasureResult, measure_session};
pub use model_limit::{
    ModelsConfig, ResolvedLimit, parse_models_config_text, parse_toml_string, read_models_config,
    resolve_model_limit,
};
pub use paths::{
    ARCHIVE_FILENAME, HANDOFF_FILENAME, LOCK_STALE_MS, PROJECT_META_DIR, Paths,
    RELAY_DISABLED_MARKER, RELAY_ENABLED_MARKER, STATE_VERSION, SUBAGENT_TTL_MS,
    default_goal_archive, default_goal_id, find_project_root, goal_slug, join_node_path,
    normalize_node_path, normalize_root, path_within, project_enabled, project_excluded,
    resolve_from, resolve_path,
};
pub use register::{
    CURRENT_STALE_MS, record_subagent_start, record_subagent_stop, register_session,
};
pub use relay::{
    ARCHIVE_SECTION_KEYS, ARCHIVE_SECTION_KEYWORDS, ArchiveSectionSpan, CAPABILITIES_KEYWORDS,
    HANDOFF_INTENTS, MAX_ARCHIVE_READ_BYTES, NEXT_STEPS_KEYWORDS, NormalizedEnum,
    PENDING_DECISIONS_KEYWORDS, RelayContext, RelayPackage, RelayPackageInput, RelaySections,
    SectionSpan, USER_DIRECTIVES_KEYWORDS, WORK_LINES, build_relay_package, extract_section,
    extract_section_span, four_section_spans, normalize_enum, normalize_relay_list,
    pick_labeled_enum, read_archive_four_sections, read_relay_context,
};
pub use sessions::{
    clear_session_dir_cache, find_session_dir, find_wire_file, resolve_session_cwd,
};
pub use state::{
    ALERT_KEYS, Alerts, Goal, Handoff, Session, SessionStatus, State, empty_alerts_map, load_state,
    load_state_with_now, prune_state, save_state,
};
pub use state_v4::{
    HeadResolution, V4_EXPORT_HIT_FIELDS, canonical_json_sha256, capsule_status_view,
    collect_v4_export, finalized_activation_status, goal_head, handoff_generation,
    handoff_legacy_unverified, last_user_prompt_at_of, migrate_state_v4, positive_int,
    prompt_revision_for, revived_same_goal, sha256_hex as v4_sha256_hex, v4_export_required,
    validate_state_manifest,
};
pub use wire::{
    LatestWireEvent, ScanResult, TokenAcc, TokenAmount, TokenHit, collect_newest_token,
    is_main_agent_event, latest_wire_event, read_range, scan_backward, scan_forward,
    token_amount_of,
};
pub use workline::{WorkLine, extract_work_line, is_placeholder};

pub use caller::{
    CallerHit, CallerMatcher, ProvenanceView, assert_main_caller,
    assert_main_caller_allow_subagents, build_provenance_view, find_recent_tool_call,
    hook_tool_matches_base, is_adopt_tool_name, is_continuation_tool_caller_name,
    is_defer_tool_name, is_switch_tool_name, is_tool_caller_name, provenance_view_for,
    reconcile_session_subagents, record_pending_caller_tool_call, running_subagent_ids,
    running_subagent_ids_excluding_call, select_main_provenance,
};
pub use capabilities::list_available_capabilities;
pub use cli_launch::{
    FIND_KIMI_PS, WindowLaunch, find_kimi_exe, find_kimi_exe_with, launch_kimi_window,
    launch_kimi_window_with, ps_quote,
};
pub use clipboard::{PS_CLIPBOARD_SCRIPT, set_clipboard, set_clipboard_with};
pub use continuation::{read_continuation_enabled, tool_record_continuation_directive};
pub use process::{CommandOutput, CommandSpec, Platform, Runner, SystemRunner};
pub use quote_verify::{verify_authorization_quote, verify_verbatim_quote};
pub use relay_record::{
    ConsumeFileOptions, RelayRecordOptions, UpdateRelayRecord, atomic_write, ensure_project_meta,
    new_handoff_id, update_relay_record, write_consume_file, write_relay_record,
};
pub use subagents::{
    CALLER_PROOF_WINDOW_MS, LIVE_SESSION_MS, MAIN_AGENT_ID, SUBAGENT_WIRE_ACTIVE_MS,
    SubagentWireState, WireIdentityFacts, inspect_subagent_termination, is_subagent_identity,
    list_agent_wires, list_subagent_wire_states, output_agent_ids, read_agent_call_proofs,
    read_agent_lifecycle, read_tail, reconcile_subagent_markers, running_subagents,
    running_subagents_excluding_call, subagent_markers, subagent_markers_all,
};
pub use tools::{
    SwitchRuntime, dispatch_tool, tool_adopt_handoff, tool_defer_handoff, tool_get_context_status,
    tool_get_monitor_state, tool_get_relay_context, tool_request_window_switch,
    tool_request_window_switch_with,
};
pub use trace::{
    TRACE_NOT_FOUND_NOTE, TRACE_TOOL_NAMES, TRACE_WIRE_STATUS_NOTE, is_trace_tool,
    read_trace_enabled, tool_trace_archive, tool_trace_artifacts, tool_trace_relay,
    tool_trace_wire,
};
