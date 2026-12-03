use std::path::PathBuf;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use ajax_browser::{BrowserConfig, BrowserHub, HistoryAction};

const PAGE_A: &str = "<html><head><title>Page A</title></head><body><h1>A</h1></body></html>";
const PAGE_B: &str = "<html><head><title>Page B</title></head><body><h1>B</h1></body></html>";
const FIELDS_PAGE: &str = r#"<!DOCTYPE html>
<html><head><title>Fields</title></head><body>
<form>
<input type="email" id="email" style="display:block;width:200px;height:30px">
<input type="password" id="password" style="display:block;width:200px;height:30px">
<button type="button">Go</button>
<input type="hidden" value="secret">
<textarea id="notes" style="display:block;width:200px;height:60px"></textarea>
<label>Name <input type="text" style="width:150px;height:30px"></label>
</form>
</body></html>"#;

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
                    .unwrap_or(PAGE_A);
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
        .expect("AJAX_BROWSER_TEST_CHROME must be set for history integration tests")
}

fn scratch_dir(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name)
}

fn test_paths(name: &str) -> (PathBuf, PathBuf) {
    let base = scratch_dir(name);
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).ok();
    (base.join("profile"), base.join("tabs.json"))
}

fn cleanup(name: &str) {
    std::fs::remove_dir_all(scratch_dir(name)).ok();
}

async fn page_url(page: &chromey::page::Page) -> String {
    for _ in 0..30 {
        if let Ok(Some(url)) = page.url().await {
            if !url.is_empty() && url != "about:blank" {
                return url;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    String::new()
}

#[tokio::test]
#[ignore]
async fn user_history_back_forward_reload() {
    let (profile, tabs_file) = test_paths("history-nav");
    let server = TestServer::start(&[("/a", PAGE_A), ("/b", PAGE_B)]).await;
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: None,
    };
    let hub = BrowserHub::new(config).await.unwrap();
    let handle = "task-history";
    let url_a = server.url("/a");
    let url_b = server.url("/b");

    hub.open_tab(handle, &url_a).await.unwrap();
    hub.take(handle).await;
    hub.user_navigate(handle, &url_b).await.unwrap();

    let page = hub.active_page(handle).await.unwrap();
    let _ = page.wait_for_load().await;
    assert!(page_url(&page).await.contains("/b"));

    hub.user_history(handle, HistoryAction::Back).await.unwrap();
    let tabs = hub.tabs(handle).await.unwrap();
    assert!(tabs.iter().any(|t| t.url == url_a));
    let page = hub.active_page(handle).await.unwrap();
    let _ = page.wait_for_load().await;
    assert!(page_url(&page).await.contains("/a"));

    hub.user_history(handle, HistoryAction::Forward)
        .await
        .unwrap();
    let page = hub.active_page(handle).await.unwrap();
    let _ = page.wait_for_load().await;
    assert!(page_url(&page).await.contains("/b"));

    hub.user_history(handle, HistoryAction::Reload)
        .await
        .unwrap();
    let page = hub.active_page(handle).await.unwrap();
    let _ = page.wait_for_load().await;
    assert!(page_url(&page).await.contains("/b"));

    cleanup("history-nav");
}

#[tokio::test]
#[ignore]
async fn user_fields_counts_editable_elements() {
    let (profile, tabs_file) = test_paths("history-fields");
    let server = TestServer::start(&[("/", FIELDS_PAGE)]).await;
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: None,
    };
    let hub = BrowserHub::new(config).await.unwrap();
    let handle = "task-fields";

    hub.open_tab(handle, &server.url("/")).await.unwrap();
    hub.take(handle).await;

    let page = hub.active_page(handle).await.unwrap();
    let _ = page.wait_for_load().await;
    tokio::time::sleep(Duration::from_millis(200)).await;

    let rects = hub.user_fields(handle).await.unwrap();
    assert_eq!(rects.len(), 5);
    for rect in &rects {
        assert!(rect.width > 0.0);
        assert!(rect.height > 0.0);
    }

    cleanup("history-fields");
}
