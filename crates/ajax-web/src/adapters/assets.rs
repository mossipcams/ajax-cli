use std::sync::OnceLock;

pub struct StaticAsset {
    pub content_type: &'static str,
    pub body: &'static [u8],
}

pub fn browser_shell_html() -> String {
    let version = app_version();
    let mut html =
        include_str!("../../web/dist/index.html").replace("__AJAX_APP_VERSION__", version);
    if !html.contains("ajax-boot-paint") {
        html = html.replacen(
            "<head>",
            "<head>\n  <style id=\"ajax-boot-paint\">html,body,#app{background:#161616;color:#e6e6e6;margin:0;min-height:100%}</style>",
            1,
        );
    }
    html = html
        .replace(
            "src=\"/app.js\"",
            &format!("src=\"{}\"", versioned_asset_path("app.js")),
        )
        .replace(
            "href=\"/app.css\"",
            &format!("href=\"{}\"", versioned_asset_path("app.css")),
        );
    html = html.replace(
        "<title>Ajax Cockpit</title>",
        &format!("<title>Ajax Cockpit {version}</title>"),
    );
    html
}

pub fn shell_version_from_assets(
    index_html: &[u8],
    app_js: &[u8],
    app_css: &[u8],
    terminal_js: &[u8],
) -> String {
    const FNV_OFFSET: u64 = 14695981039346656037;
    const FNV_PRIME: u64 = 1099511628211;
    let mut hash: u64 = FNV_OFFSET;
    for asset in [index_html, app_js, app_css, terminal_js] {
        for &byte in asset {
            hash ^= byte as u64;
            hash = hash.wrapping_mul(FNV_PRIME);
        }
    }
    format!("{}-{:016x}", env!("CARGO_PKG_VERSION"), hash)
}

pub fn app_version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| {
        shell_version_from_assets(
            include_bytes!("../../web/dist/index.html"),
            include_bytes!("../../web/dist/app.js"),
            include_bytes!("../../web/dist/app.css"),
            include_bytes!("../../web/dist/terminal.js"),
        )
    })
}

pub const VERSIONED_ASSET_PREFIX: &str = "/v/";

const VERSIONED_ASSET_FILES: [&str; 3] = ["app.js", "app.css", "terminal.js"];

pub fn versioned_asset_path(file: &str) -> String {
    format!("{VERSIONED_ASSET_PREFIX}{}/{file}", app_version())
}

pub fn versioned_static_asset(version: &str, file: &str) -> Option<StaticAsset> {
    if version != app_version() || !VERSIONED_ASSET_FILES.contains(&file) {
        return None;
    }
    static_asset(&format!("/{file}"))
}

