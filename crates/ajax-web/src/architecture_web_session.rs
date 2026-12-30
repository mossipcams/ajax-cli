#[cfg(test)]
mod tests {
    use crate::architecture::scan::{
        assert_production_module_does_not_depend_on, forbidden_tokens, source_mentions_dependency,
    };
    use std::{
        collections::{BTreeMap, BTreeSet},
        path::{Path, PathBuf},
    };

    const PROTOCOL_MAPPING_MODULES: [&str; 4] = ["protocol", "acp_map", "normalize", "acp_usage"];
    const RUNTIME_DEPENDENCIES: [&str; 2] = ["ajax-web::runtime", "crate::runtime"];

    fn runtime_forbidden() -> Vec<String> {
        forbidden_tokens(&RUNTIME_DEPENDENCIES)
    }

    fn protocol_mapping_forbidden() -> Vec<String> {
        let mut forbidden = forbidden_tokens(&[
            "web_session_store",
            "AcpStdioClient",
            "task_session_directory",
            "task_session_spawn",
            "acp_drain",
        ]);
        forbidden.extend(runtime_forbidden());
        forbidden
    }

    fn replay_forbidden() -> Vec<String> {
        let mut forbidden = forbidden_tokens(&[
            "web_session_store",
            "AcpStdioClient",
            "task_session_spawn",
            "acp_drain",
            "ws_bridge",
        ]);
        forbidden.extend(runtime_forbidden());
        forbidden
    }

    fn transcript_model_change_forbidden() -> Vec<String> {
        let mut forbidden = forbidden_tokens(&[
            "AcpStdioClient",
            "task_session_spawn",
            "acp_drain",
            "ws_bridge",
        ]);
        forbidden.extend(runtime_forbidden());
        forbidden
    }

    fn ws_bridge_forbidden() -> Vec<String> {
        let mut forbidden = forbidden_tokens(&[
            "web_session_store",
            "AcpStdioClient",
            "acp_drain",
            "acp_map",
            "StreamNormalizer",
        ]);
        forbidden.extend(runtime_forbidden());
        forbidden
    }

    fn session_cleanup_forbidden() -> Vec<String> {
        let mut forbidden =
            forbidden_tokens(&["AcpStdioClient", "task_session_spawn", "ws_bridge"]);
        forbidden.extend(runtime_forbidden());
        forbidden
    }

    fn web_session_acp_forbidden() -> Vec<String> {
        forbidden_tokens(&[
            "SessionClientMessage",
            "SessionServerEvent",
            "TaskSessionDirectory",
            "bridge_task_session",
        ])
    }

    fn web_session_store_forbidden() -> Vec<String> {
        forbidden_tokens(&[
            "AcpStdioClient",
            "AcpClientEvent",
            "SessionClientMessage",
            "SessionServerEvent",
            "TaskSessionDirectory",
        ])
    }

    fn runtime_production_forbidden() -> Vec<String> {
        forbidden_tokens(&[
            "web_session_store",
            "AcpStdioClient",
            "web_session::task_session::",
            "web_session::acp_drain",
            "web_session::acp_map",
        ])
    }

    fn assert_web_session_module(module: &str, forbidden: &[String]) {
        assert_production_module_does_not_depend_on(
            &format!("ajax-web::slices::web_session::{module}"),
            forbidden,
            "web_session module",
            module,
        );
    }

    #[test]
    fn protocol_mapping_modules_do_not_import_session_internals() {
        let forbidden = protocol_mapping_forbidden();
        for module in PROTOCOL_MAPPING_MODULES {
            assert_web_session_module(module, &forbidden);
        }
    }

    #[test]
    fn replay_module_does_not_import_session_internals() {
        assert_web_session_module("replay", &replay_forbidden());
    }

    #[test]
    fn transcript_and_model_change_modules_do_not_import_session_internals() {
        let forbidden = transcript_model_change_forbidden();
        for module in ["transcript", "model_change"] {
            assert_web_session_module(module, &forbidden);
        }
    }

    #[test]
    fn ws_bridge_module_does_not_import_session_internals() {
        assert_web_session_module("ws_bridge", &ws_bridge_forbidden());
    }

