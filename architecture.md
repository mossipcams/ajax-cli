# Ajax Architecture

Ajax is an operator cockpit for isolated AI coding tasks. Native Cockpit and
Web Cockpit are sibling operator surfaces over the same backend contracts. The
CLI, JSON contract, Rust core, TUI, and browser adapter provide deterministic
operator surfaces used by Cockpit, scripts, and tests.

The codebase is a **modular monolith** organized around **vertical slices**.
This root document records durable ownership, dependency rules, invariants, and
a navigation map. Detailed subsystem behavior lives under
[`docs/architecture/`](docs/architecture/).

## Documentation Sources

Root `architecture.md` is not a parking lot for implementation plans, TDD
packets, review notes, or one-off migration playbooks. Task-specific plans
belong in `.planning/` or outside the repo. When a plan discovers durable
architecture, move only the lasting decision here or into the nearest focused
architecture doc, then retire the plan artifact.

Authoritative references for agents, in order: explicit user instruction →
`AGENTS.md` → this file → focused docs linked below → source and tests.

## Crates

| Crate | Owns |
| --- | --- |
| `ajax-core` | Domain model, registry facade, lifecycle, command planning, policy, live-status reduction, projections, typed output contracts, operator slices |
| `ajax-cli` | Argument parsing, context load/save, command dispatch, human/JSON rendering, process execution wiring |
| `ajax-tui` | Native Cockpit UI over `ajax-core` JSON-backed responses |
| `ajax-web` | Browser Cockpit adapter: HTTP, shell assets, DTOs, local HTTPS identity, server wiring — presentation only, not a second task domain |
| `ajax-supervisor` | Supervised agent execution, process monitoring, repository observation, monitor events |

## External Substrates

Ajax coordinates external tools but does not replace them.

- Git owns repository truth, branches, merges, and worktrees.
- tmux owns durable interactive sessions.
- Agent CLIs are opaque workers.
- SQLite stores Ajax registry state as Ajax-owned task intent, events, and
  cached projections — durable Ajax facts and a fast read model, not authority
  for Git, tmux, or process reality.

Ajax owns task intent, lifecycle decisions, naming, policy, operation history,
live projection, command plans, and registry state.

## Dependency Layers

Dependency direction points **inward / downward**. Higher layers may depend on
lower layers; never the reverse. Sibling operator slices must not import each
other except the documented `sweep_cleanup` → `drop_task` exception.

```text
Composition / presentation   ajax-cli, ajax-tui, ajax-web
        ↓
Operator slices              ajax-core::task_operations::{start,resume,review,
                             repair,ship,drop_task,sweep_cleanup}
                             (+ shared slice plumbing: kernel)
                             (+ thin operator_dispatch multiplex — not a slice)
        ↓
Plan helpers                 ajax-core::commands/*  (not kernel)
        ↓
Shared kernel                models, lifecycle, live, live_application,
                             agent_status, ui_state, attention, policy, output,
                             registry traits, typed events, ghost_task,
                             and other cross-slice task-truth
        ↓
Mechanisms                   adapters/*, registry/sqlite, ajax-supervisor
                             substrates
```

Hand-rolled architecture tests in each crate's `architecture.rs` enforce slice
isolation and layer direction, and the dependency-direction rules are also enforced
semantically by cargo-bylaw from the workspace-root `bylaw.toml` (run as
`npm run rust:bylaw`), covering production and test code. The `architecture.rs`
tests guard source-shape and web asset contracts. See Validation below for fast
local commands.

### Shared-kernel admission

The shared kernel must not become a dumping ground.

A type or module belongs in the kernel only when **all** of the following hold:

1. It is task-truth or a stable port (not a convenience wrapper).
2. It is needed by ≥2 operator slices **or** ≥2 operator surfaces.
3. It is not operator-verb-specific, not substrate I/O/parsing, and not
   presentation.

Rules:

