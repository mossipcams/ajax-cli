use std::path::Path;

const INNER_SCRIPT: &str = r#"set -eu
uid=$1
gid=$2
home=$3
path=$4
user=$5
cwd=$6
main=$7
task=$8
shift 8
for d in "$cwd" "$main" "$task"; do
  if ! mount --bind "$d" "$d"; then
    echo "read-only sandbox: bind mount failed: $d" >&2
    exit 1
  fi
  if ! mount -o remount,ro,bind "$d"; then
    echo "read-only sandbox: remount read-only failed: $d" >&2
    exit 1
  fi
done
cd "$cwd"
for d in "$cwd" "$main" "$task"; do
  if touch "$d/.ajax-ro-probe" 2>/dev/null; then
    rm -f "$d/.ajax-ro-probe"
    echo "read-only sandbox: directory is writable: $d" >&2
    exit 1
  fi
done
exec setpriv --reuid "$uid" --regid "$gid" --clear-groups --no-new-privs env -- "HOME=$home" "PATH=$path" "USER=$user" "$@"
"#;

const OUTER_SCRIPT: &str = r#"set -eu
inner=$1
shift
exec sudo -n unshare --mount --pid --fork --kill-child --mount-proc --propagation private sh -c "$inner" sh "$(id -u)" "$(id -g)" "$HOME" "$PATH" "$(id -un)" "$@"
"#;

