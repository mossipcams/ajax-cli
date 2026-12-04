//! Real CDP user input while the user holds the takeover lock.

use chromey::cdp::browser_protocol::input::{
    DispatchKeyEventParams, DispatchKeyEventType, DispatchMouseEventParams, DispatchMouseEventType,
    DispatchTouchEventReturns, DispatchTouchEventType, InsertTextParams, MouseButton, TouchPoint,
};

use chromey::cdp::browser_protocol::page::{
    GetNavigationHistoryParams, NavigateToHistoryEntryParams, ReloadParams,
};
use serde::Serialize;

use crate::actions::{connect_err_str, parse_key};
use crate::{connect_err, BrowserError, BrowserHub, TabId};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryAction {
    Back,
    Forward,
    Reload,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchPhase {
    Start,
    Move,
    End,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct FieldRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

const FIELDS_SCRIPT: &str = r#"(() => {
  const skip = new Set(['button','submit','reset','checkbox','radio','file','image','range','color','hidden']);
  const vw = window.innerWidth;
  const vh = window.innerHeight;
  const out = [];
  for (const el of document.querySelectorAll('textarea, [contenteditable], input')) {
    if (out.length >= 50) break;
    if (el.tagName === 'INPUT') {
      const t = (el.type || 'text').toLowerCase();
      if (skip.has(t)) continue;
    } else if (el.getAttribute('contenteditable') === 'false') {
      continue;
    }
    if (el.disabled || el.readOnly) continue;
    const style = getComputedStyle(el);
    if (style.visibility === 'hidden') continue;
    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) continue;
    if (r.right < 0 || r.bottom < 0 || r.left > vw || r.top > vh) continue;
    out.push({ x: r.x, y: r.y, width: r.width, height: r.height });
    for (const label of el.labels ?? []) {
      if (out.length >= 50) break;
      const lr = label.getBoundingClientRect();
      if (lr.width <= 0 || lr.height <= 0) continue;
      if (lr.right < 0 || lr.bottom < 0 || lr.left > vw || lr.top > vh) continue;
      out.push({ x: lr.x, y: lr.y, width: lr.width, height: lr.height });
    }
  }
  return out;
})()"#;

impl BrowserHub {
    pub async fn user_tap(&self, handle: &str, x: f64, y: f64) -> Result<(), BrowserError> {
        self.require_user_lock(handle).await?;
        let page = self.active_page_for_user(handle).await?;
        tap_at(&page, x, y).await
    }

    pub async fn user_scroll(
        &self,
        handle: &str,
        x: f64,
        y: f64,
        dx: f64,
        dy: f64,
    ) -> Result<(), BrowserError> {
        self.require_user_lock(handle).await?;
        let page = self.active_page_for_user(handle).await?;
        wheel_at(&page, x, y, dx, dy).await
    }

    pub async fn user_touch(
        &self,
        handle: &str,
        phase: TouchPhase,
        x: f64,
        y: f64,
    ) -> Result<(), BrowserError> {
        self.require_user_lock(handle).await?;
        let page = self.active_page_unprepared(handle).await?;
        touch_at(&page, phase, x, y).await
    }

    async fn active_page_unprepared(
        &self,
        handle: &str,
    ) -> Result<chromey::page::Page, BrowserError> {
        let existing = {
            let reg = self.inner.registry.lock().await;
            reg.infos(handle).into_iter().find(|t| t.active)
        };
        let Some(info) = existing else {
            return Err(BrowserError::NoActiveTab);
        };
        let browser = self.browser().await?;
        Self::page_for_target(&browser, &info.id.0)
            .await
            .ok_or(BrowserError::NoActiveTab)
    }

    pub async fn user_text(&self, handle: &str, text: &str) -> Result<(), BrowserError> {
        self.require_user_lock(handle).await?;
        let page = self.active_page_for_user(handle).await?;
        insert_text(&page, text).await
    }

    pub async fn user_key(&self, handle: &str, key: &str) -> Result<(), BrowserError> {
        self.require_user_lock(handle).await?;
        let spec = parse_key(key)?;
        let page = self.active_page_for_user(handle).await?;
        dispatch_key(&page, &spec).await
    }

    pub async fn user_switch_tab(&self, handle: &str, tab_id: &str) -> Result<(), BrowserError> {
        self.require_user_lock(handle).await?;
        self.require_owned(handle, &TabId(tab_id.to_string()))
            .await?;
        {
            let mut reg = self.inner.registry.lock().await;
            reg.set_active(handle, &TabId(tab_id.to_string()));
        }
        self.persist_tabs().await?;
        self.emit_tabs(handle);
        Ok(())
    }

