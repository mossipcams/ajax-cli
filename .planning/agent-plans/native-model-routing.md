# Native model routing

Move model routing, dispatch, retries, fallback and result checks from the
`ajax-model-router` scripts into Ajax's existing delegate backend
(`crates/ajax-web/src/slices/delegate_runs`). The `model-router` skill becomes
short guidance on when and how to delegate.

## Approval status

- 2026-12-30: Matt asked for the plan and the implementation in one request.
- Not approved, so not changed: the limit of three local children per parent
  task (pinned by `local_cap_is_per_parent_task`), and any new database column.

## What exists today

| Concern | Owner today | Owner after |
|---|---|---|
| Child session, transcript, approvals, sandbox | Ajax | Ajax |
| Queue, 5 per task, 3 local per task, scope overlap | Ajax | Ajax |
| Worktree isolation, result ref, 3-way apply, fan-in | Ajax | Ajax |
| Model registry and route order | `SKILL.md` table, `semantic/policy.py` | `delegate_runs/routes.rs` |
| Route health (15 min memory, live local check) | `route_health.py` | `delegate_runs/route_health.rs` |
| Fallback, provider retry, server-down resume | `lifecycle_hooks.py` | `delegate_runs/execute.rs` |
| Revise and escalate after a rejected round | skill text | `ajax delegate retry` |
| Prompt wrapper and report format | `SKILL.md`, `lifecycle_hooks.py` | `delegate_runs/work_order.rs` |
| Report and scope checks | `check-report`, `router_state.py` | `delegate_runs/report.rs` |
| Snapshot and restore on reject | `delegate-snapshot`, `delegate-delta` | worktree isolation, `ajax delegate discard` |
| Git guard (stash, branch, history) | `run_delegate.py` | `delegate_runs/report.rs` |
| Outcome log | `router-log` TSV | run row and `ajax.log` |
| Second transport (acpx) and Cursor ACP filter | `run_delegate.py`, `cursor_acp_filter.py` | removed |
| Classifier (GLiNER, already disabled) | `libexec/semantic` | removed |

## Interface

```text
ajax delegate spawn --kind {investigate,research,implement,test,review}
                    --prompt TEXT [--scope PATH]... [--group G] [--wait]
                    [--model NAME] [--review RUN]
ajax delegate retry RUN --prompt FINDINGS [--model NAME] [--wait]
ajax delegate discard RUN
ajax delegate routes
```

- `--kind` picks access, isolation, the prompt wrapper, the report format, the
  45 minute default budget and the checks. Explicit flags still win.
  `implement` and `test` need `--scope`.
- Without `--kind`, a spawn that names its harness behaves exactly as before.
  The current router always names one, so it keeps working until its own
  repository changes. A spawn that names neither harness nor model still starts
  on the local model, but now falls back when the local server is down.
- `--model` takes a registry name (`local`, `cursor`, `deepseek`, `codex`,
  `haiku`) or any model ID. Naming a model or harness pins the route: Ajax never
  substitutes another one.
- Output is compact by default: no prompt echo, one line per wait. `--full`
  prints the whole run.

## Routing rules (unchanged unless noted)

1. Local first. A busy local model means the child waits in the queue.
2. DeepSeek when the local server is down or failing, then Cursor when both are
   unavailable. Codex and Haiku only by name. Unclear or risky work uses the same
   order; risky work gets a stronger review instead.
3. Local health uses `/health`, checked when the child starts and every minute
   while it runs. Changed: the old one-token probe needs a free slot, so a busy
   server looked like a dead one and work moved to a remote model.
4. Transient provider error: one retry on the same route with partial edits
   kept, then the next route.
5. Quota, sign-in, rate limit or launch failure: next route, and skip the failed
   one for 15 minutes. A shared writer that already changed files stops instead.
6. Local server lost mid-run: the next route resumes the partial edits.
7. Budget exceeded: never rerun automatically. Automatic runs and runs with a
   kind get at least 45 minutes on the local model.
8. `retry` starts over in the same order (a named model stays named) and refuses
   a third round.
9. A check may be reported as `known_fail` with a reason. The parent checks that
   claim, and a complete report with one also needs a passing check.
10. A child may switch to a branch the task names, never to main, master or
    `ajax/*`. The switch is still listed in `problems`.

## State

No migration. Ajax-owned routing state lives under the `ajax` key of the
existing `routing_json`; checks live in `artifacts_json`; `parent_run_id`
(present, unused) links a retry to its first round.

## Non-goals

- A sidecar, classifier, new dependency or configurable route table.
- Web UI changes. Fallback shows in the child chat and in the run's fields.
- Issue #1854 (stale group notice).