    #[test]
    fn session_cleanup_module_does_not_import_session_internals() {
        assert_web_session_module("session_cleanup", &session_cleanup_forbidden());
    }

    #[test]
    fn web_session_acp_adapter_does_not_import_slice_wire_types() {
        assert_production_module_does_not_depend_on(
            "ajax-web::adapters::web_session_acp",
            &web_session_acp_forbidden(),
            "session mechanism adapter",
            "web_session_acp",
        );
    }

    #[test]
    fn web_session_store_adapter_does_not_import_acp_or_slice_wire_types() {
        assert_production_module_does_not_depend_on(
            "ajax-web::adapters::web_session_store",
            &web_session_store_forbidden(),
            "session mechanism adapter",
            "web_session_store",
        );
    }

    #[test]
    fn runtime_production_does_not_import_session_internals() {
        assert_production_module_does_not_depend_on(
            "ajax-web::runtime",
            &runtime_production_forbidden(),
            "runtime production",
            "runtime",
        );
    }

    #[test]
    fn architecture_rule_rejects_protocol_importing_acp_stdio_client() {
        assert!(
            source_mentions_dependency(
                "use crate::adapters::web_session_acp::AcpStdioClient;",
                &protocol_mapping_forbidden(),
            ),
            "protocol mapping modules must not import AcpStdioClient"
        );
    }

    #[test]
    fn native_harness_code_never_names_the_acp_protocol() {
        let forbidden = [
            concat!("agent_client", "_protocol"),
            concat!("AcpClient", "Event"),
        ];
        let files = [
            "claude_sdk_client.rs",
            "claude_sdk_map.rs",
            "cursor_sdk_client.rs",
            "cursor_sdk_map.rs",
            "cursor_sdk_spawn.rs",
            "claude_sdk_spawn.rs",
            "pi_rpc_client.rs",
            "pi_rpc_map.rs",
            "pi_rpc_handshake.rs",
            "rpc_client.rs",
            "rpc_session.rs",
            "rpc_handshake.rs",
            "jsonl_process.rs",
        ];
        for name in files {
            let source = std::fs::read_to_string(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("src/adapters/web_session_acp")
                    .join(name),
            )
            .unwrap_or_else(|error| panic!("missing native harness file {name}: {error}"));
            for token in forbidden {
                assert!(
                    !source.contains(token),
                    "{name} contains `{token}`: the Claude Agent SDK and Pi RPC code must stay free of ACP protocol types; convert at SessionClient instead"
                );
            }
        }
    }

