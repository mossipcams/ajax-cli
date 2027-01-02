use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use super::{exec_argv, SandboxExec};

mod rewrite;

#[cfg(test)]
mod tests;

static TREE_COUNTER: AtomicU64 = AtomicU64::new(0);
pub const SANDBOX_ARCHIVE: &str = "/tmp/ajax-settings.tar";

const APPLY_SCRIPT: &str = r#"set -eu
exec 9>/tmp/ajax-settings.lock
flock 9
for dir in "$1" "$1/Projects"; do
  if ! mkdir -p "$dir" 2>/dev/null || ! test -w "$dir"; then
    sudo mkdir -p "$dir"
    sudo chown "$(id -u):$(id -g)" "$dir"
  fi
done
if ! test -r "$2"; then
  sudo chown "$(id -u):$(id -g)" "$2"
fi
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
tar -xf "$2" -C "$stage"
if [ -e "$1/Projects/ajax-model-router/.git" ]; then
  rm -rf "$stage/Projects/ajax-model-router"
fi
if [ "$HOME" != "$1" ]; then
  for name in .claude .codex .cursor .pi .agents; do
    mkdir -p "$1/$name"
    if [ ! -L "$HOME/$name" ]; then
      if [ -d "$HOME/$name" ]; then
        cp -a "$HOME/$name/." "$1/$name/"
        rm -rf "$HOME/$name"
      fi
      ln -s "$1/$name" "$HOME/$name"
    fi
  done
  if [ ! -e "$HOME/Projects" ]; then
    ln -s "$1/Projects" "$HOME/Projects"
  fi
fi
chmod 755 "$stage"
cp -a "$stage/." "$1/"
if [ -f "$1/Projects/AGENTS.md" ] && [ ! -e "$1/Projects/agents.md" ]; then
  ln -s AGENTS.md "$1/Projects/agents.md"
fi
if [ -f "$1/.ajax-gitconfig" ]; then
  git config --global --replace-all include.path "$1/.ajax-gitconfig"
fi
if [ ! -e "$HOME/.claude.json" ]; then
  printf '%s\n' '{"hasCompletedOnboarding":true}' > "$HOME/.claude.json"
fi
rm -f "$2"
"#;

const REWRITE_FILES: &[&str] = &[
    ".claude/settings.json",
    ".cursor/cli-config.json",
    ".pi/agent/settings.json",
    ".pi/agent/models.json",
    ".codex/config.toml",
];

const COPY_ROOTS: &[&str] = &[
    ".claude/CLAUDE.md",
    ".claude/RTK.md",
    ".claude/skills",
    ".claude/agents",
    ".claude/commands",
    ".claude/plugins/cache",
    ".claude/plugins/installed_plugins.json",
    ".claude/plugins/known_marketplaces.json",
    ".codex/AGENTS.md",
    ".codex/RTK.md",
    ".codex/hooks.json",
    ".codex/rules",
    ".codex/skills",
    ".cursor/hooks.json",
    ".cursor/statusline.sh",
    ".cursor/agents",
    ".cursor/rules",
    ".cursor/skills",
    ".agents/skills",
    ".pi/agent/context-fold.json",
    ".pi/agent/statusline.py",
    ".pi/agent/extensions",
    ".pi/agent/trust.json",
    ".pi/agent/AGENTS.md",
    "Projects/CLAUDE.md",
    "Projects/scripts",
    "Projects/ajax-model-router",
];

fn skip_name(name: &str) -> bool {
    matches!(
        name,
        ".git"
            | ".venv"
            | "node_modules"
            | "__pycache__"
            | ".pytest_cache"
            | ".codebase-mcp"
            | ".DS_Store"
            | "auth.json"
            | "credentials.json"
            | ".credentials.json"
            | ".env"
            | "mcp.json"
            | ".mcp.json"
            | "settings.local.json"
    ) || name.contains(".bak")
}

pub(crate) struct AllowedRoots {
    home: PathBuf,
    roots: Vec<PathBuf>,
}

impl AllowedRoots {
    pub(crate) fn new(home: &Path) -> Result<Self, io::Error> {
        let home = home.canonicalize()?;
        let mut roots: Vec<PathBuf> = COPY_ROOTS.iter().map(|rel| home.join(rel)).collect();
        roots.push(home.join("Projects/AGENTS.md"));
        roots.push(home.join("Projects/agents.md"));
        roots.push(home.join(".claude/skills-src"));
        Ok(Self { home, roots })
    }

