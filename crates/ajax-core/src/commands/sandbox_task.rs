use super::{CommandContext, CommandError};
use crate::{
    adapters::{
        docker_sandbox::task_key,
        sbx::{sandbox_name, task as sbx_task},
        task_sandbox::set_task_sandbox_from,
        CommandRunError,
    },
    models::Task,
    registry::Registry,
};
use std::fs;

const HUSKY_GUARD: &str =
    "if [ -f package.json ] && [ -f .husky/pre-commit ]; then npm exec --yes husky; fi";

pub fn create_sandbox_task_folder<R: Registry>(
    context: &CommandContext<R>,
    task: &Task,
) -> Result<(), CommandError> {
    if !context.starts_tasks_in_sandbox() {
        return Ok(());
    }

    let home = context
        .sandbox_home
        .as_deref()
        .expect("starts_tasks_in_sandbox requires sandbox_home");
    let repo = context
        .config
        .repos
        .iter()
        .find(|repo| repo.name == task.repo)
        .ok_or_else(|| CommandError::RepoNotFound(task.repo.clone()))?;

    fs::create_dir_all(&task.worktree_path)
        .map_err(|err| CommandError::CommandRun(CommandRunError::SpawnFailed(err.to_string())))?;

    if let Err(err) = set_task_sandbox_from(Some(home), &task.worktree_path, true) {
        let _ = fs::remove_dir(&task.worktree_path);
        return Err(CommandError::CommandRun(CommandRunError::SpawnFailed(
            err.to_string(),
        )));
    }

    let setup = Some(match repo.bootstrap.as_deref() {
        Some(bootstrap) => format!("{HUSKY_GUARD}; {bootstrap}"),
        None => HUSKY_GUARD.to_string(),
    });
    let sbx = sbx_task::SbxTask {
        sandbox: sandbox_name(&task_key(&task.worktree_path)),
        main_checkout: repo.path.clone(),
        branch: task.branch.clone(),
        resources: context.config.sandbox.clone(),
        setup,
    };

    if let Err(err) = sbx_task::save(home, &task.worktree_path, &sbx) {
        let _ = fs::remove_dir(&task.worktree_path);
        return Err(CommandError::CommandRun(CommandRunError::SpawnFailed(
            format!("sandbox task could not be recorded: {err}"),
        )));
    }

    Ok(())
}
