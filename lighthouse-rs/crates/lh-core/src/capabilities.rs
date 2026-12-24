//! `listAvailableCapabilities` (lib.mjs:2201-2248): local MCP / plugin / skill inventory.

use std::path::Path;

use serde_json::{Map, Value};

use crate::paths::{Paths, join_node_path, user_home_dir};

fn contains_lighthouse(name: &str) -> bool {
    name.to_lowercase().contains("lighthouse")
}

fn is_lighthouse(name: &str) -> bool {
    name.eq_ignore_ascii_case("lighthouse")
}

/// Sorted directory names under `base` (Node `readdirSync(..., { withFileTypes: true })`
/// filtered to directories; sorted for determinism — registered difference).
fn list_dirs(base: &Path) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(base) {
        for entry in entries.flatten() {
            let is_dir = entry
                .file_type()
                .map(|file_type| file_type.is_dir())
                .unwrap_or(false);
            if is_dir {
                names.push(entry.file_name().to_string_lossy().to_string());
            }
        }
    }
    names.sort();
    names
}

fn entry(name: &str, source: &str) -> Value {
    let mut map = Map::new();
    map.insert("name".into(), Value::String(name.to_string()));
    map.insert("source".into(), Value::String(source.to_string()));
    Value::Object(map)
}

fn add_skills(base: &Path, source: &str, skills: &mut Vec<Value>) {
    for name in list_dirs(base) {
        let manifest = join_node_path(base, &[&name, "SKILL.md"]);
        if manifest.is_file() {
            skills.push(entry(&name, source));
        }
    }
}

/// `listAvailableCapabilities(cwd)` (lib.mjs:2201-2248). Reads only names, never secret values.
pub fn list_available_capabilities(paths: &Paths, cwd: &str) -> Value {
    let mut mcp_servers: Vec<Value> = Vec::new();
    let mut plugins: Vec<Value> = Vec::new();
    let mut skills: Vec<Value> = Vec::new();

    let mcp_config = join_node_path(&paths.home, &["mcp.json"]);
    if let Some(Value::Object(mcp)) = crate::lock::load_json_file(&mcp_config)
        && let Some(Value::Object(servers)) = mcp.get("mcpServers")
    {
        for name in servers.keys() {
            if contains_lighthouse(name) {
                continue;
            }
            mcp_servers.push(entry(name, "mcp.json"));
        }
    }

    let plugins_dir = join_node_path(&paths.home, &["plugins"]);
    let managed_dir = join_node_path(&plugins_dir, &["managed"]);

    let managed_names = list_dirs(&managed_dir);
    for name in &managed_names {
        if is_lighthouse(name) {
            continue;
        }
        plugins.push(entry(name, "managed"));
    }
    for name in list_dirs(&plugins_dir) {
        if name == "managed" || is_lighthouse(&name) {
            continue;
        }
        plugins.push(entry(&name, "plugins"));
    }

    let user_skills = join_node_path(&paths.home, &["skills"]);
    add_skills(&user_skills, "user", &mut skills);
    let agents_skills = join_node_path(&user_home_dir(), &[".agents", "skills"]);
    add_skills(&agents_skills, "agents", &mut skills);
    if !cwd.is_empty() {
        let project_kimi = join_node_path(Path::new(cwd), &[".kimi", "skills"]);
        add_skills(&project_kimi, "project", &mut skills);
        let project_agents = join_node_path(Path::new(cwd), &[".agents", "skills"]);
        add_skills(&project_agents, "project", &mut skills);
    }
    for plugin in &managed_names {
        if is_lighthouse(plugin) {
            continue;
        }
        let base = join_node_path(&managed_dir, &[plugin, "skills"]);
        add_skills(&base, &format!("plugin:{plugin}"), &mut skills);
    }

    let mut out = Map::new();
    out.insert("mcp_servers".into(), Value::Array(mcp_servers));
    out.insert("plugins".into(), Value::Array(plugins));
    out.insert("skills".into(), Value::Array(skills));
    Value::Object(out)
}
