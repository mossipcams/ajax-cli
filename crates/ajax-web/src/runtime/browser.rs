use std::collections::HashSet;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use ajax_browser::{BrowserConfig, BrowserHub, McpTokens};

use crate::adapters::web_session_acp::{install_browser_mcp, merge_pi_mcp_entry};
use crate::slices::web_session::{set_browser_help_hook, submit_chat_prompt};

use super::state::WebAppState;
use super::RuntimeBridge;
use ajax_core::adapters::CommandRunner;
use ajax_core::registry::Registry;

pub(crate) const GLOBAL_BROWSER_HANDLE: &str = "@global";

const BROWSER_CHAT_HANDLES: [&str; 4] = [
    "@browser:claude",
    "@browser:codex",
    "@browser:cursor",
    "@browser:pi",
];

type Resolve = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;
type QueueBrowserPrompt = Arc<dyn Fn(String, String, String) + Send + Sync>;

static LAST_BROWSER_CHAT_HANDLE: Mutex<Option<String>> = Mutex::new(None);

pub(crate) fn browser_chat_dir(state_dir: &Path) -> PathBuf {
    state_dir.join("browser-chat")
}

pub(crate) fn set_last_browser_chat_handle(handle: &str) {
    if !BROWSER_CHAT_HANDLES.contains(&handle) {
        return;
    }
    if let Ok(mut guard) = LAST_BROWSER_CHAT_HANDLE.lock() {
        *guard = Some(handle.to_string());
    }
}

fn last_browser_chat_handle() -> Option<String> {
    LAST_BROWSER_CHAT_HANDLE
        .lock()
        .ok()
        .and_then(|guard| guard.clone())
}

fn help_delivery_handle(handle: &str) -> Option<String> {
    if handle == GLOBAL_BROWSER_HANDLE {
        return last_browser_chat_handle();
    }
    Some(handle.to_string())
}

fn is_browser_chat_prompt_handle(handle: &str) -> bool {
    handle.starts_with("@browser:")
}

struct BrowserRuntime {
    hub: BrowserHub,
    pub(crate) tokens: McpTokens,
    help_active: Mutex<HashSet<String>>,
}

static BROWSER: OnceLock<BrowserRuntime> = OnceLock::new();
static BROWSER_PROMPT_QUEUE: OnceLock<QueueBrowserPrompt> = OnceLock::new();

fn profile_dir(state_dir: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("ajax")
                .join("browser-profile");
        }
    }
    state_dir.join("browser-profile")
}

fn chrome_path() -> Option<PathBuf> {
    std::env::var_os("AJAX_BROWSER_CHROME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

async fn browser_runtime(state_dir: &Path) -> Result<&'static BrowserRuntime, String> {
    if let Some(existing) = BROWSER.get() {
        return Ok(existing);
    }

    let tokens = McpTokens::load_or_create(state_dir).map_err(|err| err.to_string())?;
    let config = BrowserConfig {
        chrome_path: chrome_path(),
        profile_dir: profile_dir(state_dir),
        extra_args: Vec::new(),
        tabs_file: Some(state_dir.join("browser-tabs.json")),
        settings_file: Some(state_dir.join("browser-settings.json")),
    };

    let hub = BrowserHub::new(config)
        .await
        .map_err(|err| err.to_string())?;

    let _ = BROWSER.set(BrowserRuntime {
        hub,
        tokens,
        help_active: Mutex::new(HashSet::new()),
    });
    BROWSER
        .get()
        .ok_or_else(|| "browser runtime unavailable".to_string())
}

fn resolve_mcp_port(env_value: Option<&str>) -> u16 {
    env_value
        .and_then(|value| value.trim().parse::<u16>().ok())
        .unwrap_or(8797)
}

fn unix_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos())
}