    #[test]
    fn harness_transport_is_selected_through_transport_for() {
        let files = [
            "session_client.rs",
            "claude_sdk_spawn.rs",
            "cursor_sdk_spawn.rs",
            "catalog.rs",
        ];
        let forbidden = [
            concat!("fn uses_", "pi_rpc("),
            concat!("fn uses_", "claude_sdk("),
            concat!("fn uses_", "cursor_sdk("),
        ];
        for name in files {
            let source = std::fs::read_to_string(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("src/adapters/web_session_acp")
                    .join(name),
            )
            .unwrap_or_else(|error| panic!("missing web_session_acp file {name}: {error}"));
            for token in forbidden {
                assert!(
                    !source.contains(token),
                    "{name} contains `{token}`: harness transport selection must go through `transport_for`, not per-harness feature gates"
                );
            }
        }
        let session_client = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("src/adapters/web_session_acp/session_client.rs"),
        )
        .unwrap_or_else(|error| panic!("missing web_session_acp file session_client.rs: {error}"));
        assert_eq!(
            session_client.matches("fn transport_for(").count(),
            1,
            "session_client.rs must define `transport_for(` exactly once as the single transport selection point"
        );
    }

    #[test]
    fn session_client_shared_methods_dispatch_on_two_arms() {
        let source = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("src/adapters/web_session_acp/session_client.rs"),
        )
        .unwrap_or_else(|error| panic!("missing web_session_acp file session_client.rs: {error}"));
        for enum_token in ["enum Transport<", "enum TransportMut<"] {
            assert!(
                source.contains(enum_token),
                "session_client.rs is missing `{enum_token}`: the two-arm dispatch needs the transport enums"
            );
        }
        let harness_arms = [
            concat!("SessionClient::", "Pi("),
            concat!("SessionClient::", "Claude("),
            concat!("SessionClient::", "Cursor("),
        ];
        let methods = [
            "pub fn shutdown(",
            "pub fn host_exited(",
            "pub fn child_pid(",
            "pub fn poll_event(",
            "pub fn wait_event(",
            "pub(crate) fn cancel(",
            "pub(crate) fn prompt_in_flight(",
        ];
        for signature in methods {
            let start = source
                .find(signature)
                .unwrap_or_else(|| panic!("session_client.rs is missing `{signature}`"));
            let rest = &source[start..];
            let end_candidates: Vec<usize> = ["\n    pub", "\n    #[cfg(test)]"]
                .iter()
                .filter_map(|marker| rest.find(marker))
                .collect();
            let end = end_candidates.into_iter().next().unwrap_or(rest.len());
            let body = &rest[..end];
            for token in harness_arms {
                assert!(
                    !body.contains(token),
                    "{signature} contains `{token}`: the shared methods must match on `transport()`/`transport_mut()` (two arms), not on each harness"
                );
            }
        }
    }

    fn path_attribute(attrs: &[String]) -> Option<String> {
        for attr in attrs {
            let inner = attr.trim_start_matches("#[").trim_end_matches(']').trim();
            let Some(rest) = inner.strip_prefix("path") else {
                continue;
            };
            let Some(value) = rest.trim_start().strip_prefix('=') else {
                continue;
            };
            let value = value.trim().trim_matches('"');
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
        None
    }

    fn web_session_modules() -> BTreeMap<String, PathBuf> {
        let base = PathBuf::from("src/slices/web_session");
        let text = std::fs::read_to_string(base.join("mod.rs")).expect("web_session mod.rs");
        let mut modules = BTreeMap::new();
        let mut attrs: Vec<String> = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("#[") {
                attrs.push(trimmed.to_string());
                continue;
            }
            if let Some(name) = parse_mod_line(trimmed, &attrs) {
                let path = path_attribute(&attrs)
                    .map_or_else(|| base.join(format!("{name}.rs")), |p| base.join(p));
                modules.insert(name, path);
            }
            attrs.clear();
        }
        modules
    }

    fn parse_mod_line(line: &str, attrs: &[String]) -> Option<String> {
        if attrs.iter().any(|a| a.trim().contains("cfg(test)")) {
            return None;
        }
        let mut rest = line;
        if let Some(stripped) = rest.strip_prefix("pub(crate)") {
            rest = stripped.trim_start();
        } else if let Some(stripped) = rest.strip_prefix("pub") {
            rest = stripped.trim_start();
        }
        let rest = rest.strip_prefix("mod")?.trim_start();
        if !rest.ends_with(';') {
            return None;
        }
        let name = rest.trim_end_matches(';').trim();
        (!name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
            .then(|| name.to_string())
    }

    fn collect_rust_files(dir: &Path) -> Vec<PathBuf> {
        let mut stack = vec![dir.to_path_buf()];
        let mut files = Vec::new();
        while let Some(current) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&current) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    files.push(path);
                }
            }
        }
        files.sort();
        files
    }

    fn is_skipped_file(path: &Path) -> bool {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            return false;
        };
        name.ends_with("tests.rs") || name == "fixtures.rs"
    }

    fn is_use_line(line: &str) -> bool {
        let trimmed = line.trim_start();
        if trimmed.starts_with("use ") || trimmed == "use" {
            return true;
        }
        let Some(rest) = trimmed.strip_prefix("pub(crate)") else {
            return trimmed
                .strip_prefix("pub")
                .is_some_and(|r| r.trim_start().starts_with("use "));
        };
        rest.trim_start().starts_with("use ")
    }

    fn strip_test_sections(text: &str) -> String {
        let lines: Vec<&str> = text.lines().collect();
        let mut kept: Vec<&str> = Vec::new();
        let mut index = 0;
        while index < lines.len() {
            if lines[index].trim() == "#[cfg(test)]" {
                if let Some(next) = lines.get(index + 1) {
                    if is_test_mod(next) {
                        break;
                    }
                    if is_use_line(next) {
                        index = skip_use(&lines, index + 1);
                        continue;
                    }
                }
            }
            kept.push(lines[index]);
            index += 1;
        }
        kept.join("\n")
    }

    fn is_test_mod(line: &str) -> bool {
        let trimmed = line.trim();
        trimmed.starts_with("mod ") && trimmed.ends_with('{')
    }

    fn skip_use(lines: &[&str], mut index: usize) -> usize {
        while index < lines.len() && !lines[index].contains(';') {
            index += 1;
        }
        index + 1
    }

    fn production_source(path: &Path) -> String {
        let mut sources = vec![strip_test_sections(&read_source(path))];
        for file in collect_rust_files(&path.with_extension("")) {
            if !is_skipped_file(&file) {
                sources.push(strip_test_sections(&read_source(&file)));
            }
        }
        sources.join("\n")
    }

    fn read_source(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap_or_default()
    }

    fn reexports() -> BTreeMap<String, String> {
        let modules = web_session_modules();
        let text =
            std::fs::read_to_string("src/slices/web_session/mod.rs").expect("web_session mod.rs");
        let mut exported = BTreeMap::new();
        for (cfg_test, statement) in use_statements(&text) {
            if !cfg_test {
                parse_reexport(&statement, &modules, &mut exported);
            }
        }
        exported
    }

    fn use_statements(text: &str) -> Vec<(bool, String)> {
        let mut statements = Vec::new();
        let mut buffer = String::new();
        let mut buffer_cfg_test = false;
        let mut previous = String::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if buffer.is_empty() && !is_use_line(trimmed) {
                previous = trimmed.to_string();
                continue;
            }
            if buffer.is_empty() && is_use_line(trimmed) {
                buffer_cfg_test = previous == "#[cfg(test)]";
            }
            buffer.push_str(line);
            buffer.push('\n');
            if buffer.contains(';') {
                statements.push((buffer_cfg_test, buffer.trim().to_string()));
                buffer.clear();
            }
            previous = trimmed.to_string();
        }
        statements
    }

    fn parse_reexport(
        statement: &str,
        modules: &BTreeMap<String, PathBuf>,
        out: &mut BTreeMap<String, String>,
    ) {
        let mut body = statement.trim();
        if let Some(rest) = body.strip_prefix("pub(crate)") {
            body = rest.trim_start();
        } else if let Some(rest) = body.strip_prefix("pub") {
            body = rest.trim_start();
        }
        let Some(body) = body.strip_prefix("use").map(str::trim_start) else {
            return;
        };
        let Some((module, rest)) = body.trim_end_matches(';').trim().split_once("::") else {
            return;
        };
        if !modules.contains_key(module) {
            return;
        }
        if let Some(inner) = braced_inner(rest) {
            collect_braced(inner, module, out);
        } else if let Some(name) = exported_name(rest) {
            out.insert(name, module.to_string());
        }
    }

    fn braced_inner(rest: &str) -> Option<&str> {
        let rest = rest.trim();
        if !rest.starts_with('{') {
            return None;
        }
        rest.strip_prefix('{')?.strip_suffix('}').map(str::trim)
    }

    fn collect_braced(inner: &str, module: &str, out: &mut BTreeMap<String, String>) {
        for entry in split_top_level(inner) {
            let entry = entry.trim();
            let last = entry.split("::").last().unwrap_or(entry);
            if let Some(nested) = braced_inner(last) {
                collect_braced(nested, module, out);
            } else if let Some(name) = exported_name(entry) {
                out.insert(name, module.to_string());
            }
        }
    }

    fn split_top_level(text: &str) -> Vec<&str> {
        let mut parts = Vec::new();
        let mut depth = 0;
        let mut start = 0;
        for (index, ch) in text.char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => depth -= 1,
                ',' if depth == 0 => {
                    parts.push(&text[start..index]);
                    start = index + 1;
                }
                _ => {}
            }
        }
        parts.push(&text[start..]);
        parts
    }

    fn exported_name(entry: &str) -> Option<String> {
        let entry = entry.trim();
        if entry.is_empty() {
            return None;
        }
        if let Some((_, alias)) = entry.rsplit_once(" as ") {
            return Some(alias.trim().to_string());
        }
        Some(
            entry
                .split("::")
                .last()?
                .trim()
                .trim_matches(['{', '}'])
                .to_string(),
        )
    }

    fn is_ident_byte(byte: u8) -> bool {
        byte.is_ascii_alphanumeric() || byte == b'_'
    }

    fn contains_identifier(source: &str, name: &str) -> bool {
        source.match_indices(name).any(|(index, _)| {
            let before = index == 0 || !is_ident_byte(source.as_bytes()[index - 1]);
            let after = index + name.len() >= source.len()
                || !is_ident_byte(source.as_bytes()[index + name.len()]);
            before && after
        })
    }

    fn mentions_module(source: &str, name: &str) -> bool {
        source.match_indices(name).any(|(index, _)| {
            let before = index == 0 || !is_ident_byte(source.as_bytes()[index - 1]);
            let after = source[index + name.len()..].starts_with("::");
            before && after
        })
    }

    fn import_graph() -> BTreeMap<String, BTreeSet<String>> {
        let modules = web_session_modules();
        let exports = reexports();
        let mut graph = BTreeMap::new();
        for (name, path) in &modules {
            let source = production_source(path);
            let mut deps = BTreeSet::new();
            for other in modules.keys() {
                if other != name && mentions_module(&source, other) {
                    deps.insert(other.clone());
                }
            }
            for (exported, owner) in &exports {
                if owner != name && contains_identifier(&source, exported) {
                    deps.insert(owner.clone());
                }
            }
            graph.insert(name.clone(), deps);
        }
        graph
    }

    fn import_loop(graph: &BTreeMap<String, BTreeSet<String>>) -> Vec<String> {
        let mut remaining: BTreeSet<String> = graph.keys().cloned().collect();
        loop {
            let removable: Vec<String> = remaining
                .iter()
                .filter(|name| is_removable(name, graph, &remaining))
                .cloned()
                .collect();
            if removable.is_empty() {
                break;
            }
            for name in removable {
                remaining.remove(&name);
            }
        }
        remaining.into_iter().collect()
    }

    fn is_removable(
        name: &str,
        graph: &BTreeMap<String, BTreeSet<String>>,
        remaining: &BTreeSet<String>,
    ) -> bool {
        let no_deps = graph
            .get(name)
            .is_none_or(|deps| deps.iter().all(|d| !remaining.contains(d)));
        let no_dependents = !remaining
            .iter()
            .any(|other| other != name && graph.get(other).is_some_and(|deps| deps.contains(name)));
        no_deps || no_dependents
    }

    #[test]
    fn web_session_modules_do_not_import_each_other_in_a_loop() {
        let graph = import_graph();
        let remaining = import_loop(&graph);
        let remaining_set: BTreeSet<&str> = remaining.iter().map(String::as_str).collect();
        let details: Vec<String> = remaining
            .iter()
            .filter_map(|name| {
                graph.get(name).map(|deps| {
                    format!(
                        "{name} -> {}",
                        deps.iter()
                            .filter(|d| remaining_set.contains(d.as_str()))
                            .cloned()
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                })
            })
            .collect();
        assert!(
            remaining.is_empty(),
            "web_session import loop: {}",
            details.join("; ")
        );
    }

    #[test]
    fn import_graph_sees_path_modules_and_reexports() {
        let graph = import_graph();
        assert!(graph["delegate_runs"].contains("task_session_directory"));
        assert!(graph["task_session_spawn"].contains("task_session"));
    }

    #[test]
    fn import_graph_matches_whole_module_names() {
        assert!(!mentions_module("foo_protocol::x", "protocol"));
        assert!(mentions_module("super::protocol::x", "protocol"));
    }

    #[test]
    fn import_loop_finds_a_loop() {
        let mut graph = BTreeMap::new();
        graph.insert("a".to_string(), BTreeSet::from(["b".to_string()]));
        graph.insert("b".to_string(), BTreeSet::from(["c".to_string()]));
        graph.insert(
            "c".to_string(),
            BTreeSet::from(["a".to_string(), "e".to_string()]),
        );
        graph.insert("d".to_string(), BTreeSet::from(["a".to_string()]));
        graph.insert("e".to_string(), BTreeSet::new());
        assert_eq!(
            import_loop(&graph),
            vec!["a".to_string(), "b".to_string(), "c".to_string()]
        );
    }
}
