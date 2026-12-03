use std::path::PathBuf;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use chromey::cdp::js_protocol::runtime::EvaluateParams;

use ajax_browser::{BrowserConfig, BrowserHub};

struct TestServer {
    addr: std::net::SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

const INDEX_BODY: &str = "<html><head><title>Tab Test</title></head><body><a id=\"link\" target=\"_blank\" href=\"/popup\">popup</a></body></html>";
const POPUP_BODY: &str = "<html><head><title>Popup Page</title></head><body>popup</body></html>";
const SECOND_BODY: &str = "<html><head><title>Second</title></head><body>second</body></html>";

impl TestServer {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let selfnav_body = format!(
            "<html><head><title>First</title></head><body><script>setTimeout(function(){{location.href='http://{addr}/second'}},200)</script></body></html>"
        );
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
                let body = match path.as_str() {
                    "/popup" => POPUP_BODY.to_string(),
                    "/second" => SECOND_BODY.to_string(),
                    "/selfnav" => selfnav_body.clone(),
                    _ => INDEX_BODY.to_string(),
                };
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
        .expect("AJAX_BROWSER_TEST_CHROME must be set for the tabs integration test")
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

#[tokio::test]
#[ignore]
async fn handles_do_not_share_tabs() {
    let (profile, tabs_file) = test_paths("tabs-test-handles");
    let server = TestServer::start().await;
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: None,
    };
    let hub = BrowserHub::new(config).await.unwrap();

    let tab_a = hub.open_tab("handle-a", &server.url("/")).await.unwrap();
    let tab_b = hub.open_tab("handle-b", &server.url("/")).await.unwrap();

    let tabs_a = hub.tabs("handle-a").await.unwrap();
    let tabs_b = hub.tabs("handle-b").await.unwrap();
    assert_eq!(tabs_a.len(), 1);
    assert_eq!(tabs_a[0].id, tab_a);
    assert!(tabs_a[0].active);
    assert_eq!(tabs_b.len(), 1);
    assert_eq!(tabs_b[0].id, tab_b);
    assert!(tabs_b[0].active);
    assert_eq!(tabs_a[0].url, server.url("/"));

    let err = hub.close_tab("handle-b", tab_a).await.unwrap_err();
    assert!(matches!(err, ajax_browser::BrowserError::NotYourTab));

    cleanup("tabs-test-handles");
}

#[tokio::test]
#[ignore]
async fn popup_tabs_register_to_owning_handle() {
    let (profile, tabs_file) = test_paths("tabs-test-popup");
    let server = TestServer::start().await;
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: None,
    };
    let hub = BrowserHub::new(config).await.unwrap();

    hub.open_tab("handle-a", &server.url("/")).await.unwrap();
    let page = hub.active_page("handle-a").await.unwrap();
    page.wait_for_selector("#link", Some(Duration::from_secs(10)))
        .await
        .unwrap();
    let click = EvaluateParams::builder()
        .expression("document.getElementById('link').click()")
        .user_gesture(true)
        .build()
        .unwrap();
    page.evaluate(click).await.unwrap();

    let mut found = false;
    for _ in 0..50 {
        let tabs = hub.tabs("handle-a").await.unwrap();
        if tabs.len() >= 2 && tabs.iter().any(|t| t.url.contains("/popup")) {
            found = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(found, "popup did not register to handle-a");

    let tabs_b = hub.tabs("handle-b").await.unwrap();
    assert!(
        tabs_b.is_empty(),
        "handle-b should have no tabs: {tabs_b:?}"
    );

    cleanup("tabs-test-popup");
}

#[tokio::test]
#[ignore]
async fn viewport_override_and_user_agent() {
    let (profile, tabs_file) = test_paths("tabs-test-viewport");
    let server = TestServer::start().await;
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: None,
    };
    let hub = BrowserHub::new(config).await.unwrap();

    let tab_id = hub.open_tab("handle-a", &server.url("/")).await.unwrap();
    let page = hub.active_page("handle-a").await.unwrap();
    page.reload().await.unwrap();

    let width: i64 = page
        .evaluate("window.innerWidth")
        .await
        .unwrap()
        .into_value()
        .unwrap();
    assert_eq!(width, 390, "innerWidth was {width}");

    let ua: String = page
        .evaluate("navigator.userAgent")
        .await
        .unwrap()
        .into_value()
        .unwrap();
    assert!(!ua.contains("HeadlessChrome"), "ua was {ua}");

    let tabs_a = hub.tabs("handle-a").await.unwrap();
    assert_eq!(tabs_a.len(), 1);
    assert_eq!(tabs_a[0].id, tab_id);

    cleanup("tabs-test-viewport");
}

#[tokio::test]
#[ignore]
async fn tabs_restore_after_sigkill() {
    let (profile, tabs_file) = test_paths("tabs-test-restore");
    let server = TestServer::start().await;
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: None,
    };
    let hub = BrowserHub::new(config).await.unwrap();

    hub.open_tab("handle-a", &server.url("/")).await.unwrap();
    hub.open_tab("handle-a", &server.url("/popup"))
        .await
        .unwrap();

    let pid = hub.chrome_pid().await.expect("chrome pid");
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(pid as i32),
        nix::sys::signal::Signal::SIGKILL,
    )
    .unwrap();

    let mut exited = false;
    for _ in 0..100 {
        if hub.chrome_exited().await {
            exited = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(exited, "Chrome did not exit after SIGKILL");

    let tabs_a = hub.tabs("handle-a").await.unwrap();
    let urls: Vec<String> = tabs_a.iter().map(|t| t.url.clone()).collect();
    assert_eq!(urls.len(), 2, "restored tabs: {tabs_a:?}");
    assert!(urls[0].ends_with("/"));
    assert!(urls[1].ends_with("/popup"));

    cleanup("tabs-test-restore");
}

#[tokio::test]
#[ignore]
async fn self_navigation_updates_tab_info() {
    let (profile, tabs_file) = test_paths("tabs-test-selfnav");
    let server = TestServer::start().await;
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: None,
    };
    let hub = BrowserHub::new(config).await.unwrap();

    let mut rx = hub.subscribe();
    let tab = hub
        .open_tab("handle-a", &server.url("/selfnav"))
        .await
        .unwrap();

    let mut updated = false;
    let mut tabs_event = false;
    for _ in 0..50 {
        while let Ok(event) = rx.try_recv() {
            if matches!(event, ajax_browser::HubEvent::Tabs { .. }) {
                tabs_event = true;
            }
        }
        let tabs = hub.tabs("handle-a").await.unwrap();
        if let Some(info) = tabs.iter().find(|t| t.id == tab && t.active) {
            if info.title == "Second" && info.url.ends_with("/second") {
                updated = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(updated, "tab info did not follow self navigation");
    assert!(
        tabs_event,
        "no HubEvent::Tabs for handle-a after self navigation"
    );

    cleanup("tabs-test-selfnav");
}