    fn is_rewrite_file(&self, canonical: &Path) -> bool {
        REWRITE_FILES.iter().any(|rel| {
            self.home
                .join(rel)
                .canonicalize()
                .ok()
                .is_some_and(|p| p == canonical)
        })
    }

    pub(crate) fn resolve(&self, src: &Path) -> Result<ResolveOutcome, io::Error> {
        let canonical = match src.canonicalize() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(ResolveOutcome::Missing),
            Err(e) => return Err(e),
            Ok(p) => p,
        };
        if !self.roots.iter().any(|root| canonical.starts_with(root)) {
            return Ok(ResolveOutcome::Outside);
        }
        if self.is_rewrite_file(&canonical) {
            return Ok(ResolveOutcome::Outside);
        }
        if let Ok(rest) = canonical.strip_prefix(&self.home) {
            for component in rest.components() {
                if let Component::Normal(name) = component {
                    if skip_name(&name.to_string_lossy())
                        || crate::commands::child_worktree::is_likely_secret(
                            &name.to_string_lossy(),
                        )
                    {
                        return Ok(ResolveOutcome::Skipped);
                    }
                }
            }
        }
        Ok(ResolveOutcome::Allowed(canonical))
    }

    fn resolve_for_rewrite(&self, rel: &str) -> Result<ResolveOutcome, io::Error> {
        let own = self.home.join(rel);
        let canonical = match own.canonicalize() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(ResolveOutcome::Missing),
            Err(e) => return Err(e),
            Ok(p) => p,
        };
        if canonical == own {
            Ok(ResolveOutcome::Allowed(own))
        } else {
            Ok(ResolveOutcome::Outside)
        }
    }
}

pub(crate) enum ResolveOutcome {
    Allowed(PathBuf),
    Missing,
    Skipped,
    Outside,
}

fn warn_outside_sandbox(rel_s: &str) {
    tracing::warn!(
        target: "ajax_core",
        path = %rel_s,
        "not copied into the sandbox: it points outside the allowed settings folders"
    );
}

fn read_file_allowed(canonical: &Path, rel: &str) -> Result<Vec<u8>, String> {
    let mut src_file = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW)
        .open(canonical)
        .map_err(|e| format!("failed to read {rel}: {e}"))?;
    let meta = src_file
        .metadata()
        .map_err(|e| format!("failed to read {rel}: {e}"))?;
    if !meta.is_file() {
        return Err(format!("failed to read {rel}: not a regular file"));
    }
    let mut bytes = Vec::new();
    src_file
        .read_to_end(&mut bytes)
        .map_err(|e| format!("failed to read {rel}: {e}"))?;
    Ok(bytes)
}

fn copy_file_allowed(canonical: &Path, dest: &Path, rel_s: &str) -> Result<(), String> {
    let mut src_file = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW)
        .open(canonical)
        .map_err(|e| format!("failed to copy {rel_s}: {e}"))?;
    let meta = src_file
        .metadata()
        .map_err(|e| format!("failed to copy {rel_s}: {e}"))?;
    if !meta.is_file() {
        return Err(format!("failed to copy {rel_s}: not a regular file"));
    }
    if let Some(p) = dest.parent() {
        fs::create_dir_all(p).map_err(|e| format!("failed to create {rel_s}: {e}"))?;
    }
    let mode = meta.permissions().mode() & 0o777;
    let mut dest_file = File::create(dest).map_err(|e| format!("failed to copy {rel_s}: {e}"))?;
    io::copy(&mut src_file, &mut dest_file).map_err(|e| format!("failed to copy {rel_s}: {e}"))?;
    fs::set_permissions(dest, fs::Permissions::from_mode(mode))
        .map_err(|e| format!("failed to copy {rel_s}: {e}"))?;
    Ok(())
}

pub fn stage(home: &Path, archive: &Path) -> Result<(), String> {
    let seq = TREE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let tree = sibling(archive, &format!(".{pid}.{seq}.tree"));
    let temp_tar = sibling(archive, &format!(".{pid}.{seq}.tar.tmp"));
    fs::create_dir_all(&tree).map_err(|e| format!("failed to create staging tree: {e}"))?;
    let out = (|| {
        fill_tree(home, &tree)?;
        if let Some(p) = archive.parent() {
            fs::create_dir_all(p).map_err(|e| format!("failed to create archive parent: {e}"))?;
        }
        let ok = Command::new("tar")
            .args(["-cf"])
            .arg(&temp_tar)
            .args(["-C"])
            .arg(&tree)
            .arg(".")
            .env("COPYFILE_DISABLE", "1")
            .status()
            .map_err(|e| format!("failed to run tar: {e}"))?
            .success();
        if !ok {
            return Err("failed to run tar".into());
        }
        fs::set_permissions(&temp_tar, fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("failed to chmod archive: {e}"))?;
        fs::rename(&temp_tar, archive).map_err(|e| format!("failed to install archive: {e}"))
    })();
    fs::remove_dir_all(&tree).ok();
    if out.is_err() {
        fs::remove_file(&temp_tar).ok();
    }
    out
}

