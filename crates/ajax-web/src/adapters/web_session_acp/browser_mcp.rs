use std::path::Path;
use std::sync::OnceLock;

use ajax_browser::McpTokens;

pub struct BrowserMcp {
    url: String,
    tokens: McpTokens,
}

static REGISTRATION: OnceLock<BrowserMcp> = OnceLock::new();

pub fn install_browser_mcp(url: String, tokens: McpTokens) {
    let _ = REGISTRATION.set(BrowserMcp { url, tokens });
}

pub(crate) struct BrowserMcpAccess {
    pub url: String,
    pub token: String,
}

impl BrowserMcpAccess {
    pub(crate) fn env(&self) -> [(&'static str, String); 2] {
        [
            ("AJAX_BROWSER_MCP_URL", self.url.clone()),
            ("AJAX_BROWSER_TOKEN", self.token.clone()),
        ]
    }
}

pub(crate) fn browser_mcp_for(worktree: &Path) -> Option<BrowserMcpAccess> {
    let registration = REGISTRATION.get()?;
    let token = registration.tokens.task_token(&worktree.to_string_lossy());
    Some(BrowserMcpAccess {
        url: registration.url.clone(),
        token,
    })
}

const DESIRED_EXPOSURE: &str = "direct";

fn desired_entry(url: &str) -> serde_json::Value {
    serde_json::json!({
        "url": url,
        "headers": {
            "Authorization": "Bearer ${AJAX_BROWSER_TOKEN}",
        },
        "exposure": DESIRED_EXPOSURE,
    })
}

pub fn merge_pi_mcp_entry(existing: Option<&str>, url: &str) -> Result<Option<String>, String> {
    let desired = desired_entry(url);

    let mut root = match existing {
        None => serde_json::json!({}),
        Some(text) => {
            let value: serde_json::Value = serde_json::from_str(text)
                .map_err(|err| format!("mcp.json is not valid JSON: {err}"))?;
            if !value.is_object() {
                return Err("mcp.json must be a JSON object".to_string());
            }
            value
        }
    };

    let root_obj = root
        .as_object_mut()
        .ok_or_else(|| "mcp.json must be a JSON object".to_string())?;

    let servers_value = root_obj
        .entry("mcpServers")
        .or_insert_with(|| serde_json::json!({}));
    if !servers_value.is_object() {
        return Err("mcpServers must be a JSON object".to_string());
    }
    let servers = servers_value
        .as_object_mut()
        .ok_or_else(|| "mcpServers must be a JSON object".to_string())?;

    if servers.get("ajax_browser") == Some(&desired) {
        return Ok(None);
    }

    servers.insert("ajax_browser".to_string(), desired);

    let mut text = serde_json::to_string_pretty(&root)
        .map_err(|err| format!("mcp.json serialization failed: {err}"))?;
    text.push('\n');
    Ok(Some(text))
}

#[cfg(test)]
mod tests {
    use super::{merge_pi_mcp_entry, BrowserMcpAccess};

    #[test]
    fn access_env_names_and_values() {
        let access = BrowserMcpAccess {
            url: "http://127.0.0.1:8797/mcp".to_string(),
            token: "tok".to_string(),
        };
        let env = access.env();
        assert_eq!(
            env[0],
            (
                "AJAX_BROWSER_MCP_URL",
                "http://127.0.0.1:8797/mcp".to_string()
            )
        );
        assert_eq!(env[1], ("AJAX_BROWSER_TOKEN", "tok".to_string()));
    }

    #[test]
    fn creates_entry_from_none() {
        let text = merge_pi_mcp_entry(None, "http://127.0.0.1:8797/mcp")
            .unwrap()
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            parsed["mcpServers"]["ajax_browser"]["url"],
            "http://127.0.0.1:8797/mcp"
        );
        assert_eq!(
            parsed["mcpServers"]["ajax_browser"]["headers"]["Authorization"],
            "Bearer ${AJAX_BROWSER_TOKEN}"
        );
        assert_eq!(parsed["mcpServers"]["ajax_browser"]["exposure"], "direct");
        assert!(text.ends_with('\n'));
    }

    #[test]
    fn preserves_other_servers_and_keys() {
        let existing = r#"{
            "mcpServers": {
                "other": {"url": "http://127.0.0.1:1/mcp", "exposure": "direct"},
                "ajax_browser": {"url": "http://127.0.0.1:9999/mcp", "exposure": "deferred"}
            },
            "mode": "fast"
        }"#;
        let text = merge_pi_mcp_entry(Some(existing), "http://127.0.0.1:8797/mcp")
            .unwrap()
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["mode"], "fast");
        assert_eq!(
            parsed["mcpServers"]["other"]["url"],
            "http://127.0.0.1:1/mcp"
        );
        assert_eq!(
            parsed["mcpServers"]["ajax_browser"]["url"],
            "http://127.0.0.1:8797/mcp"
        );
    }

    #[test]
    fn unchanged_returns_none() {
        let existing = r#"{
            "mcpServers": {
                "ajax_browser": {
                    "url": "http://127.0.0.1:8797/mcp",
                    "headers": {
                        "Authorization": "Bearer ${AJAX_BROWSER_TOKEN}"
                    },
                    "exposure": "direct"
                }
            }
        }"#;
        assert_eq!(
            merge_pi_mcp_entry(Some(existing), "http://127.0.0.1:8797/mcp").unwrap(),
            None
        );
    }

    #[test]
    fn invalid_json_errors() {
        assert!(merge_pi_mcp_entry(Some("not json"), "http://x/mcp").is_err());
        assert!(merge_pi_mcp_entry(Some("[1,2,3]"), "http://x/mcp").is_err());
        assert!(merge_pi_mcp_entry(Some(r#"{"mcpServers":"nope"}"#), "http://x/mcp").is_err());
    }
}
