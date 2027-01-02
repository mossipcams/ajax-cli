use std::{
    env, fs, io,
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
};

pub mod sbx_template;

mod prune;

use ajax_core::adapters::{
    docker_sandbox::{
        build_argv_with_harnesses, image_tag, resolve_docker, DELEGATE_CLIENT, DOCKERFILE,
    },
    sandbox::sandbox_enabled,
};
use nix::unistd::{getgid, getuid};

use super::program::{global_npm_root, resolve_program};

const CONTEXT_DIR: &str = "ajax-sandbox-image-context";
const PI_ACP: &str = "pi-acp";
const STDERR_TAIL_LINES: usize = 12;

static BUILD_STARTED: AtomicBool = AtomicBool::new(false);
static TEMPLATE_STARTED: AtomicBool = AtomicBool::new(false);

struct BuildStartedGuard;

impl Drop for BuildStartedGuard {
    fn drop(&mut self) {
        BUILD_STARTED.store(false, Ordering::SeqCst);
    }
}

struct TemplateStartedGuard;

impl Drop for TemplateStartedGuard {
    fn drop(&mut self) {
        TEMPLATE_STARTED.store(false, Ordering::SeqCst);
    }
}

fn run_sandbox_image_sequence(image: impl FnOnce(), after: impl FnOnce(), template: impl FnOnce()) {
    if !BUILD_STARTED.swap(true, Ordering::SeqCst) {
        let _guard = BuildStartedGuard;
        image();
    }
    after();
    if !TEMPLATE_STARTED.swap(true, Ordering::SeqCst) {
        let _guard = TemplateStartedGuard;
        template();
    }
}

struct ImagePlan<'a> {
    pub(crate) tag: &'a str,
    uid: u32,
    gid: u32,
    pub(crate) home: &'a Path,
    pub(crate) context: &'a Path,
    harnesses: String,
    pi_acp: fn() -> Option<PathBuf>,
}

pub fn ensure_image_in_background() {
    ensure_image_then(|| {});
}

pub fn ensure_image_then(after: impl FnOnce() + Send + 'static) {
    if !sandbox_enabled() {
        return;
    }
    let spawned = thread::Builder::new()
        .name("ajax-sandbox-image".to_string())
        .spawn(move || {
            run_sandbox_image_sequence(build_missing_image, after, || {
                if let Err(error) = sbx_template::ensure_sbx_template() {
                    tracing::warn!(
                        target: "ajax_web",
                        error = %error,
                        "sandbox template build failed"
                    );
                }
            });
        });
    if let Err(error) = spawned {
        tracing::warn!(target: "ajax_web", error = %error, "sandbox image build thread did not start");
    }
}

fn build_missing_image() {
    let Ok(docker) = resolve_docker() else {
        return;
    };
    let Some(home) = env::var_os("HOME").map(PathBuf::from) else {
        return;
    };
    let tag = image_tag();
    let context = env::temp_dir().join(format!("{CONTEXT_DIR}-{}", std::process::id()));
    let harnesses = resolve_current_harnesses(default_harness_pins());
    let plan = ImagePlan {
        tag: &tag,
        uid: getuid().as_raw(),
        gid: getgid().as_raw(),
        home: &home,
        context: &context,
        harnesses,
        pi_acp: || global_npm_root().map(|root| root.join(PI_ACP)),
    };
    if let Err(error) = ensure_image(&docker, &plan, run_docker) {
        tracing::warn!(target: "ajax_web", error = %error, "sandbox image build failed");
    }
}

