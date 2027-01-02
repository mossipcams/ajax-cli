use std::cell::RefCell;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::Duration;

use crate::adapters::{
    sbx::{removal::remove_sandbox, task},
    CommandMode, CommandOutput, CommandRunner, CommandSpec,
};
use crate::commands::CommandError;

const SBX_COMMAND_TIMEOUT: Duration = Duration::from_secs(120);

pub(super) fn remove_task_sandbox(
    home: Option<&Path>,
    worktree: &Path,
    runner: &mut impl CommandRunner,
) -> Result<(), CommandError> {
    let Some(home) = home else {
        return Ok(());
    };
    let Some(record) =
        task::load(home, worktree).map_err(|message| CommandError::PlanBlocked(vec![message]))?
    else {
        return Ok(());
    };
    let sbx_path = sbx_path().map_err(|message| CommandError::PlanBlocked(vec![message]))?;
    let runner_cell = RefCell::new(runner);
    let run = |program: &Path, argv: &[&str]| -> io::Result<Output> {
        let spec = CommandSpec {
            program: program.to_string_lossy().into_owned(),
            args: argv.iter().map(|arg| (*arg).to_string()).collect(),
            cwd: None,
            mode: CommandMode::Capture,
            timeout: Some(SBX_COMMAND_TIMEOUT),
        };
        match runner_cell.borrow_mut().run(&spec) {
            Ok(output) => command_output_to_process_output(&output),
            Err(error) => Err(io::Error::other(error.to_string())),
        }
    };
    match remove_sandbox(&sbx_path, home, worktree, &record, &run) {
        Ok(()) => {
            remove_host_folder(worktree);
            Ok(())
        }
        Err(blockers) => Err(CommandError::PlanBlocked(blockers)),
    }
}

fn sbx_path() -> Result<PathBuf, String> {
    #[cfg(test)]
    {
        TEST_SBX_PATH_ASKED.with(|asked| asked.set(true));
        if let Some(path) = TEST_SBX_PATH_OVERRIDE.with(|p| p.borrow().clone()) {
            return Ok(path);
        }
    }
    crate::adapters::sbx::resolve_sbx()
}

fn command_output_to_process_output(output: &CommandOutput) -> io::Result<Output> {
    use std::os::unix::process::ExitStatusExt;
    Ok(Output {
        status: std::process::ExitStatus::from_raw(output.status_code << 8),
        stdout: output.stdout.as_bytes().to_vec(),
        stderr: output.stderr.as_bytes().to_vec(),
    })
}

fn remove_host_folder(worktree: &Path) {
    let _ = std::fs::remove_dir(worktree);
}

