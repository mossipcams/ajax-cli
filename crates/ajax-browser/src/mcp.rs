//! Task-scoped MCP server over streamable HTTP.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::State;
use axum::http::{Request, StatusCode};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::Router;

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, ServerCapabilities, ServerConfig};
use rmcp::schemars;
use rmcp::service::{RequestContext, RoleServer};
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{tool, tool_handler, tool_router};

use crate::{BrowserError, BrowserHub, TabInfo};

type Resolve = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

pub type Help = Arc<
    dyn Fn(String, String, bool) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send>>
        + Send
        + Sync,
>;

const HELP_OK: &str =
    "Asked the user for help. End your turn now; you will get a message when they are done.";

#[derive(Clone)]
struct TaskHandle(String);

#[derive(Clone)]
struct BrowserMcp {
    hub: BrowserHub,
    help: Help,
    tool_router: ToolRouter<Self>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct SnapshotParams {
    delta: Option<bool>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct NavigateParams {
    url: String,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct RefParams {
    #[serde(rename = "ref")]
    r#ref: String,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct FillParams {
    #[serde(rename = "ref")]
    r#ref: String,
    text: String,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct PressParams {
    key: String,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct ScrollParams {
    dy: f64,
    dx: Option<f64>,
}

#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum TabsAction {
    List,
    Open,
    Close,
    Switch,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct TabsParams {
    action: TabsAction,
    url: Option<String>,
    tab: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct EmptyParams {}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct RequestHelpParams {
    reason: String,
    needs_headed: Option<bool>,
}

fn call(text: String) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(text)])
}

fn error_result(err: BrowserError) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(err.to_string())])
}

fn error_text(text: &str) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(text)])
}

fn page_text(state: &crate::PageState) -> String {
    format!("url: {}\ntitle: {}", state.url, state.title)
}

async fn append_frame_line(hub: &BrowserHub, handle: &str, text: &mut String) {
    if let Some(id) = hub.capture_frame(handle).await {
        text.push('\n');
        text.push_str(&format!("frame: {id}"));
    }
}

async fn page_result(hub: &BrowserHub, handle: &str, state: crate::PageState) -> CallToolResult {
    let mut text = page_text(&state);
    append_frame_line(hub, handle, &mut text).await;
    call(text)
}

impl BrowserMcp {
    fn new(hub: BrowserHub, help: Help) -> Self {
        Self {
            hub,
            help,
            tool_router: Self::tool_router(),
        }
    }

    fn handle_from(ctx: &RequestContext<RoleServer>) -> Option<&str> {
        let parts = ctx.extensions.get::<axum::http::request::Parts>()?;
        parts
            .extensions
            .get::<TaskHandle>()
            .map(|handle| handle.0.as_str())
    }

    async fn refresh_active_tab(hub: &BrowserHub, handle: &str, infos: &mut [TabInfo]) {
        let Ok(page) = hub.active_page(handle).await else {
            return;
        };
        let url = match page.url().await {
            Ok(Some(url)) => url,
            Ok(None) => String::new(),
            Err(_) => return,
        };
        let title = match page.get_title().await {
            Ok(Some(title)) => title,
            _ => String::new(),
        };
        for info in infos.iter_mut() {
            if info.active {
                info.url = url.clone();
                info.title = title.clone();
            }
        }
    }
}