    pub async fn user_navigate(&self, handle: &str, url: &str) -> Result<(), BrowserError> {
        self.require_user_lock(handle).await?;
        let has_tabs = {
            let reg = self.inner.registry.lock().await;
            !reg.infos(handle).is_empty()
        };
        if !has_tabs {
            self.open_tab_unchecked(handle, url).await?;
            return Ok(());
        }
        let page = self.active_page_for_user(handle).await?;
        page.goto(url).await.map_err(connect_err)?;
        self.persist_tabs().await?;
        self.emit_tabs(handle);
        Ok(())
    }

    pub async fn user_history(
        &self,
        handle: &str,
        action: HistoryAction,
    ) -> Result<(), BrowserError> {
        self.require_user_lock(handle).await?;
        let page = self.active_page_for_user(handle).await?;
        let pre_url = page.url().await.ok().flatten();
        let mut navigated = false;
        match action {
            HistoryAction::Back => {
                let hist = page
                    .execute(GetNavigationHistoryParams {})
                    .await
                    .map_err(connect_err)?
                    .result;
                let idx = hist.current_index;
                if idx > 0 {
                    if let Some(entry) = hist.entries.get((idx - 1) as usize) {
                        page.execute(NavigateToHistoryEntryParams::new(entry.id))
                            .await
                            .map_err(connect_err)?;
                        navigated = true;
                    }
                }
            }
            HistoryAction::Forward => {
                let hist = page
                    .execute(GetNavigationHistoryParams {})
                    .await
                    .map_err(connect_err)?
                    .result;
                let next = hist.current_index + 1;
                if let Some(entry) = hist.entries.get(next as usize) {
                    page.execute(NavigateToHistoryEntryParams::new(entry.id))
                        .await
                        .map_err(connect_err)?;
                    navigated = true;
                }
            }
            HistoryAction::Reload => {
                page.execute(ReloadParams::default())
                    .await
                    .map_err(connect_err)?;
                navigated = true;
            }
        }
        if navigated {
            let _ = page.wait_for_navigation().await;
            if matches!(action, HistoryAction::Back | HistoryAction::Forward) {
                for _ in 0..50 {
                    match (&pre_url, page.url().await.ok().flatten()) {
                        (Some(pre), Some(next)) if *pre != next => break,
                        _ => tokio::time::sleep(std::time::Duration::from_millis(100)).await,
                    }
                }
            }
        }
        self.persist_tabs().await?;
        self.emit_tabs(handle);
        Ok(())
    }

    pub async fn user_fields(&self, handle: &str) -> Result<Vec<FieldRect>, BrowserError> {
        self.require_user_lock(handle).await?;
        let Some(page) = self.active_page_without_create(handle).await else {
            return Err(BrowserError::NoActiveTab);
        };
        let resp = page.evaluate(FIELDS_SCRIPT).await.map_err(connect_err)?;
        let value = resp.value().unwrap_or(&serde_json::Value::Null);
        let arr = value.as_array().ok_or(BrowserError::Connect(
            "fields script did not return an array".to_string(),
        ))?;
        let mut rects = Vec::with_capacity(arr.len().min(50));
        for item in arr.iter().take(50) {
            let (Some(x), Some(y), Some(width), Some(height)) = (
                item.get("x").and_then(|v| v.as_f64()),
                item.get("y").and_then(|v| v.as_f64()),
                item.get("width").and_then(|v| v.as_f64()),
                item.get("height").and_then(|v| v.as_f64()),
            ) else {
                continue;
            };
            if !x.is_finite()
                || !y.is_finite()
                || !width.is_finite()
                || !height.is_finite()
                || width <= 0.0
                || height <= 0.0
            {
                continue;
            }
            rects.push(FieldRect {
                x,
                y,
                width,
                height,
            });
        }
        Ok(rects)
    }

    async fn active_page_for_user(
        &self,
        handle: &str,
    ) -> Result<chromey::page::Page, BrowserError> {
        let existing = {
            let reg = self.inner.registry.lock().await;
            reg.infos(handle).into_iter().find(|t| t.active)
        };
        let Some(info) = existing else {
            return Err(BrowserError::NoActiveTab);
        };
        let browser = self.browser().await?;
        let page = Self::page_for_target(&browser, &info.id.0)
            .await
            .ok_or(BrowserError::NoActiveTab)?;
        let settings = self.settings();
        let view_size = self.view_size();
        crate::chrome::prepare_new_page(&browser, &page, settings, view_size).await?;
        Ok(page)
    }
}