fn install_prompt_queue<C, B>(state: &WebAppState<C, B>)
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    let state = state.clone();
    let queue: QueueBrowserPrompt = Arc::new(move |handle, client_message_id, text| {
        let state = state.clone();
        tokio::spawn(async move {
            let Some(delivery) = help_delivery_handle(&handle) else {
                tracing::warn!(handle = %handle, "browser help prompt: no browser chat attached");
                return;
            };
            let directory = Arc::clone(&state.task_session_directory);
            if is_browser_chat_prompt_handle(&delivery) {
                if let Err(error) = directory
                    .submit_prompt_with_id(&delivery, client_message_id, text, Vec::new())
                    .await
                {
                    tracing::warn!(handle = %delivery, error = %error, "browser help prompt failed");
                }
                return;
            }
            let task = {
                let guard = state.shared();
                guard
                    .context
                    .registry
                    .list_tasks()
                    .into_iter()
                    .find(|task| task.qualified_handle() == delivery)
                    .cloned()
            };
            let Some(task) = task else {
                tracing::warn!(handle = %delivery, "browser help prompt: task not found");
                return;
            };
            if let Err(error) = submit_chat_prompt(&directory, &task, client_message_id, text).await
            {
                tracing::warn!(handle = %delivery, error = %error, "browser help prompt failed");
            }
        });
    });
    let _ = BROWSER_PROMPT_QUEUE.set(queue);
}

fn queue_browser_help_prompt(handle: &str, text: &str) {
    let Some(queue) = BROWSER_PROMPT_QUEUE.get() else {
        tracing::warn!(handle = %handle, "browser help prompt queue unavailable");
        return;
    };
    let Some(delivery) = help_delivery_handle(handle) else {
        tracing::warn!(handle = %handle, "browser help prompt: no browser chat attached");
        return;
    };
    let nanos = unix_nanos();
    let client_message_id = format!("browser-help:{delivery}:{nanos}");
    queue(delivery, client_message_id, text.to_string());
}

pub(super) async fn user_released(handle: &str) {
    let removed = BROWSER
        .get()
        .and_then(|runtime| {
            runtime
                .help_active
                .lock()
                .ok()
                .map(|mut active| active.remove(handle))
        })
        .unwrap_or(false);
    let Some(runtime) = BROWSER.get() else {
        return;
    };
    let mut targets: Vec<String> = Vec::new();
    if removed {
        targets.push(handle.to_string());
    }
    for target in runtime.hub.drain_refused().await {
        if !targets.contains(&target) {
            targets.push(target);
        }
    }
    for target in targets {
        queue_browser_help_prompt(
            &target,
            "The user finished in the browser and released control. Call browser_snapshot, then continue.",
        );
    }
}

async fn ensure_pi_mcp_entry(mcp_url: String) {
    let home = match std::env::var_os("HOME") {
        Some(home) => PathBuf::from(home),
        None => return,
    };
    let agent_dir = home.join(".pi").join("agent");
    match tokio::fs::metadata(&agent_dir).await {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return,
        Err(error) => {
            tracing::warn!(error = %error, path = %agent_dir.display(), "pi agent dir check failed");
            return;
        }
    }

    let mcp_path = agent_dir.join("mcp.json");
    let existing = match tokio::fs::read_to_string(&mcp_path).await {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            tracing::warn!(error = %error, path = %mcp_path.display(), "pi mcp.json read failed");
            return;
        }
    };

    let new_text = match merge_pi_mcp_entry(existing.as_deref(), &mcp_url) {
        Ok(Some(text)) => text,
        Ok(None) => return,
        Err(error) => {
            tracing::warn!(error = %error, "pi mcp.json merge failed");
            return;
        }
    };

    let tmp_path = agent_dir.join(format!("mcp.json.tmp.{}", std::process::id()));
    if let Err(error) = tokio::fs::write(&tmp_path, &new_text).await {
        tracing::warn!(error = %error, path = %tmp_path.display(), "pi mcp.json temp write failed");
        return;
    }
    if let Err(error) = tokio::fs::rename(&tmp_path, &mcp_path).await {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        tracing::warn!(error = %error, path = %mcp_path.display(), "pi mcp.json rename failed");
    }
}

pub(super) fn browser_hub() -> Option<BrowserHub> {
    BROWSER.get().map(|runtime| runtime.hub.clone())
}

