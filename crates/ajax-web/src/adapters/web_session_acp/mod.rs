mod acp_adopted;
mod acp_launch;
mod agent_event;
mod apply_model;
mod available_command_descriptors;
mod catalog;
mod claude_sdk_client;
mod claude_sdk_map;
mod claude_sdk_spawn;
mod client;
mod config_model;
mod config_option_descriptors;
mod config_options;
mod cursor_login;
mod cursor_sdk_client;
mod cursor_sdk_map;
mod cursor_sdk_spawn;
mod jsonl_process;
mod launch_policy;
mod native_prompt;
mod pi_rpc_client;
mod pi_rpc_handshake;
mod pi_rpc_map;
pub(crate) mod process_group;
mod prompt_capability_descriptors;
mod rpc_client;
mod rpc_handshake;
mod rpc_session;
mod sdk_connection;
mod sdk_elicitation;
mod session_client;

pub use available_command_descriptors::{
    available_command_descriptors, AvailableCommandDescriptor,
};
pub use config_model::{
    acp_options, descriptors_from_neutral, neutral_options, persisted_model_id,
    triggers_model_persist, NeutralConfigCategory, NeutralConfigChoice, NeutralConfigKind,
    NeutralConfigOption,
};
pub use config_option_descriptors::{config_option_descriptors, ConfigOptionDescriptor};
pub use config_options::{
    applied_model_id_for_persist, is_unspecified_model, option_triggers_model_persist,
    wire_value_to_session_value, SessionConfigValue,
};
pub use prompt_capability_descriptors::{prompt_capability_descriptor, PromptCapabilityDescriptor};

#[cfg(test)]
mod acp_adopted_tests;
#[cfg(test)]
mod agent_event_tests;
#[cfg(test)]
mod apply_model_tests;

#[cfg(test)]
mod claude_sidecar_tests;

#[cfg(test)]
mod claude_sidecar_pdf_tests;

#[cfg(test)]
mod claude_sidecar_override_tests;
#[cfg(test)]
mod claude_sidecar_resolution_tests;

#[cfg(test)]
mod claude_sidecar_read_only_tests;
#[cfg(test)]
mod claude_sidecar_resume_tests;

#[cfg(test)]
mod claude_sdk_client_tests;

#[cfg(test)]
mod claude_sdk_hardening_tests;
#[cfg(test)]
mod claude_sdk_map_tests;
#[cfg(test)]
mod cursor_login_tests;
#[cfg(test)]
mod cursor_sdk_client_tests;
#[cfg(test)]
mod cursor_sdk_map_tests;
#[cfg(test)]
mod cursor_sdk_spawn_tests;

#[cfg(test)]
mod sdk_connection_close_tests;

#[cfg(test)]
mod client_restore_tests;

#[cfg(test)]
mod client_spawn_model_tests;

#[cfg(test)]
mod client_tests;

#[cfg(test)]
mod read_only_client_tests;

#[cfg(test)]
mod available_commands_tests;
#[cfg(test)]
mod claude_sdk_spawn_tests;

#[cfg(test)]
mod config_model_tests;

#[cfg(test)]
mod config_options_tests;

#[cfg(test)]
mod catalog_claude_sdk_tests;

#[cfg(test)]
mod catalog_pi_rpc_tests;

#[cfg(test)]
mod pi_rpc_client_options_tests;
#[cfg(test)]
mod pi_rpc_client_tests;
#[cfg(test)]
mod pi_rpc_client_usage_tests;
#[cfg(test)]
mod pi_rpc_handshake_tests;
#[cfg(test)]
mod pi_rpc_map_tests;

#[cfg(test)]
mod jsonl_process_bound_tests;
#[cfg(test)]
mod jsonl_process_container_tests;
#[cfg(test)]
mod jsonl_process_group_tests;
#[cfg(test)]
mod jsonl_process_tests;
#[cfg(test)]
mod native_prompt_tests;
#[cfg(test)]
mod rpc_session_mapper_tests;
#[cfg(test)]
mod rpc_session_tests;

#[cfg(test)]
mod rpc_session_request_tests;

#[cfg(test)]
mod client_process_group_tests;
#[cfg(test)]
mod session_client_claude_tests;
#[cfg(test)]
mod session_client_cursor_tests;
#[cfg(test)]
mod session_client_launch_tests;
#[cfg(test)]
mod session_client_pid_tests;
#[cfg(test)]
mod session_client_pin_tests;
#[cfg(test)]
mod session_client_spawn_tests;
#[cfg(test)]
mod session_client_tests;
#[cfg(test)]
mod spawn_tests;

pub(crate) use agent_event::is_limit_error_text;
pub use agent_event::{AgentEvent, NativeEvent, NativeImage};
pub use apply_model::{
    apply_config_option, apply_model_pin, desired_pin_to_apply_steps, operator_pin_satisfied,
    read_applied_model, ApplyModelOutcome,
};
pub use catalog::{read_agent_model_catalog, read_cursor_catalog_if_sdk, AgentModelCatalog};
pub use client::{
    AcpClientEvent, AcpSpawnError, AcpStdioClient, RestoreFailure, RestoreMethod, SpawnReport,
};
pub use cursor_login::{CursorCredentialStatus, CursorLogin, CursorLoginPhase};
pub use cursor_sdk_client::CursorCatalogModel;
pub(crate) use launch_policy::LaunchPolicy;
pub(crate) use sdk_connection::CancelOutcome;
pub(crate) use session_client::ADOPTED_PROMPT_REQUEST_ID;
pub use session_client::{AcpEventSource, SessionClient, SessionConfigOutcome, SessionSpawnReport};

#[cfg(test)]
pub(crate) use client::{
    set_test_acp_command, with_test_acp_extra_args, with_test_acp_program,
    with_test_handshake_timeout, with_test_restore_timeout, RESTORE_HANDSHAKE_TIMEOUT,
};
#[cfg(test)]
pub(crate) use cursor_sdk_spawn::with_test_cursor_sdk_module;

#[cfg(test)]
pub(crate) use session_client::with_test_pi_program;

#[cfg(test)]
pub(crate) use claude_sdk_spawn::with_test_claude_sdk_module;
