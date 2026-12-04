//! Backpressured live screencast view per task handle.

use base64::Engine;
use futures::Stream;
use futures::StreamExt;
use std::pin::Pin;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::{Instant, Sleep};

use chromey::cdp::browser_protocol::page::{
    EventScreencastFrame, ScreencastFrameAckParams, StartScreencastFormat, StartScreencastParams,
    StopScreencastParams,
};

use crate::{
    ActionKind, BrowserError, BrowserHub, BrowserSettings, HubEvent, LiveSlot, LockHolder, Rect,
    TabInfo,
};

#[derive(Debug, Clone, PartialEq)]
pub enum LiveEvent {
    Frame {
        jpeg: Vec<u8>,
        width: u32,
        height: u32,
    },
    Tabs(Vec<TabInfo>),
    Action {
        kind: ActionKind,
        rect: Option<Rect>,
    },
    Lock(LockHolder),
    Mode(BrowserSettings),
}

enum LiveCmd {
    Ack,
}

struct LiveTaskParams {
    hub: BrowserHub,
    handle: String,
    max_width: u32,
    max_height: u32,
    gen: u64,
    event_tx: mpsc::Sender<LiveEvent>,
    cmd_rx: mpsc::Receiver<LiveCmd>,
    drop_rx: tokio::sync::oneshot::Receiver<()>,
}

struct ScreencastSession {
    page: chromey::page::Page,
    frames: Pin<Box<dyn Stream<Item = std::sync::Arc<EventScreencastFrame>> + Send>>,
    pending_session_id: Option<i64>,
}

pub struct LiveView {
    hub: BrowserHub,
    handle: String,
    gen: u64,
    events: mpsc::Receiver<LiveEvent>,
    cmd: mpsc::Sender<LiveCmd>,
    _drop: Option<tokio::sync::oneshot::Sender<()>>,
}

impl BrowserHub {
    pub async fn live(
        &self,
        handle: &str,
        max_width: u32,
        max_height: u32,
    ) -> Result<LiveView, BrowserError> {
        self.finish_previous_live(handle).await;
        let gen = self.claim_live_slot(handle);
        let (event_tx, event_rx) = mpsc::channel(16);
        let (cmd_tx, cmd_rx) = mpsc::channel(4);
        let (drop_tx, drop_rx) = tokio::sync::oneshot::channel();
        let hub = self.clone();
        let handle_owned = handle.to_string();
        let task = tokio::spawn(async move {
            live_task(LiveTaskParams {
                hub,
                handle: handle_owned,
                max_width,
                max_height,
                gen,
                event_tx,
                cmd_rx,
                drop_rx,
            })
            .await;
        });
        self.set_live_task(handle, gen, task);
        Ok(LiveView {
            hub: self.clone(),
            handle: handle.to_string(),
            gen,
            events: event_rx,
            cmd: cmd_tx,
            _drop: Some(drop_tx),
        })
    }

    async fn finish_previous_live(&self, handle: &str) {
        let prev = self.live_slots_mut(|slots| {
            slots
                .get(handle)
                .and_then(|s| s.task.as_ref())
                .map(tokio::task::JoinHandle::abort_handle)
        });
        let join = self.live_slots_mut(|slots| slots.get_mut(handle).and_then(|s| s.task.take()));
        if let Some(abort) = prev {
            abort.abort();
        }
        if let Some(task) = join {
            let _ = task.await;
        }
    }

    fn claim_live_slot(&self, handle: &str) -> u64 {
        self.live_slots_mut(|slots| {
            let prev_gen = slots.get(handle).map(|s| s.gen).unwrap_or(0);
            let gen = prev_gen + 1;
            slots.insert(handle.to_string(), LiveSlot { gen, task: None });
            gen
        })
    }

    fn set_live_task(&self, handle: &str, gen: u64, task: tokio::task::JoinHandle<()>) {
        self.live_slots_mut(|slots| {
            if let Some(slot) = slots.get_mut(handle) {
                if slot.gen == gen {
                    slot.task = Some(task);
                    return;
                }
            }
            task.abort();
        });
    }

    fn live_gen_matches(&self, handle: &str, gen: u64) -> bool {
        self.live_slots_mut(|slots| slots.get(handle).is_some_and(|s| s.gen == gen))
    }

    fn clear_live_task(&self, handle: &str, gen: u64) {
        self.live_slots_mut(|slots| {
            if let Some(slot) = slots.get_mut(handle) {
                if slot.gen == gen {
                    slot.task = None;
                }
            }
        });
    }

    async fn has_tabs(&self, handle: &str) -> bool {
        let reg = self.inner.registry.lock().await;
        !reg.infos(handle).is_empty()
    }
}

impl LiveView {
    pub async fn next(&mut self) -> Option<LiveEvent> {
        if !self.hub.live_gen_matches(&self.handle, self.gen) {
            return None;
        }
        let ev = self.events.recv().await?;
        if self.hub.live_gen_matches(&self.handle, self.gen) {
            Some(ev)
        } else {
            None
        }
    }

