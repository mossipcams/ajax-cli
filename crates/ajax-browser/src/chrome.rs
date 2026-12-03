//! Direct Chrome process spawn and chromey connection.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;

use chromey::cdp::browser_protocol::emulation::SetFocusEmulationEnabledParams;
use chromey::handler::viewport::Viewport;
use chromey::handler::HandlerConfig;

use crate::{BrowserConfig, BrowserError};

fn mobile_handler_config() -> HandlerConfig {
    HandlerConfig {
        viewport: Some(Viewport {
            width: 390,
            height: 844,
            device_scale_factor: Some(3.0),
            emulating_mobile: true,
            is_landscape: false,
            has_touch: true,
        }),
        ..Default::default()
    }
}

const PORT_TIMEOUT: Duration = Duration::from_secs(15);
const POLL_INTERVAL: Duration = Duration::from_millis(100);

fn normal_user_agent(ua: &str) -> String {
    ua.replace("HeadlessChrome", "Chrome")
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

fn chrome_argv(config: &BrowserConfig) -> Vec<String> {
    let mut argv = vec![
        "--headless=new".to_string(),
        "--remote-debugging-port=0".to_string(),
        "--remote-debugging-address=127.0.0.1".to_string(),
        format!("--user-data-dir={}", config.profile_dir.display()),
        "--no-first-run".to_string(),
        "--no-default-browser-check".to_string(),
    ];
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

pub async fn launch(config: &BrowserConfig) -> Result<Session, BrowserError> {
    let _ = std::fs::remove_file(config.profile_dir.join("DevToolsActivePort"));

    let chrome_path = config
        .chrome_path
        .clone()
        .unwrap_or_else(default_chrome_path);
    let mut cmd = tokio::process::Command::new(&chrome_path);
    #[cfg(unix)]
    cmd.process_group(0);
    cmd.args(chrome_argv(config))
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
    let (browser, handler) = chromey::Browser::connect_with_config(ws_url, mobile_handler_config())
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

pub async fn apply_mobile_viewport(page: &chromey::page::Page) -> Result<(), BrowserError> {
    use chromey::cdp::browser_protocol::emulation::{
        ScreenOrientation, ScreenOrientationType, SetDeviceMetricsOverrideParams,
        SetTouchEmulationEnabledParams,
    };
    let orientation = ScreenOrientation::new(ScreenOrientationType::PortraitPrimary, 0);
    let mut params = SetDeviceMetricsOverrideParams::new(390, 844, 3.0, true);
    params.screen_orientation = Some(orientation);
    params.screen_width = Some(390);
    params.screen_height = Some(844);
    page.execute(params)
        .await
        .map_err(|err| BrowserError::Connect(err.to_string()))?;
    page.execute(SetTouchEmulationEnabledParams::new(true))
        .await
        .map_err(|err| BrowserError::Connect(err.to_string()))?;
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
    Ok(())
}

pub async fn prepare_new_page(
    browser: &chromey::Browser,
    page: &chromey::page::Page,
) -> Result<(), BrowserError> {
    apply_mobile_viewport(page).await?;
    page.execute(SetFocusEmulationEnabledParams::new(true))
        .await
        .map_err(|err| BrowserError::Connect(err.to_string()))?;
    apply_user_agent(browser, page).await?;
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

    fn test_config() -> BrowserConfig {
        BrowserConfig {
            chrome_path: None,
            profile_dir: PathBuf::from("/tmp/profile"),
            extra_args: vec!["--no-sandbox".to_string()],
            tabs_file: None,
        }
    }

    #[test]
    fn argv_has_required_flags_and_never_enable_automation() {
        let argv = chrome_argv(&test_config());
        assert!(argv.contains(&"--headless=new".to_string()));
        assert!(argv.contains(&"--remote-debugging-port=0".to_string()));
        assert!(argv.contains(&"--remote-debugging-address=127.0.0.1".to_string()));
        assert!(argv.contains(&"--no-first-run".to_string()));
        assert!(argv.contains(&"--no-default-browser-check".to_string()));
        assert!(argv.iter().any(|arg| arg.starts_with("--user-data-dir=")));
        assert!(argv.contains(&"--no-sandbox".to_string()));
        assert!(!argv.contains(&"--enable-automation".to_string()));
        assert!(!argv.iter().any(|arg| arg.contains("automation")));
    }

    #[test]
    fn normal_user_agent_replaces_headless_chrome() {
        assert_eq!(
            normal_user_agent("Mozilla/5.0 HeadlessChrome/120.0"),
            "Mozilla/5.0 Chrome/120.0"
        );
        assert_eq!(normal_user_agent("plain"), "plain");
    }
}
