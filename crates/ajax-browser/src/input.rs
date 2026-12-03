//! Real CDP user input while the user holds the takeover lock.

use chromey::cdp::browser_protocol::input::{
    DispatchKeyEventParams, DispatchKeyEventType, DispatchMouseEventParams, DispatchMouseEventType,
    InsertTextParams, MouseButton,
};

use crate::actions::{connect_err_str, parse_key};
use crate::{connect_err, BrowserError, BrowserHub, TabId};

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
