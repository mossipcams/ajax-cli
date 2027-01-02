use std::{
    env, fs, io,
    os::unix::fs::DirBuilderExt,
    path::Path,
    process::Output,
    time::{SystemTime, UNIX_EPOCH},
};

use ajax_core::adapters::{
    docker_sandbox::resolve_docker,
    sbx::{resolve_sbx, task, template},
};
use nix::sys::statvfs::statvfs;

use super::{
    harness_pins, prepare_context, refs, resolve_current_harnesses, run_docker, stderr_tail,
    succeeded, PI_ACP,
};
use crate::adapters::program::global_npm_root;

const MIN_FREE_BYTES: u64 = 12 * 1024 * 1024 * 1024;
const WORK_DIR_PREFIX: &str = "ajax-sbx-image-";
const STALE_WORK_DIR_SECS: u64 = 2 * 60 * 60;

struct TemplatePlan<'a> {
    repository: &'a str,
    docker: &'a Path,
    sbx: &'a Path,
    harnesses: &'a str,
    work_dir: &'a Path,
    now_secs: u64,
    free_bytes: Option<u64>,
    pi_acp: Option<&'a Path>,
}

pub fn ensure_sbx_template() -> Result<(), String> {
    let docker = resolve_docker()?;
    let sbx = resolve_sbx()?;
    let home = env::var_os("HOME").map(std::path::PathBuf::from);
    let plain_harnesses = resolve_current_harnesses(harness_pins(template::DOCKERFILE));
    let pi_acp = global_npm_root().map(|root| root.join(PI_ACP));
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let work_dir = env::temp_dir().join(format!("{WORK_DIR_PREFIX}{}", std::process::id()));
    remove_stale_work_dirs();
    let free_bytes = free_bytes_in(&env::temp_dir());
    let plain_plan = TemplatePlan {
        repository: template::REPOSITORY,
        docker: &docker,
        sbx: &sbx,
        harnesses: &plain_harnesses,
        work_dir: &work_dir,
        now_secs,
        free_bytes,
        pi_acp: pi_acp.as_deref(),
    };
    ensure_sbx_templates(home.as_deref(), plain_plan, pi_acp.as_deref(), run_docker)
}

fn ensure_sbx_templates(
    home: Option<&Path>,
    plain_plan: TemplatePlan<'_>,
    pi_acp: Option<&Path>,
    run: impl Fn(&Path, &[&str], Option<&[u8]>) -> io::Result<Output>,
) -> Result<(), String> {
    let plain_result = ensure_template(&plain_plan, &run);
    let docker_result = if home.is_some_and(any_task_needs_docker_template) {
        let docker_harnesses = resolve_current_harnesses(super::default_harness_pins());
        let docker_plan = TemplatePlan {
            repository: template::DOCKER_REPOSITORY,
            harnesses: &docker_harnesses,
            pi_acp,
            ..plain_plan
        };
        ensure_template(&docker_plan, &run)
    } else {
        Ok(())
    };
    match plain_result {
        Err(error) => Err(error),
        Ok(()) => docker_result,
    }
}

fn any_task_needs_docker_template(home: &Path) -> bool {
    task::list(home).is_ok_and(|records| {
        records.iter().any(|(_, task)| {
            template::repository_for(&task.main_checkout) == template::DOCKER_REPOSITORY
        })
    })
}

fn free_bytes_in(dir: &Path) -> Option<u64> {
    statvfs(dir).ok().and_then(|stats| {
        let bytes = u128::from(stats.blocks_available()) * u128::from(stats.fragment_size());
        u64::try_from(bytes).ok()
    })
}

