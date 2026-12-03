use std::path::PathBuf;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use ajax_browser::{BrowserConfig, BrowserHub, BrowserSettings, Viewport};

const VIEWPORT_META_PAGE: &str = r#"<!DOCTYPE html>
<html><head>
<meta name="viewport" content="width=device-width">
<title>Viewport</title></head><body>viewport test</body></html>"#;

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
                    .unwrap_or(VIEWPORT_META_PAGE);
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
        .expect("AJAX_BROWSER_TEST_CHROME must be set for viewport integration tests")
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

async fn evaluate(page: &chromey::page::Page, expr: &str) -> i64 {
    page.evaluate(expr)
        .await
        .ok()
        .and_then(|r| r.into_value().ok())
        .and_then(|v: serde_json::Value| v.as_i64())
        .unwrap_or(0)
}

async fn wait_inner_dims(page: &chromey::page::Page, w: i64, h: i64) -> bool {
    for _ in 0..30 {
        let iw = evaluate(page, "window.innerWidth").await;
        let ih = evaluate(page, "window.innerHeight").await;
        if iw == w && ih == h {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

#[tokio::test]
#[ignore]
async fn set_view_size_mobile_follows_pane() {
    let (profile, tabs_file, settings_file) = test_paths("viewport-mobile");
    let server = TestServer::start(&[("/", VIEWPORT_META_PAGE)]).await;
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: Some(settings_file),
    };
    let hub = BrowserHub::new(config).await.unwrap();
    let handle = "task-vp";
    let page_url = server.url("/");

    hub.set_view_size(360, 420, 2.0).await.unwrap();
    hub.open_tab(handle, &page_url).await.unwrap();

    let page = hub.active_page(handle).await.unwrap();
    let _ = page.wait_for_load().await;
    assert!(
        wait_inner_dims(&page, 360, 420).await,
        "expected innerWidth 360 innerHeight 420 after set_view_size"
    );

    let second_url = server.url("/second");
    hub.open_tab(handle, &second_url).await.unwrap();
    let page2 = hub.active_page(handle).await.unwrap();
    let _ = page2.wait_for_load().await;
    assert!(
        wait_inner_dims(&page2, 360, 420).await,
        "expected new tab to inherit 360x420 view size"
    );

    cleanup("viewport-mobile");
}

#[tokio::test]
#[ignore]
async fn set_view_size_desktop_width_1280() {
    let (profile, tabs_file, settings_file) = test_paths("viewport-desktop");
    let server = TestServer::start(&[("/", VIEWPORT_META_PAGE)]).await;
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: Some(settings_file.clone()),
    };
    let hub = BrowserHub::new(config).await.unwrap();
    let handle = "task-vd";

    hub.set_settings(BrowserSettings {
        viewport: Viewport::Desktop,
        ..BrowserSettings::default()
    })
    .await
    .unwrap();

    hub.set_view_size(360, 420, 2.0).await.unwrap();
    hub.open_tab(handle, &server.url("/")).await.unwrap();

    let page = hub.active_page(handle).await.unwrap();
    let _ = page.wait_for_load().await;
    assert!(
        wait_inner_dims(&page, 1280, 1493).await,
        "expected desktop innerWidth 1280 with pane aspect height"
    );
    assert_eq!(evaluate(&page, "window.innerWidth").await, 1280);

    cleanup("viewport-desktop");
}