pub fn static_asset(path: &str) -> Option<StaticAsset> {
    match path {
        "/app.css" => Some(StaticAsset {
            content_type: "text/css; charset=utf-8",
            body: include_bytes!("../../web/dist/app.css"),
        }),
        "/app.js" => Some(StaticAsset {
            content_type: "text/javascript; charset=utf-8",
            body: include_bytes!("../../web/dist/app.js"),
        }),
        "/terminal.js" => Some(StaticAsset {
            content_type: "text/javascript; charset=utf-8",
            body: include_bytes!("../../web/dist/terminal.js"),
        }),
        "/manifest.webmanifest" => Some(StaticAsset {
            content_type: "application/manifest+json",
            body: include_bytes!("../../web/dist/manifest.webmanifest"),
        }),
        "/icons/apple-touch-icon.png" => Some(StaticAsset {
            content_type: "image/png",
            body: include_bytes!("../../web/dist/icons/apple-touch-icon.png"),
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        app_version, browser_shell_html, shell_version_from_assets, static_asset,
        versioned_asset_path, versioned_static_asset,
    };

    #[test]
    fn shell_loads_entry_assets_from_the_build_directory() {
        let shell = browser_shell_html();
        let version = app_version();
        assert!(shell.contains(&format!("src=\"/v/{version}/app.js\"")));
        assert!(shell.contains(&format!("href=\"/v/{version}/app.css\"")));
        assert!(!shell.contains("src=\"/app.js\""));
        assert!(!shell.contains("href=\"/app.css\""));
        assert!(!shell.contains("?v="));
    }

    #[test]
    fn versioned_assets_resolve_only_for_the_embedded_build() {
        let version = app_version();
        for file in ["app.js", "app.css", "terminal.js"] {
            let asset = versioned_static_asset(version, file).expect(file);
            assert_eq!(asset.body, static_asset(&format!("/{file}")).unwrap().body);
            assert_eq!(versioned_asset_path(file), format!("/v/{version}/{file}"));
            assert!(versioned_static_asset("0.0.0-0000000000000000", file).is_none());
        }
        assert!(versioned_static_asset(version, "icons/apple-touch-icon.png").is_none());
        assert!(versioned_static_asset(version, "../app.js").is_none());
    }

    #[test]
    fn assets_adapter_embeds_browser_shell() {
        assert!(browser_shell_html().contains("<!doctype html>"));
    }

    #[test]
    fn static_assets_are_raw_and_use_one_bare_module_graph() {
        let raw_app = include_bytes!("../../web/dist/app.js");
        let raw_terminal = include_bytes!("../../web/dist/terminal.js");

        let app = static_asset("/app.js").expect("app.js must exist");
        let terminal = static_asset("/terminal.js").expect("terminal.js must exist");

        assert_eq!(app.body, raw_app);
        assert_eq!(terminal.body, raw_terminal);

        for (path, body) in [("/app.js", app.body), ("/terminal.js", terminal.body)] {
            let body = std::str::from_utf8(body).expect("chunk must be utf8");
            for versioned_edge in [
                "\"./app.js?v=",
                "\"./terminal.js?v=",
                "import(\"./terminal.js?v=",
            ] {
                assert!(
                    !body.contains(versioned_edge),
                    "{path} must not rewrite module edges with {versioned_edge}"
                );
            }
            for sibling in ["./app.js", "./terminal.js"] {
                if body.contains(sibling) {
                    assert!(
                        body.contains(&format!("\"{sibling}\"")),
                        "{path} must keep bare sibling import {sibling}"
                    );
                    assert!(
                        !body.contains(&format!("\"{sibling}?v=")),
                        "{path} must not version sibling import {sibling}"
                    );
                }
            }
        }

        let terminal_body = std::str::from_utf8(terminal.body).expect("utf8");
        assert!(
            terminal_body.contains("\"./app.js\""),
            "terminal.js must back-import the entry chunk at the bare URL"
        );
    }

    #[test]
    fn app_version_is_stable_and_carries_crate_version() {
        let version = app_version();
        assert!(version.starts_with(env!("CARGO_PKG_VERSION")));
        assert_eq!(version, app_version());
    }

    #[test]
    fn app_version_changes_when_any_embedded_asset_changes() {
        let baseline = shell_version_from_assets(
            b"<!doctype html>",
            b"console.log('a');",
            b"body { color: black; }",
            b"/* terminal a */",
        );
        let changed = shell_version_from_assets(
            b"<!doctype html>",
            b"console.log('b');",
            b"body { color: black; }",
            b"/* terminal a */",
        );

        assert_ne!(baseline, changed);
    }

    #[test]
    fn assets_adapter_serves_stylesheet() {
        let asset = static_asset("/app.css").unwrap();
        assert_eq!(asset.content_type, "text/css; charset=utf-8");
        assert!(!asset.body.is_empty());
    }

    #[test]
    fn assets_adapter_serves_app_script_asset() {
        let asset = static_asset("/app.js").unwrap();
        assert_eq!(asset.content_type, "text/javascript; charset=utf-8");
        assert!(!asset.body.is_empty());
    }

    #[test]
    fn assets_adapter_serves_terminal_script_asset() {
        let asset = static_asset("/terminal.js").unwrap();
        assert_eq!(asset.content_type, "text/javascript; charset=utf-8");
        assert!(!asset.body.is_empty());
    }
}
