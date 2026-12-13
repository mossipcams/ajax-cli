use std::path::Path;

use ajax_core::models::AgentClient;

use super::claude_sdk_spawn::with_test_claude_sdk_module;
use super::session_client::{with_test_pi_program, SessionClient};
use super::{with_test_acp_extra_args, with_test_acp_program, LaunchPolicy};

fn assert_pid(mut client: SessionClient, clear: Option<&str>) {
    let pid = client.child_pid().expect("live child has a pid");
    assert!(pid > 1, "pid {pid} must be a real process id");
    assert!(
        nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid as i32), None).is_ok(),
        "expected a live process for pid {pid}"
    );
    client.shutdown();
    if let Some(msg) = clear {
        assert_eq!(client.child_pid(), None, "{msg}");
    }
}

#[test]
fn child_pid_reports_live_process_and_clears_for_pi_claude_and_acp() {
    let m = Path::new(env!("CARGO_MANIFEST_DIR"));

    with_test_pi_program(&m.join("tests/fixtures/fake_pi_rpc.js"), &[], || {
        let (c, _) = SessionClient::spawn_with_operator_pin(
            AgentClient::Pi,
            m,
            "default",
            None,
            LaunchPolicy::default(),
        )
        .expect("fake pi rpc spawn must succeed");
        assert_pid(c, Some("shut-down pi host reports no pid"));
    });

    with_test_claude_sdk_module(&m.join("tests/fixtures/fake_claude_sdk.mjs"), || {
        let (c, _) = SessionClient::spawn_with_operator_pin(
            AgentClient::Claude,
            m,
            "default",
            None,
            LaunchPolicy::default(),
        )
        .expect("fake claude sdk spawn must succeed");
        assert_pid(c, Some("shut-down claude host reports no pid"));
    });

    let dir = std::env::temp_dir().join(format!(
        "ajax-web-pid-tests-acp-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    with_test_acp_program(&m.join("tests/fixtures/fake_acp.js"), || {
        with_test_acp_extra_args(&[], || {
            let (c, _) = SessionClient::spawn_with_operator_pin(
                AgentClient::Cursor,
                &dir,
                "default",
                None,
                LaunchPolicy::default(),
            )
            .expect("fake acp spawn must succeed");
            assert_pid(c, None);
        })
    });
    let _ = std::fs::remove_dir_all(dir);
}
