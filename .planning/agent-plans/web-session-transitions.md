# Untangle the web_session core

Approval: PR 1 approved and merged as #1910 on 2026-12-30. PR 2 **approved** by
Matt on 2026-12-30. PR 3 is **not** approved yet.

Baseline: `ec7defdd` (same as `origin/main` on 2026-12-30).

## Problem

13 of the 45 production modules in `crates/ajax-web/src/slices/web_session`
form one import loop: `background_jobs`, `session_evidence`, `task_session`,
`_adopt`, `_answers`, `_commit`, `_directory`, `_exit`, `_outbound`,
`_replacement`, `_restart`, `_spawn`, `unsent_prompt`.

They share `TaskSessionState`, and each path that installs an agent resets its
own subset of the state:

| Path | `child_exit_reconciled = false` | `stop_deadline = None` |
| --- | --- | --- |
| First acquire (`finish_first_acquire`) | yes | no |
| Respawn / dead-slot replace (`install_replaced_client`) | yes | no |
| Harness switch (`reset_harness_context`) | **no** | no |
| Clear context (`clear_session_context`) | **no** | no |
| Shim adoption (`adopt`) | **no** | no |

`release_child` sets `child_exit_reconciled` to true, so a path that does not
reset it leaves the new agent marked as already dead.

### Defect A (#1908): crash after a switch or clear is not reported

Reproduced with temporary tests on a scratch copy, using `kill_host_for_test`:

| Agent killed | First acquire / Restart | Clear context / harness switch |
| --- | --- | --- |
| during a prompt | "ACP process exited", "Prompt p1 was interrupted ... not retried", transport error | transport error only |
| while idle | "ACP process exited" | nothing |

The ledger row is still marked interrupted, so the chat does not hang. This
breaks "reconciles an unexpected ACP child exit exactly once per child death" in
`docs/architecture/web-session-behavior.md`. Adoption has the same gap by
reading only; it was not reproduced.

### Defect B (#1909): an old Stop kills the new agent

With an agent that ignores Stop: send p1, Stop, then Clear context or Restart
agent within 3 seconds, then send p2. The leftover `stop_deadline` fires and the
new agent is force-restarted. After Clear context, p2 ends up interrupted. It
does not reproduce when the agent obeys Stop.

## Non-goals

- No change to task lifecycle, registry truth, wire protocol, or stored data.
- `refresh_runtime_substrate`, `TrainingPage.tsx`, `trainingFlowModel.ts`: untouched.
- No edits to existing tests or assertions.
- Fields nobody writes after construction (`qualified_handle`, `storage`,
  `ownership`) stay visible; hiding them prevents nothing.
- `prompts` and `unpersisted` stay visible to the slice:
  `transcript_backlog_tests.rs` writes them directly.
- `usage_deduper` and `stream_normalizer` keep their current per-path resets. A
  respawn resumes the same session, so the difference may be intended.

## PR 1: one install transition, fixes A and B (high risk, session)

- [x] File the two issues: #1908, #1909.
- [x] Add one `TaskSessionState` method that marks the agent live, clears
      `child_exit_reconciled` and clears `stop_deadline`. Use it at all four
      production `mark_live()` calls (`_spawn` x2, `_replacement`, `_adopt`).
- [x] Merge the duplicate `apply_spawn_capabilities`, and the duplicate
      `discard_slot_client` / `discard_unsaved_client`.
- [x] Regression tests, failing first: crash during a prompt and while idle,
      after a switch and after a clear; Stop then Clear, and Stop then Restart,
      with an agent that drops `session/cancel` (proxy script already in
      `stop_escalation_tests.rs`).

Files: `task_session.rs`, `task_session_spawn.rs`,
`task_session_replacement.rs`, `task_session_adopt.rs`, plus one new test file
and its `mod.rs` line. Over the 4-file local-model limit: dispatch the tests
separately from the fix.

## PR 2: break the loop, no behavior change (medium risk)