- Default new code into the owning operator slice (or plan helper / adapter).
- Promote into the kernel only when a second real consumer appears.
- Never create generic `utils` / `helpers` modules as a home for leftovers.
- New core items default to `pub(crate)` unless they are part of a consumed
  contract.

`commands/*` are substrate-oriented **plan helpers**, not kernel. Slices may
call them. Plan helpers must not import operator slices (the thin
`execute_plan` → `task_operations::kernel` wrapper is the documented exception).

`task_operations::kernel` is shared execution plumbing for slices, not an
operator verb and not part of the shared domain kernel above.

`task_operations::operator_dispatch` (if present) is composition glue that
multiplexes `resume` / `review` / `repair` / `ship` for CLI and Web call sites.
It is **not** a vertical slice and may call those four slices.

### Vertical slices

A slice is a vertical use-case module inside its owning crate — not a new crate
and not a cosmetic facade over unrelated layered code.

`ajax-core::task_operations` is the core slice layer. Each operator verb is a
file-backed or directory-backed submodule:

- `start`, `resume`, `review`, `repair`, `ship`, `drop_task`, `sweep_cleanup`

`start` may skip interactive agent send-keys when the caller requests a
provisioned Cursor launch; worktree and tmux are still created.

Slice names use operator language, not substrate language (Git diff, tmux)
attach, process cleanup). `ajax-web::slices` is the sibling slice layer for
browser capabilities.

**Slice contract:**

- `plan_*` — pure: fresh evidence in, command plan out, no registry mutation
- `execute_*` — owns external effects and step receipts
- Post-execution state decisions live in private reducers inside the slice

**Growth form:** a slice starts as one file. When a single-file capsule no
longer fits cohesive ownership, it becomes a directory with focused modules
such as `plan`, `execute`, `reduce`, and `validation` — still one slice, one
small public surface (`mod.rs` re-exports entry points only).

Slices must not import sibling slices, except `sweep_cleanup` composing
`drop_task` teardown because tidy sweeps what drop leaves behind.

### File size and split policy

- Target ~600 lines per handwritten source file; **hard max 1000 lines** on
  disk (including inline tests). Enforced for changed files by
  `scripts/check-file-loc.mjs` (`WARN_AT=600`, `FAIL_AT=1000`).
- Split by **cohesive responsibility**, never by arbitrary LOC chunks.
- Never invent generic util/helper modules to shed lines.
- Prefer peeling `#[cfg(test)] mod tests` into a sibling first, then split
  production code by ownership.
- Do not land new features into an already over-max file.

## Chat-first

Ajax Chat is the product. A task is one agent conversation in its own worktree,
ending in a PR. Terminal is a tab (lazy tmux). Status is the chat's turn state,
and notifications are chat events. Where chat and terminal-agent behavior
differ, chat is the default path and terminal-agent is the special case.

- Terminal-agent tasks, the native TUI, and tmux verbs are **frozen**: supported
  and tested, fixes only for breakage, no new features. No removal is planned.
- The live chat session is the authoritative substrate for chat turn state, with
  the same standing as Git and tmux. Registry rows for chat tasks are cached
  evidence for cold reads, not a second source of turn truth.
