#[cfg(test)]
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::adapters::sbx::task;
use crate::adapters::sbx::{exec_argv, SandboxExec};
use crate::adapters::{clear_ambient_git_env, trusted_git, CommandRunError};

use super::ChildWorktreeError;

static SCRATCH_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
thread_local! {
    static TEST_HOME_OVERRIDE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static TEST_SBX_OVERRIDE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

#[cfg(test)]
pub(super) fn set_test_home_override(home: Option<PathBuf>) {
    TEST_HOME_OVERRIDE.with(|slot| *slot.borrow_mut() = home);
}

#[cfg(test)]
pub(super) fn set_test_sbx_override(sbx: Option<PathBuf>) {
    TEST_SBX_OVERRIDE.with(|slot| *slot.borrow_mut() = sbx);
}

#[derive(Clone)]
pub(crate) enum Place {
    Host,
    Sandbox { sbx: PathBuf, name: String },
}

impl Place {
    pub(crate) fn of(worktree: &Path) -> Result<Self, ChildWorktreeError> {
        let Ok(home) = home_dir() else {
            return Ok(Self::Host);
        };
        match task::find(&home, worktree).map_err(place_err)? {
            None => Ok(Self::Host),
            Some((_folder, record)) => {
                let sbx = resolve_sbx_path().map_err(place_err)?;
                Ok(Self::Sandbox {
                    sbx,
                    name: record.sandbox,
                })
            }
        }
    }

    pub(crate) fn is_sandbox(&self) -> bool {
        matches!(self, Self::Sandbox { .. })
    }

    pub(crate) fn sandbox_name(&self) -> Option<&str> {
        match self {
            Self::Sandbox { name, .. } => Some(name.as_str()),
            Self::Host => None,
        }
    }

    pub(crate) fn sbx_path(&self) -> Option<&Path> {
        match self {
            Self::Sandbox { sbx, .. } => Some(sbx),
            Self::Host => None,
        }
    }

    fn temp_dir(&self) -> PathBuf {
        match self {
            Self::Host => std::env::temp_dir(),
            Self::Sandbox { .. } => PathBuf::from("/tmp"),
        }
    }

    pub(crate) fn scratch_path(&self, prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        self.scratch_path_at(prefix, nanos)
    }

    fn scratch_path_at(&self, prefix: &str, nanos: u128) -> PathBuf {
        let sequence = SCRATCH_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        self.temp_dir().join(format!(
            "ajax-{prefix}-{}-{nanos}-{sequence}",
            std::process::id()
        ))
    }

    pub(crate) fn git(
        &self,
        worktree: &Path,
        args: impl IntoIterator<Item = OsString>,
        extra_env: &[(&str, &str)],
    ) -> Command {
        match self {
            Self::Host => {
                let mut command = Command::new("git");
                command.arg("-C").arg(worktree).args(args);
                clear_ambient_git_env(&mut command);
                trusted_git::harden(&mut command, worktree);
                for (key, value) in extra_env {
                    command.env(key, value);
                }
                command
            }
            Self::Sandbox { sbx, name } => {
                let mut git_args = vec!["-C".to_string(), worktree.display().to_string()];
                git_args.extend(os_strings_to_strings(args));
                let env: Vec<(String, String)> = extra_env
                    .iter()
                    .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                    .collect();
                let argv = exec_argv(&SandboxExec {
                    name,
                    tty: false,
                    workdir: Some(worktree),
                    env: &env,
                    env_file: None,
                    program: "git",
                    args: &git_args,
                });
                let mut command = Command::new(sbx);
                clear_ambient_git_env(&mut command);
                command.args(argv);
                command
            }
        }
    }

    pub(crate) fn copy_preserving_mtime(
        &self,
        from: &Path,
        to: &Path,
        worktree: &Path,
    ) -> Result<(), ChildWorktreeError> {
        match self {
            Self::Host => {
                if from.exists() {
                    let modified = fs::metadata(from)?.modified()?;
                    fs::copy(from, to)?;
                    fs::OpenOptions::new()
                        .write(true)
                        .open(to)?
                        .set_modified(modified)?;
                }
                Ok(())
            }
            Self::Sandbox { .. } => {
                self.run_shell(worktree, "cp -p \"$1\" \"$2\"", &[from, to], None)
            }
        }
    }

    pub(crate) fn write_bytes(
        &self,
        path: &Path,
        bytes: &[u8],
        worktree: &Path,
    ) -> Result<(), ChildWorktreeError> {
        match self {
            Self::Host => fs::write(path, bytes).map_err(ChildWorktreeError::Io),
            Self::Sandbox { .. } => self.run_shell(worktree, "cat > \"$1\"", &[path], Some(bytes)),
        }
    }

    pub(crate) fn remove_file(
        &self,
        path: &Path,
        worktree: &Path,
    ) -> Result<(), ChildWorktreeError> {
        match self {
            Self::Host => {
                let _ = fs::remove_file(path);
                Ok(())
            }
            Self::Sandbox { .. } => self.run_shell(worktree, "rm -f \"$1\"", &[path], None),
        }
    }

    pub(crate) fn regular_file_sizes(
        &self,
        worktree: &Path,
        paths: &[String],
    ) -> Result<BTreeMap<String, u64>, ChildWorktreeError> {
        match self {
            Self::Host => {
                let mut sizes = BTreeMap::new();
                for path in paths {
                    if let Ok(metadata) = fs::symlink_metadata(worktree.join(path)) {
                        if metadata.is_file() {
                            sizes.insert(path.clone(), metadata.len());
                        }
                    }
                }
                Ok(sizes)
            }
            Self::Sandbox { .. } => {
                if paths.is_empty() {
                    return Ok(BTreeMap::new());
                }
                let mut input = String::new();
                for path in paths {
                    input.push_str(path);
                    input.push('\0');
                }
                const SCRIPT: &str = "if stat --printf '' /dev/null >/dev/null 2>&1; then\n  xargs -0 -r stat --printf '%F\\t%s\\t%n\\0' -- || true\nelse\n  xargs -0 -r stat -f '%HT\t%z\t%N\n' -- || true\nfi";
                let stdout =
                    self.run_shell_output(worktree, SCRIPT, &[], Some(input.as_bytes()))?;
                let mut sizes = BTreeMap::new();
                for entry in String::from_utf8_lossy(&stdout).split(['\0', '\n']) {
                    let mut parts = entry.split('\t');
                    let (Some(kind), Some(size), Some(path)) =
                        (parts.next(), parts.next(), parts.next())
                    else {
                        continue;
                    };
                    if kind.to_ascii_lowercase().starts_with("regular") {
                        if let Ok(size) = size.parse::<u64>() {
                            sizes.insert(path.to_string(), size);
                        }
                    }
                }
                Ok(sizes)
            }
        }
    }

    pub(crate) fn path_exists(
        &self,
        path: &Path,
        worktree: &Path,
    ) -> Result<bool, ChildWorktreeError> {
        match self {
            Self::Host => Ok(path.exists()),
            Self::Sandbox { .. } => Ok(self
                .run_shell(worktree, "test -e \"$1\"", &[path], None)
                .is_ok()),
        }
    }

    pub(crate) fn sandbox_worktree_cleanup(
        &self,
        parent: &Path,
        child_path: &Path,
        branch: &str,
    ) -> Result<(), ChildWorktreeError> {
        const SCRIPT: &str = r#"git worktree prune || exit $?
if git worktree list --porcelain | grep -Fx "worktree $1" >/dev/null 2>&1; then
  git worktree remove --force --force "$1" || exit $?
fi
if git show-ref --verify --quiet "refs/heads/$2"; then
  git branch -D "$2" || exit $?
fi
"#;
        self.run_shell(parent, SCRIPT, &[child_path, Path::new(branch)], None)
    }

    pub(super) fn run_shell(
        &self,
        worktree: &Path,
        script: &str,
        paths: &[&Path],
        stdin: Option<&[u8]>,
    ) -> Result<(), ChildWorktreeError> {
        self.run_shell_output(worktree, script, paths, stdin)
            .map(|_| ())
    }

    fn run_shell_output(
        &self,
        worktree: &Path,
        script: &str,
        paths: &[&Path],
        stdin: Option<&[u8]>,
    ) -> Result<Vec<u8>, ChildWorktreeError> {
        let Self::Sandbox { sbx, name } = self else {
            return Ok(Vec::new());
        };
        let mut args: Vec<String> = vec!["-c".to_string(), script.to_string(), "sh".to_string()];
        for path in paths {
            args.push(path.display().to_string());
        }
        let argv = exec_argv(&SandboxExec {
            name,
            tty: false,
            workdir: Some(worktree),
            env: &[],
            env_file: None,
            program: "sh",
            args: &args,
        });
        let mut command = Command::new(sbx);
        clear_ambient_git_env(&mut command);
        command.args(argv);
        command.stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        command.stdout(Stdio::piped());
        command.stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|error| {
            ChildWorktreeError::Command(CommandRunError::SpawnFailed(error.to_string()))
        })?;
        if let Some(bytes) = stdin {
            if let Some(mut pipe) = child.stdin.take() {
                pipe.write_all(bytes).map_err(ChildWorktreeError::Io)?;
            }
        }
        let output = child.wait_with_output().map_err(|error| {
            ChildWorktreeError::Command(CommandRunError::SpawnFailed(error.to_string()))
        })?;
        if !output.status.success() {
            return Err(ChildWorktreeError::Command(CommandRunError::NonZeroExit {
                program: "sh".to_string(),
                status_code: output.status.code().unwrap_or(1),
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
                cwd: Some(worktree.to_path_buf()),
            }));
        }
        Ok(output.stdout)
    }
}

pub(super) fn home_dir() -> Result<PathBuf, ChildWorktreeError> {
    #[cfg(test)]
    if let Some(home) = TEST_HOME_OVERRIDE.with(|slot| slot.borrow().clone()) {
        return Ok(home);
    }
    std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| {
        ChildWorktreeError::Io(io::Error::new(io::ErrorKind::NotFound, "HOME is not set"))
    })
}

pub(super) fn resolve_sbx_executable() -> Result<PathBuf, ChildWorktreeError> {
    resolve_sbx_path().map_err(place_err)
}

fn resolve_sbx_path() -> Result<PathBuf, String> {
    #[cfg(test)]
    if let Some(sbx) = TEST_SBX_OVERRIDE.with(|slot| slot.borrow().clone()) {
        return Ok(sbx);
    }
    crate::adapters::sbx::resolve_sbx()
}

fn place_err(message: String) -> ChildWorktreeError {
    ChildWorktreeError::Io(io::Error::new(io::ErrorKind::InvalidData, message))
}

fn os_strings_to_strings(args: impl IntoIterator<Item = OsString>) -> Vec<String> {
    args.into_iter()
        .map(|arg| arg.into_string().unwrap_or_default())
        .collect()
}