Correction: the loop is 18 modules, not 13. `delegate_runs` and
`ci_agent_delivery` are `web_session` modules declared with `#[path]`, so the
first count missed them. Through them the loop also takes in
`headless_dispatch`, `model_change` and `session_cleanup`.

Code moves only. `TaskSessionState` stays in `task_session.rs`, so existing test
imports keep working. One packet per line, each compiled and tested alone.

- [x] 2a. The storage-only delegate helpers (`has_active_runs`,
      `read_only_child`, child worktree cleanup) to a new
      `delegate_run_store.rs`.
- [x] 2b. `LiveActivitySlot` to `session_evidence`, `restart_agent` to
      `task_session_directory`, `STOP_GRACE` to `task_session_exit`.
- [x] 2c. Commands, `spawn_task_session`, `handle_command` and
      `DeferredActivityPending` to a new `task_session_actor.rs`.
- [x] 2d. `pump` and `release_finished_adopted_client` to a new
      `task_session_pump.rs`; then `pump` becomes a plain function so the
      import graph can see its callers.
- [x] 2e. `revive_child`, `resume_queued_after_release`,
      `submit_prompt_after_release` and `adds_new_prompt` from `_adopt` to
      `_restart`; `poll_background_jobs` to `_actor`.
- [x] 2f. The ledger/log commit methods from `_commit` to `task_session.rs`;
      `flush_unpersisted_backlog` to `_exit`.
- [x] 2g. Point the session core at `delegate_run_store` directly.
- [x] 2h. Test in `architecture_web_session.rs` that builds the import graph,
      including `#[path]` modules and names re-exported through `mod.rs`, and
      fails on any loop, plus a check that it does fail on a loop. Update the
      module table in `docs/architecture/web-cockpit.md`.

## PR 3: hide the lifecycle fields (medium risk)

- [ ] Move `child_exit_reconciled`, `suppress_exit_evidence` and `stop_deadline`
      out of `PromptQueue` into a type with private fields, next to `AgentSlot`.
      The only ways to change them are installed, releasing, released, exited
      and stop requested.
- [ ] Make `generation`, `holders`, `stored_loaded` and `last_released` private,
      with methods for the changes.
- [ ] Split `acquire` into "ensure an agent" and "add a holder", so
      `restart_child` and `revive_child` stop saving and restoring `holders`
      around it.

Stop after PR 2 if PR 3 turns out to need test edits, and ask.

## Validation

Each PR: focused tests, all of `cargo nextest run -p ajax-web`, clippy, and
`npm run verify:arch` locally; CI runs the rest, as
`docs/agent/pull-requests.md` says. For moves, also compare the moved lines
before and after.

PR 1 results (2026-12-30):

- The six new tests all failed before the fix, for the intended reasons.
- After the fix: `ajax-web` 1637 passed, 1 skipped. New tests plus
  `stop_escalation`, five repeats: passed. fmt, clippy, `verify:arch`: passed.
- Independent read-only review (Cursor): no findings.
- Not run locally: `npm run rust:fallow` (`cargo-fallow` not installed),
  `npm run web:smoke` (no browser code changed), the full workspace suite.

PR 2 results (2026-12-30):

- Every packet: clippy clean and all `ajax-web` tests passed before the next
  one started. One stop: an unused import between 2f and 2g, fixed by 2g.
- Final: `ajax-web` 1640 passed, 1 skipped.
- The new loop test fails on the source before this change and names all 18
  modules; it passes now.
- Line comparison with `main`: only imports, visibility, wrapping, and `self`
  to `state` in `pump` and `poll_background_jobs` changed.
- Independent read-only review (Cursor): no findings.
- `npm run rust:fallow` first failed in CI: four items no longer needed
  `pub(super)` after the moves. Now private, and the gate passes locally.
- Not run locally: `npm run web:smoke`, the full workspace suite.

## Open work that touches the same code

`backend-lightweight.md` S3 rewrites the actor's 50 ms tick. Do PR 2 first; S3
then changes only `_actor` and `_pump`.
