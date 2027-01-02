use std::io;
use std::path::Path;
use std::process::Output;

use super::launch::{failure_detail, sandbox_exists};
use super::task::{self, SbxTask};
use super::{exec_argv, removal_blockers, rm_argv, RemovalState, SandboxExec};

const INSPECT_SCRIPT: &str = r#"set -eu
git for-each-ref --format='commit	%(refname:short)	%(objectname)' refs/heads
if git show-ref --verify --quiet refs/stash; then
  stash_out=$(git log -g --format='commit%x09%gd%x09%H' refs/stash)
  if [ -z "$stash_out" ]; then
    echo "stash list is empty although refs/stash exists" >&2
    exit 1
  fi
  printf '%s\n' "$stash_out"
fi
wt_path=
wt_head=
wt_exists=0
flush_worktree() {
  if [ -n "$wt_path" ] && [ "$wt_exists" -eq 1 ]; then
    status_out=$(git -C "$wt_path" status --porcelain --untracked-files=all)
    if [ -n "$status_out" ]; then
      while IFS= read -r line || [ -n "$line" ]; do
        [ -z "$line" ] && continue
        entry=${line#???}
        printf 'dirty	%s/%s\n' "$wt_path" "$entry"
      done <<EOF
$status_out
EOF
    fi
  fi
}
wt_list=$(git worktree list --porcelain)
while IFS= read -r line || [ -n "$line" ]; do
  case "$line" in
    worktree\ *)
      flush_worktree
      wt_path=${line#worktree }
      if [ -d "$wt_path" ]; then wt_exists=1; printf 'worktree	%s\n' "$wt_path"; else wt_exists=0; fi
      wt_head=
      ;;
    detached)
      if [ "$wt_exists" -eq 1 ] && [ -n "$wt_head" ]; then
        printf 'commit	detached HEAD in %s	%s\n' "$wt_path" "$wt_head"
      fi
      ;;
    HEAD\ *) wt_head=${line#HEAD } ;;
    branch\ *) wt_head= ;;
  esac
done <<EOF
$wt_list
EOF
flush_worktree
printf 'end\n'
"#;

type InspectCommits = Vec<(String, String)>;

fn parse_inspect_output(text: &str) -> Result<(Vec<String>, InspectCommits), String> {
    let mut dirty_paths = Vec::new();
    let mut commits = Vec::new();
    let mut saw_end = false;
    for line in text.lines().filter(|line| !line.is_empty()) {
        if line == "end" {
            saw_end = true;
            continue;
        }
        if saw_end {
            return Err(format!("unexpected inspect record after end: {line}"));
        }
        let Some((kind, rest)) = line.split_once('\t') else {
            return Err(format!("unknown inspect record: {line}"));
        };
        match kind {
            "worktree" => {}
            "dirty" => dirty_paths.push(rest.to_string()),
            "commit" => {
                let Some((name, sha)) = rest.rsplit_once('\t') else {
                    return Err(format!("unknown inspect record: {line}"));
                };
                commits.push((name.to_string(), sha.to_string()));
            }
            _ => return Err(format!("unknown inspect record: {line}")),
        }
    }
    if !saw_end {
        return Err("inspect script did not finish with end".to_string());
    }
    Ok((dirty_paths, commits))
}

fn commit_on_host(
    main_checkout: &Path,
    sha: &str,
    run: &impl Fn(&Path, &[&str]) -> io::Result<Output>,
) -> bool {
    let Some(main) = main_checkout.to_str() else {
        return false;
    };
    let output = match run(
        Path::new("git"),
        &["-C", main, "for-each-ref", "--count=1", "--contains", sha],
    ) {
        Ok(output) => output,
        Err(_) => return false,
    };
    output.status.success() && !output.stdout.is_empty()
}

fn is_branch_commit_name(name: &str) -> bool {
    !name.starts_with("stash@{") && !name.starts_with("detached HEAD in ")
}

