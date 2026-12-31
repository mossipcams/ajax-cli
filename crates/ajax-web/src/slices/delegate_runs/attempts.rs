use ajax_core::registry::{DelegateAccess, DelegateRun};

use super::{
    isolation::SHARED,
    native::{Attempt, Native},
    route_health,
    routes::{self, Route, RouteFailure},
};

pub(super) enum Next {
    Requeue { route: Route, native: Native },
    Fail(String),
}

pub(super) fn next(
    run: &DelegateRun,
    native: &Native,
    failure: RouteFailure,
    detail: &str,
    tree_changed: bool,
) -> Next {
    let route_id = routes::route_id(&run.harness, &run.model);
    let current = routes::named(&run.model).filter(|route| route.harness == run.harness);
    let has_prior_provider_error = current.is_some_and(|route| {
        native.attempts.iter().any(|attempt| {
            attempt.reason == RouteFailure::Provider.as_str()
                && (attempt.key == route.key
                    || attempt.route == routes::route_id(route.harness, route.model))
        })
    });
    match failure {
        RouteFailure::Unavailable => route_health::mark_down(&route_id, detail),
        RouteFailure::Provider if has_prior_provider_error => {
            route_health::mark_down(&route_id, detail);
        }
        _ => {}
    }
    if failure == RouteFailure::Provider && !has_prior_provider_error {
        if let Some(route) = current {
            return requeue(native, Some(route), route, failure, detail);
        }
    }
    if !native.auto {
        return Next::Fail(format!(
            "{} failed ({}): {}. This route was named by the caller, so Ajax did not switch",
            route_id,
            failure.as_str(),
            detail
        ));
    }
    if matches!(failure, RouteFailure::Unavailable | RouteFailure::Provider)
        && run.access == DelegateAccess::Write
        && run.isolation == SHARED
        && tree_changed
    {
        return Next::Fail(format!(
            "{detail}; files were already changed, so Ajax did not switch routes"
        ));
    }
    let mut tried = native.tried();
    if let Some(route) = current {
        tried.push(route.key.to_string());
    } else {
        tried.push(run.model.clone());
    }
    let Some(route) = routes::next_auto(&tried, |candidate| {
        route_health::down_reason(&routes::route_id(candidate.harness, candidate.model)).is_some()
    }) else {
        return Next::Fail(format!("no route is available: {detail}"));
    };
    requeue(native, current, route, failure, detail)
}

