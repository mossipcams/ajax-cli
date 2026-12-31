use ajax_core::registry::DelegateAccess;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Investigate,
    Research,
    Implement,
    Test,
    Review,
}

impl Kind {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "investigate" => Some(Self::Investigate),
            "research" => Some(Self::Research),
            "implement" => Some(Self::Implement),
            "test" => Some(Self::Test),
            "review" => Some(Self::Review),
            _ => None,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Investigate => "investigate",
            Self::Research => "research",
            Self::Implement => "implement",
            Self::Test => "test",
            Self::Review => "review",
        }
    }

    pub(crate) fn access(self) -> DelegateAccess {
        match self {
            Self::Investigate | Self::Review => DelegateAccess::ReadOnly,
            Self::Research | Self::Implement | Self::Test => DelegateAccess::Write,
        }
    }

    pub(crate) fn isolation(self) -> &'static str {
        match self {
            Self::Investigate | Self::Review => super::isolation::SHARED,
            Self::Research | Self::Implement | Self::Test => super::isolation::WORKTREE,
        }
    }

    pub(crate) fn needs_scope(self) -> bool {
        matches!(self, Self::Implement | Self::Test)
    }

    pub(crate) fn writes(self) -> bool {
        matches!(self, Self::Implement | Self::Test)
    }
}

pub(super) const DEFAULT_BUDGET_SECONDS: u64 = 2700;
pub(super) const REPORT_MARKER: &str = "AJAX REPORT";
const REVIEW_DIFF_LIMIT: usize = 60_000;

pub(super) struct WorkOrder<'a> {
    pub kind: Kind,
    pub task: &'a str,
    pub scope: &'a [String],
    pub local: bool,
    pub not_seeded: &'a [String],
    pub review_diff: Option<&'a str>,
}

pub(super) fn compose(order: &WorkOrder<'_>) -> String {
    let mut sections: Vec<String> = Vec::new();
    sections.push(
        "You are the selected worker for one delegated task. Do the work yourself in this session: never start subagents, native Task tools or `ajax delegate`, even if repository instructions say to delegate. Never merge, rebase, force-push or touch the git stash. Never switch branches unless the task below names the branch, and never to main, master or ajax/*. Commit, push or open a pull request only if the task below asks for it."
            .to_string(),
    );
    sections.push(format!("Task:\n{}", order.task));
    if order.kind.writes() && !order.scope.is_empty() {
        let mut scope = String::from("Edit only:");
        for entry in order.scope {
            scope.push_str(&format!("\n- {entry}"));
        }
        scope.push_str("\nStop and report BLOCKED if the task needs changes elsewhere.");
        sections.push(scope);
    }
    let kind_section = match order.kind {
        Kind::Investigate => "Do not change files. Answer with evidence: file:line references and what you observed. Say what you could not confirm.",
        Kind::Research => "Do not change repository files; nothing you write here is kept. Cite the source of each finding.",
        Kind::Implement => "Run the checks that cover your change. Do not run the full repository gate; the parent does.",
        Kind::Test => "Add or run the tests the task names. Never weaken an existing assertion. Report exact failures.",
        Kind::Review => "Do not change files. Look for real defects: wrong behaviour, lost data, missed callers, weakened tests or checks. For each, give file:line and the input that triggers it. Say so plainly if you find none.",
    };
    sections.push(kind_section.to_string());
    if let Some(diff) = order.review_diff {
        if diff.is_empty() {
            sections.push("Change under review: no changes found.".to_string());
        } else if diff.len() > REVIEW_DIFF_LIMIT {
            let mut cut = REVIEW_DIFF_LIMIT;
            while cut > 0 && !diff.is_char_boundary(cut) {
                cut -= 1;
            }
            sections.push(format!(
                "Change under review:\n```diff\n{}\n```\n[diff cut at 60000 bytes; read the files for the rest]",
                &diff[..cut]
            ));
        } else {
            sections.push(format!("Change under review:\n```diff\n{diff}\n```"));
        }
    }
    if !order.not_seeded.is_empty() {
        sections.push(format!(
            "These untracked files were left out of your copy: {}",
            order.not_seeded.join(", ")
        ));
    }
    if order.local {
        sections.push(
            "Aim for about 80 tool calls. If you are not close to done by then, leave the files consistent and report BLOCKED with what remains."
                .to_string(),
        );
    }
    sections.push(
        "End with one final message in exactly this shape:\nAJAX REPORT\nSTATUS: COMPLETE | BLOCKED | FAILED\nVERIFIED: <command> -> pass | fail | known_fail: <reason> | skipped\nUse known_fail only when the check already failed before your change, a tool is missing, or it was meant to fail.\n<the result, in as few lines as it needs>\nUse one VERIFIED line per command you ran, or VERIFIED: NONE."
            .to_string(),
    );
    sections.join("\n\n")
}

pub(super) fn attempt_marker(attempt: usize) -> String {
    format!("Ajax attempt {attempt}:")
}

