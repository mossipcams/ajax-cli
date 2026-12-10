use super::command::{CommandMode, CommandSpec};
use std::time::Duration;

const TMUX_PROBE_TIMEOUT: Duration = Duration::from_secs(8);
const WINDOW_PATH_FORMAT: &str = "#{window_name}\t#{pane_current_path}";
const WINDOW_RECORD_FORMAT: &str = "#{session_name}\t#{window_name}\t#{pane_current_path}";
use crate::models::{TaskWindowStatus, TmuxStatus};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TmuxAdapter {
    program: String,
}

impl TmuxAdapter {
    pub fn new(program: impl Into<String>) -> Self {
        Self {
            program: program.into(),
        }
    }

    fn command<const N: usize>(&self, args: [&str; N]) -> CommandSpec {
        CommandSpec::new(&self.program, args)
    }

    pub fn attach_session(&self, session: &str) -> CommandSpec {
        let target = tmux_session_target(session);
        self.command(["attach-session", "-t", &target])
            .with_mode(CommandMode::InheritStdio)
    }

    pub fn switch_client(&self, session: &str) -> CommandSpec {
        let target = tmux_session_target(session);
        self.command(["switch-client", "-t", &target])
            .with_mode(CommandMode::InheritStdio)
    }

    pub fn new_detached_task_session(
        &self,
        session: &str,
        window: &str,
        path: &str,
    ) -> CommandSpec {
        self.command(["new-session", "-d", "-s", session, "-n", window, "-c", path])
    }

    pub fn ensure_task_window(&self, session: &str, window: &str, path: &str) -> CommandSpec {
        let target = tmux_session_slot_target(session);
        self.command(["new-window", "-t", &target, "-n", window, "-c", path])
    }

    pub fn kill_window(&self, session: &str, window: &str) -> CommandSpec {
        let target = tmux_window_target(session, window);
        self.command(["kill-window", "-t", &target])
    }

    pub fn select_window(&self, session: &str, window: &str) -> CommandSpec {
        let target = tmux_window_target(session, window);
        self.command(["select-window", "-t", &target])
    }

    pub fn attach_window(&self, session: &str, _window: &str) -> CommandSpec {
        self.attach_session(session)
    }

    pub fn switch_client_to_window(&self, session: &str, _window: &str) -> CommandSpec {
        self.switch_client(session)
    }

    pub fn send_agent_command(&self, session: &str, window: &str, command: &str) -> CommandSpec {
        let target = tmux_window_target(session, window);
        self.command(["send-keys", "-t", &target, command, "Enter"])
    }

    pub fn kill_session(&self, session: &str) -> CommandSpec {
        let target = tmux_session_target(session);
        self.command(["kill-session", "-t", &target])
    }

    pub fn list_sessions(&self) -> CommandSpec {
        self.command(["list-sessions", "-F", "#{session_name}"])
            .with_timeout(TMUX_PROBE_TIMEOUT)
    }

    pub fn list_windows(&self, session: &str) -> CommandSpec {
        let target = tmux_session_target(session);
        self.command(["list-windows", "-t", &target, "-F", WINDOW_PATH_FORMAT])
    }

    pub fn list_all_windows(&self) -> CommandSpec {
        self.list_all("list-windows")
    }

    pub fn list_all_panes(&self) -> CommandSpec {
        self.list_all("list-panes")
    }

    fn list_all(&self, verb: &str) -> CommandSpec {
        self.command([verb, "-a", "-F", WINDOW_RECORD_FORMAT])
            .with_timeout(TMUX_PROBE_TIMEOUT)
    }

    pub fn capture_pane(&self, session: &str, window: &str) -> CommandSpec {
        let target = tmux_window_target(session, window);
        self.command(["capture-pane", "-p", "-t", &target])
            .with_timeout(TMUX_PROBE_TIMEOUT)
    }

    pub fn parse_session_status(session: &str, list_sessions_output: &str) -> TmuxStatus {
        TmuxStatus {
            exists: list_sessions_output
                .lines()
                .map(str::trim)
                .any(|line| line == session),
            session_name: session.to_string(),
        }
    }

