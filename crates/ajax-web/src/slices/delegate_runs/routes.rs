use ajax_core::{adapters::agent::PI_DEFAULT_MODEL, models::AgentClient};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Route {
    pub key: &'static str,
    pub harness: &'static str,
    pub model: &'static str,
}

pub(super) const ROUTES: [Route; 5] = [
    Route {
        key: "local",
        harness: "pi",
        model: PI_DEFAULT_MODEL,
    },
    Route {
        key: "cursor",
        harness: "cursor",
        model: "composer-2.5",
    },
    Route {
        key: "deepseek",
        harness: "pi",
        model: "opencode-go/deepseek-v4.1-flash",
    },
    Route {
        key: "codex",
        harness: "codex",
        model: "gpt-6-astra",
    },
    Route {
        key: "haiku",
        harness: "claude",
        model: "claude-haiku-5-5",
    },
];

pub(super) const AUTO: [&str; 3] = ["local", "deepseek", "cursor"];

pub(super) fn named(name: &str) -> Option<Route> {
    let trimmed = name.trim();
    ROUTES.iter().copied().find(|route| {
        route.key.eq_ignore_ascii_case(trimmed)
            || route.model == trimmed
            || route.model.rsplit('/').next() == Some(trimmed)
    })
}

pub(super) fn client(route: Route) -> AgentClient {
    match route.harness {
        "pi" => AgentClient::Pi,
        "cursor" => AgentClient::Cursor,
        "codex" => AgentClient::Codex,
        "claude" => AgentClient::Claude,
        _ => AgentClient::Pi,
    }
}

pub(super) fn is_local(model: &str) -> bool {
    model.starts_with("local/")
}

pub(super) fn default_auto() -> Route {
    AUTO.iter()
        .find_map(|key| ROUTES.iter().copied().find(|route| route.key == *key))
        .unwrap_or(ROUTES[0])
}

pub(super) fn next_auto(tried: &[String], down: impl Fn(&Route) -> bool) -> Option<Route> {
    AUTO.iter().find_map(|key| {
        let route = ROUTES.iter().copied().find(|route| route.key == *key)?;
        if tried.iter().any(|seen| seen == key) || down(&route) {
            None
        } else {
            Some(route)
        }
    })
}

pub(super) fn route_id(harness: &str, model: &str) -> String {
    format!("{harness}/{model}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RouteFailure {
    ServerDown,
    Provider,
    Unavailable,
}

impl RouteFailure {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::ServerDown => "server_down",
            Self::Provider => "provider_error",
            Self::Unavailable => "unavailable",
        }
    }
}