#[tool_router]
impl BrowserMcp {
    #[tool(
        description = "Page outline with [ref] ids. delta=true returns only changes since the last snapshot."
    )]
    async fn browser_snapshot(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(req): Parameters<SnapshotParams>,
    ) -> CallToolResult {
        let Some(handle) = Self::handle_from(&ctx) else {
            return error_result(BrowserError::Connect("missing task handle".to_string()));
        };
        match self.hub.snapshot(handle, req.delta.unwrap_or(false)).await {
            Ok(text) => call(text),
            Err(err) => error_result(err),
        }
    }

    #[tool(description = "Open a URL in this task's current tab.")]
    async fn browser_navigate(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(req): Parameters<NavigateParams>,
    ) -> CallToolResult {
        let Some(handle) = Self::handle_from(&ctx) else {
            return error_result(BrowserError::Connect("missing task handle".to_string()));
        };
        match self.hub.navigate(handle, &req.url).await {
            Ok(state) => page_result(&self.hub, handle, state).await,
            Err(err) => error_result(err),
        }
    }

    #[tool(description = "Click the element with this ref from browser_snapshot.")]
    async fn browser_click(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(req): Parameters<RefParams>,
    ) -> CallToolResult {
        let Some(handle) = Self::handle_from(&ctx) else {
            return error_result(BrowserError::Connect("missing task handle".to_string()));
        };
        match self.hub.click(handle, &req.r#ref).await {
            Ok(state) => page_result(&self.hub, handle, state).await,
            Err(err) => error_result(err),
        }
    }

    #[tool(description = "Replace the text in the field with this ref.")]
    async fn browser_fill(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(req): Parameters<FillParams>,
    ) -> CallToolResult {
        let Some(handle) = Self::handle_from(&ctx) else {
            return error_result(BrowserError::Connect("missing task handle".to_string()));
        };
        match self.hub.fill(handle, &req.r#ref, &req.text).await {
            Ok(state) => page_result(&self.hub, handle, state).await,
            Err(err) => error_result(err),
        }
    }

    #[tool(description = "Press a key, e.g. Enter, Tab, Escape, Control+A.")]
    async fn browser_press(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(req): Parameters<PressParams>,
    ) -> CallToolResult {
        let Some(handle) = Self::handle_from(&ctx) else {
            return error_result(BrowserError::Connect("missing task handle".to_string()));
        };
        match self.hub.press(handle, &req.key).await {
            Ok(state) => page_result(&self.hub, handle, state).await,
            Err(err) => error_result(err),
        }
    }

    #[tool(description = "Scroll the page by pixels; positive dy scrolls down.")]
    async fn browser_scroll(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(req): Parameters<ScrollParams>,
    ) -> CallToolResult {
        let Some(handle) = Self::handle_from(&ctx) else {
            return error_result(BrowserError::Connect("missing task handle".to_string()));
        };
        match self.hub.scroll(handle, req.dx.unwrap_or(0.0), req.dy).await {
            Ok(state) => page_result(&self.hub, handle, state).await,
            Err(err) => error_result(err),
        }
    }

    #[tool(description = "List, open, close or switch this task's tabs.")]
    async fn browser_tabs(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(req): Parameters<TabsParams>,
    ) -> CallToolResult {
        let Some(handle) = Self::handle_from(&ctx) else {
            return error_result(BrowserError::Connect("missing task handle".to_string()));
        };
        let action = req.action.clone();
        let result = match &req.action {
            TabsAction::List => Ok(()),
            TabsAction::Open => {
                let Some(url) = req.url.clone() else {
                    return error_text("url is required for open action");
                };
                self.hub.open_tab(handle, &url).await.map(|_| ())
            }
            TabsAction::Close => {
                let Some(tab) = req.tab.clone() else {
                    return error_text("tab is required for close action");
                };
                self.hub
                    .close_tab(handle, crate::TabId(tab))
                    .await
                    .map(|_| ())
            }
            TabsAction::Switch => {
                let Some(tab) = req.tab.clone() else {
                    return error_text("tab is required for switch action");
                };
                self.hub
                    .activate_tab(handle, crate::TabId(tab))
                    .await
                    .map(|_| ())
            }
        };
        if let Err(err) = result {
            return error_result(err);
        }
        match self.hub.tabs(handle).await {
            Ok(mut infos) => {
                if matches!(action, TabsAction::List) {
                    Self::refresh_active_tab(&self.hub, handle, &mut infos).await;
                }
                let mut text = String::new();
                for info in infos {
                    let marker = if info.active { "*" } else { " " };
                    text.push_str(&format!(
                        "{} {} {} {}\n",
                        info.id, marker, info.url, info.title
                    ));
                }
                let mut text = text.trim_end().to_string();
                if matches!(action, TabsAction::Open | TabsAction::Switch) {
                    append_frame_line(&self.hub, handle, &mut text).await;
                }
                call(text)
            }
            Err(err) => error_result(err),
        }
    }

    #[tool(
        description = "Ask the user to take over this task's browser for a login, MFA or CAPTCHA. Then end your turn."
    )]
    async fn browser_request_help(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(req): Parameters<RequestHelpParams>,
    ) -> CallToolResult {
        let Some(handle) = Self::handle_from(&ctx) else {
            return error_result(BrowserError::Connect("missing task handle".to_string()));
        };
        let needs_headed = req.needs_headed.unwrap_or(false);
        match (self.help)(handle.to_string(), req.reason, needs_headed).await {
            Ok(()) => call(HELP_OK.to_string()),
            Err(err) => error_text(&err),
        }
    }

    #[tool(description = "JPEG image of the visible page.")]
    async fn browser_screenshot(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(_req): Parameters<EmptyParams>,
    ) -> CallToolResult {
        let Some(handle) = Self::handle_from(&ctx) else {
            return error_result(BrowserError::Connect("missing task handle".to_string()));
        };
        match self.hub.screenshot(handle).await {
            Ok(jpeg) => CallToolResult::success(vec![ContentBlock::image(
                base64::Engine::encode(&base64::engine::general_purpose::STANDARD, jpeg),
                "image/jpeg",
            )]),
            Err(err) => error_result(err),
        }
    }
}

#[tool_handler(router = self.tool_router)]
impl rmcp::ServerHandler for BrowserMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }
}

fn host_allowed(host: &str) -> bool {
    let hostname = if let Some(end) = host.find(']') {
        &host[..=end]
    } else if let Some((head, _)) = host.split_once(':') {
        head
    } else {
        host
    };
    hostname == "127.0.0.1" || hostname == "localhost" || hostname == "[::1]"
}

async fn auth_layer(
    State(resolve): State<Resolve>,
    mut req: Request<Body>,
    next: middleware::Next,
) -> Response {
    let host = req
        .headers()
        .get(axum::http::header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();
    if !host_allowed(&host) {
        return (StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    let auth = req
        .headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();
    let token = auth.split_once(' ').map(|(scheme, token)| {
        if scheme.eq_ignore_ascii_case("bearer") {
            token.trim().to_string()
        } else {
            String::new()
        }
    });
    let Some(token) = token.filter(|token| !token.is_empty()) else {
        return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    };
    let Some(handle) = resolve(&token) else {
        return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    };
    req.extensions_mut().insert(TaskHandle(handle));
    next.run(req).await
}

pub async fn serve_mcp(
    hub: BrowserHub,
    listener: tokio::net::TcpListener,
    resolve: Resolve,
    help: Help,
) -> std::io::Result<()> {
    let config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true);
    let service = StreamableHttpService::new(
        move || Ok::<_, std::io::Error>(BrowserMcp::new(hub.clone(), help.clone())),
        Arc::new(NeverSessionManager::default()),
        config,
    );
    let app = Router::new()
        .route_service("/mcp", service)
        .layer(middleware::from_fn_with_state(resolve, auth_layer));
    axum::serve(listener, app).await
}
