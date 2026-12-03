use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use ajax_browser::{serve_mcp, BrowserConfig, BrowserHub, Help};

type Resolve = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

const PAGE_1: &str = "<html><head><title>Home</title></head><body><h1>Home</h1><input id=\"q\" type=\"text\"><button id=\"go\">Go</button></body></html>";

struct TestServer {
    addr: std::net::SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

impl TestServer {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let mut request = Vec::new();
                let mut buf = [0u8; 1024];
                loop {
                    let read = socket.read(&mut buf).await.unwrap_or(0);
                    if read == 0 {
                        break;
                    }
                    request.extend_from_slice(&buf[..read]);
                    if request.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                    if request.len() > 4096 {
                        break;
                    }
                }
                let path = String::from_utf8_lossy(&request)
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("/")
                    .to_string();
                let _ = path;
                let body = PAGE_1;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.flush().await;
            }
        });
        Self { addr, task }
    }

    fn url(&self) -> String {
        format!("http://{}/", self.addr)
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn env_chrome() -> String {
    std::env::var("AJAX_BROWSER_TEST_CHROME")
        .expect("AJAX_BROWSER_TEST_CHROME must be set for the MCP integration test")
}

fn scratch_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "mcp-test-{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
    ))
}

struct Managed {
    task: tokio::task::JoinHandle<()>,
    addr: std::net::SocketAddr,
}

impl Drop for Managed {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn noop_help() -> Help {
    Arc::new(|_handle, _reason, _needs_headed| Box::pin(async { Ok(()) }))
}

async fn spawn_mcp(hub: BrowserHub) -> (Managed, Resolve) {
    spawn_mcp_with_help(hub, noop_help()).await
}

async fn spawn_mcp_with_help(hub: BrowserHub, help: Help) -> (Managed, Resolve) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let resolve: Resolve = Arc::new(|token: &str| match token {
        "token-a" => Some("task-a".to_string()),
        "token-b" => Some("task-b".to_string()),
        _ => None,
    });
    let resolve_clone = resolve.clone();
    let task = tokio::spawn(async move {
        let _ = serve_mcp(hub, listener, resolve_clone, help).await;
    });
    let managed = Managed { task, addr };
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    (managed, resolve)
}

async fn post_json(
    addr: std::net::SocketAddr,
    token: Option<&str>,
    host: &str,
    method: &str,
    id: Option<u32>,
    params: serde_json::Value,
) -> (u16, String, Option<serde_json::Value>) {
    let body = match id {
        Some(id) => {
            serde_json::json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
        }
        None => serde_json::json!({"jsonrpc": "2.0", "method": method, "params": params}),
    };
    let body_str = body.to_string();
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let auth_header = match token {
        Some(token) => format!("Authorization: Bearer {token}\r\n"),
        None => String::new(),
    };
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: {host}\r\n{auth_header}Content-Type: application/json\r\nAccept: application/json, text/event-stream\r\nMCP-Protocol-Version: 2025-03-26\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body_str.len(),
        body_str
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    let _ = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        stream.read_to_end(&mut response),
    )
    .await;
    let text = String::from_utf8_lossy(&response).to_string();
    let status_line = text.lines().next().unwrap_or("");
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    let body_start = text
        .find("\r\n\r\n")
        .map(|index| index + 4)
        .unwrap_or(text.len());
    let body_text = text[body_start..].to_string();
    let json = serde_json::from_str::<serde_json::Value>(body_text.trim()).ok();
    (status, text, json)
}

fn response_has_session_id(text: &str) -> bool {
    text.lines()
        .any(|line| line.to_ascii_lowercase().starts_with("mcp-session-id:"))
}

async fn initialize(addr: std::net::SocketAddr) -> u16 {
    let (status, raw, json) = post_json(
        addr,
        Some("token-a"),
        "127.0.0.1",
        "initialize",
        Some(1),
        serde_json::json!({
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": {"name": "test", "version": "0"}
        }),
    )
    .await;
    assert_eq!(status, 200);
    assert!(json.is_some());
    assert!(
        !response_has_session_id(&raw),
        "stateless server must not issue Mcp-Session-Id"
    );
    let (status, _, _) = post_json(
        addr,
        Some("token-a"),
        "127.0.0.1",
        "notifications/initialized",
        None,
        serde_json::json!({}),
    )
    .await;
    status
}

async fn tools_list(addr: std::net::SocketAddr, token: &str) -> (u16, Vec<String>) {
    let (status, _, json) = post_json(
        addr,
        Some(token),
        "127.0.0.1",
        "tools/list",
        Some(2),
        serde_json::json!({}),
    )
    .await;
    assert_eq!(status, 200);
    let names = json
        .and_then(|value| value.get("result").cloned())
        .and_then(|result| result.get("tools").cloned())
        .and_then(|tools| tools.as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|tool| {
            tool.get("name")
                .and_then(|name| name.as_str())
                .map(|name| name.to_string())
        })
        .collect();
    (status, names)
}

