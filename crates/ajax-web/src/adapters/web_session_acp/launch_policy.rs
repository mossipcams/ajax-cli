use agent_client_protocol::v1::schema::{
    PermissionOption, PermissionOptionKind, RequestPermissionOutcome, SelectedPermissionOutcome,
    SessionConfigKind, SessionConfigOption, ToolKind,
};

use super::config_options::{mode_option, select_value_advertised};
use crate::adapters::delegate_channel::ACCESS_ENV;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LaunchPolicy {
    pub read_only: bool,
}

impl LaunchPolicy {
    pub(crate) fn new(read_only: bool) -> Self {
        Self { read_only }
    }
    pub(crate) fn env(&self) -> Vec<(String, String)> {
        if !self.read_only {
            return Vec::new();
        }
        vec![
            (ACCESS_ENV.to_string(), "read-only".to_string()),
            ("INITIAL_AGENT_MODE".to_string(), "read-only".to_string()),
        ]
    }
}

pub(crate) const ACP_READ_ONLY_MODE_VALUE: &str = "read-only";

pub(crate) const READ_ONLY_MODE_UNAVAILABLE: &str = "read-only mode unavailable for delegate child";

pub(crate) const CLAUDE_ALLOWED_TOOLS: &[&str] = &[
    "Read",
    "Grep",
    "Glob",
    "LS",
    "WebFetch",
    "WebSearch",
    "TodoWrite",
];

pub(crate) const CLAUDE_DISALLOWED_TOOLS: &[&str] = &[
    "Edit",
    "Write",
    "MultiEdit",
    "NotebookEdit",
    "Bash",
    "BashOutput",
    "KillShell",
    "Task",
];

pub(crate) const PI_READ_ONLY_ARGS: [&str; 3] = ["--tools", "read,grep,find,ls", "--no-mcp"];

pub(crate) const CURSOR_READ_ONLY_MODE: &str = "plan";

pub(crate) fn acp_tool_allowed(read_only: bool, kind: Option<ToolKind>) -> bool {
    !read_only
        || matches!(
            kind,
            Some(ToolKind::Read)
                | Some(ToolKind::Search)
                | Some(ToolKind::Think)
                | Some(ToolKind::Fetch)
        )
}

pub(crate) fn preferred_read_only_permission_config(
    config_options: Option<&[SessionConfigOption]>,
) -> Option<(String, &'static str)> {
    let option = mode_option(config_options?)?;
    let SessionConfigKind::Select(select) = &option.kind else {
        return None;
    };
    let value = [ACP_READ_ONLY_MODE_VALUE]
        .iter()
        .find(|&&value| select_value_advertised(select, value))?;
    (select.current_value.0.as_ref() != *value).then_some((option.id.0.to_string(), *value))
}