fn sibling(archive: &Path, suffix: &str) -> PathBuf {
    let base = archive
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "archive".into());
    archive
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!("{base}{suffix}"))
}

fn fill_tree(home: &Path, tree: &Path) -> Result<(), String> {
    let roots = AllowedRoots::new(home).map_err(|e| format!("failed to read home: {e}"))?;
    for rel in COPY_ROOTS {
        copy_rel(&roots, home, tree, rel)?;
    }
    copy_agents_md(&roots, home, tree)?;
    rewrite::fill_rewrites(home, tree, &roots)
}

fn copy_agents_md(roots: &AllowedRoots, home: &Path, tree: &Path) -> Result<(), String> {
    let primary = home.join("Projects/AGENTS.md");
    let fallback = home.join("Projects/agents.md");
    let src = if primary.is_file() {
        primary
    } else if fallback.is_file() {
        fallback
    } else {
        return Ok(());
    };
    let rel = Path::new("Projects/AGENTS.md");
    copy_entry(roots, &src, &tree.join(rel), rel, 0)
}

fn copy_rel(roots: &AllowedRoots, home: &Path, tree: &Path, rel: &str) -> Result<(), String> {
    let src = home.join(rel);
    let dest = tree.join(rel);
    copy_entry(roots, &src, &dest, Path::new(rel), 0)
}

fn copy_entry(
    roots: &AllowedRoots,
    src: &Path,
    dest: &Path,
    rel: &Path,
    depth: u32,
) -> Result<(), String> {
    let rel_s = rel.to_str().unwrap_or("");
    if depth > 32 {
        return Err(format!("path too deep at {rel_s}"));
    }

    let canonical = match roots
        .resolve(src)
        .map_err(|e| format!("failed to read {rel_s}: {e}"))?
    {
        ResolveOutcome::Missing | ResolveOutcome::Skipped => return Ok(()),
        ResolveOutcome::Outside => {
            warn_outside_sandbox(rel_s);
            return Ok(());
        }
        ResolveOutcome::Allowed(p) => p,
    };

    let meta = fs::metadata(&canonical).map_err(|e| format!("failed to read {rel_s}: {e}"))?;

    if meta.is_dir() {
        fs::create_dir_all(dest).map_err(|e| format!("failed to create {rel_s}: {e}"))?;
        for entry in fs::read_dir(&canonical).map_err(|e| format!("failed to read {rel_s}: {e}"))? {
            let entry = entry.map_err(|e| format!("failed to read {rel_s}: {e}"))?;
            let name = entry.file_name();
            let ns = name.to_string_lossy();
            if skip_name(&ns) || crate::commands::child_worktree::is_likely_secret(&ns) {
                continue;
            }
            let child_src = entry.path();
            let child_rel = rel.join(&name);
            let child_dest = dest.join(&name);
            copy_entry(roots, &child_src, &child_dest, &child_rel, depth + 1)?;
        }
        return Ok(());
    }

    if meta.is_file() {
        copy_file_allowed(&canonical, dest, rel_s)?;
    }

    Ok(())
}

pub fn copy_argv(sandbox: &str, archive: &Path) -> Vec<String> {
    vec![
        "--no-input".into(),
        "cp".into(),
        archive.display().to_string(),
        format!("{sandbox}:{SANDBOX_ARCHIVE}"),
    ]
}

pub fn apply_argv(sandbox: &str, home: &Path) -> Vec<String> {
    let args = vec![
        "-c".into(),
        APPLY_SCRIPT.into(),
        "sh".into(),
        home.display().to_string(),
        SANDBOX_ARCHIVE.into(),
    ];
    exec_argv(&SandboxExec {
        name: sandbox,
        tty: false,
        workdir: None,
        env: &[],
        env_file: None,
        program: "sh",
        args: &args,
    })
}
