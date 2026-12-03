use std::path::PathBuf;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use ajax_browser::{BrowserConfig, BrowserHub};

const PAGE_BODY: &str = "<html><head><title>Snapshot Page</title></head><body><h1>Heading One</h1><label for=\"email\">Email</label><input id=\"email\" name=\"email\" type=\"text\"><input id=\"agree\" type=\"checkbox\"><label for=\"agree\">Agree</label><button id=\"go\" onclick=\"document.body.appendChild(document.createElement('p')).textContent='Added Para'\">Go</button></body></html>";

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
                let body = PAGE_BODY;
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
        .expect("AJAX_BROWSER_TEST_CHROME must be set for the snapshot integration test")
}

fn scratch_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("snapshot-test")
}

#[tokio::test]
#[ignore]
async fn snapshot_full_and_delta() {
    let base = scratch_dir();
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).ok();
    let profile = base.join("profile");
    let tabs_file = base.join("tabs.json");

    let server = TestServer::start().await;
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
        settings_file: None,
    };
    let hub = BrowserHub::new(config).await.unwrap();

    hub.open_tab("handle-a", &server.url()).await.unwrap();
    let page = hub.active_page("handle-a").await.unwrap();
    page.wait_for_selector("#go", Some(std::time::Duration::from_secs(10)))
        .await
        .unwrap();

    let full = hub.snapshot("handle-a", false).await.unwrap();
    assert!(full.starts_with("url: "), "full was: {full}");
    assert!(full.contains("title: Snapshot Page"), "full was: {full}");
    assert!(full.contains("Heading One"), "full was: {full}");
    assert!(full.contains("textbox \"Email\""), "full was: {full}");
    assert!(full.contains("button \"Go\""), "full was: {full}");

    let ref_line = full
        .lines()
        .find(|l| l.contains("button \"Go\""))
        .expect("button line");
    let ref_text = ref_line
        .split_whitespace()
        .next()
        .unwrap()
        .trim_matches(|c| c == '[' || c == ']');
    assert!(ref_text.starts_with('e'), "ref was {ref_text}");

    let backend = hub
        .resolve_ref("handle-a", ref_text)
        .await
        .expect("button ref resolved");
    let expected_id: i64 = ref_text.trim_start_matches('e').parse().unwrap();
    assert_eq!(*backend.inner(), expected_id);

    let plain_ref = ref_text.trim_start_matches('e').to_string();
    let backend_plain = hub
        .resolve_ref("handle-a", &plain_ref)
        .await
        .expect("plain ref resolved");
    assert_eq!(backend_plain, backend);

    let err = hub.resolve_ref("handle-a", "e999999").await.unwrap_err();
    assert_eq!(
        err.to_string(),
        "unknown ref; call browser_snapshot",
        "err was {err}"
    );

    let click_expr = "document.getElementById('go').click()";
    let params = chromey::cdp::js_protocol::runtime::EvaluateParams::builder()
        .expression(click_expr)
        .user_gesture(true)
        .build()
        .unwrap();
    page.evaluate(params).await.unwrap();

    tokio::time::sleep(std::time::Duration::from_millis(200)).await;

    let delta = hub.snapshot("handle-a", true).await.unwrap();
    assert!(delta.starts_with("url: "), "delta was: {delta}");
    assert!(delta.contains("Added Para"), "delta was: {delta}");
    assert!(delta.contains("+ "), "delta was: {delta}");
    assert!(!delta.contains("Heading One"), "delta was: {delta}");

    let delta2 = hub.snapshot("handle-a", true).await.unwrap();
    assert!(delta2.contains("no changes"), "delta2 was: {delta2}");

    std::fs::remove_dir_all(&base).ok();
}
