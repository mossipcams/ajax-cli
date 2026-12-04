use std::path::PathBuf;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use ajax_browser::{BrowserConfig, BrowserHub, LiveEvent, TouchPhase};

const TAP_PAGE: &str = r#"<!DOCTYPE html>
<html><head><title>Untapped</title>
<meta name="viewport" content="width=device-width">
</head><body style="margin:0">
<button id="b" style="width:100%;height:200px;font-size:24px" onclick="document.title='Tapped'">tap me</button>
</body></html>"#;

const UA_PAGE: &str = r#"<!DOCTYPE html>
<html><head><title>UA</title></head><body>ua test</body></html>"#;

fn long_page() -> String {
    let rows: Vec<String> = (0..300)
        .map(|i| format!("<div style='height:50px'>row {i}</div>"))
        .collect();
    format!(
        "<!DOCTYPE html><html><head><title>Long</title></head><body style='margin:0'>{}</body></html>",
        rows.join("")
    )
}

struct TestServer {
    addr: std::net::SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

impl TestServer {
    async fn start(pages: &[(&str, &str)]) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let routes: Vec<(String, String)> = pages
            .iter()
            .map(|(path, body)| (path.to_string(), body.to_string()))
            .collect();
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
                let text = String::from_utf8_lossy(&request).to_string();
                let path = text.split_whitespace().nth(1).unwrap_or("/").to_string();
                let body = routes
                    .iter()
                    .find(|(p, _)| p == &path)
                    .map(|(_, b)| b.as_str())
                    .unwrap_or(TAP_PAGE);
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

    fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.addr, path)
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn env_chrome() -> String {
    std::env::var("AJAX_BROWSER_TEST_CHROME")
        .expect("AJAX_BROWSER_TEST_CHROME must be set for touch integration tests")
}

fn scratch_dir(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name)
}

fn test_paths(name: &str) -> (PathBuf, PathBuf, PathBuf) {
    let base = scratch_dir(name);
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).ok();
    (
        base.join("profile"),
        base.join("tabs.json"),
        base.join("browser-settings.json"),
    )
}

fn cleanup(name: &str) {
    std::fs::remove_dir_all(scratch_dir(name)).ok();
}

async fn evaluate_str(page: &chromey::page::Page, expr: &str) -> Option<String> {
    page.evaluate(expr)
        .await
        .ok()
        .and_then(|r| r.into_value().ok())
        .and_then(|v: serde_json::Value| v.as_str().map(String::from))
}

async fn evaluate_i64(page: &chromey::page::Page, expr: &str) -> i64 {
    page.evaluate(expr)
        .await
        .ok()
        .and_then(|r| r.into_value().ok())
        .and_then(|v: serde_json::Value| v.as_i64())
        .unwrap_or(0)
}

#[tokio::test]
#[ignore]
async fn touch_tap_clicks() {
    let server = TestServer::start(&[("/", TAP_PAGE)]).await;
    let (profile, tabs_file, settings_file) = test_paths("touch-tap");
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: Some(settings_file),
    };
    let hub = BrowserHub::new(config).await.unwrap();
    hub.open_tab("h", &server.url("/")).await.unwrap();
    let page = hub.active_page("h").await.unwrap();
    let _ = page.wait_for_load().await;
    hub.take("h").await;

    hub.user_touch("h", TouchPhase::Start, 195.0, 100.0)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    hub.user_touch("h", TouchPhase::End, 195.0, 100.0)
        .await
        .unwrap();

    let mut title = String::new();
    for _ in 0..20 {
        if let Some(t) = evaluate_str(&page, "document.title").await {
            if t != "Untapped" {
                title = t;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(title, "Tapped");

    cleanup("touch-tap");
}

#[tokio::test]
#[ignore]
async fn touch_flick_has_momentum() {
    let long = long_page();
    let server = TestServer::start(&[("/", TAP_PAGE), ("/long", long.as_str())]).await;
    let (profile, tabs_file, settings_file) = test_paths("touch-flick");
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: Some(settings_file),
    };
    let hub = BrowserHub::new(config).await.unwrap();
    hub.open_tab("h", &server.url("/long")).await.unwrap();
    let page = hub.active_page("h").await.unwrap();
    let _ = page.wait_for_load().await;
    hub.take("h").await;

    let mut live = hub.live("h", 390, 844).await.unwrap();
    let ack_task = tokio::spawn(async move {
        while let Some(ev) = live.next().await {
            if matches!(ev, LiveEvent::Frame { .. }) {
                live.ack().await;
            }
        }
    });
    tokio::time::sleep(Duration::from_millis(500)).await;

    hub.user_touch("h", TouchPhase::Start, 195.0, 500.0)
        .await
        .unwrap();
    for i in 1..=8 {
        tokio::time::sleep(Duration::from_millis(10)).await;
        let y = 500.0 - 30.0 * i as f64;
        hub.user_touch("h", TouchPhase::Move, 195.0, y)
            .await
            .unwrap();
    }
    hub.user_touch("h", TouchPhase::End, 195.0, 260.0)
        .await
        .unwrap();

    let before = evaluate_i64(&page, "window.scrollY").await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    let after = evaluate_i64(&page, "window.scrollY").await;
    assert!(
        after > before,
        "momentum expected: scroll should continue after touchEnd (before={before}, after={after})"
    );

    ack_task.abort();
    cleanup("touch-flick");
}

#[tokio::test]
#[ignore]
async fn mobile_viewport_uses_mobile_user_agent() {
    let server = TestServer::start(&[("/", UA_PAGE)]).await;
    let (profile, tabs_file, settings_file) = test_paths("touch-ua");
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: Some(settings_file),
    };
    let hub = BrowserHub::new(config).await.unwrap();
    hub.open_tab("h", &server.url("/")).await.unwrap();
    let page = hub.active_page("h").await.unwrap();
    let _ = page.wait_for_load().await;

    let ua = evaluate_str(&page, "navigator.userAgent")
        .await
        .expect("userAgent");
    assert!(ua.contains("Mobile"), "UA missing Mobile: {ua}");
    assert!(ua.contains("Android"), "UA missing Android: {ua}");
    let mobile = evaluate_i64(
        &page,
        "(typeof navigator.userAgentData === 'object' && navigator.userAgentData.mobile) ? 1 : 0",
    )
    .await;
    assert_eq!(mobile, 1, "navigator.userAgentData.mobile should be true");

    cleanup("touch-ua");
}
