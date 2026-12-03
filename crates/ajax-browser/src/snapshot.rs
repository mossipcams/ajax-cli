//! Accessibility-tree snapshot with stable refs and delta mode.

use std::collections::{HashMap, HashSet};

use chromey::cdp::browser_protocol::accessibility::{AxNode, AxPropertyName, AxValueType};
use chromey::cdp::browser_protocol::dom::BackendNodeId;

use crate::{best_effort_title, connect_err, BrowserError, BrowserHub};

const MAX_NAME_CHARS: usize = 80;
const MAX_NODE_LINES: usize = 1500;

#[derive(Clone)]
pub(crate) struct SnapshotCache {
    pub url: String,
    pub lines: Vec<(String, String)>,
    pub refs: HashMap<String, BackendNodeId>,
}

struct FlatNode {
    backend: BackendNodeId,
    role: String,
    name: String,
    value: Option<String>,
    focused: bool,
    checked: bool,
    disabled: bool,
    depth: usize,
}

const STRUCTURAL_ROLES: &[&str] = &[
    "row",
    "cell",
    "gridcell",
    "rowgroup",
    "list",
    "listitem",
    "group",
    "paragraph",
    "section",
];

const INTERACTIVE_ROLES: &[&str] = &[
    "link",
    "button",
    "textbox",
    "checkbox",
    "radio",
    "combobox",
    "menuitem",
    "tab",
    "option",
    "switch",
    "searchbox",
    "slider",
    "spinbutton",
];

fn is_structural(role: &str) -> bool {
    STRUCTURAL_ROLES.contains(&role)
}

fn is_interactive(role: &str) -> bool {
    INTERACTIVE_ROLES.contains(&role)
}

fn ref_for(backend: &BackendNodeId) -> String {
    format!("e{}", backend.inner())
}

fn role_of(node: &AxNode) -> String {
    node.role
        .as_ref()
        .and_then(|r| r.value.as_ref())
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

fn value_str(
    value: Option<&chromey::cdp::browser_protocol::accessibility::AxValue>,
) -> Option<String> {
    let value = value?;
    let raw = value.value.as_ref()?;
    match value.r#type {
        AxValueType::String | AxValueType::ComputedString => raw.as_str().map(String::from),
        AxValueType::Number => raw.as_f64().map(|n| format!("{n}")),
        AxValueType::Boolean => raw.as_bool().map(|b| b.to_string()),
        _ => raw
            .as_str()
            .map(String::from)
            .or_else(|| Some(raw.to_string())),
    }
}

fn name_of(node: &AxNode) -> String {
    value_str(node.name.as_ref()).unwrap_or_default()
}

fn text_only_punct(name: &str) -> bool {
    name.chars()
        .all(|c| c.is_whitespace() || !c.is_alphanumeric())
}

fn children_of<'a>(node: &'a AxNode, by_id: &HashMap<String, &'a AxNode>) -> Vec<&'a AxNode> {
    node.child_ids
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .filter_map(|id| by_id.get(id.inner()).copied())
        .collect()
}

fn props_of(node: &AxNode) -> (bool, bool, bool) {
    let mut focused = false;
    let mut checked = false;
    let mut disabled = false;
    for prop in node.properties.as_deref().unwrap_or(&[]) {
        let on = prop
            .value
            .value
            .as_ref()
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        match prop.name {
            AxPropertyName::Focused => focused = on,
            AxPropertyName::Checked => checked = on,
            AxPropertyName::Disabled => disabled = on,
            _ => {}
        }
    }
    (focused, checked, disabled)
}

