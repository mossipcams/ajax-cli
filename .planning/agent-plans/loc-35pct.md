# Cut repository LOC by 35% without UX or behaviour change

Approval: requested directly by Matt on 2026-12-06 ("Cut loc by 35% without sacrificing ux or behavior"); immediate implementation.

## Baseline and target

- Measure: tracked text lines at `5771fc93`, excluding `crates/ajax-web/web/dist/`, vendored code, lockfiles and binaries.
- Baseline: 327,091 lines. Target: at most 212,600 lines (-114,500).

| Area | Lines | Budget |
|---|---:|---:|
| Tests (test files, inline `mod tests`, e2e) | ~167,000 | -75,000 |
| Finished plans in `.planning/` | 27,600 | -27,000 |
| Production code | ~102,000 | -7,000 |
| Docs, scripts | ~23,600 | -4,000 |
| Dead code pass (done, uncommitted) | | -1,450 |

## Non-goals

- No UX or behaviour change: no removed commands, routes, UI, or upgrade paths. Frozen TUI, supervisor, tmux and terminal-agent features stay.
- No compat-shim removal, no `/api/actions` removal.
- `CHANGELOG.md` stays (release-please owns it).

## Behaviour guard

- Production line coverage must not shrink: covered production lines per crate (cargo llvm-cov) and per web module (vitest v8) after a slice are a superset of the baseline set.
- Every issue-pinned regression case (`issue_NNNN`, `#NNNN`) keeps a test that would fail on its defect (docs/defect-process.md); merging into a parametrised case is allowed.
- Full gate after each batch: workspace clippy, nextest, doc tests, web check/lint/sg/fallow/test, ci:verify, check-file-loc; `CI=1 npm run web:smoke` before PR.
- Guard tests that read source/config (Cargo.toml, ci.yml, lifecycle.rs inline tests, CSS section-marker comments, BASELINE ledger) keep working.

## Tasks

- [x] P0 dead code, unused exports, prod duplicates, dead CSS (-1,450, gate green)
- [x] P1 delete finished plans and packets in `.planning/` (keep only active plans) (-27,420)
- [x] P2 coverage baselines: Rust lcov per crate, web v8 json
- [ ] P3 test consolidation by area (parametrise copy-paste, shared fixtures, drop tests whose covered lines and asserted behaviour are subsumed by another test)
  - [ ] ajax-web Rust tests (~55k incl. inline)
  - [ ] web src tests (~44k)
  - [ ] ajax-core tests (~34.5k incl. inline)
  - [ ] ajax-cli tests (~17k)
  - [ ] web e2e (~8.8k)
  - [ ] ajax-tui / ajax-supervisor tests (~7k): ajax-tui lib tests done (4,247 -> 2,665, split into 6 files under 600)
- [ ] P4 production duplication and dead flexibility (~-7k)
- [ ] P5 docs and scripts no longer used (~-4k)
- [ ] Final gate, web:smoke, stacked PRs under the 1,500-line PR gate

## Deviations

- 2026-12-07: Matt approved changing the pre-commit size gate (`scripts/check-file-loc.mjs --staged`) to count net growth: per file `max(0, additions - deletions)` against 600, per commit `max(0, total additions - total deletions)` against 1500. The 1000-line file cap is unchanged.
- 2026-12-07: test slices must also keep every exact-value assertion (same expected value, possibly as a table row); line coverage alone missed weakened asserts in TRT01 and TW06, which were restored.

- 2026-12-06: test removal is allowed only where coverage and issue-pinned behaviour stay intact; this narrows the global "never delete tests" rule per Matt's 35% instruction.

## Validation log

- 2026-12-06 P0: full gate green (3,693 Rust, 2,188 web tests), web:smoke 178 passed / 1 known flaky (`session-chat-regression.test.ts:344`).
- 2026-12-07 P3 batch 1 (TRT01, TW01, TW06): ajax-tui 112 tests pass, coverage guard lost 0 (rust ajax-tui and web); web check/lint green.
