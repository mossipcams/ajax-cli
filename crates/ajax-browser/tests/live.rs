use std::path::PathBuf;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use ajax_browser::{BrowserConfig, BrowserHub, BrowserSettings, LiveEvent, LockHolder};

struct TestServer {
    addr: std::net::SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

const ANIMATE_BODY: &str = r#"<!DOCTYPE html>
<html><head><title>Live</title>
<meta name="viewport" content="width=390">
<style>body{margin:0;background:#224}#c{width:100px;height:100px;background:#48f}</style>
</head><body><div id="c"></div>
<script>setInterval(()=>{const e=document.getElementById('c');e.style.marginLeft=(parseInt(e.style.marginLeft||'0')+2)%300+'px'},50)</script>
</body></html>"#;

const STATIC_BODY: &str = r#"<!DOCTYPE html>
<html><head><title>Tab B</title></head><body><h1>second tab</h1></body></html>"#;
const STATIC_HOME: &str = r#"<!DOCTYPE html>
<html><head><title>Home</title></head><body><h1>home page</h1></body></html>"#;
const TAP_HOME: &str = r#"<!DOCTYPE html>
<html><head><title>Home</title>
<meta name="viewport" content="width=390">
</head><body>
<a href="/b" style="display:block;height:200px">go to b</a>
</body></html>"#;

#[tokio::test]
#[ignore]
async fn navigation_keeps_frames_flowing() {
    let (profile, tabs_file) = test_paths("live-nav");
    let server = TestServer::start(&[("/", STATIC_HOME), ("/b", STATIC_BODY)]).await;
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: None,
    };
    let hub = BrowserHub::new(config).await.unwrap();
    hub.open_tab("h", &server.url("/")).await.unwrap();

    let mut live = hub.live("h", 390, 844).await.unwrap();

    for _ in 0..20 {
        let Some(ev) = wait_event(&mut live, 5).await else {
            break;
        };
        if matches!(ev, LiveEvent::Frame { .. }) {
            live.ack().await;
            break;
        }
    }

    for path in ["/b", "/", "/b"] {
        hub.navigate("h", &server.url(path)).await.unwrap();
        let mut saw_tabs = false;
        for _ in 0..10 {
            let Some(ev) = wait_event(&mut live, 2).await else {
                break;
            };
            match ev {
                LiveEvent::Tabs(_) => {
                    saw_tabs = true;
                    break;
                }
                LiveEvent::Frame { .. } => live.ack().await,
                _ => {}
            }
        }
        assert!(saw_tabs, "expected Tabs event after navigation to {path}");

        let frame = deadline_wait(&mut live, 5).await;
        assert!(
            matches!(frame, Some(LiveEvent::Frame { .. })),
            "no frame within 5s of Tabs after navigation to {path}, got {frame:?}"
        );
        live.ack().await;
    }

    cleanup("live-nav");
}

#[tokio::test]
#[ignore]
async fn tap_navigation_keeps_frames_flowing() {
    let (profile, tabs_file) = test_paths("live-tap-nav");
    let server = TestServer::start(&[("/", TAP_HOME), ("/b", STATIC_BODY)]).await;
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: None,
    };
    let hub = BrowserHub::new(config).await.unwrap();
    hub.open_tab("h", &server.url("/")).await.unwrap();
    hub.take("h").await;

    let mut live = hub.live("h", 390, 844).await.unwrap();

    for _ in 0..20 {
        let Some(ev) = wait_event(&mut live, 5).await else {
            break;
        };
        if matches!(ev, LiveEvent::Frame { .. }) {
            live.ack().await;
            break;
        }
    }

    hub.user_tap("h", 50.0, 100.0).await.unwrap();

    let mut saw_tabs = false;
    for _ in 0..20 {
        let Some(ev) = wait_event(&mut live, 5).await else {
            break;
        };
        match ev {
            LiveEvent::Tabs(_) => {
                saw_tabs = true;
                break;
            }
            LiveEvent::Frame { .. } => live.ack().await,
            _ => {}
        }
    }
    assert!(saw_tabs, "expected Tabs event after tap navigation");

