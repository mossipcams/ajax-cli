use super::*;
use chromey::cdp::browser_protocol::accessibility::AxValueBuilder;
use chromey::cdp::browser_protocol::dom::BackendNodeId;

fn val(s: &str) -> chromey::cdp::browser_protocol::accessibility::AxValue {
    AxValueBuilder::default()
        .r#type(AxValueType::String)
        .value(s.to_string())
        .build()
        .unwrap()
}

fn node_with(
    id: &str,
    backend: i64,
    role: &str,
    name: &str,
    value: Option<&str>,
    parent: Option<&str>,
    children: &[&str],
) -> AxNode {
    let mut b = AxNode::builder()
        .node_id(id.to_string())
        .ignored(false)
        .backend_dom_node_id(BackendNodeId::new(backend))
        .name(val(name));
    if !role.is_empty() {
        b = b.role(val(role));
    }
    if let Some(v) = value {
        b = b.value(val(v));
    }
    if let Some(p) = parent {
        b = b.parent_id(p.to_string());
    }
    for c in children {
        b = b.child_id(c.to_string());
    }
    b.build().unwrap()
}

#[test]
fn collapses_generic_and_promotes_children() {
    let nodes = vec![
        node_with("1", 1, "generic", "", None, None, &["2"]),
        node_with("2", 2, "button", "OK", None, Some("1"), &[]),
    ];
    let flat = flat_nodes(&nodes);
    assert_eq!(flat.len(), 1);
    assert_eq!(flat[0].role, "button");
    assert_eq!(flat[0].depth, 0);
}

#[test]
fn collapses_layout_roles_even_named() {
    let nodes = vec![
        node_with("1", 1, "LayoutTable", "Table", None, None, &["2", "3"]),
        node_with("2", 2, "LayoutTableCell", "cell", None, Some("1"), &[]),
        node_with("3", 3, "StaticText", "Hello", None, Some("1"), &[]),
    ];
    let flat = flat_nodes(&nodes);
    assert_eq!(flat.len(), 1);
    assert_eq!(flat[0].role, "StaticText");
    assert_eq!(flat[0].depth, 0);
}

#[test]
fn drops_static_text_with_punct_only_name() {
    let nodes = vec![
        node_with("1", 1, "button", "OK", None, None, &[]),
        node_with("2", 2, "StaticText", " | ", None, Some("1"), &[]),
    ];
    let flat = flat_nodes(&nodes);
    assert_eq!(flat.len(), 1);
    assert_eq!(flat[0].role, "button");
}

#[test]
fn drops_static_text_contained_in_ancestor_line() {
    let nodes = vec![
        node_with(
            "1",
            1,
            "button",
            "News, past | comments",
            None,
            None,
            &["2"],
        ),
        node_with("2", 2, "StaticText", "News", None, Some("1"), &[]),
    ];
    let flat = flat_nodes(&nodes);
    assert_eq!(flat.len(), 1);
    assert_eq!(flat[0].role, "button");
}

#[test]
fn collapses_static_text_duplicating_parent_name() {
    let nodes = vec![
        node_with("1", 1, "StaticText", "hello", None, None, &["2"]),
        node_with("2", 2, "StaticText", "hello", None, Some("1"), &[]),
    ];
    let flat = flat_nodes(&nodes);
    assert_eq!(flat.len(), 1);
    assert_eq!(flat[0].depth, 0);
    assert_eq!(flat[0].name, "hello");
}

#[test]
fn drops_unnamed_structural_without_content() {
    let nodes = vec![
        node_with("1", 1, "section", "", None, None, &["2"]),
        node_with("2", 2, "row", "", None, Some("1"), &[]),
    ];
    let flat = flat_nodes(&nodes);
    assert!(flat.is_empty());
}

#[test]
fn collapses_unnamed_structural_with_content() {
    let nodes = vec![
        node_with("1", 1, "section", "", None, None, &["2"]),
        node_with("2", 2, "StaticText", "item", None, Some("1"), &[]),
    ];
    let flat = flat_nodes(&nodes);
    assert_eq!(flat.len(), 1);
    assert_eq!(flat[0].role, "StaticText");
    assert_eq!(flat[0].depth, 0);
}

#[test]
fn omits_container_name_equal_to_children_text() {
    let nodes = vec![
        node_with("1", 1, "section", "Hello", None, None, &["2", "3"]),
        node_with("2", 2, "button", "Hel", None, Some("1"), &[]),
        node_with("3", 3, "button", "lo", None, Some("1"), &[]),
    ];
    let flat = flat_nodes(&nodes);
    assert_eq!(flat.len(), 3);
    assert_eq!(flat[0].role, "section");
    assert!(flat[0].name.is_empty());
}

#[test]
fn keeps_interactive_container_name() {
    let nodes = vec![
        node_with("1", 1, "link", "Hello", None, None, &["2", "3"]),
        node_with("2", 2, "button", "Hel", None, Some("1"), &[]),
        node_with("3", 3, "button", "lo", None, Some("1"), &[]),
    ];
    let flat = flat_nodes(&nodes);
    assert_eq!(flat[0].role, "link");
    assert_eq!(flat[0].name, "Hello");
}

#[test]
fn truncates_long_names() {
    let long = "x".repeat(120);
    let nodes = vec![node_with("1", 1, "button", &long, None, None, &[])];
    let flat = flat_nodes(&nodes);
    let line = render_line(&flat[0]);
    assert!(line.contains("..."), "line was {line}");
    let name_part = line.split("\"").nth(1).unwrap();
    assert!(name_part.chars().count() <= 80);
}

#[test]
fn renders_flags_and_value() {
    let mut node = node_with("1", 1, "checkbox", "Check me", Some("val"), None, &[]);
    node.properties = Some(vec![
        chromey::cdp::browser_protocol::accessibility::AxProperty::new(
            AxPropertyName::Checked,
            AxValueBuilder::default()
                .r#type(AxValueType::Boolean)
                .value(true)
                .build()
                .unwrap(),
        ),
    ]);
    let flat = flat_nodes(&[node]);
    let line = render_line(&flat[0]);
    assert!(line.contains(" = \"val\""), "line was {line}");
    assert!(line.contains("(checked)"), "line was {line}");
}

#[test]
fn delta_add_remove_no_change() {
    let old = vec![
        ("e1".to_string(), "[e1] button \"A\"".to_string()),
        ("e2".to_string(), "[e2] button \"B\"".to_string()),
    ];
    let new = vec![
        ("e1".to_string(), "[e1] button \"A\"".to_string()),
        ("e3".to_string(), "[e3] button \"C\"".to_string()),
    ];
    let diff = diff_lines(&old, &new);
    assert!(diff.contains(&"+ [e3] button \"C\"".to_string()));
    assert!(diff.contains(&"- [e2] button \"B\"".to_string()));
    assert!(diff_lines(&old, &old).is_empty());
    let changed = diff_lines(
        &old,
        &[("e1".to_string(), "[e1] button \"A2\"".to_string())],
    );
    assert!(changed.contains(&"- [e1] button \"A\"".to_string()));
    assert!(changed.contains(&"+ [e1] button \"A2\"".to_string()));
    assert!(changed.contains(&"- [e2] button \"B\"".to_string()));
}
