//! Real CDP browser actions: navigate, click, fill, press, scroll, screenshot.

use std::time::Duration;

use chromey::cdp::browser_protocol::dom::{GetBoxModelParams, ScrollIntoViewIfNeededParams};
use chromey::cdp::browser_protocol::input::{
    DispatchKeyEventParams, DispatchKeyEventType, DispatchMouseEventParams, DispatchMouseEventType,
    InsertTextParams, MouseButton,
};
use chromey::cdp::browser_protocol::page::{CaptureScreenshotFormat, CaptureScreenshotParams};

use crate::{best_effort_title, connect_err, ActionKind, BrowserError, BrowserHub, Rect};

const MOD_ALT: i64 = 1;
const MOD_CTRL: i64 = 2;
const MOD_META: i64 = 4;
const MOD_SHIFT: i64 = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageState {
    pub url: String,
    pub title: String,
}

struct KeySpec {
    key: String,
    code: String,
    wvk: i64,
    modifiers: i64,
    text: Option<String>,
}

fn parse_key(raw: &str) -> Result<KeySpec, BrowserError> {
    let mut modifiers = 0i64;
    let mut rest = raw;
    loop {
        let prefixed = [
            ("Shift+", MOD_SHIFT),
            ("Control+", MOD_CTRL),
            ("Alt+", MOD_ALT),
            ("Meta+", MOD_META),
        ];
        let mut matched = false;
        for (prefix, bit) in prefixed {
            if let Some(tail) = rest.strip_prefix(prefix) {
                modifiers |= bit;
                rest = tail;
                matched = true;
                break;
            }
        }
        if !matched {
            break;
        }
    }
    if rest.is_empty() {
        return Err(BrowserError::UnsupportedKey(raw.to_string()));
    }

    let named: Option<(&str, &str, i64)> = match rest {
        "Enter" => Some(("Enter", "Enter", 13)),
        "Tab" => Some(("Tab", "Tab", 9)),
        "Escape" => Some(("Escape", "Escape", 27)),
        "Backspace" => Some(("Backspace", "Backspace", 8)),
        "Delete" => Some(("Delete", "Delete", 46)),
        "ArrowUp" => Some(("ArrowUp", "ArrowUp", 38)),
        "ArrowDown" => Some(("ArrowDown", "ArrowDown", 40)),
        "ArrowLeft" => Some(("ArrowLeft", "ArrowLeft", 37)),
        "ArrowRight" => Some(("ArrowRight", "ArrowRight", 39)),
        "Home" => Some(("Home", "Home", 36)),
        "End" => Some(("End", "End", 35)),
        "PageUp" => Some(("PageUp", "PageUp", 33)),
        "PageDown" => Some(("PageDown", "PageDown", 34)),
        " " | "Space" => Some((" ", "Space", 32)),
        _ => None,
    };

    let single =
        rest.chars().next().unwrap_or('\0').is_ascii_graphic() && rest.chars().count() == 1;

    let (key, code, wvk, printable) = if let Some((k, c, w)) = named {
        (k.to_string(), c.to_string(), w, rest != "Enter")
    } else if single {
        let Some(c) = rest.chars().next() else {
            return Err(BrowserError::UnsupportedKey(raw.to_string()));
        };
        let code = if c.is_ascii_alphabetic() {
            format!("Key{}", c.to_ascii_uppercase())
        } else if c.is_ascii_digit() {
            format!("Digit{c}")
        } else {
            String::new()
        };
        (c.to_string(), code, c as i64, true)
    } else {
        return Err(BrowserError::UnsupportedKey(raw.to_string()));
    };

    let text = if modifiers == 0 {
        if rest == "Enter" {
            Some("\r".to_string())
        } else if printable {
            Some(rest.to_string())
        } else {
            None
        }
    } else {
        None
    };

    Ok(KeySpec {
        key,
        code,
        wvk,
        modifiers,
        text,
    })
}

fn connect_err_str(err: impl std::fmt::Display) -> BrowserError {
    BrowserError::Connect(err.to_string())
}

pub(crate) async fn page_jpeg(
    page: &chromey::page::Page,
    quality: i64,
) -> Result<Vec<u8>, BrowserError> {
    let params = CaptureScreenshotParams::builder()
        .format(CaptureScreenshotFormat::Jpeg)
        .quality(quality)
        .build();
    let resp = page.execute(params).await.map_err(connect_err)?;
    let data: String = resp.result.data.into();
    base64::Engine::decode(&base64::engine::general_purpose::STANDARD, data)
        .map_err(|err| BrowserError::Connect(format!("invalid base64 screenshot data: {err}")))
}

