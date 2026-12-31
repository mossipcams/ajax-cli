mod acp_drain;
mod acp_execution_map;
mod acp_map;
mod acp_slot;
mod acp_usage;
mod agent_slot;
mod background_jobs;
#[path = "../ci_agent_delivery.rs"]
mod ci_agent_delivery;
mod delegate_run_store;
#[path = "../delegate_runs.rs"]
mod delegate_runs;
mod execution_ownership;
mod headless_dispatch;
mod last_reply;
pub(crate) use headless_dispatch::{run_all as run_headless_dispatch, HeadlessTarget};
pub(crate) use last_reply::attach_last_replies_to_cockpit;
pub(crate) mod model_change;

pub mod native_map;
mod normalize;
mod orphan_sweep;
mod os_process;
mod output_content;
mod prepare_session;
mod process_identity;
mod process_tree;
mod prompt_content;
mod prompt_queue;
mod protocol;
mod replay;
mod session_activity;
mod session_cleanup;
mod session_error;
mod session_evidence;
mod session_storage;
mod shim_adoption;
mod startup_recovery;
mod task_pane_agent;
mod task_session;
mod task_session_actor;
mod task_session_adopt;
mod task_session_answers;
mod task_session_child;
mod task_session_commit;
mod task_session_directory;
mod task_session_exit;
mod task_session_outbound;
mod task_session_pump;
mod task_session_replacement;
mod task_session_restart;
mod task_session_spawn;
mod transcript;
mod unsent_prompt;
mod ws_bridge;

pub use prepare_session::prepare_task_session;

pub use acp_map::{map_acp_client_request, map_acp_session_notification, map_acp_session_update};
pub(crate) use ci_agent_delivery::{deliver as deliver_agent_notification, deliver_remediation};
#[cfg(test)]
pub(crate) use delegate_runs::fixtures as delegate_run_fixtures;
pub(crate) use delegate_runs::{
    activity_target as delegate_activity_target, apply_checked as apply_delegate_run_checked,
    attach_delegates_to_cockpit, cancel as cancel_delegate_run, delegate_routes,
    discard as discard_delegate_run, isolation::active_worktree_keys, list as list_delegate_runs,
    native_api_fields, parse_spawn, resume as resume_delegate_runs, retry as retry_delegate_run,
    runs_for_details, send as send_delegate_run, spawn as spawn_delegate_run,
    status as delegate_run_status, wait as wait_delegate_run, ParentTask,
};
pub(crate) use execution_ownership::HEARTBEAT_EVERY;
pub use protocol::{
    parse_client_cursor, parse_tail_snapshot_flag, SessionEventEnvelope, SessionSnapshot,
    SESSION_PROTOCOL_VERSION,
};
pub(crate) use session_activity::{
    record_session_activity, SessionActivity, SessionActivityReporter,
};
pub(crate) use session_cleanup::owned_session_handles;
pub(crate) use session_error::SessionError;
pub use session_storage::SessionStorage;
pub(crate) use task_session_adopt::adoptable_handles;
pub(crate) use task_session_directory::TaskSessionDirectory;
pub(crate) use task_session_directory::{apply_client_message, ApplyClientMessageOutcome};
pub(crate) use ws_bridge::bridge_task_session_socket;

use ajax_core::{adapters::acp_launch_for_agent, models::AgentClient};

use crate::adapters::web_session_acp::is_unspecified_model;
use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, path::PathBuf, sync::Arc};

