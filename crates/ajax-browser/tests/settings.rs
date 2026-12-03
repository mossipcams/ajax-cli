use std::path::PathBuf;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use ajax_browser::{BrowserConfig, BrowserHub, BrowserSettings, LiveEvent, Viewport};

const VIEWPORT_PAGE: &str = r#"<!DOCTYPE html>
<html><head><title>Viewport</title></head><body>viewport test</body></html>"#;

const COOKIE_PAGE: &str = r#"<!DOCTYPE html>
<html><head><title>Cookie</title></head>
<body>
<script>document.cookie = "ajax_test=1; path=/";</script>
<p id="c"></p>
</body></html>"#;

const READ_PAGE: &str = r#"<!DOCTYPE html>
<html><head><title>Read</title></head><body>read page</body></html>"#;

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
                    .unwrap_or(VIEWPORT_PAGE);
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
        .expect("AJAX_BROWSER_TEST_CHROME must be set for settings integration tests")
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

async fn wait_event(live: &mut ajax_browser::LiveView, secs: u64) -> Option<LiveEvent> {
    tokio::time::timeout(Duration::from_secs(secs), live.next())
        .await
        .unwrap_or_default()
}

#[tokio::test]
#[ignore]
async fn set_settings_desktop_relaunches_with_viewport() {
    let (profile, tabs_file, settings_file) = test_paths("settings-desktop");
    let server = TestServer::start(&[("/", VIEWPORT_PAGE)]).await;
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: Some(settings_file.clone()),
    };
    let hub = BrowserHub::new(config).await.unwrap();
    let handle = "task-a";
    let page_url = server.url("/");

    hub.open_tab(handle, &page_url).await.unwrap();
    let pid_before = hub.chrome_pid().await.expect("chrome pid");

    hub.set_settings(BrowserSettings {
        viewport: Viewport::Desktop,
        ..BrowserSettings::default()
    })
    .await
    .unwrap();

    let pid_after = hub.chrome_pid().await.expect("chrome pid after relaunch");
    assert_ne!(pid_before, pid_after);

    let page = hub.active_page(handle).await.unwrap();
    assert_eq!(
        page.url().await.ok().flatten().as_deref(),
        Some(page_url.as_str())
    );
    assert_eq!(evaluate(&page, "window.innerWidth").await, 1280);

    hub.set_settings(BrowserSettings::default()).await.unwrap();
    let page = hub.active_page(handle).await.unwrap();
    assert_eq!(evaluate(&page, "window.innerWidth").await, 390);

    let loaded = BrowserSettings::load(&settings_file).await;
    assert_eq!(loaded.viewport, Viewport::Mobile);

    cleanup("settings-desktop");
}

#[tokio::test]
#[ignore]
async fn settings_file_round_trips_into_new_hub() {
    let (profile, tabs_file, settings_file) = test_paths("settings-roundtrip-hub");
    let first_config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile.clone(),
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: Some(settings_file.clone()),
    };
    let hub = BrowserHub::new(first_config).await.unwrap();
    hub.set_settings(BrowserSettings {
        viewport: Viewport::Desktop,
        ..BrowserSettings::default()
    })
    .await
    .unwrap();

    let config2 = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: None,
        settings_file: Some(settings_file.clone()),
    };
    let hub2 = BrowserHub::new(config2).await.unwrap();
    assert_eq!(hub2.settings().viewport, Viewport::Desktop);

    cleanup("settings-roundtrip-hub");
}

#[tokio::test]
#[ignore]
async fn live_view_mode_and_frame_after_relaunch() {
    let (profile, tabs_file, settings_file) = test_paths("settings-live");
    let server = TestServer::start(&[("/", VIEWPORT_PAGE)]).await;
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: Some(settings_file),
    };
    let hub = BrowserHub::new(config).await.unwrap();
    let handle = "h";
    hub.open_tab(handle, &server.url("/")).await.unwrap();

    let mut live = hub.live(handle, 1280, 800).await.unwrap();

    let mut saw_mode = false;
    for _ in 0..10 {
        let Some(ev) = wait_event(&mut live, 3).await else {
            break;
        };
        if matches!(ev, LiveEvent::Mode(_)) {
            saw_mode = true;
            break;
        }
    }
    assert!(saw_mode, "expected initial LiveEvent::Mode");

    hub.set_settings(BrowserSettings {
        viewport: Viewport::Desktop,
        ..BrowserSettings::default()
    })
    .await
    .unwrap();

    let mut saw_mode_change = false;
    let mut saw_frame = false;
    for _ in 0..30 {
        let Some(ev) = wait_event(&mut live, 5).await else {
            break;
        };
        match ev {
            LiveEvent::Mode(s) if s.viewport == Viewport::Desktop => {
                saw_mode_change = true;
            }
            LiveEvent::Frame { width: 1280, .. } => {
                saw_frame = true;
                live.ack().await;
                break;
            }
            _ => {}
        }
    }
    assert!(saw_mode_change, "expected LiveEvent::Mode after relaunch");
    assert!(saw_frame, "expected Frame on restored tab after relaunch");

    cleanup("settings-live");
}

#[tokio::test]
#[ignore]
async fn restart_keeps_tabs() {
    let (profile, tabs_file, settings_file) = test_paths("settings-restart");
    let server = TestServer::start(&[("/", VIEWPORT_PAGE)]).await;
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: Some(settings_file),
    };
    let hub = BrowserHub::new(config).await.unwrap();
    let handle = "h";
    let url = server.url("/");
    hub.open_tab(handle, &url).await.unwrap();

    hub.restart().await.unwrap();

    let tabs = hub.tabs(handle).await.unwrap();
    assert_eq!(tabs.len(), 1);
    assert_eq!(tabs[0].url, url);

    let page = hub.active_page(handle).await.unwrap();
    assert_eq!(
        page.url().await.ok().flatten().as_deref(),
        Some(url.as_str())
    );

    cleanup("settings-restart");
}

#[tokio::test]
#[ignore]
async fn reset_profile_keeps_tabs_drops_cookie() {
    let (profile, tabs_file, settings_file) = test_paths("settings-reset");
    let server = TestServer::start(&[("/cookie", COOKIE_PAGE), ("/read", READ_PAGE)]).await;
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: Some(settings_file),
    };
    let hub = BrowserHub::new(config).await.unwrap();
    let handle = "h";
    let cookie_url = server.url("/cookie");
    hub.open_tab(handle, &cookie_url).await.unwrap();

    let page = hub.active_page(handle).await.unwrap();
    let _ = page.wait_for_load().await;
    assert!(
        evaluate(&page, "document.cookie.includes('ajax_test=1') ? 1 : 0").await == 1,
        "cookie should be set before reset"
    );

    let read_url = server.url("/read");
    hub.navigate(handle, &read_url).await.unwrap();
    let page = hub.active_page(handle).await.unwrap();
    let _ = page.wait_for_load().await;
    assert_eq!(
        evaluate(&page, "document.cookie.includes('ajax_test=1') ? 1 : 0").await,
        1,
        "cookie should remain visible on /read before reset"
    );

    hub.reset_profile().await.unwrap();

    let tabs = hub.tabs(handle).await.unwrap();
    assert_eq!(tabs.len(), 1);
    assert_eq!(tabs[0].url, read_url);

    let page = hub.active_page(handle).await.unwrap();
    let _ = page.wait_for_load().await;
    assert_eq!(
        evaluate(&page, "document.cookie.includes('ajax_test=1') ? 1 : 0").await,
        0,
        "cookie should be gone after profile reset"
    );

    cleanup("settings-reset");
}
