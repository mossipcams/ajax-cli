use std::path::PathBuf;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use ajax_browser::{BrowserConfig, BrowserError, BrowserHub, HubEvent, LiveEvent, LockHolder};

const USER_HAS_CONTROL: &str =
    "user has control of the browser. Stop and end your turn; you will get a message when they are done.";
const STALE_SNAPSHOT: &str = "The user changed the page. Call browser_snapshot first.";

const PAGE: &str = r#"<!DOCTYPE html>
<html><head><title>Lock test</title>
<meta name="viewport" content="width=390">
<style>body{margin:0;font-family:sans-serif}#btn{margin:40px;padding:12px 24px}</style>
</head><body>
<button id="btn" onclick="document.getElementById('out').textContent='tapped'">Tap me</button>
<p id="out">idle</p>
<form id="f" onsubmit="document.getElementById('done').textContent='submitted';return false">
<label for="inp">Input</label>
<input id="inp" type="text">
<p id="done"></p>
<input id="submit" type="submit" value="Go" style="position:absolute;left:20px;top:200px;width:60px;height:40px">
</form>
</body></html>"#;

struct TestServer {
    addr: std::net::SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

impl TestServer {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let body = PAGE.to_string();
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
        .expect("AJAX_BROWSER_TEST_CHROME must be set for lock integration tests")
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

fn find_ref_for(snap: &str, needle: &str) -> String {
    let line = snap.lines().find(|l| l.contains(needle)).unwrap();
    line.split_whitespace()
        .next()
        .unwrap()
        .trim_matches(|c| c == '[' || c == ']')
        .to_string()
}

async fn evaluate(page: &chromey::page::Page, expr: &str) -> String {
    let resp = page.evaluate(expr).await.unwrap();
    resp.value()
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

async fn wait_lock(live: &mut ajax_browser::LiveView, secs: u64) -> Option<LiveEvent> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    while tokio::time::Instant::now() < deadline {
        let ev = tokio::time::timeout(Duration::from_millis(500), live.next())
            .await
            .unwrap_or_default()?;
        if matches!(ev, LiveEvent::Lock(_)) {
            return Some(ev);
        }
    }
    None
}

#[tokio::test]
async fn lock_take_marks_other_stale() {
    let hub = BrowserHub::new(BrowserConfig {
        profile_dir: scratch_dir("lock-unit-take"),
        ..Default::default()
    })
    .await
    .unwrap();
    hub.take("task-a").await;
    hub.take("task-b").await;
    assert!(matches!(
        hub.navigate("task-b", "http://example.com").await,
        Err(BrowserError::UserHasControl)
    ));
    assert!(hub.release("task-b").await);
    assert!(matches!(
        hub.navigate("task-a", "http://example.com").await,
        Err(BrowserError::StaleSnapshot)
    ));
    std::fs::remove_dir_all(scratch_dir("lock-unit-take")).ok();
}

#[tokio::test]
async fn lock_release_non_holder_returns_false() {
    let hub = BrowserHub::new(BrowserConfig {
        profile_dir: scratch_dir("lock-unit-release"),
        ..Default::default()
    })
    .await
    .unwrap();
    hub.take("task-a").await;
    assert!(!hub.release("task-b").await);
    assert!(!hub.release("task-b").await);
    assert!(hub.release("task-a").await);
    assert_eq!(hub.lock().await, LockHolder::Agent);
    std::fs::remove_dir_all(scratch_dir("lock-unit-release")).ok();
}

#[tokio::test]
#[ignore]
async fn take_release_without_chrome() {
    let (profile, tabs_file) = test_paths("lock-no-chrome");
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: None,
    };
    let hub = BrowserHub::new(config).await.unwrap();
    hub.take("h").await;
    assert!(hub.release("h").await);
    assert!(hub.chrome_pid().await.is_none());
    cleanup("lock-no-chrome");
}

#[tokio::test]
#[ignore]
async fn agent_fail_fast_and_user_input_flow() {
    let (profile, tabs_file) = test_paths("lock-flow");
    let server = TestServer::start().await;
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: None,
    };
    let hub = BrowserHub::new(config).await.unwrap();
    let handle = "handle-a";

    hub.open_tab(handle, &server.url()).await.unwrap();
    let page = hub.active_page(handle).await.unwrap();
    page.wait_for_selector("#btn", Some(Duration::from_secs(10)))
        .await
        .unwrap();

