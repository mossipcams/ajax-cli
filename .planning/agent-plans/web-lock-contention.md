# Web lock contention: slow actions, hanging chat connects, SQLite lock storms

Issues: #1771 (actions wait on `refresh_flight`), #1772 (chat WS connect/liveness), #1773 (SQLite lock storms).

## Approval status

- 2026-12-06: Matt approved writing this plan and filing the issues, with fix 1 first.
- 2026-12-07: Matt signed off on any test changes fix 1 needs ("Yes signed off on any test changes").
- Fixes 2-4 are not yet approved.

## Evidence (live stable server, `5771fc93`)

- Resume waited up to 61.2s, all of it between `operate begin` and the action starting; the action itself takes about 5ms. `/api/cockpit` took up to 28.0s when it ran the probe inline. A WS attach (takes only `control_lane`) took at most 2.8s. So the bottleneck is `refresh_flight`.
- The same Live/Full probe (16-22 git/tmux commands) takes about 2s from the CLI (`AJAX_TIMING=1 ajax-cli --state <copy> tasks --json`). In the server, children sat pre-exec for 3-14s when stalls were captured. The cause is open.
- Inline probes run on almost every poll:
  - `COCKPIT_REFRESH_CACHE_TTL` is 750ms against a 3s client poll.
  - `cached_cockpit_response` returns nothing while a live overlay exists, i.e. while a chat activity report is pending or failed. DB lock storms keep reports failing.
  - Every chat attach bumps `revision` and clears `cockpit_cache` (`state.rs:633`), even when nothing changed.