fn content_box_rect(val: &[f64]) -> Result<Rect, BrowserError> {
    if val.len() < 8 || !val.len().is_multiple_of(2) {
        return Err(BrowserError::Connect(
            "empty content box for element".to_string(),
        ));
    }
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for pair in val.chunks(2) {
        min_x = min_x.min(pair[0]);
        min_y = min_y.min(pair[1]);
        max_x = max_x.max(pair[0]);
        max_y = max_y.max(pair[1]);
    }
    Ok(Rect {
        x: min_x,
        y: min_y,
        width: max_x - min_x,
        height: max_y - min_y,
    })
}

impl BrowserHub {
    pub async fn navigate(&self, handle: &str, url: &str) -> Result<PageState, BrowserError> {
        let page = self.active_page(handle).await?;
        page.goto(url).await.map_err(connect_err)?;
        let state = self.settle(&page).await?;
        self.emit_action(handle, ActionKind::Navigate, None);
        self.emit_tabs(handle);
        Ok(state)
    }

    pub async fn click(&self, handle: &str, r: &str) -> Result<PageState, BrowserError> {
        let page = self.active_page(handle).await?;
        let backend = self.resolve_ref(handle, r).await?;
        let rect = Self::click_backend(&page, *backend.inner()).await?;
        let state = self.settle(&page).await?;
        self.emit_action(handle, ActionKind::Click, Some(rect));
        Ok(state)
    }

    pub async fn fill(&self, handle: &str, r: &str, text: &str) -> Result<PageState, BrowserError> {
        let page = self.active_page(handle).await?;
        let backend = self.resolve_ref(handle, r).await?;
        let rect = Self::click_backend(&page, *backend.inner()).await?;
        let select = DispatchKeyEventParams::builder()
            .r#type(DispatchKeyEventType::RawKeyDown)
            .key("a")
            .code("KeyA")
            .commands(vec!["selectAll".to_string()])
            .build()
            .map_err(connect_err_str)?;
        page.execute(select).await.map_err(connect_err)?;
        let select_up = DispatchKeyEventParams::builder()
            .r#type(DispatchKeyEventType::KeyUp)
            .key("a")
            .code("KeyA")
            .commands(vec!["selectAll".to_string()])
            .build()
            .map_err(connect_err_str)?;
        page.execute(select_up).await.map_err(connect_err)?;
        if text.is_empty() {
            let down = DispatchKeyEventParams::builder()
                .r#type(DispatchKeyEventType::RawKeyDown)
                .key("Backspace")
                .code("Backspace")
                .windows_virtual_key_code(8)
                .native_virtual_key_code(8)
                .build()
                .map_err(connect_err_str)?;
            page.execute(down).await.map_err(connect_err)?;
            let up = DispatchKeyEventParams::builder()
                .r#type(DispatchKeyEventType::KeyUp)
                .key("Backspace")
                .code("Backspace")
                .windows_virtual_key_code(8)
                .native_virtual_key_code(8)
                .build()
                .map_err(connect_err_str)?;
            page.execute(up).await.map_err(connect_err)?;
        } else {
            let params = InsertTextParams::builder()
                .text(text)
                .build()
                .map_err(connect_err_str)?;
            page.execute(params).await.map_err(connect_err)?;
        }
        let state = self.settle(&page).await?;
        self.emit_action(handle, ActionKind::Fill, Some(rect));
        Ok(state)
    }

    pub async fn press(&self, handle: &str, key: &str) -> Result<PageState, BrowserError> {
        let spec = parse_key(key)?;
        let page = self.active_page(handle).await?;
        self.dispatch_key(&page, &spec).await?;
        let state = self.settle(&page).await?;
        self.emit_action(handle, ActionKind::Press, None);
        Ok(state)
    }

    pub async fn scroll(&self, handle: &str, dx: f64, dy: f64) -> Result<PageState, BrowserError> {
        let page = self.active_page(handle).await?;
        let (width, height) = Self::viewport_size(&page).await;
        let params = DispatchMouseEventParams::builder()
            .r#type(DispatchMouseEventType::MouseWheel)
            .x(width / 2.0)
            .y(height / 2.0)
            .delta_x(dx)
            .delta_y(dy)
            .build()
            .map_err(connect_err_str)?;
        page.execute(params).await.map_err(connect_err)?;
        let state = self.settle(&page).await?;
        self.emit_action(handle, ActionKind::Scroll, None);
        Ok(state)
    }

    pub async fn screenshot(&self, handle: &str) -> Result<Vec<u8>, BrowserError> {
        let page = self.active_page(handle).await?;
        page_jpeg(&page, 60).await
    }

