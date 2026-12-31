# Dashboard on Konsta UI

Approval: Matt asked for this directly on 2026-12-30 ("Move Ajax dashboard to Konsta UI, do not create a wrapper. Redo the dashboard with konsta's components"). Not committed; no PR requested.

## Scope

- Add `konsta` 5.6.0. Dashboard files import `konsta/react` components directly.
- Task list: `List`, `ListItem`. Row actions: `Button`. Header: `Navbar`, `Link`. Bottom bar: `Toolbar`, `Button`. Empty and loading states: `Block`, `Preloader`.
- `KonstaProvider theme="ios" dark` at the app root. It is Konsta's own theme context; without it the components default to Material.
- Delete the hand-written CSS those components replace.

## Non-goals

- No Ajax components that wrap or re-export Konsta components.
- Chat, terminal, diff, settings and the new-task sheet keep their markup.
- Terminal pages: skipped at Matt's request (2026-12-30). They inherit the shared action buttons and header; nothing is tuned for them.
- No change to task ordering, actions, swipe-to-Drop, polling or routes.
- Hue still means task status only. No group headings.

## Constraints

- `konsta/react/theme.css` scans every component and emits `100vh`, which `install.rs` forbids. Import `konsta/theme.css` and list `@source` files for the components in use.
- Unlayered Ajax rules beat Tailwind utilities, so old rules must be deleted or exclude `.k-button`.
- iOS restores `backdrop-filter` layers as black tiles (#836). The header and bottom bar must have none.
- `ActionBar` also renders in the task sheet and terminal view.

## Tasks

- [x] 1. Dependency and CSS foundation
- [x] 2. Task list on `List` / `ListItem`, provider at the root
- [x] 3. `ActionBar` on `Button`
- [x] 4. Header, bottom bar, empty and loading states
- [x] 5. Tests for replaced CSS, stylesheet baseline, `dist`, `DESIGN.md`, `web-cockpit.md`
- [x] 6. Independent review, before/after screenshots, full web gate

## Validation

Finished tree, 2026-12-31:

- web:check, web:lint, web:sg, web:fallow: pass
- web unit tests: 1915 passed, 9 skipped
- cargo fmt, clippy, doc tests, ci:verify: pass
- Rust workspace tests: ajax-web 1645 passed. One failure elsewhere, `ssh_agent_relay_copies_bytes_both_ways`: its socket path under this long worktree path exceeds SUN_LEN.
- web:build:check: pass
- web:smoke (mobile WebKit): 200 passed, 2 skipped, 1 failed. The failure, `actions.test.ts:302` (connection Reload), also fails on the base commit: 9 of 40 there, 7 of 40 here.
- desktop Chromium (visual, smoke, actions): 31 passed
- Independent review: one real defect from this change (sheet button outline), fixed
- Before/after screenshots reviewed: list, empty, swipe reveal, offline, settings, chat details sheet

Not run: `rust:fallow` (cargo-fallow is not installed in this sandbox).
