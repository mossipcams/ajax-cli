use super::{mobile_web_companion_command, mobile_web_port_for_command};
use crate::CliContextPaths;
use ajax_core::config::RuntimePathRequest;
use std::ffi::OsStr;

#[test]
fn mobile_web_companion_preserves_full_dev_runtime_context() {
    let request = RuntimePathRequest::new("/Users/matt").with_cli_profile("dev");
    let paths = CliContextPaths::from_runtime_paths(request.resolve());
    let command = mobile_web_companion_command(
        std::path::Path::new("/tmp/ajax-cli"),
        mobile_web_port_for_command("dev"),
        Some(&paths),
    );
    let args: Vec<_> = command.get_args().map(OsStr::to_string_lossy).collect();
    assert_eq!(args, ["web", "--host", "0.0.0.0", "--port", "8788"]);
    let envs = command.get_envs().collect::<Vec<_>>();
    let profile = OsStr::new(&paths.runtime_paths.profile);
    let worktree_root = OsStr::new("/Users/matt/.ajax-dev/worktrees");
    let config = paths.config_file.as_os_str();
    assert!(envs.contains(&(OsStr::new("AJAX_PROFILE"), Some(profile))));
    assert!(envs.contains(&(OsStr::new("AJAX_CONFIG"), Some(config))));
    assert!(envs.contains(&(OsStr::new("AJAX_STATE"), Some(paths.state_file.as_os_str()))));
    assert!(envs.contains(&(OsStr::new("AJAX_WORKTREE_ROOT"), Some(worktree_root))));
}