    pub async fn ack(&mut self) {
        let _ = self.cmd.send(LiveCmd::Ack).await;
    }
}

impl Drop for LiveView {
    fn drop(&mut self) {
        if !self.hub.live_gen_matches(&self.handle, self.gen) {
            return;
        }
        if let Some(tx) = self._drop.take() {
            let _ = tx.send(());
        }
    }
}

async fn live_task(p: LiveTaskParams) {
    let LiveTaskParams {
        hub,
        handle,
        max_width,
        max_height,
        gen,
        event_tx,
        mut cmd_rx,
        mut drop_rx,
    } = p;
    let mut hub_rx = hub.subscribe();
    let mut screencast: Option<ScreencastSession> = None;
    let mut awaiting_ack = false;
    let mut first_frame_sleep = Box::pin(tokio::time::sleep_until(
        Instant::now() + Duration::from_secs(86400),
    ));
    let mut first_frame_armed = false;
    let mut first_frame_retries: u8 = 0;

    let holder = hub.lock().await;
    if !send(&event_tx, &hub, &handle, gen, LiveEvent::Lock(holder)).await {
        hub.clear_live_task(&handle, gen);
        return;
    }

    let settings = hub.settings();
    if !send(&event_tx, &hub, &handle, gen, LiveEvent::Mode(settings)).await {
        hub.clear_live_task(&handle, gen);
        return;
    }

    if !hub.has_tabs(&handle).await {
        if !send(&event_tx, &hub, &handle, gen, LiveEvent::Tabs(vec![])).await {
            hub.clear_live_task(&handle, gen);
            return;
        }
    } else {
        let tabs = hub.tabs_info(&handle).await;
        if !send(&event_tx, &hub, &handle, gen, LiveEvent::Tabs(tabs)).await {
            hub.clear_live_task(&handle, gen);
            return;
        }
        screencast = start_screencast(&hub, &handle, max_width, max_height).await;
        begin_first_frame_cycle(
            &mut first_frame_sleep,
            &mut first_frame_armed,
            &mut first_frame_retries,
        );
    }

    loop {
        if !hub.live_gen_matches(&handle, gen) {
            break;
        }

        tokio::select! {
            frame = next_frame(&mut screencast), if screencast.is_some() && !awaiting_ack => {
                match frame {
                    Some((jpeg, width, height, session_id)) => {
                        if let Some(ref mut s) = screencast {
                            s.pending_session_id = Some(session_id);
                        }
                        if !send(
                            &event_tx,
                            &hub,
                            &handle,
                            gen,
                            LiveEvent::Frame { jpeg, width, height },
                        )
                        .await
                        {
                            break;
                        }
                        awaiting_ack = true;
                        disarm_first_frame(
                            &mut first_frame_sleep,
                            &mut first_frame_armed,
                            &mut first_frame_retries,
                        );
                    }
                    None => {
                        screencast = None;
                        awaiting_ack = false;
                        disarm_first_frame(
                            &mut first_frame_sleep,
                            &mut first_frame_armed,
                            &mut first_frame_retries,
                        );
                    }
                }
            }
            _ = first_frame_sleep.as_mut(), if first_frame_armed
                && screencast.is_some()
                && !awaiting_ack =>
            {
                first_frame_armed = false;
                if first_frame_retries < 5 {
                    first_frame_retries += 1;
                    stop_screencast_if_current(&hub, &handle, gen, &mut screencast).await;
                    screencast =
                        start_screencast(&hub, &handle, max_width, max_height).await;
                    if screencast.is_some() {
                        arm_first_frame(&mut first_frame_sleep, &mut first_frame_armed);
                    }
                }
            }
            hub_ev = hub_rx.recv() => {
                match hub_ev {
                    Ok(HubEvent::Tabs { handle: h }) if h == handle => {
                        awaiting_ack = false;
                        disarm_first_frame(
                            &mut first_frame_sleep,
                            &mut first_frame_armed,
                            &mut first_frame_retries,
                        );
                        stop_screencast_if_current(&hub, &handle, gen, &mut screencast).await;
                        let tabs = hub.tabs_info(&handle).await;
                        if !send(&event_tx, &hub, &handle, gen, LiveEvent::Tabs(tabs.clone())).await {
                            break;
                        }
                        if !tabs.is_empty() {
                            screencast =
                                start_screencast(&hub, &handle, max_width, max_height).await;
                            begin_first_frame_cycle(
                                &mut first_frame_sleep,
                                &mut first_frame_armed,
                                &mut first_frame_retries,
                            );
                        }
                    }
                    Ok(HubEvent::Action { handle: h, kind, rect }) if h == handle => {
                        if !send(
                            &event_tx,
                            &hub,
                            &handle,
                            gen,
                            LiveEvent::Action { kind, rect },
                        )
                        .await
                        {
                            break;
                        }
                    }
                    Ok(HubEvent::Lock { holder }) => {
                        if !send(&event_tx, &hub, &handle, gen, LiveEvent::Lock(holder)).await {
                            break;
                        }
                    }
                    Ok(HubEvent::Mode { settings }) => {
                        awaiting_ack = false;
                        disarm_first_frame(
                            &mut first_frame_sleep,
                            &mut first_frame_armed,
                            &mut first_frame_retries,
                        );
                        stop_screencast_if_current(&hub, &handle, gen, &mut screencast).await;
                        if !send(
                            &event_tx,
                            &hub,
                            &handle,
                            gen,
                            LiveEvent::Mode(settings),
                        )
                        .await
                        {
                            break;
                        }
                        let tabs = hub.tabs_info(&handle).await;
                        if !tabs.is_empty() {
                            screencast =
                                start_screencast(&hub, &handle, max_width, max_height).await;
                            begin_first_frame_cycle(
                                &mut first_frame_sleep,
                                &mut first_frame_armed,
                                &mut first_frame_retries,
                            );
                        }
                    }
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
            cmd = cmd_rx.recv() => {
                match cmd {
                    Some(LiveCmd::Ack) => {
                        if let Some(ref mut s) = screencast {
                            if let Some(session_id) = s.pending_session_id.take() {
                                let _ = s
                                    .page
                                    .ack_screencast(ScreencastFrameAckParams::new(session_id))
                                    .await;
                            }
                        }
                        awaiting_ack = false;
                    }
                    None => break,
                }
            }
            _ = &mut drop_rx => break,
        }
    }

    stop_screencast_if_current(&hub, &handle, gen, &mut screencast).await;
    hub.clear_live_task(&handle, gen);
}

async fn send(
    tx: &mpsc::Sender<LiveEvent>,
    hub: &BrowserHub,
    handle: &str,
    gen: u64,
    ev: LiveEvent,
) -> bool {
    if !hub.live_gen_matches(handle, gen) {
        return false;
    }
    tx.send(ev).await.is_ok()
}

fn begin_first_frame_cycle(sleep: &mut Pin<Box<Sleep>>, armed: &mut bool, retries: &mut u8) {
    *retries = 0;
    arm_first_frame(sleep, armed);
}

fn arm_first_frame(sleep: &mut Pin<Box<Sleep>>, armed: &mut bool) {
    *armed = true;
    sleep
        .as_mut()
        .reset(Instant::now() + Duration::from_millis(500));
}

fn disarm_first_frame(sleep: &mut Pin<Box<Sleep>>, armed: &mut bool, retries: &mut u8) {
    *armed = false;
    *retries = 0;
    sleep
        .as_mut()
        .reset(Instant::now() + Duration::from_secs(86400));
}

async fn next_frame(session: &mut Option<ScreencastSession>) -> Option<(Vec<u8>, u32, u32, i64)> {
    let s = session.as_mut()?;
    let frame = s.frames.next().await?;
    let (jpeg, width, height) = decode_frame(frame.as_ref())?;
    Some((jpeg, width, height, frame.session_id))
}

fn decode_frame(frame: &EventScreencastFrame) -> Option<(Vec<u8>, u32, u32)> {
    let b64 = std::convert::AsRef::<str>::as_ref(&frame.data);
    let jpeg = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    let width = frame.metadata.device_width.round() as u32;
    let height = frame.metadata.device_height.round() as u32;
    Some((jpeg, width, height))
}

async fn start_screencast(
    hub: &BrowserHub,
    handle: &str,
    max_width: u32,
    max_height: u32,
) -> Option<ScreencastSession> {
    for _ in 0..5 {
        if let Some(session) = try_start_screencast(hub, handle, max_width, max_height).await {
            return Some(session);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    None
}

async fn try_start_screencast(
    hub: &BrowserHub,
    handle: &str,
    max_width: u32,
    max_height: u32,
) -> Option<ScreencastSession> {
    let page = hub.active_page_without_create(handle).await?;
    let _ = page.stop_screencast(StopScreencastParams {}).await;
    let frames = page.event_listener::<EventScreencastFrame>().await.ok()?;
    let params = StartScreencastParams::builder()
        .format(StartScreencastFormat::Jpeg)
        .quality(80)
        .max_width(i64::from(max_width))
        .max_height(i64::from(max_height))
        .build();
    if page.start_screencast(params).await.is_err() {
        return None;
    }
    Some(ScreencastSession {
        page,
        frames: Box::pin(frames),
        pending_session_id: None,
    })
}

async fn stop_screencast_if_current(
    hub: &BrowserHub,
    handle: &str,
    gen: u64,
    session: &mut Option<ScreencastSession>,
) {
    if !hub.live_gen_matches(handle, gen) {
        session.take();
        return;
    }
    if let Some(s) = session.take() {
        let page = s.page;
        tokio::spawn(async move {
            let _ = page.stop_screencast(StopScreencastParams {}).await;
        });
    }
}
