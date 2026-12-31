# AGENTS.md

Shared repository contract for coding agents working in Ajax. Keep this file
concise, durable, Ajax-specific, and independent of any one harness.

## Scope and instruction priority

Follow instructions in this order:

1. Explicit user instruction.
2. This `AGENTS.md`.
3. Root `architecture.md`, then the focused document for the subsystem being
   changed.
4. Existing source and tests.
5. Generated summaries, code maps, or prior plans.

When instructions conflict, preserve the safest behavior and identify the
conflict. The orchestrator owns engineering decisions, acceptance of results,
and final reporting; delegates investigate and edit within their scope.

Whoever edits, whether a delegate or an agent working in-process, must first
inspect the relevant source files and tests. Treat source and tests as
authoritative over generated summaries.

## Conditional reading

Do not load every linked document for every task. Read the applicable document
before editing:

- For task lifecycle, registry truth, runtime reconciliation, substrate
  evidence, terminal/session behavior, command execution, Cockpit behavior,
  security assumptions, cross-crate boundaries, public CLI/API behavior,
  operator slices, shared-kernel admission, or dependency direction, read
  `architecture.md`, then the focused document selected by its navigation map.
- For Web Cockpit work, also read `docs/architecture/web-cockpit.md`; for its
  optional orchestration session, also read
  `docs/architecture/web-session-behavior.md`.
- For Rust changes, read `docs/agent/rust.md`.
- For confirmed product defects, read `docs/defect-process.md`.
- Before delegation, read `docs/agent/routing.md`.
- For explicitly requested plans, multiple dependent implementation steps,
  durable handoffs, architecture changes, or security-sensitive changes, read
  `docs/agent/plans.md` and create the required persistent plan.
- Before creating or retitling a PR or changing CI/release behavior, read
  `docs/agent/pull-requests.md`.

UI skills (gestures, animation-performance, apple-web-app, mobile-native) are advisory. DESIGN.md and .impeccable/design.json win on motion timing, color and density.

For architecture or security changes, create a written plan and wait for
approval unless the user explicitly requested immediate implementation. Update
the owning architecture documentation in the same change.

## RTK

When RTK and its guidance are available through the repository, active harness,
or local environment, read that guidance and use RTK for the shell commands it
covers. Do not assume a Codex-only location or invent missing RTK behavior.

## Ajax ownership boundaries

- Core owns task truth.
- UI presents task truth.
- CLI dispatches commands.
- Supervisor observes and reports execution.
- Browser code must not become an alternate registry, policy engine, lifecycle
  owner, or task source of truth.
- Runtime state must reconcile through core/backend contracts.
- Chat is the default task path. Terminal-agent tasks, the native TUI, and tmux
  verbs are frozen: fixes for breakage only, no new features. See the
  "Chat-first" section of `architecture.md`.

Do not bypass lifecycle, registry, command, task-operation, or
runtime-reconciliation boundaries. Git, tmux, and supervised processes remain
authoritative for their own reality; browser and SQLite projections must not
reinterpret that evidence as a second source of truth.

If a change blurs these boundaries, treat it as an architecture change.

## Universal safety

- Make the smallest safe change that satisfies the request and preserve existing
  behavior unless the task explicitly changes it.
- Do not weaken, delete, skip, or rewrite tests merely to make a change pass.
  Fix implementation failures rather than weakening assertions.
- Do not claim validation passed unless the command actually ran and passed.
  Never hide failed commands; report failures and skipped checks with reasons.
- Do not accidentally change public behavior or preserve a removed public
  contract without an explicit compatibility requirement.
- Do not add generated code, large snapshots, or lockstep rewrites unless the
  task requires them.
- Update the owning documentation when behavior, commands, architecture, or
  workflows change.
- Never leave comments or notes.

A confirmed Ajax product defect must have an existing or newly opened
GitHub issue on `mossipcams/ajax-cli` and a focused regression test that would have
failed on the defect. Use only the documented untestable exception in
`docs/defect-process.md`, including its required issue and PR explanation. Do
not silently fix a confirmed defect or treat chat, plans, or local TODOs as the
tracking system.

## Simplicity and reuse

- You are not going to need it: do not add features, abstractions, configuration
  options, or dependencies for hypothetical future needs. Implement only what the
  current task requires.
- Prefer reusing existing code over writing a new equivalent. Search for an
  existing implementation before adding one.

## Code search

- `rg` for text: strings, config keys, errors, comments.
- `ast-grep` (see skill) when structure matters: calls/definitions where rg hits
  comments or strings, and ALL multi-file rewrites. Never sed/regex rewrites on
  code.
- `ast-grep outline` before reading an unfamiliar file in full.

## Rust file-size limit

