//! Direct Chrome process spawn and chromey connection.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;

use chromey::cdp::browser_protocol::emulation::SetFocusEmulationEnabledParams;
use chromey::handler::viewport::Viewport;
use chromey::handler::HandlerConfig;

use crate::settings::{BrowserMode, BrowserSettings, Viewport as ViewportSetting};
use crate::{BrowserConfig, BrowserError, ViewSize};

fn handler_config(viewport: ViewportSetting) -> HandlerConfig {
    let viewport = match viewport {
        ViewportSetting::Mobile => Viewport {
            width: 390,
            height: 844,
            device_scale_factor: Some(3.0),
            emulating_mobile: true,
            is_landscape: false,
            has_touch: true,
        },
        ViewportSetting::Desktop => Viewport {
            width: 1280,
            height: 800,
            device_scale_factor: Some(1.0),
            emulating_mobile: false,
            is_landscape: false,
            has_touch: false,
        },
    };
    HandlerConfig {
        viewport: Some(viewport),
        ..Default::default()
    }
}

const PORT_TIMEOUT: Duration = Duration::from_secs(15);
const POLL_INTERVAL: Duration = Duration::from_millis(100);

fn normal_user_agent(ua: &str) -> String {
    ua.replace("HeadlessChrome", "Chrome")
}

fn chrome_major(ua: &str) -> Option<&str> {
    for needle in ["HeadlessChrome/", "Chrome/"] {
        if let Some(idx) = ua.find(needle) {
            return Some(ua[idx + needle.len()..].split('.').next().unwrap_or(""));
        }
    }
    None
}

fn mobile_user_agent(ua: &str) -> String {
    match chrome_major(ua).filter(|m| !m.is_empty()) {
        Some(major) => format!(
            "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{major}.0.0.0 Mobile Safari/537.36"
        ),
        None => normal_user_agent(ua),
    }
}

pub struct Session {
    pub browser: Arc<chromey::Browser>,
    child: tokio::process::Child,
    handler: tokio::task::JoinHandle<()>,
}

impl Session {
    pub fn pid(&self) -> Option<u32> {
        self.child.id()
    }

    pub fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    pub fn teardown(&mut self) {
        let pid = self.child.id();
        #[cfg(unix)]
        if let Some(pid) = pid {
            let _ = nix::sys::signal::killpg(
                nix::unistd::Pid::from_raw(pid as i32),
                nix::sys::signal::Signal::SIGKILL,
            );
        }
        let _ = self.child.start_kill();
        self.handler.abort();
    }

    pub async fn shutdown(&mut self) {
        self.teardown();
        let _ = tokio::time::timeout(Duration::from_secs(5), self.child.wait()).await;
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.teardown();
    }
}

#[cfg(target_os = "macos")]
fn default_chrome_path() -> PathBuf {
    PathBuf::from("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")
}

#[cfg(not(target_os = "macos"))]
fn default_chrome_path() -> PathBuf {
    PathBuf::from("google-chrome")
}

fn chrome_argv(config: &BrowserConfig, mode: BrowserMode) -> Vec<String> {
    let mut argv = vec![
        "--remote-debugging-port=0".to_string(),
        "--remote-debugging-address=127.0.0.1".to_string(),
        format!("--user-data-dir={}", config.profile_dir.display()),
        "--no-first-run".to_string(),
        "--no-default-browser-check".to_string(),
    ];
    match mode {
        BrowserMode::Headless => argv.push("--headless=new".to_string()),
        BrowserMode::Headed => {
            argv.push("--disable-backgrounding-occluded-windows".to_string());
            argv.push("--disable-renderer-backgrounding".to_string());
            argv.push("--disable-background-timer-throttling".to_string());
            argv.push("--no-startup-window".to_string());
        }
    }
    argv.extend(config.extra_args.iter().cloned());
    argv
}