#[allow(clippy::too_many_arguments)]
fn build<'a>(
    node: &'a AxNode,
    by_id: &HashMap<String, &'a AxNode>,
    parent_name: &str,
    ancestor_names: &[String],
    depth: usize,
    visited: &mut HashSet<String>,
) -> Vec<FlatNode> {
    if !visited.insert(node.node_id.inner().clone()) {
        return Vec::new();
    }
    let role = role_of(node);
    let name = name_of(node);

    let mut base_skip = node.ignored || node.backend_dom_node_id.is_none();
    if !base_skip {
        if role.starts_with("Layout") {
            base_skip = true;
        } else {
            match role.as_str() {
                "generic" | "none" | "InlineTextBox" => {
                    if name.is_empty() {
                        base_skip = true;
                    }
                }
                "StaticText" => {
                    if name.is_empty() || text_only_punct(&name) {
                        base_skip = true;
                    } else {
                        let ancestor_hit = ancestor_names.iter().any(|a| a.contains(&name));
                        let only_child = node
                            .parent_id
                            .as_ref()
                            .and_then(|pid| by_id.get(pid.inner()).copied())
                            .map(|parent| children_of(parent, by_id).len() == 1)
                            .unwrap_or(false);
                        if ancestor_hit || (only_child && name == parent_name) {
                            base_skip = true;
                        }
                    }
                }
                _ => {
                    if is_structural(role.as_str()) && name.is_empty() {
                        base_skip = true;
                    }
                }
            }
        }
    }

    let children_depth = if base_skip { depth } else { depth + 1 };
    let children_parent_name = if base_skip {
        String::new()
    } else {
        name.clone()
    };
    let mut child_ancestors = ancestor_names.to_vec();
    if !base_skip {
        child_ancestors.push(name.clone());
    }

    let children = children_of(node, by_id);
    let mut child_flats: Vec<Vec<FlatNode>> = Vec::new();
    let mut child_self_names: Vec<String> = Vec::new();
    for child in children {
        let desc = build(
            child,
            by_id,
            &children_parent_name,
            &child_ancestors,
            children_depth,
            visited,
        );
        if let Some(first) = desc.first() {
            child_self_names.push(first.name.clone());
        }
        child_flats.push(desc);
    }

    let mut out: Vec<FlatNode> = Vec::new();
    if !base_skip {
        let Some(backend) = node.backend_dom_node_id else {
            return {
                let mut out: Vec<FlatNode> = Vec::new();
                for desc in child_flats {
                    out.extend(desc);
                }
                out
            };
        };
        let mut eff_name = name;
        if !is_interactive(role.as_str()) && !child_self_names.is_empty() {
            let concat: String = child_self_names.iter().cloned().collect();
            if concat == eff_name && !eff_name.is_empty() {
                eff_name = String::new();
            }
        }
        let (focused, checked, disabled) = props_of(node);
        let line = FlatNode {
            backend,
            role: role.clone(),
            name: eff_name,
            value: value_str(node.value.as_ref()),
            focused,
            checked,
            disabled,
            depth,
        };
        out.push(line);
    }
    for desc in child_flats {
        out.extend(desc);
    }
    out
}

fn flat_nodes(nodes: &[AxNode]) -> Vec<FlatNode> {
    let by_id: HashMap<String, &AxNode> = nodes
        .iter()
        .map(|n| (n.node_id.inner().clone(), n))
        .collect();
    let mut flat = Vec::new();
    let mut visited = HashSet::new();

    let roots: Vec<&AxNode> = nodes
        .iter()
        .filter(|n| match n.parent_id.as_ref() {
            None => true,
            Some(pid) => !by_id.contains_key(pid.inner()),
        })
        .collect();

    for root in roots {
        flat.extend(build(root, &by_id, "", &[], 0, &mut visited));
    }
    flat
}

fn truncate_name(name: &str) -> String {
    if name.chars().count() <= MAX_NAME_CHARS {
        return name.to_string();
    }
    let mut out: String = name.chars().take(MAX_NAME_CHARS - 3).collect();
    out.push_str("...");
    out
}

fn render_line(node: &FlatNode) -> String {
    let mut line = format!("[{}] {}", ref_for(&node.backend), node.role);
    let name = truncate_name(&node.name);
    if !name.is_empty() {
        line.push_str(&format!(" \"{name}\""));
    }
    if let Some(value) = &node.value {
        line.push_str(&format!(" = \"{}\"", truncate_name(value)));
    }
    if node.focused {
        line.push_str(" (focused)");
    }
    if node.checked {
        line.push_str(" (checked)");
    }
    if node.disabled {
        line.push_str(" (disabled)");
    }
    line
}

