use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use ajax_browser::{BrowserConfig, BrowserHub, McpTokens};

use crate::adapters::web_session_acp::{install_browser_mcp, merge_pi_mcp_entry};

use super::state::WebAppState;
use super::RuntimeBridge;
use ajax_core::adapters::CommandRunner;
use ajax_core::registry::Registry;

type Resolve = std::sync::Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

struct BrowserRuntime {
    hub: BrowserHub,
    pub(crate) tokens: McpTokens,
}

static BROWSER: OnceLock<BrowserRuntime> = OnceLock::new();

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
    };

    let hub = BrowserHub::new(config)
        .await
        .map_err(|err| err.to_string())?;

    let _ = BROWSER.set(BrowserRuntime { hub, tokens });
    BROWSER
        .get()
        .ok_or_else(|| "browser runtime unavailable".to_string())
}

fn resolve_mcp_port(env_value: Option<&str>) -> u16 {
    env_value
        .and_then(|value| value.trim().parse::<u16>().ok())
        .unwrap_or(8797)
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

        let state_for_resolve = state.clone();
        let resolve: Resolve = std::sync::Arc::new(move |token: &str| {
            let pairs: Vec<(String, String)> = {
                let guard = state_for_resolve.shared();
                guard
                    .context
                    .registry
                    .list_tasks()
                    .into_iter()
                    .map(|task| {
                        (
                            task.worktree_path.to_string_lossy().to_string(),
                            task.qualified_handle(),
                        )
                    })
                    .collect()
            };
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

        if let Err(error) = ajax_browser::serve_mcp(hub, listener, resolve).await {
            tracing::warn!(error = %error, "browser MCP listener stopped");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::resolve_mcp_port;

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
}