pub(crate) fn permission_outcome(
    options: &[PermissionOption],
    approved: bool,
    read_only: bool,
) -> RequestPermissionOutcome {
    let selected = if approved {
        if read_only {
            options
                .iter()
                .find(|option| option.kind == PermissionOptionKind::AllowOnce)
                .or_else(|| {
                    options.iter().find(|option| {
                        matches!(
                            option.kind,
                            PermissionOptionKind::RejectOnce | PermissionOptionKind::RejectAlways
                        )
                    })
                })
        } else {
            [
                PermissionOptionKind::AllowAlways,
                PermissionOptionKind::AllowOnce,
            ]
            .into_iter()
            .find_map(|kind| options.iter().find(|option| option.kind == kind))
        }
    } else {
        options.iter().find(|option| {
            matches!(
                option.kind,
                PermissionOptionKind::RejectOnce | PermissionOptionKind::RejectAlways
            )
        })
    };
    selected
        .map(|option| {
            RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(
                option.option_id.clone(),
            ))
        })
        .unwrap_or(RequestPermissionOutcome::Cancelled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_client_protocol::v1::schema::{
        PermissionOptionId, SessionConfigOptionCategory, SessionConfigSelectOption,
    };

    fn option(id: &str, kind: PermissionOptionKind) -> PermissionOption {
        PermissionOption::new(PermissionOptionId::new(id), "label", kind)
    }

    fn selects(outcome: RequestPermissionOutcome, id: &str) -> bool {
        matches!(
            outcome,
            RequestPermissionOutcome::Selected(selected)
                if selected.option_id == PermissionOptionId::new(id)
        )
    }

    fn mode_option(values: &[&'static str], current: &'static str) -> SessionConfigOption {
        SessionConfigOption::select(
            "mode",
            "Mode",
            current,
            values
                .iter()
                .map(|value| SessionConfigSelectOption::new(value.to_string(), value.to_string()))
                .collect::<Vec<_>>(),
        )
        .category(SessionConfigOptionCategory::Mode)
    }

    #[test]
    fn every_read_only_rule_is_pinned() {
        let env_rows = [
            (LaunchPolicy { read_only: false }, Vec::new()),
            (
                LaunchPolicy { read_only: true },
                vec![
                    (ACCESS_ENV.to_string(), "read-only".to_string()),
                    ("INITIAL_AGENT_MODE".to_string(), "read-only".to_string()),
                ],
            ),
        ];
        for (policy, expected) in env_rows {
            assert_eq!(policy.env(), expected, "policy={policy:?}");
        }

        let tool_rows = [
            (false, None, true),
            (true, None, false),
            (true, Some(ToolKind::Read), true),
            (true, Some(ToolKind::Search), true),
            (true, Some(ToolKind::Think), true),
            (true, Some(ToolKind::Fetch), true),
            (true, Some(ToolKind::Edit), false),
            (true, Some(ToolKind::Delete), false),
            (true, Some(ToolKind::Move), false),
            (true, Some(ToolKind::Execute), false),
            (true, Some(ToolKind::SwitchMode), false),
            (true, Some(ToolKind::Other), false),
        ];
        for (read_only, kind, allowed) in tool_rows {
            assert_eq!(
                acp_tool_allowed(read_only, kind),
                allowed,
                "read_only={read_only} kind={kind:?}"
            );
        }

        let both = [
            option("allow-once", PermissionOptionKind::AllowOnce),
            option("allow-always", PermissionOptionKind::AllowAlways),
        ];
        assert!(selects(permission_outcome(&both, true, true), "allow-once"));
        assert!(selects(
            permission_outcome(&both, true, false),
            "allow-always"
        ));
        assert!(matches!(
            permission_outcome(&both[..1], false, true),
            RequestPermissionOutcome::Cancelled
        ));
        let reject = [option("reject", PermissionOptionKind::RejectOnce)];
        assert!(selects(permission_outcome(&reject, false, true), "reject"));

        let config_rows = [
            (vec!["agent", "read-only"], "agent", Some("read-only")),
            (vec!["agent"], "agent", None),
            (vec!["read-only"], "read-only", None),
        ];
        for (values, current, expected) in config_rows {
            let options = [mode_option(&values, current)];
            let picked = preferred_read_only_permission_config(Some(&options));
            assert_eq!(
                picked.as_ref().map(|(id, value)| (id.as_str(), *value)),
                expected.map(|value| ("mode", value)),
                "values={values:?} current={current}"
            );
        }
        assert_eq!(preferred_read_only_permission_config(None), None);

        assert!(CLAUDE_ALLOWED_TOOLS.contains(&"Read"));
        for tool in CLAUDE_DISALLOWED_TOOLS {
            assert!(
                !CLAUDE_ALLOWED_TOOLS.contains(tool),
                "{tool} is both allowed and disallowed"
            );
        }
        for tool in ["Task", "Bash", "Write", "Edit"] {
            assert!(CLAUDE_DISALLOWED_TOOLS.contains(&tool), "{tool} disallowed");
        }

        assert_eq!(
            PI_READ_ONLY_ARGS,
            ["--tools", "read,grep,find,ls", "--no-mcp"]
        );
        assert_eq!(CURSOR_READ_ONLY_MODE, "plan");
        assert_eq!(ACP_READ_ONLY_MODE_VALUE, "read-only");
    }
}
