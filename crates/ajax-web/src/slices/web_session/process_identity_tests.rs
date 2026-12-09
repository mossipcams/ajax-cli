use std::process::{Command, Stdio};

use super::process_identity::{judge, start_token, Verdict};

#[test]
fn judge_truth_table() {
    assert_eq!(judge("A", None), Verdict::Gone);
    assert_eq!(judge("A", Some("A")), Verdict::Same);
    assert_eq!(judge("A", Some("B")), Verdict::Reused);
}

#[test]
fn start_token_of_a_live_child_is_stable_and_gone_after_exit() {
    let mut child = Command::new("sleep")
        .arg("60")
        .stdin(Stdio::null())
        .spawn()
        .expect("spawn sleep helper");
    let pid = child.id() as i64;
    let first = start_token(pid).expect("live child must have a start token");
    let second = start_token(pid).expect("live child must still have a token");
    assert_eq!(
        first, second,
        "the token must be stable while the process lives"
    );
    child.kill().expect("kill sleep helper");
    child.wait().expect("wait on sleep helper");
    assert_eq!(start_token(pid), None);
}

#[test]
fn start_token_rejects_non_positive_pids() {
    assert_eq!(start_token(0), None);
    assert_eq!(start_token(-5), None);
}