pub fn removal_state(
    sbx: &Path,
    task: &SbxTask,
    run: &impl Fn(&Path, &[&str]) -> io::Result<Output>,
) -> Result<RemovalState, String> {
    let inspect_args = vec!["-c".to_string(), INSPECT_SCRIPT.to_string()];
    let argv = exec_argv(&SandboxExec {
        name: &task.sandbox,
        tty: false,
        workdir: None,
        env: &[],
        env_file: None,
        program: "sh",
        args: &inspect_args,
    });
    let argv_refs: Vec<&str> = argv.iter().map(String::as_str).collect();
    let output = match run(sbx, &argv_refs) {
        Ok(output) if output.status.success() => output,
        result => {
            let detail =
                failure_detail(result).unwrap_or_else(|| "inspect script failed".to_string());
            return Err(format!("sandbox inspect failed: {detail}"));
        }
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let (dirty_paths, commits) = parse_inspect_output(&text)?;
    let mut missing_branches: Vec<(String, String)> = Vec::new();
    for (name, sha) in &commits {
        if !commit_on_host(&task.main_checkout, sha, run) && is_branch_commit_name(name) {
            missing_branches.push((name.clone(), sha.clone()));
        }
    }
    if !missing_branches.is_empty() {
        if let Some(main) = task.main_checkout.to_str() {
            let remote = format!("sandbox-{}", task.sandbox);
            let refspec = format!("+refs/heads/*:refs/remotes/{remote}/*");
            let _ = run(
                Path::new("git"),
                &[
                    "-C",
                    main,
                    "fetch",
                    "--no-tags",
                    "--no-recurse-submodules",
                    &remote,
                    &refspec,
                ],
            );
        }
        missing_branches.retain(|(_, sha)| !commit_on_host(&task.main_checkout, sha, run));
    }
    let mut unfetched_branches = missing_branches
        .into_iter()
        .map(|(name, _)| name)
        .collect::<Vec<_>>();
    for (name, sha) in &commits {
        if !is_branch_commit_name(name) && !commit_on_host(&task.main_checkout, sha, run) {
            unfetched_branches.push(name.clone());
        }
    }
    unfetched_branches.sort();
    unfetched_branches.dedup();
    Ok(RemovalState {
        dirty_paths,
        unfetched_branches,
    })
}

pub fn remove_sandbox(
    sbx: &Path,
    home: &Path,
    worktree: &Path,
    task: &SbxTask,
    run: &impl Fn(&Path, &[&str]) -> io::Result<Output>,
) -> Result<(), Vec<String>> {
    match sandbox_exists(sbx, &task.sandbox, run) {
        Ok(true) => {}
        Ok(false) => {
            if let Err(err) = task::remove(home, worktree) {
                return Err(vec![format!("failed to remove sbx task record: {err}")]);
            }
            return Ok(());
        }
        Err(message) => return Err(vec![message]),
    }

    let state = match removal_state(sbx, task, run) {
        Ok(state) => state,
        Err(detail) => {
            let mut errors = removal_blockers(None);
            errors.push(detail);
            return Err(errors);
        }
    };
    let mut state = state;
    state.dirty_paths = state
        .dirty_paths
        .into_iter()
        .map(|path| {
            let path = Path::new(&path);
            match path.strip_prefix(worktree) {
                Ok(relative) if !relative.as_os_str().is_empty() => relative.display().to_string(),
                _ => path.display().to_string(),
            }
        })
        .collect();
    let blockers = removal_blockers(Some(&state));
    if !blockers.is_empty() {
        return Err(blockers);
    }

    let rm = rm_argv(&task.sandbox);
    let rm_refs: Vec<&str> = rm.iter().map(String::as_str).collect();
    if let Some(detail) = failure_detail(run(sbx, &rm_refs)) {
        return Err(vec![format!("sandbox could not be removed: {detail}")]);
    }
    if let Err(err) = task::remove(home, worktree) {
        return Err(vec![format!("failed to remove sbx task record: {err}")]);
    }
    Ok(())
}

#[cfg(test)]
#[rustfmt::skip]
mod tests {
    use super::*;
    use crate::config::SandboxConfig;
    use std::env;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::process::ExitStatusExt;
    use std::path::PathBuf;
    use std::process::{Command, Output};
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Copy)]
    enum CaseOutcome {
        Removed,
        RemovedAfterFetch,
        Blocked(&'static str),
        CheckFailed,
        ListFailed,
        AlreadyGone,
        RmFailed,
    }

    struct Fixture {
        clone: PathBuf,
        task: SbxTask,
        home: PathBuf,
        worktree_path: PathBuf,
        task_worktree: PathBuf,
        subagent_worktree: PathBuf,
        rm_calls: Arc<Mutex<usize>>,
        ls_failure: Arc<Mutex<bool>>,
        rm_failure: Arc<Mutex<bool>>,
        sandbox_gone: Arc<Mutex<bool>>,
        exec_script_override: Arc<Mutex<Option<String>>>,
        git_path_prefix: Arc<Mutex<Option<PathBuf>>>,
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/sbx-removal-tests")
            .join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("../.git"), "gitdir: /nonexistent/test-scratch\n").unwrap();
        dir.canonicalize().unwrap()
    }

    fn clear_git_env(cmd: &mut Command) {
        for (key, _) in env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                cmd.env_remove(key);
            }
        }
    }

    fn git(dir: &Path, args: &[&str]) -> Output {
        let mut cmd = Command::new("git");
        cmd.arg("-c").arg("user.name=Test").arg("-c").arg("user.email=test@example.com");
        cmd.arg("-C").arg(dir).args(args);
        clear_git_env(&mut cmd);
        let output = cmd.output().unwrap();
        assert!(output.status.success(), "git {args:?} @ {}", dir.display());
        output
    }

    fn install_worktree_list_fail_git(root: &Path) -> PathBuf {
        let bindir = root.join("git-wrap-bin");
        fs::create_dir_all(&bindir).unwrap();
        let real_bin = String::from_utf8_lossy(&Command::new("which").arg("git").output().unwrap().stdout).trim().to_string();
        let wrapper = bindir.join("git");
        fs::write(&wrapper, format!("#!/bin/sh\n[ \"$1\" = worktree ] && [ \"$2\" = list ] && exit 1\nexec \"{real_bin}\" \"$@\"\n")).unwrap();
        let mut perms = fs::metadata(&wrapper).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&wrapper, perms).unwrap();
        bindir
    }

    fn corrupt_task_worktree_index(f: &Fixture) {
        fs::write(f.task_worktree.join("orphan-untracked.txt"), "x\n").unwrap();
        let gitdir = String::from_utf8_lossy(&git(&f.task_worktree, &["rev-parse", "--absolute-git-dir"]).stdout).trim().to_string();
        fs::write(Path::new(&gitdir).join("index"), b"CORRUPT").unwrap();
        assert!(!Command::new("git").arg("-C").arg(&f.task_worktree).arg("status").output().unwrap().status.success());
    }

    fn seed_unfetched(f: &mut Fixture, broken: bool, delete_wt: bool) {
        git(&f.task_worktree, &["checkout", "-q", "-b", "ajax/unfetched"]);
        fs::write(f.task_worktree.join("only-sandbox.txt"), "x\n").unwrap();
        git(&f.task_worktree, &["add", "."]);
        git(&f.task_worktree, &["commit", "-q", "-m", "sandbox only"]);
        assert!(!branch_on_main(f, "ajax/unfetched"));
        if broken { git(&f.task.main_checkout, &["remote", "remove", &format!("sandbox-{}", f.task.sandbox)]); }
        if delete_wt { fs::remove_dir_all(&f.task_worktree).unwrap(); }
    }

    fn seed_stashes(f: &mut Fixture, count: u8) {
        fs::write(f.task_worktree.join("stash-me.txt"), "a\n").unwrap();
        git(&f.task_worktree, &["add", "."]);
        git(&f.task_worktree, &["commit", "-q", "-m", "base"]);
        for n in 0..count {
            fs::write(f.task_worktree.join("stash-me.txt"), format!("{n}\n")).unwrap();
            git(&f.task_worktree, &["stash", "-q"]);
        }
    }

    fn build_fixture(name: &str) -> Fixture {
        let root = scratch(name);
        let main_repo = root.join("main");
        let clone = root.join("clone");
        fs::create_dir_all(&main_repo).unwrap();
        git(&main_repo, &["init", "-q"]);
        fs::write(main_repo.join("README.md"), "base\n").unwrap();
        git(&main_repo, &["add", "."]);
        git(&main_repo, &["commit", "-q", "-m", "initial"]);
        git(&main_repo, &["checkout", "-q", "-b", "ajax/task"]);
        git(&main_repo, &["checkout", "-q", "-"]);
        let mut clone_cmd = Command::new("git");
        clone_cmd.arg("clone").arg(&main_repo).arg(&clone);
        clear_git_env(&mut clone_cmd);
        assert!(clone_cmd.status().unwrap().success());
        let sandbox = format!("ajax-removal-{name}");
        git(&main_repo, &["remote", "add", &format!("sandbox-{sandbox}"), clone.to_str().unwrap()]);
        let task_worktree = root.join("task-wt");
        let subagent_worktree = root.join("subagent-wt");
        git(&clone, &["worktree", "add", "-q", task_worktree.to_str().unwrap(), "ajax/task"]);
        git(&clone, &["branch", "ajax/subagent"]);
        git(&clone, &["worktree", "add", "-q", subagent_worktree.to_str().unwrap(), "ajax/subagent"]);
        let task = SbxTask { sandbox, main_checkout: main_repo.clone(), branch: "ajax/task".to_string(), resources: SandboxConfig { cpus: 2, memory: "4g".to_string(), browse_hosts: Vec::new() }, setup: None };
        let home = root.join("home");
        let worktree_path = task_worktree.clone();
        task::save(&home, &worktree_path, &task).unwrap();
        Fixture {
            clone,
            task,
            home,
            worktree_path,
            task_worktree,
            subagent_worktree,
            rm_calls: Arc::new(Mutex::new(0)),
            ls_failure: Arc::new(Mutex::new(false)),
            rm_failure: Arc::new(Mutex::new(false)),
            sandbox_gone: Arc::new(Mutex::new(false)),
            exec_script_override: Arc::new(Mutex::new(None)),
            git_path_prefix: Arc::new(Mutex::new(None)),
        }
    }

    impl Fixture {
        fn runner(&self) -> impl Fn(&Path, &[&str]) -> io::Result<Output> + '_ {
            let clone = self.clone.clone();
            let sandbox = self.task.sandbox.clone();
            let rm_calls = Arc::clone(&self.rm_calls);
            let ls_failure = Arc::clone(&self.ls_failure);
            let rm_failure = Arc::clone(&self.rm_failure);
            let sandbox_gone = Arc::clone(&self.sandbox_gone);
            let exec_script_override = Arc::clone(&self.exec_script_override);
            let git_path_prefix = Arc::clone(&self.git_path_prefix);
            move |program, argv| {
                if program == Path::new("git") {
                    let mut cmd = Command::new("git");
                    cmd.arg("-c").arg("user.name=Test");
                    cmd.arg("-c").arg("user.email=test@example.com");
                    cmd.args(argv.iter().map(|s| (*s).to_string()));
                    clear_git_env(&mut cmd);
                    return cmd.output();
                }
                let argv: Vec<_> = argv.iter().map(|s| (*s).to_string()).collect();
                if program != Path::new("/usr/bin/sbx") {
                    return Err(io::Error::new(io::ErrorKind::NotFound, "unexpected program"));
                }
                let out = |code: i32, stdout: Vec<u8>| Output {
                    status: std::process::ExitStatus::from_raw(code << 8),
                    stdout,
                    stderr: Vec::new(),
                };
                if argv.get(1).map(String::as_str) == Some("ls") {
                    if *ls_failure.lock().unwrap() {
                        return Ok(out(1, Vec::new()));
                    }
                    if *sandbox_gone.lock().unwrap() {
                        return Ok(out(0, b"[]".to_vec()));
                    }
                    return Ok(out(0, format!(r#"[{{"name":"{sandbox}"}}]"#).into_bytes()));
                }
                if argv.get(1).map(String::as_str) == Some("rm") {
                    *rm_calls.lock().unwrap() += 1;
                    if *rm_failure.lock().unwrap() {
                        return Ok(out(1, Vec::new()));
                    }
                    *sandbox_gone.lock().unwrap() = true;
                    return Ok(out(0, Vec::new()));
                }
                if argv.get(1).map(String::as_str) == Some("exec") {
                    let script = exec_script_override.lock().unwrap().clone().or_else(|| {
                        argv.iter().position(|p| p == "-c").and_then(|i| argv.get(i + 1)).cloned()
                    }).unwrap_or_default();
                    let mut cmd = Command::new("sh");
                    cmd.arg("-c").arg(script).current_dir(&clone);
                    clear_git_env(&mut cmd);
                    if let Some(prefix) = git_path_prefix.lock().unwrap().as_ref() {
                        let path = env::var("PATH").unwrap_or_default();
                        cmd.env("PATH", format!("{}:{path}", prefix.display()));
                    }
                    return cmd.output();
                }
                Err(io::Error::new(io::ErrorKind::InvalidInput, "unexpected sbx argv"))
            }
        }
    }

    fn branch_on_main(f: &Fixture, branch: &str) -> bool {
        let sha = String::from_utf8_lossy(&git(&f.clone, &["rev-parse", branch]).stdout)
            .trim()
            .to_string();
        commit_on_host(&f.task.main_checkout, &sha, &f.runner())
    }

    fn prep(name: &str, f: &mut Fixture) {
        match name {
            "ignored" => {
                fs::write(f.task_worktree.join(".gitignore"), "ignored-local\n").unwrap();
                git(&f.task_worktree, &["add", ".gitignore"]);
                git(&f.task_worktree, &["commit", "-q", "-m", "ignore"]);
                fs::write(f.task_worktree.join("ignored-local"), "x\n").unwrap();
            }
            "fetch-unfetched" => seed_unfetched(f, false, false),
            "broken-fetch" => seed_unfetched(f, true, false),
            "deleted-worktree-unfetched" => seed_unfetched(f, false, true),
            "modified" => {
                fs::write(f.task_worktree.join("README.md"), "changed\n").unwrap();
            }
            "staged" => {
                fs::write(f.task_worktree.join("staged.txt"), "x\n").unwrap();
                git(&f.task_worktree, &["add", "."]);
            }
            "untracked" => fs::write(f.task_worktree.join("new.txt"), "x\n").unwrap(),
            "spaces" => fs::write(f.task_worktree.join("file name.txt"), "x\n").unwrap(),
            "deleted-tracked" => {
                fs::remove_file(f.task_worktree.join("README.md")).unwrap();
            }
            "renamed" => { git(&f.task_worktree, &["mv", "README.md", "renamed-readme.md"]); }
            "subagent-dirty" => fs::write(f.subagent_worktree.join("sub.txt"), "x\n").unwrap(),
            "stash" => seed_stashes(f, 1),
            "stash-empty-reflog" => {
                seed_stashes(f, 1);
                let common = String::from_utf8_lossy(
                    &git(&f.task_worktree, &["rev-parse", "--git-common-dir"]).stdout,
                )
                .trim()
                .to_string();
                let common_dir = Path::new(&common);
                let common_dir = if common_dir.is_absolute() {
                    common_dir.to_path_buf()
                } else {
                    f.task_worktree.join(common_dir)
                };
                fs::remove_file(common_dir.join("logs/refs/stash")).unwrap();
            }
            "two-stashes" => seed_stashes(f, 2),
            "detached" => {
                fs::write(f.task_worktree.join("on-branch.txt"), "x\n").unwrap();
                git(&f.task_worktree, &["add", "."]);
                git(&f.task_worktree, &["commit", "-q", "-m", "on branch"]);
                git(&f.task_worktree, &["checkout", "-q", "HEAD~1"]);
                fs::write(f.task_worktree.join("detached.txt"), "y\n").unwrap();
                git(&f.task_worktree, &["add", "."]);
                git(&f.task_worktree, &["commit", "-q", "-m", "detached only"]);
            }
            "damaged-index" | "damaged-index-standalone" => corrupt_task_worktree_index(f),
            "worktree-list-failure" => {
                let root = f.clone.parent().unwrap();
                *f.git_path_prefix.lock().unwrap() = Some(install_worktree_list_fail_git(root));
            }
            "missing-end" => *f.exec_script_override.lock().unwrap() = Some("printf 'worktree\t.\n'".into()),
            "after-end" => *f.exec_script_override.lock().unwrap() = Some("printf 'end\nworktree\t.\n'".into()),
            "unknown-record" => *f.exec_script_override.lock().unwrap() = Some("printf 'mystery\tfoo\nend\n'".into()),
            "failing-script" => *f.exec_script_override.lock().unwrap() = Some("exit 1".into()),
            "ls-failure" => *f.ls_failure.lock().unwrap() = true,
            "missing-sandbox" => *f.sandbox_gone.lock().unwrap() = true,
            "rm-failure" => *f.rm_failure.lock().unwrap() = true,
            _ => {}
        }
    }

    fn run_remove(f: &Fixture) -> Result<(), Vec<String>> {
        remove_sandbox(Path::new("/usr/bin/sbx"), &f.home, &f.worktree_path, &f.task, &f.runner())
    }

    fn check_case(name: &str, f: &Fixture, outcome: CaseOutcome, result: Result<(), Vec<String>>) {
        let rm = *f.rm_calls.lock().unwrap();
        let record = task::load(&f.home, &f.worktree_path).unwrap().is_some();
        match outcome {
            CaseOutcome::Removed => assert!(result.is_ok() && rm == 1 && !record, "{name}"),
            CaseOutcome::RemovedAfterFetch => assert!(result.is_ok() && rm == 1 && branch_on_main(f, "ajax/unfetched") && !record, "{name}"),
            CaseOutcome::Blocked(needle) => { let err = result.unwrap_err(); assert!(rm == 0 && record && err.iter().any(|l| l.contains(needle)), "{name}: {err:?}"); }
            CaseOutcome::CheckFailed => { let err = result.unwrap_err(); assert!(rm == 0 && record && err.iter().any(|l| l.contains("could not be checked")), "{name}: {err:?}"); }
            CaseOutcome::ListFailed => { let err = result.unwrap_err(); assert!(rm == 0 && record && err.len() == 1 && err[0].contains("sbx sandbox list failed"), "{name}: {err:?}"); }
            CaseOutcome::AlreadyGone => assert!(result.is_ok() && rm == 0 && !record, "{name}"),
            CaseOutcome::RmFailed => { let err = result.unwrap_err(); assert!(rm == 1 && record && err.iter().any(|l| l.contains("sandbox could not be removed")), "{name}"); }
        }
    }

    #[test]
    fn dirty_path_inside_task_worktree_is_relative() {
        let mut f = build_fixture("relative-dirty");
        prep("untracked", &mut f);
        let err = run_remove(&f).unwrap_err();
        assert!(err.iter().any(|l| l.contains("1 uncommitted file: new.txt")), "{err:?}");
        assert!(!err.iter().any(|l| l.contains(&f.task_worktree.display().to_string())), "{err:?}");
    }

    #[test]
    fn dirty_path_outside_task_worktree_stays_absolute() {
        let mut f = build_fixture("absolute-dirty");
        prep("subagent-dirty", &mut f);
        let err = run_remove(&f).unwrap_err();
        assert!(err.iter().any(|l| l.contains(&f.subagent_worktree.join("sub.txt").display().to_string())), "{err:?}");
    }

    #[test]
    fn damaged_worktree_index_blocks_removal() {
        let mut f = build_fixture("damaged-index-standalone");
        prep("damaged-index-standalone", &mut f);
        check_case("damaged-index-standalone", &f, CaseOutcome::CheckFailed, run_remove(&f));
    }

    #[test]
    fn removal_cases() {
        const CASES: &[(&str, CaseOutcome)] = &[
            ("clean", CaseOutcome::Removed), ("ignored", CaseOutcome::Removed),
            ("fetch-unfetched", CaseOutcome::RemovedAfterFetch), ("broken-fetch", CaseOutcome::Blocked("ajax/unfetched")),
            ("modified", CaseOutcome::Blocked("README.md")), ("staged", CaseOutcome::Blocked("staged.txt")),
            ("untracked", CaseOutcome::Blocked("new.txt")), ("spaces", CaseOutcome::Blocked("file name.txt")),
            ("deleted-tracked", CaseOutcome::Blocked("README.md")), ("renamed", CaseOutcome::Blocked("renamed-readme.md")),
            ("subagent-dirty", CaseOutcome::Blocked("sub.txt")), ("stash", CaseOutcome::Blocked("stash@{0}")),
            ("two-stashes", CaseOutcome::Blocked("stash@{1}")), ("detached", CaseOutcome::Blocked("detached HEAD in")),
            ("deleted-worktree-unfetched", CaseOutcome::RemovedAfterFetch),
            ("stash-empty-reflog", CaseOutcome::CheckFailed),
            ("worktree-list-failure", CaseOutcome::CheckFailed), ("missing-end", CaseOutcome::CheckFailed),
            ("after-end", CaseOutcome::CheckFailed), ("unknown-record", CaseOutcome::CheckFailed),
            ("failing-script", CaseOutcome::CheckFailed), ("ls-failure", CaseOutcome::ListFailed),
            ("missing-sandbox", CaseOutcome::AlreadyGone), ("rm-failure", CaseOutcome::RmFailed),
        ];
        for (name, outcome) in CASES {
            let mut f = build_fixture(name);
            prep(name, &mut f);
            let result = run_remove(&f);
            if *name == "two-stashes" {
                let err = result.as_ref().unwrap_err();
                assert!(err.iter().any(|l| l.contains("stash@{0}")) && err.iter().any(|l| l.contains("stash@{1}")), "{err:?}");
            }
            check_case(name, &f, *outcome, result);
        }
    }
}
