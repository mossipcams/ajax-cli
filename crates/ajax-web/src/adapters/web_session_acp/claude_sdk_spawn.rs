use std::path::{Path, PathBuf};

use crate::adapters::program::sandbox_enabled_for;

use super::claude_sdk_client::ClaudeSdkClient;
use super::client::{AcpSpawnError, RestoreFailure, RestoreMethod, SpawnReport};
use super::PromptCapabilityDescriptor;
const CONTAINER_SDK_MODULE: &str = "/opt/ajax/claude-agent-sdk/sdk.mjs";

pub(super) fn claude_launch(worktree: &Path) -> Result<(PathBuf, Vec<String>), AcpSpawnError> {
    claude_launch_for(sandbox_enabled_for(worktree))
}

fn claude_launch_for(sandboxed: bool) -> Result<(PathBuf, Vec<String>), AcpSpawnError> {
    if sandboxed {
        return Ok((
            PathBuf::from("node"),
            super::claude_sdk_client::sidecar_launch_args(Some(CONTAINER_SDK_MODULE)),
        ));
    }
    #[cfg(test)]
    if let Some(module) = claude_sdk_module_override() {
        return Ok((
            PathBuf::from("node"),
            vec![
                format!(
                    "{}/sidecar/claude_sdk_sidecar.mjs",
                    env!("CARGO_MANIFEST_DIR")
                ),
                "--sdk-module".to_string(),
                module.to_string_lossy().into_owned(),
            ],
        ));
    }
    let program = crate::adapters::program::resolve_program("node").ok_or_else(|| {
        AcpSpawnError::Message("node is not installed - install Node.js 20 or newer".to_string())
    })?;
    let root = crate::adapters::program::global_npm_root().ok_or_else(|| {
        AcpSpawnError::Message(
            "no loadable claude-agent-sdk module: npm root -g failed - npm install -g @anthropic-ai/claude-agent-sdk".into(),
        )
    })?;
    let module = sdk_module_from_npm_root(&root).ok_or_else(|| {
        AcpSpawnError::Message(format!(
            "no loadable claude-agent-sdk module under {} - npm install -g @anthropic-ai/claude-agent-sdk",
            root.display()
        ))
    })?;
    Ok((
        program,
        super::claude_sdk_client::sidecar_launch_args(Some(&module.to_string_lossy())),
    ))
}

pub(super) fn sdk_module_from_npm_root(root: &Path) -> Option<PathBuf> {
    const DIRECT: &[&str] = &["@anthropic-ai", "claude-agent-sdk", "sdk.mjs"];
    const NESTED: &[&str] = &[
        "@agentclientprotocol",
        "claude-agent-acp",
        "node_modules",
        "@anthropic-ai",
        "claude-agent-sdk",
        "sdk.mjs",
    ];
    for parts in [DIRECT, NESTED] {
        let mut path = root.to_path_buf();
        for part in parts.iter().copied() {
            path.push(part);
        }
        if path.is_file() {
            return Some(path);
        }
    }
    None
}
#[cfg(test)]
pub(super) fn spawn_claude_sdk(
    worktree_path: &Path,
    operator_pin: &str,
    resume_session_id: Option<&str>,
) -> Result<(ClaudeSdkClient, SpawnReport<super::NeutralConfigOption>), AcpSpawnError> {
    spawn_claude_sdk_policy(
        worktree_path,
        operator_pin,
        resume_session_id,
        super::launch_policy::LaunchPolicy::default(),
    )
}

