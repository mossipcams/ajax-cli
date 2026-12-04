# Warm agent start under the Docker sandbox

Status: **B implemented** (approved 2026-12-04); C and A not started.
Issue: follow-up to #1764 (PR #1765 ships CPU reservation, catalog cache, preflight memo).

## Measured budget (2026-12-04, live stable server, idle host)

| Step | Time | Source |
|---|---|---|
| `POST /api/tasks` (worktree 0.9 s + agent command 1.0 s) | 1.9 s | step_receipts on dev, wall clock on stable |
| First open of a new chat task until agent snapshot | 2.2 s | websocket probe |
| of which `docker run` container start (idle / pinned under load) | 0.35 s / 0.8–1.3 s | container-start probe |
| of which Claude SDK sidecar init in the container (fresh / resume 85 MB) | 2.9 s / 4.1 s | sidecar timed in the agent image |
| First reply to a one-line prompt | 3.6 s | model time, not Ajax |
| Reattach to a live agent | 0.04–0.08 s | websocket probe |

So after #1765 the container start is about 15–30 % of an agent start. SDK init dominates.

## Options

### A. Warm container per task, agent via `docker exec`
Start a long-lived container (`sleep infinity` under `--init`) per task when its worktree
exists; agent spawns become `docker exec -i` (~0.1 s) instead of `docker run`.
- Saves ~0.25 s idle, ~1 s under load, per spawn and per reconnect after eviction.
- Cannot pre-start before the worktree exists (mounts are per worktree and per task
  volume; a shared spare container would need broader mounts, which the security model
  forbids).
- Risks: killing a `docker exec` client does not kill the exec'd process, so Stop
  hard-kill (#1735), `ContainerReaper`, the session shim and orphan sweep all need an
  in-container kill path; idle containers must be reaped with the task; process-tree
  reads already use `docker top`, unchanged.

### B. Pre-spawn the agent when the task is created (recommended first)
Start the chat agent (container + SDK sidecar) in the background right after
`POST /api/tasks` succeeds, instead of on first open, so the 2.2 s happens while the
operator is still on the task list.
- Hides the whole spawn (container + SDK init), not just the container start.
- Uses the existing spawn path and `MAX_IDLE_SESSIONS` eviction; no new lifecycle.
- Risk: a spawned agent the operator never opens costs memory until idle eviction;
  spawn errors must surface on open exactly as they do today.

### C. Keep evicted agents warm longer
Raise `MAX_IDLE_SESSIONS` (8) or the 15 min idle grace so reopening an older task
does not respawn. Pure tradeoff of memory for latency; measure RSS per idle agent first.

## Proposed order
1. B behind the existing spawn path, with a focused test that `POST /api/tasks`
   leaves a live session entry and that open attaches without spawning.
2. Measure RSS per idle agent; decide C from that number.
3. Only then A, if under-load starts still matter after #1765 in daily use.

## Non-goals
- No shared/spare containers with mounts beyond the task worktree.
- No change to registry truth, lifecycle states, or the terminal model.

## Checklist
- [x] Approval of the order above ("Best approach", 2026-12-04)
- [x] B implemented (`axum_start_task` → `warm_task_session`) + regression test
  (`chat_task_start_spawns_the_agent_before_first_open_issue_1764`) + architecture docs
- [x] Live re-measure on dev (stable not redeployed): see Validation
- [ ] RSS per idle agent measured; C decided
- [ ] A decided

## Validation
- Gate: fmt, workspace clippy `-D warnings`, `env -u RUST_LOG cargo nextest run --workspace`
  3709 passed. New test fails with the hook disabled (10 s timeout), passes with it.
- Live on dev (2026-12-04, this branch): create 1.4–2.5 s (unchanged). First open
  5 s after create: snapshot in 0.04 s (was 2.2 s). Open the instant create returns:
  1.8 s (joins the in-flight warm spawn, no second spawn).
