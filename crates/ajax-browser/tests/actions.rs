use std::path::PathBuf;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use ajax_browser::{BrowserConfig, BrowserHub};

const PAGE_1: &str = "<html><head><title>Page 1</title></head><body><h1>Page 1</h1><label for=\"email\">Email</label><input id=\"email\" type=\"text\"><p id=\"out\"></p><button id=\"go\" onclick=\"document.getElementById('out').textContent=document.getElementById('email').value\">Copy</button><form id=\"f\" onsubmit=\"document.getElementById('sub').textContent='submitted';return false\"><label for=\"fin\">Form Field</label><input id=\"fin\" type=\"text\"><p id=\"sub\"></p></form><a id=\"link\" href=\"/page2\">Go to page 2</a><div id=\"tall\" style=\"height:3000px\"></div></body></html>";
const PAGE_2: &str = "<html><head><title>Page 2</title></head><body><h1>Page 2</h1></body></html>";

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
                let text = String::from_utf8_lossy(&request);
                let path = text.split_whitespace().nth(1).unwrap_or("/").to_string();
                let body = if path.starts_with("/page2") {
                    PAGE_2
                } else {
                    PAGE_1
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
        .expect("AJAX_BROWSER_TEST_CHROME must be set for the actions integration test")
}

fn scratch_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "actions-test-{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
    ))
}

fn find_ref_for(snap: &str, needle: &str) -> String {
    let line = snap.lines().find(|l| l.contains(needle)).unwrap();
    line.split_whitespace()
        .next()
        .unwrap()
        .trim_matches(|c| c == '[' || c == ']')
        .to_string()
}

async fn evaluate(page: &chromey::page::Page, expr: &str) -> serde_json::Value {
    let resp = page.evaluate(expr).await.unwrap();
    resp.value().cloned().unwrap_or(serde_json::Value::Null)
}

#[tokio::test]
#[ignore]
async fn actions_full_flow() {
    let base = scratch_dir();
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let profile = base.join("profile");
    let tabs_file = base.join("tabs.json");

    let server = TestServer::start().await;
    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(env_chrome())),
        profile_dir: profile,
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: Some(tabs_file),
    };
    let hub = BrowserHub::new(config).await.unwrap();

    hub.open_tab("handle-a", &server.url()).await.unwrap();
    let page = hub.active_page("handle-a").await.unwrap();
    page.wait_for_selector("#go", Some(std::time::Duration::from_secs(10)))
        .await
        .unwrap();

    let snap = hub.snapshot("handle-a", false).await.unwrap();
    assert!(snap.contains("textbox \"Email\""), "snap was: {snap}");
    assert!(snap.contains("button \"Copy\""), "snap was: {snap}");
    assert!(snap.contains("textbox \"Form Field\""), "snap was: {snap}");
    assert!(snap.contains("link \"Go to page 2\""), "snap was: {snap}");

    let email_ref = find_ref_for(&snap, "textbox \"Email\"");
    let button_ref = find_ref_for(&snap, "button \"Copy\"");
    let form_ref = find_ref_for(&snap, "textbox \"Form Field\"");
    let link_ref = find_ref_for(&snap, "link \"Go to page 2\"");

    hub.fill("handle-a", &email_ref, "a@b.c").await.unwrap();
    hub.click("handle-a", &button_ref).await.unwrap();
    let out = evaluate(&page, "document.getElementById('out').textContent").await;
    assert_eq!(out.as_str().unwrap_or(""), "a@b.c", "out was {out}");

    hub.fill("handle-a", &email_ref, "x").await.unwrap();
    hub.click("handle-a", &button_ref).await.unwrap();
    let out = evaluate(&page, "document.getElementById('out').textContent").await;
    assert_eq!(out.as_str().unwrap_or(""), "x", "out was {out}");

    hub.fill("handle-a", &form_ref, "hi").await.unwrap();
    hub.press("handle-a", "Enter").await.unwrap();
    let sub = evaluate(&page, "document.getElementById('sub').textContent").await;
    assert_eq!(sub.as_str().unwrap_or(""), "submitted", "sub was {sub}");

    let before = evaluate(&page, "window.scrollY")
        .await
        .as_f64()
        .unwrap_or(-1.0);
    hub.scroll("handle-a", 0.0, 400.0).await.unwrap();
    let mut after = 0.0;
    for _ in 0..100 {
        after = evaluate(&page, "window.scrollY")
            .await
            .as_f64()
            .unwrap_or(-1.0);
        if after > before {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(after > before, "scrollY before {before} after {after}");

    let state = hub.click("handle-a", &link_ref).await.unwrap();
    assert!(state.url.ends_with("/page2"), "url was {}", state.url);

    let bytes = hub.screenshot("handle-a").await.unwrap();
    assert!(bytes.len() > 2, "screenshot too short");
    assert_eq!(bytes[0], 0xFF, "screenshot magic 1 was {:02x}", bytes[0]);
    assert_eq!(bytes[1], 0xD8, "screenshot magic 2 was {:02x}", bytes[1]);

    let err = hub.press("handle-a", "F99").await.unwrap_err();
    assert_eq!(err.to_string(), "unsupported key: F99", "err was {err}");

    std::fs::remove_dir_all(&base).ok();
}