pub(super) fn spawn_claude_sdk_policy(
    worktree_path: &Path,
    operator_pin: &str,
    resume_session_id: Option<&str>,
    policy: super::launch_policy::LaunchPolicy,
) -> Result<(ClaudeSdkClient, SpawnReport<super::NeutralConfigOption>), AcpSpawnError> {
    let (program, args) = claude_launch(worktree_path)?;
    let client = ClaudeSdkClient::spawn_policy(
        &program,
        &args,
        worktree_path,
        None,
        resume_session_id,
        super::client::HANDSHAKE_TIMEOUT,
        policy,
    )
    .map_err(|text| {
        if let Some(id) = resume_session_id {
            if text.contains("session not found") || text.contains("resumed a different session") {
                return AcpSpawnError::Restore(RestoreFailure::Rejected {
                    session_id: id.to_string(),
                    method: RestoreMethod::Resume,
                    reason: text,
                });
            }
        }
        if text.contains("no loadable claude-agent-sdk module")
            && !text.contains("npm install -g @anthropic-ai/claude-agent-sdk")
        {
            return AcpSpawnError::Message(format!(
                "{text} - npm install -g @anthropic-ai/claude-agent-sdk"
            ));
        }
        AcpSpawnError::Message(text)
    })?;

    let model_apply_error = apply_pin_to_claude(&client, operator_pin);

    let report = SpawnReport::<super::NeutralConfigOption> {
        load_session_advertised: true,
        restore_advertised: true,
        close_advertised: false,
        resumed: resume_session_id.is_some(),
        applied_model: client.applied_model(),
        model_apply_error,
        config_options: Some(client.config_options()),
        prompt_capabilities: PromptCapabilityDescriptor {
            image: true,
            embedded_context: true,
        },
    };

    Ok((client, report))
}

pub(super) fn apply_pin_to_claude(client: &ClaudeSdkClient, pin: &str) -> Option<String> {
    let selection = ajax_core::adapters::parse_model_selection(pin)?;
    let mut first_error = None;
    if !super::is_unspecified_model(Some(&selection.model)) {
        if let Err(err) = client.set_model(&selection.model) {
            first_error.get_or_insert(err);
        }
    }
    for (id, value) in &selection.options {
        if id == "effort" {
            if let Err(err) = client.set_effort(value) {
                first_error.get_or_insert(err);
            }
        }
    }
    first_error
}

#[cfg(test)]
static TEST_CLAUDE_SDK_MODULE: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

#[cfg(test)]
pub(super) fn claude_sdk_module_override() -> Option<PathBuf> {
    TEST_CLAUDE_SDK_MODULE.lock().unwrap().clone()
}

#[cfg(test)]
pub(crate) fn with_test_claude_sdk_module<F, R>(sdk_module: &Path, f: F) -> R
where
    F: FnOnce() -> R,
{
    *TEST_CLAUDE_SDK_MODULE.lock().unwrap() = Some(sdk_module.to_path_buf());
    let result = f();
    *TEST_CLAUDE_SDK_MODULE.lock().unwrap() = None;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sandboxed_claude_sidecar_runs_bare_node_against_the_image_sdk() {
        let (program, args) = claude_launch_for(true).expect("docker launch needs no host sdk");

        assert_eq!(program, PathBuf::from("node"));
        assert!(args.ends_with(&[
            "--".to_string(),
            "--sdk-module".to_string(),
            CONTAINER_SDK_MODULE.to_string(),
        ]));
    }

    #[test]
    fn an_unsandboxed_task_launches_the_host_sdk_and_skips_the_docker_wrap() {
        use crate::adapters::program::{
            sandboxed_program, with_test_sandbox, with_test_unsandboxed, TEST_DOCKER,
        };

        let host_module = Path::new("/ajax-test-sdk/sdk.mjs");
        let unsandboxed = Path::new("/ajax-test-worktrees/unsandboxed");
        let sandboxed = Path::new("/ajax-test-worktrees/sandboxed");
        with_test_sandbox(true, || {
            with_test_unsandboxed(unsandboxed, || {
                with_test_claude_sdk_module(host_module, || {
                    let (program, args) = claude_launch(unsandboxed).expect("native launch");
                    assert!(args.contains(&host_module.to_string_lossy().into_owned()));
                    assert!(!args.contains(&CONTAINER_SDK_MODULE.to_string()));
                    let (launched, _) = sandboxed_program(&program, &args, unsandboxed, &[])
                        .expect("native launch needs no wrap");
                    assert_eq!(launched, program);

                    let (program, args) = claude_launch(sandboxed).expect("sandboxed launch");
                    assert!(args.contains(&CONTAINER_SDK_MODULE.to_string()));
                    let (launched, _) = sandboxed_program(&program, &args, sandboxed, &[])
                        .expect("sandboxed launch is wrapped");
                    assert_eq!(launched, PathBuf::from(TEST_DOCKER));
                })
            })
        });
    }
}
