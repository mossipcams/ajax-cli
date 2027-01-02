use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::{Arc, Mutex, PoisonError};

use super::network;
use super::run;
use super::settings;
use super::task::SbxTask;
use super::{create_argv, template};

static SANDBOX_LOCKS: Mutex<BTreeMap<String, Arc<Mutex<()>>>> = Mutex::new(BTreeMap::new());
static APPLIED_SETTINGS: Mutex<BTreeSet<(String, String)>> = Mutex::new(BTreeSet::new());

pub fn ensure_ready(
    sbx: &Path,
    home: &Path,
    task: &SbxTask,
    worktree: &Path,
    env: &[(String, String)],
    run: &impl Fn(&Path, &[&str]) -> io::Result<Output>,
) -> Result<(), String> {
    let lock = {
        let mut locks = SANDBOX_LOCKS.lock().unwrap_or_else(PoisonError::into_inner);
        locks
            .entry(task.sandbox.clone())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    };
    let _guard = lock.lock().unwrap_or_else(PoisonError::into_inner);

    let mut created = false;
    if !sandbox_exists(sbx, &task.sandbox, run)? {
        created = true;
        let reference = current_template_reference(&task.main_checkout, sbx, run)?;
        let create = create_argv(
            &task.sandbox,
            &reference,
            &task.main_checkout,
            &task.resources,
        );
        if let Some(detail) = failure_detail(run(sbx, &argv_refs(&create))) {
            if !sandbox_exists(sbx, &task.sandbox, run).unwrap_or(false) {
                return Err(format!("sandbox could not be created: {detail}"));
            }
        }
    }

    let separate = if crate::commands::child_worktree::parent_worktree(worktree).is_some() {
        Some(task.resources.browse_hosts.as_slice())
    } else {
        None
    };
    network::ensure_allowed(sbx, &task.sandbox, env, separate, created, run)?;

    ensure_settings(sbx, home, &task.sandbox, created, run)?;

    let prepare = run::prepare_argv(&task.sandbox, worktree, &task.branch, task.setup.as_deref());
    if let Some(detail) = failure_detail(run(sbx, &argv_refs(&prepare))) {
        return Err(format!("sandbox worktree could not be prepared: {detail}"));
    }

    Ok(())
}

fn ensure_settings(
    sbx: &Path,
    home: &Path,
    sandbox: &str,
    created: bool,
    run: &impl Fn(&Path, &[&str]) -> io::Result<Output>,
) -> Result<(), String> {
    let home_key = home.display().to_string();
    let key = (home_key, sandbox.to_string());
    {
        let mut applied = APPLIED_SETTINGS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if created {
            applied.retain(|(_, name)| name != sandbox);
        }
        if applied.contains(&key) {
            return Ok(());
        }
    }

    let archive = settings_archive_path(home, sandbox);
    let result = (|| -> Result<(), String> {
        settings::stage(home, &archive)?;
        let copy = settings::copy_argv(sandbox, &archive);
        if let Some(detail) = failure_detail(run(sbx, &argv_refs(&copy))) {
            return Err(format!("sandbox settings could not be copied: {detail}"));
        }
        let apply = settings::apply_argv(sandbox, home);
        if let Some(detail) = failure_detail(run(sbx, &argv_refs(&apply))) {
            return Err(format!("sandbox settings could not be copied: {detail}"));
        }
        Ok(())
    })();
    fs::remove_file(&archive).ok();
    result?;
    APPLIED_SETTINGS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(key);
    Ok(())
}

fn settings_archive_path(home: &Path, sandbox: &str) -> PathBuf {
    home.join(".config/ajax/sbx-settings")
        .join(format!("{sandbox}.{}.tar", std::process::id()))
}

pub(super) fn argv_refs(argv: &[String]) -> Vec<&str> {
    argv.iter().map(String::as_str).collect()
}

pub(super) fn failure_detail(result: io::Result<Output>) -> Option<String> {
    match result {
        Err(err) => Some(err.to_string()),
        Ok(output) if output.status.success() => None,
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let mut lines: Vec<_> = stderr.lines().rev().take(12).collect();
            lines.reverse();
            let detail = lines.join("\n").trim().to_string();
            Some(if detail.is_empty() {
                output.status.to_string()
            } else {
                detail
            })
        }
    }
}

pub(super) fn sandbox_exists(
    sbx: &Path,
    name: &str,
    run: &impl Fn(&Path, &[&str]) -> io::Result<Output>,
) -> Result<bool, String> {
    let argv = vec![
        "--no-input".to_string(),
        "ls".to_string(),
        "--json".to_string(),
    ];
    let output = match run(sbx, &argv_refs(&argv)) {
        Ok(output) if output.status.success() => output,
        result => {
            return Err(format!(
                "sbx sandbox list failed: {}",
                failure_detail(result).unwrap_or_default()
            ));
        }
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let entries: Vec<serde_json::Value> =
        serde_json::from_str(&text).map_err(|err| format!("sbx sandbox list failed: {err}"))?;
    let mut names = Vec::new();
    for entry in &entries {
        let Some(name_value) = entry.get("name").and_then(serde_json::Value::as_str) else {
            return Err("sbx sandbox list failed: sandbox entry has no name".to_string());
        };
        names.push(name_value);
    }
    Ok(names.contains(&name))
}

fn current_template_reference(
    main_checkout: &Path,
    sbx: &Path,
    run: &impl Fn(&Path, &[&str]) -> io::Result<Output>,
) -> Result<String, String> {
    let repository = template::repository_for(main_checkout);
    let argv = template::list_argv();
    let output = match run(sbx, &argv_refs(&argv)) {
        Ok(output) if output.status.success() => output,
        result => {
            return Err(format!(
                "sbx image list failed: {}",
                failure_detail(result).unwrap_or_default()
            ));
        }
    };
    let templates = template::parse_templates(&String::from_utf8_lossy(&output.stdout));
    template::current_template(repository, &templates)
        .map(|template| template.reference())
        .ok_or_else(|| {
            "sandbox image is not built yet; it builds when the Ajax web server starts, retry shortly".to_string()
        })
}