    pub fn parse_task_window_status(
        window: &str,
        expected_path: &str,
        list_windows_output: &str,
    ) -> TaskWindowStatus {
        let current_path = list_windows_output
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .find(|(window_name, _)| *window_name == window)
            .map(|(_, current_path)| current_path);
        TaskWindowStatus {
            exists: current_path.is_some(),
            current_path: current_path.unwrap_or_default().into(),
            points_at_expected_path: current_path == Some(expected_path),
            ..TaskWindowStatus::missing(window, "")
        }
    }

    pub fn parse_task_window_status_for_session(
        session: &str,
        window: &str,
        expected_path: &str,
        list_all_windows_output: &str,
    ) -> TaskWindowStatus {
        let current_path = list_all_windows_output
            .lines()
            .filter_map(|line| {
                let (session_name, rest) = line.split_once('\t')?;
                let (window_name, current_path) = rest.split_once('\t')?;
                Some((session_name, window_name, current_path))
            })
            .find(|record| record.0 == session && record.1 == window)
            .map(|(_, _, current_path)| current_path);
        match current_path {
            Some(current_path) => TaskWindowStatus {
                points_at_expected_path: current_path == expected_path,
                ..TaskWindowStatus::present(window, current_path)
            },
            None => Self::parse_task_window_status(window, expected_path, list_all_windows_output),
        }
    }
}

pub fn tmux_session_target(session: &str) -> String {
    format!("={session}")
}

pub fn tmux_session_slot_target(session: &str) -> String {
    format!("={session}:")
}

pub fn tmux_window_target(session: &str, window: &str) -> String {
    format!("={session}:={window}")
}

#[cfg(test)]
mod tests {
    use super::TmuxAdapter;

    #[test]
    fn session_and_window_commands_use_exact_match_targets() {
        let adapter = TmuxAdapter::new("tmux");

        assert_eq!(
            adapter.attach_session("ajax-web-fix").args,
            ["attach-session", "-t", "=ajax-web-fix"]
        );
        assert_eq!(
            adapter.switch_client("ajax-web-fix").args,
            ["switch-client", "-t", "=ajax-web-fix"]
        );
        assert_eq!(
            adapter.switch_client_to_window("ajax-web-fix", "task").args,
            ["switch-client", "-t", "=ajax-web-fix"]
        );
        assert_eq!(
            adapter
                .ensure_task_window("ajax-web-fix", "task", "/tmp/wt")
                .args,
            [
                "new-window",
                "-t",
                "=ajax-web-fix:",
                "-n",
                "task",
                "-c",
                "/tmp/wt"
            ]
        );
        assert_eq!(
            adapter.kill_window("ajax-web-fix", "task").args,
            ["kill-window", "-t", "=ajax-web-fix:=task"]
        );
        assert_eq!(
            adapter.select_window("ajax-web-fix", "task").args,
            ["select-window", "-t", "=ajax-web-fix:=task"]
        );
        assert_eq!(
            adapter
                .send_agent_command("ajax-web-fix", "task", "codex")
                .args,
            ["send-keys", "-t", "=ajax-web-fix:=task", "codex", "Enter"]
        );
        assert_eq!(
            adapter.capture_pane("ajax-web-fix", "task").args,
            ["capture-pane", "-p", "-t", "=ajax-web-fix:=task"]
        );
        assert_eq!(
            adapter.kill_session("ajax-web-fix").args,
            ["kill-session", "-t", "=ajax-web-fix"]
        );
        assert_eq!(
            adapter.list_windows("ajax-web-fix").args,
            [
                "list-windows",
                "-t",
                "=ajax-web-fix",
                "-F",
                "#{window_name}\t#{pane_current_path}"
            ]
        );
    }

    #[test]
    fn session_status_matches_trimmed_session_name_exactly() {
        let status = TmuxAdapter::parse_session_status(
            "ajax-web-fix",
            " ajax-web-fix \najax-web-fix-extra\nother\n",
        );
        let missing = TmuxAdapter::parse_session_status("ajax-web", "ajax-web-fix\nother\n");

        assert!(status.exists);
        assert_eq!(status.session_name, "ajax-web-fix");
        assert!(!missing.exists);
        assert_eq!(missing.session_name, "ajax-web");
    }
}