pub(crate) async fn tap_at(page: &chromey::page::Page, x: f64, y: f64) -> Result<(), BrowserError> {
    let move_params = DispatchMouseEventParams::builder()
        .r#type(DispatchMouseEventType::MouseMoved)
        .x(x)
        .y(y)
        .build()
        .map_err(connect_err_str)?;
    page.execute(move_params).await.map_err(connect_err)?;
    let pressed = DispatchMouseEventParams::builder()
        .r#type(DispatchMouseEventType::MousePressed)
        .x(x)
        .y(y)
        .button(MouseButton::Left)
        .buttons(1)
        .click_count(1)
        .build()
        .map_err(connect_err_str)?;
    page.execute(pressed).await.map_err(connect_err)?;
    let released = DispatchMouseEventParams::builder()
        .r#type(DispatchMouseEventType::MouseReleased)
        .x(x)
        .y(y)
        .button(MouseButton::Left)
        .buttons(0)
        .click_count(1)
        .build()
        .map_err(connect_err_str)?;
    page.execute(released).await.map_err(connect_err)?;
    Ok(())
}

pub(crate) async fn wheel_at(
    page: &chromey::page::Page,
    x: f64,
    y: f64,
    dx: f64,
    dy: f64,
) -> Result<(), BrowserError> {
    let params = DispatchMouseEventParams::builder()
        .r#type(DispatchMouseEventType::MouseWheel)
        .x(x)
        .y(y)
        .delta_x(dx)
        .delta_y(dy)
        .build()
        .map_err(connect_err_str)?;
    page.execute(params).await.map_err(connect_err)?;
    Ok(())
}

async fn touch_at(
    page: &chromey::page::Page,
    phase: TouchPhase,
    x: f64,
    y: f64,
) -> Result<(), BrowserError> {
    let event_type = match phase {
        TouchPhase::Start => DispatchTouchEventType::TouchStart,
        TouchPhase::Move => DispatchTouchEventType::TouchMove,
        TouchPhase::End => DispatchTouchEventType::TouchEnd,
        TouchPhase::Cancel => DispatchTouchEventType::TouchCancel,
    };
    let points = match phase {
        TouchPhase::Start | TouchPhase::Move => vec![TouchPoint::new(x, y)],
        TouchPhase::End | TouchPhase::Cancel => Vec::new(),
    };
    let params = RawTouchCommand {
        r#type: event_type,
        touch_points: points,
    };
    page.execute(params).await.map_err(connect_err)?;
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
struct RawTouchCommand {
    #[serde(rename = "type")]
    r#type: DispatchTouchEventType,
    #[serde(rename = "touchPoints")]
    touch_points: Vec<TouchPoint>,
}

impl chromey::Method for RawTouchCommand {
    fn identifier(&self) -> chromey::types::MethodId {
        "Input.dispatchTouchEvent".into()
    }
}

impl chromey::Command for RawTouchCommand {
    type Response = DispatchTouchEventReturns;
}

pub(crate) async fn insert_text(
    page: &chromey::page::Page,
    text: &str,
) -> Result<(), BrowserError> {
    let params = InsertTextParams::builder()
        .text(text)
        .build()
        .map_err(connect_err_str)?;
    page.execute(params).await.map_err(connect_err)?;
    Ok(())
}

pub(crate) async fn dispatch_key(
    page: &chromey::page::Page,
    spec: &crate::actions::KeySpec,
) -> Result<(), BrowserError> {
    use crate::actions::KeySpec;
    let KeySpec {
        key,
        code,
        wvk,
        modifiers,
        text,
    } = spec;
    let event_type = if text.is_some() {
        DispatchKeyEventType::KeyDown
    } else {
        DispatchKeyEventType::RawKeyDown
    };
    let mut down = DispatchKeyEventParams::builder()
        .r#type(event_type)
        .key(key.clone())
        .code(code.clone())
        .windows_virtual_key_code(*wvk)
        .native_virtual_key_code(*wvk)
        .modifiers(*modifiers);
    if let Some(text) = text {
        down = down.text(text.clone());
    }
    let down = down.build().map_err(connect_err_str)?;
    page.execute(down).await.map_err(connect_err)?;
    let up = DispatchKeyEventParams::builder()
        .r#type(DispatchKeyEventType::KeyUp)
        .key(key.clone())
        .code(code.clone())
        .windows_virtual_key_code(*wvk)
        .native_virtual_key_code(*wvk)
        .modifiers(*modifiers)
        .build()
        .map_err(connect_err_str)?;
    page.execute(up).await.map_err(connect_err)?;
    Ok(())
}