pub(crate) type PersistSessionModel = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;
pub(crate) type ReportSessionActivity = Arc<dyn Fn(&str, SessionActivity) -> bool + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum SessionClientMessage {
    #[serde(rename = "prompt")]
    Prompt {
        text: String,
        #[serde(default, rename = "contentBlocks")]
        content_blocks: Vec<prompt_content::PromptContentBlockWire>,
        #[serde(rename = "clientMessageId")]
        client_message_id: String,
    },
    #[serde(rename = "cancel")]
    Cancel {
        #[serde(default, rename = "keepQueue")]
        keep_queue: bool,
    },
    #[serde(rename = "set_config_option")]
    SetConfigOption {
        #[serde(rename = "configId")]
        config_id: String,
        value: crate::adapters::web_session_acp::SessionConfigValue,
    },
    #[serde(rename = "permission")]
    Permission {
        #[serde(rename = "requestId")]
        request_id: String,
        approved: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    #[serde(rename = "elicitation")]
    Elicitation {
        #[serde(rename = "requestId")]
        request_id: String,
        action: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content: Option<serde_json::Value>,
    },
    #[serde(rename = "clear")]
    Clear,
    #[serde(rename = "restart")]
    Restart,
    #[serde(rename = "retry_restore")]
    RetryRestore,
    #[serde(rename = "start_fresh")]
    StartFresh,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum SessionServerEvent {
    #[serde(rename = "ready")]
    Ready {
        #[serde(default = "default_session_model")]
        model: String,
        #[serde(default)]
        busy: bool,
    },
    #[serde(rename = "message")]
    Message {
        role: String,
        text: String,
        #[serde(
            default,
            rename = "contentBlocks",
            skip_serializing_if = "Vec::is_empty"
        )]
        content_blocks: Vec<output_content::OutputContentBlockWire>,
        #[serde(rename = "itemId", default)]
        item_id: String,
        #[serde(rename = "messageId", default, skip_serializing_if = "Option::is_none")]
        message_id: Option<String>,
        #[serde(rename = "atMs", default, skip_serializing_if = "Option::is_none")]
        at_ms: Option<i64>,
    },
    #[serde(rename = "prompt_accepted")]
    PromptAccepted {
        #[serde(rename = "clientMessageId")]
        client_message_id: String,
    },
    #[serde(rename = "artifact")]
    Artifact {
        kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<String>,
    },
    #[serde(rename = "permission_request")]
    PermissionRequest {
        #[serde(rename = "requestId")]
        request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    #[serde(rename = "permission_resolved")]
    PermissionResolved {
        #[serde(rename = "requestId")]
        request_id: String,
        approved: bool,
    },
    #[serde(rename = "elicitation_request")]
    ElicitationRequest {
        #[serde(rename = "requestId")]
        request_id: String,
        message: String,
        schema: serde_json::Value,
    },
    #[serde(rename = "elicitation_resolved")]
    ElicitationResolved {
        #[serde(rename = "requestId")]
        request_id: String,
        action: String,
    },
    #[serde(rename = "tool_call")]
    ToolCall {
        #[serde(rename = "callId")]
        call_id: String,
        title: String,
        kind: String,
        status: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        locations: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        content: Vec<ToolContent>,
    },
    #[serde(rename = "plan")]
    Plan { entries: Vec<PlanEntry> },
    #[serde(rename = "usage")]
    Usage { used: u64, size: u64 },
    #[serde(rename = "usage_reset")]
    UsageReset,
    #[serde(rename = "turn_usage")]
    TurnUsage {
        #[serde(rename = "requestId", default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(
            rename = "inputTokens",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        input_tokens: Option<u64>,
        #[serde(
            rename = "outputTokens",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        output_tokens: Option<u64>,
        #[serde(
            rename = "cacheReadTokens",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        cache_read_tokens: Option<u64>,
        #[serde(
            rename = "cacheWriteTokens",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        cache_write_tokens: Option<u64>,
        #[serde(
            rename = "totalTokens",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        total_tokens: Option<u64>,
    },
    #[serde(rename = "status")]
    Status {
        state: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    #[serde(rename = "turn_end")]
    TurnEnd {
        #[serde(
            rename = "stopReason",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        stop_reason: Option<String>,
    },
    #[serde(rename = "error")]
    Error { message: String },
}

fn wall_clock_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn default_session_model() -> String {
    "auto".to_string()
}

fn harness_default_model(agent: AgentClient) -> Option<&'static str> {
    acp_launch_for_agent(agent).and_then(|launch| launch.default_model)
}

pub fn normalize_session_model(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(default_session_model());
    }
    if ajax_core::adapters::parse_model_selection(trimmed).is_none() {
        return Err("model id must not contain whitespace or exceed 128 chars".to_string());
    }
    Ok(trimmed.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanEntry {
    pub content: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ToolContent {
    #[serde(rename = "text")]
    Text { text: String },
    #[serde(rename = "diff")]
    Diff {
        path: String,
        #[serde(rename = "oldText", default, skip_serializing_if = "Option::is_none")]
        old_text: Option<String>,
        #[serde(rename = "newText")]
        new_text: String,
    },
    #[serde(rename = "image")]
    Image {
        #[serde(rename = "mimeType")]
        mime_type: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uri: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data: Option<String>,
    },
    #[serde(rename = "resource_link")]
    ResourceLink {
        name: String,
        uri: String,
        #[serde(default, rename = "mimeType", skip_serializing_if = "Option::is_none")]
        mime_type: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
    },
    #[serde(rename = "resource")]
    Resource {
        uri: String,
        #[serde(default, rename = "mimeType", skip_serializing_if = "Option::is_none")]
        mime_type: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blob: Option<String>,
    },
}

pub const MAX_QUEUED_PROMPTS: usize = 8;

#[derive(Debug, Clone)]
pub struct QueuedPrompt {
    pub client_message_id: String,
    pub transcript_text: String,
    pub prompt_text: String,
    pub wire_blocks: Vec<prompt_content::PromptContentBlockWire>,
    pub blocks: Vec<agent_client_protocol::v1::schema::ContentBlock>,
}

pub fn clear_prompt_queue(queued: &mut VecDeque<QueuedPrompt>) {
    queued.clear();
}

pub fn apply_cancel_to_queue(queued: &mut VecDeque<QueuedPrompt>, keep_queue: bool) {
    if !keep_queue {
        clear_prompt_queue(queued);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionAttachPlan {
    pub qualified_handle: String,
    pub worktree_path: PathBuf,
    pub model: String,
    pub agent: AgentClient,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionRouteError {
    TaskNotFound,
    WorktreeMissing,
    NotOrchestrationChat,
    PromotionNotSaved,
}

#[cfg(test)]
mod execution_ownership_tests;

#[cfg(test)]
mod orphan_sweep_tests;

#[cfg(test)]
mod background_jobs_tests;

#[cfg(test)]
mod background_jobs_live_tests;

#[cfg(test)]
mod process_identity_tests;

#[cfg(test)]
mod process_tree_tests;

#[cfg(test)]
mod session_activity_directory_tests;

#[cfg(test)]
mod native_map_tests;

#[cfg(test)]
mod normalize_tests;

#[cfg(test)]
mod protocol_tests;

#[cfg(test)]
mod replay_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod fake_acp_tests;

#[cfg(test)]
mod pi_startup_notice_tests;
#[cfg(test)]
mod stop_escalation_tests;
#[cfg(test)]
mod task_session_adopt_tests;
#[cfg(test)]
mod task_session_restore_tests;
#[cfg(test)]
mod task_session_unprompted_turn_tests;

#[cfg(test)]
mod task_session_tests;

#[cfg(test)]
mod task_session_reliability_tests;

#[cfg(test)]
mod prompt_ack_tests;

#[cfg(test)]
mod task_session_durability_tests;

#[cfg(test)]
mod task_session_commit_tests;

#[cfg(test)]
mod task_session_child_tests;

#[cfg(test)]
mod task_session_phase2_tests;

#[cfg(test)]
mod task_session_swap_matrix_tests;

#[cfg(test)]
mod task_session_idle_eviction_tests;

#[cfg(test)]
mod task_session_restart_tests;

#[cfg(test)]
mod transcript_tests;

#[cfg(test)]
mod transcript_backlog_tests;

#[cfg(test)]
mod available_commands_tests;
#[cfg(test)]
mod elicitation_tests;
#[cfg(test)]
mod output_content_tests;
#[cfg(test)]
mod prompt_capabilities_tests;
#[cfg(test)]
mod prompt_content_tests;
#[cfg(test)]
mod session_info_tests;

#[cfg(test)]
mod acp_drain_tests;

#[cfg(test)]
mod acp_usage_tests;

#[cfg(test)]
mod harness_contract_tests;

#[cfg(test)]
mod live_harness_tests;

#[cfg(test)]
mod host_crash_tests;

#[cfg(test)]
mod headless_dispatch_tests;
#[cfg(test)]
mod native_diff_tests;

#[cfg(test)]
mod pi_dialog_tests;

#[cfg(test)]
mod claude_elicitation_tests;

#[cfg(test)]
mod ws_bridge_tests;

#[cfg(test)]
mod ws_bridge_tail_tests;

#[cfg(test)]
mod session_cleanup_tests;

#[cfg(test)]
mod session_close_tests;

#[cfg(test)]
mod agent_install_reset_tests;

#[cfg(test)]
mod startup_recovery_tests;

#[cfg(test)]
pub(crate) mod test_support;
