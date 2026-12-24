//! Task induction structural checks N1—N6 (pure logic).

use std::collections::BTreeMap;

use crate::enums::normalize_gap_code;

#[derive(Debug, Clone, Default)]
pub struct VerbatimItem {
    pub id: String,
    pub text: String,
    pub duplicate_of: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ExplicitConstraintItem {
    pub id: String,
    pub text: String,
}

#[derive(Debug, Clone, Default)]
pub struct InferredItem {
    pub id: String,
    pub text: String,
    pub basis: String,
    pub if_wrong: String,
}

#[derive(Debug, Clone, Default)]
pub struct MissingItem {
    pub id: String,
    pub text: String,
    pub why_blocking: bool,
    pub gap_code: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct InductionTask {
    pub id: String,
    pub text: String,
    pub acceptance: Vec<String>,
    pub constraints: Vec<String>,
    pub from: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct DedupeMapItem {
    pub from: Vec<String>,
    pub to: String,
}

#[derive(Debug, Clone, Default)]
pub struct ExcludedItem {
    pub id: String,
    pub text: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default)]
pub struct InductionInput {
    pub parse_errors: Vec<String>,
    pub verbatim_items: Vec<VerbatimItem>,
    pub explicit_constraints: Vec<ExplicitConstraintItem>,
    pub inferred: Vec<InferredItem>,
    pub missing: Vec<MissingItem>,
    pub tasks: Vec<InductionTask>,
    pub dedupe_map: Vec<DedupeMapItem>,
    pub excluded: Vec<ExcludedItem>,
}

#[derive(Debug, Clone)]
pub struct InductionOutcome {
    pub ok: bool,
    pub verified_verbatim: usize,
    pub verified_constraints: usize,
    pub verified_tasks: usize,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

/// Detects a directed cycle in a `from -> to` edge list (self-loops included). Keeps every
/// outgoing edge of a node (full adjacency list) and walks the graph with a three-colour
/// depth-first search. Returns the cycle path (first node repeated at the end) when one exists.
pub fn detect_cycle_edges(edges: &[(String, String)]) -> Option<Vec<String>> {
    let mut adjacency: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (from, to) in edges {
        adjacency
            .entry(from.as_str())
            .or_default()
            .push(to.as_str());
    }
    // colour: 0 = unvisited, 1 = on the current path, 2 = fully explored.
    let mut colour: BTreeMap<&str, u8> = BTreeMap::new();
    for start in adjacency.keys().copied() {
        if colour.get(start).copied().unwrap_or(0) != 0 {
            continue;
        }
        let mut path: Vec<&str> = vec![start];
        let mut stack: Vec<(&str, usize)> = vec![(start, 0)];
        colour.insert(start, 1);
        while let Some(&(node, next_index)) = stack.last() {
            let neighbours = adjacency.get(node).map(|v| v.as_slice()).unwrap_or(&[]);
            if next_index < neighbours.len() {
                if let Some(frame) = stack.last_mut() {
                    frame.1 += 1;
                }
                let next = neighbours[next_index];
                match colour.get(next).copied().unwrap_or(0) {
                    0 => {
                        colour.insert(next, 1);
                        path.push(next);
                        stack.push((next, 0));
                    }
                    1 => {
                        let pos = path.iter().position(|n| *n == next).unwrap_or(0);
                        let mut cycle: Vec<String> =
                            path[pos..].iter().map(|s| s.to_string()).collect();
                        cycle.push(next.to_string());
                        return Some(cycle);
                    }
                    _ => {}
                }
            } else {
                colour.insert(node, 2);
                path.pop();
                stack.pop();
            }
        }
    }
    None
}

/// Runs N1—N6 and returns all errors/warnings without swallowing any failure.
pub fn check_induction(input: &InductionInput) -> InductionOutcome {
    let mut errors: Vec<String> = Vec::new();
    for parse_error in &input.parse_errors {
        errors.push(format!("结构非法：{parse_error}"));
    }
    let verbatim_ids: Vec<&str> = input.verbatim_items.iter().map(|v| v.id.as_str()).collect();

    // N1: every verbatim item must be referenced by a task or excluded with a reason.
    for item in &input.verbatim_items {
        let referenced = input.tasks.iter().any(|t| t.from.contains(&item.id));
        let excluded = input
            .excluded
            .iter()
            .any(|e| e.id == item.id && !e.reason.trim().is_empty());
        if !referenced && !excluded {
            errors.push(format!(
                "N1: {} 未被任务引用且未在 excluded 中列明",
                item.id
            ));
        }
    }

    // N2: duplicate_of and dedupe_map references must exist; dedupe_map graph must be acyclic.
    for item in &input.verbatim_items {
        if let Some(target) = &item.duplicate_of {
            let exists = verbatim_ids.contains(&target.as_str());
            if !exists {
                errors.push(format!(
                    "N2: {} duplicate_of 指向不存在的 verbatim id {}",
                    item.id, target
                ));
            }
        }
    }
    let mut edges: Vec<(String, String)> = Vec::new();
    for entry in &input.dedupe_map {
        if !verbatim_ids.contains(&entry.to.as_str()) {
            errors.push(format!(
                "N2: dedupe_map 的 to 指向不存在的 verbatim id {}",
                entry.to
            ));
        }
        for source in &entry.from {
            if !verbatim_ids.contains(&source.as_str()) {
                errors.push(format!(
                    "N2: dedupe_map 的 from 引用了不存在的 verbatim id {source}"
                ));
            } else {
                edges.push((source.clone(), entry.to.clone()));
            }
        }
    }
    if let Some(cycle) = detect_cycle_edges(&edges) {
        errors.push(format!("N2: dedupe_map 成环：{}", cycle.join(" -> ")));
    }

    // N3: every explicit constraint must be referenced by at least one task.
    for constraint in &input.explicit_constraints {
        let referenced = input
            .tasks
            .iter()
            .any(|t| t.constraints.contains(&constraint.id));
        if !referenced {
            errors.push(format!("N3: {} 未被任何任务引用", constraint.id));
        }
    }

    // N4: every task acceptance must be non-empty.
    for task in &input.tasks {
        let nonempty =
            !task.acceptance.is_empty() && task.acceptance.iter().all(|a| !a.trim().is_empty());
        if !nonempty {
            errors.push(format!("N4: {} acceptance 为空", task.id));
        }
    }

    // N5: blocking missing items carry a valid gap code.
    for missing in &input.missing {
        if missing.why_blocking {
            let valid = missing
                .gap_code
                .as_deref()
                .and_then(normalize_gap_code)
                .is_some();
            if !valid {
                errors.push(format!(
                    "N5: {} why_blocking=true 但缺合法 gap_code",
                    missing.id
                ));
            }
        }
    }

    // N6: identical acceptance lists (order-sensitive) produce a warning only.
    let mut warnings: Vec<String> = Vec::new();
    for i in 0..input.tasks.len() {
        for j in (i + 1)..input.tasks.len() {
            if input.tasks[i].acceptance == input.tasks[j].acceptance {
                warnings.push(format!(
                    "{}/{} acceptance 相同，建议合并",
                    input.tasks[i].id, input.tasks[j].id
                ));
            }
        }
    }

    InductionOutcome {
        ok: errors.is_empty(),
        verified_verbatim: input.verbatim_items.len(),
        verified_constraints: input.explicit_constraints.len(),
        verified_tasks: input.tasks.len(),
        errors,
        warnings,
    }
}