fn remove_stale_work_dirs() {
    let Ok(entries) = fs::read_dir(env::temp_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_name) = entry.file_name().into_string() else {
            continue;
        };
        if !file_name.starts_with(WORK_DIR_PREFIX) {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if !metadata.is_dir() {
            continue;
        }
        let Ok(modified) = metadata.modified() else {
            continue;
        };
        let Ok(elapsed) = modified.elapsed() else {
            continue;
        };
        if elapsed.as_secs() > STALE_WORK_DIR_SECS {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

fn ensure_template(
    plan: &TemplatePlan<'_>,
    run: &impl Fn(&Path, &[&str], Option<&[u8]>) -> io::Result<Output>,
) -> Result<(), String> {
    let listing = list_templates(plan, run)?;
    remove_stale_templates(plan, run, &listing);
    if template::is_up_to_date(
        plan.repository,
        &template::parse_templates(&listing),
        plan.harnesses,
    ) {
        return Ok(());
    }
    if let Some(free_bytes) = plan.free_bytes {
        if free_bytes < MIN_FREE_BYTES {
            return Err(format!(
                "sandbox image needs about 12 GB of free disk space; only {} GB is free",
                free_bytes / (1024 * 1024 * 1024)
            ));
        }
    }
    let _ = fs::remove_dir_all(plan.work_dir);
    if let Err(error) = fs::DirBuilder::new().mode(0o700).create(plan.work_dir) {
        return Err(format!(
            "sandbox image work directory could not be created: {error}"
        ));
    }
    let result = build_and_load(plan, run);
    let _ = fs::remove_dir_all(plan.work_dir);
    result
}

fn build_and_load(
    plan: &TemplatePlan<'_>,
    run: &impl Fn(&Path, &[&str], Option<&[u8]>) -> io::Result<Output>,
) -> Result<(), String> {
    let context = plan.work_dir.join("context");
    prepare_context(&context, plan.pi_acp)
        .map_err(|error| format!("sandbox image context could not be prepared: {error}"))?;
    let reference = template::template_reference(plan.repository, plan.harnesses, plan.now_secs);
    let build_argv = build_argv(plan, &reference, &context);
    let build_output = run(
        plan.docker,
        &refs(&build_argv),
        Some(template::DOCKERFILE.as_bytes()),
    )
    .map_err(|error| format!("sandbox image build failed: {error}"))?;
    if !build_output.status.success() {
        return Err(format!(
            "sandbox image build failed: {}",
            stderr_tail(&build_output.stderr)
        ));
    }
    let tar = plan.work_dir.join("image.tar");
    let save_argv = vec![
        "save".to_string(),
        "-o".to_string(),
        tar.display().to_string(),
        reference.clone(),
    ];
    let save_result = run(plan.docker, &refs(&save_argv), None);
    let _ = run(plan.docker, &["image", "rm", &reference], None);
    let save_output =
        save_result.map_err(|error| format!("sandbox image export failed: {error}"))?;
    if !save_output.status.success() {
        return Err(format!(
            "sandbox image export failed: {}",
            stderr_tail(&save_output.stderr)
        ));
    }
    let load_argv = template::load_argv(&tar);
    let load_output = run(plan.sbx, &refs(&load_argv), None)
        .map_err(|error| format!("sandbox image load failed: {error}"))?;
    if !load_output.status.success() {
        return Err(format!(
            "sandbox image load failed: {}",
            stderr_tail(&load_output.stderr)
        ));
    }
    let listing = list_templates(plan, run)?;
    if !template::is_up_to_date(
        plan.repository,
        &template::parse_templates(&listing),
        plan.harnesses,
    ) {
        return Err("sandbox image was loaded but sbx does not list it".to_string());
    }
    remove_stale_templates(plan, run, &listing);
    Ok(())
}

fn build_argv(plan: &TemplatePlan<'_>, reference: &str, context: &Path) -> Vec<String> {
    let mut argv = vec![
        "build".to_string(),
        "--build-arg".to_string(),
        format!("AJAX_HARNESSES={}", plan.harnesses),
    ];
    if plan.repository == template::DOCKER_REPOSITORY {
        argv.push("--build-arg".to_string());
        argv.push("BASE=docker/sandbox-templates:shell-docker".to_string());
    }
    argv.extend([
        "-t".to_string(),
        reference.to_string(),
        "-f".to_string(),
        "-".to_string(),
        context.display().to_string(),
    ]);
    argv
}

fn list_templates(
    plan: &TemplatePlan<'_>,
    run: &impl Fn(&Path, &[&str], Option<&[u8]>) -> io::Result<Output>,
) -> Result<String, String> {
    let argv = template::list_argv();
    let output = run(plan.sbx, &refs(&argv), None)
        .map_err(|error| format!("sbx image list failed: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "sbx image list failed: {}",
            stderr_tail(&output.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn remove_stale_templates(
    plan: &TemplatePlan<'_>,
    run: &impl Fn(&Path, &[&str], Option<&[u8]>) -> io::Result<Output>,
    listing: &str,
) {
    for stale in template::stale_templates(
        plan.repository,
        &template::parse_templates(listing),
        plan.now_secs,
    ) {
        let mut assembled_ok = true;
        for reference in &stale.assembled {
            let argv = template::rm_argv(reference);
            if !succeeded(run(plan.sbx, &refs(&argv), None)) {
                tracing::debug!(
                    target: "ajax_web",
                    reference = %reference,
                    "sbx template removal failed"
                );
                assembled_ok = false;
            }
        }
        if assembled_ok {
            let argv = template::rm_argv(&stale.reference);
            if !succeeded(run(plan.sbx, &refs(&argv), None)) {
                tracing::debug!(
                    target: "ajax_web",
                    reference = %stale.reference,
                    "sbx template removal failed"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::os::unix::process::ExitStatusExt;
    use std::path::PathBuf;
    use std::process::ExitStatus;
    use std::time::Instant;

    const HARNESSES: &str = "pkg@1.0.0";
    const NOW: u64 = 1_700_000_000;
    const DOCKER: &str = "/opt/docker";
    const SBX: &str = "/opt/sbx";

    type RecordedCall = (String, Vec<String>, Option<Vec<u8>>);
    type Calls = RefCell<Vec<RecordedCall>>;

    fn output(code: i32) -> Output {
        output_with(code, &[], &[])
    }

    fn output_with(code: i32, stdout: &[u8], stderr: &[u8]) -> Output {
        Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: stdout.to_vec(),
            stderr: stderr.to_vec(),
        }
    }

    fn fail_on(args: &[&str], index: usize, value: &str, message: &[u8]) -> Output {
        if args.get(index) == Some(&value) {
            return output_with(1, &[], message);
        }
        output_with(0, b"", &[])
    }

    fn recorder<'a>(
        calls: &'a Calls,
        respond: impl Fn(&Path, &[&str]) -> Output + 'a,
    ) -> impl Fn(&Path, &[&str], Option<&[u8]>) -> io::Result<Output> + 'a {
        move |p, a, s| {
            let mut c = calls.borrow_mut();
            c.push((p.display().to_string(), argv(a), s.map(Vec::from)));
            Ok(respond(p, a))
        }
    }

    fn scratch_dir(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/sandbox-tests/sandbox-image/sbx-template")
            .join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn argv(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| (*part).to_string()).collect()
    }

    fn up_to_date_listing(repository: &str, harnesses: &str, now_secs: u64) -> String {
        let reference = template::template_reference(repository, harnesses, now_secs);
        let (_, tag) = reference.rsplit_once(':').unwrap_or(("", ""));
        format!("{repository} {tag} current-id\n")
    }

    fn stale_listing() -> (String, String, String) {
        let current = up_to_date_listing(template::REPOSITORY, HARNESSES, NOW);
        let stale_reference = template::template_reference(template::REPOSITORY, "old", NOW - 100);
        let (_, stale_tag) = stale_reference.rsplit_once(':').unwrap_or(("", ""));
        let assembled = "sandbox-kit-assembled:assembled-old".to_string();
        let listing = format!(
            "{current}ajax-sbx {stale_tag} stale-id\nsandbox-kit-assembled assembled-old stale-id\n"
        );
        (listing, stale_reference, assembled)
    }

    fn plan<'a>(
        repository: &'a str,
        work_dir: &'a Path,
        free_bytes: Option<u64>,
    ) -> TemplatePlan<'a> {
        TemplatePlan {
            repository,
            docker: Path::new(DOCKER),
            sbx: Path::new(SBX),
            harnesses: HARNESSES,
            work_dir,
            now_secs: NOW,
            free_bytes,
            pi_acp: None,
        }
    }

    fn call_count(calls: &Calls) -> usize {
        calls.borrow().len()
    }

    #[test]
    fn up_to_date_does_no_build() {
        let work_dir = scratch_dir("up-to-date").join("work");
        let calls = Calls::default();
        let listing = up_to_date_listing(template::REPOSITORY, HARNESSES, NOW);
        let run = recorder(&calls, |_, _| output_with(0, listing.as_bytes(), &[]));

        ensure_template(&plan(template::REPOSITORY, &work_dir, None), &run).expect("up to date");

        assert_eq!(call_count(&calls), 1);
        assert_eq!(calls.borrow()[0].1, argv(&["--no-input", "template", "ls"]));
        assert!(!work_dir.exists());
    }

    #[test]
    fn a_full_build_runs_the_exact_ordered_argv_and_passes_the_dockerfile_on_stdin() {
        let work_dir = scratch_dir("full-build").join("work");
        let calls = Calls::default();
        let list_count = Cell::new(0usize);
        let second_listing = up_to_date_listing(template::REPOSITORY, HARNESSES, NOW);
        let run = recorder(&calls, |program, args| {
            if program == Path::new(SBX) && args[1] == "template" && args[2] == "ls" {
                let count = list_count.replace(list_count.get() + 1);
                let l = second_listing.as_bytes();
                let s = [b"" as &[u8], l][count.min(1)];
                return output_with(0, s, &[]);
            }
            output(0)
        });

        ensure_template(&plan(template::REPOSITORY, &work_dir, None), &run).expect("full build");
        drop(run);

        let reference = template::template_reference(template::REPOSITORY, HARNESSES, NOW);
        let context = work_dir.join("context");
        let tar = work_dir.join("image.tar");
        let calls = calls.into_inner();
        assert_eq!(
            calls,
            vec![
                (
                    SBX.to_string(),
                    argv(&["--no-input", "template", "ls"]),
                    None
                ),
                (
                    DOCKER.to_string(),
                    argv(&[
                        "build",
                        "--build-arg",
                        &format!("AJAX_HARNESSES={HARNESSES}"),
                        "-t",
                        &reference,
                        "-f",
                        "-",
                        &context.display().to_string(),
                    ]),
                    Some(template::DOCKERFILE.as_bytes().to_vec()),
                ),
                (
                    DOCKER.to_string(),
                    argv(&["save", "-o", &tar.display().to_string(), &reference]),
                    None
                ),
                (DOCKER.to_string(), argv(&["image", "rm", &reference]), None),
                (
                    SBX.to_string(),
                    argv(&["--no-input", "template", "load", &tar.display().to_string()]),
                    None
                ),
                (
                    SBX.to_string(),
                    argv(&["--no-input", "template", "ls"]),
                    None
                ),
            ]
        );
        assert!(!work_dir.exists());
    }

    #[test]
    fn low_disk_errors_before_any_docker_call_and_names_the_free_amount() {
        let work_dir = scratch_dir("low-disk").join("work");
        let calls = Calls::default();
        let run = recorder(&calls, |_, _| output_with(0, b"", &[]));

        let error = ensure_template(
            &plan(
                template::REPOSITORY,
                &work_dir,
                Some(3 * 1024 * 1024 * 1024),
            ),
            &run,
        )
        .expect_err("low disk is an error");

        assert!(
            error.contains("sandbox image needs about 12 GB of free disk space; only 3 GB is free"),
            "{error}"
        );
        assert_eq!(call_count(&calls), 1);
        assert_eq!(calls.borrow()[0].0, SBX);
        assert!(!work_dir.exists());
    }

    #[test]
    fn a_list_failure_reports_the_stderr_tail_and_stops() {
        let work_dir = scratch_dir("list-fails").join("work");
        let calls = Calls::default();
        let run = recorder(&calls, |_, _| output_with(1, &[], b"sbx unavailable\n"));

        let error = ensure_template(&plan(template::REPOSITORY, &work_dir, None), &run)
            .expect_err("list fails");

        assert!(error.starts_with("sbx image list failed: "), "{error}");
        assert!(error.contains("sbx unavailable"), "{error}");
        assert_eq!(call_count(&calls), 1);
        assert!(!work_dir.exists());
    }

    #[test]
    fn a_build_failure_reports_its_message_and_removes_work_dir() {
        let work_dir = scratch_dir("build-fails").join("work");
        let calls = Calls::default();
        let run = recorder(&calls, |_, args| {
            fail_on(args, 0, "build", b"docker build broke\n")
        });

        let error = ensure_template(&plan(template::REPOSITORY, &work_dir, None), &run)
            .expect_err("build fails");

        assert!(error.starts_with("sandbox image build failed: "), "{error}");
        assert!(error.contains("docker build broke"), "{error}");
        assert_eq!(call_count(&calls), 2);
        assert!(!work_dir.exists());
    }

    #[test]
    fn a_save_failure_still_runs_image_rm_and_reports_export() {
        let work_dir = scratch_dir("save-fails").join("work");
        let calls = Calls::default();
        let run = recorder(&calls, |_, args| fail_on(args, 0, "save", b"save broke\n"));

        let error = ensure_template(&plan(template::REPOSITORY, &work_dir, None), &run)
            .expect_err("save fails");
        drop(run);

        assert!(
            error.starts_with("sandbox image export failed: "),
            "{error}"
        );
        assert!(error.contains("save broke"), "{error}");
        let calls = calls.into_inner();
        assert_eq!(calls.len(), 4);
        assert_eq!(calls[2].1[0], "save");
        assert_eq!(
            calls[3].1,
            argv(&[
                "image",
                "rm",
                &template::template_reference(template::REPOSITORY, HARNESSES, NOW),
            ])
        );
        assert!(!work_dir.exists());
    }

    #[test]
    fn a_load_failure_reports_its_message_and_removes_work_dir() {
        let work_dir = scratch_dir("load-fails").join("work");
        let calls = Calls::default();
        let run = recorder(&calls, |_, args| fail_on(args, 2, "load", b"load broke\n"));

        let error = ensure_template(&plan(template::REPOSITORY, &work_dir, None), &run)
            .expect_err("load fails");

        assert!(error.starts_with("sandbox image load failed: "), "{error}");
        assert!(error.contains("load broke"), "{error}");
        assert_eq!(call_count(&calls), 5);
        assert!(!work_dir.exists());
    }

    #[test]
    fn a_load_that_succeeds_but_is_not_listed_is_an_error() {
        let work_dir = scratch_dir("load-not-listed").join("work");
        let calls = Calls::default();
        let run = recorder(&calls, |_, _| output_with(0, b"", &[]));

        let error = ensure_template(&plan(template::REPOSITORY, &work_dir, None), &run)
            .expect_err("not listed");

        assert_eq!(error, "sandbox image was loaded but sbx does not list it");
        assert_eq!(call_count(&calls), 6);
        assert!(!work_dir.exists());
    }

    #[test]
    fn a_failed_assembled_removal_keeps_the_template_tag() {
        let work_dir = scratch_dir("failed-removal").join("work");
        let (listing, stale_reference, assembled) = stale_listing();
        let calls = Calls::default();
        let run = recorder(&calls, |_, args| {
            if args.len() > 2 && args[2] == "rm" && args.contains(&assembled.as_str()) {
                output(1)
            } else if args.len() > 2 && args[2] == "ls" {
                output_with(0, listing.as_bytes(), &[])
            } else {
                output(0)
            }
        });

        ensure_template(&plan(template::REPOSITORY, &work_dir, None), &run)
            .expect("removal failure is not fatal");

        let calls = calls.borrow();
        assert_eq!(calls.len(), 2);
        assert_eq!(
            calls[1].1,
            argv(&["--no-input", "template", "rm", "--force", &assembled])
        );
        assert!(!calls
            .iter()
            .any(|(_, args, _)| args.contains(&stale_reference)));
        assert!(!work_dir.exists());
    }

    #[test]
    fn an_accepted_assembled_removal_removes_both() {
        let work_dir = scratch_dir("accepted-removal").join("work");
        let (listing, stale_reference, assembled) = stale_listing();
        let calls = Calls::default();
        let run = recorder(&calls, |_, args| {
            if args.len() > 2 && args[2] == "ls" {
                output_with(0, listing.as_bytes(), &[])
            } else {
                output(0)
            }
        });

        ensure_template(&plan(template::REPOSITORY, &work_dir, None), &run)
            .expect("removal accepted");

        let calls = calls.borrow();
        assert_eq!(calls.len(), 3);
        assert_eq!(
            calls[1].1,
            argv(&["--no-input", "template", "rm", "--force", &assembled])
        );
        assert_eq!(
            calls[2].1,
            argv(&["--no-input", "template", "rm", "--force", &stale_reference])
        );
        assert!(!work_dir.exists());
    }

    #[test]
    fn docker_variant_build_uses_exact_argv() {
        let work_dir = scratch_dir("docker-variant-build").join("work");
        let calls = Calls::default();
        let list_count = Cell::new(0usize);
        let second_listing = up_to_date_listing(template::DOCKER_REPOSITORY, HARNESSES, NOW);
        let run = recorder(&calls, |program, args| {
            if program == Path::new(SBX) && args[1] == "template" && args[2] == "ls" {
                let count = list_count.replace(list_count.get() + 1);
                let l = second_listing.as_bytes();
                let s = [b"" as &[u8], l][count.min(1)];
                return output_with(0, s, &[]);
            }
            output(0)
        });

        ensure_template(&plan(template::DOCKER_REPOSITORY, &work_dir, None), &run)
            .expect("docker build");
        drop(run);

        let reference = template::template_reference(template::DOCKER_REPOSITORY, HARNESSES, NOW);
        let context = work_dir.join("context");
        let tar = work_dir.join("image.tar");
        let calls = calls.into_inner();
        assert_eq!(
            calls[1].1,
            argv(&[
                "build",
                "--build-arg",
                &format!("AJAX_HARNESSES={HARNESSES}"),
                "--build-arg",
                "BASE=docker/sandbox-templates:shell-docker",
                "-t",
                &reference,
                "-f",
                "-",
                &context.display().to_string(),
            ])
        );
        assert_eq!(
            calls[2].1,
            argv(&["save", "-o", &tar.display().to_string(), &reference])
        );
        assert!(!work_dir.exists());
    }

    #[test]
    fn docker_variant_is_not_built_without_a_matching_task_record() {
        let home_dir = scratch_dir("no-docker-record");
        let work_dir = scratch_dir("no-docker-record-work").join("work");
        let calls = Calls::default();
        let list_count = Cell::new(0usize);
        let second_listing = up_to_date_listing(template::REPOSITORY, HARNESSES, NOW);
        let run = recorder(&calls, |program, args| {
            if program == Path::new(SBX) && args[1] == "template" && args[2] == "ls" {
                let count = list_count.replace(list_count.get() + 1);
                let l = second_listing.as_bytes();
                let s = [b"" as &[u8], l][count.min(1)];
                return output_with(0, s, &[]);
            }
            output(0)
        });

        ensure_sbx_templates(
            Some(&home_dir),
            plan(template::REPOSITORY, &work_dir, None),
            None,
            run,
        )
        .expect("plain only");

        assert!(!calls
            .borrow()
            .iter()
            .any(|(_, args, _)| args.iter().any(|part| part.contains("shell-docker"))));
        assert!(!work_dir.exists());
    }

    #[test]
    fn plain_build_failure_still_attempts_docker_variant() {
        use ajax_core::adapters::sbx::task::{self, SbxTask};
        use ajax_core::config::SandboxConfig;

        let home_dir = scratch_dir("plain-fail-still-docker");
        let main_checkout = home_dir.join("main");
        fs::create_dir_all(main_checkout.join(".devcontainer")).unwrap();
        let worktree = home_dir.join("worktree");
        fs::create_dir_all(&worktree).unwrap();
        let sbx_task = SbxTask {
            sandbox: "ajax-docker-task".to_string(),
            main_checkout,
            branch: "ajax/test".to_string(),
            resources: SandboxConfig {
                cpus: 2,
                memory: "4g".to_string(),
                browse_hosts: Vec::new(),
            },
            setup: None,
        };
        task::save(&home_dir, &worktree, &sbx_task).unwrap();

        let work_dir = scratch_dir("plain-fail-still-docker-work").join("work");
        let calls = Calls::default();
        let run = recorder(&calls, |program, args| {
            if program == Path::new(DOCKER) && args.first() == Some(&"build") {
                if args.contains(&"BASE=docker/sandbox-templates:shell-docker") {
                    return output_with(1, &[], b"docker build ran\n");
                }
                return output_with(1, &[], b"plain build broke\n");
            }
            if program == Path::new(SBX)
                && args.get(1) == Some(&"template")
                && args.get(2) == Some(&"ls")
            {
                return output_with(0, b"", &[]);
            }
            output(0)
        });

        let error = ensure_sbx_templates(
            Some(&home_dir),
            plan(template::REPOSITORY, &work_dir, None),
            None,
            run,
        )
        .expect_err("plain failure wins");

        assert!(error.contains("plain build broke"), "{error}");
        assert!(
            calls.borrow().iter().any(|(_, args, _)| {
                args.iter()
                    .any(|part| *part == "BASE=docker/sandbox-templates:shell-docker")
            }),
            "{:?}",
            calls.borrow()
        );
        assert!(!work_dir.exists());
    }

    #[test]
    #[ignore = "builds and loads the real image; needs docker, sbx and about 12 GB free"]
    fn builds_and_loads_the_real_image() {
        let start = Instant::now();
        ensure_sbx_template().expect("first real build and load");
        println!("first ensure_sbx_template took {:?}", start.elapsed());
        let start = Instant::now();
        ensure_sbx_template().expect("second real build and load");
        println!("second ensure_sbx_template took {:?}", start.elapsed());
    }
}