- The background tick runs a Full refresh every 30s, unconditionally (#1048). `web-cockpit.md:1496` still says it skips while the foreground is warm.

## Scope

0. **Find why in-server probes are slow (no code).** Restart the stable server once with `AJAX_TIMING=1` in its launchd environment. Read the per-command timings in `web-stable.log` during a stall.
1. **#1771 fix 1: request-path reads never probe.**
   - `/api/cockpit` serves the current projection, with the overlay applied.
   - Probes run only on the background tick.
   - A chat attach that changes nothing doesn't bump `revision` or clear the cache.
   - Update `web-cockpit.md` (refresh path and tick) and `core-subsystems.md:129` ("web `/api/cockpit` is Live").
2. **#1771 fix 2: web `resume` takes only `control_lane`,** like the other session-path writers. On the web it plans `OpenMode::NoAttach` (`operate/mod.rs:435`), so it runs no external commands; it only calls `mark_task_opened`. Review, ship, drop, start and swap keep the #555 contract.
3. **#1772: client WebSocket open timeout and wake recovery.**
   - Close and retry a socket that hasn't opened within a bounded time.
   - On `visibilitychange` to visible after being hidden, reopen the session socket. The cursor resume makes this cheap.
4. **#1773: SQLite contention.**
   - Move registry persists out from under the `shared()` std mutex.
   - Take transcript writes off tokio workers.
   - Evaluate WAL. `secure_delete` stays unless Matt decides otherwise; it may be deliberate for transcript secrets.

## Non-goals

- No change to the #555 contract for non-chat actions, task start, or harness swap.
- No retries, timeout bumps, or busy-budget increases as fixes.
- Terminal/tmux paths are frozen and won't be touched.

## Test contracts fix 1 changes (need sign-off)

- `crates/ajax-web/src/runtime/tests/suite_3.rs` `cockpit_api_refreshes_before_rendering` (asserts a Live refresh per GET)
- `crates/ajax-cli/src/web_backend/tests/suite_1.rs` `cockpit_api_refreshes_live_task_status_before_rendering`, `cockpit_api_reloads_task_state_from_disk_before_rendering`
- `crates/ajax-web/src/runtime/tests/suite_2.rs` `axum_cockpit_serves_cached_projection_within_refresh_ttl`, `axum_cockpit_refreshes_again_after_ttl_expires`, `concurrent_cockpit_polls_share_one_refresh`, `refresh_cockpit_and_cache_refreshes_once_and_caches`
- `crates/ajax-web/src/runtime/tests/suite_4.rs` `axum_operation_waits_for_slow_cockpit_refresh_and_preserves_refresh_state` and `axum_task_start_waits_for_slow_cockpit_refresh_and_preserves_refresh_state` start their refresh through `GET /api/cockpit`. They need to trigger it through the tick path instead; their assertions stay the same.

## Tasks

- [x] RCA with live repro and evidence
- [x] Issues #1771, #1772, #1773 filed
- [x] Step 0: `AJAX_TIMING=1` server restart (2026-12-07). Caught one refresh holding `refresh_flight` for ~70s: ~13 serial git calls at 3.4–8.9s each under build load, versus ~40ms calm. Orphan discovery runs on every refresh because the unregistered `ajax-cli-dev` tmux session matches `ajax-*`. Recorded on #1771. The stable plist still has `AJAX_TIMING=1`; the backup is `/tmp/stuck/com.ajax.web.stable.plist.bak`.
- [x] Fix 1: regression test (`GET /api/cockpit` returns while a probe holds `refresh_flight`, without running a probe), implementation, doc updates. Signed off 2026-12-07. Design: `axum_cockpit` serves the cache or `current_projection_response` and never takes `refresh_flight`; the 30s Full tick is the only prober. The tick runs regardless of foreground (#1048), so git/CI stats update within 30s. Dropped the attach no-op revision item: once GET stops probing, the cache clear costs nothing, and activity reports bump revision the same way.
- [ ] Fix 1b: stop the unregistered-`ajax-*` tmux gate from forcing orphan discovery on every refresh. Needs scoping.
- [x] Fix 2: test `axum_issue_1771_resume_skips_refresh_flight_during_slow_cockpit_refresh` (red: panicked at :993 Elapsed; green after the fix), `live.rs` resume skips `refresh_flight`, `web-cockpit.md` Lock order updated. Cursor round 2 shipped a guard-scoping bug (`if !skip { let _flight = … }` dropped the guard at once). Matt approved a one-line parent-local fix, now `let _flight = (!skip_refresh_flight).then(...)`.
- [ ] Fix 3: vitest for open timeout and wake reopen in `useSessionConnection`
- [ ] Fix 4: design note, then a test for persist outside `shared()`
- [ ] Gate per change: `env -u RUST_LOG cargo nextest run --workspace --all-features`, workspace clippy `--all-targets --all-features`, `npm run web:test`, `npm run web:check`
- [ ] Re-measure on the live server with the paired resume/WS/cockpit probe (`/tmp/stuck/pair.sh` recipe in #1771)

## Deviations

- Fix 1 also retargeted tests outside the listed set: `axum_operation_invalidates_cockpit_refresh_cache` (suite_2), the `start_blocked_refresh` helper in `refresh_lane_tests.rs`, and the new #1771 resume test. They now start their refresh through `refresh_cockpit_and_cache` (the tick path) and keep their assertions. The CLI tests now call `CliRuntimeBridge::refresh_cockpit` before rendering.
- Fix 1 gate (2026-12-07): workspace clippy `-D warnings` clean; workspace nextest 3704/3711 at load ~45. All 7 failures passed on an isolated rerun (cursor login: 3/3 at load 16) and none touch the cockpit path. Run gates with `env -u AJAX_TIMING` while the stable plist sets it: the inherited env puts `ajax-timing:` on stderr and fails the live_cli/smoke tests.
- Fix 1 leaves a 30s window after a server restart: the tick skips its first immediate run, so the cockpit shows the persisted SQLite state until the first tick lands.

- The original RCA said the cockpit cache is skipped "whenever any chat is live". Corrected: only while an activity report is pending or failed.
- Fix 2 was added after confirming that web resume (`NoAttach`) runs no external commands, so it needs neither the probe result nor the #555 guarantee. It touches no pinned test contract.
