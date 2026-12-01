# Unified self-update (Test in Stable + Release updates)

Approval: user requested immediate implementation and a parent-local bypass of
delegation ("Do it yourself", 2026-12-01).

## Scope

- CI publishes a prebuilt `ajax-cli-aarch64-macos` binary plus `.sha256`:
  rolling `dev` prerelease on every push to main (main only accepts commits
  that passed the strict required CI check), and the release tag when
  release-please cuts a release. Build metadata (`AJAX_BUILD_COMMIT`,
  `AJAX_BUILD_CHANNEL`) is embedded via `option_env!`.
- One updater: `ajax-cli --profile stable update --channel dev|release`,
  spawned detached (own process group) by the web server. It resolves the
  target binary from the stable launchd plist, downloads with `curl`,
  verifies SHA-256, smoke-runs `--version`, refuses while agent runs are
  active in that profile's registry, atomically renames over the target
  (keeping `<bin>.prev`), `launchctl kickstart -k`s the service, health-checks
  `/api/version` for the new commit, and rolls back on failure.
- Status file `~/Library/Logs/ajax-update-<profile>.json` (+ `.log`) survives
  restarts; `GET /api/update` reports installed/available/status,
  `POST /api/update {channel}` starts the updater.
- Settings "Stable Cockpit" section shows installed + available versions,
  Update button only when a newer stable release with a binary exists, and
  Test in Stable (dev channel), with progress/success/failure.
- Remove the tmux Test in Stable path: `scripts/test-in-stable.sh`,
  `/api/server/test-in-stable`, `test_in_stable` config resolution.

## Non-goals

- Other platforms than aarch64 macOS (asset absent → "no build for this
  platform").
- Changing Test in Dev or `/api/server/restart` (still `dev-web-restart.sh`).
- Signature verification beyond SHA-256 integrity.

## Tasks

- [x] Build metadata + `/api/version` commit/channel
- [x] Updater status/release/installed slice in ajax-web
- [x] `update` CLI verb with guard, swap, restart, health, rollback
- [x] Web routes; remove test-in-stable route/config
- [x] Settings UI + api.ts; tests
- [x] Workflow publish job; verifier rule
- [x] Docs (web-cockpit.md, README)
- [x] Remove `scripts/test-in-stable.sh`
- [x] Stable never built from source: `dev-web-restart.sh` refuses
  `--profile stable`; stable plist no longer forwards `AJAX_WEB_RESTART_SCRIPT`
- [ ] Live end-to-end on the Mac after merge (first `dev` publish, Test in
  Stable from Settings, a release update, a forced rollback)

## Validation (2026-12-01, Linux sandbox)

- `cargo fmt --check`, `cargo clippy --locked --all-targets --all-features -D warnings`: pass
- `cargo nextest run --locked --all-features` (workspace): 3664 passed
- `cargo test --doc`, `RUSTDOCFLAGS=-D warnings cargo doc --no-deps --all-features`: pass
- `npm run web:check`, `web:lint`, `web:sg`, `web:test -- --run` (2152): pass
- `npm run web:build:check`, `npm run ci:verify`: pass
- `CI=1 npm run web:smoke`: 178 passed, 1 flaky (known `session-chat-regression.test.ts:344`)

## Deviations

- Publishing lives in `release-please.yml` (runs on push to main) instead of
  `ci.yml`: the CI verifier forbids push-triggered CI because main's strict
  required check already gated every commit.
- Health check uses `/api/health` plus a changed launchd pid, because
  `/api/version` requires a browser session.

- Split into stacked PRs for the 1500-line PR gate: `feat/update/stable-self-updater`
  (updater, CLI, CI publish) then `feat/web/settings-stable-updates` (routes,
  Settings UI, tmux removal, docs). Retarget the second to `main` before
  merging it.

## Risks

- Live end-to-end (GitHub publish + launchd restart on macOS) cannot run in
  this Linux sandbox and needs the first main push after merge.