    let frame = deadline_wait(&mut live, 5).await;
    assert!(
        matches!(frame, Some(LiveEvent::Frame { .. })),
        "no frame within 5s of Tabs after tap navigation, got {frame:?}"
    );
    live.ack().await;

    cleanup("live-tap-nav");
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
                    .unwrap_or(ANIMATE_BODY);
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
        .expect("AJAX_BROWSER_TEST_CHROME must be set for live integration tests")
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

async fn wait_event(live: &mut ajax_browser::LiveView, secs: u64) -> Option<LiveEvent> {
    tokio::time::timeout(Duration::from_secs(secs), live.next())
        .await
        .unwrap_or_default()
}

async fn deadline_wait(live: &mut ajax_browser::LiveView, secs: u64) -> Option<LiveEvent> {
    let started = tokio::time::Instant::now();
    loop {
        let elapsed = started.elapsed();
        if elapsed >= Duration::from_secs(secs) {
            return None;
        }
        match wait_event(
            live,
            ((secs * 1000 - elapsed.as_millis() as u64) / 500).max(1),
        )
        .await
        {
            Some(ev @ LiveEvent::Frame { .. }) => return Some(ev),
            Some(_) => continue,
            None => return None,
        }
    }
}

#[tokio::test]
#[ignore]
async fn screencast_frames_need_ack() {
    let (config, server) = {
        let (profile, tabs_file) = test_paths("live-ack");
        let server = TestServer::start(&[("/", ANIMATE_BODY)]).await;
        let config = BrowserConfig {
            chrome_path: Some(PathBuf::from(env_chrome())),
            profile_dir: profile,
            extra_args: vec!["--no-sandbox".to_string()],
            tabs_file: Some(tabs_file),
            settings_file: None,
        };
        (config, server)
    };
    let hub = BrowserHub::new(config).await.unwrap();
    hub.open_tab("h", &server.url("/")).await.unwrap();

    let mut live = hub.live("h", 390, 844).await.unwrap();

    let mut first = None;
    for _ in 0..20 {
        let Some(ev) = wait_event(&mut live, 5).await else {
            break;
        };
        if matches!(ev, LiveEvent::Frame { .. }) {
            first = Some(ev);
            break;
        }
    }
    let LiveEvent::Frame { width, jpeg, .. } = first.expect("first frame not received") else {
        unreachable!();
    };
    assert_eq!(width, 390);
    assert!(!jpeg.is_empty());

    let no_second = tokio::time::timeout(Duration::from_millis(1500), live.next()).await;
    assert!(
        no_second.is_err(),
        "second frame should not arrive without ack"
    );

    live.ack().await;
    let second = wait_event(&mut live, 5).await;
    assert!(
        matches!(second, Some(LiveEvent::Frame { .. })),
        "frame expected after ack, got {second:?}"
    );

    cleanup("live-ack");
}

#[tokio::test]
#[ignore]
async fn tab_switch_restarts_screencast() {
    let (profile, tabs_file) = test_paths("live-switch");
    let server = TestServer::start(&[("/", ANIMATE_BODY), ("/b", STATIC_BODY)]).await;
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: None,
    };
    let hub = BrowserHub::new(config).await.unwrap();
    hub.open_tab("h", &server.url("/")).await.unwrap();
    let tab_b = hub.open_tab("h", &server.url("/b")).await.unwrap();

    let mut live = hub.live("h", 390, 844).await.unwrap();

    for _ in 0..20 {
        let Some(ev) = wait_event(&mut live, 3).await else {
            break;
        };
        if matches!(ev, LiveEvent::Frame { .. }) {
            live.ack().await;
            break;
        }
    }