async fn call_tool(
    addr: std::net::SocketAddr,
    token: &str,
    id: u32,
    name: &str,
    arguments: serde_json::Value,
) -> (u16, Option<serde_json::Value>) {
    call_tool_raw(addr, token, id, name, arguments).await
}

async fn call_tool_raw(
    addr: std::net::SocketAddr,
    token: &str,
    id: u32,
    name: &str,
    arguments: serde_json::Value,
) -> (u16, Option<serde_json::Value>) {
    let (status, _, json) = post_json(
        addr,
        Some(token),
        "127.0.0.1",
        "tools/call",
        Some(id),
        serde_json::json!({"name": name, "arguments": arguments}),
    )
    .await;
    (status, json)
}

#[tokio::test]
#[ignore]
async fn mcp_full_flow() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter("rmcp=trace")
        .try_init();
    let base = scratch_dir();
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: base.join("profile"),
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(base.join("tabs.json")),
        settings_file: None,
    };
    let hub = BrowserHub::new(config).await.unwrap();

    let page_server = TestServer::start().await;
    let page_url = page_server.url();

    let (_managed, _resolve) = spawn_mcp(hub.clone()).await;
    let addr = _managed.addr;

    let (status, _, json) = post_json(
        addr,
        Some("token-a"),
        "127.0.0.1",
        "tools/list",
        Some(0),
        serde_json::json!({}),
    )
    .await;
    assert_eq!(status, 200, "stateless tools/list before initialize");
    assert!(json.is_some());

    let status = initialize(addr).await;
    assert!(
        status == 202 || status == 200,
        "initialized status was {status}"
    );

    let (_status, names) = tools_list(addr, "token-a").await;
    let expected = [
        "browser_snapshot",
        "browser_navigate",
        "browser_click",
        "browser_fill",
        "browser_press",
        "browser_scroll",
        "browser_tabs",
        "browser_request_help",
        "browser_screenshot",
    ];
    for name in expected {
        assert!(
            names.contains(&name.to_string()),
            "missing tool {name}; tools were {names:?}"
        );
    }
    assert_eq!(names.len(), 9, "tools were {names:?}");

    let (status, json) = call_tool(
        addr,
        "token-a",
        10,
        "browser_navigate",
        serde_json::json!({"url": page_url}),
    )
    .await;
    assert_eq!(status, 200);
    let result = json
        .and_then(|value| value.get("result").cloned())
        .unwrap_or(serde_json::Value::Null);
    let text = result
        .get("content")
        .and_then(|content| content.as_array())
        .and_then(|content| content.first())
        .and_then(|block| block.get("text"))
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_string();
    assert!(text.contains("url: "), "navigate text was {text}");
    let last_line = text.lines().last().unwrap_or("");
    assert!(
        last_line.starts_with("frame: "),
        "navigate result must end with frame id; text was {text}"
    );
    let frame_id: u64 = last_line
        .strip_prefix("frame: ")
        .unwrap_or("")
        .trim()
        .parse()
        .unwrap_or(0);
    assert!(frame_id > 0, "frame id was {frame_id}");
    let jpeg = hub.frame("task-a", frame_id).await.unwrap_or_default();
    assert!(jpeg.len() > 2, "frame jpeg too short");
    assert_eq!(jpeg[0], 0xFF, "jpeg magic 1 was {:02x}", jpeg[0]);
    assert_eq!(jpeg[1], 0xD8, "jpeg magic 2 was {:02x}", jpeg[1]);
    assert!(
        hub.frame("task-b", frame_id).await.is_none(),
        "frame must not cross handles"
    );
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;

    let (_status, json) = call_tool(
        addr,
        "token-a",
        11,
        "browser_tabs",
        serde_json::json!({"action": "list"}),
    )
    .await;
    let result = json
        .and_then(|value| value.get("result").cloned())
        .unwrap_or(serde_json::Value::Null);
    let text = result
        .get("content")
        .and_then(|content| content.as_array())
        .and_then(|content| content.first())
        .and_then(|block| block.get("text"))
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_string();
    assert!(text.contains("Home"), "tabs text was {text}");
    assert!(text.contains('*'), "active marker missing in {text}");

    let (_status, json) = call_tool(
        addr,
        "token-b",
        12,
        "browser_tabs",
        serde_json::json!({"action": "list"}),
    )
    .await;
    let result = json
        .and_then(|value| value.get("result").cloned())
        .unwrap_or(serde_json::Value::Null);
    let text = result
        .get("content")
        .and_then(|content| content.as_array())
        .and_then(|content| content.first())
        .and_then(|block| block.get("text"))
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_string();
    assert!(text.trim().is_empty(), "token-b tabs were {text}");

    let (_status, json) = call_tool(
        addr,
        "token-a",
        13,
        "browser_click",
        serde_json::json!({"ref": "e999999"}),
    )
    .await;
    let result = json
        .and_then(|value| value.get("result").cloned())
        .unwrap_or(serde_json::Value::Null);
    assert_eq!(
        result.get("isError").and_then(|value| value.as_bool()),
        Some(true),
        "result was {result}"
    );
    let text = result
        .get("content")
        .and_then(|content| content.as_array())
        .and_then(|content| content.first())
        .and_then(|block| block.get("text"))
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_string();
    assert_eq!(
        text, "unknown ref; call browser_snapshot",
        "click text was {text}"
    );

    let (status, _, json) = post_json(
        addr,
        None,
        "127.0.0.1",
        "tools/list",
        Some(14),
        serde_json::json!({}),
    )
    .await;
    assert_eq!(status, 401);
    assert!(json.is_none());

    let (status, _, _) = post_json(
        addr,
        Some("token-a"),
        "evil.example",
        "tools/list",
        Some(15),
        serde_json::json!({}),
    )
    .await;
    assert_eq!(status, 403);

    let (_status, json) = call_tool(
        addr,
        "token-a",
        16,
        "browser_screenshot",
        serde_json::json!({}),
    )
    .await;
    let result = json
        .and_then(|value| value.get("result").cloned())
        .unwrap_or(serde_json::Value::Null);
    let block = result
        .get("content")
        .and_then(|content| content.as_array())
        .and_then(|content| content.first())
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    assert_eq!(
        block.get("type").and_then(|value| value.as_str()),
        Some("image"),
        "block was {block}"
    );
    assert_eq!(
        block.get("mimeType").and_then(|value| value.as_str()),
        Some("image/jpeg"),
        "block was {block}"
    );
}

