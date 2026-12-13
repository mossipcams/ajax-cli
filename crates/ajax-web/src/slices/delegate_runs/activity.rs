pub(crate) fn activity_target(
    handle: &str,
    activity: super::SessionActivity,
) -> Option<(String, super::SessionActivity)> {
    let Some(parent) = crate::adapters::delegate_channel::parent_handle(handle) else {
        return Some((handle.to_string(), activity));
    };
    match activity {
        super::SessionActivity::AwaitingOperator | super::SessionActivity::AwaitingInput => {
            Some((parent.to_string(), activity))
        }
        super::SessionActivity::TurnStarted
        | super::SessionActivity::CommandRunning
        | super::SessionActivity::TestsRunning
        | super::SessionActivity::BackgroundRunning => {
            Some((parent.to_string(), super::SessionActivity::CommandRunning))
        }
        super::SessionActivity::TurnEnded
        | super::SessionActivity::TurnFailed
        | super::SessionActivity::RateLimited => None,
    }
}

#[cfg(test)]
mod activity_target_tests {
    use super::super::SessionActivity;
    use super::activity_target;

    #[test]
    fn non_child_handle_is_unchanged() {
        assert_eq!(
            activity_target("web/fix-login", SessionActivity::TurnStarted),
            Some(("web/fix-login".to_string(), SessionActivity::TurnStarted))
        );
    }

    #[test]
    fn child_awaiting_operator_bubbles_to_parent() {
        assert_eq!(
            activity_target("web/fix-login~ab12cd34", SessionActivity::AwaitingOperator),
            Some((
                "web/fix-login".to_string(),
                SessionActivity::AwaitingOperator
            ))
        );
    }

    #[test]
    fn child_awaiting_input_bubbles_to_parent() {
        assert_eq!(
            activity_target("web/fix-login~ab12cd34", SessionActivity::AwaitingInput),
            Some(("web/fix-login".to_string(), SessionActivity::AwaitingInput))
        );
    }

    #[test]
    fn child_turn_started_maps_parent_command_running() {
        assert_eq!(
            activity_target("web/fix-login~ab12cd34", SessionActivity::TurnStarted),
            Some(("web/fix-login".to_string(), SessionActivity::CommandRunning))
        );
    }

    #[test]
    fn child_command_running_maps_parent_command_running() {
        assert_eq!(
            activity_target("web/fix-login~ab12cd34", SessionActivity::CommandRunning),
            Some(("web/fix-login".to_string(), SessionActivity::CommandRunning))
        );
    }

    #[test]
    fn child_tests_running_maps_parent_command_running() {
        assert_eq!(
            activity_target("web/fix-login~ab12cd34", SessionActivity::TestsRunning),
            Some(("web/fix-login".to_string(), SessionActivity::CommandRunning))
        );
    }

    #[test]
    fn child_background_running_maps_parent_command_running() {
        assert_eq!(
            activity_target("web/fix-login~ab12cd34", SessionActivity::BackgroundRunning),
            Some(("web/fix-login".to_string(), SessionActivity::CommandRunning))
        );
    }

    #[test]
    fn child_turn_ended_is_dropped() {
        assert_eq!(
            activity_target("web/fix-login~ab12cd34", SessionActivity::TurnEnded),
            None
        );
    }

    #[test]
    fn child_turn_failed_is_dropped() {
        assert_eq!(
            activity_target("web/fix-login~ab12cd34", SessionActivity::TurnFailed),
            None
        );
    }

    #[test]
    fn child_rate_limited_is_dropped() {
        assert_eq!(
            activity_target("web/fix-login~ab12cd34", SessionActivity::RateLimited),
            None
        );
    }
}
