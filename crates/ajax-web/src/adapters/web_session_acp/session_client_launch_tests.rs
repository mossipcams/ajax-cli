use std::path::{Path, PathBuf};

use super::session_client::{pi_program_and_args, pi_program_for, with_test_pi_program};

#[test]
fn a_sandboxed_pi_rpc_runs_the_bare_program_with_no_host_install() {
    let (program, args) = pi_program_for(true).expect("docker launch needs no host pi");

    assert_eq!(program, PathBuf::from("pi"));
    assert!(args.is_empty());
}

#[test]
fn an_unsandboxed_pi_task_launches_the_host_pi_and_skips_the_docker_wrap() {
    use crate::adapters::program::{
        sandboxed_program, with_test_sandbox, with_test_unsandboxed, TEST_DOCKER,
    };

    let host_pi = Path::new("/ajax-test-bin/pi");
    let unsandboxed = Path::new("/ajax-test-worktrees/unsandboxed");
    let sandboxed = Path::new("/ajax-test-worktrees/sandboxed");
    with_test_sandbox(true, || {
        with_test_unsandboxed(unsandboxed, || {
            with_test_pi_program(host_pi, &[], || {
                let (program, args) = pi_program_and_args(unsandboxed).expect("native pi launch");
                assert_eq!(program, host_pi);
                let (launched, _) = sandboxed_program(&program, &args, unsandboxed, &[])
                    .expect("native pi launch needs no wrap");
                assert_eq!(launched, host_pi);

                let (program, args) = pi_program_and_args(sandboxed).expect("sandboxed pi launch");
                assert_eq!(program, PathBuf::from("pi"));
                let (launched, _) = sandboxed_program(&program, &args, sandboxed, &[])
                    .expect("sandboxed pi launch is wrapped");
                assert_eq!(launched, PathBuf::from(TEST_DOCKER));
            })
        })
    });
}