## Steps

- [x] 1. Core git and store operations: seed untracked files (#1852), changed
      files, revert, requeue, base for shared writers.
- [x] 2. Pure policy: routes, work order, report checks.
- [x] 3. Spawn request: kind, pinned or automatic route, scope required.
- [x] 4. Drive loop: health, watchdog, fallback, resume, checks.
- [x] 5. `retry`, `discard`, `routes` verbs and out-of-scope apply refusal.
- [x] 6. Client: new flags and compact output.
- [x] 7. Docs: AGENTS.md, routing.md, web-session-behavior.md, architecture.md,
      README.md, pull-requests.md.
- [x] 8. Independent review and full `npm run verify`.
- [ ] 9. (started 2026-12-30 as Ajax task "shrink router to guidance")
      Router repository: delete the execution layer, shorten the skill.
      Merge only after the Ajax release with steps 1 to 6 is running.

## Capability check

Each row needs a named regression test before step 8 closes.

| Capability | Test |
|---|---|
| Local, then DeepSeek, then Cursor | `local_server_down_moves_an_auto_run_to_deepseek`, `deepseek_down_moves_an_auto_run_to_cursor` |
| Busy local model queues | `busy_local_model_queues_a_fourth_child`, `local_children_run_three_at_a_time` |
| Named model never substituted | `named_route_is_never_switched`, `named_local_run_fails_when_the_server_is_down`, `provider_retry_respects_pinned_harness` |
| Provider error retried once, then next route | `provider_error_is_retried_once_then_moves_on` |
| Quota or sign-in failure falls back and cools down | `quota_failure_cools_the_route_down`, `remark_inside_cooldown_does_not_extend_it`, `classify_table` |
| Shared writer with edits does not fall back on quota | `shared_writer_with_edits_does_not_switch_on_quota` |
| Server lost mid-run resumes on next route | `server_loss_mid_run_resumes_on_the_next_route` |
| Budget exceeded is not rerun | `budget_expiry_is_not_rerun`, `queued_run_enforces_its_budget_after_it_starts` |
| Third round refused | `third_round_is_refused` |
| Out-of-scope edits block apply | `out_of_scope_edits_block_apply` |
| Missing or failed verification is flagged | `problems_without_verification`, `problems_failed_verification` |
| Rejected shared edits can be restored | `discard_restores_shared_edits`, `discard_refuses_when_files_changed_since` |
| Read-only children stay read-only | `read_only_child_fails_closed_without_read_only_mode` (existing) |
| Restart does not send a work order twice | `restart_does_not_resend_a_resumed_work_order` |
| Spawn without `--kind` unchanged | `spawn_without_kind_sends_the_raw_prompt`, `unmanaged_run_is_not_rerouted` |

## Deviations

- #1919 was built against a local router checkout that predated
  ajax-model-router #17 (2026-12-27), so it shipped the older rules: Cursor as the
  first fallback and retries that swapped models. A follow-up on
  `fix/web/deepseek-before-cursor` restores the rules above.
- Fixed a bug that was already on `main`: a run that waited in the queue started
  without its deadline, so its budget was never enforced. One child ran 3 hours
  on a 45 minute budget.
- Health checks, retries and rerouting apply only to automatic runs and runs
  with a kind. A spawn that names its route and gives no kind keeps the old path.
- `discard` on a shared run refuses when files outside the scope changed, because
  the user or another child may own those edits.
- The current-change review diff leaves out likely secrets. The first version
  could have put an untracked `.env` in a reviewer's prompt.
- Children ran on Cursor from 8:50 PM Central on 2026-12-30, because a training
  run had shut the local model server down.

## Validation

Final code, 2026-12-30, Central time:

- `cargo nextest run --all-features`: 3,727 passed, 1 skipped.
- `cargo fmt --check`, `cargo check`, workspace clippy with `-D warnings`,
  `cargo test --doc`, `cargo doc` with `-D warnings`, `rust:fallow`: pass.
- `web:check`, `web:lint`, `web:sg`, `web:fallow`, `ci:verify`: pass. Web unit
  tests: 1,915 passed before the last Rust fixes; no web file changed.
- New delegate tests repeated 8 times: pass.
- Two independent reviews: 12 claims, 6 acted on.
- An earlier full run failed once in
  `deferred_activity_reports_apply_in_order_once_control_lane_frees`, which this
  work does not touch. The test reads the queue between Ajax applying a report
  and removing it. Passed 60 of 60 alone. Left unchanged.
- Not done: a live run of the new commands against a running Ajax server.
