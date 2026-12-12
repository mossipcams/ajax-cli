use super::CommandContext;
use crate::{
    adapters::{
        acp_adapter_packages, rpc_harness_programs, sdk_harness_programs, DoctorEnvironment,
        REQUIRED_DOCTOR_TOOLS,
    },
    output::{DoctorCheck, DoctorResponse},
    registry::Registry,
};
use std::collections::BTreeSet;

fn agent_label(client: crate::models::AgentClient) -> &'static str {
    match client {
        crate::models::AgentClient::Claude => "claude",
        crate::models::AgentClient::Codex => "codex",
        crate::models::AgentClient::Cursor => "cursor",
        crate::models::AgentClient::Pi => "pi",
        crate::models::AgentClient::Other => "other",
    }
}

fn check(
    name: String,
    ok: bool,
    done: impl Into<String>,
    missing: impl Into<String>,
) -> DoctorCheck {
    DoctorCheck {
        name,
        ok,
        message: if ok { done.into() } else { missing.into() },
    }
}

pub fn doctor<R: Registry>(context: &CommandContext<R>) -> DoctorResponse {
    doctor_with_environment(context, &DoctorEnvironment::from_path())
}

pub fn doctor_with_environment<R: Registry>(
    context: &CommandContext<R>,
    environment: &DoctorEnvironment,
) -> DoctorResponse {
    let mut checks = vec![
        DoctorCheck {
            name: "config".to_string(),
            ok: true,
            message: format!("{} repo(s) configured", context.config.repos.len()),
        },
        DoctorCheck {
            name: "registry".to_string(),
            ok: true,
            message: format!("{} task(s) tracked", context.registry.list_tasks().len()),
        },
    ];

    for tool in REQUIRED_DOCTOR_TOOLS {
        checks.push(check(
            format!("tool:{tool}"),
            environment.has_tool(tool),
            "available",
            "not found on PATH",
        ));
    }
    for (client, program, package) in acp_adapter_packages() {
        checks.push(check(
            format!("acp:{}", agent_label(client)),
            environment.has_tool(program),
            format!("{program} available"),
            format!("{program} not found on PATH — npm install -g {package}"),
        ));
    }
    for (prefix, programs) in [
        ("rpc", rpc_harness_programs()),
        ("sdk", sdk_harness_programs()),
    ] {
        for (client, program, hint) in programs {
            checks.push(check(
                format!("{prefix}:{}", agent_label(client)),
                environment.has_tool(program),
                format!("{program} available"),
                format!("{program} not found on PATH — {hint}"),
            ));
        }
    }
    checks.push(repo_name_check(context));
    for repo in &context.config.repos {
        checks.push(check(
            format!("repo:{}:path", repo.name),
            environment.path_exists(&repo.path),
            format!("path exists: {}", repo.path.display()),
            format!("path missing: {}", repo.path.display()),
        ));

        let has_test_command = context
            .config
            .test_commands
            .iter()
            .any(|test_command| test_command.repo == repo.name);
        checks.push(check(
            format!("repo:{}:test-command", repo.name),
            has_test_command,
            "test command configured",
            "no test command configured",
        ));
    }

    DoctorResponse { checks }
}

fn repo_name_check<R: Registry>(context: &CommandContext<R>) -> DoctorCheck {
    let mut seen = BTreeSet::new();
    let mut duplicates = BTreeSet::new();

    for repo in &context.config.repos {
        if !seen.insert(repo.name.as_str()) {
            duplicates.insert(repo.name.as_str());
        }
    }

    let duplicate = duplicates.first();
    check(
        "config:repo-names".to_string(),
        duplicate.is_none(),
        "repo names unique",
        duplicate.map_or_else(String::new, |name| format!("duplicate repo name: {name}")),
    )
}
