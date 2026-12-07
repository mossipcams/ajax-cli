# Settings health status

Approval: plan v3 APPROVED 2026-12-07 ("Yes start those"); refocused from chat turns to
overall task latency. Earlier versions: v1's partial delta
was restored with `delegate-delta restore`, and v2 (turn timing) was dropped.

## Evidence

- `.planning/agent-plans/sandbox-warm-agent.md` already set a launch latency
  budget, measured by hand on 2026-12-04: create 1.9 s, agent start
  (container + SDK init) 2.2–4.1 s, open after warm start 0.04 s, open while
  joining a spawn 1.8 s. Nothing measures it continuously.
- Live stable registry today (read-only `/api/state/query`): task `slowness`
  took 150 s from create to agent attempt and 111 s more to agent process
  start (~4.4 min), against a ~4 s budget. Other recent tasks: 4–27 s. That
  task's own prompt reports "connection issues and major slowness on general
  reconnect". Open/reconnect latency matters as much as launch.
- Persisted data can't carry this: `registry_events` holds only
  `SubstrateChanged`, transcript events have no timestamps, and
  `agent_runs.child_started` is overwritten on every respawn.
- `GET /api/health` is a static `{ok:true}` probed by `ajax self-update`.
  Leave it alone.

## What gets measured (server, ajax-web only)

| Stage | Where | Budget (≈5× measured) |
|---|---|---|
| `create`: `POST /api/tasks` wall time, ok/fail | `runtime/task_routes/live.rs` `axum_start_task` | 10 s |
| `agent_start`: warm-start acquire (container + agent init), ok/fail | `live.rs` `warm_task_session` | 15 s |
| `open`: chat socket open → agent acquired + snapshot sent (also every reconnect), ok/fail | `slices/web_session/ws_bridge.rs` (`acquire_typed` call) | 3 s |
| `api`: every `/api` request except websocket upgrades, rolling p95 + 5xx count | one axum middleware layer | p95 2 s |

- `adapters/health.rs` (moved from slices: it is wiring, not a feature slice) owns everything: budgets as named consts, a process-wide
  store (last 50 samples per stage), the report, and one `ajax.log` line per
  sample so history outlives restarts.
- `GET /api/health/status` (protected) returns `{healthy, stages[]}`. Each
  stage has its last sample, p50/p95, budget, failures and its slowest task.
  The server decides `healthy`: false when any sample in the last 30 min is
  over budget or failed, or `api` p95 over the last 5 min is over budget. It
  clears on its own once those age out.

## Browser

- One `useHealthQuery` (react-query, 60 s refetch, paused while hidden), shared
  by the header and Settings.
- Header: red dot on the `Settings` link while `healthy` is false, with an
  aria-label.
- Settings: a "Health" section first. One row per stage: last, p95, budget, red
  when over. A failed or slow row names the task. It also shows the
  browser→server round trip.
- The copyable diagnostics report includes `/api/health/status`.

Non-goals: chat turn timing, persistence beyond ajax.log lines, push on
failure, configurable budgets, dismissing the dot, ajax.log signature
scanning (`scripts/health-check` keeps that).

## Slices (≤4 files each, each builds and tests alone)

- [x] A1. `adapters/health.rs` (store, budgets, report, middleware fn, inline
      tests) + `slices/mod.rs` + `runtime/mod.rs` (route + `.layer`, ~3 lines;
      file is 916)
- [x] A2. Stage hooks in `live.rs` (create, agent_start) and `ws_bridge.rs`
      (open) + focused tests
- [x] B1. `useHealthQuery` + api fn + Settings Health section + diagnostics +
      vitest
- [x] B2. Header dot + CSS + vitest + `web:build` (dist)
- [x] C. Docs: web-cockpit.md section; budget table cross-ref
- [x] Gate: workspace clippy `--all-targets --all-features`, workspace nextest
      (`env -u RUST_LOG`), web:check, web:lint, web:test, web:build, web:smoke

## Validation

- A1 (Cursor after Qwen SERVER_DOWN; one revision fixed a VecDeque
  `as_slices().0` wrap bug + added a wrapping test): fmt, clippy -p ajax-web
  -D warnings, `nextest -p ajax-web slices::health` 12/12, api_access 2/2.
- A2: hooks are one `record_stage` call each, so the store's unit tests cover
  them; no extra integration tests. clippy -D warnings clean; workspace
  `nextest -p ajax-web` 1740/1740 (the first run's
  `restart_with_active_and_queued_prompts_keeps_queued_prompt` failure was a load
  flake and passed on rerun).
- B1 (Qwen, two slices B1a hook / B1b Settings + diagnostics, both accepted
  first round): settings + hooks vitest 197 pass, web:check, web:lint, web:sg
  clean. Diagnostics bodies are capped at 600 chars by `diagnosticFetch`, so the
  copied health_status is truncated; left as is.
- B2 (Qwen PROVIDER_ERROR twice after making the edits; Cursor revision fixed 4
  testing-library/no-node-access lint errors and bumped the styleSources BASELINE
  ledger for the +2 selectors): full web:test 2215 pass, web:check/lint/sg clean,
  App.tsx 971 lines.
- Gate 2026-12-07: workspace clippy --all-targets --all-features -D warnings
  clean; workspace nextest (env -u RUST_LOG) 3722/3722; web:test 2215 pass;
  web:check/lint/sg clean; web:smoke 175 pass + 2 attachment-transport load
  flakes (2/2 on rerun). Screenshots of the dot and the Health section look right.
