# Agent Routing and Delegation

The active agent owns investigation, engineering decisions, review, and final
verification. Delegation changes who performs a bounded task; it does not
transfer responsibility for the result.

## Starting a delegate

    ajax delegate spawn --kind implement --scope <path> --prompt "<work order>" --wait

| Kind | Use it for | Default |
|---|---|---|
| `investigate` | causes, code maps, checking a claim | read-only, in your worktree |
| `research` | documentation and outside facts | throwaway worktree |
| `implement` | any change to files | own worktree, needs `--scope` |
| `test` | writing tests, reproducing a failure | own worktree, needs `--scope` |
| `review` | a second read by a child that did not write the change | read-only, gets the diff |

State the outcome, acceptance criteria, checks to run, and when to stop. Ajax adds
the working rules and the report format. Keep one outcome per child, at most
about four files. Do not explore first to perfect the scope; delegate that.

For several children, give each the same `--group G`, leave out `--wait`, and end
the turn. Ajax sends one follow-up when the group finishes; read it with
`ajax delegate group status G`. Up to five children run at once per task, at most
three on the local model. The rest wait in the queue, which is normal.

To commit or open a pull request, use `--kind implement --isolation shared` and
ask for it in the prompt.

Use `--isolation sandbox` for browsing or for running untrusted code. The child gets its
own sandbox, without GitHub.

## What Ajax decides

- **Model.** Local first, then `deepseek` when the local server is down or failing,
  then `cursor` when both are unavailable. A busy local server only queues work.
  `--model` accepts `local`, `cursor`, `deepseek`, `codex`, `haiku`, or a model ID,
  and pins the route: Ajax never swaps a named model. Name one only when the user
  asks. Unclear or risky work uses the same order; give risky work a stronger review
  instead. The list lives in `crates/ajax-web/src/slices/delegate_runs/routes.rs`;
  do not copy it.
- **Failures.** A provider error is tried once more on the same route, then on the
  next one, resuming partial edits. A route that is out of quota or signed out is
  skipped for 15 minutes. A run that hits its time budget is not repeated. The budget
  is 45 minutes by default, and never less than that on the local model.
- **Checks.** Each result carries `problems`: no report, no verification, failed
  verification, edits outside the scope, no changes, or git rules broken. A child may
  report a check as `known_fail: <reason>` when it already failed before the change, a
  tool is missing, or it was meant to fail. Check that claim yourself. A complete
  report with one also needs a passing check.

`ajax delegate routes` shows which models are available and how busy the local one is.

## Acceptance and review

Before accepting delegated work, the active agent must:

1. Inspect the actual delta.
2. Confirm it stayed within the allowed scope.
3. Check it against the acceptance criteria.
4. Confirm the reported verification was relevant and passed.
5. Run additional focused validation when needed.
6. Reject with `ajax delegate discard <run>`. Never use git reset, checkout or clean for it.

An empty diff with a success claim is a failure. A delegate report is evidence,
not approval.

Read a worktree child's change with `git diff <base_commit> refs/ajax/delegate/<run>`,
then accept it with `ajax delegate apply <run>`. Apply refuses edits outside the
scope unless you pass `--allow-out-of-scope`. If the work is close, use
`ajax delegate retry <run> --prompt "<each finding>"`; it starts from the rejected
result and starts over in the same order, or stays on the model you named. One
retry is allowed. After applying, run the full verification gate once. For risky
changes, start a `--kind review --review <run>` child before accepting.

When the user asks to create a PR, a delegate runs the repository's
local verification gate, then always runs `scripts/gh-pr-create` (never raw
`gh pr create`). The script commits dirty worktrees, pushes the current branch,
derives a CI-valid title from `type/scope/description` branch names, creates or
reopens the PR, strips Cursor footer / co-author lines from the body, and
prints the URL; the orchestrator reports that URL after reviewing the delta.
A commit or pull-request request implies running the local gate and `scripts/gh-pr-create`.
