use super::command::{CommandMode, CommandOutput, CommandRunError, CommandSpec};
use crate::agent_notification::CiFailedCheck;
use crate::diff_review::{PullRequestRef, PullRequestState};
use serde::Deserialize;
use std::time::Duration;

const GH_PR_CHECKS_TIMEOUT: Duration = Duration::from_secs(30);
const GH_PR_MERGE_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GithubChecksAdapter {
    program: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PrMergeability {
    Mergeable,
    Conflicting,
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CiChecksObservation {
    Failed { summary: String },
    Healthy,
    Pending,
    Unobservable { reason: String },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CiChecksState {
    Failed,
    Healthy,
    Pending,
    Unobservable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CiChecksReport {
    pub state: CiChecksState,
    pub failed_checks: Vec<CiFailedCheck>,
    pub check_identities: Vec<String>,
    pub has_pending: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenPrStatus {
    pub pr: PullRequestRef,
    pub report: CiChecksReport,
    pub mergeable: PrMergeability,
}

impl GithubChecksAdapter {
    pub fn new(program: impl Into<String>) -> Self {
        Self {
            program: program.into(),
        }
    }

    pub fn pr_list(&self, worktree_path: &str, branch: &str) -> CommandSpec {
        CommandSpec::new(
            &self.program,
            [
                "pr",
                "list",
                "--state",
                "all",
                "--head",
                branch,
                "--json",
                "number,title,url,state,headRefName,headRefOid",
            ],
        )
        .with_cwd(worktree_path)
        .with_timeout(GH_PR_CHECKS_TIMEOUT)
    }

    pub fn parse_pr_list(
        result: &Result<CommandOutput, CommandRunError>,
    ) -> Result<Vec<PullRequestRef>, String> {
        let output = match result {
            Err(error) => return Err(error.to_string()),
            Ok(output) => output,
        };
        if output.status_code != 0 {
            return Err(if output.stderr.is_empty() {
                format!("gh pr list failed with status {}", output.status_code)
            } else {
                output.stderr.clone()
            });
        }

        let rows: Vec<PrListRow> = serde_json::from_str(&output.stdout)
            .map_err(|error| format!("unparsable gh pr list output: {error}"))?;

        Ok(rows.into_iter().map(map_pr_row).collect())
    }

    pub fn open_pr_statuses(&self, worktree_path: &str) -> CommandSpec {
        CommandSpec::new(
            &self.program,
            [
                "pr",
                "list",
                "--state",
                "open",
                "--limit",
                "200",
                "--json",
                "number,title,url,state,headRefName,headRefOid,mergeable,statusCheckRollup",
            ],
        )
        .with_cwd(worktree_path)
        .with_timeout(GH_PR_CHECKS_TIMEOUT)
    }

    pub fn parse_open_pr_statuses(
        result: &Result<CommandOutput, CommandRunError>,
    ) -> Result<Vec<OpenPrStatus>, String> {
        let output = match result {
            Err(error) => return Err(error.to_string()),
            Ok(output) => output,
        };
        if output.status_code != 0 {
            return Err(if output.stderr.is_empty() {
                format!("gh pr list failed with status {}", output.status_code)
            } else {
                output.stderr.clone()
            });
        }

        let rows: Vec<OpenPrRow> = serde_json::from_str(&output.stdout)
            .map_err(|error| format!("unparsable gh pr list output: {error}"))?;

        Ok(rows
            .into_iter()
            .map(|row| {
                let checks = row
                    .checks
                    .iter()
                    .map(map_rollup_check)
                    .collect::<Vec<CheckRow>>();
                let report = if checks.is_empty() {
                    unobservable_report("no checks reported for pull request".to_string())
                } else {
                    classify_report_rows(&checks)
                };
                OpenPrStatus {
                    pr: map_pr_row(row.pr),
                    report,
                    mergeable: mergeability(&row.mergeable),
                }
            })
            .collect())
    }

    pub fn pr_diff(&self, worktree_path: &str, number: u64) -> CommandSpec {
        CommandSpec::new(&self.program, ["pr", "diff", &number.to_string()])
            .with_cwd(worktree_path)
            .with_timeout(GH_PR_CHECKS_TIMEOUT)
    }

    pub fn pr_merge(&self, worktree_path: &str, number: u64) -> CommandSpec {
        CommandSpec::new(
            &self.program,
            ["pr", "merge", &number.to_string(), "--squash"],
        )
        .with_cwd(worktree_path)
        .with_timeout(GH_PR_MERGE_TIMEOUT)
    }

    pub fn local_diff(&self, worktree_path: &str, base_branch: &str) -> CommandSpec {
        let script = local_diff_shell_script(base_branch);
        CommandSpec {
            program: "sh".into(),
            args: vec!["-c".into(), script],
            cwd: Some(worktree_path.into()),
            mode: CommandMode::Capture,
            timeout: Some(GH_PR_CHECKS_TIMEOUT),
        }
    }
}

fn local_diff_shell_script(base_branch: &str) -> String {
    let escaped = base_branch.replace('\'', "'\\''");
    let base_ref = format!("origin/{escaped}");
    format!(
        "set -eu\n\
base='{base_ref}'\n\
mb=$(git -C . merge-base HEAD \"$base\")\n\
idx=$(git -C . rev-parse --git-path index)\n\
tmp=$(mktemp)\n\
trap 'rm -f \"$tmp\"' EXIT\n\
cp \"$idx\" \"$tmp\"\n\
export GIT_INDEX_FILE=\"$tmp\"\n\
git -C . ls-files --others --exclude-standard -z | xargs -0 git -C . add -N --\n\
git -C . diff \"$mb\"\n"
    )
}

struct CheckRow {
    name: String,
    state: String,
    link: Option<String>,
}

#[derive(Deserialize)]
struct PrListRow {
    number: u64,
    title: String,
    url: String,
    state: String,
    #[serde(rename = "headRefName")]
    head_ref: String,
    #[serde(rename = "headRefOid")]
    head_sha: Option<String>,
}

fn map_pr_row(row: PrListRow) -> PullRequestRef {
    let state = match row.state.to_ascii_uppercase().as_str() {
        "OPEN" => PullRequestState::Open,
        "MERGED" => PullRequestState::Merged,
        _ => PullRequestState::Closed,
    };

    PullRequestRef {
        number: row.number,
        title: row.title,
        url: row.url,
        state,
        head_ref: row.head_ref,
        head_sha: row.head_sha,
    }
}

#[derive(Deserialize)]
struct OpenPrRow {
    #[serde(flatten)]
    pr: PrListRow,
    #[serde(default)]
    mergeable: String,
    #[serde(default, rename = "statusCheckRollup")]
    checks: Vec<RollupCheck>,
}

#[derive(Deserialize)]
struct RollupCheck {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    context: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default, rename = "detailsUrl")]
    details_url: Option<String>,
    #[serde(default, rename = "targetUrl")]
    target_url: Option<String>,
}

fn map_rollup_check(check: &RollupCheck) -> CheckRow {
    let name = check
        .name
        .clone()
        .or_else(|| check.context.clone())
        .unwrap_or_default();
    let state = match &check.state {
        Some(state) => state.clone(),
        None => match &check.status {
            Some(status) if !status.eq_ignore_ascii_case("COMPLETED") => status.clone(),
            _ => check.conclusion.clone().unwrap_or_default(),
        },
    };
    let link = check
        .details_url
        .clone()
        .or_else(|| check.target_url.clone());
    CheckRow { name, state, link }
}

fn mergeability(value: &str) -> PrMergeability {
    match value.to_ascii_uppercase().as_str() {
        "MERGEABLE" => PrMergeability::Mergeable,
        "CONFLICTING" => PrMergeability::Conflicting,
        _ => PrMergeability::Unknown,
    }
}

fn unobservable_report(reason: String) -> CiChecksReport {
    CiChecksReport {
        state: CiChecksState::Unobservable,
        failed_checks: Vec::new(),
        check_identities: Vec::new(),
        has_pending: false,
        error: Some(reason),
    }
}

fn classify_report_rows(rows: &[CheckRow]) -> CiChecksReport {
    let mut failed_checks = rows
        .iter()
        .filter(|row| is_failure_state(&row.state))
        .map(|row| CiFailedCheck {
            name: row.name.clone(),
            link: row.link.clone().filter(|link| !link.trim().is_empty()),
            identity: row.link.as_deref().and_then(check_identity),
        })
        .collect::<Vec<_>>();
    failed_checks.sort();
    let mut check_identities = rows
        .iter()
        .filter_map(|row| row.link.as_deref().and_then(check_identity))
        .collect::<Vec<_>>();
    check_identities.sort();
    check_identities.dedup();
    finish_report(rows, failed_checks, check_identities)
}

fn finish_report(
    rows: &[CheckRow],
    failed_checks: Vec<CiFailedCheck>,
    check_identities: Vec<String>,
) -> CiChecksReport {
    let has_pending = rows.iter().any(|row| is_pending_state(&row.state))
        || rows.iter().any(|row| {
            !is_failure_state(&row.state)
                && !is_pending_state(&row.state)
                && !is_healthy_state(&row.state)
        });
    let state = if !failed_checks.is_empty() {
        CiChecksState::Failed
    } else if has_pending {
        CiChecksState::Pending
    } else {
        CiChecksState::Healthy
    };
    CiChecksReport {
        state,
        failed_checks,
        check_identities,
        has_pending,
        error: None,
    }
}

fn check_identity(link: &str) -> Option<String> {
    let (_, suffix) = link.split_once("/runs/")?;
    let run = suffix.split('/').next()?.trim();
    if run.is_empty() {
        return None;
    }
    let job = suffix
        .split_once("/job/")
        .and_then(|(_, job)| job.split('/').next())
        .filter(|job| !job.is_empty());
    Some(match job {
        Some(job) => format!("run:{run}/job:{job}"),
        None => format!("run:{run}"),
    })
}

fn is_failure_state(state: &str) -> bool {
    matches!(
        state.to_ascii_uppercase().as_str(),
        "FAILURE" | "CANCELLED" | "TIMED_OUT" | "ERROR" | "STARTUP_FAILURE"
    )
}

fn is_healthy_state(state: &str) -> bool {
    matches!(
        state.to_ascii_uppercase().as_str(),
        "SUCCESS" | "SKIPPED" | "NEUTRAL"
    )
}

fn is_pending_state(state: &str) -> bool {
    matches!(
        state.to_ascii_uppercase().as_str(),
        "PENDING" | "QUEUED" | "IN_PROGRESS" | "WAITING"
    )
}

#[cfg(test)]
mod tests {
    use super::{
        CiChecksObservation, CiChecksReport, CiChecksState, CommandOutput, CommandRunError,
        CommandSpec, GithubChecksAdapter, OpenPrStatus, PrMergeability, PullRequestState,
        GH_PR_CHECKS_TIMEOUT, GH_PR_MERGE_TIMEOUT,
    };
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct OldCheckRow {
        name: String,
        state: String,
        #[serde(default)]
        link: Option<String>,
    }

    fn observation_from_report(report: CiChecksReport) -> CiChecksObservation {
        match report.state {
            CiChecksState::Failed => CiChecksObservation::Failed {
                summary: report
                    .failed_checks
                    .first()
                    .map(|check| check.name.clone())
                    .unwrap_or_else(|| "unknown check".to_string()),
            },
            CiChecksState::Healthy => CiChecksObservation::Healthy,
            CiChecksState::Pending => CiChecksObservation::Pending,
            CiChecksState::Unobservable => CiChecksObservation::Unobservable {
                reason: report
                    .error
                    .unwrap_or_else(|| "CI checks unobservable".to_string()),
            },
        }
    }

    fn ok_output(status_code: i32, stdout: &str, stderr: &str) -> CommandOutput {
        CommandOutput {
            status_code,
            stdout: stdout.to_string(),
            stderr: stderr.to_string(),
        }
    }

    fn wrap_old_style_checks_as_open_pr(stdout: &str) -> Option<String> {
        let rows: Vec<OldCheckRow> = serde_json::from_str(stdout).ok()?;
        let rollup: Vec<serde_json::Value> = rows
            .iter()
            .map(|row| {
                let mut context = serde_json::json!({
                    "__typename": "StatusContext",
                    "context": row.name,
                    "state": row.state,
                });
                if let Some(link) = row.link.as_ref().filter(|link| !link.is_empty()) {
                    context["targetUrl"] = serde_json::Value::String(link.clone());
                }
                context
            })
            .collect();
        let batch = serde_json::json!([{
            "number": 42,
            "title": "Fix",
            "url": "https://github.test/pull/42",
            "state": "OPEN",
            "headRefName": "ajax/fix-login",
            "headRefOid": "aaa",
            "mergeable": "UNKNOWN",
            "statusCheckRollup": rollup,
        }]);
        Some(batch.to_string())
    }

    fn parse(result: &Result<CommandOutput, CommandRunError>) -> CiChecksObservation {
        let adapted = match result {
            Ok(output) => {
                if let Some(wrapped) = wrap_old_style_checks_as_open_pr(&output.stdout) {
                    Ok(ok_output(0, &wrapped, &output.stderr))
                } else {
                    result.clone()
                }
            }
            Err(_) => result.clone(),
        };
        match GithubChecksAdapter::parse_open_pr_statuses(&adapted) {
            Ok(rows) => observation_from_report(rows[0].report.clone()),
            Err(reason) => CiChecksObservation::Unobservable { reason },
        }
    }

    #[test]
    fn failure_state_produces_failure_naming_first_failed_check() {
        let stdout = r#"[{"name":"ci","state":"FAILURE","link":"https://example.com"},{"name":"lint","state":"SUCCESS","link":"https://example.com"}]"#;
        let result = Ok(ok_output(1, stdout, ""));

        assert_eq!(
            parse(&result),
            CiChecksObservation::Failed {
                summary: "ci".to_string()
            }
        );
    }

    #[test]
    fn failure_states_cancelled_timed_out_fail_case_insensitively() {
        for (label, state) in [
            ("CANCELLED", "CANCELLED"),
            ("cancelled lowercase", "cancelled"),
            ("TIMED_OUT", "TIMED_OUT"),
            ("timed_out lowercase", "timed_out"),
            ("ERROR", "ERROR"),
            ("STARTUP_FAILURE", "STARTUP_FAILURE"),
        ] {
            let stdout =
                format!(r#"[{{"name":"{label}","state":"{state}","link":"https://example.com"}}]"#);
            let result = Ok(ok_output(1, &stdout, ""));

            assert!(
                matches!(parse(&result), CiChecksObservation::Failed { .. }),
                "expected failure for state {state}"
            );
        }
    }

    #[test]
    fn healthy_success_skipped_neutral_produces_healthy() {
        let stdout = r#"[
            {"name":"ci","state":"SUCCESS","link":"x"},
            {"name":"lint","state":"SKIPPED","link":"x"},
            {"name":"audit","state":"NEUTRAL","link":"x"}
        ]"#;
        let result = Ok(ok_output(0, stdout, ""));

        assert_eq!(parse(&result), CiChecksObservation::Healthy);
    }

    #[test]
    fn pending_mixed_with_success_is_pending() {
        let stdout = r#"[
            {"name":"ci","state":"SUCCESS","link":"x"},
            {"name":"lint","state":"PENDING","link":"x"}
        ]"#;
        let result = Ok(ok_output(1, stdout, ""));

        assert_eq!(parse(&result), CiChecksObservation::Pending);
    }

    #[test]
    fn in_progress_mixed_with_success_is_pending() {
        let stdout = r#"[
            {"name":"ci","state":"SUCCESS","link":"x"},
            {"name":"lint","state":"IN_PROGRESS","link":"x"}
        ]"#;
        let result = Ok(ok_output(1, stdout, ""));

        assert_eq!(parse(&result), CiChecksObservation::Pending);
    }

    #[test]
    fn failure_mixed_with_pending_is_failure() {
        let stdout = r#"[
            {"name":"ci","state":"FAILURE","link":"x"},
            {"name":"lint","state":"PENDING","link":"x"}
        ]"#;
        let result = Ok(ok_output(1, stdout, ""));

        assert_eq!(
            parse(&result),
            CiChecksObservation::Failed {
                summary: "ci".to_string()
            }
        );
    }

    #[test]
    fn no_pull_request_for_branch_is_unobservable() {
        let result = Ok(ok_output(
            1,
            "",
            "no pull requests found for branch \"feature-x\"",
        ));

        match parse(&result) {
            CiChecksObservation::Unobservable { reason } => {
                assert!(
                    reason.contains("no pull requests found"),
                    "reason should mention no PRs found, got: {reason}"
                );
            }
            other => panic!("expected unobservable, got {other:?}"),
        }
    }

    #[test]
    fn auth_failure_is_unobservable_carrying_stderr() {
        let result = Ok(ok_output(
            1,
            "",
            "gh: To get started with GitHub CLI, please run: gh auth login",
        ));

        match parse(&result) {
            CiChecksObservation::Unobservable { reason } => {
                assert!(
                    reason.contains("gh auth login"),
                    "reason should carry stderr text, got: {reason}"
                );
            }
            other => panic!("expected unobservable, got {other:?}"),
        }
    }

    #[test]
    fn runner_errors_are_unobservable_for_every_variant() {
        let cases: Vec<(&str, CommandRunError)> = vec![
            (
                "SpawnFailed",
                CommandRunError::SpawnFailed("program not found: gh".to_string()),
            ),
            (
                "TimedOut",
                CommandRunError::TimedOut {
                    program: "gh".to_string(),
                    timeout: std::time::Duration::from_secs(30),
                },
            ),
            ("MissingStatusCode", CommandRunError::MissingStatusCode),
            (
                "NonZeroExit",
                CommandRunError::NonZeroExit {
                    program: "gh".to_string(),
                    status_code: 1,
                    stderr: "boom".to_string(),
                    cwd: None,
                },
            ),
        ];

        for (label, error) in cases {
            let result: Result<CommandOutput, CommandRunError> = Err(error);
            match parse(&result) {
                CiChecksObservation::Unobservable { reason } => {
                    assert!(!reason.is_empty(), "{label}: expected non-empty reason");
                }
                other => panic!("{label}: expected unobservable, got {other:?}"),
            }
        }
    }

    #[test]
    fn unknown_state_without_failure_is_pending() {
        let stdout = r#"[
            {"name":"ci","state":"SUCCESS","link":"x"},
            {"name":"lint","state":"SOMETHING_NEW","link":"x"}
        ]"#;
        let result = Ok(ok_output(1, stdout, ""));

        assert_eq!(parse(&result), CiChecksObservation::Pending);
    }

    #[test]
    fn unknown_state_with_failure_still_yields_failure() {
        let stdout = r#"[
            {"name":"ci","state":"FAILURE","link":"x"},
            {"name":"lint","state":"SOMETHING_NEW","link":"x"}
        ]"#;
        let result = Ok(ok_output(1, stdout, ""));

        assert_eq!(
            parse(&result),
            CiChecksObservation::Failed {
                summary: "ci".to_string()
            }
        );
    }

    #[test]
    fn non_json_stdout_on_success_is_unobservable() {
        let result = Ok(ok_output(0, "not json", ""));

        assert!(matches!(
            parse(&result),
            CiChecksObservation::Unobservable { .. }
        ));
    }

    #[test]
    fn empty_json_array_is_unobservable_not_healthy() {
        let result = Ok(ok_output(0, "[]", ""));

        match parse(&result) {
            CiChecksObservation::Unobservable { reason } => {
                assert!(
                    reason.contains("no checks"),
                    "empty array should be unobservable, got reason: {reason}"
                );
            }
            other => panic!("empty array should be unobservable, got {other:?}"),
        }
    }

    #[test]
    fn pr_list_plans_gh_json_in_worktree_with_timeout() {
        let adapter = GithubChecksAdapter::new("gh");

        let spec = adapter.pr_list("/worktrees/ajax-fix-login", "feature-branch");

        assert_eq!(
            spec,
            CommandSpec::new(
                "gh",
                [
                    "pr",
                    "list",
                    "--state",
                    "all",
                    "--head",
                    "feature-branch",
                    "--json",
                    "number,title,url,state,headRefName,headRefOid",
                ]
            )
            .with_cwd("/worktrees/ajax-fix-login")
            .with_timeout(GH_PR_CHECKS_TIMEOUT)
        );
    }

    #[test]
    fn parse_pr_list_maps_open_and_merged_states() {
        let stdout = r#"[
            {"number":12,"title":"Open PR","url":"https://example.com/12","state":"OPEN","headRefName":"feature","headRefOid":"abc"},
            {"number":10,"title":"Merged PR","url":"https://example.com/10","state":"MERGED","headRefName":"feature","headRefOid":"def"},
            {"number":8,"title":"Closed PR","url":"https://example.com/8","state":"CLOSED","headRefName":"feature","headRefOid":null}
        ]"#;
        let result = Ok(ok_output(0, stdout, ""));

        let prs = GithubChecksAdapter::parse_pr_list(&result).expect("parse should succeed");

        assert_eq!(prs.len(), 3);
        assert_eq!(prs[0].state, crate::diff_review::PullRequestState::Open);
        assert_eq!(prs[1].state, crate::diff_review::PullRequestState::Merged);
        assert_eq!(prs[2].state, crate::diff_review::PullRequestState::Closed);
        assert_eq!(prs[0].head_sha.as_deref(), Some("abc"));
        assert!(prs[2].head_sha.is_none());
    }

    #[test]
    fn parse_pr_list_nonzero_status_is_error() {
        let result = Ok(ok_output(1, "", "gh: Not logged into any GitHub hosts"));

        let error = GithubChecksAdapter::parse_pr_list(&result).expect_err("nonzero should err");

        assert!(error.contains("Not logged into"));
    }

    #[test]
    fn parse_pr_list_empty_array_is_ok_not_error() {
        let result = Ok(ok_output(0, "[]", ""));

        let prs = GithubChecksAdapter::parse_pr_list(&result).expect("empty list should parse");

        assert!(prs.is_empty());
    }

    #[test]
    fn open_pr_statuses_map_mergeability_values() {
        let mergeable_for = |mergeable: &str| {
            let stdout = format!(
                r#"[{{
                    "number":1,
                    "title":"T",
                    "url":"https://example.test/1",
                    "state":"OPEN",
                    "headRefName":"feature",
                    "headRefOid":"abc",
                    "mergeable":"{mergeable}",
                    "statusCheckRollup":[
                        {{"__typename":"StatusContext","context":"ci","state":"SUCCESS","targetUrl":"x"}}
                    ]
                }}]"#
            );
            let result = Ok(ok_output(0, &stdout, ""));
            GithubChecksAdapter::parse_open_pr_statuses(&result).expect("parse should succeed")[0]
                .mergeable
        };

        assert_eq!(mergeable_for("MERGEABLE"), PrMergeability::Mergeable);
        assert_eq!(mergeable_for("CONFLICTING"), PrMergeability::Conflicting);
        assert_eq!(mergeable_for("UNKNOWN"), PrMergeability::Unknown);
        assert_eq!(mergeable_for("mergeable"), PrMergeability::Mergeable);
        assert_eq!(mergeable_for(""), PrMergeability::Unknown);
    }

    #[test]
    fn pr_diff_plans_gh_command_in_worktree() {
        let adapter = GithubChecksAdapter::new("gh");

        let spec = adapter.pr_diff("/worktrees/ajax-fix-login", 42);

        assert_eq!(
            spec,
            CommandSpec::new("gh", ["pr", "diff", "42"])
                .with_cwd("/worktrees/ajax-fix-login")
                .with_timeout(GH_PR_CHECKS_TIMEOUT)
        );
    }

    #[test]
    fn pr_merge_plans_squash_merge_in_worktree() {
        let adapter = GithubChecksAdapter::new("gh");

        let spec = adapter.pr_merge("/worktrees/ajax-fix-login", 42);

        assert_eq!(
            spec,
            CommandSpec::new("gh", ["pr", "merge", "42", "--squash"])
                .with_cwd("/worktrees/ajax-fix-login")
                .with_timeout(GH_PR_MERGE_TIMEOUT)
        );
    }

    #[test]
    fn local_diff_plans_git_range_in_worktree() {
        let adapter = GithubChecksAdapter::new("gh");

        let spec = adapter.local_diff("/worktrees/ajax-fix-login", "main");

        assert_eq!(spec.program, "sh");
        assert_eq!(spec.args.first().map(String::as_str), Some("-c"));
        let script = spec.args.get(1).map(String::as_str).unwrap_or_default();
        assert!(script.contains("merge-base HEAD"));
        assert!(script.contains("origin/main"));
        assert!(script.contains("GIT_INDEX_FILE"));
        assert!(script.contains("add -N"));
        assert!(
            script.contains("ls-files --others --exclude-standard -z"),
            "script should intent-to-add untracked paths: {script}"
        );
        assert!(
            script.contains("xargs -0 git"),
            "BSD xargs must not use GNU-only -r: {script}"
        );
        assert!(
            !script.contains("xargs -0r"),
            "macOS xargs lacks -r: {script}"
        );
        assert!(
            !script.contains("...HEAD"),
            "committed-only triple-dot range must not be used: {script}"
        );
        assert!(
            !script.contains("diff --cached"),
            "staged changes must not be double-counted: {script}"
        );
        assert_eq!(
            spec.cwd.as_deref(),
            Some(std::path::Path::new("/worktrees/ajax-fix-login"))
        );
        assert_eq!(spec.timeout, Some(GH_PR_CHECKS_TIMEOUT));
    }

    #[test]
    fn open_pr_statuses_plans_one_repo_wide_gh_list_with_timeout() {
        let adapter = GithubChecksAdapter::new("gh");

        let spec = adapter.open_pr_statuses("/tmp/wt");

        assert_eq!(
            spec,
            CommandSpec::new(
                "gh",
                [
                    "pr",
                    "list",
                    "--state",
                    "open",
                    "--limit",
                    "200",
                    "--json",
                    "number,title,url,state,headRefName,headRefOid,mergeable,statusCheckRollup",
                ]
            )
            .with_cwd("/tmp/wt")
            .with_timeout(GH_PR_CHECKS_TIMEOUT)
        );
    }

    #[test]
    fn open_pr_statuses_map_check_runs_status_contexts_and_mergeability() {
        let stdout = r#"[
            {
                "number":42,
                "title":"Fix login",
                "url":"https://github.com/o/r/pull/42",
                "state":"OPEN",
                "headRefName":"ajax/fix-login",
                "headRefOid":"aaa",
                "mergeable":"CONFLICTING",
                "statusCheckRollup":[
                    {"__typename":"CheckRun","name":"Rust Test","status":"COMPLETED","conclusion":"FAILURE","detailsUrl":"https://github.com/o/r/actions/runs/11/job/22"},
                    {"__typename":"CheckRun","name":"Web","status":"IN_PROGRESS","conclusion":"","detailsUrl":"https://github.com/o/r/actions/runs/12/job/23"}
                ]
            },
            {
                "number":43,
                "title":"Other",
                "url":"https://github.com/o/r/pull/43",
                "state":"OPEN",
                "headRefName":"ajax/other",
                "headRefOid":"bbb",
                "mergeable":"MERGEABLE",
                "statusCheckRollup":[
                    {"__typename":"StatusContext","context":"ci/legacy","state":"SUCCESS","targetUrl":"https://ci.test/1"},
                    {"__typename":"CheckRun","name":"Lint","status":"COMPLETED","conclusion":"SKIPPED","detailsUrl":"https://github.com/o/r/actions/runs/13/job/24"}
                ]
            }
        ]"#;
        let result = Ok(ok_output(0, stdout, ""));

        let statuses =
            GithubChecksAdapter::parse_open_pr_statuses(&result).expect("parse should succeed");

        assert_eq!(statuses.len(), 2);
        let first = &statuses[0];
        assert_eq!(first.report.state, CiChecksState::Failed);
        assert_eq!(first.report.failed_checks[0].name, "Rust Test");
        assert_eq!(
            first.report.failed_checks[0].identity.as_deref(),
            Some("run:11/job:22")
        );
        assert!(first.report.has_pending);
        assert_eq!(first.mergeable, PrMergeability::Conflicting);
        assert_eq!(first.pr.head_sha.as_deref(), Some("aaa"));
        assert_eq!(first.pr.state, PullRequestState::Open);
        let second = &statuses[1];
        assert_eq!(second.report.state, CiChecksState::Healthy);
        assert_eq!(second.mergeable, PrMergeability::Mergeable);
    }

    #[test]
    fn open_pr_statuses_status_context_failure_and_empty_rollup() {
        let stdout = r#"[
            {
                "number":1,
                "title":"Legacy",
                "url":"https://github.com/o/r/pull/1",
                "state":"OPEN",
                "headRefName":"ajax/legacy",
                "headRefOid":"ccc",
                "mergeable":"CONFLICTING",
                "statusCheckRollup":[
                    {"context":"ci/legacy","state":"FAILURE","targetUrl":"https://ci.test/2"}
                ]
            },
            {
                "number":2,
                "title":"Quiet",
                "url":"https://github.com/o/r/pull/2",
                "state":"OPEN",
                "headRefName":"ajax/quiet",
                "headRefOid":"ddd",
                "mergeable":"UNKNOWN",
                "statusCheckRollup":[]
            }
        ]"#;
        let result = Ok(ok_output(0, stdout, ""));

        let statuses: Vec<OpenPrStatus> =
            GithubChecksAdapter::parse_open_pr_statuses(&result).expect("parse should succeed");

        let first = &statuses[0];
        assert_eq!(first.report.state, CiChecksState::Failed);
        assert_eq!(first.report.failed_checks[0].name, "ci/legacy");
        assert_eq!(
            first.report.failed_checks[0].link.as_deref(),
            Some("https://ci.test/2")
        );
        let second = &statuses[1];
        assert_eq!(second.report.state, CiChecksState::Unobservable);
        assert_eq!(second.mergeable, PrMergeability::Unknown);
    }

    #[test]
    fn open_pr_statuses_failures_are_errors() {
        let auth_failure = Ok(ok_output(1, "", "HTTP 401"));
        let error = GithubChecksAdapter::parse_open_pr_statuses(&auth_failure)
            .expect_err("nonzero exit should err");
        assert!(
            error.contains("HTTP 401"),
            "error should carry stderr: {error}"
        );

        let runner_error: Result<CommandOutput, CommandRunError> = Err(CommandRunError::TimedOut {
            program: "gh".to_string(),
            timeout: GH_PR_CHECKS_TIMEOUT,
        });
        assert!(GithubChecksAdapter::parse_open_pr_statuses(&runner_error).is_err());

        let not_json = Ok(ok_output(0, "not json", ""));
        let error = GithubChecksAdapter::parse_open_pr_statuses(&not_json)
            .expect_err("unparsable stdout should err");
        assert!(
            error.starts_with("unparsable gh pr list output"),
            "error should mark unparsable output: {error}"
        );
    }
}