#[tokio::test]
#[ignore]
async fn mcp_click_blocked_while_user_drives() {
    let base = scratch_dir();
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: base.join("profile"),
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(base.join("tabs.json")),
        settings_file: None,
    };
    let hub = BrowserHub::new(config).await.unwrap();
    let page_server = TestServer::start().await;
    hub.open_tab("task-a", &page_server.url()).await.unwrap();
    hub.take("task-a").await;

    let (managed, _) = spawn_mcp(hub.clone()).await;
    let status = initialize(managed.addr).await;
    assert!(status == 202 || status == 200);

    let (_status, json) = call_tool(
        managed.addr,
        "token-a",
        20,
        "browser_click",
        serde_json::json!({"ref": "e1"}),
    )
    .await;
    let result = json
        .and_then(|value| value.get("result").cloned())
        .unwrap_or(serde_json::Value::Null);
    let text = result
        .get("content")
        .and_then(|content| content.as_array())
        .and_then(|content| content.first())
        .and_then(|block| block.get("text"))
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_string();
    assert_eq!(
        text,
        "user has control of the browser. Stop and end your turn; you will get a message when they are done."
    );

    std::fs::remove_dir_all(&base).ok();
}

#[tokio::test]
async fn mcp_request_help_calls_closure_and_returns_instruction() {
    let base = scratch_dir();
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let config = BrowserConfig {
        chrome_path: None,
        profile_dir: base.join("profile"),
        extra_args: Vec::new(),
        tabs_file: None,
        settings_file: None,
    };
    let hub = BrowserHub::new(config).await.unwrap();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let calls_for_help = Arc::clone(&calls);
    let help: Help = Arc::new(move |handle, reason, needs_headed| {
        let calls = Arc::clone(&calls_for_help);
        Box::pin(async move {
            calls.lock().unwrap().push((handle, reason, needs_headed));
            Ok(())
        })
    });
    let (managed, _) = spawn_mcp_with_help(hub, help).await;
    let status = initialize(managed.addr).await;
    assert!(status == 202 || status == 200);

    let (_status, json) = call_tool(
        managed.addr,
        "token-a",
        50,
        "browser_request_help",
        serde_json::json!({"reason": "login page", "needs_headed": true}),
    )
    .await;
    let result = json
        .and_then(|value| value.get("result").cloned())
        .unwrap_or(serde_json::Value::Null);
    let text = result
        .get("content")
        .and_then(|content| content.as_array())
        .and_then(|content| content.first())
        .and_then(|block| block.get("text"))
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_string();
    assert_eq!(
        text,
        "Asked the user for help. End your turn now; you will get a message when they are done."
    );
    let recorded = calls.lock().unwrap().clone();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].0, "task-a");
    assert_eq!(recorded[0].1, "login page");
    assert!(recorded[0].2);
}
