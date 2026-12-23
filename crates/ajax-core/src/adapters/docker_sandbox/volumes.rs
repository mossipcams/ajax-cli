use std::collections::{BTreeSet, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::{Mutex, PoisonError};

use super::{pair, strings, succeeded, AJAX_SANDBOX_OFF};

const TARGET_PREFIX: &str = "ajax-target-";
const NODE_MODULES_PREFIX: &str = "ajax-node-modules-";

pub fn task_volumes(key: &str) -> [String; 2] {
    [
        format!("{TARGET_PREFIX}{key}"),
        format!("{NODE_MODULES_PREFIX}{key}"),
    ]
}

pub fn volume_rm_argv(volumes: &[String]) -> Vec<String> {
    let mut argv = strings(&["volume", "rm", "-f"]);
    argv.extend(volumes.iter().cloned());
    argv
}

pub fn volume_init_argv(image: &str, volume: &str, uid: u32, gid: u32) -> Vec<String> {
    let mut argv = strings(&["run", "--rm", "--user", "0"]);
    argv.extend(pair("-v", format!("{volume}:/v")));
    argv.push(image.to_string());
    argv.push("chown".to_string());
    argv.push(format!("{uid}:{gid}"));
    argv.push("/v".to_string());
    argv
}

pub fn volume_create_argv(server_id: &str, volume: &str) -> Vec<String> {
    let mut argv = strings(&["volume", "create"]);
    argv.extend(pair("--label", format!("ajax.server={server_id}")));
    argv.push(volume.to_string());
    argv
}

const TARGET_CLONE_SCRIPT: &str = r#"set -e; if [ -d /src/debug ]; then cd /src/debug; fd=3; for lock in .cargo*lock; do [ -f "$lock" ] || continue; eval "exec $fd<\"$lock\""; flock -s -w 10 $fd; fd=$((fd+1)); done; cp -a --reflink=always /src/debug /v/; rm -rf /v/debug/incremental; fi; chown "$1" /v"#;
const NODE_MODULES_CLONE_SCRIPT: &str =
    r#"set -e; cp -a --reflink=always /src/. /v/; chown "$1" /v"#;

pub fn volume_clone_argv(
    image: &str,
    source: &str,
    volume: &str,
    uid: u32,
    gid: u32,
) -> Vec<String> {
    let script = if volume.starts_with(TARGET_PREFIX) {
        TARGET_CLONE_SCRIPT
    } else {
        NODE_MODULES_CLONE_SCRIPT
    };
    let mut argv = strings(&["run", "--rm", "--user", "0"]);
    argv.extend(pair("-v", format!("{volume}:/v")));
    argv.extend(pair("-v", format!("{source}:/src:ro")));
    argv.extend(strings(&[
        "--entrypoint",
        "timeout",
        image,
        "60",
        "sh",
        "-c",
    ]));
    argv.push(script.to_string());
    argv.push("sh".to_string());
    argv.push(format!("{uid}:{gid}"));
    argv
}

pub fn clone_task_volumes(
    docker: &Path,
    image: &str,
    key: &str,
    source_key: &str,
    server_id: &str,
    owner: (u32, u32),
    run: impl Fn(&Path, &[&str]) -> io::Result<Output>,
) {
    for (volume, source) in task_volumes(key).into_iter().zip(task_volumes(source_key)) {
        if succeeded(run(docker, &["volume", "inspect", volume.as_str()])) {
            continue;
        }
        if !succeeded(run(docker, &["volume", "inspect", source.as_str()])) {
            continue;
        }
        let create = volume_create_argv(server_id, &volume);
        let create_args: Vec<&str> = create.iter().map(String::as_str).collect();
        if !succeeded(run(docker, &create_args)) {
            continue;
        }
        let clone = volume_clone_argv(image, &source, &volume, owner.0, owner.1);
        let clone_args: Vec<&str> = clone.iter().map(String::as_str).collect();
        if !succeeded(run(docker, &clone_args)) {
            let _ = run(docker, &["volume", "rm", "-f", volume.as_str()]);
        }
    }
}

pub fn clone_parent_volumes(
    docker: &Path,
    image: &str,
    cwd: &Path,
    server_id: &str,
    owner: (u32, u32),
    run: impl Fn(&Path, &[&str]) -> io::Result<Output>,
) {
    let Some(parent) = crate::commands::child_worktree::parent_worktree(cwd) else {
        return;
    };
    clone_task_volumes(
        docker,
        image,
        &crate::adapters::docker_sandbox::task_key(cwd),
        &crate::adapters::docker_sandbox::task_key(&parent),
        server_id,
        owner,
        run,
    );
}

pub fn volume_ls_argv(server_id: &str) -> Vec<String> {
    let mut argv = strings(&["volume", "ls", "-q"]);
    argv.extend(pair("--filter", format!("label=ajax.server={server_id}")));
    argv
}

pub fn sweep_volume_rm_argv(volumes: &[String]) -> Vec<String> {
    let mut argv = strings(&["volume", "rm"]);
    argv.extend(volumes.iter().cloned());
    argv
}

fn volume_key(volume: &str) -> Option<&str> {
    volume
        .strip_prefix(TARGET_PREFIX)
        .or_else(|| volume.strip_prefix(NODE_MODULES_PREFIX))
}

pub fn sweep_volumes_to_remove(listing: &str, live_keys: &HashSet<String>) -> Vec<String> {
    let mut orphaned = BTreeSet::new();
    for name in listing
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        if volume_key(name).is_some_and(|key| !live_keys.contains(key)) {
            orphaned.insert(name.to_string());
        }
    }
    orphaned.into_iter().collect()
}