fn ensure_image(
    docker: &Path,
    plan: &ImagePlan<'_>,
    run: impl Fn(&Path, &[&str], Option<&[u8]>) -> io::Result<Output>,
) -> Result<(), String> {
    if !succeeded(run(
        docker,
        &["info", "--format", "{{.ServerVersion}}"],
        None,
    )) {
        return Ok(());
    }
    if succeeded(run(docker, &["image", "inspect", plan.tag], None)) {
        let current = run(
            docker,
            &[
                "image",
                "inspect",
                "--format",
                "{{index .Config.Labels \"ajax.harnesses\"}}",
                plan.tag,
            ],
            None,
        )
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string());
        if current.as_deref() == Some(plan.harnesses.as_str()) {
            return Ok(());
        }
    }
    tracing::info!(target: "ajax_web", tag = plan.tag, "building sandbox image");
    let pi_acp = (plan.pi_acp)();
    let built = prepare_context(plan.context, pi_acp.as_deref())
        .map_err(|error| format!("sandbox image context could not be prepared: {error}"))
        .and_then(|()| {
            let argv = build_argv_with_harnesses(
                plan.tag,
                plan.uid,
                plan.gid,
                plan.home,
                plan.context,
                &plan.harnesses,
            );
            run(docker, &refs(&argv), Some(DOCKERFILE.as_bytes()))
                .map_err(|error| format!("sandbox image build could not start: {error}"))
        });
    let _ = fs::remove_dir_all(plan.context);
    let output = built?;
    if output.status.success() {
        tracing::info!(target: "ajax_web", tag = plan.tag, "sandbox image built");
        prune::prune_old_agent_images(docker, plan.tag, &run);
        let _ = run(
            docker,
            &[
                "image",
                "prune",
                "-f",
                "--filter",
                "dangling=true",
                "--filter",
                "label=ajax.harnesses",
            ],
            None,
        );
        return Ok(());
    }
    Err(format!(
        "sandbox image build failed: {}",
        stderr_tail(&output.stderr)
    ))
}

fn is_harness_pin(token: &str) -> bool {
    token.contains('@')
        && token
            .rsplit_once('@')
            .is_some_and(|(_, version)| parse_version(version).is_some())
}

fn default_harness_pins() -> Vec<String> {
    harness_pins(DOCKERFILE)
}

fn harness_pins(dockerfile: &str) -> Vec<String> {
    let mut pins = Vec::new();
    let mut in_arg = false;
    for line in dockerfile.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("ARG AJAX_HARNESSES=") {
            in_arg = true;
            let rest = trimmed
                .trim_start_matches("ARG AJAX_HARNESSES=")
                .trim_start_matches('\\')
                .trim_start_matches('"')
                .trim_end_matches('\\');
            if !rest.is_empty() {
                pins.extend(
                    pin_tokens(rest)
                        .into_iter()
                        .filter(|token| is_harness_pin(token)),
                );
            }
            if !trimmed.ends_with('\\') {
                break;
            }
            continue;
        }
        if !in_arg {
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        pins.extend(
            pin_tokens(trimmed.trim_end_matches('\\'))
                .into_iter()
                .filter(|token| is_harness_pin(token)),
        );
        if !trimmed.ends_with('\\') {
            break;
        }
    }
    pins
}

