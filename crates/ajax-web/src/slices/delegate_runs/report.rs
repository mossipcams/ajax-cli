use super::work_order::{Kind, REPORT_MARKER};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(super) struct Check {
    pub command: String,
    pub result: String,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(super) struct Report {
    pub status: String,
    pub verified: Vec<Check>,
    pub text: String,
}

fn undecorate(line: &str) -> &str {
    line.trim_matches(|c| matches!(c, '*' | '#' | '`' | ' '))
}

pub(super) fn parse(message: &str) -> Option<Report> {
    let lines: Vec<&str> = message.lines().collect();
    let marker_index = lines
        .iter()
        .rposition(|line| undecorate(line) == REPORT_MARKER)?;
    let mut status: Option<String> = None;
    let mut verified: Vec<Check> = Vec::new();
    let mut text_lines: Vec<&str> = Vec::new();
    for line in &lines[marker_index + 1..] {
        let cleaned = undecorate(line);
        if let Some(value) = cleaned.strip_prefix("STATUS:") {
            if status.is_none() {
                status = Some(value.trim().to_string());
            }
            continue;
        }
        if let Some(value) = cleaned.strip_prefix("VERIFIED:") {
            let value = value.trim();
            if value.eq_ignore_ascii_case("NONE") {
                continue;
            }
            let (command, result) = match value.rsplit_once("->") {
                Some((before, after)) => {
                    let after = after.trim();
                    let (word, rest) = after
                        .split_once(|c: char| c == ':' || c.is_whitespace())
                        .unwrap_or((after, ""));
                    let word = word.to_lowercase();
                    let colon = after.as_bytes().get(word.len()) == Some(&b':');
                    let result = if word == "known_fail" && colon {
                        let reason = rest.trim();
                        if reason.is_empty() {
                            "fail".to_string()
                        } else {
                            format!("known_fail: {reason}")
                        }
                    } else if word == "known_fail"
                        || (!colon && matches!(word.as_str(), "pass" | "fail" | "skipped"))
                    {
                        if word == "known_fail" {
                            "fail".to_string()
                        } else {
                            word
                        }
                    } else {
                        "unknown".to_string()
                    };
                    (before.trim().to_string(), result)
                }
                None => (value.to_string(), "unknown".to_string()),
            };
            verified.push(Check { command, result });
            continue;
        }
        text_lines.push(line);
    }
    let status = status?;
    if !matches!(status.as_str(), "COMPLETE" | "BLOCKED" | "FAILED") {
        return None;
    }
    Some(Report {
        status,
        verified,
        text: text_lines.join("\n").trim().to_string(),
    })
}

fn normalize_scope(entry: &str) -> String {
    let mut entry = entry;
    if let Some(stripped) = entry.strip_prefix("./") {
        entry = stripped;
    }
    if let Some(stripped) = entry.strip_suffix("/**") {
        entry = stripped;
    } else if let Some(stripped) = entry.strip_suffix("/*") {
        entry = stripped;
    } else if let Some(stripped) = entry.strip_suffix('/') {
        entry = stripped;
    }
    entry.to_string()
}

fn in_scope(file: &str, scope: &[String]) -> bool {
    if scope.is_empty() {
        return true;
    }
    let file = file.strip_prefix("./").unwrap_or(file);
    scope.iter().any(|entry| {
        let normalized = normalize_scope(entry);
        if normalized.is_empty() || normalized == "." {
            return true;
        }
        file == normalized || file.starts_with(&format!("{normalized}/"))
    })
}

pub(super) fn out_of_scope(files: &[String], scope: &[String]) -> Vec<String> {
    files
        .iter()
        .filter(|file| !in_scope(file, scope))
        .cloned()
        .collect()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct GitState {
    pub branch: Option<String>,
    pub stash: String,
    pub head: Option<String>,
}

pub(super) struct Outcome<'a> {
    pub kind: Kind,
    pub report: Option<&'a Report>,
    pub files: &'a [String],
    pub scope: &'a [String],
    pub before: &'a GitState,
    pub after: &'a GitState,
    pub history_kept: bool,
}

fn is_known_fail(check: &Check) -> bool {
    match check.result.strip_prefix("known_fail:") {
        Some(reason) => !reason.trim().is_empty(),
        None => false,
    }
}

pub(super) fn problems(outcome: &Outcome<'_>) -> Vec<String> {
    let mut problems: Vec<String> = Vec::new();
    if let Some(report) = outcome.report {
        if report.status != "COMPLETE" {
            problems.push(format!("reported {}", report.status));
        }
        if outcome.kind.writes()
            && report.status == "COMPLETE"
            && !report.verified.iter().any(|check| {
                check.result == "pass" || check.result == "fail" || is_known_fail(check)
            })
        {
            problems.push("claims complete without verification".to_string());
        }
        for check in &report.verified {
            if check.result == "fail" {
                problems.push(format!("verification failed: {}", check.command));
            }
        }
        if report.status == "COMPLETE"
            && report.verified.iter().any(is_known_fail)
            && !report.verified.iter().any(|check| check.result == "pass")
        {
            problems.push("known failure without a passing check".to_string());
        }
        if outcome.kind == Kind::Implement
            && report.status == "COMPLETE"
            && outcome.files.is_empty()
        {
            problems.push("claims complete but changed no files".to_string());
        }
    } else {
        problems.push("no structured report".to_string());
    }
    if outcome.kind.writes() {
        let outside = out_of_scope(outcome.files, outcome.scope);
        if !outside.is_empty() {
            problems.push(format!("outside scope: {}", outside.join(", ")));
        }
    }
    if outcome.before.stash != outcome.after.stash {
        problems.push("the shared git stash changed during the run".to_string());
    }
    if outcome.before.branch != outcome.after.branch {
        problems.push("the branch changed during the run".to_string());
    }
    if !outcome.history_kept {
        problems.push("history was rewritten during the run".to_string());
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(status: &str, verified: Vec<Check>, text: &str) -> Report {
        Report {
            status: status.to_string(),
            verified,
            text: text.to_string(),
        }
    }

    fn state() -> GitState {
        GitState {
            branch: Some("main".to_string()),
            stash: "stash-1".to_string(),
            head: Some("abc".to_string()),
        }
    }

    fn outcome<'a>(
        kind: Kind,
        report: Option<&'a Report>,
        files: &'a [String],
        scope: &'a [String],
    ) -> Outcome<'a> {
        let before: &'a GitState = Box::leak(Box::new(state()));
        let after: &'a GitState = Box::leak(Box::new(state()));
        Outcome {
            kind,
            report,
            files,
            scope,
            before,
            after,
            history_kept: true,
        }
    }

    #[test]
    fn parse_plain() {
        let parsed =
            parse("hello\nAJAX REPORT\nSTATUS: COMPLETE\nVERIFIED: cargo test -> pass\nAll good.")
                .unwrap();
        assert_eq!(parsed.status, "COMPLETE");
        assert_eq!(
            parsed.verified,
            vec![Check {
                command: "cargo test".to_string(),
                result: "pass".to_string()
            }]
        );
        assert_eq!(parsed.text, "All good.");
    }

    #[test]
    fn parse_decorated_marker_and_verified_none() {
        let parsed =
            parse("**AJAX REPORT**\nSTATUS: BLOCKED\nVERIFIED: NONE\nStill working.").unwrap();
        assert_eq!(parsed.status, "BLOCKED");
        assert!(parsed.verified.is_empty());
        assert_eq!(parsed.text, "Still working.");
    }

    #[test]
    fn parse_marker_missing_and_bad_status() {
        assert_eq!(parse("STATUS: COMPLETE\nno marker"), None);
        assert_eq!(parse("AJAX REPORT\nSTATUS: DONE"), None);
        assert_eq!(parse("AJAX REPORT\nno status"), None);
    }

    #[test]
    fn parse_last_marker_wins() {
        let parsed = parse(
            "AJAX REPORT\nSTATUS: FAILED\nVERIFIED: x -> fail\nold\nAJAX REPORT\nSTATUS: COMPLETE\nVERIFIED: y -> skipped\nnew",
        )
        .unwrap();
        assert_eq!(parsed.status, "COMPLETE");
        assert_eq!(parsed.verified.len(), 1);
        assert_eq!(parsed.verified[0].command, "y");
        assert_eq!(parsed.verified[0].result, "skipped");
        assert_eq!(parsed.text, "new");
    }

    #[test]
    fn parse_unknown_result() {
        let parsed =
            parse("AJAX REPORT\nSTATUS: COMPLETE\nVERIFIED: cargo test -> weird\ntext").unwrap();
        assert_eq!(parsed.verified[0].result, "unknown");
        let parsed =
            parse("AJAX REPORT\nSTATUS: COMPLETE\nVERIFIED: cargo test -> PASS extra").unwrap();
        assert_eq!(parsed.verified[0].result, "pass");
    }

    #[test]
    fn in_scope_cases() {
        assert!(in_scope("src/a", &[]));
        assert!(in_scope("src/a", &["src".to_string()]));
        assert!(in_scope("src/a.rs", &["src/a.rs".to_string()]));
        assert!(!in_scope("src/a", &["src/ab.rs".to_string()]));
        assert!(in_scope("src/a", &["src/**".to_string()]));
        assert!(in_scope("src/a", &["src/*".to_string()]));
        assert!(in_scope("src/a", &["src/".to_string()]));
        assert!(in_scope("src/a", &["./src".to_string()]));
        assert!(in_scope("anything", &[".".to_string()]));
        assert!(in_scope("anything", &["".to_string()]));
        assert!(!in_scope("other/a", &["src".to_string()]));
        assert_eq!(
            out_of_scope(
                &["src/a".to_string(), "other/b".to_string()],
                &["src".to_string()]
            ),
            vec!["other/b".to_string()]
        );
    }

    #[test]
    fn problems_missing_report() {
        let files: Vec<String> = vec!["src/a.rs".to_string()];
        let scope: Vec<String> = vec!["src".to_string()];
        assert_eq!(
            problems(&outcome(Kind::Implement, None, &files, &scope)),
            vec!["no structured report"]
        );
    }

    #[test]
    fn problems_not_complete() {
        let r = report("BLOCKED", vec![], "stuck");
        let files: Vec<String> = vec![];
        let scope: Vec<String> = vec![];
        assert_eq!(
            problems(&outcome(Kind::Investigate, Some(&r), &files, &scope)),
            vec!["reported BLOCKED"]
        );
    }

    #[test]
    fn problems_without_verification() {
        let r = report("COMPLETE", vec![], "done");
        let files = vec!["src/a.rs".to_string()];
        let scope = vec!["src".to_string()];
        assert_eq!(
            problems(&outcome(Kind::Implement, Some(&r), &files, &scope)),
            vec!["claims complete without verification"]
        );
    }

    #[test]
    fn problems_failed_verification() {
        let r = report(
            "COMPLETE",
            vec![Check {
                command: "cargo test".to_string(),
                result: "fail".to_string(),
            }],
            "failed",
        );
        let files = vec!["src/a.rs".to_string()];
        let scope = vec!["src".to_string()];
        assert_eq!(
            problems(&outcome(Kind::Implement, Some(&r), &files, &scope)),
            vec!["verification failed: cargo test"]
        );
    }

    #[test]
    fn problems_implement_no_files() {
        let r = report(
            "COMPLETE",
            vec![Check {
                command: "cargo test".to_string(),
                result: "pass".to_string(),
            }],
            "done",
        );
        let files: Vec<String> = vec![];
        let scope: Vec<String> = vec!["src".to_string()];
        assert_eq!(
            problems(&outcome(Kind::Implement, Some(&r), &files, &scope)),
            vec!["claims complete but changed no files"]
        );
    }

    #[test]
    fn problems_outside_scope() {
        let r = report(
            "COMPLETE",
            vec![Check {
                command: "cargo test".to_string(),
                result: "pass".to_string(),
            }],
            "done",
        );
        let files = vec!["other/b".to_string()];
        let scope = vec!["src".to_string()];
        assert_eq!(
            problems(&outcome(Kind::Test, Some(&r), &files, &scope)),
            vec!["outside scope: other/b"]
        );
    }

    #[test]
    fn problems_stash_branch_history() {
        let r = report("COMPLETE", vec![], "ok");
        let files: Vec<String> = vec![];
        let scope: Vec<String> = vec![];

        let mut after = state();
        after.stash = "stash-2".to_string();
        let before = state();
        let outcome = Outcome {
            kind: Kind::Investigate,
            report: Some(&r),
            files: &files,
            scope: &scope,
            before: &before,
            after: &after,
            history_kept: true,
        };
        assert_eq!(
            problems(&outcome),
            vec!["the shared git stash changed during the run"]
        );

        let mut after = state();
        after.branch = Some("other".to_string());
        let outcome = Outcome {
            kind: Kind::Investigate,
            report: Some(&r),
            files: &files,
            scope: &scope,
            before: &before,
            after: &after,
            history_kept: true,
        };
        assert_eq!(
            problems(&outcome),
            vec!["the branch changed during the run"]
        );

        let outcome = Outcome {
            kind: Kind::Investigate,
            report: Some(&r),
            files: &files,
            scope: &scope,
            before: &before,
            after: &after,
            history_kept: false,
        };
        assert_eq!(
            problems(&outcome),
            vec![
                "the branch changed during the run",
                "history was rewritten during the run"
            ]
        );
    }

    #[test]
    fn parse_known_fail_keeps_reason_and_without_reason_is_fail() {
        let parsed = parse(
            "AJAX REPORT\nSTATUS: COMPLETE\nVERIFIED: cargo test -> known_fail: pre-existing failure\nVERIFIED: make check -> known_fail:\nVERIFIED: make other -> known_fail\ntext",
        )
        .unwrap();
        assert_eq!(
            parsed.verified[0].result,
            "known_fail: pre-existing failure"
        );
        assert_eq!(parsed.verified[1].result, "fail");
        assert_eq!(parsed.verified[2].result, "fail");
    }

    #[test]
    fn parse_result_with_wide_character_does_not_panic() {
        let parsed = parse(
            "AJAX REPORT\nSTATUS: COMPLETE\nVERIFIED: cargo test -> pass (12 — ok)\nVERIFIED: make -> KNOWN_FAIL: outil absent é\ntext",
        )
        .unwrap();
        assert_eq!(parsed.verified[0].result, "pass");
        assert_eq!(parsed.verified[1].result, "known_fail: outil absent é");
    }

    #[test]
    fn problems_known_fail_without_pass() {
        let r = report(
            "COMPLETE",
            vec![Check {
                command: "cargo test".to_string(),
                result: "known_fail: pre-existing failure".to_string(),
            }],
            "done",
        );
        let files = vec!["src/a.rs".to_string()];
        let scope = vec!["src".to_string()];
        assert_eq!(
            problems(&outcome(Kind::Implement, Some(&r), &files, &scope)),
            vec!["known failure without a passing check"]
        );
    }

    #[test]
    fn problems_known_fail_with_pass_is_clean() {
        let r = report(
            "COMPLETE",
            vec![
                Check {
                    command: "cargo test".to_string(),
                    result: "known_fail: pre-existing failure".to_string(),
                },
                Check {
                    command: "cargo clippy".to_string(),
                    result: "pass".to_string(),
                },
            ],
            "done",
        );
        let files = vec!["src/a.rs".to_string()];
        let scope = vec!["src".to_string()];
        assert!(problems(&outcome(Kind::Implement, Some(&r), &files, &scope)).is_empty());
    }

    #[test]
    fn problems_clean() {
        let r = report(
            "COMPLETE",
            vec![Check {
                command: "cargo test".to_string(),
                result: "pass".to_string(),
            }],
            "done",
        );
        let files = vec!["src/a.rs".to_string()];
        let scope = vec!["src".to_string()];
        assert!(problems(&outcome(Kind::Implement, Some(&r), &files, &scope)).is_empty());
    }
}