pub fn sweep_orphan_task_volumes(docker: &Path, server_id: &str, live_keys: &HashSet<String>) {
    if cfg!(test) {
        return;
    }
    let Some(listing) = super::run_quietly(docker, &volume_ls_argv(server_id)) else {
        return;
    };
    for volume in sweep_volumes_to_remove(&listing, live_keys) {
        if let Some(key) = volume_key(&volume) {
            forget_ensured_task_volumes(key);
        }
        let _ = super::run_quietly(docker, &sweep_volume_rm_argv(std::slice::from_ref(&volume)));
    }
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct VolumeEnsuredKey {
    docker: PathBuf,
    server: String,
    task_key: String,
}

static TASK_VOLUMES_ENSURED: Mutex<BTreeSet<VolumeEnsuredKey>> = Mutex::new(BTreeSet::new());

pub fn forget_ensured_task_volumes(task_key: &str) {
    let mut ensured = TASK_VOLUMES_ENSURED
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ensured.retain(|key| key.task_key != task_key);
}

pub fn ensure_task_volumes(
    docker: &Path,
    image: &str,
    key: &str,
    server_id: &str,
    uid: u32,
    gid: u32,
    run: impl Fn(&Path, &[&str]) -> io::Result<Output>,
) -> Result<(), String> {
    for volume in task_volumes(key) {
        if succeeded(run(docker, &["volume", "inspect", volume.as_str()])) {
            continue;
        }
        let create = volume_create_argv(server_id, &volume);
        let create_args: Vec<&str> = create.iter().map(String::as_str).collect();
        if !succeeded(run(docker, &create_args)) {
            return Err(volume_error("create", &volume));
        }
        let init = volume_init_argv(image, &volume, uid, gid);
        let init_args: Vec<&str> = init.iter().map(String::as_str).collect();
        if !succeeded(run(docker, &init_args)) {
            let _ = run(docker, &["volume", "rm", "-f", volume.as_str()]);
            return Err(volume_error("chown", &volume));
        }
    }
    Ok(())
}

pub fn ensure_task_volumes_once(
    docker: &Path,
    image: &str,
    key: &str,
    server_id: &str,
    uid: u32,
    gid: u32,
    run: impl Fn(&Path, &[&str]) -> io::Result<Output>,
) -> Result<(), String> {
    let memo_key = VolumeEnsuredKey {
        docker: docker.to_path_buf(),
        server: server_id.to_string(),
        task_key: key.to_string(),
    };
    let ensured = || {
        TASK_VOLUMES_ENSURED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    };
    if ensured().contains(&memo_key) {
        return Ok(());
    }
    ensure_task_volumes(docker, image, key, server_id, uid, gid, run)?;
    ensured().insert(memo_key);
    Ok(())
}

fn volume_error(step: &str, volume: &str) -> String {
    format!("agent sandbox could not {step} volume {volume}; {AJAX_SANDBOX_OFF}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;

    const UID: u32 = 501;
    const GID: u32 = 20;
    const KEY: &str = "ajax-docker-sandboxes-1576734c";
    const IMAGE: &str = "ajax-agent:test";
    const SERVER_ID: &str = "0123456789abcdef";

    fn output(code: i32) -> Output {
        Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: Vec::new(),
            stderr: Vec::new(),
        }
    }

    type VolumeCalls = RefCell<Vec<Vec<String>>>;

    fn volume_recorder<'a>(
        calls: &'a VolumeCalls,
        respond: impl Fn(&[&str]) -> Output + 'a,
    ) -> impl Fn(&Path, &[&str]) -> io::Result<Output> + 'a {
        move |_, args| {
            calls
                .borrow_mut()
                .push(args.iter().map(|arg| arg.to_string()).collect());
            Ok(respond(args))
        }
    }

    fn ensure(run: impl Fn(&Path, &[&str]) -> io::Result<Output>) -> Result<(), String> {
        ensure_task_volumes(
            Path::new("/opt/docker"),
            IMAGE,
            KEY,
            SERVER_ID,
            UID,
            GID,
            run,
        )
    }

    fn target() -> String {
        format!("ajax-target-{KEY}")
    }

    fn node_modules() -> String {
        format!("ajax-node-modules-{KEY}")
    }

    #[test]
    fn volume_init_argv_is_exact() {
        assert_eq!(
            volume_init_argv(IMAGE, "ajax-target-x", 501, 20),
            strings(&[
                "run",
                "--rm",
                "--user",
                "0",
                "-v",
                "ajax-target-x:/v",
                IMAGE,
                "chown",
                "501:20",
                "/v",
            ])
        );
    }

    #[test]
    fn existing_task_volumes_are_left_alone() {
        let calls = VolumeCalls::default();

        ensure(volume_recorder(&calls, |_| output(0))).expect("existing volumes");

        assert_eq!(
            calls.into_inner(),
            vec![
                strings(&["volume", "inspect", &target()]),
                strings(&["volume", "inspect", &node_modules()]),
            ]
        );
    }

    #[test]
    fn missing_task_volumes_are_created_then_chowned_in_order() {
        let calls = VolumeCalls::default();

        ensure(volume_recorder(&calls, |args| {
            output(if args[0] == "volume" && args[1] == "inspect" {
                1
            } else {
                0
            })
        }))
        .expect("missing volumes are created");

        let mut expected = Vec::new();
        for volume in [target(), node_modules()] {
            expected.push(strings(&["volume", "inspect", &volume]));
            expected.push(volume_create_argv(SERVER_ID, &volume));
            expected.push(volume_init_argv(IMAGE, &volume, UID, GID));
        }
        assert_eq!(calls.into_inner(), expected);
    }

    #[test]
    fn a_failed_volume_create_refuses_the_launch() {
        let calls = VolumeCalls::default();

        let error = ensure(volume_recorder(&calls, |args| {
            output(if args[0] == "volume" { 1 } else { 0 })
        }))
        .expect_err("failed create refuses");

        assert!(error.contains("AJAX_SANDBOX=off"), "{error}");
        assert!(error.contains("create"), "{error}");
        assert_eq!(calls.into_inner().len(), 2);
    }

    #[test]
    fn a_failed_volume_chown_refuses_the_launch() {
        let calls = VolumeCalls::default();

        let error = ensure(volume_recorder(&calls, |args| {
            output(if args[0] == "run" || args[1] == "inspect" {
                1
            } else {
                0
            })
        }))
        .expect_err("failed chown refuses");

        assert!(error.contains("AJAX_SANDBOX=off"), "{error}");
        assert!(error.contains("chown"), "{error}");
        assert_eq!(calls.into_inner().len(), 4);
    }

    #[test]
    fn a_failed_volume_chown_removes_the_half_initialised_volume() {
        let calls = VolumeCalls::default();

        ensure(volume_recorder(&calls, |args| {
            output(if args[0] == "run" || args[1] == "inspect" {
                1
            } else {
                0
            })
        }))
        .expect_err("failed chown refuses");

        assert_eq!(
            calls.into_inner().last(),
            Some(&strings(&["volume", "rm", "-f", &target()]))
        );
    }

    fn keys(keys: &[&str]) -> HashSet<String> {
        keys.iter().map(|key| (*key).to_string()).collect()
    }

    #[test]
    fn the_volume_create_argv_carries_the_server_label() {
        assert_eq!(
            volume_create_argv(SERVER_ID, "ajax-target-x"),
            strings(&[
                "volume",
                "create",
                "--label",
                "ajax.server=0123456789abcdef",
                "ajax-target-x"
            ])
        );
    }

    #[test]
    fn the_volume_ls_argv_filters_on_the_given_server_id() {
        assert_eq!(
            volume_ls_argv(SERVER_ID),
            strings(&[
                "volume",
                "ls",
                "-q",
                "--filter",
                "label=ajax.server=0123456789abcdef"
            ])
        );
    }

    #[test]
    fn live_task_volumes_are_kept_by_the_sweep_selection() {
        let listing = format!("{}\n{}\n", target(), node_modules());

        assert_eq!(
            sweep_volumes_to_remove(&listing, &keys(&[KEY])),
            Vec::<String>::new()
        );
    }

    #[test]
    fn orphan_task_volumes_are_removed_by_the_sweep_selection() {
        let listing = format!("{}\n{}\n", target(), node_modules());

        assert_eq!(
            sweep_volumes_to_remove(&listing, &keys(&[])),
            vec![node_modules(), target()]
        );
    }

    #[test]
    fn the_sweep_selection_ignores_non_ajax_volume_names() {
        let listing = format!(
            "{}\nother-server-volume\nahome-thing\nhuman-data\n",
            target()
        );

        assert_eq!(
            sweep_volumes_to_remove(&listing, &keys(&[])),
            vec![target()]
        );
    }

    #[test]
    fn the_sweep_rm_argv_is_not_forced() {
        let volumes = vec![
            "ajax-target-x".to_string(),
            "ajax-node-modules-x".to_string(),
        ];

        assert_eq!(
            sweep_volume_rm_argv(&volumes),
            strings(&["volume", "rm", "ajax-target-x", "ajax-node-modules-x"])
        );
    }

    const CHILD_KEY: &str = "child-0badc0de";
    const SOURCE_KEY: &str = "source-0badc0de";

    fn child_volumes() -> [String; 2] {
        task_volumes(CHILD_KEY)
    }

    fn source_volumes() -> [String; 2] {
        task_volumes(SOURCE_KEY)
    }

    fn clone<'a>(calls: &'a VolumeCalls, respond: impl Fn(&[&str]) -> Output + 'a) {
        clone_task_volumes(
            Path::new("/opt/docker"),
            IMAGE,
            CHILD_KEY,
            SOURCE_KEY,
            SERVER_ID,
            (UID, GID),
            volume_recorder(calls, respond),
        );
    }

    fn inspect_fails_for(child: bool, source: bool) -> impl Fn(&[&str]) -> Output {
        move |args| {
            let is_inspect = args.len() == 3 && args[0] == "volume" && args[1] == "inspect";
            let missing = is_inspect
                && ((child && child_volumes().contains(&args[2].to_string()))
                    || (source && source_volumes().contains(&args[2].to_string())));
            output(if missing { 1 } else { 0 })
        }
    }

    fn expected_clone_calls() -> Vec<Vec<String>> {
        let mut expected = Vec::new();
        for (child, source) in child_volumes().into_iter().zip(source_volumes()) {
            expected.push(strings(&["volume", "inspect", &child]));
            expected.push(strings(&["volume", "inspect", &source]));
            expected.push(volume_create_argv(SERVER_ID, &child));
            expected.push(volume_clone_argv(IMAGE, &source, &child, UID, GID));
        }
        expected
    }

    #[test]
    fn clone_argv_mounts_the_source_read_only() {
        assert_eq!(
            volume_clone_argv(IMAGE, "ajax-target-source", "ajax-target-child", UID, GID),
            strings(&[
                "run",
                "--rm",
                "--user",
                "0",
                "-v",
                "ajax-target-child:/v",
                "-v",
                "ajax-target-source:/src:ro",
                "--entrypoint",
                "timeout",
                IMAGE,
                "60",
                "sh",
                "-c",
                r#"set -e; if [ -d /src/debug ]; then cd /src/debug; fd=3; for lock in .cargo*lock; do [ -f "$lock" ] || continue; eval "exec $fd<\"$lock\""; flock -s -w 10 $fd; fd=$((fd+1)); done; cp -a --reflink=always /src/debug /v/; rm -rf /v/debug/incremental; fi; chown "$1" /v"#,
                "sh",
                "501:20",
            ])
        );
        assert_eq!(
            volume_clone_argv(
                IMAGE,
                "ajax-node-modules-source",
                "ajax-node-modules-child",
                UID,
                GID
            ),
            strings(&[
                "run",
                "--rm",
                "--user",
                "0",
                "-v",
                "ajax-node-modules-child:/v",
                "-v",
                "ajax-node-modules-source:/src:ro",
                "--entrypoint",
                "timeout",
                IMAGE,
                "60",
                "sh",
                "-c",
                r#"set -e; cp -a --reflink=always /src/. /v/; chown "$1" /v"#,
                "sh",
                "501:20",
            ])
        );
    }

    #[test]
    fn a_child_volume_is_cloned_from_its_parent() {
        let calls = VolumeCalls::default();

        clone(&calls, inspect_fails_for(true, false));

        assert_eq!(calls.into_inner(), expected_clone_calls());
    }

    #[test]
    fn an_existing_child_volume_is_not_overwritten() {
        let calls = VolumeCalls::default();

        clone(&calls, |_| output(0));

        assert_eq!(
            calls.into_inner(),
            child_volumes()
                .into_iter()
                .map(|volume| strings(&["volume", "inspect", &volume]))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_missing_parent_volume_is_skipped() {
        let calls = VolumeCalls::default();

        clone(&calls, inspect_fails_for(true, true));

        let mut expected = Vec::new();
        for (child, source) in child_volumes().into_iter().zip(source_volumes()) {
            expected.push(strings(&["volume", "inspect", &child]));
            expected.push(strings(&["volume", "inspect", &source]));
        }
        assert_eq!(calls.into_inner(), expected);
    }

    #[test]
    fn a_failed_clone_removes_only_the_child_volume() {
        let calls = VolumeCalls::default();

        clone(&calls, |args| {
            if args[0] == "run" {
                output(1)
            } else {
                inspect_fails_for(true, false)(args)
            }
        });

        let mut expected = Vec::new();
        for (child, source) in child_volumes().into_iter().zip(source_volumes()) {
            expected.push(strings(&["volume", "inspect", &child]));
            expected.push(strings(&["volume", "inspect", &source]));
            expected.push(volume_create_argv(SERVER_ID, &child));
            expected.push(volume_clone_argv(IMAGE, &source, &child, UID, GID));
            expected.push(strings(&["volume", "rm", "-f", &child]));
        }
        assert_eq!(calls.into_inner(), expected);
    }

    #[test]
    fn only_delegate_children_clone_parent_volumes() {
        let calls = VolumeCalls::default();

        clone_parent_volumes(
            Path::new("/opt/docker"),
            IMAGE,
            Path::new("/work/task"),
            SERVER_ID,
            (UID, GID),
            volume_recorder(&calls, |_| output(0)),
        );

        assert!(calls.borrow().is_empty());

        let child = Path::new("/work/task__delegate-ab12");
        let child_volumes = task_volumes(&crate::adapters::docker_sandbox::task_key(child));
        let source_volumes = task_volumes(&crate::adapters::docker_sandbox::task_key(Path::new(
            "/work/task",
        )));
        let child_volumes_for_closure = child_volumes.clone();
        clone_parent_volumes(
            Path::new("/opt/docker"),
            IMAGE,
            child,
            SERVER_ID,
            (UID, GID),
            volume_recorder(&calls, move |args| {
                let missing = args.len() == 3
                    && args[0] == "volume"
                    && args[1] == "inspect"
                    && child_volumes_for_closure.contains(&args[2].to_string());
                output(if missing { 1 } else { 0 })
            }),
        );

        let mut expected = Vec::new();
        for (child_volume, source_volume) in child_volumes.into_iter().zip(source_volumes) {
            expected.push(strings(&["volume", "inspect", &child_volume]));
            expected.push(strings(&["volume", "inspect", &source_volume]));
            expected.push(volume_create_argv(SERVER_ID, &child_volume));
            expected.push(volume_clone_argv(
                IMAGE,
                &source_volume,
                &child_volume,
                UID,
                GID,
            ));
        }
        assert_eq!(calls.into_inner(), expected);
    }

    thread_local! {
        static LAUNCH_CALLS: RefCell<Vec<Vec<String>>> = const { RefCell::new(Vec::new()) };
    }

    const CLONE_CWD: &str = "/work/clone-ensure__delegate-c0de";

    fn child_launch_docker_run(_: &Path, args: &[&str]) -> io::Result<Output> {
        LAUNCH_CALLS.with(|calls| {
            calls
                .borrow_mut()
                .push(args.iter().map(|arg| (*arg).to_string()).collect());
        });
        let child_volumes = task_volumes(&crate::adapters::docker_sandbox::task_key(Path::new(
            CLONE_CWD,
        )));
        let missing = args.len() == 3
            && args[0] == "volume"
            && args[1] == "inspect"
            && child_volumes.contains(&args[2].to_string());
        Ok(output(if missing { 1 } else { 0 }))
    }

    #[test]
    fn child_launch_clones_before_it_ensures() {
        use crate::adapters::docker_sandbox::forget_ensured_task_volumes;
        use crate::adapters::sandbox::{docker_command, DockerHost};

        let cwd = Path::new(CLONE_CWD);
        forget_ensured_task_volumes(&crate::adapters::docker_sandbox::task_key(cwd));
        LAUNCH_CALLS.with(|calls| calls.borrow_mut().clear());
        let host = DockerHost {
            resolve: || Ok(PathBuf::from("/opt/docker")),
            run: child_launch_docker_run,
            home: Some(PathBuf::from("/ajax-clone-home")),
            store: None,
            uid: UID,
            gid: GID,
            pass_gh_token: false,
            boot_id: "boot-clone".to_string(),
            server: "server-clone".to_string(),
        };

        docker_command(&host, "claude", &[], cwd, &[], &[], false, false)
            .expect("child launch wraps");

        let calls = LAUNCH_CALLS.with(|calls| calls.borrow().clone());
        let child_target = task_volumes(&crate::adapters::docker_sandbox::task_key(cwd))[0].clone();
        let clone_at = calls
            .iter()
            .position(|call| {
                call.windows(2)
                    .any(|pair| pair[0] == "--entrypoint" && pair[1] == "timeout")
            })
            .expect("clone call");
        let last_inspect = calls
            .iter()
            .rposition(|call| *call == strings(&["volume", "inspect", &child_target]))
            .expect("ensure inspect");
        assert!(clone_at < last_inspect, "{calls:?}");
    }
}