fn resolve_current_harnesses(pins: Vec<String>) -> String {
    let Some(npm) = resolve_program("npm") else {
        return pins.join(" ");
    };
    resolve_harness_pins(&pins, |spec| {
        Command::new(&npm)
            .args(["view", spec, "version", "--json"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
    })
}

fn resolve_harness_pins(pins: &[String], lookup: impl Fn(&str) -> io::Result<Output>) -> String {
    pins.iter()
        .map(|pin| {
            let Some((name, version)) = pin.rsplit_once('@') else {
                return pin.clone();
            };
            let Some(resolved) = lookup(&harness_spec(name, version))
                .ok()
                .filter(|output| output.status.success())
                .and_then(|output| {
                    let value: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
                    let candidates: Vec<&str> = match &value {
                        serde_json::Value::String(single) => vec![single.as_str()],
                        serde_json::Value::Array(items) => {
                            items.iter().filter_map(|item| item.as_str()).collect()
                        }
                        _ => Vec::new(),
                    };
                    candidates
                        .into_iter()
                        .filter_map(|candidate| {
                            parse_version(candidate).map(|parsed| (parsed, candidate))
                        })
                        .max_by_key(|(parsed, _)| *parsed)
                        .map(|(_, candidate)| candidate.to_string())
                })
            else {
                return pin.clone();
            };
            format!("{name}@{resolved}")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn harness_spec(name: &str, version: &str) -> String {
    if name != "@anthropic-ai/claude-agent-sdk"
        && parse_version(version).is_some_and(|(major, _, _)| major == 0)
    {
        format!("{name}@>={version} <1.0.0")
    } else {
        format!("{name}@^{version}")
    }
}

fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let core = text.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    parts.next().is_none().then_some((major, minor, patch))
}

fn pin_tokens(line: &str) -> Vec<String> {
    line.split_whitespace()
        .map(|token| token.trim_matches('"').to_string())
        .filter(|token| !token.is_empty())
        .collect()
}

fn prepare_context(context: &Path, pi_acp: Option<&Path>) -> io::Result<()> {
    if let Err(error) = fs::remove_dir_all(context) {
        if error.kind() != io::ErrorKind::NotFound {
            return Err(error);
        }
    }
    fs::DirBuilder::new().mode(0o700).create(context)?;
    let mut client = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o755)
        .open(context.join("ajax"))?;
    client.write_all(DELEGATE_CLIENT.as_bytes())?;
    if let Some(source) = pi_acp.filter(|source| source.exists()) {
        let status = Command::new("cp")
            .arg("-a")
            .arg(source)
            .arg(context.join(PI_ACP))
            .status()?;
        if !status.success() {
            return Err(io::Error::other(format!(
                "cp -a {} failed",
                source.display()
            )));
        }
    }
    Ok(())
}

fn run_docker(docker: &Path, args: &[&str], stdin: Option<&[u8]>) -> io::Result<Output> {
    let mut command = Command::new(docker);
    command
        .args(args)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn()?;
    if let (Some(bytes), Some(mut pipe)) = (stdin, child.stdin.take()) {
        pipe.write_all(bytes)?;
    }
    child.wait_with_output()
}

fn stderr_tail(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(STDERR_TAIL_LINES);
    lines[start..].join("\n")
}

fn succeeded(result: io::Result<Output>) -> bool {
    result.is_ok_and(|output| output.status.success())
}

fn refs(argv: &[String]) -> Vec<&str> {
    argv.iter().map(String::as_str).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;

    const TAG: &str = "ajax-agent:test";
    const UID: u32 = 501;
    const GID: u32 = 20;
    const HOME: &str = "/ajax-test-home";
    const HARNESSES: &str = "pkg@1.0.0 other@2.0.0";

    fn argv(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| (*part).to_string()).collect()
    }

    type Calls = RefCell<Vec<(Vec<String>, Option<Vec<u8>>)>>;

    fn output_with_stdout(code: i32, stdout: &[u8]) -> Output {
        Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: stdout.to_vec(),
            stderr: Vec::new(),
        }
    }

    fn output(code: i32) -> Output {
        Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: Vec::new(),
            stderr: Vec::new(),
        }
    }

    fn scratch_dir(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/sandbox-tests/sandbox-image")
            .join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn image_recorder<'a>(
        calls: &'a Calls,
        respond: impl Fn(&[&str]) -> Output + 'a,
    ) -> impl Fn(&Path, &[&str], Option<&[u8]>) -> io::Result<Output> + 'a {
        move |_, args, stdin| {
            calls.borrow_mut().push((
                args.iter().map(|arg| arg.to_string()).collect(),
                stdin.map(<[u8]>::to_vec),
            ));
            Ok(respond(args))
        }
    }

    fn plan<'a>(home: &'a Path, context: &'a Path) -> ImagePlan<'a> {
        ImagePlan {
            tag: TAG,
            uid: UID,
            gid: GID,
            home,
            context,
            harnesses: HARNESSES.to_string(),
            pi_acp: || None,
        }
    }

    #[test]
    fn a_present_image_is_neither_rebuilt_nor_given_a_context() {
        let dir = scratch_dir("present");
        let context = dir.join("context");
        let calls = Calls::default();
        let run = image_recorder(&calls, |args| {
            if args.iter().any(|arg| arg.contains("ajax.harnesses")) {
                output_with_stdout(0, HARNESSES.as_bytes())
            } else {
                output(0)
            }
        });

        ensure_image(
            Path::new("/opt/docker"),
            &plan(Path::new(HOME), &context),
            run,
        )
        .expect("present image is not an error");

        let calls = calls.into_inner();
        assert_eq!(
            calls,
            vec![
                (argv(&["info", "--format", "{{.ServerVersion}}"]), None),
                (argv(&["image", "inspect", TAG]), None),
                (
                    argv(&[
                        "image",
                        "inspect",
                        "--format",
                        "{{index .Config.Labels \"ajax.harnesses\"}}",
                        TAG
                    ]),
                    None
                ),
            ]
        );
        assert!(!context.exists());
    }

    #[test]
    fn an_unreachable_daemon_builds_nothing_and_is_not_an_error() {
        let dir = scratch_dir("daemon-down");
        let context = dir.join("context");
        let calls = Calls::default();
        let run = image_recorder(&calls, |_| output(1));

        ensure_image(
            Path::new("/opt/docker"),
            &plan(Path::new(HOME), &context),
            run,
        )
        .expect("unreachable daemon is quiet");

        let calls = calls.into_inner();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0[0], "info");
        assert!(!context.exists());
    }

    #[test]
    fn a_missing_image_is_built_from_the_embedded_dockerfile_on_stdin() {
        let dir = scratch_dir("missing");
        let context = dir.join("context");
        let calls = Calls::default();
        let run = image_recorder(&calls, |args| {
            output(if args[0] == "image" { 1 } else { 0 })
        });

        ensure_image(
            Path::new("/opt/docker"),
            &plan(Path::new(HOME), &context),
            run,
        )
        .expect("successful build");

        let calls = calls.into_inner();
        assert_eq!(calls.len(), 5);
        let expected =
            build_argv_with_harnesses(TAG, UID, GID, Path::new(HOME), &context, HARNESSES);

        assert_eq!(calls[2].0, expected);
        assert_eq!(calls[2].1.as_deref(), Some(DOCKERFILE.as_bytes()));
        assert_eq!(
            calls[3].0,
            argv(&[
                "image",
                "ls",
                "--filter",
                "reference=ajax-agent:*",
                "--format",
                "{{.Repository}}:{{.Tag}}\t{{.CreatedSince}}"
            ])
        );
        assert_eq!(
            calls[4].0,
            argv(&[
                "image",
                "prune",
                "-f",
                "--filter",
                "dangling=true",
                "--filter",
                "label=ajax.harnesses",
            ])
        );
        assert!(!context.exists());
    }

    #[test]
    fn a_failed_build_reports_the_tail_of_stderr() {
        let dir = scratch_dir("build-fails");
        let context = dir.join("context");
        let calls = Calls::default();
        let run = image_recorder(&calls, |args| {
            if args[0] == "build" {
                Output {
                    status: ExitStatus::from_raw(1 << 8),
                    stdout: Vec::new(),
                    stderr: b"step one\nE: unable to fetch\n".to_vec(),
                }
            } else {
                output(if args[0] == "image" { 1 } else { 0 })
            }
        });

        let error = ensure_image(
            Path::new("/opt/docker"),
            &plan(Path::new(HOME), &context),
            run,
        )
        .expect_err("failed build is an error");

        assert!(error.contains("E: unable to fetch"), "{error}");
    }

    #[test]
    fn the_build_context_is_private_during_the_build_and_removed_after() {
        let dir = scratch_dir("private-context");
        let context = dir.join("context");
        let calls = Calls::default();
        let recorded = image_recorder(&calls, |args| {
            output(if args[0] == "image" { 1 } else { 0 })
        });
        let mode = Cell::new(None);
        let run = |docker: &Path, args: &[&str], stdin: Option<&[u8]>| {
            if args[0] == "build" {
                let metadata = fs::metadata(&context).expect("context exists during build");
                mode.set(Some(metadata.permissions().mode() & 0o777));
            }
            recorded(docker, args, stdin)
        };

        ensure_image(
            Path::new("/opt/docker"),
            &plan(Path::new(HOME), &context),
            run,
        )
        .expect("successful build");

        assert_eq!(mode.get(), Some(0o700));
        assert!(!context.exists());
    }

    #[test]
    fn the_context_carries_pi_acp_only_when_its_source_exists() {
        let dir = scratch_dir("context");
        let source = dir.join("npm/pi-acp");
        fs::create_dir_all(source.join("dist")).unwrap();
        fs::write(source.join("dist/index.js"), "export {};").unwrap();

        let with_source = dir.join("with-source");
        let stale = with_source.join("stale.txt");
        fs::create_dir_all(&with_source).unwrap();
        fs::write(&stale, "old").unwrap();
        prepare_context(&with_source, Some(&source)).expect("context with source");
        assert!(with_source.join("pi-acp/dist/index.js").is_file());
        assert!(!stale.exists());

        let missing = dir.join("missing-source");
        prepare_context(&missing, Some(&dir.join("npm/absent"))).expect("context without source");
        assert!(missing.is_dir());
        assert!(!missing.join("pi-acp").exists());

        let none = dir.join("no-source");
        prepare_context(&none, None).expect("context without any source");
        assert!(!none.join("pi-acp").exists());

        let client = fs::read(none.join("ajax")).expect("delegate client");
        assert_eq!(client, DELEGATE_CLIENT.as_bytes());
        let mode = fs::metadata(none.join("ajax"))
            .expect("delegate client metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o755);
    }

    fn listing_listing(stdout: &[u8]) -> Output {
        Output {
            status: ExitStatus::from_raw(0 << 8),
            stdout: stdout.to_vec(),
            stderr: Vec::new(),
        }
    }

    const SAMPLE_LISTING: &str =
        "ajax-agent:aaaaaaaaaaaaaaaa\t8 days ago\najax-agent:cccccccccccccccc\t1 day ago\n";

    #[test]
    fn a_successful_build_removes_only_stale_agent_images_and_prunes_the_cache() {
        let dir = scratch_dir("prune");
        let context = dir.join("context");
        let calls = Calls::default();
        let run = image_recorder(&calls, |args| {
            if args[0] == "image" && args[1] == "ls" {
                listing_listing(SAMPLE_LISTING.as_bytes())
            } else {
                output(if args[0] == "image" { 1 } else { 0 })
            }
        });

        ensure_image(
            Path::new("/opt/docker"),
            &plan(Path::new(HOME), &context),
            run,
        )
        .expect("successful build with cleanup");

        let calls = calls.into_inner();
        assert_eq!(calls.len(), 7);
        assert_eq!(
            calls[0].0,
            argv(&["info", "--format", "{{.ServerVersion}}"])
        );
        assert_eq!(calls[1].0, argv(&["image", "inspect", TAG]));
        let build = build_argv_with_harnesses(TAG, UID, GID, Path::new(HOME), &context, HARNESSES);
        assert_eq!(calls[2].0, build);
        assert_eq!(
            calls[3].0,
            argv(&[
                "image",
                "ls",
                "--filter",
                "reference=ajax-agent:*",
                "--format",
                "{{.Repository}}:{{.Tag}}\t{{.CreatedSince}}"
            ])
        );
        assert_eq!(
            calls[4].0,
            argv(&["image", "rm", "ajax-agent:aaaaaaaaaaaaaaaa"])
        );
        assert_eq!(
            calls[5].0,
            argv(&["builder", "prune", "-f", "--filter", "until=168h"])
        );
        assert_eq!(
            calls[6].0,
            argv(&[
                "image",
                "prune",
                "-f",
                "--filter",
                "dangling=true",
                "--filter",
                "label=ajax.harnesses",
            ])
        );
    }

    #[test]
    fn a_cleanup_failure_never_fails_the_build() {
        let dir = scratch_dir("prune-fails");
        let context = dir.join("context");
        let calls = Calls::default();
        let run = |_docker: &Path, args: &[&str], stdin: Option<&[u8]>| {
            calls.borrow_mut().push((
                args.iter().map(|arg| arg.to_string()).collect(),
                stdin.map(<[u8]>::to_vec),
            ));
            if args[0] == "image" && args.len() > 1 && args[1] == "ls" {
                Ok(listing_listing(SAMPLE_LISTING.as_bytes()))
            } else if args[0] == "build" || args[0] == "info" {
                Ok(output(0))
            } else if args[0] == "image" {
                Ok(output(1))
            } else {
                Err(io::Error::other("docker gone"))
            }
        };

        ensure_image(
            Path::new("/opt/docker"),
            &plan(Path::new(HOME), &context),
            run,
        )
        .expect("cleanup failure is ignored");

        let calls = calls.into_inner();
        assert_eq!(calls.len(), 7);
        assert_eq!(calls[3].0[0..2], ["image".to_string(), "ls".to_string()]);
        assert_eq!(
            calls[4].0,
            argv(&["image", "rm", "ajax-agent:aaaaaaaaaaaaaaaa"])
        );
        assert_eq!(calls[5].0[0], "builder");
        assert_eq!(
            calls[6].0,
            argv(&[
                "image",
                "prune",
                "-f",
                "--filter",
                "dangling=true",
                "--filter",
                "label=ajax.harnesses",
            ])
        );
    }

    #[test]
    fn a_label_mismatch_rebuilds_in_place_with_the_resolved_harnesses() {
        let dir = scratch_dir("label-differs");
        let context = dir.join("context");
        let calls = Calls::default();
        let run = image_recorder(&calls, |args| {
            if args.iter().any(|arg| arg.contains("ajax.harnesses")) {
                output_with_stdout(0, b"pkg@1.0.0\n")
            } else {
                output(0)
            }
        });

        ensure_image(
            Path::new("/opt/docker"),
            &plan(Path::new(HOME), &context),
            run,
        )
        .expect("rebuild with newer harnesses");

        let calls = calls.into_inner();
        assert_eq!(calls.len(), 7);
        assert_eq!(
            calls[3].0,
            build_argv_with_harnesses(TAG, UID, GID, Path::new(HOME), &context, HARNESSES)
        );
        assert!(!context.exists());
    }

    #[test]
    fn resolver_picks_the_highest_in_range_version_and_keeps_order() {
        let pins = argv(&["@scope/pkg@1.2.3", "plain@0.2.0", "broken@1.0.0"]);
        let resolved = resolve_harness_pins(&pins, |spec| match spec {
            "@scope/pkg@^1.2.3" => Ok(output_with_stdout(0, br#"["1.2.4", "1.3.0", "1.2.3"]"#)),
            "plain@>=0.2.0 <1.0.0" => Ok(output_with_stdout(0, br#"["0.2.0", "0.2.5", "0.10.0"]"#)),
            _ => Err(io::Error::other("npm unavailable")),
        });
        assert_eq!(resolved, "@scope/pkg@1.3.0 plain@0.10.0 broken@1.0.0");
    }

    #[test]
    fn claude_agent_sdk_keeps_its_caret_range() {
        let pins = argv(&["@anthropic-ai/claude-agent-sdk@0.3.331"]);
        let resolved = resolve_harness_pins(&pins, |spec| match spec {
            "@anthropic-ai/claude-agent-sdk@^0.3.331" => {
                Ok(output_with_stdout(0, br#"["0.3.331", "0.3.356"]"#))
            }
            _ => Err(io::Error::other("unexpected spec")),
        });
        assert_eq!(resolved, "@anthropic-ai/claude-agent-sdk@0.3.356");
    }

    #[test]
    fn resolver_keeps_the_pin_when_npm_reports_failure() {
        let pins = argv(&["pkg@1.0.0"]);
        let resolved = resolve_harness_pins(&pins, |_| Ok(output(1)));
        assert_eq!(resolved, "pkg@1.0.0");
    }

    #[test]
    fn default_pins_are_parsed_from_the_dockerfile_arg() {
        let pins = default_harness_pins();
        assert_eq!(pins.len(), 10);
        assert_eq!(pins[0], "@anthropic-ai/claude-code@2.1.355");
        assert!(pins.iter().all(|pin| pin
            .rsplit_once('@')
            .is_some_and(|(_, v)| parse_version(v).is_some())));
    }

    fn reset_sequence_flags() {
        BUILD_STARTED.store(false, Ordering::SeqCst);
        TEMPLATE_STARTED.store(false, Ordering::SeqCst);
    }

    #[test]
    fn sandbox_image_sequence_runs_image_then_after_then_template() {
        reset_sequence_flags();
        let order = RefCell::new(Vec::new());
        run_sandbox_image_sequence(
            || order.borrow_mut().push("image"),
            || order.borrow_mut().push("after"),
            || order.borrow_mut().push("template"),
        );
        assert_eq!(*order.borrow(), ["image", "after", "template"]);
        assert!(!BUILD_STARTED.load(Ordering::SeqCst));
        assert!(!TEMPLATE_STARTED.load(Ordering::SeqCst));
    }

    #[test]
    fn sandbox_image_sequence_runs_after_when_template_step_fails_internally() {
        reset_sequence_flags();
        let order = RefCell::new(Vec::new());
        run_sandbox_image_sequence(
            || order.borrow_mut().push("image"),
            || order.borrow_mut().push("after"),
            || {
                order.borrow_mut().push("template");
                let _ = Err::<(), &str>("template failed");
            },
        );
        assert_eq!(*order.borrow(), ["image", "after", "template"]);
    }

    #[test]
    fn sandbox_image_sequence_skips_template_when_another_thread_builds_it() {
        reset_sequence_flags();
        TEMPLATE_STARTED.store(true, Ordering::SeqCst);
        let template_ran = Cell::new(false);
        run_sandbox_image_sequence(|| {}, || {}, || template_ran.set(true));
        assert!(!template_ran.get());
        TEMPLATE_STARTED.store(false, Ordering::SeqCst);
    }
}