fn diff_lines(old: &[(String, String)], new: &[(String, String)]) -> Vec<String> {
    let old_map: HashMap<&str, &str> = old.iter().map(|(r, l)| (r.as_str(), l.as_str())).collect();
    let new_refs: HashSet<&str> = new.iter().map(|(r, _)| r.as_str()).collect();
    let mut out = Vec::new();
    for (r, line) in new {
        match old_map.get(r.as_str()) {
            Some(old_line) if *old_line == line => {}
            Some(old_line) => {
                out.push(format!("- {old_line}"));
                out.push(format!("+ {line}"));
            }
            None => out.push(format!("+ {line}")),
        }
    }
    for (r, line) in old {
        if !new_refs.contains(r.as_str()) {
            out.push(format!("- {line}"));
        }
    }
    out
}

fn cap_lines(lines: Vec<String>) -> (Vec<String>, usize) {
    if lines.len() <= MAX_NODE_LINES {
        return (lines, 0);
    }
    let extra = lines.len() - MAX_NODE_LINES;
    (lines[..MAX_NODE_LINES].to_vec(), extra)
}

fn header(url: &str, title: &str) -> String {
    format!("url: {url}\ntitle: {title}")
}

impl BrowserHub {
    pub async fn snapshot(&self, handle: &str, delta: bool) -> Result<String, BrowserError> {
        let page = self.active_page(handle).await?;
        let target_id = page.target_id().inner().clone();
        let url = page.url().await.map_err(connect_err)?.unwrap_or_default();
        let title = best_effort_title(&page).await;

        let tree = page
            .get_full_ax_tree(None, None)
            .await
            .map_err(connect_err)?;
        let flat = flat_nodes(&tree.nodes);
        let lines: Vec<(String, String)> = flat
            .iter()
            .map(|n| {
                (
                    ref_for(&n.backend),
                    format!("{:width$}{}", "", render_line(n), width = n.depth * 2),
                )
            })
            .collect();
        let mut refs: HashMap<String, BackendNodeId> = HashMap::new();
        for n in &flat {
            refs.insert(ref_for(&n.backend), n.backend);
        }
        let raw_lines: Vec<String> = lines.iter().map(|(_, l)| l.clone()).collect();
        let (capped, extra) = cap_lines(raw_lines);

        let cache = SnapshotCache {
            url: url.clone(),
            lines: lines.clone(),
            refs,
        };
        let old_cache = {
            let guard = self.inner.snapshots.lock().await;
            guard.get(&target_id).cloned()
        };

        if delta {
            if let Some(old) = old_cache {
                if old.url == url {
                    let diff = diff_lines(&old.lines, &lines);
                    self.inner.snapshots.lock().await.insert(target_id, cache);
                    let mut out = header(&url, &title);
                    if diff.is_empty() {
                        out.push_str("\nno changes");
                    } else {
                        out.push_str(&format!("\n{}", diff.join("\n")));
                    }
                    self.clear_stale(handle).await;
                    return Ok(out);
                }
            }
        }

        self.inner.snapshots.lock().await.insert(target_id, cache);
        let mut out = header(&url, &title);
        if !capped.is_empty() {
            out.push_str(&format!("\n{}", capped.join("\n")));
        }
        if extra > 0 {
            out.push_str(&format!("\n... truncated ({extra} more)"));
        }
        self.clear_stale(handle).await;
        Ok(out)
    }

    pub async fn resolve_ref(&self, handle: &str, r: &str) -> Result<BackendNodeId, BrowserError> {
        let target_id = {
            let reg = self.inner.registry.lock().await;
            reg.infos(handle)
                .into_iter()
                .find(|t| t.active)
                .map(|t| t.id.0)
        };
        let ref_key = if let Some(stripped) = r.strip_prefix('e') {
            format!("e{stripped}")
        } else {
            format!("e{r}")
        };
        let Some(target_id) = target_id else {
            return Err(BrowserError::UnknownRef);
        };
        let cache = {
            let guard = self.inner.snapshots.lock().await;
            guard.get(&target_id).cloned()
        };
        let Some(cache) = cache else {
            return Err(BrowserError::UnknownRef);
        };
        cache
            .refs
            .get(&ref_key)
            .cloned()
            .ok_or(BrowserError::UnknownRef)
    }
}

#[cfg(test)]
#[path = "snapshot_tests.rs"]
mod tests;
