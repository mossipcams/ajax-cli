//! Headless Chrome process lifecycle for Ajax.

use std::collections::HashMap;
use std::ops::Deref;
use std::path::PathBuf;
use std::sync::Arc;

use futures::StreamExt;
use tracing::debug;

mod actions;
mod chrome;
mod frames;
mod input;
mod live;
mod lock;
mod mcp;
mod settings;
mod snapshot;
mod tabs;
mod token;

pub use actions::PageState;
pub use chrome::apply_user_agent;
pub use input::{FieldRect, HistoryAction, TouchPhase};
pub use live::{LiveEvent, LiveView};
pub use lock::LockHolder;
pub use mcp::{serve_mcp, Help};
pub use settings::{BrowserMode, BrowserSettings, Viewport};
pub use tabs::{TabId, TabInfo};
pub use token::McpTokens;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewSize {
    pub width: u32,
    pub height: u32,
    pub dpr: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionKind {
    Navigate,
    Click,
    Fill,
    Press,
    Scroll,
}

#[derive(Clone, Debug, PartialEq)]
pub enum HubEvent {
    Tabs {
        handle: String,
    },
    Action {
        handle: String,
        kind: ActionKind,
        rect: Option<Rect>,
    },
    Lock {
        holder: LockHolder,
    },
    Mode {
        settings: BrowserSettings,
    },
}

use tabs::TabRegistry;

#[derive(Clone)]
pub struct BrowserHandle(Arc<chromey::Browser>);

impl Deref for BrowserHandle {
    type Target = chromey::Browser;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[derive(Debug, Clone, Default)]
pub struct BrowserConfig {
    pub chrome_path: Option<PathBuf>,
    pub profile_dir: PathBuf,
    pub extra_args: Vec<String>,
    pub tabs_file: Option<PathBuf>,
    pub settings_file: Option<PathBuf>,
}

#[derive(Debug)]
pub enum BrowserError {
    Restarting,
    Spawn(String),
    PortTimeout(PathBuf),
    Connect(String),
    NotYourTab,
    UnknownRef,
    UnsupportedKey(String),
    UserHasControl,
    StaleSnapshot,
    NotLockHolder,
    NoActiveTab,
}

impl std::fmt::Display for BrowserError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BrowserError::Restarting => write!(f, "browser restarting"),
            BrowserError::Spawn(msg) => write!(f, "failed to spawn Chrome: {msg}"),
            BrowserError::PortTimeout(dir) => write!(
                f,
                "timed out waiting for DevToolsActivePort in {}",
                dir.display()
            ),
            BrowserError::Connect(msg) => write!(f, "failed to connect to Chrome: {msg}"),
            BrowserError::NotYourTab => write!(f, "tab does not belong to this task"),
            BrowserError::UnknownRef => write!(f, "unknown ref; call browser_snapshot"),
            BrowserError::UnsupportedKey(key) => write!(f, "unsupported key: {key}"),
            BrowserError::UserHasControl => write!(f, "{}", lock::USER_HAS_CONTROL),
            BrowserError::StaleSnapshot => write!(f, "{}", lock::STALE_SNAPSHOT),
            BrowserError::NotLockHolder => {
                write!(f, "this task does not hold the browser lock")
            }
            BrowserError::NoActiveTab => write!(f, "no active tab for this task"),
        }
    }
}

impl std::error::Error for BrowserError {}

struct Inner {
    config: BrowserConfig,
    settings: std::sync::RwLock<BrowserSettings>,
    session: tokio::sync::Mutex<Option<chrome::Session>>,
    launch: tokio::sync::Mutex<()>,
    registry: tokio::sync::Mutex<TabRegistry>,
    popup_task: tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    snapshots: tokio::sync::Mutex<HashMap<String, snapshot::SnapshotCache>>,
    events: tokio::sync::broadcast::Sender<HubEvent>,
    live_slots: std::sync::Mutex<HashMap<String, LiveSlot>>,
    frames: frames::FrameStore,
    lock: lock::LockState,
    view_size: std::sync::Mutex<Option<ViewSize>>,
}

struct LiveSlot {
    gen: u64,
    task: Option<tokio::task::JoinHandle<()>>,
}

#[derive(Clone)]
pub struct BrowserHub {
    inner: Arc<Inner>,
}

fn connect_err(err: impl std::fmt::Display) -> BrowserError {
    BrowserError::Connect(err.to_string())
}

