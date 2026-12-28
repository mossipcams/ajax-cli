# Keep a task live when work continues after its PR merges

## Approval status

- 2026-12-28: Matt approved the whole plan ("Build it").

## What happens today

- One merged PR with no open PR marks the task Merged (`runtime_refresh/ci_monitor.rs`, `reconcile_lifecycle_from_prs`).
- Merged is a dead end. `github_probe_is_retired` stops looking for PRs, `lifecycle.rs` has no way back to Active, and `is_open_chat_task` in `remediation.rs` leaves Merged tasks out of the chat fixes.
- So a second PR from the same task is never seen. It gets no PR link, no CI status, no automatic CI prompts and no merge button, and Create PR never appears.
- On the live server, five of seven merged tasks had later PRs that Ajax had not recorded (checked 2026-12-28).

## Change

1. **Reopen on new work.** After a chat turn ends, the existing git check already reads the worktree. If the task is Merged and has uncommitted changes to tracked files, or commits that are in neither the merged PR nor the default branch, move it to Active. This also catches work the agent already pushed. Switching branches without adding commits does not reopen it, and neither do untracked files alone, because agents leave their own.
2. **One new lifecycle reason, `NewWork`,** which allows Merged to Active and nothing else. Generic Merged to Active stays forbidden, and so do Cleanable, Removing and Removed.
3. **Don't merge it again straight away.** On reopening, store the highest merged PR number. The reconcile step then counts a PR as merged only if its number is higher. Without this, a task on the same branch would flip back at the next check.

4. **Offer Create PR again.** It is hidden today while any stored PR is merged. It should ignore merged PRs up to the stored number.

PR discovery, CI status, CI prompts and the merge button then work unchanged, because they already work for Active tasks.

## Not included

- No repair of tasks that are already Merged. They reopen on their next turn that leaves new work.
- A turn that only asks a question leaves the task Merged.
- No new screen, label or setting.
- No change to what Drop deletes. A reopened task asks for confirmation, as any active task does.

## Tests

- Merged with new commits on the same branch: reopens, and stays Active after the next reconcile.
- Merged with a new branch and an open PR: reopens and records that PR.
- The second PR merges: the task goes back to Merged.
- Merged with a clean turn: stays Merged.
- Cleanable, Removing and Removed never reopen.
- Real-agent walk at phone size: merge a PR, send another message, open a second PR, and check that it shows.

## Docs

`docs/architecture/task-operations.md` and `core-subsystems.md` (lifecycle and PR discovery).