Keep handwritten Rust source files near 600 lines. The hard maximum is 1,000
lines per `.rs` file on disk, including inline tests, and new features must not
land in an already over-limit file. Split only by cohesive responsibility; see
`architecture.md` and `docs/agent/rust.md` for the focused rules.

## Delegation

Delegation is the default for substantive repository work: discovery, diagnosis,
research, implementation, tests, documentation, and review. Small scope,
confidence, and a failed delegate do not authorize doing it yourself.

Delegate with `ajax delegate`; `docs/agent/routing.md` shows how. Ajax owns model
choice, queueing, isolation, health, retries, and fallback. Never spawn native
harness subagents (Cursor Task, best-of-n, Claude/Codex/Pi task children, or
pstack explorers), and never move a queued child to another model yourself.

If `AJAX_DELEGATE_TOKEN` is not set, you are the delegate, or you are outside an
Ajax task. A delegate does its work itself. Outside an Ajax task, report that
delegation is unavailable and ask before working in-process.

The orchestrator frames the task, writes plans when required, starts delegates,
and accepts or rejects results. It does not explore the tree broadly, diagnose
the implementation itself, or write repository files. Commits, pushes, and pull
requests, when part of the authorized task, also go through delegates.
Live-host operations (running benchmarks, deploying to the GPU host) are not
repository writes and do not need delegation; host safety rules still apply.

- **Dispatch early.** When the files or cause are unknown, start with an
  `investigate` child and use its evidence for the next one. A plan or an
  announced intention is not delegation.
- **Run independent work together.** Start independent children in one group.
  Serialize dependent work, overlapping writes, and GPU jobs.
- **Make assignments concrete.** State the outcome, scope, acceptance criteria,
  and checks to run.
- **Review independently.** Route review of a nontrivial change to a child that
  did not write it, and also read the actual change yourself. A report is
  evidence, not approval.
- **Stop after two failed rounds.** Report the blocker and ask for direction.

If the user explicitly approved bypassing delegation for this request, the
active agent may investigate, implement, commit, push, and open pull requests
in-process within the authorized scope. That approval is per-request; do not
infer it from urgency, task size, or a failed delegate.

Exception: when the orchestrator harness is pi, do not delegate — run the full
loop in-process — unless explicitly told to delegate for that request.

When the user asks to create a PR, a delegate runs the repository's local
verification gate, then always runs `scripts/gh-pr-create` (never raw
`gh pr create`). The script commits dirty worktrees, pushes the current branch,
derives a CI-valid title from `type/scope/description` branch names, creates or
reopens the PR, strips Cursor footer / co-author lines from the body, and
prints the URL; the orchestrator reports that URL after reviewing the delta.
After an explicit bypass, the active agent follows that same PR path in-process.

Harness-specific workflows are optional. They cannot override repository
requirements or become dependencies for other harnesses.

## Verification and reporting

Evidence that a change works is required; test-first development is not a
repository-wide mandate. Prefer focused verification first, then the strongest
practical broader checks for the risk: existing tests, focused regression
coverage, compiler/lint checks, browser/manual checks, or the slice and full
commands documented in `architecture.md` and `README.md`.

Add or update tests when they best lock behavior or prevent regression. Do not
add meaningless tests that only assert implementation details. Compiler or lint
coverage is normally enough for mechanical documentation, formatting, comment,
pure-rename, or proven dead-code changes.

If validation cannot run because of missing tools, environment limits, time, or
unrelated failures, report the exact command and result. Final reports must say
what changed, identify the persistent plan and checklist status (or state that
none was used), list verification and its results, disclose failed or skipped
commands, and state remaining risks or follow-up work. Do not claim the
repository is clean unless status was checked.

Give user-facing times in 12-hour US Central time (e.g. "5:30 PM CT"), not UTC
or 24-hour. Convert UTC log/server timestamps (CST = UTC-6, CDT = UTC-5); raw
UTC can stay inside commands and logs.

## Stop conditions

Stop and request direction before an unapproved change that would:

- delete user data or perform another materially destructive action;
- change task lifecycle semantics, registry truth, ownership boundaries, or
  runtime authority;
- replace the terminal model;
- add public network exposure or change authentication/security assumptions;
- remove a public command or documented behavior;
- perform a large rewrite not explicitly requested.

Do not stop for routine, bounded work unless the user requested an approval
gate. Harness-specific playbooks may add safer pauses but may not weaken these
conditions.

## Maintaining this contract

Keep one root `AGENTS.md`. Retain here only Ajax-specific rules needed for nearly
every task; put conditional runbooks in the owning architecture, defect,
verification, or shared `docs/agent/` document. Do not place shared requirements
only in harness-specific configuration.