pub(super) fn resume_note(attempt: usize, reason: &str) -> String {
    format!(
        "{} the previous attempt stopped ({reason}). Its partial edits may still be here. Inspect them, keep what is good, and finish the task.",
        attempt_marker(attempt)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_access_and_isolation() {
        assert_eq!(Kind::Investigate.access(), DelegateAccess::ReadOnly);
        assert_eq!(Kind::Review.access(), DelegateAccess::ReadOnly);
        assert_eq!(Kind::Research.access(), DelegateAccess::Write);
        assert_eq!(Kind::Implement.access(), DelegateAccess::Write);
        assert_eq!(Kind::Test.access(), DelegateAccess::Write);
        assert_eq!(
            Kind::Investigate.isolation(),
            super::super::isolation::SHARED
        );
        assert_eq!(Kind::Review.isolation(), super::super::isolation::SHARED);
        assert_eq!(
            Kind::Research.isolation(),
            super::super::isolation::WORKTREE
        );
        assert_eq!(
            Kind::Implement.isolation(),
            super::super::isolation::WORKTREE
        );
        assert_eq!(Kind::Test.isolation(), super::super::isolation::WORKTREE);
        assert!(Kind::Implement.needs_scope());
        assert!(Kind::Test.needs_scope());
        assert!(!Kind::Investigate.needs_scope());
        assert!(!Kind::Research.needs_scope());
        assert!(!Kind::Review.needs_scope());
        assert!(Kind::Implement.writes());
        assert!(Kind::Test.writes());
        assert!(!Kind::Investigate.writes());
        assert!(!Kind::Research.writes());
        assert!(!Kind::Review.writes());
        assert_eq!(Kind::parse("implement"), Some(Kind::Implement));
        assert_eq!(Kind::parse("REVIEW"), Some(Kind::Review));
        assert_eq!(Kind::parse("nope"), None);
        assert_eq!(Kind::Implement.as_str(), "implement");
        assert_eq!(Kind::Review.as_str(), "review");
    }

    #[test]
    fn compose_implement_lists_scope_and_report_last() {
        let scope = vec!["src/a.rs".to_string(), "src/b.rs".to_string()];
        let order = WorkOrder {
            kind: Kind::Implement,
            task: "Fix the thing",
            scope: &scope,
            local: false,
            not_seeded: &[],
            review_diff: None,
        };
        let text = compose(&order);
        assert!(text.contains("Edit only:\n- src/a.rs\n- src/b.rs"));
        assert!(text.contains("Stop and report BLOCKED if the task needs changes elsewhere."));
        assert!(text.contains("Task:\nFix the thing"));
        let report_at = text.rfind("End with one final message").unwrap();
        assert!(text[report_at..].contains(REPORT_MARKER));
        assert!(text[report_at..]
            .contains("Use one VERIFIED line per command you ran, or VERIFIED: NONE."));
        assert!(text.ends_with("or VERIFIED: NONE."));
        assert!(!text.contains("Change under review"));
        assert!(text.contains("Never switch branches unless the task below names the branch, and never to main, master or ajax/*."));
        assert!(
            text.contains("VERIFIED: <command> -> pass | fail | known_fail: <reason> | skipped")
        );
        assert!(text.contains("Use known_fail only when the check already failed before your change, a tool is missing, or it was meant to fail."));
    }

    #[test]
    fn compose_review_embeds_and_cuts_long_multibyte_diff() {
        let order = WorkOrder {
            kind: Kind::Review,
            task: "Review it",
            scope: &[],
            local: false,
            not_seeded: &[],
            review_diff: Some("diff body"),
        };
        let text = compose(&order);
        assert!(text.contains("Change under review:\n```diff\ndiff body\n```"));

        let long = "é".repeat(REVIEW_DIFF_LIMIT + 100);
        let order = WorkOrder {
            kind: Kind::Review,
            task: "Review it",
            scope: &[],
            local: false,
            not_seeded: &[],
            review_diff: Some(&long),
        };
        let text = compose(&order);
        assert!(text.contains("[diff cut at 60000 bytes; read the files for the rest]"));
        assert!(text.len() < long.len() + 500);
        let empty = WorkOrder {
            kind: Kind::Review,
            task: "Review it",
            scope: &[],
            local: false,
            not_seeded: &[],
            review_diff: Some(""),
        };
        assert!(compose(&empty).contains("Change under review: no changes found."));
    }

    #[test]
    fn compose_investigate_has_no_edit_only() {
        let order = WorkOrder {
            kind: Kind::Investigate,
            task: "Look",
            scope: &["src/a.rs".to_string()],
            local: false,
            not_seeded: &[],
            review_diff: None,
        };
        let text = compose(&order);
        assert!(!text.contains("Edit only"));
        assert!(text.contains("Do not change files. Answer with evidence"));
    }

    #[test]
    fn marker_in_resume_note() {
        assert_eq!(attempt_marker(2), "Ajax attempt 2:");
        let note = resume_note(3, "timeout");
        assert!(note.contains(&attempt_marker(3)));
        assert!(note.contains("(timeout)"));
    }
}