    let snap = hub.snapshot(handle, false).await.unwrap();
    let btn_ref = find_ref_for(&snap, "button \"Tap me\"");

    hub.take(handle).await;
    let err = hub.click(handle, &btn_ref).await.unwrap_err();
    assert_eq!(err.to_string(), USER_HAS_CONTROL);

    hub.release(handle).await;
    let err = hub.click(handle, &btn_ref).await.unwrap_err();
    assert_eq!(err.to_string(), STALE_SNAPSHOT);

    hub.snapshot(handle, false).await.unwrap();
    hub.click(handle, &btn_ref).await.unwrap();
    assert_eq!(
        evaluate(&page, "document.getElementById('out').textContent").await,
        "tapped"
    );

    hub.take(handle).await;
    hub.user_tap(handle, 60.0, 180.0).await.unwrap();

    hub.release(handle).await;
    hub.take(handle).await;
    let _ = page
        .evaluate("document.getElementById('inp').focus()")
        .await;
    hub.user_text(handle, "typed").await.unwrap();
    assert_eq!(
        evaluate(&page, "document.getElementById('inp').value").await,
        "typed"
    );

    let _ = page
        .evaluate("document.getElementById('inp').focus()")
        .await;
    hub.user_key(handle, "Enter").await.unwrap();
    assert_eq!(
        evaluate(&page, "document.getElementById('done').textContent").await,
        "submitted"
    );

    cleanup("lock-flow");
}

#[tokio::test]
#[ignore]
async fn live_view_lock_events() {
    let (profile, tabs_file) = test_paths("lock-live");
    let server = TestServer::start().await;
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: None,
    };
    let hub = BrowserHub::new(config).await.unwrap();
    let handle = "h";

    hub.open_tab(handle, &server.url()).await.unwrap();
    let mut live = hub.live(handle, 390, 844).await.unwrap();

    let start = wait_lock(&mut live, 3).await;
    assert_eq!(start, Some(LiveEvent::Lock(LockHolder::Agent)));

    let mut events = hub.subscribe();
    hub.take(handle).await;
    let ev = wait_lock(&mut live, 3).await;
    assert_eq!(
        ev,
        Some(LiveEvent::Lock(LockHolder::User(handle.to_string())))
    );

    let hub_ev = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        hub_ev,
        HubEvent::Lock {
            holder: LockHolder::User(handle.to_string())
        }
    );

    hub.release(handle).await;
    let ev = wait_lock(&mut live, 3).await;
    assert_eq!(ev, Some(LiveEvent::Lock(LockHolder::Agent)));

    cleanup("lock-live");
}

#[tokio::test]
#[ignore]
async fn user_input_without_lock_errors() {
    let (profile, tabs_file) = test_paths("lock-input");
    let server = TestServer::start().await;
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: None,
    };
    let hub = BrowserHub::new(config).await.unwrap();
    let handle = "h";

    hub.open_tab(handle, &server.url()).await.unwrap();
    let err = hub.user_tap(handle, 10.0, 10.0).await.unwrap_err();
    assert!(matches!(err, BrowserError::NotLockHolder));

    cleanup("lock-input");
}

#[tokio::test]
#[ignore]
async fn user_navigate_and_all_tabs() {
    let (profile, tabs_file) = test_paths("lock-user-nav");
    let server = TestServer::start().await;
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: None,
    };
    let hub = BrowserHub::new(config).await.unwrap();

    let page_a = server.url();
    let page_b = format!("{}b", server.url());

    let err = hub.user_navigate("g", &page_a).await.unwrap_err();
    assert!(matches!(err, BrowserError::NotLockHolder));

    hub.open_tab("h", &page_a).await.unwrap();

    hub.take("g").await;
    hub.user_navigate("g", &page_a).await.unwrap();
    let tabs = hub.tabs("g").await.unwrap();
    assert_eq!(tabs.len(), 1);
    assert_eq!(tabs[0].url, page_a);

    hub.user_navigate("g", &page_b).await.unwrap();
    let tabs = hub.tabs("g").await.unwrap();
    assert_eq!(tabs.len(), 1);
    assert_eq!(tabs[0].url, page_b);

    let all = hub.all_tabs().await;
    assert!(all.iter().any(|(h, t)| h == "g" && t.url == page_b));
    assert!(all.iter().any(|(h, t)| h == "h" && t.url == page_a));

    hub.release("g").await;

    cleanup("lock-user-nav");
}