fn requeue(
    native: &Native,
    current: Option<Route>,
    target: Route,
    failure: RouteFailure,
    detail: &str,
) -> Next {
    let mut native = native.clone();
    let route_id = current.map_or_else(String::new, |route| {
        routes::route_id(route.harness, route.model)
    });
    native.attempts.push(Attempt {
        route: route_id,
        key: current.map_or_else(String::new, |route| route.key.to_string()),
        reason: failure.as_str().to_string(),
        detail: detail.chars().take(300).collect(),
    });
    if let Some(route) = current {
        let short_detail: String = detail.chars().take(300).collect();
        native.reason = format!("{} {}: {short_detail}", route.key, failure.as_str());
    }
    Next::Requeue {
        route: target,
        native,
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::delegate_run;
    use super::*;
    use ajax_core::registry::DelegateRunState;
    use std::sync::Mutex;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn lock() -> std::sync::MutexGuard<'static, ()> {
        let guard = TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        route_health::reset_cooldowns();
        guard
    }

    fn run_for(route: Route) -> DelegateRun {
        let mut run = delegate_run("task-1", "run-1", DelegateRunState::Queued);
        run.harness = route.harness.to_string();
        run.model = route.model.to_string();
        run
    }

    fn route(key: &str) -> Route {
        super::super::routes::named(key).expect("known route")
    }

    fn requeue(next: Next) -> (Route, Native) {
        match next {
            Next::Requeue { route, native } => (route, native),
            Next::Fail(message) => panic!("expected requeue, got fail: {message}"),
        }
    }

    fn fail(next: Next) -> String {
        match next {
            Next::Fail(message) => message,
            Next::Requeue { route, .. } => panic!("expected fail, got requeue to {}", route.key),
        }
    }

    #[test]
    fn named_route_is_never_switched() {
        let _guard = lock();
        let run = run_for(route("cursor"));
        let native = Native {
            auto: false,
            ..Native::default()
        };
        let message = fail(next(
            &run,
            &native,
            RouteFailure::Unavailable,
            "quota",
            false,
        ));
        assert_eq!(
            message,
            "cursor/composer-2.5 failed (unavailable): quota. This route was named by the caller, so Ajax did not switch"
        );
    }

    #[test]
    fn provider_error_is_retried_once_then_moves_on() {
        let _guard = lock();
        let local = route("local");
        let run = run_for(local);
        let native = Native {
            auto: true,
            ..Native::default()
        };
        let (retried, native) = requeue(next(
            &run,
            &native,
            RouteFailure::Provider,
            "connection reset",
            false,
        ));
        assert_eq!(retried, local);
        assert_eq!(native.attempts.len(), 1);
        assert_eq!(native.attempts[0].reason, "provider_error");
        assert_eq!(native.attempts[0].key, "local");

        let (moved, native) = requeue(next(
            &run,
            &native,
            RouteFailure::Provider,
            "connection reset",
            false,
        ));
        assert_eq!(moved.key, "deepseek");
        assert_eq!(native.attempts.len(), 2);

        let deepseek_run = run_for(route("deepseek"));
        let (retried, native) = requeue(next(
            &deepseek_run,
            &native,
            RouteFailure::Provider,
            "connection reset",
            false,
        ));
        assert_eq!(retried.key, "deepseek");
        assert_eq!(native.attempts.len(), 3);

        let (moved, mut native) = requeue(next(
            &deepseek_run,
            &native,
            RouteFailure::Provider,
            "connection reset",
            false,
        ));
        assert_eq!(moved.key, "cursor");
        assert_eq!(native.attempts.len(), 4);

        let cursor_run = run_for(route("cursor"));
        native.attempts.push(Attempt {
            route: "cursor/composer-2.5".to_string(),
            key: "cursor".to_string(),
            reason: "provider_error".to_string(),
            detail: "connection reset".to_string(),
        });
        let message = fail(next(
            &cursor_run,
            &native,
            RouteFailure::Provider,
            "connection reset",
            false,
        ));
        assert!(message.starts_with("no route is available:"), "{message}");
    }

    #[test]
    fn named_route_retries_a_provider_error_once() {
        let _guard = lock();
        let run = run_for(route("cursor"));
        let native = Native {
            auto: false,
            ..Native::default()
        };
        let (retried, native) = requeue(next(
            &run,
            &native,
            RouteFailure::Provider,
            "connection reset",
            false,
        ));
        assert_eq!(retried.key, "cursor");
        let message = fail(next(
            &run,
            &native,
            RouteFailure::Provider,
            "connection reset",
            false,
        ));
        assert!(message.contains("named by the caller"), "{message}");
    }

    #[test]
    fn quota_failure_cools_the_route_down() {
        let _guard = lock();
        let run = run_for(route("local"));
        let native = Native {
            auto: true,
            ..Native::default()
        };
        let (moved, _) = requeue(next(
            &run,
            &native,
            RouteFailure::Unavailable,
            "quota",
            false,
        ));
        assert_eq!(moved.key, "deepseek");
        assert_eq!(
            route_health::down_reason(&routes::route_id("pi", route("local").model)).as_deref(),
            Some("quota")
        );
    }

    #[test]
    fn shared_writer_with_edits_does_not_switch_on_quota() {
        let _guard = lock();
        let mut run = run_for(route("local"));
        run.access = DelegateAccess::Write;
        run.isolation = SHARED.to_string();
        let native = Native {
            auto: true,
            ..Native::default()
        };
        let message = fail(next(
            &run,
            &native,
            RouteFailure::Unavailable,
            "quota",
            true,
        ));
        assert_eq!(
            message,
            "quota; files were already changed, so Ajax did not switch routes"
        );
    }

    #[test]
    fn server_down_resumes_even_with_edits() {
        let _guard = lock();
        let mut run = run_for(route("local"));
        run.access = DelegateAccess::Write;
        run.isolation = SHARED.to_string();
        let native = Native {
            auto: true,
            ..Native::default()
        };
        let (moved, native) = requeue(next(
            &run,
            &native,
            RouteFailure::ServerDown,
            "server_down",
            true,
        ));
        assert_eq!(moved.key, "deepseek");
        assert_eq!(native.attempts[0].reason, "server_down");
        assert_eq!(
            route_health::down_reason(&routes::route_id("pi", route("local").model)),
            None
        );
    }

    #[test]
    fn provider_retry_respects_pinned_harness() {
        let _guard = lock();
        let deepseek = route("deepseek");
        let mut run = delegate_run("task-1", "run-1", DelegateRunState::Queued);
        run.harness = "codex".to_string();
        run.model = deepseek.model.to_string();
        let native = Native {
            auto: true,
            ..Native::default()
        };
        let (moved, native) = requeue(next(
            &run,
            &native,
            RouteFailure::Provider,
            "connection reset",
            false,
        ));
        assert_ne!(moved.key, "deepseek");
        assert!(native.attempts[0].key.is_empty() || native.attempts[0].key != "deepseek");
    }

    #[test]
    fn requeue_reason_truncates_detail() {
        let _guard = lock();
        let run = run_for(route("cursor"));
        let native = Native {
            auto: false,
            ..Native::default()
        };
        let long_detail: String = "x".repeat(400);
        let (_, native) = requeue(next(
            &run,
            &native,
            RouteFailure::Provider,
            &long_detail,
            false,
        ));
        let reason = native.reason;
        assert!(reason.len() < 400);
        assert!(reason.ends_with(&"x".repeat(300)));
        assert!(!reason.contains(&"x".repeat(301)));
    }

    #[test]
    fn cooled_down_route_is_skipped() {
        let _guard = lock();
        route_health::mark_down(&routes::route_id("pi", route("deepseek").model), "quota");
        let run = run_for(route("local"));
        let native = Native {
            auto: true,
            ..Native::default()
        };
        let (moved, _) = requeue(next(
            &run,
            &native,
            RouteFailure::Unavailable,
            "quota",
            false,
        ));
        assert_eq!(moved.key, "cursor");
    }

    #[test]
    fn no_route_left_fails_with_the_detail() {
        let _guard = lock();
        let mut run = run_for(route("cursor"));
        run.isolation = "worktree".to_string();
        let native = Native {
            auto: true,
            attempts: vec![
                Attempt {
                    route: "pi/local/current".to_string(),
                    key: "local".to_string(),
                    reason: "unavailable".to_string(),
                    detail: "quota".to_string(),
                },
                Attempt {
                    route: "pi/opencode-go/deepseek-v4.1-flash".to_string(),
                    key: "deepseek".to_string(),
                    reason: "unavailable".to_string(),
                    detail: "quota".to_string(),
                },
                Attempt {
                    route: "cursor/composer-2.5".to_string(),
                    key: "cursor".to_string(),
                    reason: "unavailable".to_string(),
                    detail: "quota".to_string(),
                },
            ],
            ..Native::default()
        };
        let message = fail(next(
            &run,
            &native,
            RouteFailure::Unavailable,
            "quota",
            false,
        ));
        assert_eq!(message, "no route is available: quota");
    }
}