#[cfg(test)]
thread_local! {
    static TEST_SBX_PATH_ASKED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static TEST_SBX_PATH_OVERRIDE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

#[cfg(test)]
pub(super) fn reset_test_sbx_path_asked() {
    TEST_SBX_PATH_ASKED.with(|asked| asked.set(false));
}

#[cfg(test)]
fn test_sbx_path_asked() -> bool {
    TEST_SBX_PATH_ASKED.with(|asked| asked.get())
}

#[cfg(test)]
pub(super) fn set_test_sbx_path_override(path: Option<PathBuf>) {
    TEST_SBX_PATH_OVERRIDE.with(|override_path| *override_path.borrow_mut() = path);
}

#[cfg(test)]
mod tests {
    use super::super::drop_task::drop_sandbox_harness as h;
    use super::*;
    use crate::{
        adapters::sbx::task,
        commands::CommandError,
        models::TaskId,
        registry::Registry,
        task_operations::{
            drop_task::{
                execute_drop_task_operation, plan_drop_task_operation, DropTaskCompletion,
            },
            sweep_cleanup::execute_sweep_cleanup_operation,
        },
    };
    use std::collections::HashMap;
    use std::fs;
    use std::path::PathBuf;

    #[test]
    fn dirty_sandbox_blocks_confirmed_drop_without_other_commands() {
        h::with_fake_sbx(|| {
            let root = h::scratch_dir("dirty-drop");
            let home = h::scratch_dir("dirty-drop-home");
            let worktree = root.join("wt");
            fs::create_dir_all(&worktree).unwrap();
            task::save(&home, &worktree, &h::sbx_record("ajax-fix-login")).unwrap();
            let mut ctx = h::context(home, worktree);
            let before = ctx
                .registry
                .get_task(&TaskId::new("web/fix-login"))
                .unwrap()
                .lifecycle_status;
            let inspect = HashMap::from([("ajax-fix-login".to_string(), h::DIRTY_INSPECT)]);
            let names = vec!["ajax-fix-login".to_string()];
            let mut plan = h::Harness::new(names.clone(), inspect.clone());
            plan.queue(h::present_observation());
            let op = plan_drop_task_operation(&mut ctx, "web/fix-login", &mut plan).unwrap();
            let mut run = h::Harness::new(names, inspect);
            let result = execute_drop_task_operation(&mut ctx, "web/fix-login", op, true, &mut run);
            assert!(matches!(result, Err(CommandError::PlanBlocked(_))));
            let t = ctx
                .registry
                .get_task(&TaskId::new("web/fix-login"))
                .unwrap();
            assert_eq!(t.lifecycle_status, before);
            assert_eq!(t.branch, "ajax/fix-login");
            assert_eq!(t.tmux_session, "ajax-web-fix-login");
            let cmd = &run.commands;
            assert!(!cmd.iter().any(|c| c.program == "tmux"));
            assert!(cmd.iter().any(|c| c.program == h::FAKE_SBX));
            assert!(cmd.iter().all(h::sandbox_cmd));
        });
    }

    #[test]
    fn clean_sandbox_removed_then_drop_completes() {
        h::with_fake_sbx(|| {
            let root = h::scratch_dir("clean-drop");
            let home = h::scratch_dir("clean-drop-home");
            let worktree = root.join("wt");
            fs::create_dir_all(&worktree).unwrap();
            task::save(&home, &worktree, &h::sbx_record("ajax-fix-login")).unwrap();
            let mut ctx = h::context(home.clone(), worktree.clone());
            let inspect = HashMap::from([("ajax-fix-login".to_string(), h::CLEAN_INSPECT)]);
            let names = vec!["ajax-fix-login".to_string()];
            let mut plan = h::Harness::new(names.clone(), inspect.clone());
            plan.queue(h::present_observation());
            let op = plan_drop_task_operation(&mut ctx, "web/fix-login", &mut plan).unwrap();
            let mut run = h::Harness::new(names, inspect);
            run.queue([
                h::ok(""),
                h::ok(""),
                h::ok(""),
                h::ok(""),
                h::ok(""),
                h::ok(""),
            ]);
            let (_, done) =
                execute_drop_task_operation(&mut ctx, "web/fix-login", op, true, &mut run).unwrap();
            assert!(matches!(done, DropTaskCompletion::Removed));
            assert!(run
                .commands
                .iter()
                .any(|c| { c.program == h::FAKE_SBX && c.args.iter().any(|a| a == "rm") }));
            assert!(task::load(&home, &worktree).unwrap().is_none());
            assert!(ctx
                .registry
                .get_task(&TaskId::new("web/fix-login"))
                .is_none());
            assert!(!worktree.exists());
            let kept = root.join("kept-host");
            fs::create_dir_all(&kept).unwrap();
            fs::write(kept.join("local.txt"), b"x").unwrap();
            remove_host_folder(&kept);
            assert!(kept.exists());
        });
    }

    #[test]
    fn task_without_sbx_record_skips_resolve_and_sbx() {
        h::with_fake_sbx(|| {
            let home = h::scratch_dir("no-record");
            let mut ctx = h::context(home, PathBuf::from("/repo/web__worktrees/ajax-fix-login"));
            let mut direct = h::Harness::new(vec![], HashMap::new());
            remove_task_sandbox(
                ctx.sandbox_home.as_deref(),
                Path::new("/repo/web__worktrees/ajax-fix-login"),
                &mut direct,
            )
            .unwrap();
            assert!(!test_sbx_path_asked());
            assert!(direct.commands.is_empty());
            let mut plan = h::Harness::new(vec![], HashMap::new());
            plan.queue(h::present_observation());
            let op = plan_drop_task_operation(&mut ctx, "web/fix-login", &mut plan).unwrap();
            let mut run = h::Harness::new(vec![], HashMap::new());
            run.queue([
                h::ok(""),
                h::ok(""),
                h::ok(""),
                h::ok(""),
                h::ok(""),
                h::ok(""),
            ]);
            let (_, done) =
                execute_drop_task_operation(&mut ctx, "web/fix-login", op, true, &mut run).unwrap();
            assert!(matches!(done, DropTaskCompletion::Removed));
            assert!(!run.commands.iter().any(|c| c.program == h::FAKE_SBX));
        });
    }

    #[test]
    fn sweep_skips_blocked_sandbox_task_and_removes_next() {
        h::with_fake_sbx(|| {
            let root = h::scratch_dir("sweep-two");
            let home = h::scratch_dir("sweep-two-home");
            let wt_a = root.join("wt-login");
            let wt_b = root.join("wt-sidebar");
            fs::create_dir_all(&wt_a).unwrap();
            fs::create_dir_all(&wt_b).unwrap();
            task::save(&home, &wt_a, &h::sbx_record("ajax-fix-login")).unwrap();
            let mut sidebar = h::sbx_record("ajax-fix-sidebar");
            sidebar.branch = "ajax/fix-sidebar".to_string();
            task::save(&home, &wt_b, &sidebar).unwrap();
            let inspect = HashMap::from([
                ("ajax-fix-login".to_string(), h::DIRTY_INSPECT),
                ("ajax-fix-sidebar".to_string(), h::CLEAN_INSPECT),
            ]);
            let mut ctx = h::context(home.clone(), wt_a.clone());
            ctx.sandbox_home = Some(home.clone());
            if let Some(t) = ctx.registry.get_task_mut(&TaskId::new("web/fix-login")) {
                t.tmux_status = None;
                t.task_window_status = None;
            }
            ctx.registry
                .create_task(h::cleanable(
                    "web/fix-sidebar",
                    "fix-sidebar",
                    "Fix sidebar",
                    "ajax/fix-sidebar",
                    wt_b.clone(),
                    "ajax-web-fix-sidebar",
                ))
                .unwrap();
            let candidates = crate::commands::sweep_cleanup_candidates(&ctx);
            assert_eq!(candidates.len(), 2);
            let trash = crate::commands::sweep_trash_commands(&ctx).len();
            let plan_n = candidates
                .iter()
                .map(|c| {
                    crate::commands::clean_task_plan(&ctx, c)
                        .unwrap()
                        .commands
                        .len()
                })
                .sum::<usize>();
            let mut run = h::Harness::new(
                vec!["ajax-fix-login".to_string(), "ajax-fix-sidebar".to_string()],
                inspect,
            );
            for _ in 0..(trash + 1 + plan_n + 3) {
                run.queue([h::ok("")]);
            }
            let (_, changed) =
                execute_sweep_cleanup_operation(&mut ctx, true, &mut run, None).unwrap();
            assert!(changed);
            assert!(ctx
                .registry
                .get_task(&TaskId::new("web/fix-login"))
                .is_some());
            assert!(ctx
                .registry
                .get_task(&TaskId::new("web/fix-sidebar"))
                .is_none());
            assert!(task::load(&home, &wt_a).unwrap().is_some());
            assert!(task::load(&home, &wt_b).unwrap().is_none());
        });
    }
}