impl BrowserHub {
    pub async fn new(config: BrowserConfig) -> Result<Self, BrowserError> {
        tokio::fs::create_dir_all(&config.profile_dir)
            .await
            .map_err(|err| BrowserError::Spawn(format!("profile dir: {err}")))?;
        if let Some(path) = &config.tabs_file {
            if let Some(parent) = path.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|err| BrowserError::Spawn(format!("tabs_file dir: {err}")))?;
            }
        }
        let settings = match &config.settings_file {
            Some(path) => BrowserSettings::load(path).await,
            None => BrowserSettings::default(),
        };
        let hub = Self {
            inner: Arc::new(Inner {
                config,
                settings: std::sync::RwLock::new(settings),
                session: tokio::sync::Mutex::new(None),
                launch: tokio::sync::Mutex::new(()),
                registry: tokio::sync::Mutex::new(TabRegistry::default()),
                popup_task: tokio::sync::Mutex::new(None),
                snapshots: tokio::sync::Mutex::new(HashMap::new()),
                events: {
                    let (tx, _rx) = tokio::sync::broadcast::channel(64);
                    tx
                },
                live_slots: std::sync::Mutex::new(HashMap::new()),
                frames: frames::FrameStore::default(),
                lock: lock::LockState::default(),
                view_size: std::sync::Mutex::new(None),
            }),
        };
        Ok(hub)
    }

    fn view_size(&self) -> Option<ViewSize> {
        self.inner
            .view_size
            .lock()
            .map(|guard| *guard)
            .unwrap_or(None)
    }

    pub async fn set_view_size(
        &self,
        width: u32,
        height: u32,
        dpr: f64,
    ) -> Result<(), BrowserError> {
        let width = width.clamp(200, 2000);
        let height = height.clamp(200, 2000);
        let dpr = if dpr.is_finite() {
            dpr.clamp(1.0, 3.0)
        } else {
            1.0
        };
        let view_size = ViewSize { width, height, dpr };
        if let Ok(mut guard) = self.inner.view_size.lock() {
            *guard = Some(view_size);
        }
        let browser = {
            let mut guard = self.inner.session.lock().await;
            match guard.as_mut() {
                Some(session) => {
                    if session.is_alive() {
                        Some(BrowserHandle(session.browser.clone()))
                    } else {
                        None
                    }
                }
                None => None,
            }
        };
        if let Some(browser) = browser {
            let settings = self.settings();
            let target_ids: Vec<String> = {
                let reg = self.inner.registry.lock().await;
                reg.all_infos()
                    .into_iter()
                    .map(|(_, info)| info.id.0.clone())
                    .collect()
            };
            for target_id in target_ids {
                if let Some(page) = Self::page_for_target(&browser, &target_id).await {
                    let _ = chrome::apply_viewport(&page, settings.viewport, Some(view_size)).await;
                }
            }
        }
        Ok(())
    }

    pub fn settings(&self) -> BrowserSettings {
        self.inner
            .settings
            .read()
            .map(|guard| *guard)
            .unwrap_or_default()
    }

    fn emit_mode(&self, settings: BrowserSettings) {
        let _ = self.inner.events.send(HubEvent::Mode { settings });
    }

    async fn save_settings(&self, settings: BrowserSettings) -> Result<(), BrowserError> {
        if let Some(path) = &self.inner.config.settings_file {
            BrowserSettings::save(path, &settings)
                .await
                .map_err(|err| BrowserError::Spawn(format!("settings file: {err}")))?;
        }
        if let Ok(mut guard) = self.inner.settings.write() {
            *guard = settings;
        }
        Ok(())
    }

    async fn teardown_chrome(&self) {
        {
            let mut popup_task = self.inner.popup_task.lock().await;
            if let Some(task) = popup_task.as_mut() {
                task.abort();
            }
            *popup_task = None;
        }
        let session = {
            let mut guard = self.inner.session.lock().await;
            guard.take()
        };
        if let Some(mut session) = session {
            session.shutdown().await;
        }
    }

    async fn clear_profile_dir(&self) -> Result<(), BrowserError> {
        let profile = &self.inner.config.profile_dir;
        let mut entries = tokio::fs::read_dir(profile)
            .await
            .map_err(|err| BrowserError::Spawn(format!("profile dir read: {err}")))?;
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|err| BrowserError::Spawn(format!("profile dir entry: {err}")))?
        {
            let path = entry.path();
            if path.is_dir() {
                tokio::fs::remove_dir_all(&path)
                    .await
                    .map_err(|err| BrowserError::Spawn(format!("profile dir remove: {err}")))?;
            } else {
                tokio::fs::remove_file(&path)
                    .await
                    .map_err(|err| BrowserError::Spawn(format!("profile file remove: {err}")))?;
            }
        }
        Ok(())
    }

    async fn launch_and_restore(&self) -> Result<BrowserHandle, BrowserError> {
        let settings = self.settings();
        debug!("launching Chrome");
        let session = chrome::launch(&self.inner.config, &settings).await?;
        let browser_arc = session.browser.clone();
        let browser = BrowserHandle(browser_arc.clone());
        {
            let mut guard = self.inner.session.lock().await;
            *guard = Some(session);
        }
        if let Err(err) = self.restore_tabs(&browser).await {
            let mut guard = self.inner.session.lock().await;
            if let Some(session) = guard.as_mut() {
                session.teardown();
            }
            *guard = None;
            return Err(err);
        }
        self.spawn_popup_listener(browser_arc).await;
        Ok(browser)
    }

    async fn relaunch_eager(&self, emit_mode: Option<BrowserSettings>) -> Result<(), BrowserError> {
        let _launch_guard = self.inner.launch.lock().await;
        if let Some(settings) = emit_mode {
            self.emit_mode(settings);
        }
        self.launch_and_restore().await?;
        Ok(())
    }

    pub async fn set_settings(&self, new_settings: BrowserSettings) -> Result<(), BrowserError> {
        let current = self.settings();
        if current == new_settings {
            return Ok(());
        }
        self.save_settings(new_settings).await?;
        self.persist_tabs().await?;
        self.teardown_chrome().await;
        self.relaunch_eager(Some(new_settings)).await
    }

    pub async fn restart(&self) -> Result<(), BrowserError> {
        self.persist_tabs().await?;
        self.teardown_chrome().await;
        self.relaunch_eager(None).await
    }

    pub async fn reset_profile(&self) -> Result<(), BrowserError> {
        self.persist_tabs().await?;
        self.teardown_chrome().await;
        self.clear_profile_dir().await?;
        self.relaunch_eager(None).await
    }

    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<HubEvent> {
        self.inner.events.subscribe()
    }

    fn emit_tabs(&self, handle: &str) {
        let _ = self.inner.events.send(HubEvent::Tabs {
            handle: handle.to_string(),
        });
    }

    fn live_slots_mut<R>(&self, f: impl FnOnce(&mut HashMap<String, LiveSlot>) -> R) -> R {
        let mut slots = self
            .inner
            .live_slots
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        f(&mut slots)
    }

    fn emit_action(&self, handle: &str, kind: ActionKind, rect: Option<Rect>) {
        let _ = self.inner.events.send(HubEvent::Action {
            handle: handle.to_string(),
            kind,
            rect,
        });
    }

    async fn tabs_info(&self, handle: &str) -> Vec<TabInfo> {
        let reg = self.inner.registry.lock().await;
        reg.infos(handle)
    }

    pub async fn chrome_pid(&self) -> Option<u32> {
        let guard = self.inner.session.lock().await;
        guard.as_ref().and_then(|session| session.pid())
    }

    pub async fn chrome_exited(&self) -> bool {
        let mut guard = self.inner.session.lock().await;
        match guard.as_mut() {
            Some(session) => !session.is_alive(),
            None => true,
        }
    }

    pub async fn browser(&self) -> Result<BrowserHandle, BrowserError> {
        {
            let mut guard = self.inner.session.lock().await;
            if let Some(session) = guard.as_mut() {
                if session.is_alive() {
                    debug!("reusing live Chrome session");
                    return Ok(BrowserHandle(session.browser.clone()));
                }
                session.teardown();
                *guard = None;
            }
        }

        let _launch_guard = match self.inner.launch.try_lock() {
            Ok(guard) => guard,
            Err(_) => return Err(BrowserError::Restarting),
        };

        {
            let mut guard = self.inner.session.lock().await;
            if let Some(session) = guard.as_mut() {
                if session.is_alive() {
                    return Ok(BrowserHandle(session.browser.clone()));
                }
                session.teardown();
                *guard = None;
            }
        }

        {
            let mut popup_task = self.inner.popup_task.lock().await;
            if let Some(task) = popup_task.as_mut() {
                task.abort();
            }
            *popup_task = None;
        }

        self.launch_and_restore().await
    }

    async fn restore_tabs(&self, browser: &BrowserHandle) -> Result<(), BrowserError> {
        let pending = {
            let mut reg = self.inner.registry.lock().await;
            reg.restore_view()
        };
        let pending = if pending.is_empty() {
            match &self.inner.config.tabs_file {
                Some(path) => tabs::load_snapshot(path).await?.unwrap_or_default(),
                None => Vec::new(),
            }
        } else {
            pending
        };

        for (handle, urls, active_index) in pending {
            if urls.is_empty() {
                continue;
            }
            for (i, url) in urls.iter().enumerate() {
                let page = self.open_page(browser, url).await?;
                let id = TabId(page.target_id().inner().clone());
                let title = best_effort_title(&page).await;
                let mut reg = self.inner.registry.lock().await;
                reg.add(&handle, url.clone(), title, &id.0, i == active_index);
            }
            self.emit_tabs(&handle);
        }

        self.persist_tabs().await
    }

    async fn open_page(
        &self,
        browser: &BrowserHandle,
        url: &str,
    ) -> Result<chromey::page::Page, BrowserError> {
        let page = browser
            .new_page(chromey::cdp::browser_protocol::target::CreateTargetParams {
                url: "about:blank".to_string(),
                background: Some(true),
                ..Default::default()
            })
            .await
            .map_err(connect_err)?;
        let settings = self.settings();
        let view_size = self.view_size();
        chrome::prepare_new_page(browser, &page, settings, view_size).await?;
        if url != "about:blank" {
            page.goto(url).await.map_err(connect_err)?;
        }
        Ok(page)
    }

    async fn page_for_target(
        browser: &BrowserHandle,
        target_id: &str,
    ) -> Option<chromey::page::Page> {
        for _ in 0..40 {
            if let Ok(page) = browser
                .get_page(chromey::cdp::browser_protocol::target::TargetId::new(
                    target_id,
                ))
                .await
            {
                return Some(page);
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        None
    }

    async fn popup_target_url(page: &chromey::page::Page, fallback: &str) -> String {
        for _ in 0..30 {
            if let Ok(Some(url)) = page.url().await {
                if !url.is_empty() && url != "about:blank" {
                    return url;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        fallback.to_string()
    }

    pub async fn persist_tabs(&self) -> Result<(), BrowserError> {
        let browser = {
            let mut guard = self.inner.session.lock().await;
            match guard.as_mut() {
                Some(session) => {
                    if session.is_alive() {
                        Some(session.browser.clone())
                    } else {
                        None
                    }
                }
                None => None,
            }
        };
        if let Some(browser_arc) = browser {
            let target_ids: Vec<String> = {
                let reg = self.inner.registry.lock().await;
                reg.persist_view()
                    .into_iter()
                    .flat_map(|(handle, _, _)| reg.infos(&handle).into_iter().map(|info| info.id.0))
                    .collect()
            };
            let browser = BrowserHandle(browser_arc);
            let mut updates = Vec::new();
            for target_id in target_ids {
                if let Some(page) = Self::page_for_target(&browser, &target_id).await {
                    if let Ok(Some(url)) = page.url().await {
                        if !url.is_empty() {
                            updates.push((target_id, url, best_effort_title(&page).await));
                        }
                    }
                }
            }
            if !updates.is_empty() {
                let mut reg = self.inner.registry.lock().await;
                for (target_id, url, title) in updates {
                    reg.set_page_info(&target_id, url, title);
                }
            }
        }
        let Some(path) = self.inner.config.tabs_file.clone() else {
            return Ok(());
        };
        let view = {
            let reg = self.inner.registry.lock().await;
            reg.persist_view()
        };
        let hidden: Vec<(String, Vec<String>, usize)> = view
            .into_iter()
            .filter(|(_, urls, _)| !urls.is_empty())
            .collect();
        tabs::write_snapshot(&path, &hidden).await
    }

    async fn require_owned(&self, handle: &str, tab: &TabId) -> Result<(), BrowserError> {
        let owned = {
            let reg = self.inner.registry.lock().await;
            reg.is_owner(handle, &tab.0)
        };
        if !owned {
            return Err(BrowserError::NotYourTab);
        }
        Ok(())
    }

    pub async fn open_tab(&self, handle: &str, url: &str) -> Result<TabId, BrowserError> {
        self.require_agent_action(handle).await?;
        self.open_tab_unchecked(handle, url).await
    }

    async fn open_tab_unchecked(&self, handle: &str, url: &str) -> Result<TabId, BrowserError> {
        let browser = self.browser().await?;
        let page = self.open_page(&browser, url).await?;
        let id = TabId(page.target_id().inner().clone());
        let title = best_effort_title(&page).await;
        {
            let mut reg = self.inner.registry.lock().await;
            reg.add(handle, url.to_string(), title, &id.0, true);
        }
        self.persist_tabs().await?;
        self.emit_tabs(handle);
        Ok(id)
    }

    pub async fn tabs(&self, handle: &str) -> Result<Vec<TabInfo>, BrowserError> {
        self.browser().await?;
        let reg = self.inner.registry.lock().await;
        Ok(reg.infos(handle))
    }

    pub async fn all_tabs(&self) -> Vec<(String, TabInfo)> {
        let reg = self.inner.registry.lock().await;
        reg.all_infos()
    }

    pub async fn close_tab(&self, handle: &str, tab: TabId) -> Result<(), BrowserError> {
        self.require_agent_action(handle).await?;
        self.require_owned(handle, &tab).await?;
        let browser = self.browser().await?;
        if let Ok(page) = browser
            .get_page(chromey::cdp::browser_protocol::target::TargetId::new(
                &tab.0,
            ))
            .await
        {
            let _ = page.close().await;
        }
        {
            let mut reg = self.inner.registry.lock().await;
            reg.remove(handle, &tab);
        }
        self.persist_tabs().await?;
        self.emit_tabs(handle);
        Ok(())
    }

    pub async fn activate_tab(&self, handle: &str, tab: TabId) -> Result<(), BrowserError> {
        self.require_agent_action(handle).await?;
        self.require_owned(handle, &tab).await?;
        self.browser().await?;
        {
            let mut reg = self.inner.registry.lock().await;
            reg.set_active(handle, &tab);
        }
        self.persist_tabs().await?;
        self.emit_tabs(handle);
        Ok(())
    }

    async fn active_page_without_create(&self, handle: &str) -> Option<chromey::page::Page> {
        let active = {
            let reg = self.inner.registry.lock().await;
            reg.infos(handle).into_iter().find(|t| t.active)
        };
        let info = active?;
        let browser = self.browser().await.ok()?;
        Self::page_for_target(&browser, &info.id.0).await
    }

    pub async fn active_page(&self, handle: &str) -> Result<chromey::page::Page, BrowserError> {
        let browser = self.browser().await?;
        let existing = {
            let reg = self.inner.registry.lock().await;
            reg.infos(handle).into_iter().find(|t| t.active)
        };
        if let Some(info) = existing {
            if let Some(page) = Self::page_for_target(&browser, &info.id.0).await {
                let settings = self.settings();
                let view_size = self.view_size();
                chrome::prepare_new_page(&browser, &page, settings, view_size).await?;
                return Ok(page);
            }
            {
                let mut reg = self.inner.registry.lock().await;
                reg.remove(handle, &info.id);
            }
            self.persist_tabs().await?;
        }
        let tab_id = self.open_tab(handle, "about:blank").await?;
        let browser = self.browser().await?;
        let page = browser
            .get_page(chromey::cdp::browser_protocol::target::TargetId::new(
                &tab_id.0,
            ))
            .await
            .map_err(connect_err)?;
        Ok(page)
    }

    async fn spawn_popup_listener(&self, browser: Arc<chromey::Browser>) {
        let inner = self.inner.clone();
        let created = match browser
            .event_listener::<chromey::cdp::browser_protocol::target::EventTargetCreated>()
            .await
        {
            Ok(stream) => stream,
            Err(_) => return,
        };
        let info_changed = browser
            .event_listener::<chromey::cdp::browser_protocol::target::EventTargetInfoChanged>()
            .await
            .ok();
        let task = tokio::spawn(async move {
            let mut created = Some(created);
            let mut info_changed = info_changed;
            loop {
                tokio::select! {
                    event = next_event(&mut created) => match event {
                        Some(event) => Self::handle_popup_target(&inner, &browser, event).await,
                        None if info_changed.is_none() => break,
                        _ => {}
                    },
                    event = next_event(&mut info_changed) => match event {
                        Some(event) => Self::handle_target_info_changed(&inner, event).await,
                        None if created.is_none() => break,
                        _ => {}
                    },
                }
            }
        });
        *self.inner.popup_task.lock().await = Some(task);
    }

    async fn handle_popup_target(
        inner: &Arc<Inner>,
        browser: &Arc<chromey::Browser>,
        event: Arc<chromey::cdp::browser_protocol::target::EventTargetCreated>,
    ) {
        let target_info = &event.target_info;
        if target_info.r#type != "page" {
            return;
        }
        let Some(opener) = target_info.opener_id.as_ref() else {
            return;
        };
        let opener = opener.inner().clone();
        let handle = {
            let reg = inner.registry.lock().await;
            reg.owner_of(&opener)
        };
        let Some(handle) = handle else {
            return;
        };
        let target_id = target_info.target_id.inner().clone();
        let already = {
            let reg = inner.registry.lock().await;
            reg.is_owner(&handle, &target_id)
        };
        if already {
            return;
        }
        let Some(page) = Self::page_for_target(&BrowserHandle(browser.clone()), &target_id).await
        else {
            return;
        };
        let settings = inner.settings.read().map(|g| *g).unwrap_or_default();
        let view_size = inner.view_size.lock().ok().and_then(|g| *g);
        let _ = chrome::prepare_new_page(browser, &page, settings, view_size).await;
        let url = Self::popup_target_url(&page, &target_info.url).await;
        let title = best_effort_title(&page).await;
        {
            let mut reg = inner.registry.lock().await;
            reg.add(&handle, url, title, &target_id, false);
        }
        let _ = write_persist_tabs(inner).await;
        BrowserHub {
            inner: inner.clone(),
        }
        .emit_tabs(&handle);
    }

    async fn handle_target_info_changed(
        inner: &Arc<Inner>,
        event: Arc<chromey::cdp::browser_protocol::target::EventTargetInfoChanged>,
    ) {
        let target_info = &event.target_info;
        if target_info.r#type != "page" {
            return;
        }
        let target_id = target_info.target_id.inner().clone();
        let handle = {
            let reg = inner.registry.lock().await;
            reg.owner_of(&target_id)
        };
        let Some(handle) = handle else {
            return;
        };
        let current = {
            let reg = inner.registry.lock().await;
            reg.page_info(&target_id)
        };
        let Some((current_url, current_title)) = current else {
            return;
        };
        if target_info.url == current_url
            && (target_info.title.is_empty() || target_info.title == current_title)
        {
            return;
        }
        let mut title = target_info.title.clone();
        let provisional = target_info
            .url
            .trim_start_matches("http://")
            .trim_start_matches("https://");
        if target_info.url != current_url
            && (title.is_empty() || title == target_info.url || title == provisional)
        {
            if let Some(browser) = inner
                .session
                .lock()
                .await
                .as_ref()
                .map(|s| s.browser.clone())
            {
                if let Some(page) = Self::page_for_target(&BrowserHandle(browser), &target_id).await
                {
                    for _ in 0..10 {
                        let fetched = best_effort_title(&page).await;
                        if !fetched.is_empty()
                            && fetched != target_info.url
                            && fetched != current_title
                        {
                            title = fetched;
                            break;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    }
                }
            }
        }
        {
            let mut reg = inner.registry.lock().await;
            reg.set_page_info(&target_id, target_info.url.clone(), title);
        }
        let _ = write_persist_tabs(inner).await;
        BrowserHub {
            inner: inner.clone(),
        }
        .emit_tabs(&handle);
    }
}

fn view_persist_filter(
    view: Vec<(String, Vec<String>, usize)>,
) -> Vec<(String, Vec<String>, usize)> {
    view.into_iter()
        .filter(|(_, urls, _)| !urls.is_empty())
        .collect()
}

async fn next_event<T, S>(stream: &mut Option<S>) -> Option<T>
where
    S: futures::Stream<Item = T> + Unpin,
{
    let event = match stream.as_mut() {
        Some(s) => s.next().await,
        None => futures::future::pending().await,
    };
    if event.is_none() {
        *stream = None;
    }
    event
}

async fn write_persist_tabs(inner: &Arc<Inner>) -> Result<(), BrowserError> {
    let Some(path) = inner.config.tabs_file.clone() else {
        return Ok(());
    };
    let view = {
        let reg = inner.registry.lock().await;
        reg.persist_view()
    };
    let view = view_persist_filter(view);
    if view.is_empty() {
        return Ok(());
    }
    tabs::write_snapshot(&path, &view).await
}

async fn best_effort_title(page: &chromey::page::Page) -> String {
    match page.get_title().await {
        Ok(Some(title)) => title,
        _ => String::new(),
    }
}