pub(crate) fn spawn_browser_mcp<C, B>(state: &WebAppState<C, B>)
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    let port = resolve_mcp_port(std::env::var("AJAX_BROWSER_MCP_PORT").ok().as_deref());
    let state = state.clone();
    let state_dir = state.state_dir.clone();
    install_prompt_queue(&state);

    tokio::spawn(async move {
        let (hub, tokens) = match browser_runtime(state_dir.as_ref()).await {
            Ok(runtime) => (runtime.hub.clone(), runtime.tokens.clone()),
            Err(error) => {
                tracing::warn!(error = %error, "browser MCP listener skipped");
                return;
            }
        };

        let listener = match tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await {
            Ok(listener) => listener,
            Err(error) => {
                tracing::warn!(port, error = %error, "browser MCP bind failed");
                return;
            }
        };

        let bound_port = listener
            .local_addr()
            .ok()
            .map(|addr| addr.port())
            .unwrap_or(port);
        let mcp_url = format!("http://127.0.0.1:{bound_port}/mcp");
        install_browser_mcp(mcp_url.clone(), tokens.clone());
        ensure_pi_mcp_entry(mcp_url).await;

        let state_for_help = state.clone();
        let help: ajax_browser::Help = Arc::new(
            move |handle: String, reason: String, needs_headed: bool| {
                let state = state_for_help.clone();
                let detail = if needs_headed {
                    format!("{reason} · needs a visible browser")
                } else {
                    reason
                };
                Box::pin(async move {
                    let Some(delivery) = help_delivery_handle(&handle) else {
                        tracing::warn!(handle = %handle, "browser help ask: no browser chat attached");
                        return Ok(());
                    };
                    state
                        .task_session_directory
                        .inject_help(
                            &delivery,
                            "Help in the browser".into(),
                            detail,
                            needs_headed,
                        )
                        .await
                        .map(|_| ())
                })
            },
        );

        let hub_for_hook = hub.clone();
        set_browser_help_hook(Box::new(move |handle: String, approved: bool| {
            let hub = hub_for_hook.clone();
            tokio::spawn(async move {
                if approved {
                    hub.take(&handle).await;
                    if let Some(runtime) = BROWSER.get() {
                        if let Ok(mut active) = runtime.help_active.lock() {
                            active.insert(handle);
                        }
                    }
                } else {
                    queue_browser_help_prompt(
                        &handle,
                        "The user declined the browser help request. Continue without it, or end your turn.",
                    );
                }
            });
        }));

        let state_for_resolve = state.clone();
        let state_dir_for_resolve = state_dir.clone();
        let resolve: Resolve = Arc::new(move |token: &str| {
            let browser_chat = browser_chat_dir(state_dir_for_resolve.as_ref())
                .to_string_lossy()
                .to_string();
            let mut pairs: Vec<(String, String)> =
                vec![(browser_chat, GLOBAL_BROWSER_HANDLE.to_string())];
            {
                let guard = state_for_resolve.shared();
                pairs.extend(guard.context.registry.list_tasks().into_iter().map(|task| {
                    (
                        task.worktree_path.to_string_lossy().to_string(),
                        task.qualified_handle(),
                    )
                }));
            }
            let worktrees: Vec<&str> = pairs
                .iter()
                .map(|(worktree, _)| worktree.as_str())
                .collect();
            let matched = tokens.handle_for(token, worktrees)?;
            pairs
                .into_iter()
                .find(|(worktree, _)| *worktree == matched)
                .map(|(_, handle)| handle)
        });

        if let Err(error) = ajax_browser::serve_mcp(hub, listener, resolve, help).await {
            tracing::warn!(error = %error, "browser MCP listener stopped");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{browser_chat_dir, resolve_mcp_port};
    use std::path::Path;

    #[test]
    fn unset_port_defaults_to_8797() {
        assert_eq!(resolve_mcp_port(None), 8797);
    }

    #[test]
    fn valid_port_is_used() {
        assert_eq!(resolve_mcp_port(Some("9100")), 9100);
    }

    #[test]
    fn garbage_port_defaults_to_8797() {
        assert_eq!(resolve_mcp_port(Some("not-a-port")), 8797);
    }

    #[test]
    fn browser_chat_dir_is_under_state_dir() {
        let state_dir = Path::new("/tmp/ajax-state");
        assert_eq!(
            browser_chat_dir(state_dir),
            Path::new("/tmp/ajax-state/browser-chat")
        );
    }

    #[test]
    fn browser_chat_handles_list_agents() {
        assert_eq!(super::BROWSER_CHAT_HANDLES.len(), 4);
        assert!(super::BROWSER_CHAT_HANDLES.contains(&"@browser:cursor"));
    }
}
