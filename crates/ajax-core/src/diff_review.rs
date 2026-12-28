use crate::adapters::{CommandOutput, CommandRunner, GithubChecksAdapter};
use crate::models::Task;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub const AJAX_PULL_REQUESTS_KEY: &str = "ajax_pull_requests";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum PullRequestState {
    Open,
    Merged,
    Closed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PullRequestRef {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: PullRequestState,
    pub head_ref: String,
    pub head_sha: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiffHunk {
    pub header: String,
    pub lines: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiffFileRole {
    Signal,
    Noise,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiffFile {
    pub path: String,
    pub status: String,
    pub additions: u32,
    pub deletions: u32,
    pub role: DiffFileRole,
    pub hunks: Vec<DiffHunk>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct DiffTotals {
    pub files: u32,
    pub signal: u32,
    pub noise: u32,
    pub additions: u32,
    pub deletions: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffFlagKind {
    DeletedTest,
    SecretPattern,
    PermissionWiden,
    DependencyManifest,
    DeletedCheckPath,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffFlagSeverity {
    Info,
    Warn,
    Critical,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct DiffFlag {
    pub kind: DiffFlagKind,
    pub severity: DiffFlagSeverity,
    pub path: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct DiffJudgment {
    pub totals: DiffTotals,
    pub reading_order: Vec<String>,
    pub flags: Vec<DiffFlag>,
}

pub fn classify_diff_path(path: &str) -> DiffFileRole {
    let basename = path.rsplit('/').next().unwrap_or(path);
    let lockfile = matches!(
        basename,
        "Cargo.lock" | "package-lock.json" | "yarn.lock" | "pnpm-lock.yaml"
    );
    let top_level_dot_dir = path
        .split_once('/')
        .and_then(|(first, _)| (first.starts_with('.') && first.len() > 1).then_some(first));
    let tool_dot_dir = matches!(top_level_dot_dir, Some(dir) if !matches!(
        dir,
        ".github"
            | ".gitlab"
            | ".circleci"
            | ".husky"
            | ".vscode"
            | ".cargo"
            | ".config"
            | ".claude"
            | ".cursor"
            | ".storybook"
            | ".agents"
            | ".codex"
            | ".planning"
            | ".devcontainer"
            | ".changeset"
            | ".githooks"
            | ".impeccable"
    ));
    let noise = lockfile
        || basename.ends_with(".log")
        || tool_dot_dir
        || [".lock", ".min.js", ".map"]
            .iter()
            .any(|suffix| basename.ends_with(suffix))
        || ["/dist/", "/target/", "/.next/"]
            .iter()
            .any(|segment| path.contains(segment))
        || ["dist/", "target/", ".next/"]
            .iter()
            .any(|prefix| path.starts_with(prefix));
    if noise {
        return DiffFileRole::Noise;
    }
    DiffFileRole::Signal
}

fn is_test_path(path: &str) -> bool {
    let basename = path.rsplit('/').next().unwrap_or(path);
    basename.ends_with("_test.rs")
        || [".test.", ".spec.", "/tests/"]
            .iter()
            .any(|needle| path.contains(needle))
        || path.starts_with("tests/")
}

fn is_deleted_check_path(path: &str) -> bool {
    if path.starts_with(".github/workflows/") {
        return true;
    }
    path.starts_with("scripts/") && path.rsplit('/').next().unwrap_or(path).contains("verify")
}

fn is_dependency_manifest(path: &str) -> bool {
    ["Cargo.toml", "package.json", "Cargo.lock"].contains(&path.rsplit('/').next().unwrap_or(path))
}

fn secret_severity(line: &str) -> Option<DiffFlagSeverity> {
    if line.contains("-----BEGIN") || line.contains("ghp_") || line.contains("AKIA") {
        return Some(DiffFlagSeverity::Critical);
    }
    if line.contains("sk-") || line.to_ascii_lowercase().contains("api_key=") {
        return Some(DiffFlagSeverity::Warn);
    }
    None
}

fn is_added_hunk_line(line: &str) -> bool {
    line.starts_with('+') && !line.starts_with("+++")
}

fn scan_added_lines(file: &DiffFile) -> (Option<DiffFlagSeverity>, bool) {
    let mut secret: Option<DiffFlagSeverity> = None;
    let mut permission_widen = false;
    for line in file.hunks.iter().flat_map(|hunk| &hunk.lines) {
        if !is_added_hunk_line(line) {
            continue;
        }
        if let Some(severity) = secret_severity(line) {
            secret = Some(secret.map_or(severity, |existing| existing.max(severity)));
        }
        if line.contains("chmod 777") || line.contains("0o777") {
            permission_widen = true;
        }
    }
    (secret, permission_widen)
}

pub fn assess_diff_judgment(files: &[DiffFile]) -> DiffJudgment {
    let mut flags = Vec::new();
    let mut signal_files: Vec<&DiffFile> = files
        .iter()
        .filter(|file| file.role == DiffFileRole::Signal)
        .collect();
    let signal = signal_files.len() as u32;
    let additions = files.iter().map(|file| file.additions).sum();
    let deletions = files.iter().map(|file| file.deletions).sum();

    for file in files {
        let mut push_flag = |kind: DiffFlagKind, severity: DiffFlagSeverity| {
            flags.push(DiffFlag {
                kind,
                severity,
                path: file.path.clone(),
            });
        };
        if is_dependency_manifest(&file.path) {
            push_flag(DiffFlagKind::DependencyManifest, DiffFlagSeverity::Info);
        }
        if file.status == "deleted" && is_test_path(&file.path) {
            push_flag(DiffFlagKind::DeletedTest, DiffFlagSeverity::Warn);
        }
        if file.status == "deleted" && is_deleted_check_path(&file.path) {
            push_flag(DiffFlagKind::DeletedCheckPath, DiffFlagSeverity::Warn);
        }
        let (secret, permission_widen) = scan_added_lines(file);
        if let Some(severity) = secret {
            push_flag(DiffFlagKind::SecretPattern, severity);
        }
        if permission_widen {
            push_flag(DiffFlagKind::PermissionWiden, DiffFlagSeverity::Warn);
        }
    }

    signal_files.sort_by(|left, right| {
        (right.additions + right.deletions)
            .cmp(&(left.additions + left.deletions))
            .then_with(|| left.path.cmp(&right.path))
    });
    let reading_order = signal_files
        .into_iter()
        .map(|file| file.path.clone())
        .collect();

    DiffJudgment {
        totals: DiffTotals {
            files: files.len() as u32,
            signal,
            noise: files.iter().fold(0u32, |noise, file| match file.role {
                DiffFileRole::Signal => noise,
                DiffFileRole::Noise => noise + 1,
            }),
            additions,
            deletions,
        },
        reading_order,
        flags,
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DiffSource {
    Pr { number: u64 },
    Local,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TaskDiffProjection {
    pub source: DiffSource,
    pub files: Vec<DiffFile>,
    pub pr: Option<PullRequestRef>,
    pub fell_back_from_pr: Option<u64>,
    pub judgment: DiffJudgment,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DiffReviewError {
    TaskNotFound,
    Unobservable(String),
    PrNotFound(u64),
}

pub fn stored_pull_requests(task: &Task) -> Vec<PullRequestRef> {
    task.metadata
        .get(AJAX_PULL_REQUESTS_KEY)
        .and_then(|json| serde_json::from_str(json).ok())
        .unwrap_or_default()
}

pub fn remember_pull_requests(task: &mut Task, refs: &[PullRequestRef]) {
    let stored = stored_pull_requests(task);
    if let Ok(json) = serde_json::to_string(&merge_pull_request_lists(&stored, refs)) {
        task.metadata
            .insert(AJAX_PULL_REQUESTS_KEY.to_string(), json);
    }
}

pub fn merge_pull_request_lists(
    stored: &[PullRequestRef],
    live: &[PullRequestRef],
) -> Vec<PullRequestRef> {
    let mut by_number: HashMap<u64, PullRequestRef> = HashMap::new();
    for pr in stored.iter().chain(live) {
        by_number.insert(pr.number, pr.clone());
    }

    let mut merged: Vec<_> = by_number.into_values().collect();
    merged.sort_by_key(|pr| (matches!(pr.state, PullRequestState::Open), pr.number));
    merged.reverse();
    merged
}

pub fn select_default_pr(prs: &[PullRequestRef]) -> Option<&PullRequestRef> {
    prs.iter()
        .filter(|pr| matches!(pr.state, PullRequestState::Open))
        .max_by_key(|pr| pr.number)
        .or_else(|| prs.iter().max_by_key(|pr| pr.number))
}

pub fn parse_unified_diff(patch: &str) -> Vec<DiffFile> {
    let trimmed = patch.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    let mut starts = trimmed
        .match_indices("\ndiff --git ")
        .map(|(index, _)| index + 1)
        .collect::<Vec<_>>();
    if trimmed.starts_with("diff --git ") {
        starts.insert(0, 0);
    }

    if starts.is_empty() {
        return Vec::new();
    }

    let mut files = Vec::new();
    for (index, &start) in starts.iter().enumerate() {
        let end = starts.get(index + 1).copied().unwrap_or(trimmed.len());
        let section = &trimmed[start..end];
        if let Some(file) = parse_diff_section(section) {
            files.push(file);
        }
    }
    files
}

fn parse_diff_section(section: &str) -> Option<DiffFile> {
    let mut lines = section.lines();
    let first = lines.next()?;
    let path = extract_path(first.strip_prefix("diff --git ").unwrap_or(first))?;

    let rest: Vec<&str> = lines.collect();
    let body = rest.join("\n");
    let status = if body.contains("new file mode") {
        "added"
    } else if body.contains("deleted file mode") {
        "deleted"
    } else if body.contains("rename from") {
        "renamed"
    } else {
        "modified"
    };

    let mut hunks = Vec::new();
    let mut additions = 0u32;
    let mut deletions = 0u32;

    for line in rest {
        if line.starts_with("@@ ") {
            hunks.push(DiffHunk {
                header: line.to_string(),
                lines: Vec::new(),
            });
            continue;
        }
        if let Some(hunk) = hunks.last_mut() {
            if is_added_hunk_line(line) {
                additions += 1;
            } else if line.starts_with('-') && !line.starts_with("---") {
                deletions += 1;
            } else if !line.starts_with(' ') {
                continue;
            }
            hunk.lines.push(line.to_string());
        }
    }

    Some(DiffFile {
        path: path.clone(),
        status: status.to_string(),
        additions,
        deletions,
        role: classify_diff_path(&path),
        hunks,
    })
}

fn extract_path(path_line: &str) -> Option<String> {
    let path = path_line.split_whitespace().nth(1)?;
    Some(path.strip_prefix("b/").unwrap_or(path).to_string())
}

pub fn observe_task_pull_requests(
    task: &mut Task,
    runner: &mut impl CommandRunner,
    github: &GithubChecksAdapter,
) -> Result<Vec<PullRequestRef>, DiffReviewError> {
    let worktree = task.worktree_path.display().to_string();
    let command = github.pr_list(&worktree, task.pr_head_branch());
    let Ok(live) = GithubChecksAdapter::parse_pr_list(&runner.run(&command)) else {
        return Ok(stored_pull_requests(task));
    };
    remember_pull_requests(task, &live);
    Ok(stored_pull_requests(task))
}

pub fn project_task_diff(
    task: &Task,
    runner: &mut impl CommandRunner,
    github: &GithubChecksAdapter,
    pr_number: Option<u64>,
    force_local: bool,
) -> Result<TaskDiffProjection, DiffReviewError> {
    let worktree = task.worktree_path.display().to_string();
    let prs = stored_pull_requests(task);

    if force_local || pr_number.is_none() && prs.is_empty() {
        let command = github.local_diff(&worktree, &task.base_branch);
        let output = runner
            .run(&command)
            .map_err(|error| DiffReviewError::Unobservable(error.to_string()))?;
        if output.status_code != 0 {
            return Err(unobservable_failure("git diff", output));
        }
        let files = parse_unified_diff(&output.stdout);
        return Ok(TaskDiffProjection {
            source: DiffSource::Local,
            judgment: assess_diff_judgment(&files),
            files,
            pr: None,
            fell_back_from_pr: None,
        });
    }

    let number = pr_number
        .or_else(|| select_default_pr(&prs).map(|pr| pr.number))
        .ok_or(DiffReviewError::TaskNotFound)?;
    let pr = prs.iter().find(|pr| pr.number == number).cloned();
    let pr = Some(pr.unwrap_or_else(|| PullRequestRef {
        number,
        title: format!("#{number}"),
        url: String::new(),
        state: PullRequestState::Open,
        head_ref: task.pr_head_branch().to_string(),
        head_sha: None,
    }));

    let command = github.pr_diff(&worktree, number);
    let output = runner.run(&command).map_err(|error| {
        if error.to_string().contains("could not find") {
            DiffReviewError::PrNotFound(number)
        } else {
            DiffReviewError::Unobservable(error.to_string())
        }
    });
    let output = match output {
        Err(DiffReviewError::Unobservable(_)) if !force_local => {
            return local_diff_with_pr_fallback(task, runner, github, number);
        }
        output => output?,
    };
    if output.status_code != 0 {
        let stderr = output.stderr.to_ascii_lowercase();
        if stderr.contains("could not find") || stderr.contains("no pull requests") {
            return Err(DiffReviewError::PrNotFound(number));
        }
        if !force_local {
            return local_diff_with_pr_fallback(task, runner, github, number);
        }
        return Err(unobservable_failure("gh pr diff", output));
    }

    let files = parse_unified_diff(&output.stdout);
    Ok(TaskDiffProjection {
        source: DiffSource::Pr { number },
        judgment: assess_diff_judgment(&files),
        files,
        pr,
        fell_back_from_pr: None,
    })
}

fn local_diff_with_pr_fallback(
    task: &Task,
    runner: &mut impl CommandRunner,
    github: &GithubChecksAdapter,
    pr_number: u64,
) -> Result<TaskDiffProjection, DiffReviewError> {
    let projection = project_task_diff(task, runner, github, None, true)?;
    Ok(TaskDiffProjection {
        fell_back_from_pr: Some(pr_number),
        ..projection
    })
}

fn unobservable_failure(label: &str, output: CommandOutput) -> DiffReviewError {
    if output.stderr.is_empty() {
        DiffReviewError::Unobservable(format!("{label} failed with status {}", output.status_code))
    } else {
        DiffReviewError::Unobservable(output.stderr)
    }
}

#[cfg(test)]
mod tests;