- Chat harnesses run behind a per-session shim (`ajax-cli session-shim`,
  detached with `setsid`, keyed by worktree). The shim owns the harness's stdio,
  an outbound byte log, and one Unix socket that replays from an offset. A web
  restart stops only the web process, so the shim and its in-flight turn survive;
  the next web host adopts a live shim whose prompt is still dispatching and
  interrupts it otherwise. See
  [web-session-behavior.md](docs/architecture/web-session-behavior.md#session-shim-and-restart-adoption).
- Delegated work runs as Ajax-owned child chat sessions (`<task>~<run_id>`), started through the token-scoped `/api/delegate/*` channel and the `ajax delegate` client; Ajax owns model choice, queueing, health, retries and fallback, and the orchestrating agent accepts or rejects results. Worktree-isolated children run in their own worktree and their diff is 3-way applied to the parent with `ajax delegate apply <run>`; an ended child's result is saved to a private git ref and its worktree and volumes are removed in the background; the parent receives one fan-in follow-up (plus a push) when every run in a group is terminal. See [web-session-behavior.md](docs/architecture/web-session-behavior.md#delegate-child-runs).
- Chat status is partly live (Phase 3). The live `TaskSession` publishes the
  activity it computed. Cockpit and task-detail reads overlay it on a clone of
  the registry context via `apply_authoritative_observation_at`; the overlay is
  never persisted and stays until the session's registry report is applied, so
  it covers a pending or failed report. Push still reads the registry. The
  registry snapshot write for chat activity, the deferred activity queue, and
  the 1 s client convergence remain until Matt signs off on the test contracts
  that pin them.
- Chat activity persists per task as a compare-and-swap. `record_activity`
  refuses to write when the task's activity rows on disk differ from what the
  web last saw, and the report then reloads and saves the whole registry. See
  [web-session-behavior.md](docs/architecture/web-session-behavior.md).
- Chat verbs are remediation IDs, not `OperatorAction`s (Phase 4). Create PR is
  a chat prompt through the chat queue and is offered only when the task has no
  open PR, has uncommitted or unpushed work, and the agent is not running. Create
  PR and Merge PR need confirmation, then the same undo window as
  Drop before sending. Merge PR runs `gh pr merge <n> --squash` and records the
  PR as merged; the lifecycle follows on the next CI-monitor reconcile. Restart
  agent detaches, acquires, and releases, resuming the stored session; a missing
  worktree is an error, not re-provisioned. Fix CI and Resolve conflicts are
  offered only when flagged, and Drop is unchanged. Stop is the chat head
  control. The frozen TUI drawer shows only Fix CI and Resolve conflicts.

Subsystem docs are rewritten as the phases that make this true land.

## Hard Invariants

- Core owns task truth. UI presents task truth. CLI dispatches commands.
  Supervisor observes and reports execution.
- Browser code must not become an alternate registry, policy engine, lifecycle
  owner, or task source of truth.
- Runtime state reconciles through core/backend contracts.
- Git, tmux, and supervised processes remain authoritative for their own
  reality; SQLite caches are staleable evidence.
- Operator status is exactly `Running`, `Waiting`, `Idle`, or `Error`, with one
  optional presentation-ready explanation; lifecycle and annotations stay
  separate typed inputs.
- Web Cockpit targets normal iOS Safari without requiring Home Screen install
  for core Cockpit use, without classic PWA packaging (manifest, service
  worker), and without a service-worker offline mutation model. Selected tasks
  open in one **Task Workspace** with two peer interaction surfaces — **Ajax
  Chat** and **Ajax Terminal** — plus shared task header/details and Diff
  Review navigation. Chat is the default for provisioned, session-capable tasks;
  Terminal is the raw xterm.js/tmux peer mode for interactive tasks, explicit
  per-task preference, and capability fallback. Neither Chat nor Terminal owns
  task metadata, task actions, harness switching, mode preference, or Diff
  routing; the workspace composition layer does. Optional Home Screen install
  enables Declarative Web Push only.
- Optional orchestration chat drives its harness over its own transport — ACP
  over stdio for Cursor and Codex, JSONL RPC for Pi, and the Claude Agent SDK
  sidecar for Claude, all behind the same `ajax-web` adapter surface — not
PTY paste. The ACP child negotiates stable ACP protocol v1; the browser
  WebSocket uses protocol v2 snapshot and cursor-bearing event envelopes.
  `ajax-web::slices::web_session` owns per-task session policy and sequencing
  (`TaskSessionDirectory`, one `TaskSession` Tokio command loop per handle,
  transcript cursor, replay, queue, permissions, and idle retention).
  `adapters::web_session_acp` owns ACP stdio only and returns typed
  `AcpClientEvent` values. `adapters::web_session_store` owns the chat
  transcript, session meta and prompt ledger in the registry database (see
  durable-execution.md); legacy `web-session/` files are import sources only.
  not import slice or browser wire types; the slice may call session adapters but
  must not import `ajax-web::runtime`. HTTP/WebSocket routes acquire directory
  handles and delegate through `ws_bridge` without interpreting queue, model,
  transcript, or permission state.
- Automatic CI failures are transport-neutral core notifications. Web routes
  orchestration-chat (ACP) tasks through the existing `TaskSession` FIFO,
  acquiring or creating the associated session when needed (same path as Chat
  attach), and routes tmux-interactive tasks only after fresh wrapper/process
  and exact tmux foreground-agent validation. The browser only projects
  queued/accepted/error evidence; it is not a CI poller, PR registry, deduper,
  or delivery authority.
- Do not add a public-internet product path unless the security model is
  explicitly changed.
- **Task sandboxes** — new tasks get a record at `~/.config/ajax/sbx/<task key>` and run in
  their own `sbx` VM. `docker_command` checks the record first, so every agent launch
  enters the sandbox, and `ProcessCommandRunner` routes git, Check and tmux windows whose
  folder belongs to a recorded task. A recorded task never launches on the host. Code lives
  in `ajax-core` `adapters::sbx`, `adapters::sbx_host` and `adapters::sbx_route`.
- Agent processes launched by Ajax run in a `docker run` container on OrbStack.
  Launch fails closed when docker is unreachable or the `ajax-agent` image is not
  built; a successful readiness check and each task's volume setup are remembered
  for the life of the process. On VMs with at least four CPUs every agent container
  is pinned (`--cpuset-cpus`) to all but two of them, so docker's own launch work
  keeps CPU when agent builds saturate the VM. `AJAX_SANDBOX=off` turns it off for every task; a per-task marker under
  `~/.config/ajax/unsandboxed/` (Web Chat launches only) turns it off for one task.
  Policy lives in `ajax-core` `adapters::sandbox`, `adapters::task_sandbox`, and
  `adapters::docker_sandbox`; spawn sites must route through it rather than spawning
  agents directly. Task launch sites call `task_sandbox::sandbox_enabled_for(worktree)`;
  task-less probes keep the global decision. Host-side git on a task worktree must be
  pinned to the trusted record in `ajax-core` `adapters::trusted_git` (the
  process runner does this for direct `git` commands); never trust a worktree's
  `.git` file. Every Ajax-run git also gets `core.hooksPath=/dev/null` and
  `core.fsmonitor=false` (`trusted_git::disable_hooks`), because hooks and
  repository config are agent-writable.

Detailed task-authority, registry, live-status, and Web Cockpit rules live in
the focused docs below.

## Web Cockpit telemetry

Web Cockpit may send approved outbound product telemetry to PostHog Cloud using
the Ajax project write key by default (`phc_…` in `@/shared/lib/telemetry`).
`VITE_POSTHOG_KEY` overrides that key at build time; set it to `off` / `0` /
`disabled` to disable telemetry. Session replay stays off. Full init, storage
rules, and property schemas live in
[`docs/architecture/web-cockpit.md`](docs/architecture/web-cockpit.md) (PostHog
section).

Every **explicit** custom event (`track` / `captureEvent`) merges caller
properties with shared context (context wins on collision):

| Property | Type | Notes |
| --- | --- | --- |
| `event_id` | string | UUID per capture |
| `session_id` | string | Tab session (`sessionStorage`) |
| `install_id` | string | Stable install (`localStorage`) |
| `sequence` | number | Monotonic per install |
| `app_version` | string | Optional; from `meta[name="ajax-app-version"]` |
| `route` | string | Current hash route |
| `ios_version` | string | Optional; parsed from UA |
| `viewport_w` / `viewport_h` | number | Inner window size |
| `standalone` | boolean | Installed PWA vs browser tab (observational only) |

Custom event names (plus PostHog Web Vitals autocapture when initialized):

| Event | Purpose |
| --- | --- |
| `ajax_tap_to_feedback` | Tap → first visible feedback |
| `ajax_tap_to_operation_complete` | Tap → completed operation |
| `ajax_swipe` | Swipe gesture metrics |
| `ajax_route_visible` | Navigation → visible content |
| `ajax_pwa_launch` | Cold launch timing (once per boot) |
| `ajax_pwa_resume` | Resume from background |
| `ajax_telemetry_diagnostic` | Settings diagnostics snapshot |

## Agent Context Capsules

Optimize for minimizing the files an agent must inspect for a routine change:

1. Read this root file for layers, kernel admission, slice contract, and
   invariants.
2. Open only the focused architecture doc for the subsystem you touch.
3. Open only the owning operator slice (and its tests) plus the stable ports it
   already uses.
4. Run a slice-local verify command before full-workspace verify.

Do not load sibling slices, unrelated crates, or the entire old monolith doc
set for a single-verb change.

## Validation (fast / slice-local)

The named **Architecture** CI job runs `npm run verify:arch` on PRs whose diff
touches rust, web, or full lanes (not on docs/agent-only or Release Please PRs).
Run the same command locally before opening a PR that changes crate boundaries
or web embed contracts. That job asserts crate import rules, the Vite/CSS embed
contract, and the `styles/chat/` + `styles/task-workspace/` stylesheet inventory
(`ajax-web` `architecture.rs`, test
`web_src_stylesheet_graph_uses_manifest_and_owned_modules`). The dependency-direction
rules are also enforced semantically by cargo-bylaw from the workspace-root
`bylaw.toml`, run as `npm run rust:bylaw` in the same job, covering production and
test code; the `architecture.rs` tests guard source-shape and web asset contracts.
Chat capability
import direction stays in the **Web Unit** job (`npm run web:lint` / ESLint),
not in Architecture.

Granular orchestration-chat module import rules (protocol vs mapping vs
transcript vs bridge vs adapters vs runtime production) are enforced by
`ajax-web` tests in `architecture_web_session.rs`; the module table lives in
[`docs/architecture/web-cockpit.md`](docs/architecture/web-cockpit.md#task-session-module-ownership).

Prefer focused verification first:

```bash
npm run verify:arch          # architecture tests across crates
npm run verify:core          # check + nextest for ajax-core
npm run verify:slice -- repair   # example: one operator slice
npm run verify:slice -- operate  # example: web operate slice
```

Slice names for `verify:slice`: core verbs
`start|resume|review|repair|ship|drop_task|sweep_cleanup`; web
`operate|cockpit|terminal|install`; plus `cli` / `core` / `web` / `arch`.

Full gate before opening a PR: see
[`docs/agent/pull-requests.md`](docs/agent/pull-requests.md#local-verification-gate-before-a-pr).

## Navigation Map

| Topic | Doc |
| --- | --- |
| Task authority, checkout mismatch, agent events | [`docs/architecture/task-authority.md`](docs/architecture/task-authority.md) |
| Mutable ops, receipts, repair adoption, tidy | [`docs/architecture/task-operations.md`](docs/architecture/task-operations.md) |
| Registry, lifecycle, substrate evidence, live status | [`docs/architecture/core-subsystems.md`](docs/architecture/core-subsystems.md) |
| Command helpers and adapters | [`docs/architecture/commands-adapters.md`](docs/architecture/commands-adapters.md) |
| CLI composition and supervisor | [`docs/architecture/cli-supervisor.md`](docs/architecture/cli-supervisor.md) |
| Web Cockpit slices, runtime, terminal, speech | [`docs/architecture/web-cockpit.md`](docs/architecture/web-cockpit.md) |
| Durable chat execution: kernel tables, checkpoints, recovery, ownership | [`docs/architecture/durable-execution.md`](docs/architecture/durable-execution.md) |
| Native Cockpit views | [`docs/architecture/cockpit.md`](docs/architecture/cockpit.md) |
| Chat-first direction (chat default; terminal-agent frozen) | [Chat-first](#chat-first) |
| Speech operator setup (not architecture ownership) | [`docs/speech-input.md`](docs/speech-input.md) |