pub(super) fn classify(error: &str) -> Option<RouteFailure> {
    let lower = error.to_lowercase();
    const UNAVAILABLE: &[&str] = &[
        "upgrade your plan",
        "insufficient_quota",
        "exceeded your current quota",
        "usage limit",
        "401 unauthorized",
        "incorrect api key",
        "invalid api key",
        "not logged in",
        "authentication required",
        "please log in",
        "please sign in",
        "429 too many requests",
        "rate limit exceeded",
        "rate limited",
    ];
    const PROVIDER: &[&str] = &[
        "context size has been exceeded",
        "econnreset",
        "connection reset",
        "connection closed",
        "connection error",
        "socket hang up",
        "fetch failed",
        "overloaded",
        "internal server error",
        "502 bad gateway",
        "503 service unavailable",
        "504 gateway timeout",
    ];
    if UNAVAILABLE.iter().any(|needle| lower.contains(needle)) {
        return Some(RouteFailure::Unavailable);
    }
    if PROVIDER.iter().any(|needle| lower.contains(needle)) {
        return Some(RouteFailure::Provider);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(key: &str) -> Route {
        named(key).expect("known route")
    }

    #[test]
    fn named_by_key() {
        assert_eq!(route("local").model, PI_DEFAULT_MODEL);
        assert_eq!(route("cursor").harness, "cursor");
        assert_eq!(route("CURSOR").model, "composer-2.5");
        assert_eq!(route("  deepseek  ").harness, "pi");
    }

    #[test]
    fn named_by_full_id_and_bare_id() {
        assert_eq!(
            named("opencode-go/deepseek-v4.1-flash").unwrap().key,
            "deepseek"
        );
        assert_eq!(named("deepseek-v4.1-flash").unwrap().key, "deepseek");
        assert_eq!(named("composer-2.5").unwrap().key, "cursor");
        assert_eq!(named("gpt-6-astra").unwrap().key, "codex");
        assert_eq!(named("claude-haiku-5-5").unwrap().key, "haiku");
    }

    #[test]
    fn named_unknown_is_none() {
        assert_eq!(named("nope"), None);
        assert_eq!(named(""), None);
    }

    #[test]
    fn next_auto_order_and_skips() {
        assert_eq!(next_auto(&[], |_| false), Some(route("local")));
        assert_eq!(
            next_auto(&["local".to_string()], |_| false),
            Some(route("deepseek"))
        );
        assert_eq!(
            next_auto(&["local".to_string(), "deepseek".to_string()], |_| false),
            Some(route("cursor"))
        );
        assert_eq!(
            next_auto(&[], |route| route.key == "local"),
            Some(route("deepseek"))
        );
        assert_eq!(
            next_auto(&["local".to_string()], |route| route.key == "deepseek"),
            Some(route("cursor"))
        );
        assert_eq!(next_auto(&["local".to_string()], |_| true), None);
        assert_eq!(
            next_auto(
                &[
                    "local".to_string(),
                    "deepseek".to_string(),
                    "cursor".to_string()
                ],
                |_| false
            ),
            None
        );
        assert_eq!(next_auto(&[], |_| true), None);
    }

    #[test]
    fn next_auto_never_returns_non_auto() {
        let tried_sets: Vec<Vec<String>> = vec![
            vec![],
            vec!["local".to_string()],
            vec!["deepseek".to_string()],
            vec!["cursor".to_string()],
            vec!["local".to_string(), "deepseek".to_string()],
            vec!["local".to_string(), "cursor".to_string()],
            vec!["deepseek".to_string(), "cursor".to_string()],
            vec![
                "local".to_string(),
                "deepseek".to_string(),
                "cursor".to_string(),
            ],
        ];
        for tried in &tried_sets {
            for down_local in [false, true] {
                for down_deepseek in [false, true] {
                    for down_cursor in [false, true] {
                        let result = next_auto(tried, |route| {
                            (route.key == "local" && down_local)
                                || (route.key == "deepseek" && down_deepseek)
                                || (route.key == "cursor" && down_cursor)
                        });
                        if let Some(route) = result {
                            assert!(matches!(route.key, "local" | "deepseek" | "cursor"));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn client_and_route_id() {
        assert_eq!(client(route("local")), AgentClient::Pi);
        assert_eq!(client(route("cursor")), AgentClient::Cursor);
        assert_eq!(client(route("codex")), AgentClient::Codex);
        assert_eq!(client(route("haiku")), AgentClient::Claude);
        assert_eq!(route_id("pi", "local/current"), "pi/local/current");
        assert!(is_local("local/current"));
        assert!(!is_local("composer-2.5"));
        assert_eq!(default_auto(), route("local"));
    }

    #[test]
    fn classify_table() {
        assert_eq!(
            classify("Upgrade your plan"),
            Some(RouteFailure::Unavailable)
        );
        assert_eq!(
            classify("insufficient_quota"),
            Some(RouteFailure::Unavailable)
        );
        assert_eq!(
            classify("exceeded your current quota"),
            Some(RouteFailure::Unavailable)
        );
        assert_eq!(
            classify("usage limit reached"),
            Some(RouteFailure::Unavailable)
        );
        assert_eq!(
            classify("401 Unauthorized"),
            Some(RouteFailure::Unavailable)
        );
        assert_eq!(
            classify("incorrect api key"),
            Some(RouteFailure::Unavailable)
        );
        assert_eq!(classify("invalid api key"), Some(RouteFailure::Unavailable));
        assert_eq!(classify("not logged in"), Some(RouteFailure::Unavailable));
        assert_eq!(
            classify("authentication required"),
            Some(RouteFailure::Unavailable)
        );
        assert_eq!(classify("please log in"), Some(RouteFailure::Unavailable));
        assert_eq!(classify("please sign in"), Some(RouteFailure::Unavailable));
        assert_eq!(
            classify("429 Too Many Requests"),
            Some(RouteFailure::Unavailable)
        );
        assert_eq!(
            classify("rate limit exceeded"),
            Some(RouteFailure::Unavailable)
        );
        assert_eq!(classify("rate limited"), Some(RouteFailure::Unavailable));
        assert_eq!(
            classify("context size has been exceeded"),
            Some(RouteFailure::Provider)
        );
        assert_eq!(classify("ECONNRESET"), Some(RouteFailure::Provider));
        assert_eq!(classify("connection reset"), Some(RouteFailure::Provider));
        assert_eq!(classify("connection closed"), Some(RouteFailure::Provider));
        assert_eq!(classify("connection error"), Some(RouteFailure::Provider));
        assert_eq!(classify("socket hang up"), Some(RouteFailure::Provider));
        assert_eq!(classify("fetch failed"), Some(RouteFailure::Provider));
        assert_eq!(classify("overloaded"), Some(RouteFailure::Provider));
        assert_eq!(
            classify("internal server error"),
            Some(RouteFailure::Provider)
        );
        assert_eq!(classify("502 Bad Gateway"), Some(RouteFailure::Provider));
        assert_eq!(
            classify("503 Service Unavailable"),
            Some(RouteFailure::Provider)
        );
        assert_eq!(
            classify("504 Gateway Timeout"),
            Some(RouteFailure::Provider)
        );
        assert_eq!(classify("budget exceeded"), None);
        assert_eq!(classify("invalid type in config"), None);
        assert_eq!(classify("something else"), None);
    }

    #[test]
    fn failure_strings() {
        assert_eq!(RouteFailure::ServerDown.as_str(), "server_down");
        assert_eq!(RouteFailure::Provider.as_str(), "provider_error");
        assert_eq!(RouteFailure::Unavailable.as_str(), "unavailable");
    }
}