    let tab_b_id = tab_b.clone();
    hub.activate_tab("h", tab_b).await.unwrap();

    let mut saw_tabs = false;
    let mut saw_frame = false;
    for _ in 0..30 {
        let Some(ev) = wait_event(&mut live, 3).await else {
            break;
        };
        match ev {
            LiveEvent::Tabs(tabs) => {
                assert_eq!(tabs.len(), 2);
                assert_eq!(
                    tabs.iter().find(|t| t.active).map(|t| t.id.clone()),
                    Some(tab_b_id.clone())
                );
                saw_tabs = true;
            }
            LiveEvent::Frame { .. } => {
                saw_frame = true;
                live.ack().await;
                break;
            }
            _ => {}
        }
    }
    assert!(saw_tabs, "expected Tabs event after tab switch");
    assert!(saw_frame, "expected Frame after tab switch");

    cleanup("live-switch");
}

#[tokio::test]
#[ignore]
async fn no_tabs_does_not_launch_chrome() {
    let (profile, tabs_file) = test_paths("live-empty");
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: None,
    };
    let hub = BrowserHub::new(config).await.unwrap();

    let mut live = hub.live("empty-handle", 390, 844).await.unwrap();
    let ev = wait_event(&mut live, 2).await;
    assert_eq!(ev, Some(LiveEvent::Lock(LockHolder::Agent)));
    let ev = wait_event(&mut live, 2).await;
    assert_eq!(ev, Some(LiveEvent::Mode(BrowserSettings::default())));
    let ev = wait_event(&mut live, 2).await;
    assert_eq!(ev, Some(LiveEvent::Tabs(vec![])));
    assert!(hub.chrome_pid().await.is_none());

    cleanup("live-empty");
}

#[tokio::test]
#[ignore]
async fn superseded_drop_does_not_kill_replacement() {
    let (profile, tabs_file) = test_paths("live-supersede-drop");
    let server = TestServer::start(&[("/", ANIMATE_BODY)]).await;
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: None,
    };
    let hub = BrowserHub::new(config).await.unwrap();
    hub.open_tab("h", &server.url("/")).await.unwrap();

    let mut view_a = hub.live("h", 390, 844).await.unwrap();
    for _ in 0..20 {
        let Some(ev) = wait_event(&mut view_a, 5).await else {
            break;
        };
        if matches!(ev, LiveEvent::Frame { .. }) {
            break;
        }
    }

    let mut view_b = hub.live("h", 390, 844).await.unwrap();
    let ev = wait_event(&mut view_a, 2).await;
    assert!(ev.is_none(), "superseded view A should end, got {ev:?}");
    drop(view_a);

    let mut first_b = None;
    for _ in 0..20 {
        let Some(ev) = wait_event(&mut view_b, 5).await else {
            break;
        };
        if let LiveEvent::Frame { .. } = ev {
            first_b = Some(ev);
            break;
        }
    }
    assert!(
        first_b.is_some(),
        "replacement view B should still receive frames after A dropped"
    );
    view_b.ack().await;
    let second_b = wait_event(&mut view_b, 5).await;
    assert!(
        matches!(second_b, Some(LiveEvent::Frame { .. })),
        "B should receive another frame after ack, got {second_b:?}"
    );

    cleanup("live-supersede-drop");
}

#[tokio::test]
#[ignore]
async fn second_live_ends_first() {
    let (profile, tabs_file) = test_paths("live-replace");
    let server = TestServer::start(&[("/", ANIMATE_BODY)]).await;
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: None,
    };
    let hub = BrowserHub::new(config).await.unwrap();
    hub.open_tab("h", &server.url("/")).await.unwrap();

    let mut first = hub.live("h", 390, 844).await.unwrap();
    let _second = hub.live("h", 390, 844).await.unwrap();

    let ev = wait_event(&mut first, 2).await;
    assert!(ev.is_none(), "first live view should be ended, got {ev:?}");

    cleanup("live-replace");
}
