# Ajax owns child runs; the router stays pure policy

Status: phases 1–3 **approved and done** (2026-12-11, "Plan and implement"); 2a merged as
ajax-model-router#13; 2b done 2026-12-12. Phases 4–5 (swarm) **approved 2026-12-12**; open decisions below still unanswered.

## Problem

Ajax chat and the model router each run their own agent runtime (ACP client,
permissions, transcripts, crash recovery, sandbox). A router delegate is a process the
agent starts inside its sandbox, and Ajax only sees "a background shell exists"
(`web_session::background_jobs` process-tree probe). So Ajax can't watch, approve,
stop or alert on a child run.

## Split

- **Router (Python, `~/Projects/ajax-model-router`)**: harness/model choice, scope,
  verify, fallback chain, snapshots and deltas, report parsing, acceptance. Unchanged
  except how the `execute` stage launches the delegate.
- **Ajax (Rust)**: starts and stops child runs, sandboxing, permissions, transcripts,
  run state, alerts, concurrency, worktrees.
- **Agent**: `ajax delegate spawn …`, then reviews the result.

## Decisions

1. **Run table.** New `delegate_runs` table in the registry DB, added with
   `CREATE TABLE IF NOT EXISTS` from the same always-run hook as
   `ensure_agent_runs_columns`, so there's no `user_version` bump. One row per child: run_id, task_handle
   (parent task), parent_run_id (NULL = child of the task's primary chat), session_handle,
   harness, model, scope_json, routing_json, isolation, state
   (`queued|running|completed|failed|cancelled`), report_path, artifacts_json (final
   message, error), created/updated ms. Only children have rows. The primary run is the
   task's own chat session, which `agent_runs` already records.
2. **A child is a chat session.** Session handle `<parent qualified handle>~<run_id>`.
   It is acquired through `TaskSessionDirectory::acquire` and prompted with
   `submit_prompt`, which are the same launch, sandbox, transcript and permission paths
   as a task chat. `owned_session_handles` (the one place that decides sweep and prune
   ownership) adds the session handles of child rows whose parent task is owned.
   Activity reports for child handles are already a no-op
   (`record_task_activity_in_place` returns `Ok(false)` for unknown handles).
3. **Agent-facing API is a CLI over one token-scoped HTTP channel.**
   - Routes: `POST /api/delegate/{spawn,status,wait,send,cancel,list}`, served by a
     **dedicated loopback-only plain-HTTP listener** (`127.0.0.1`, port persisted in
     `web-delegate-port`, `SO_REUSEADDR`), not the web port. Auth is
     `Authorization: Bearer <token>`. The web port and browser middleware know nothing
     about delegates. This follows the SSH-agent relay precedent (loopback TCP reaches
     the host from sandboxes; macOS Unix sockets don't mount into OrbStack containers).
   - Token: HS256 JWT `{task: <qualified handle>}` signed with the server's persisted
     browser-session secret (`jsonwebtoken` is already a dependency). The server only
     acts on runs whose `task_handle` equals the token's task.
   - Chat launches of a **task** session get `AJAX_DELEGATE_URL` and
     `AJAX_DELEGATE_TOKEN` in the agent env. Child sessions get neither, and the server
     also rejects a spawn whose token task is a child handle, which keeps it to one level.
   - Client: one Python script, `ajax_delegate.py` in ajax-core adapters. It's
     installed in the agent image as `/usr/local/bin/ajax`, which only knows the
     `delegate` verb (the image has no Ajax binary). The host `ajax delegate …`
     subcommand runs the same embedded script with `python3`, so there's one
     implementation. The image tag hash covers the script.
   - Limits: one running child per task in `shared` isolation. Later spawns are
     `queued` and start when the running child ends.
4. **Fallback is a new attempt.** The router's existing `fallback_chain` loop calls
   `execute` again, and each attempt is a new child run on the next harness. Swapping
   the harness in place inside one child session is deferred to phase 3.
5. **Isolation per run.** Phase 2 supports `shared` only. `worktree` is phase 4.
6. **Completion.** Phase 2 has `delegate wait`, which long-polls server-side in ≤30 s
   slices with the client looping. Push to the parent through `agent_notification` is
   phase 5.

Not doing: Ajax parsing agent stdout, trusting sandbox-written event files, routing
policy in Rust, or MCP as the only interface.

## Phases and checklist

### Phase 1 — contract (Ajax repo)
- [x] 1a `delegate_runs` table + `SqliteRegistryStore` CRUD with inline tests
      (`ajax-core/src/registry/sqlite/{migrations,delegate_runs,mod}.rs`).
- [x] 1b delegate token mint/verify + `ApiAccess::DelegateToken` policy
      (`ajax-web/src/adapters/delegate_token.rs`, `runtime/mod.rs`).
- [x] 1c env injection of `AJAX_DELEGATE_URL`/`AJAX_DELEGATE_TOKEN` at task chat launch.
- [x] 1d `/api/delegate/*` routes + child-run executor slice
      (`ajax-web/src/slices/delegate_runs/`), owned-handle extension, queue start.
- [x] 1e `ajax_delegate.py` client, image install + tag hash, host `ajax delegate`.
- [x] 1h dedicated loopback listener + plain-HTTP client; unreachable before a run → exit 3
      (fallback), unreachable while waiting → retry until `--timeout` (no double execution).
- [x] 1f docs: `durable-execution.md` (table), `web-session-behavior.md` (child
      sessions, delegate channel), `architecture.md` invariant line.

### Phase 2 — execute seam
- [x] 2-pre **Blocking live check.** From inside a sandboxed task chat, run
      `ajax delegate list` and confirm it reaches the web server. This session's sandbox
      could not reach the web port (`:8787` answered plain-HTTP `401 Bearer`) but did reach
      its loopback SSH relay port, which is why the channel now uses its own loopback
      listener (1h). Confirm `ajax delegate list` from a real sandboxed chat.
      Passed 2026-12-12 on stable `635613bf` (#1808, installed by Test in Stable): a sandboxed
      chat had `AJAX_DELEGATE_URL=http://127.0.0.1:50169` and the token, `ajax` resolved to
      `/usr/local/bin/ajax`, and `ajax delegate list` printed `[]` and exited 0.
- [x] 2a (merged as ajax-model-router#13) Router repo (handoff task, since that repo is read-only from Ajax sandboxes):
      in `lifecycle_hooks.execute`, when `AJAX_DELEGATE_TOKEN` is set and `ajax` is
      on PATH, run `ajax delegate spawn --wait --harness <tool> --model <model>
      --prompt-file <prompt> --message-out <raw_log>.message --scope … --timeout …`.
      Then use its existing `extract_report_text` → `report.yaml`. Keep the git guard,
      the stage contract and the acpx fallback outside Ajax.
- [x] 2b done (see Phase 4 prerequisite).

### Phase 3 — phone (Ajax side done 2026-12-12)
- [x] 2c restart resume: `running` rows re-driven after the startup claim; never double-submits.
- [x] 3a server: child handles resolve through `delegate_runs` for the session WebSocket,
      transcript/images and task detail. `GET /api/tasks/<task>/runs` lists children.
- [x] 3b phone: `Delegated runs` panel in Task details; child rows open `#/session/<child>`;
      the child sheet shows `Delegated by` and no task tools; Back returns to the parent.
      Screenshotted at 393×659 with mocked APIs.
- [x] 3c attention: a child awaiting approval or input marks the parent (dashboard attention
      plus the existing push); child work in progress marks the parent `CommandRunning`; other
      child activity is dropped. This also stops child events from taking the
      unknown-handle registry-reload path.
- [x] 3d cleanup: harness-name parsing reuses `model_change::agent_client_from_name`;
      unused `delegate_session_handles` deleted.
- [ ] In-place harness swap for fallback. Deferred, because the router's fallback chain
      already spawns a new child per attempt.
- Not done: a live-overlay (instant) copy of child attention, because
  `task_session_directory.rs` is at the 1000-line cap; the registry path drives push and
  the dashboard.

### Consolidation (2026-12-12, after user review: "architecture is shit")
- [x] `LaunchPolicy` explicit from `spawn_acp` to every transport; all read-only rules in
      `adapters/web_session_acp/launch_policy.rs`; thread-local `launch_read_only()` deleted; Claude
      sidecar takes its tool lists from Rust.
- [x] Sandbox `:ro` boundary: read-only children mount worktree + git common dir `:ro`, no
      docker.sock, no extra rw under them (`ajax-core docker_sandbox/mounts.rs`).
- [x] Typed `budget_seconds` column (routing_json is opaque again).
- [x] Architecture guard: slice internals private, `plan.rs` pure (`ajax-web architecture.rs`).
- [x] Typed `delegate_runs/request.rs` (serde, deny_unknown_fields) + thin route; `fixtures.rs`
      DelegateRun builder (771f795c). Wrapper rename in wave-4 cleanup.
- [x] #1816 fixed (c53e9dad): drive closes child sessions; JsonlProcess reaps sandboxed
      sidecar containers via ContainerReaper.
- Process: parallel delegates in separate worktrees seeded from a dispatch's pre.json snapshot,
  then a 3-way merge wave and one full gate. Cursor hit its usage quota mid-wave, so swarm work now
  runs on pi + opencode-go.

### Swarm design (phases 4–5, approved 2026-12-12)

**Problem today.** AGENTS.md allows three delegates at once, but `delegate_runs.rs`
serializes all children of a task behind `static QUEUE: Mutex<()>`. The router's
`--timeout` (900 s, or 2700 s for local models) starts at spawn, so a queued child can be
cancelled as TIMEOUT before it starts (`run_delegate.py` ~l.755). `run_delegate.py`
accepts `--sandbox read-only` but does not forward it to `ajax delegate spawn`.

**Shape.** The parent chat agent plans once and submits a group of nodes. No LLM
supervises or polls. The router stays pure policy (harness, model, verify command,
acceptance, retries). Ajax runs, isolates, limits and records. Hierarchy only: children
never message each other, and results return as one fan-in follow-up.

**Placement.** `ajax-web::slices::delegate_runs` grows into a directory slice:
`{plan, execute, verify, apply, reduce, fan_in}`, with `mod.rs` re-exporting entry points
only. `plan` is pure; effects live in `execute`/`verify`/`apply`. The scheduler has one
consumer, so it stays `pub(crate)` and does not go into the shared kernel. No new crate.
ajax-core gets storage (columns, `delegate_groups` table) and git helpers (worktree,
diff, apply) through `trusted_git` with hooks disabled. Nothing lands in
`task_session_directory.rs` (951 lines). Guards: a slice-isolation case in ajax-web
`architecture.rs` plus a bylaw rule, so other code reaches swarm only through
`delegate_runs` entry points.

**Scheduler.** `plan_starts(runs, groups, limits, now) -> Decisions { start, cancel }`
replaces `QUEUE` and runs on every run state change and at startup. Rules: a global cap
(3) and a per-parent cap (3). Read-only children share the parent worktree concurrently.
Writing children in the shared worktree run one at a time per parent. With
`isolation = worktree` they run concurrently unless their scopes overlap. A `gpu` tag
takes a capacity-1 slot. A node starts only when every `--after` dependency has a
completed attempt. Otherwise FIFO. Pin the rules as proptest/shuttle invariants.

**Worktree children.** A worktree is cut on `ajax/<task>~<run_id>` from
`git stash create` of the parent, which leaves the parent's working tree untouched. Each
child gets its own shim, sandbox and volume key, so worktree children keep the shim and
survive web restarts; shared children stay shim-less (#1812).
`owned_session_handles` plus sweep cover child worktrees.

**Verify, apply, fan-in.** After a child goes idle, Ajax runs the router-supplied
`--verify` command in the child's sandbox and stores `{exit, tail}` in
`artifacts_json.verify`. The router accepts only on that artifact. `ajax delegate apply`
takes a per-parent lock, runs `git apply --3way --check`, then either applies or records
`apply_state = conflict` and changes nothing. When every node in a group is terminal, a
new `AgentNotification::GroupDone` uses the #1800 delivery path (held behind a busy turn)
to post one follow-up listing status, verify exit, diffstat, apply state and report path.
`ci_monitor` holds FollowUp while the task has an open group. The CI and conflict prompts
drop "wait for your delegates".

**Data model.** The state machine is unchanged; "blocked" is derived (queued with unmet
deps). New `delegate_runs` columns: `access` ('write'), `resources_json` ('[]'),
`group_id`, `node_key`, `depends_on_json` ('[]'), `base_commit`, `worktree_path`,
`deadline_unix_ms` (set at start, not queue), `apply_state`. `isolation` gains
`worktree`. New table `delegate_groups(group_id, task_handle, title, state, deadline_unix_ms,
max_attempts, approval, created/updated ms)`. Both use the always-run ensure hook, with no
`user_version` bump.

**Channel.** `spawn` gains `--access --resource --budget --group --node --after
--isolation worktree --verify`. New verbs: `group open|close|cancel|status`,
`apply <run>`, `fail-node <group> <key>` (cascades cancel to transitive dependents).
Router: forward `--sandbox read-only` as `--access read-only`, tag local models `gpu`,
pass its timeout as `--budget`, and widen client `--timeout` for queue time.

**Failure owners.** Router: rate limits (new attempt, same node key), verify failures
(retry, then reroute, then `fail-node`), apply conflicts (new attempt from the current
base). Ajax: queue time (budget starts at running), hangs (budget kills the process tree,
run failed), group deadline (cancel the rest, report partial results), web restart
(worktree children reattach; shared children re-drive without resending), parent dropped
(cascade cancel + sweep), CI follow-up mid-swarm (held).

**Phone.** Delegated runs are grouped under a header ("3 of 5 done"). Rows show status,
harness, verify, apply state and "waits on k". No DAG view. Push only for approval/input
(exists), apply conflict, plan approval and fan-in. Plan approval uses the Create PR
confirm pattern.

**Not building:** child-to-child messaging (parent-to-child `send` stays), an LLM
supervisor, or auto-merge to main.

### Phase 4 — parallel
- [x] 2b (prerequisite) the parent's background hold is also true while the task has a
      queued/running delegate run (`delegate_runs::has_active_runs`, `hold_with_active_runs`).
      Deviation: the process-tree probe stays, because the router's acpx fallback still
      runs delegates as processes. Verified: nextest `background_jobs delegate_runs` 42/42,
      clippy, fmt, verify:arch.
- [x] 4a Extract the pure scheduler with today's behavior (`delegate_runs/plan.rs::plan_starts`,
      7 unit tests). Deviation: proptest is not an ajax-web dependency and a pure function
      has no concurrency for shuttle, so table tests only. `QUEUE` stays only as the
      read-decide-write lock. Verified: nextest `delegate_runs` 23/23, clippy, verify:arch.
- [x] 4b-1 Data/channel: `delegate_runs.access` + `deadline_unix_ms` (ensure-columns), spawn
      `access`/`budget_seconds` (400 on bad input), client `--access`/`--budget`, deadline
      written at start (budget kept in routing_json while queued). Docs updated.
      Verified: ajax-core `delegate_run` 5/5, ajax-web `delegate background_jobs` 67/67,
      workspace clippy, fmt, verify:arch.
- [x] 4b-2 Lanes in `plan_starts`: per-parent cap 3, one Write at a time, read-only runs
      concurrent, FIFO with readers allowed past a blocked writer; spawn and start_next
      start every planned run. Deviation: no global cross-task cap yet, because nothing
      kicks another task's queue when a run ends. Add it with 5a groups if needed.
      Verified: ajax-web `delegate` 57/57, clippy, fmt, verify:arch.
- [x] 4b-4 Budget enforcement: `drive` bounds the idle wait by the remaining time to
      `deadline_unix_ms` (restart uses the remaining time), stops the child like `cancel`,
      fails it with `budget exceeded`, then starts the queue. Verified: ajax-web `delegate`
      58/58, clippy, fmt, verify:arch. `delegate_runs.rs` is now 590 lines, so split it into
      the planned directory slice before 4c.
- [x] 4b-3 Read-only enforcement, per harness (decided 2026-12-12):
  - [x] 4b-3a split `delegate_runs.rs` (590 lines) into the directory slice. `delegate_runs.rs` is
        284 lines plus `execute.rs` (drive/queue) and `activity.rs`; verbatim move
        (line-multiset checked), nextest `delegate` 58/58.
  - [x] 4b-3b one launch-time read-only signal: `delegate_runs::read_only_child` -> spawn_acp ->
        `with_launch_context(handle, read_only)` adds `AJAX_DELEGATE_ACCESS=read-only`;
        `delegate_channel::launch_read_only()` for Rust launch paths. The env var does NOT
        reach unsandboxed sidecar spawns, so harness slices read `launch_read_only()` at
        spawn time. nextest 103/103.
  - [x] 4b-3c Codex/ACP: read-only children select codex-acp's `read-only` mode instead of
        full access, and Edit/Delete/Move/Execute/SwitchMode/Other permission requests are
        rejected (Read/Search/Think/Fetch still auto-approved). nextest 244/244.
  - [x] 4b-3d Claude sidecar: read-only init (`readOnly`) sets SDK `disallowedTools` (Edit, Write,
        MultiEdit, NotebookEdit, Bash, BashOutput, KillShell). canUseTool is not consulted under
        bypassPermissions. nextest 52/52.
  - [x] 4b-3e Pi: read-only children launch with `--tools read,grep,find,ls --no-mcp`
        (`PI_READ_ONLY_ARGS`). nextest 31/31.
  - [x] 4b-3f Cursor: read-only init forces SDK `plan` mode, and `set_mode` other than plan
        is rejected. Known cosmetic gap: Rust `CursorState.mode` still reports `agent` in
        config options for a read-only child. nextest 16/16.
- [ ] 4b-5 Router (ajax-model-router), handed off 2026-12-12 as Ajax task "router swarm access budget"
      (brief `~/.claude/handoffs/router-swarm-access-budget.md`): forward `--budget` and widen client `--timeout` for
      queue time; forward `--sandbox read-only` as `--access read-only` only after 4b-3.
- [x] 4b Read-only lane done (4b-1..4b-4 + 4b-3 per-harness + sandbox `:ro`).
- [x] 4c Resource tags (Ajax side): `delegate_runs.resources_json`, spawn `resources` (<=8 tags of
      [a-z0-9-]{1,32}), client `--resource`; each tag is a capacity-1 slot per parent in
      `plan_starts`. Per-parent only (no cross-task kick path yet). Router tagging of local
      models is pending (4b-5 handoff). Verified: ajax-web 87/87, workspace clippy.
- [x] 4d Worktree isolation (e5f07a6a): `--isolation worktree`, hardened child_worktree
      substrate (453e2506), child session in the child path, cleanup on task cleanup. Shim for
      worktree children not re-enabled yet.
- [x] 4e Worktree writers run in parallel unless scopes overlap (prefix; empty = all).
- [x] 4f Host-side verify: spawn `--verify CMD`; after a successful child turn Ajax runs it via
      `sandboxed_program` in the parent worktree (600 s, process-group TERM then KILL) and stores
      `artifacts.verify {exit, timed_out, tail}` (`delegate_runs/verify.rs`). Follow-up: run a read-only
      child's verify under the `:ro` mount (pass `access`).
- [x] 4g `ajax delegate apply` (ef70ba53): per-parent lock, 3-way apply left unstaged, or
      apply_state conflict + files with the parent unchanged.

### Phase 5 — swarm
- [x] 5a Groups: node keys + `--after` (3ede9777), delegate_groups + plan_cancels (5e30372c),
      group open/status/cancel/close + fail-node cascade (f88843bf).
- [x] 5b GroupDone fan-in (once per settle, incl. retries and cancel) + CI FollowUp hold +
      prompt wording (5e30372c).
- [x] 5c Group deadlines (one timer per group, re-armed on restart) + max attempts (10a980ed).
- [~] 5d Grouped runs panel shipped (453e2506); group push and plan-approval card not built;
      393x659 screenshot check pending.

4a+4b alone deliver the three parallel reviews and investigations AGENTS.md asks for. The
first write use is CI-fix fan-out, after 4g. Triggers (schedule, GitHub, Slack, Discord)
come later and separately, through the CI-delivery task path.

### Open decisions (phases 4–5)
- [x] Read-only depth: decided per-harness deny, later strengthened with a sandbox `:ro` mount
      of worktree + git common dir (5d522921) after the consolidation review.
- [ ] `gpu` tag: router from the model, or agent per task?
- [ ] After worktrees: keep shared one-at-a-time writers, or default writers to worktree?
- [ ] Untracked files: copy into the child worktree, or require the parent to commit first?
- [ ] Plan-approval gate: always, never, or above N nodes?
- [ ] Who calls `apply`: router on acceptance (proposed), or the parent after fan-in?
- [ ] Parent edits mid-swarm: hold parent turns, or accept more conflicts?
- [ ] Measure per-worktree sandbox volume cost before raising the write cap past 1.

## Verification
Wave 2 (c53e9dad..453e2506): workspace nextest 3378/3378; clippy, fmt, verify:arch, web:check,
web tests 96/96 clean. Wave 3 (e5f07a6a..10a980ed): workspace nextest 3427/3427; clippy, fmt,
verify:arch, ajax_delegate.py --self-test clean.
Wave 1 merge (2026-12-12): workspace nextest 3344/3344 (1 skipped); workspace clippy -D warnings,
fmt, verify:arch and ajax_delegate.py --self-test clean.
Swarm gate (2026-12-12, after 4b-3): workspace nextest 3309/3309 (1 skipped); workspace clippy
`--all-targets --all-features -D warnings` clean; `verify:arch` clean; `cargo fmt --check` clean.
`rust:bylaw` not run (cargo-bylaw not installed).
PR gate (2026-12-12, after merging main @ bd7d9bb9 / #1807): workspace nextest 3280/3280;
workspace clippy -D warnings clean; `verify:arch` clean; vitest 1787 passed; `web:check`,
`web:lint`, `web:build:check` ok; file-LOC check 0 errors. `rust:bylaw` was skipped because
`cargo-bylaw` isn't installed on this host. Router side merged as ajax-model-router#13.
Phase 1 gate (2026-12-11): `npm run verify:arch` passed (after 1g); workspace clippy
`--all-targets --all-features -D warnings` passed; workspace nextest 3256/3257 passed. The
one failure was the missing guard that 1g fixed, and `ajax-web architecture` passes 26/26
since then. `npm run rust:bylaw` was not run because `cargo-bylaw` isn't installed in
this sandbox. The `ajax delegate` client and host subcommand were checked end to end
against a mock HTTP server: spawn --wait → exit 0 with the message written, 401 → exit 1,
no token → exit 3.
- Per packet: crate-scoped `cargo nextest run -p <crate> <filter>` + clippy for the crate.
- Phase gate: `npm run verify:arch`, workspace clippy `--all-targets`, workspace nextest
  (parent, background).

## Deviations / log
- 2026-12-11: the token key is a dedicated persisted file (`web-delegate-signing-key`), not
  the browser-session token (security review). Tokens have no `exp`, because agent
  sessions outlive web restarts.
- 2026-12-11: the launch env reaches all four transports through a thread-local around the
  single `spawn_acp` call site (`delegate_channel::with_launch_env`). Unsandboxed
  sidecar spawns that bypass `harness_launch` don't get it, and the router falls back
  to acpx there.
- 2026-12-11: child ownership uses the handle string (`parent_handle`) instead of a DB
  read. `SqliteRegistryStore::delegate_session_handles` is currently unused; delete it
  if phase 3 doesn't need it.
- Follow-ups: (1) DONE (2c): on startup, after the ownership claim, `running` rows are
  re-driven and queues kicked. `drive` submits only when the child has no user message and
  no unfinished prompt, so a restart never double-submits; (2) the TLS follow-up is moot because the channel is now plain HTTP on loopback (1h).
- 2026-12-11: router repo is read-only inside Ajax sandboxes → 2a ships as a handoff
  task in `ajax-model-router`, not in this branch.
- 2026-12-12: security review of 6c74ed2b: an agent-supplied `routing.budget_seconds` bypassed the
  1..=86400 check, and a huge value overflowed i64 (release has overflow-checks), panicking under
  `QUEUE` and poisoning it, which stalled every task's queue. Fixed: client `budget_seconds` is
  stripped, the deadline budget is clamped to 86400 with saturating add, and QUEUE recovers from poison.
  Regression tests added. Never shipped, so no issue was opened.
- 2026-12-12: security review of 2111c30d (read-only enforcement). Fixed: (1) Codex fails closed, so a
  read-only child that can't be confirmed in codex-acp `read-only` mode fails to spawn; read-only launch
  also sets `INITIAL_AGENT_MODE=read-only`; read-only approvals are allow-once only. (2) Claude read-only
  children run `permissionMode: default` (no skip-permissions) with a `canUseTool` allowlist (Read, Grep,
  Glob, LS, WebFetch, WebSearch, TodoWrite), plus disallowedTools including Task. (3) ToolKind gating is
  kept as a second layer behind the harness read-only mode. Residual: allow rules in the user's Claude
  settings files can still pre-approve tools before canUseTool runs.
- Flaky test, existing: `claude_sidecar_tests::guard_shutdown_and_u2028_prompt_cases` breaks its
  receive loop on `TryRecvError::Empty` before `Exited` arrives (line ~505), so it fails under load.