pub(crate) fn wrap_program_args(
    program: &str,
    args: &[String],
    cwd: &Path,
    main_checkout: &Path,
    task_folder: &Path,
    env: &[(String, String)],
) -> (String, Vec<String>) {
    let mut sh_args = vec![
        "-c".to_string(),
        OUTER_SCRIPT.to_string(),
        "sh".to_string(),
        INNER_SCRIPT.to_string(),
        cwd.display().to_string(),
        main_checkout.display().to_string(),
        task_folder.display().to_string(),
    ];
    for (key, value) in env {
        sh_args.push(format!("{key}={value}"));
    }
    sh_args.push(program.to_string());
    sh_args.extend(args.iter().cloned());
    ("sh".to_string(), sh_args)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::process::Command;

    const SETPRIV: &str = "#!/bin/sh\nwhile [ $# -gt 0 ] && [ \"$1\" != env ]; do shift; done\nshift\n[ \"$1\" = -- ] && shift\nwhile case $1 in *=*) true;; *) false;; esac; do export \"$1\"; shift; done\nexec \"$@\"\n";

    fn fixture(name: &str, mount: &str, ro: bool) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/sbx-read-only-tests")
            .join(name);
        let _ = fs::remove_dir_all(&root);
        let bin = root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        for (n, b) in [("mount", mount), ("setpriv", SETPRIV)] {
            let p = bin.join(n);
            fs::write(&p, b).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let cwd = root.join("wt");
        let main = root.join("main");
        let task = root.join("task");
        fs::create_dir_all(&cwd).unwrap();
        fs::create_dir_all(&main).unwrap();
        fs::create_dir_all(&task).unwrap();
        if ro {
            for d in [&cwd, &main, &task] {
                fs::set_permissions(d, fs::Permissions::from_mode(0o555)).unwrap();
            }
        }
        (bin, cwd, main, task)
    }

    fn run_inner(
        bin: &Path,
        cwd: &Path,
        main: &Path,
        task: &Path,
        env: &[(&str, &str)],
        program: &str,
        args: &[&str],
    ) -> std::process::Output {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(INNER_SCRIPT).arg("sh");
        for a in ["1000", "1000", "/home/agent", "/bin:/usr/bin", "agent"] {
            cmd.arg(a);
        }
        cmd.arg(cwd).arg(main).arg(task);
        for (k, v) in env {
            cmd.arg(format!("{k}={v}"));
        }
        cmd.arg(program).args(args);
        cmd.env(
            "PATH",
            OsStr::new(&format!("{}:/usr/bin:/bin", bin.display())),
        );
        cmd.output().unwrap()
    }

    fn not_root() -> bool {
        Command::new("id").arg("-u").output().unwrap().stdout != b"0\n"
    }

    #[test]
    fn scripts_isolate_groups_and_processes_and_cover_task_folder() {
        assert!(INNER_SCRIPT.contains("--clear-groups"));
        assert!(!INNER_SCRIPT.contains("--init-groups"));
        assert!(INNER_SCRIPT.contains("task=$8"));
        assert!(INNER_SCRIPT.contains("shift 8"));
        assert_eq!(
            INNER_SCRIPT.matches("\"$cwd\" \"$main\" \"$task\"").count(),
            2
        );
        assert!(OUTER_SCRIPT.contains(
            "unshare --mount --pid --fork --kill-child --mount-proc --propagation private"
        ));
    }

    #[test]
    fn inner_script_refuses_writable_task_folder() {
        if !not_root() {
            return;
        }
        let (bin, cwd, main, task) = fixture("writable-task", "#!/bin/sh\nexit 0\n", true);
        fs::set_permissions(&task, fs::Permissions::from_mode(0o755)).unwrap();
        let out = run_inner(&bin, &cwd, &main, &task, &[], "/bin/true", &[]);
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("directory is writable"));
    }

    #[test]
    fn inner_script_accepts_task_folder_equal_to_cwd() {
        if !not_root() {
            return;
        }
        let (bin, cwd, main, _task) = fixture("task-equals-cwd", "#!/bin/sh\nexit 0\n", true);
        assert!(run_inner(&bin, &cwd, &main, &cwd, &[], "/bin/true", &[])
            .status
            .success());
    }

    #[test]
    fn outer_script_does_not_refer_to_user() {
        assert!(!OUTER_SCRIPT.contains("$USER"));
        assert!(OUTER_SCRIPT.contains("$(id -un)"));
    }

    #[test]
    fn inner_script_mount_failure_does_not_run_program() {
        let (bin, cwd, main, task) = fixture(
            "mount-fail",
            "#!/bin/sh\ncase \"$*\" in *remount*) echo fail >&2; exit 1;; esac\nexit 0\n",
            true,
        );
        let mark = bin.parent().unwrap().join("probe-ran");
        let probe = bin.join("probe");
        fs::write(&probe, format!("#!/bin/sh\ntouch '{}'\n", mark.display())).unwrap();
        fs::set_permissions(&probe, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!run_inner(&bin, &cwd, &main, &task, &[], "probe", &[])
            .status
            .success());
        assert!(!mark.exists());
    }

    #[test]
    fn inner_script_refuses_writable_directory() {
        if !not_root() {
            return;
        }
        let (bin, cwd, main, task) = fixture("writable-refused", "#!/bin/sh\nexit 0\n", false);
        let out = run_inner(&bin, &cwd, &main, &task, &[], "/bin/true", &[]);
        assert!(String::from_utf8_lossy(&out.stderr).contains("directory is writable"));
    }

    #[test]
    fn inner_script_runs_program_with_env_cwd_and_args() {
        if !not_root() {
            return;
        }
        let (bin, cwd, main, task) = fixture("mount-ok", "#!/bin/sh\nexit 0\n", true);
        let root = bin.parent().unwrap();
        let out_path = root.join("out.txt");
        let trap = root.join("trap-ran");
        let probe = bin.join("probe");
        let touch = format!("$(touch '{}')", trap.display());
        fs::write(
            &probe,
            format!(
                "#!/bin/sh\nprintf '%s\\036' \"$PWD\" \"$KEEP\" \"$AJAX_SBX_RUN\" \"$EMPTY\" \"$SPACES\" \"$SQUOTE\" \"$DQUOTE\" \"$SUBSH\" \"$NEWLINE\" \"$#\" > '{}'\nwhile [ $# -gt 0 ]; do printf '%s\\036' \"$1\"; shift; done >> '{}'\n",
                out_path.display(),
                out_path.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&probe, fs::Permissions::from_mode(0o755)).unwrap();
        let env = [
            ("KEEP", "yes"),
            ("AJAX_SBX_RUN", "run-test"),
            ("EMPTY", ""),
            ("SPACES", "a b c"),
            ("SQUOTE", "it's"),
            ("DQUOTE", "say \"hi\""),
            ("SUBSH", touch.as_str()),
            ("NEWLINE", "line1\nline2"),
        ];
        let pargs = [
            "one two",
            "three",
            "arg with spaces",
            "single'quote",
            "double\"quote",
            touch.as_str(),
            "line\nbreak",
            "",
        ];
        assert!(run_inner(
            &bin,
            &cwd,
            &main,
            &task,
            &env,
            probe.to_str().unwrap(),
            &pargs
        )
        .status
        .success());
        assert!(!trap.exists());
        let mut parts: Vec<String> = fs::read(&out_path)
            .unwrap()
            .split(|b| *b == 30)
            .map(|s| String::from_utf8(s.to_vec()).unwrap())
            .collect();
        if parts.last().is_some_and(String::is_empty) {
            parts.pop();
        }
        assert_eq!(parts[0], cwd.canonicalize().unwrap().display().to_string());
        let want = [
            "yes",
            "run-test",
            "",
            "a b c",
            "it's",
            "say \"hi\"",
            touch.as_str(),
            "line1\nline2",
            "8",
            "one two",
            "three",
            "arg with spaces",
            "single'quote",
            "double\"quote",
            touch.as_str(),
            "line\nbreak",
            "",
        ];
        assert_eq!(&parts[1..], want);
    }
}
