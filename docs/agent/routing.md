# Agent Routing and Delegation

Read this document only when work will be delegated.

The active agent owns investigation, engineering decisions, review, and final
verification. Delegation changes who performs a bounded task; it does not
transfer responsibility for the result.

## Model routing

Always use the `model-router` skill for implementation writes. Do not spawn
native harness subagents (Cursor Task, best-of-n, Claude/Codex task children,
or pstack explorers) instead of the router. It emits one `EXECUTION` decision
(agent, model, risk, scope, verify, fallback), then execute and verify. Skip
it only for pure Q&A or exploration with no file changes, or when the user
explicitly approved a parent-local bypass for this request. Without that
approval the orchestrator plans and does not implement.

Do not duplicate provider model rankings or exact model IDs in repository
documentation; the router registry is their source of truth.

Ajax Model Router owns:

- executor, model, risk, scope, verification expectation, and fallback;
- exact provider model IDs;
- timeouts, cancellation, pre-dispatch snapshots, and post-dispatch deltas;
- write-scope enforcement and structured delegate reports;
- verification artifacts, parent review bundles, and safe restoration of
  rejected delegate changes.

It does not own engineering playbook or architecture decisions.

Delegate dispatch transport is acpx ACP (one client for cursor, codex, and
pi); install `acpx` and keep it on `PATH`. Do not substitute native Cursor
Task or other same-harness subagents for acpx dispatch. A Cursor acpx
session must not spawn Task children.

If a requested target or model is unavailable, stop and report the constraint.
Do not silently substitute another provider or model.

Harness-specific workflows are optional local capabilities. They must not
override this repository contract or become requirements for other harnesses.

## Work orders

Every delegated task must state:

- one bounded task;
- allowed files or write scope;
- observable acceptance criteria;
- relevant verification;
- explicit stop conditions.

Do not pre-explore the repository to perfect scope or gather implementation
context. State outcome, acceptance criteria, and a bounded `SCOPE` on
`EXECUTION`; the delegate investigates inside that scope. If `SCOPE` is wrong,
the delegate stops and you emit a new `EXECUTION` — do not explore to fix scope
first. Do not delegate a vague request without outcome and acceptance.

## Fan out inside an Ajax task

For independent write slices, open a group (`ajax delegate group open --title T`)
and spawn each slice without `--wait`:
`ajax delegate spawn --group G --isolation worktree --scope <paths> --prompt-file <file>`,
running on Pi and the local model by default. Leave out `--harness` and
`--model`; use a remote model only when the user asks for one or the local
model is down. Scopes must not overlap; read-only investigations use
`--access read-only` instead. Then end the turn: Ajax sends one follow-up when
the group finishes. Up to 5 children run at once per task, at most three of them
on the local model; the rest wait in the queue. Children run focused checks
for their own scope only; the parent runs the full verification gate once,
after applying. A finished child's worktree is removed automatically. Review
its result with `git diff <base_commit> refs/ajax/delegate/<run_id>` (`ajax
delegate status <run_id>` prints `base_commit`). After the follow-up, review
each child's result, then run `ajax delegate apply <run_id>` per accepted run
and resolve any reported conflict.

## Acceptance and review

Before accepting delegated work, the active agent must:

1. Inspect the actual delta.
2. Confirm it stayed within the allowed scope.
3. Check it against the acceptance criteria.
4. Confirm the reported verification was relevant and passed.
5. Run additional focused validation when needed.
6. Reject or safely restore unrelated, incomplete, or unsupported changes.

An empty diff with a success claim is a failure. A delegate report is evidence,
not approval.

When the user asks to create a PR, the selected delegate runs the repository's
local verification gate, then always runs `scripts/gh-pr-create` (never raw
`gh pr create`). The script commits dirty worktrees, pushes the current branch,
derives a CI-valid title from `type/scope/description` branch names, creates or
reopens the PR, strips Cursor footer / co-author lines from the body, and
prints the URL; the orchestrator reports that URL after reviewing the delta.
A commit or pull-request request implies running the local gate and `scripts/gh-pr-create`.
