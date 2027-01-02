//! Closed-set enumerations and their normalization.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Classification {
    Complete,
    MaterialGap,
    Error,
    Conflict,
    Overreach,
    QualityRisk,
}

/// 对话模式（老板 2026-12-27 设计）：A=纯问答解释；B=含执行意图（默认补全后直做）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogueMode {
    A,
    B,
}

impl fmt::Display for DialogueMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            DialogueMode::A => "A",
            DialogueMode::B => "B",
        };
        write!(f, "{name}")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Ask,
    Continue,
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntentMode {
    Ask,
    SelfFill,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntentGateConfig {
    Ask,
    SelfFill,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    Complete,
    Ask,
    SelfFillContinue,
    HardStop,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeKind {
    Session,
    Global,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GapCode {
    Target,
    Scope,
    Confirm,
    Irrev,
    Conflict,
    Perm,
}

pub fn check_is_three_code(code: GapCode) -> bool {
    matches!(code, GapCode::Irrev | GapCode::Conflict | GapCode::Perm)
}

pub fn check_is_normal_budget_code(code: GapCode) -> bool {
    matches!(code, GapCode::Target | GapCode::Scope)
}

impl fmt::Display for GapCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            GapCode::Target => "G-TARGET",
            GapCode::Scope => "G-SCOPE",
            GapCode::Confirm => "G-CONFIRM",
            GapCode::Irrev => "G-IRREV",
            GapCode::Conflict => "G-CONFLICT",
            GapCode::Perm => "G-PERM",
        };
        write!(f, "{name}")
    }
}

impl fmt::Display for Gate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Gate::Complete => "complete",
            Gate::Ask => "ask",
            Gate::SelfFillContinue => "self_fill_continue",
            Gate::HardStop => "hard_stop",
            Gate::Off => "off",
        };
        write!(f, "{name}")
    }
}

pub fn normalize_classification(raw: &str) -> Option<Classification> {
    let t = raw.trim().to_ascii_lowercase();
    match t.as_str() {
        "complete" => Some(Classification::Complete),
        "material_gap" => Some(Classification::MaterialGap),
        "error" => Some(Classification::Error),
        "conflict" => Some(Classification::Conflict),
        "overreach" => Some(Classification::Overreach),
        "quality_risk" => Some(Classification::QualityRisk),
        _ => None,
    }
}

pub fn normalize_dialogue_mode(raw: &str) -> Option<DialogueMode> {
    match raw.trim().to_ascii_uppercase().as_str() {
        "A" => Some(DialogueMode::A),
        "B" => Some(DialogueMode::B),
        _ => None,
    }
}

pub fn normalize_decision(raw: &str) -> Option<Decision> {
    let t = raw.trim().to_ascii_lowercase();
    match t.as_str() {
        "ask" => Some(Decision::Ask),
        "continue" => Some(Decision::Continue),
        "stop" => Some(Decision::Stop),
        _ => None,
    }
}

pub fn normalize_intent_mode(raw: &str) -> Option<IntentMode> {
    let t = raw.trim().to_ascii_lowercase();
    match t.as_str() {
        "ask" => Some(IntentMode::Ask),
        "self_fill" => Some(IntentMode::SelfFill),
        _ => None,
    }
}

pub fn normalize_gate_config(raw: &str) -> Option<IntentGateConfig> {
    let t = raw.trim().to_ascii_lowercase();
    match t.as_str() {
        "ask" => Some(IntentGateConfig::Ask),
        "self_fill" => Some(IntentGateConfig::SelfFill),
        "off" => Some(IntentGateConfig::Off),
        _ => None,
    }
}

pub fn normalize_gate(raw: &str) -> Option<Gate> {
    let t = raw.trim().to_ascii_lowercase();
    match t.as_str() {
        "complete" => Some(Gate::Complete),
        "ask" => Some(Gate::Ask),
        "self_fill_continue" => Some(Gate::SelfFillContinue),
        "hard_stop" => Some(Gate::HardStop),
        "off" => Some(Gate::Off),
        _ => None,
    }
}

pub fn normalize_gate_str(gate: Gate) -> &'static str {
    match gate {
        Gate::Complete => "complete",
        Gate::Ask => "ask",
        Gate::SelfFillContinue => "self_fill_continue",
        Gate::HardStop => "hard_stop",
        Gate::Off => "off",
    }
}

pub fn normalize_scope_kind(raw: &str) -> Option<ScopeKind> {
    let t = raw.trim().to_ascii_lowercase();
    match t.as_str() {
        "session" => Some(ScopeKind::Session),
        "global" => Some(ScopeKind::Global),
        _ => None,
    }
}

pub fn normalize_gap_code(raw: &str) -> Option<GapCode> {
    let t = raw.trim().to_ascii_uppercase();
    match t.as_str() {
        "G-TARGET" => Some(GapCode::Target),
        "G-SCOPE" => Some(GapCode::Scope),
        "G-CONFIRM" => Some(GapCode::Confirm),
        "G-IRREV" => Some(GapCode::Irrev),
        "G-CONFLICT" => Some(GapCode::Conflict),
        "G-PERM" => Some(GapCode::Perm),
        _ => None,
    }
}

pub fn normalize_gap_code_str(code: GapCode) -> String {
    format!("{code}")
}
