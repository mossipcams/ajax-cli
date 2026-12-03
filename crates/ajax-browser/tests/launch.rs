use std::path::PathBuf;

use tokio::io::AsyncWriteExt;

use ajax_browser::{apply_user_agent, BrowserConfig, BrowserHub};

#[tokio::test]
#[ignore]
async fn launch_navigate_and_relaunch() {
    let chrome = std::env::var("AJAX_BROWSER_TEST_CHROME")
        .expect("AJAX_BROWSER_TEST_CHROME must be set for the launch integration test");
    let profile_dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("launch-test-profile");
    let _ = std::fs::remove_dir_all(&profile_dir);
    std::fs::create_dir_all(&profile_dir).unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let body = "<html><head><title>Agent Browser Test</title></head><body>hi</body></html>";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = socket.write_all(response.as_bytes()).await;
        }
    });

    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(chrome)),
        profile_dir: profile_dir.clone(),
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: None,
        settings_file: None,
    };
    let hub = BrowserHub::new(config).await.unwrap();
    let browser = hub.browser().await.unwrap();
    let page = browser.new_page(format!("http://{addr}/")).await.unwrap();
    apply_user_agent(&browser, &page).await.unwrap();
    page.reload().await.unwrap();
    let _ = page.wait_for_load().await;

    let title: String = page
        .evaluate("document.title")
        .await
        .unwrap()
        .into_value()
        .unwrap();
    assert_eq!(title, "Agent Browser Test");

    let ua: String = page
        .evaluate("navigator.userAgent")
        .await
        .unwrap()
        .into_value()
        .unwrap();
    assert!(!ua.contains("HeadlessChrome"), "ua was {ua}");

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
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(exited, "Chrome did not exit after SIGKILL");

    let browser2 = hub.browser().await.unwrap();
    let page2 = browser2.new_page(format!("http://{addr}/")).await.unwrap();
    apply_user_agent(&browser2, &page2).await.unwrap();
    page2.reload().await.unwrap();
    let _ = page2.wait_for_load().await;
    let title2: String = page2
        .evaluate("document.title")
        .await
        .unwrap()
        .into_value()
        .unwrap();
    assert_eq!(title2, "Agent Browser Test");

    server.abort();
    let _ = std::fs::remove_dir_all(&profile_dir);
}

#[tokio::test]
#[ignore]
async fn relaunch_reclaims_orphaned_chrome() {
    let chrome = std::env::var("AJAX_BROWSER_TEST_CHROME")
        .expect("AJAX_BROWSER_TEST_CHROME must be set for the launch integration test");
    let profile_dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("orphan-test-profile");
    let _ = std::fs::remove_dir_all(&profile_dir);
    std::fs::create_dir_all(&profile_dir).unwrap();

    let config = BrowserConfig {
        chrome_path: Some(PathBuf::from(chrome)),
        profile_dir: profile_dir.clone(),
        extra_args: vec!["--no-sandbox".to_string()],
        tabs_file: None,
        settings_file: None,
    };

    let hub1 = BrowserHub::new(config.clone()).await.unwrap();
    let _browser1 = hub1.browser().await.unwrap();
    let old_pid = hub1.chrome_pid().await.expect("chrome pid");
    std::mem::forget(hub1);
    let _ = std::fs::remove_file(profile_dir.join("DevToolsActivePort"));

    let hub2 = BrowserHub::new(config).await.unwrap();
    let _browser2 = tokio::time::timeout(std::time::Duration::from_secs(30), hub2.browser())
        .await
        .expect("hub2 browser launch timed out")
        .unwrap();
    hub2.open_tab("t", "about:blank").await.unwrap();

    let new_pid = hub2.chrome_pid().await.expect("chrome pid");
    assert_ne!(new_pid, old_pid, "expected a fresh chrome process");

    let mut gone = false;
    let started = std::time::Instant::now();
    while started.elapsed() < std::time::Duration::from_secs(10) {
        let status = std::process::Command::new("kill")
            .args(["-0", &old_pid.to_string()])
            .status()
            .unwrap();
        if !status.success() {
            gone = true;
            break;
        }
        let state = std::process::Command::new("ps")
            .args(["-o", "state=", "-p", &old_pid.to_string()])
            .output()
            .unwrap();
        if String::from_utf8_lossy(&state.stdout)
            .trim()
            .starts_with('Z')
        {
            gone = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    assert!(gone, "orphaned chrome {old_pid} still alive after 10s");

    let _ = std::fs::remove_dir_all(&profile_dir);
}