    async fn settle(&self, page: &chromey::page::Page) -> Result<PageState, BrowserError> {
        tokio::time::sleep(Duration::from_millis(150)).await;
        let ready = Self::current_ready_state(page).await;
        if ready == "loading" {
            let _ = tokio::time::timeout(Duration::from_secs(5), page.wait_for_load()).await;
        }
        let url = page.url().await.map_err(connect_err)?.unwrap_or_default();
        let title = best_effort_title(page).await;
        Ok(PageState { url, title })
    }

    async fn current_ready_state(page: &chromey::page::Page) -> String {
        match page.evaluate("document.readyState").await {
            Ok(resp) => resp
                .value()
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            Err(_) => String::new(),
        }
    }

    async fn viewport_size(page: &chromey::page::Page) -> (f64, f64) {
        let fallback = (390.0, 844.0);
        match page
            .evaluate("window.innerWidth + ',' + window.innerHeight")
            .await
        {
            Ok(resp) => {
                let value = resp.value().and_then(|v| v.as_str()).unwrap_or("");
                let mut it = value.split(',');
                let w = it
                    .next()
                    .and_then(|v| v.parse::<f64>().ok())
                    .unwrap_or(fallback.0);
                let h = it
                    .next()
                    .and_then(|v| v.parse::<f64>().ok())
                    .unwrap_or(fallback.1);
                (w, h)
            }
            Err(_) => fallback,
        }
    }

    async fn click_backend(page: &chromey::page::Page, id: i64) -> Result<Rect, BrowserError> {
        let scroll = ScrollIntoViewIfNeededParams::builder()
            .backend_node_id(chromey::cdp::browser_protocol::dom::BackendNodeId::new(id))
            .build();
        page.execute(scroll).await.map_err(connect_err)?;
        let box_resp = page
            .execute(
                GetBoxModelParams::builder()
                    .backend_node_id(chromey::cdp::browser_protocol::dom::BackendNodeId::new(id))
                    .build(),
            )
            .await
            .map_err(connect_err)?;
        let val = &box_resp.result.model.content.0;
        let rect = content_box_rect(val)?;
        let mut cx = 0.0;
        let mut cy = 0.0;
        for pair in val.chunks(2) {
            cx += pair[0];
            cy += pair[1];
        }
        let n = (val.len() / 2) as f64;
        cx /= n;
        cy /= n;
        let move_params = DispatchMouseEventParams::builder()
            .r#type(DispatchMouseEventType::MouseMoved)
            .x(cx)
            .y(cy)
            .build()
            .map_err(connect_err_str)?;
        page.execute(move_params).await.map_err(connect_err)?;
        let pressed = DispatchMouseEventParams::builder()
            .r#type(DispatchMouseEventType::MousePressed)
            .x(cx)
            .y(cy)
            .button(MouseButton::Left)
            .buttons(1)
            .click_count(1)
            .build()
            .map_err(connect_err_str)?;
        page.execute(pressed).await.map_err(connect_err)?;
        let released = DispatchMouseEventParams::builder()
            .r#type(DispatchMouseEventType::MouseReleased)
            .x(cx)
            .y(cy)
            .button(MouseButton::Left)
            .buttons(0)
            .click_count(1)
            .build()
            .map_err(connect_err_str)?;
        page.execute(released).await.map_err(connect_err)?;
        Ok(rect)
    }

    async fn dispatch_key(
        &self,
        page: &chromey::page::Page,
        spec: &KeySpec,
    ) -> Result<(), BrowserError> {
        let event_type = if spec.text.is_some() {
            DispatchKeyEventType::KeyDown
        } else {
            DispatchKeyEventType::RawKeyDown
        };
        let mut down = DispatchKeyEventParams::builder()
            .r#type(event_type)
            .key(spec.key.clone())
            .code(spec.code.clone())
            .windows_virtual_key_code(spec.wvk)
            .native_virtual_key_code(spec.wvk)
            .modifiers(spec.modifiers);
        if let Some(text) = &spec.text {
            down = down.text(text.clone());
        }
        let down = down.build().map_err(connect_err_str)?;
        page.execute(down).await.map_err(connect_err)?;
        let up = DispatchKeyEventParams::builder()
            .r#type(DispatchKeyEventType::KeyUp)
            .key(spec.key.clone())
            .code(spec.code.clone())
            .windows_virtual_key_code(spec.wvk)
            .native_virtual_key_code(spec.wvk)
            .modifiers(spec.modifiers)
            .build()
            .map_err(connect_err_str)?;
        page.execute(up).await.map_err(connect_err)?;
        Ok(())
    }
}
