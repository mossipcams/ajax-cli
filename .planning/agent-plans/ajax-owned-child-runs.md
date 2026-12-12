# Ajax owns child runs; the router stays pure policy

Status: **approved by request** (2026-12-11, "Plan and implement"). Phase 1 is done on
`ajax/swarms` (Ajax side). 2a is handed off to the router repo; 2b waits for 2a. Phases 3–5
are planned only.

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
- [ ] 2a Router repo (handoff task, since that repo is read-only from Ajax sandboxes):
      in `lifecycle_hooks.execute`, when `AJAX_DELEGATE_TOKEN` is set and `ajax` is
      on PATH, run `ajax delegate spawn --wait --harness <tool> --model <model>
      --prompt-file <prompt> --message-out <raw_log>.message --scope … --timeout …`.
      Then use its existing `extract_report_text` → `report.yaml`. Keep the git guard,
      the stage contract and the acpx fallback outside Ajax.
- [ ] 2b After 2a merges: replace the `background_jobs` process-tree hold with "task has
      a queued/running delegate run", and delete the process-tree probe if nothing else
      needs it.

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

### Phase 4 — parallel (planned)
Child worktrees branched from the parent (`isolation: worktree`), a concurrency limit of
2–3 with a queue, applying an accepted child's diff back to the parent, and an
overlapping-scope check at spawn.

### Phase 5 — coordination (planned)
`delegate send` between runs, completion follow-ups to the parent via
`agent_notification` with the report path, heartbeats. Swarm comes out of this.

## Verification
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