async fn poll_devtools_port(profile_dir: &Path) -> Result<(u16, String), BrowserError> {
    let port_file = profile_dir.join("DevToolsActivePort");
    let started = std::time::Instant::now();
    loop {
        if let Ok(text) = tokio::fs::read_to_string(&port_file).await {
            let mut lines = text.lines();
            if let (Some(port_line), Some(ws_path)) = (lines.next(), lines.next()) {
                if let Ok(port) = port_line.trim().parse::<u16>() {
                    if !ws_path.trim().is_empty() {
                        return Ok((port, ws_path.trim().to_string()));
                    }
                }
            }
        }
        if started.elapsed() >= PORT_TIMEOUT {
            return Err(BrowserError::PortTimeout(profile_dir.to_path_buf()));
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

async fn close_orphan(profile_dir: &Path) {
    let Ok(target) = std::fs::read_link(profile_dir.join("SingletonLock")) else {
        return;
    };
    let target_str = target.to_string_lossy();
    let Some(pid_text) = target_str.rsplit('-').next() else {
        return;
    };
    let Ok(pid) = pid_text.parse::<u32>() else {
        return;
    };
    if pid <= 1 {
        return;
    }

    let ps = match std::process::Command::new("ps")
        .args(["-o", "command=", "-p", &pid.to_string()])
        .output()
    {
        Ok(output) => output,
        Err(_) => return,
    };
    let expected = format!("--user-data-dir={}", profile_dir.display());
    if !String::from_utf8_lossy(&ps.stdout).contains(&expected) {
        return;
    }

    #[cfg(unix)]
    reclaim_orphan(profile_dir, pid).await;
}

#[cfg(unix)]
async fn reclaim_orphan(profile_dir: &Path, pid: u32) {
    let nix_pid = nix::unistd::Pid::from_raw(pid as i32);
    signal_group(nix_pid, nix::sys::signal::Signal::SIGTERM);
    wait_lock_gone(profile_dir, nix_pid, Duration::from_secs(5)).await;
    if std::fs::symlink_metadata(profile_dir.join("SingletonLock")).is_ok() {
        signal_group(nix_pid, nix::sys::signal::Signal::SIGKILL);
        wait_lock_gone(profile_dir, nix_pid, Duration::from_secs(2)).await;
    }
    for name in ["SingletonLock", "SingletonSocket", "SingletonCookie"] {
        let _ = std::fs::remove_file(profile_dir.join(name));
    }
}

#[cfg(unix)]
fn signal_group(pid: nix::unistd::Pid, signal: nix::sys::signal::Signal) {
    if nix::sys::signal::killpg(pid, signal).is_err() {
        let _ = nix::sys::signal::kill(pid, signal);
    }
}

#[cfg(unix)]
async fn wait_lock_gone(profile_dir: &Path, pid: nix::unistd::Pid, budget: Duration) {
    let started = std::time::Instant::now();
    loop {
        if std::fs::symlink_metadata(profile_dir.join("SingletonLock")).is_err()
            || nix::sys::signal::kill(pid, None).is_err()
        {
            return;
        }
        if started.elapsed() >= budget {
            return;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

pub async fn launch(
    config: &BrowserConfig,
    settings: &BrowserSettings,
) -> Result<Session, BrowserError> {
    close_orphan(&config.profile_dir).await;
    let _ = std::fs::remove_file(config.profile_dir.join("DevToolsActivePort"));

    let chrome_path = config
        .chrome_path
        .clone()
        .unwrap_or_else(default_chrome_path);
    let mut cmd = tokio::process::Command::new(&chrome_path);
    #[cfg(unix)]
    cmd.process_group(0);
    cmd.args(chrome_argv(config, settings.mode))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = cmd
        .spawn()
        .map_err(|err| BrowserError::Spawn(format!("{}: {err}", chrome_path.display())))?;

    let port_result = poll_devtools_port(&config.profile_dir).await;
    let (port, ws_path) = match port_result {
        Ok(pair) => pair,
        Err(err) => {
            let _ = child.start_kill();
            return Err(err);
        }
    };

    let ws_url = format!("ws://127.0.0.1:{port}{ws_path}");
    let (browser, handler) =
        chromey::Browser::connect_with_config(ws_url, handler_config(settings.viewport))
            .await
            .map_err(|err| BrowserError::Connect(err.to_string()))?;

    let handler = tokio::spawn(async move {
        let mut handler = handler;
        while handler.next().await.is_some() {}
    });

    Ok(Session {
        browser: Arc::new(browser),
        child,
        handler,
    })
}

fn desktop_height(pane_w: u32, pane_h: u32) -> i64 {
    if pane_w == 0 {
        return 800;
    }
    let h = (1280.0 * f64::from(pane_h) / f64::from(pane_w)).round() as i64;
    h.clamp(600, 2400)
}

pub async fn apply_viewport(
    page: &chromey::page::Page,
    viewport: ViewportSetting,
    view_size: Option<ViewSize>,
) -> Result<(), BrowserError> {
    use chromey::cdp::browser_protocol::emulation::{
        ScreenOrientation, ScreenOrientationType, SetDeviceMetricsOverrideParams,
        SetTouchEmulationEnabledParams,
    };
    match viewport {
        ViewportSetting::Mobile => {
            let (w, h, dpr) = match view_size {
                Some(v) => (v.width, v.height, v.dpr),
                None => (390, 844, 3.0),
            };
            let orientation = ScreenOrientation::new(ScreenOrientationType::PortraitPrimary, 0);
            let mut params =
                SetDeviceMetricsOverrideParams::new(i64::from(w), i64::from(h), dpr, true);
            params.screen_orientation = Some(orientation);
            params.screen_width = Some(i64::from(w));
            params.screen_height = Some(i64::from(h));
            page.execute(params)
                .await
                .map_err(|err| BrowserError::Connect(err.to_string()))?;
            page.execute(SetTouchEmulationEnabledParams::new(true))
                .await
                .map_err(|err| BrowserError::Connect(err.to_string()))?;
            if view_size.is_none() {
                page.evaluate_on_new_document(
                    r"(() => {
            const w = 390, h = 844;
            Object.defineProperty(window, 'innerWidth', {
                get: () => w,
                configurable: true,
            });
            Object.defineProperty(window, 'innerHeight', {
                get: () => h,
                configurable: true,
            });
        })()",
                )
                .await
                .map_err(|err| BrowserError::Connect(err.to_string()))?;
            }
        }
        ViewportSetting::Desktop => {
            let (w, h) = match view_size {
                Some(v) => (1280_i64, desktop_height(v.width, v.height)),
                None => (1280, 800),
            };
            let mut params = SetDeviceMetricsOverrideParams::new(w, h, 1.0, false);
            params.screen_width = Some(w);
            params.screen_height = Some(h);
            page.execute(params)
                .await
                .map_err(|err| BrowserError::Connect(err.to_string()))?;
            page.execute(SetTouchEmulationEnabledParams::new(false))
                .await
                .map_err(|err| BrowserError::Connect(err.to_string()))?;
        }
    }
    Ok(())
}

pub async fn apply_mobile_user_agent(
    browser: &chromey::Browser,
    page: &chromey::page::Page,
) -> Result<(), BrowserError> {
    use chromey::cdp::browser_protocol::emulation::{
        SetUserAgentOverrideParams, UserAgentBrandVersion, UserAgentMetadata,
    };
    let ua = browser
        .user_agent()
        .await
        .map_err(|err| BrowserError::Connect(err.to_string()))?;
    let major = chrome_major(&ua).unwrap_or_default();
    let metadata = UserAgentMetadata {
        brands: Some(vec![
            UserAgentBrandVersion {
                brand: "Chromium".to_string(),
                version: major.to_string(),
            },
            UserAgentBrandVersion {
                brand: "Google Chrome".to_string(),
                version: major.to_string(),
            },
            UserAgentBrandVersion {
                brand: "Not?A_Brand".to_string(),
                version: "99".to_string(),
            },
        ]),
        full_version_list: None,
        platform: "Android".to_string(),
        platform_version: "10".to_string(),
        architecture: String::new(),
        model: "K".to_string(),
        mobile: true,
        bitness: None,
        wow64: None,
        form_factors: None,
    };
    let params = SetUserAgentOverrideParams {
        user_agent: mobile_user_agent(&ua),
        accept_language: None,
        platform: Some("Linux armv8l".to_string()),
        user_agent_metadata: Some(metadata),
    };
    page.execute(params)
        .await
        .map_err(|err| BrowserError::Connect(err.to_string()))?;
    Ok(())
}

pub async fn prepare_new_page(
    browser: &chromey::Browser,
    page: &chromey::page::Page,
    settings: BrowserSettings,
    view_size: Option<ViewSize>,
) -> Result<(), BrowserError> {
    apply_viewport(page, settings.viewport, view_size).await?;
    page.execute(SetFocusEmulationEnabledParams::new(true))
        .await
        .map_err(|err| BrowserError::Connect(err.to_string()))?;
    if settings.viewport == ViewportSetting::Mobile {
        apply_mobile_user_agent(browser, page).await?;
    } else if settings.mode == BrowserMode::Headless {
        apply_user_agent(browser, page).await?;
    }
    Ok(())
}

pub async fn apply_user_agent(
    browser: &chromey::Browser,
    page: &chromey::page::Page,
) -> Result<(), BrowserError> {
    let ua = browser
        .user_agent()
        .await
        .map_err(|err| BrowserError::Connect(err.to_string()))?;
    page.set_user_agent(normal_user_agent(&ua))
        .await
        .map_err(|err| BrowserError::Connect(err.to_string()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::BrowserMode;

    fn test_config() -> BrowserConfig {
        BrowserConfig {
            chrome_path: None,
            profile_dir: PathBuf::from("/tmp/profile"),
            extra_args: vec!["--no-sandbox".to_string()],
            tabs_file: None,
            settings_file: None,
        }
    }

    fn assert_never_enable_automation(argv: &[String]) {
        assert!(!argv.contains(&"--enable-automation".to_string()));
        assert!(!argv.iter().any(|arg| arg.contains("automation")));
    }

    #[test]
    fn headless_argv_has_required_flags() {
        let argv = chrome_argv(&test_config(), BrowserMode::Headless);
        assert!(argv.contains(&"--headless=new".to_string()));
        assert!(argv.contains(&"--remote-debugging-port=0".to_string()));
        assert!(argv.contains(&"--remote-debugging-address=127.0.0.1".to_string()));
        assert!(argv.contains(&"--no-first-run".to_string()));
        assert!(argv.contains(&"--no-default-browser-check".to_string()));
        assert!(argv.iter().any(|arg| arg.starts_with("--user-data-dir=")));
        assert!(argv.contains(&"--no-sandbox".to_string()));
        assert_never_enable_automation(&argv);
    }

    #[test]
    fn headed_argv_omits_headless_adds_headed_flags() {
        let argv = chrome_argv(&test_config(), BrowserMode::Headed);
        assert!(!argv.contains(&"--headless=new".to_string()));
        assert!(argv.contains(&"--disable-backgrounding-occluded-windows".to_string()));
        assert!(argv.contains(&"--disable-renderer-backgrounding".to_string()));
        assert!(argv.contains(&"--disable-background-timer-throttling".to_string()));
        assert!(argv.contains(&"--no-startup-window".to_string()));
        assert_never_enable_automation(&argv);
    }

    #[test]
    fn normal_user_agent_replaces_headless_chrome() {
        assert_eq!(
            normal_user_agent("Mozilla/5.0 HeadlessChrome/120.0"),
            "Mozilla/5.0 Chrome/120.0"
        );
        assert_eq!(normal_user_agent("plain"), "plain");
    }

    #[test]
    fn mobile_user_agent_is_android_chrome() {
        let ua = mobile_user_agent("Mozilla/5.0 HeadlessChrome/131.0.6778.0 Safari/537.36");
        assert!(ua.contains("Android"));
        assert!(ua.contains("Chrome/131.0.0.0 Mobile Safari/537.36"));
    }
}
