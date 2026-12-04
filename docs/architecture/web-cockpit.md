# Web Cockpit Architecture

Browser adapter ownership, slices, runtime, terminal, speech, and persistence.

Operator setup for speech lives in [`docs/speech-input.md`](../speech-input.md).


`ajax-web` is the browser Cockpit adapter. It is a vertical presentation adapter
over the same Cockpit projection and task-operation contracts used by Native
Cockpit. It may shape responses for browser ergonomics, but it must not own task
lifecycle rules, registry truth, runtime reconciliation, Git/tmux
interpretation, substrate evidence, operation outcomes, or action policy.

Web Cockpit is a first-class browser operator surface that is dashboard-first.
Opening a task enters one **Task Workspace** — shared task header and task
details, **Ajax Chat**, **Ajax Terminal**, and Diff Review navigation — not a
single-surface terminal page by default. Native Cockpit and Web Cockpit consume
shared Cockpit projections and task-operation contracts; neither surface owns
task truth. The dashboard still leads with task state, required decisions, and
next actions; the workspace then composes the peer modes below.

### Task Workspace (product boundary)

The Task Workspace is the browser product boundary for a selected task handle.
Public hashes remain `#/session/<handle>` (Ajax Chat) and `#/t/<handle>` (Ajax
Terminal). Bare `#/session` is the New Task sheet, not a workspace.

| Surface | Role |
| --- | --- |
| **Task Workspace composition** | Mode selection, per-task view preference, capability fallback, Back and Diff routing, one shared task header, one shared task-details sheet, and composition of task actions, metadata, and harness switching |
| **Ajax Chat** | Multi-harness orchestration chat (Cursor via the `@cursor/sdk` Node sidecar; Codex via its ACP adapter, Pi over its RPC mode, Claude over the Claude Agent SDK sidecar). Default for provisioned, session-capable tasks when orchestration chat is enabled and Terminal is not preferred |
| **Ajax Terminal** | Authenticated raw xterm.js/tmux bridge to the task tmux session. Required for interactive/non-session-capable tasks, when the operator selects Terminal, or when session attach is unavailable |

**Training modal.** The bottom-nav **Local** button replaced the former
Dashboard button and opens the Local modal (`features/training`, whose
`public.ts` exports `TrainingModal` only); the dashboard stays reachable through
the existing Back/dismiss routes and the `#/` hash. The modal shows model
profiles and llama.cpp serving plus a read-only training progress line (run
label, elapsed time, and step progress) while a run is active. All training jobs
and Stop live on the Training page (`#/training`), reached from the modal's
Training button. The Training page leads with a finish-time block for training,
generation, and evals; every secondary section, Pipeline included, sits in a
collapsed disclosure. While open, the modal polls `/api/training/status` every
3s (and never while closed) and uses select-then-confirm for every mutation;
its styles live in `styles/settings.css` under the owned-module ledger, and it
talks to the `/api/training/*` routes whose backend slice is documented in
backend PR #1205.
**Frontend import boundaries (production):** cross-feature coupling goes only
through each feature's `public.ts` (`features/task-workspace/public.ts`,
`features/chat/public.ts`, `features/terminal/public.ts`,
`features/task/public.ts`, `features/settings/public.ts`,
`features/training/public.ts`). Inside Ajax Chat,
`ChatSurface.tsx` is the sole composer of top-level capabilities
(`composer/`, `conversation/`, `scrolling/`, `status/`, `permissions/`,
`elicitation/`,
`model/`, `session/`). Capabilities import `session/public` and shared UI only;
`conversation/` may also import `activity/public`. Raw protocol transport stays
in `features/chat/session/transport/` and does not escape `session/public`.
Task owns the reusable desired-model catalog and `ModelPicker` used by New Task
and harness Switch; Chat owns applying a selected model to the live ACP session.
Settings owns orchestration-chat enablement storage
(`orchestrationChatPreference.ts`); App passes the value to New Task and Task
Workspace. ESLint (`npm run web:lint`) enforces these paths on production files;
tests may import fixtures across boundaries.

Chat and Terminal are peer views of the same task. Neither owns task metadata,
task actions, harness switching, mode preference, or Diff routing. Those stay
with workspace composition (`TaskDetailsSheet`, head-action composition, and
terminal header Details wiring in `features/task-workspace`; terminal footer
`Task details` disclosure remains in `TaskMetaDetails`). Chat-owned CSS lives
under `styles/chat/`; task-details sheet CSS lives under
`styles/task-workspace/`. Both ship through the single `styles.css` manifest.

**Mobile keyboard band (Ajax Chat):** while session chat is mounted,
`features/chat/scrolling` sets `html[data-session-viewport="owned"]` so global
CSS skips the `position: fixed` visual-viewport pin on `.app-viewport` that task
and terminal surfaces use. With the keyboard open on iOS regular Safari (layout
viewport stays full height while `visualViewport` shrinks),
`sessionSurfaceStyle` reserves the keyboard inset as `paddingBottom` on
`.session-chat-surface`; PWA / Android paths where `innerHeight` already
shrinks with the keyboard omit that padding
([#877](https://github.com/mossipcams/ajax-cli/issues/877)). With the keyboard
closed, the session overflow chain uses `100lvh` minus
`env(safe-area-inset-bottom)`, not `100dvh`. Transcript stick-to-live-edge vs
history restore on keyboard open/close stays in `useChatViewport` /
`sessionViewport.ts`. Falsifiable layout rules live in
`styles/app-shell/shell-layout.css` and `keyboardBandPin.test.ts`; scroll
restore behavior in `useChatViewport.test.tsx` and `sessionViewport.test.ts`.

Interactive tasks whose tmux pane is still running the harness agent, and tasks
whose projection is not `session_capable` with no ACP entry point, open
Terminal (`#/t/<handle>`) instead of Chat. ACP-capable tasks whose agent has
exited may still reach Ajax Chat from task details or `#/session/<handle>`; the
host promotes them on attach. A per-task browser preference
(`ajax.web.taskView.terminal` in localStorage) selects Terminal for
session-capable tasks until cleared from task details. Diff Review
Back returns to the mode the workspace selected.

**Pointer policy (workspace composition):** hit-testing for dashboard row
reveals, task-header Details, and workspace swipe-back belongs to
`features/task-workspace` and `features/task`, not Chat or Terminal session
code. Task-list swipe reveals bind `useSwipeReveal` on `.task-row-wrap`
(bubbled touches from the closed row still engage; swipe-right close hits the
wrap while `.task-row.is-revealed` is `pointer-events: none`) and ignore
touchstart inside `.task-row-reveal` so the revealed `ActionBar` stays
tappable. While a row is held, the hook writes its `transform` straight to
`.task-row` once per animation frame and touches React state only on start and
release (#1648); once a horizontal swipe engages, its `touchmove` is
default-prevented so the page does not scroll, and `touchcancel` restores the
pre-drag offset without committing. Terminal-expanded Details stays
in `.detail-header-controls` with explicit `pointer-events` and z-index above
`.terminal-expand-corner`. Workspace swipe-right back is capped when the hash
is already `#/` or `#/p/...` so a settling task surface cannot navigate past
the dashboard; Chat keeps transcript-selection ignore only
(`ChatSurface.tsx`). Touches started in overflowing `.session-tool-output`,
`.session-diff-body`, `.md-block`, and `.md-table-wrap` blocks belong to those
inner scrollers and never arm the workspace page swipe; markdown blocks retain
native horizontal scrolling. The 10px edge arming never applies to touches that
start in text fields (`input`, `textarea`, `select`, `[contenteditable]`) or in
the horizontal `.terminal-keys` and `.interact-panel .action-row` scrollers;
those keep the 48px threshold. A second finger cancels the page swipe.

An optional flag-gated **Cursor SDK orchestration chat** session mode is
specified in [`web-session-behavior.md`](web-session-behavior.md). The
preference defaults **on** (`ajax.web.session.orchestrationChat` in
localStorage; only an explicit `false` disables it). When off, dashboard and
embedded terminal behavior is unchanged.
The browser session client lives under `features/chat/session/transport/`; the
`useChatSession` hook and pure session reducers fold validated protocol v2 frames
into typed `ChatSessionView` state; they retain only unacknowledged prompt IDs,
the last applied transcript cursor, and transient UI state. They do not own the
transcript, prompt queue, or ACP process.

The Settings **Orchestration chat session** toggle (`ajax.web.session.orchestrationChat`,
default **on**, storage in `features/settings/orchestrationChatPreference.ts`)
gates `#/session`, discloses full tool access without approval
prompts for supported agents, and makes task creation provisioned: with it on,
the New task sheet calls `startTask` with `orchestration_chat: true` for the
chosen harness. When the flag is on,
`#/session/<handle>` renders the Task Workspace in chat mode: the shared task
header, then ChatSurface (composition only: live head, transcript, composer,
model chrome, and permission/elicitation slot) for
session-capable tasks that prefer chat; **Ajax terminal** in task details switches
to `#/t/<handle>` and remembers that choice in browser localStorage
(`ajax.web.taskView.terminal`). **Ajax chat** in the footer Task details
disclosure (`TaskMetaDetails`, summary "Task details") and the header Details
sheet (pinned primary tools row outside the scrolling body, same reachability
pattern as Ajax terminal on the session Details sheet) clears the preference and
returns to `#/session/<handle>`. Session routes omit dashboard `.cockpit-chrome`;
the session route scroller owns `env(safe-area-inset-top)` so the shared task
header clears the iPhone notch. The Details sheet is iOS-safe: `.session-details-sheet`
contains overflow and `.session-details-body` scrolls. While the terminal is
fullscreen (`html.terminal-expanded`), the header Details control stays
reachable without permanently reserving terminal band space. From the terminal view
swipe-left opens Diff Review; from chat, Diff Review opens from the Details sheet's
Show diff, and chat keeps swipe-right back.
The browser still does not own transcript/queue.

The chat live head projects server task status, the same `status` and
`status_explanation` the dashboard card shows, from the task detail that
TaskWorkspace loads. A running task reads as working with the server explanation
(for example "Background work running"), and a waiting or errored task reads as
attention. Pending permission or elicitation decisions still take precedence. The
session stream's `busy` flag only stands in for an idle or done server status (the server
has not caught up with a just-sent prompt); a running, waiting, or errored server status always
wins, and `busy` drives the head alone when task detail is unavailable. Each change of `busy`
triggers an immediate task-detail refresh, and while a busy stream and a non-running server
status still disagree, the refresh repeats every 1 second until the server reports running. Task detail also refetches on that 10 second cockpit cadence, so a server status that
changes while the stream is idle still reaches the head. The head label stays `Working` for a server-running task. The server
explanation is shown as the detail line under it only when the stream is idle (for example
"Background work running"); a busy stream shows live activity instead. The quiet `No recent
activity` state applies only to a busy stream, so a server-running head with an idle stream
never shows it.

Cockpit and task-detail reads overlay the live chat status. While a chat task's
`TaskSession` has published activity whose registry report is still pending or
failed, the read applies that activity to a clone of the registry context with
`apply_authoritative_observation_at`; the overlay is never persisted and clears
when the report is applied. Push still reads the registry. The registry
snapshot write for chat activity, the deferred activity queue, and the 1 s
convergence above remain until Matt signs off on the test contracts that pin
them.

When that mode is enabled, agent conversation runs over ACP stdio via the
`ajax-web` ACP adapter, not PTY paste. Model catalog parsing lives in the
`session_models` slice. Authenticated `GET /api/tasks/{handle}/session` WebSocket
upgrade is transport-only: runtime routes resolve the core-backed attach plan,
acquire a `TaskSessionDirectory` handle, and delegate to
`slices::web_session::ws_bridge`, which forwards typed browser commands and
protocol v2 envelopes only. Optional `?cursor=` on reconnect requests incremental
replay; a cold load omits it for a reset attach. A reset snapshot includes only
the newest tail of the retained transcript as chronological event envelopes, and
clients opt in with `?snapshotTail=1` to skip the per-event compatibility replay;
unflagged clients receive the full envelope replay. The browser commits that inline
projection atomically with ready state, advances to the snapshot cursor, and ignores
the identical compatibility envelopes that follow, so its first transcript paint is
already at the live bottom. Older retained history is fetched on demand from
`GET /api/tasks/{handle}/session/transcript`. Resumable snapshots omit the inline
transcript. The host still owns the transcript and cursor; the browser keeps only
the current projection.

The adapter uses the official Rust `agent-client-protocol` runtime for JSON-RPC
framing, request correlation, and typed ACP messages. It initializes with stable
protocol v1 and rejects a peer that selects another version. Session restore is
fail-closed when a stored ACP session id exists: the host tries `session/resume`
when advertised, then `session/load` on rejection. Restore failure surfaces the
typed `ACP restore unavailable` error (`Retry` / `Start fresh`); `session/new`
runs only with no stored id or an explicit Drop/Switch/clear/Start fresh. Trusted
local orchestration auto-approves every ACP
`session/request_permission` on the host by selecting an advertised allow option
(`AllowAlways` when present, otherwise `AllowOnce`; otherwise the standard
cancelled outcome). Auto-answered requests are not surfaced to the browser.
Ajax advertises form elicitation only (`clientCapabilities.elicitation.form: {}`);
URL elicitation is refused on the host. Pending form elicitation is replayed on
reconnect via `pendingElicitation` on the session snapshot and answered through
the browser head form (Accept / Decline / Cancel). After
session create or restore the adapter also sends `session/set_config_option` when
the harness advertises a documented full-access `mode` select value
(`agent-full-access`, `bypassPermissions`, `agent`, or `code`; first match wins)
so agents may stop asking entirely. Legacy `modes` and `session/set_mode` are
intentionally unsupported.

ACP is per harness, not Cursor-only; Pi speaks its own RPC mode instead. The
core launch table (`AcpLaunch`) maps each harness to its transport —
`HarnessTransport::Acp`, and `HarnessTransport::PiRpc` for Pi — and to how it
accepts a model:

| Harness | ACP entry point | Model selection |
| --- | --- | --- |
| Cursor | `node` sidecar over `@cursor/sdk` (not ACP; JSONL over stdio, same shape as the Claude SDK sidecar and Pi RPC) | model catalog from `Cursor.models.list()` through the SDK; live switch via the sidecar's `set_model` command |
| Codex | `codex-acp` | `session/set_config_option` |
| Claude | `node` sidecar over `@anthropic-ai/claude-agent-sdk` (not ACP; JSONL over stdio) | RPC commands `set_model` / `set_effort` through the sidecar |
| Pi | `pi --mode rpc` (not ACP; JSONL RPC over stdio) | RPC commands `set_model` / `set_thinking_level` |

The ACP bridge (Codex) answers `session/set_config_option { sessionId, configId, value }`,
which carries both the model and the reasoning level those harnesses expose as a
**separate** option (`effort`, `reasoning_effort`, `thought_level` — matched by
its `thought_level` category). Cursor has no second axis: its model ids already
name the level. A selection is therefore stored as `model|configId=value`, e.g.
`opus|effort=low`, parsed by `parse_model_selection` in core and applied one
config option at a time.

Cursor chat authenticates as the ajax-web host user. Credentials come from the
`CURSOR_API_KEY` environment variable or the SDK credential store
(`~/.cursor/sdk/auth.json`), and the chat sidecar passes no API key itself.
Sign-in is in-product under **Settings > Cursor**, which shows a server-verified
status — the login sidecar calls `Cursor.me()`, because the SDK's own auth status
only checks expiry locally — plus a Sign in action.

Sign-in runs host-side in `crates/ajax-web/sidecar/cursor_sdk_login.mjs`, following
T3 Code's pattern: the SDK logs in into an in-memory store with `openBrowser`
disabled, and while the login is pending the login URL is shown in the browser. The
minted key is verified against `Cursor.me()` and only then saved; a cancel, a 300s
timeout, or a failed verify leaves the existing credential untouched. The key exists
only inside that Node process — never in Rust, argv, logs, task state, or browser
responses: all sidecar console output and uncaught errors are redacted, and its
stderr is never shown in the UI.

The routes are `GET /api/cursor/auth`, `GET|POST /api/cursor/auth/login`, and
`POST /api/cursor/auth/login/cancel`; each requires a browser session. Chat
authentication failures point back at Settings > Cursor.

#### Agent sign-in status

`GET /api/agent-auth` reports whether each harness is installed on the host and
signed in, in the fixed order `claude`, `codex`, `cursor`, `pi`. It requires a browser
session and is read-only: it never logs in, logs out, or passes credentials to a CLI.
Each probe runs on the host with a fixed argv (no shell) against the binary resolved
by `resolve_program`, with stdin closed and a 10s timeout, and the four probes run
concurrently. Every request probes fresh, so a sign-in completed in Settings is visible
on the refetch that follows it.

- Claude: `claude auth status --json`; `signedIn` is its `loggedIn` field.
- Codex: `codex login status`; `signedIn` is the exit status.
- Pi: `pi auth check --provider <provider> --json --no-refresh`, where the provider is
  the prefix of the default Pi model; `signedIn` is `status == "ready"`, and a ready
  probe's `detail` names the provider it checked (`Checked default provider <provider>`).
- Cursor: the existing `CursorLogin` status; `signedIn` requires a present, valid key,
  and a key Cursor rejects reports `Cursor rejected the saved key`.

`signedIn` is `null` when the probe could not decide (timeout, unparseable output, or a
probe error); `installed` is `false` when the binary does not resolve. `detail` is a
short operator-facing hint such as ``Run `claude auth login` on the host``. No account
identifiers (email, organization, account id), tokens, or raw CLI output leave the host:
the endpoint returns only the `harness`, `installed`, `signedIn`, and `detail` fields.

Codex is reached through its Agent Client
Protocol adapter, a separate install:
`@agentclientprotocol/codex-acp`. `ajax doctor` reports it as `acp:codex` and
names the package when it is missing, and the host falls back to
`npx -y <package>` so a host without the global install still gets a session.

#### Pi RPC transport

Pi is not reached through ACP. Ajax launches `pi --mode rpc -na [--session-id <id>]`
as a child process and speaks Pi's JSONL RPC mode over its stdio (one JSON object
per LF-terminated line; framing splits on LF only). The core launch table selects
the transport: `AcpLaunch.transport` is `HarnessTransport::PiRpc` for Pi,
`HarnessTransport::Acp` for Codex, and the `@cursor/sdk` sidecar transport for
Cursor. Pi stays a chat-capable
harness: `acp_launch_for_agent(Pi)` still returns `Some`, which is the "supports
Ajax Chat" test across the code base.

- Install: `npm install -g @earendil-works/pi-coding-agent` (provides the `pi`
  binary). `ajax doctor` reports it as `rpc:pi` and names that install command
  when it is missing; Codex keeps `acp:codex` for its bridge.
- Handshake: on spawn Ajax sends `get_state`, `get_available_models`,
  `get_available_thinking_levels`, and `get_commands`, correlated by id. The Pi
  model catalog comes from this handshake, not from an ACP `session/new`. The
  `get_state` result (with its `data.sessionId`) is required; the other three
  degrade to empty lists when missing.
- Session identity: Pi's own session id IS the Ajax session id — the native ids
  the old bridge handed out were already Pi's, so stored sessions keep resuming.
  Restore relaunches with `--session-id <id>` and is fail-closed: if Pi comes
  back with a different session id, spawn fails with the typed `ACP restore
  unavailable` error (`Retry` / `Start fresh`) and never silently starts a fresh
  session. Pi writes no session file until the first message, and `--session-id`
  uses the stored id and creates the session when it is missing, where
  `--session` would fail with `No session found` (#1283).
- Model and thinking level: Pi's models are advertised as one `model` select
  whose values are `provider/id`; thinking levels come from
  `get_available_thinking_levels` and are advertised as a `thought_level` select
  (ThoughtLevel category). Changes go through Pi's `set_model` (provider +
  modelId) and `set_thinking_level`. A persisted pin has the same form as for the
  other harnesses, e.g. `provider/id|thought_level=high`. A pin that cannot be
  applied is reported as a model-apply error and does not fail the spawn; the
  later steps of the pin still apply.
- Usage: after each finished prompt Ajax calls Pi's `get_session_stats` (2 second
  cap) and emits a context-usage update (`contextUsage.tokens` /
  `contextWindow`) before the finish event, so the live head meter works; when
  the stats are missing, the finish is delivered without a usage update.
- Cancel maps to Pi's `abort`, and the run ends with stopReason `cancelled`. Run
  completion is Pi's `agent_settled` event.
- Permissions and elicitation: Ajax launches Pi with `-na` (no approve), so Pi RPC
  mode surfaces no permission or form-elicitation requests to the browser; the
  Pi variant rejects permission/elicitation responses.
- Known gaps, stated as such: image/audio prompt blocks are not forwarded to Pi
  yet (a placeholder line is sent); Pi extension UI records (`setStatus`,
  `setWidget`, ...) are ignored.

#### Claude Agent SDK transport

Claude is not reached through ACP and no longer needs the old
`claude-agent-acp` bridge package. Ajax runs a small Node sidecar (embedded in
the `ajax-web` binary, started with `node --input-type=module -e`, so no file is
written to disk) that wraps the Claude Agent SDK (`@anthropic-ai/claude-agent-sdk`) in one
long-lived streaming-input `query()` per chat session. The sidecar speaks the same
LF-delimited JSONL command/response framing the Pi RPC child uses, so the Rust
side shares the same process wrapper, session driver, and client core; Claude's
Rust layer maps SDK messages to adapter events. The transport is chosen by the
core launch table: `AcpLaunch.transport` is `HarnessTransport::ClaudeSdk` for
Claude (still `Some` from `acp_launch_for_agent`, which is the "supports Ajax
Chat" test).

- Install: Node.js 20 or newer on `PATH` plus
`npm install -g @anthropic-ai/claude-agent-sdk`. The host resolves the SDK
  from the user's global npm root (queried from the home directory, never
  from a task worktree), preferring the direct `@anthropic-ai/claude-agent-sdk`
  package and falling back to the copy nested in
  `@agentclientprotocol/claude-agent-acp` (how it kept working on machines with
  the old bridge still installed) and passes its absolute path to the sidecar; a
  missing SDK fails the spawn with an error naming that install command.
  `ajax doctor` reports it as `sdk:claude`
  (checking `node`) and no longer reports an ACP check for Claude; Codex keeps
  `acp:codex` and Pi keeps `rpc:pi`.
- Auth: the SDK uses the operator's existing Claude login — Ajax configures no API key. It also loads the operator's Claude settings (user, project, local), so hooks, plugins, MCP servers, and CLAUDE.md apply to Ajax-started sessions as in the Claude CLI.
- Handshake: on spawn Ajax sends `init {cwd, model?, resume?}`, whose response carries the session id, the models advertised by `supportedModels()`, the commands, and the SDK initialization result. The turn commands are then `prompt`, `abort`, `set_model`, `set_effort`, `get_context_usage`, and `shutdown`; every SDK message the query yields is forwarded verbatim as an event.
- Session identity: the Claude session id IS the SDK session id — sessions created under the old bridge keep resuming. Restore relaunches with `resume: <id>` and is fail-closed twice: the sidecar looks the session up with the SDK's `getSessionInfo(id, { dir: cwd })` before resuming (a throwing or timed-out lookup degrades to resuming; an SDK without `getSessionInfo` skips the check), and the client rejects a resume that answers with a different session id. Both surface as the typed `ACP restore unavailable` error (`Retry` / `Start fresh`) and never silently start a fresh session.
- Model and effort: the model select is the SDK's advertised models (`default`, `opus`, `sonnet`, `haiku`, variants like `claude-fable-5-1[1m]`); the effort select (ThoughtLevel category, id `effort`) offers low, medium, high, xhigh, and max — a fixed list for now. The option ids `model` and `effort` are the same ids the old ACP bridge advertised, so persisted pins such as `opus|effort=low` keep working. `set_model` rejects a value the SDK did not advertise; `set_effort` rejects levels outside the list. A pin that cannot be applied is reported as a model-apply error and does not fail the spawn; later steps of the pin still apply.
- Usage: text and thinking arrive as stream deltas (repeated text inside `assistant` messages is ignored so nothing shows twice); tool calls open from the stream and complete from the `tool_result` message. The `result` message ends the turn and carries the usage, which becomes a context-usage update (used = input + cache creation + cache read + output tokens, window = the model's `contextWindow`) delivered before the finish; an aborted turn's all-zero usage is skipped so cancelling does not reset the context meter.
- Cancel maps to the SDK's `interrupt()`: the interrupted turn ends with a result whose stopReason is `cancelled`, and the same sidecar process accepts the next prompt — no respawn.
- Permissions and elicitation: the sidecar auto-allows every tool permission request (trusted-local, equivalent to the host auto-approve) and always declines MCP elicitation requests (a known gap — the ACP path showed them as a form); the Claude variant rejects permission/elicitation responses.
- Security notes: the sidecar never resolves an SDK module itself — the host resolves the SDK from the user's global npm root queried from the home directory, so a repository `.npmrc` or `node_modules` in a task worktree cannot redirect module loading; the sidecar loads only the explicit absolute `--sdk-module` it is given (exclusive: if that fails to load nothing else is tried; with none given it refuses); child stdout lines are capped at 16 MiB for both the Pi and Claude children, with the overflow discarded as an error record.
- Known gaps, stated as such: image/audio prompt blocks are not forwarded (a placeholder line is sent); sub-agent (nested tool) traffic is dropped; effort levels are a fixed list.

Harness binaries are resolved through `adapters::program`: the server's own
`PATH`, then the operator's login shell. `ajax-cli web` runs under launchd
(`ajax-cli web service`) or another service manager, so a version manager
moving `codex` or an adapter between node versions would otherwise make a
harness silently invisible — which the catalog
then reported as "no models". Each mapping also names the harness CLI that *could*
serve ACP natively (`codex`, `claude`, `pi`), and the host prefers that CLI as
soon as its `--help` advertises an `acp` subcommand — asked rather than
attempted, because an unknown argument is a prompt to some CLIs. A harness with
no mapping keeps the tmux send-keys launch, and when no candidate program can be
spawned the host reports an install hint rather than a spawn error.

A session with no operator-chosen model runs the harness default: Cursor spawns
its `@cursor/sdk` sidecar on the catalog's default model. Bridge harnesses are
left to pick for themselves.

A provisioned start (`orchestration_chat: true`, no send-keys) is therefore
offered for every mapped harness, and session attach admits any task whose agent
has an ACP launch **and** whose registry metadata carries the provisioned bit.

Cards and task detail carry that same answer as `session_capable`, so the browser
opens chat for provisioned tasks the host will attach. An interactive task with
a live harness in tmux opens its terminal instead; a session URL for that case
falls back to the terminal route. `session_capable` stays the provisioned bit and
is not cleared when an ACP child exits; Ajax chat also stays visible in task
details for ACP-capable agents before promotion.

The **New task** sheet is two steps: repository/title/harness, then a model page
listing the full `GET /api/session/models?agent=` catalog for that harness.
Bridge harnesses show a reasoning level beside the model list when the handshake
advertises one. Cursor collapses effort and Fast out of its catalog ids:
`GET /api/session/models?agent=cursor` serves unique model bases
(`composer-2.5`, `grok-4.6`, …) with optional `efforts[]` and `hasFast` derived
from exploded `Cursor.models.list()` catalog entries; thinking ids such as `claude-opus-5-thinking`
stay separate from their non-thinking base. The picker shows one row per base, an
**Effort** row when multiple levels exist (live `thought_level` unioned with
catalog `efforts[]` when connected so sparse live choices cannot hide advertised
Grok levels, otherwise catalog `efforts[]` when the selected base has more than
one), and a **Fast** Off/On row when live
boolean Fast is advertised or the catalog row has `hasFast` (default Off; Auto is
never Fast). New Task and Switch persist pipe-form `session_model` such as
`grok-4.6|effort=high|fast=false`. In-band apply maps that full selection onto
advertised `configOptions`: send base plus effort/Fast when that split-axis
contract exists; otherwise send one exploded catalog id that matches the whole
Cursor intent (`claude-opus-5-thinking-high` for
`claude-opus-5-thinking|effort=high|fast=false`). Reject before ACP when neither
is an exact full match. After a successful apply, `snapshot.model` stays the
harness `currentValue`; task `session_model` storage keeps Ajax collapsed
pipe-form. The catalog endpoint serves the complete list — Cursor from its collapsed SDK
model catalog, the bridges from their own `session/new` handshake.

That handshake costs a short-lived bridge process, so the catalog is cached
against the **harness CLI version** rather than a clock: each request reads
`<harness> --version` (cheap), reuses the stored catalog when it matches, and
re-reads the catalog only after the harness has been updated. A version that
cannot be read is never treated as a cache hit.

The chosen selection is stored on the task (`session_model` metadata) and applied
when its session starts; `POST /api/tasks` validates its shape and rejects a
model for an agent with no ACP launch. Bare `#/session` opens the same New Task
sheet as the dashboard (orchestration chat pre-selected when the flag is on);
the duplicate Cursor-only Session Starter is removed
([#911](https://github.com/mossipcams/ajax-cli/issues/911)).

The sheet card follows the grabber one to one while the finger is down: the drag
hook writes the card transform through a ref, at most once per animation frame,
with no React state per move; the card carries `is-dragging` for the drag so no CSS
transition runs. Release dismisses when
the downward offset passes 96px or the downward release velocity over the last
100ms is at least 0.5px/ms ([#1616](https://github.com/mossipcams/ajax-cli/issues/1616));
otherwise the card springs back on the sheet duration and easing. Upward drag
rubber-bands rather than hard-stopping at rest. On dismiss the latest offset is
painted synchronously before the exit starts, so the exit animation begins at the
finger.

`POST /api/tasks/{handle}` with `{ "agent" }` is **Harness Switch**. A `model`
field is refused (`unsupported_capability`). Same-harness Switch is refused;
connected model, effort, and Fast changes use the composer controls. Cross-harness
Switch clears the prior harness model pin, resets backend context on the live slot
(cancel in-flight work, shut down the old ACP child, spawn the new harness with
empty context), and keeps the TaskSession slot and stored transcript; with no live
slot, persist `agent` with `session_model: None` and clear the stored resume id so
the next attach uses `session/new`. Switch is refused for a task that was launched
interactively, because that task's agent is live in its tmux pane and the registry
must not name a harness that is not the running process.

When spawn argv or resume/load leave a model that does not match the operator pin
(for example Cursor CLI default Composer Fast while Grok High was chosen), a live
healthy child keeps running and the pin is applied in-band. When the child is
dead and a stored resume id exists, the host restores that id and applies the pin
in-band on the restored session — never silent `session/new` behind the
transcript ([#979](https://github.com/mossipcams/ajax-cli/issues/979),
[#1151](https://github.com/mossipcams/ajax-cli/issues/1151),
[#1179](https://github.com/mossipcams/ajax-cli/issues/1179)). Fresh
`session/new` without resume runs only when no stored id exists or the operator
explicitly starts fresh (Drop, cross-harness Switch, `/clear`, Start fresh).
Missing model control on a restored or live session is a typed pin-apply error,
not a license for `session/new`.
When in-band apply fails because a requested value is not advertised, the host
emits a typed error, keeps the child running, and leaves `session_model` as the
operator pin ([#997](https://github.com/mossipcams/ajax-cli/issues/997)).
Ajax advertises `clientCapabilities.session.configOptions.boolean: {}` on ACP
`initialize` (filesystem and terminal capabilities remain false); the Cursor SDK
sidecar has no ACP `initialize`. Protocol v2 snapshots carry `sessionConfigOptions` as
the live connected-control contract and optional `availableCommands` as the live
slash-command contract (pass-through on `session/prompt`; not transcript) and optional
`promptCapabilities` as the live rich-prompt attach contract (from ACP initialize; not
transcript) and optional `sessionTitle` as live agent-reported session state (from ACP
`session_info_update`; on the v2 snapshot wire but not rendered in workspace header chrome;
not transcript or Core task truth). New Task still lists models from
`GET /api/session/models`. `snapshot.model` is the model option's `currentValue`
only. In-band refusal leaves `session_model` as the prior restart pin and
`snapshot.model` on harness-reported evidence.

**Slash commands (ACP).** When `snapshot.availableCommands` is present, the chat
composer offers prefix completion for advertised `/name` commands (Tab, Enter, arrow
keys, and tap-to-insert on iOS Safari). Submitting `/name` plus optional args sends
that exact string on `session/prompt`; Ajax does not parse or rewrite slash input.

**Rich prompt content (ACP).** When `snapshot.promptCapabilities` advertises `image`
and/or `embeddedContext`, the chat composer exposes a tappable Attach control
(iOS Safari–safe; not hover-only) and accepts image paste when `image` is
advertised. The file picker attaches `image` blocks when `image` is advertised
and embedded `resource` bodies when `embeddedContext` is advertised; it does
not synthesize `resource_link` stubs for local files. `resource_link` remains
valid on the host wire for real URIs supplied by agents or other surfaces.
Submitting still requires typed text and sends
`{ type: "prompt", text, clientMessageId, contentBlocks? }`; the browser
downscales/compresses attached photos so the JSON frame fits the 8 MiB WebSocket
cap (with headroom for typed text and up to eight image blocks) before send. If
compression cannot fit the frame, the composer keeps the attachment and surfaces a
specific error (not the generic “shorten the message” prompt). The host
revalidates frame size, base64, image MIME/format, block count, and advertised
capabilities before mapping to ACP. Queued attachment bytes stay in memory only
and are not written to `localStorage`. The host forwards a full ACP
`ContentBlock` array and keeps JSONL to text plus attachment names only.

**Non-text output (ACP).** Agent/user/thought message updates and tool-call content may
carry `image`, `resource_link`, or embedded `resource` blocks. The host maps them into
`message.contentBlocks` and extended `tool_call.content` wire payloads (text and diffs
unchanged). JSONL omits redundant base64 when a durable `uri` is present; otherwise image
data stays on the replayed event. Ajax does not advertise or render ACP `terminal/*`
embeds.

**Session title (ACP).** When `snapshot.sessionTitle` is present, the host carries it on
the live session snapshot for protocol consumers. The task workspace header shows only the
Core task title (`detail.title` / handle); it does not render `sessionTitle`. Agents often
mirror the first prompt there, so displaying it duplicated the task identity and blew up
header chrome ([#1055](https://github.com/mossipcams/ajax-cli/issues/1055)). It does not
rename the task in Core or replace the Ajax handle.

**Session close (ACP).** When the agent advertises `sessionCapabilities.close`, the
host sends `session/close` only on terminal ends: task Drop and cross-harness Switch.
Restore-safe idle eviction (persisted ACP session id plus advertised
`session/resume` or `loadSession`), `ajax-web` restart, and child-death respawn
detach stdio without close so `session/resume` / `session/load` can restore the
stored id ([#1061](https://github.com/mossipcams/ajax-cli/issues/1061),
[#1181](https://github.com/mossipcams/ajax-cli/issues/1181)). Harnesses that never
advertised restore are not idle-evicted; host-caused restore failure is a defect.
Close ends the ACP session on the child only; Ajax task truth, stored transcripts,
and tmux terminals are unchanged. Close failure or timeout still tears down the
child and surfaces a session error event.

**Connected model controls (MVP).** When `snapshot.sessionConfigOptions` advertises
model, effort/thought-level, and/or Fast options, the chat composer hotbar exposes
pessimistic pickers bound to those descriptors only. Each pick sends WebSocket
`set_config_option` with the exact advertised `configId` and string or boolean
value; the UI keeps the last confirmed value until a replacement snapshot arrives.
After ACP accepts the change, the host replaces the complete advertised option
list, derives pipe-form restart storage from the confirmed descriptors, and persists
`session_model` through the existing core operation. Refusal does not persist or
change confirmed browser state; persistence failure keeps the live change and
reports a warning. New Task and idle catalog selection still use only
`GET /api/session/models?agent=` — there is no second option-catalog endpoint.

**Harness Switch (MVP).** Cross-harness Switch in task details sends only the target
harness (no model picker). It clears the prior harness model pin, resets ACP
context, and keeps the transcript. Same-harness model changes use the connected
composer controls (`set_config_option`), not Switch.

Orchestration chat transcripts, the stored session id and model, prompt
ownership and idempotency, and dispatch checkpoints persist in the registry
database tables described in `docs/architecture/durable-execution.md`, not in
tmux; legacy `web-session/<encoded-handle>.jsonl` and `.prompt-ledger.json`
files are imported once on first use. Completed mutation `request_id` outcomes
are persisted to `<state_dir>/operation-outcomes.json` (bounded count, 24 h) so
a retry after a web host restart replays the original outcome. The
`web_session` slice owns per-task session runtimes (`TaskSessionDirectory` +
one `TaskSession` Tokio command loop per handle): FIFO prompt queueing,
request-ID-correlated one-in-flight turns, durable terminal-before-next
advancement, cancellation, model switching, permission answers,
elicitation answers,
  idempotency, subscriber fan-out, idle LRU retention, ACP child-exit reconciliation,
  transactional replacement, and transcript cursors.
Persistence lives in `adapters::web_session_store` (transcript, session meta,
prompt ledger) on top of the registry database. ACP stdio and typed
request/notification I/O remain in `web_session_acp`; the slice maps
`AcpClientEvent` values into persisted session events and normalizes streamed
agent/thought text to full-content updates with stable host `itemId` values
before persistence.

### Per-task Docker sandbox

`GET /api/tasks/{handle}/sandbox` returns `{ "ok": true, "enabled", "lockedByEnv" }`
for the task's worktree. `POST /api/tasks/{handle}/sandbox` with `{ "enabled" }`
stores the per-task opt-out and returns the same shape. Both use the browser-session
cookie like other protected `/api` routes, and core resolves the handle to its
worktree. When `AJAX_SANDBOX=off` locks the setting, POST returns `409` with
`ok: false` and an error that names `AJAX_SANDBOX`, and writes nothing. Storage
failures, such as an unset `HOME`, return `500`.

The opt-out is a marker file at `~/.config/ajax/unsandboxed/<task key>` holding the
worktree path. Launch sites for Web Chat (ACP, Claude SDK, Cursor SDK, and Pi RPC)
resolve `task_sandbox::sandbox_enabled_for(worktree)`, so a marker launches that
task's agent natively. Task-less probes and tmux task agents keep the global
decision. Dropping the task removes its marker. The marker is host-only and is not
mounted into containers.

The chat task's details sheet shows a **Docker sandbox** switch that reads and writes
this route. A change applies on the next agent launch, so the sheet shows
`Restart agent to apply` until the operator uses the existing **Restart agent**
action. When the env locks the setting, the switch is disabled and the sheet says
the sandbox is off for every task.

Accepted risk: a sandboxed agent can reach this route over loopback with full
control ([#1413](https://github.com/mossipcams/ajax-cli/issues/1413)). It could
therefore switch off its own task's sandbox and restart itself.

### Agent browser (ajax-browser)

The `ajax-browser` crate (`crates/ajax-browser`) owns the Chrome DevTools Protocol
connection (chromey) and an rmcp MCP server. It depends on no Ajax crate (task
identity is an opaque string); only `ajax-web` uses it, and `ajax-web`'s
`architecture.rs` test enforces that direction.

- Chrome is spawned by `ajax-browser` itself, headless (`--headless=new`, the
  default) or headed (see Phase 4),
  remote debugging on 127.0.0.1 with port 0 read from `DevToolsActivePort`,
  never `--enable-automation`, own process group. `ajax-web` launches it
  lazily on the first browser tool call; Chrome exit means the next call
  relaunches and restores tabs (calls during relaunch get `browser restarting`).
  There is one persistent profile: macOS
  `~/Library/Application Support/ajax/browser-profile`, elsewhere
  `<state_dir>/browser-profile`. `AJAX_BROWSER_CHROME` overrides the Chrome binary.
  Chrome outlives a server restart (own process group, hub held in a static), so
  every launch first reclaims the profile: when `SingletonLock` names a live
  process whose command line carries this profile's `--user-data-dir`, it gets
  SIGTERM (SIGKILL after 5s) and the `Singleton*` files are removed; otherwise
  the new Chrome would hand off to the orphan and never write
  `DevToolsActivePort`.
- Viewport is mobile or desktop through `Emulation.setDeviceMetricsOverride`. Mobile
  follows the viewer's pane size (CSS width, height, and dpr from the socket
  `hello`, default 390×844 dpr 3 when nobody is watching); desktop is 1280 CSS px
  wide with the pane's aspect ratio for height. In the mobile viewport every page
  gets an Android Chrome mobile user agent (Chrome major from the running browser,
  `Mobile Safari/537.36`) plus matching UA client-hint metadata (`mobile: true`,
  platform Android), headed and headless; desktop headless only replaces
  `HeadlessChrome` with `Chrome`. Focus emulation is on for task pages.
- Tabs belong to task handles (one owner per tab; popups join the opener's task).
  The registry persists to `<state_dir>/browser-tabs.json` and is restored on
  launch. A harness switch keeps the tabs because identity is per task, not per
  harness.
- Input is real CDP input only (`Input.dispatchMouseEvent` / `dispatchKeyEvent`
  / `dispatchTouchEvent` / `insertText`); page JS is used only for read-only state.
- MCP endpoint: its own plain-HTTP listener on `127.0.0.1:8797`
  (`AJAX_BROWSER_MCP_PORT`), path `/mcp`, started by the ajax-web runtime
  (`runtime/browser.rs`) — not the TLS cockpit listener. The Host header must be
  loopback (else 403) and `Authorization: Bearer <token>` is required (else 401).
  Stateless streamable HTTP (no MCP session ids), so it survives ajax-web
  restarts while session shims keep harnesses alive. Bind failure logs a warning
  and harnesses simply get no browser tools (dev and stable both running).
- Token = `hex(sha256(secret || 0x00 || task worktree path))`, secret in
  `<state_dir>/browser-mcp-secret` (0600, 32 random bytes). The resolver maps a
  token to the task whose worktree path matches and uses the task's qualified
  handle for tab ownership. Threat model is accident prevention on loopback.
- Tools: `browser_snapshot {delta?}`, `browser_navigate {url}`, `browser_click
  {ref}`, `browser_fill {ref,text}`, `browser_press {key}`, `browser_scroll
  {dx?,dy}`, `browser_tabs {action list|open|close|switch, url?, tab?}`,
  `browser_screenshot {}` (JPEG). Snapshot is a compact accessibility outline
  with `[e<id>]` refs; delta mode returns +/- lines.

Harness registration is handled in
`adapters/web_session_acp/browser_mcp.rs` (process-wide registration installed
after the listener binds). JsonlProcess children (Claude SDK, Cursor SDK, Pi RPC)
get `AJAX_BROWSER_MCP_URL` and `AJAX_BROWSER_TOKEN` — sandboxed via `docker -e`,
unsandboxed/shim via process env. Claude sidecar -> `options.mcpServers.ajax_browser`
(type http); Cursor sidecar -> `mcpServers.ajax_browser` on
`Agent.create/resume`; Pi -> ajax-web merges an `ajax_browser` entry into
`~/.pi/agent/mcp.json` (url, `Authorization: Bearer ${AJAX_BROWSER_TOKEN}`,
exposure direct; never rewrites a file it cannot parse; atomic rename). ACP
harnesses (Codex) get an `McpServer::Http` named ajax_browser with the bearer
header on session/new, load and resume when the agent advertises
`mcpCapabilities.http`.

**Live view (Phase 2, read-only).**
- Hub events and `BrowserHub::live(handle, max_w, max_h)` follow the task's active tab, never launching Chrome or creating a tab; one live view per task (a new one ends the previous).
- Per-task frame ring of 50 JPEGs (quality 50) captured after navigate/click/fill/press/scroll/tabs open/switch; MCP results end with `frame: <id>`.
- `GET /api/tasks/<handle>/browser` WebSocket behind the same cookie and Origin checks as `/terminal`: client `hello {width,height,dpr}` and `ack`, server binary JPEG frames plus JSON `tabs`, `viewport`, `action {kind, rect}`. At most one frame in flight — the next frame and the CDP screencast ack happen only after the client ack (no backlog on slow links). The screencast restarts on every tabs change. A failed start retries (5 x 200ms), and a (re)started screencast that sends no frame within 500ms is restarted again, up to 5 times, so navigations started by a tap, which emit tabs at navigation start, still repaint.
- `GET /api/tasks/<handle>/browser/frames/<id|latest>` returns image/jpeg; immutable cache for ids, no-store for latest, 404 when absent.
- Web: route `#/t/<handle>/browser` (TaskBrowserView in features/browser, a WorkspaceStack surface rendered by app/routes/TaskBrowserRoute.tsx) is chrome-less like chat: no cockpit header or bottom nav, safe-area top spacer, edge-to-edge canvas, and a bottom `BrowserToolbar` with row 1 status (`Agent driving · <host>`, `You're driving`, `<handle> is driving`, or `Global browser in use`) plus Take over/Release, row 2 Done/Back/Forward/Reload/Keyboard/Chat/Tabs and optional task-details trigger. Below the toolbar, the task's real Ajax Chat (`ChatSurface` from app/routes/TaskBrowserRoute.tsx) fills ~48% of the height with its composer pinned at the region bottom (owning the bottom safe area); a Chat toggle on row 2 hides the region so the canvas expands, default open. Entry points are the task details sheet `Browser` button (chat and terminal modes), the chat head `Browsing <host>…` row with a frame thumbnail and live dot while a browser tool runs, and browser tool cards with frame thumbnails that open a full-screen viewer with `Open live view`. Turn summaries count `visited N pages` / `filled N forms`.
- Known gap: the Cursor mapper drops array-shaped MCP results, so Cursor tool cards may lack thumbnails.

**Takeover and help (Phase 3).**
- One takeover lock per browser, `agent` or `user(<handle>)`. While a user holds it every agent's navigate/click/fill/press/scroll and tab open/close/switch fail fast with `user has control of the browser...`; snapshot, screenshot and tab list stay allowed. After release the driven task must call `browser_snapshot` before its next action (`The user changed the page...`).
- Browser socket client messages `take`, `release`, `tap {x,y}`, `touch {phase: start|move|end|cancel, x,y}` (same CSS px space as tap), `scroll {x,y,dx,dy}`, `text {text}`, `key {key}`, `tab {id}` (viewport CSS px, real CDP input to the task's active tab, only while that task holds the lock; input errors are logged and never close the socket). The server adds `lock {holder, handle?}` events.
- `browser_request_help {reason, needs_headed?}` injects a permission ask (`ajax-browser:help:<nanos>`, title `Help in the browser`) into the task's chat session; ajax-core keeps it pending across turn end so the task shows Needs input. Answers never reach the harness: approve takes the lock for that task, reject queues `The user declined the browser help request...`. On release the continue prompt (`...Call browser_snapshot, then continue.`) goes to the help task and to every agent refused while the user drove, through the TaskSession FIFO.
- Web: the bottom toolbar row 1 reads `Agent driving · <host>` + `Take over`, `You're driving` + `Release`, or `<handle> is driving`; row 2 holds navigation and keyboard controls (disabled unless driving) and a tab-picker when more than one tab is open. While driving, taps map through the drawn frame to page coordinates; in the mobile viewport a finger is sent as CDP touch (start, rAF-coalesced moves, end/cancel) so the remote page scrolls natively with momentum and gets real touch events, while the desktop viewport keeps taps and rAF-coalesced scrolls. A hidden 16px input carries the iOS keyboard. A help ask renders `Open browser` (approve, then `#/t/<handle>/browser`) and `Not now` in the chat head.
- The lock is not released when the socket drops (switching to a password manager on iOS closes it); the user releases explicitly. `needs_headed` asks use `ajax-browser:headed:<nanos>` and add `Switch to headed`.

**Headed mode and global browser (Phase 4).**
- Settings `{mode: headless|headed, viewport: mobile|desktop}` persist in `<state_dir>/browser-settings.json`. A settings change, `Restart browser` and `Reset profile` relaunch Chrome on the same profile: tabs are snapshotted (live URL + owning task), Chrome closes and relaunches in the new mode, tabs reopen with each task mapped to its new target ids, and live views reattach their screencast. Calls during the relaunch get `browser restarting`; page-only state (forms, scroll) is lost. `Reset profile` also deletes the profile directory, which signs out of every site.
- Headed adds `--disable-backgrounding-occluded-windows --disable-renderer-backgrounding --disable-background-timer-throttling --no-startup-window`, creates tabs with `Target.createTarget {background: true}` and never calls `Page.bringToFront`, so Chrome does not take focus on the Mac.
- HTTP: `GET`/`POST /api/browser/settings` (POST merges `{mode?, viewport?}` and returns the new settings), `POST /api/browser/restart`, `POST /api/browser/reset-profile`; browser-session cookie and Origin checks like the other POST routes; 503 when the browser is unavailable.
- Taskless browser chat: `GET /api/browser/chat/<agent>` (`<agent>` = `claude` | `codex` | `cursor` | `pi`) upgrades to the same WebSocket session protocol as task chat but creates no Ajax task. The session uses handle `@browser:<agent>`, cwd `<state_dir>/browser-chat`, and query params `model` (default `auto`), `cursor`, and `snapshotTail`. Browser MCP resolves that cwd to owner `@global`, so the agent drives the global tabs. `@browser:*` handles count as owned sessions (never pruned or killed by task cleanup). Help asks and release-continue prompts targeting `@global` route to the most recently attached browser chat session.
- Both browser sockets send `mode {mode, viewport}` at start and after every relaunch. The global socket `GET /api/browser` drives the browser as owner `@global`, also sends `all_tabs {tabs:[{id,url,title,active,owner}]}` at start and on every tab change, and is the only socket that accepts `navigate {url}` (user lock required; opens a tab when `@global` has none). Both sockets accept `history {action: back|forward|reload}` while the connecting client holds the user lock. While that client drives, the server sends `fields {rects:[{x,y,width,height}]}` after each handled tap/touch end or cancel/scroll/text/key/tab/navigate/history/take input and on a 700ms timer when rects change (viewport CSS px, same space as `tap {x,y}`); when the lock is released or lost, it sends `fields {rects:[]}` once. Live screencast frames are JPEG quality 80. Navigate, history, and tab-switch failures send `error {message}` on the socket without closing it; other input errors are logged only.
- Web: Settings > Browser has Mode and Viewport (arm-then-confirm `This will reload open tabs`), `Restart browser`, destructive `Reset profile` (confirm `Signs you out of every site`) and `Open browser`. `#/browser` (GlobalBrowserView, rendered by app/routes/GlobalBrowserRoute.tsx) is chrome-less full height like chat: safe-area top spacer, edge-to-edge canvas, and a bottom two-row `BrowserToolbar` — row 1 is the address field (host/title when blurred, full URL when focused; disabled with Take over when another handle drives), row 2 is Done/Back/Forward/Reload/Keyboard, Ask agent (Ask opens a docked chat-first panel under the page with harness tabs (Codex/Claude/Cursor/Pi), a model chip that opens the model list (the catalog default is preselected), a hint, and a composer. The first send opens a taskless chat on `@browser:<agent>` over `/api/browser/chat/<agent>?model=` and delivers that message as its first prompt (the session, and so the agent process, only starts on send). The last harness and model are remembered in localStorage. The chat shows a `<Harness> · <model>` row with New chat; when the agent's turn starts the view releases its lock so the agent drives the global browser, and takes it back once the turn ends so touch, Back/Forward and Reload work again; no task is created), and a tab picker listing every tab as `<title or host> · <Global | handle>` when two or more exist (`Global` tabs take over and switch, task tabs open `#/t/<handle>/browser`). Submit takes over when needed then navigates (`http://` for localhost, IP literals, `[::1]` and `.local`/`.test`/`.internal`, otherwise `https://`) with socket `error` messages above the address row; errors clear on the next address submit, tab pick, or when the active tab's URL changes (repeated tabs messages no longer clear it). The global view auto-takes when the agent holds the lock. The empty state shows `No page open`, `Enter an address below.`, and the `Headless · Mobile` mode line. A task strip reads `Global browser in use` while `@global` drives. A `needs_headed` help ask adds `Switch to headed` (arm-then-confirm; posts mode headed and does not answer the ask).

### Task-session module ownership

Production sources under `slices::web_session` split orchestration-chat by
mechanism. Architecture tests in `crates/ajax-web/src/architecture_web_session.rs`
enforce the forbidden-import table below.

| Module | Owns |
| --- | --- |
| `protocol` | v2 snapshot/event envelopes |
| `acp_map` | ACP update → `SessionServerEvent` |
| `normalize` | host stream normalization / item ids |
| `acp_usage` | usage dedupe |
| `acp_slot` | live ACP child and advertised session capabilities |
| `prompt_queue` | active/queued prompt and durable ledger ownership |
| `session_evidence` / `session_error` | activity/fault evidence and typed failures |
| `replay` | cursor replay planning |
| `transcript` | in-memory cursor and permission filter |
| `ws_bridge` | socket forward to directory |
| `session_cleanup` | registry-owned session retention |
| `execution_ownership` | single-host lease for chat agents |
| `model_change` | harness-switch reset via directory |
| `task_session*` / `acp_drain` | command loop, spawn, ACP poll (may call adapters) |
| `adapters::web_session_acp` | ACP stdio only |
| `adapters::web_session_store` | transcript, session meta and prompt ledger in the registry database |
| `runtime` production | cookie/origin, attach plan, delegate to `ws_bridge` |

Each row's production code must not import sibling internals listed in the
architecture test forbidden table (for example mapping modules must not reach
into the store, ACP client, command loop, or runtime route layer).

Forbidden-import table (production sources only; path-based exclusion of
`*_tests.rs`, `test_support.rs`, and files under a `runtime/tests/` directory —
inline `#[cfg(test)]` modules in the same file are still scanned; matching is by
substring/path):

| Target | Must not mention |
| --- | --- |
| `protocol`, `acp_map`, `normalize`, `acp_usage` | `web_session_store`, `AcpStdioClient`, `task_session_directory`, `task_session_spawn`, `acp_drain`, `crate::runtime`, `ajax-web::runtime` |
| `replay` | `web_session_store`, `AcpStdioClient`, `task_session_spawn`, `acp_drain`, `ws_bridge`, `crate::runtime`, `ajax-web::runtime` |
| `transcript`, `model_change` | `AcpStdioClient`, `task_session_spawn`, `acp_drain`, `ws_bridge`, `crate::runtime`, `ajax-web::runtime` |
| `ws_bridge` | `web_session_store`, `AcpStdioClient`, `acp_drain`, `acp_map`, `StreamNormalizer`, `crate::runtime`, `ajax-web::runtime` |
| `session_cleanup` | `AcpStdioClient`, `task_session_spawn`, `ws_bridge`, `crate::runtime`, `ajax-web::runtime` |
| `adapters::web_session_acp` | `SessionClientMessage`, `SessionServerEvent`, `TaskSessionDirectory`, `bridge_task_session` |
| `adapters::web_session_store` | `AcpStdioClient`, `AcpClientEvent`, `SessionClientMessage`, `SessionServerEvent`, `TaskSessionDirectory` |
| `runtime` production | `web_session_store`, `AcpStdioClient`, `web_session::task_session::`, `web_session::acp_drain`, `web_session::acp_map` |

### Task-session wire protocol (v2)

Each attach sends one protocol v2 `snapshot` frame
(`protocolVersion`, `cursor`, `model`, `turnState`, `reset`, optional
`pendingPermission`, optional `sessionConfigOptions`, optional `availableCommands`, optional
`promptCapabilities`, optional `sessionTitle`, optional `transcriptError`) followed by cursor-bearing
`event` envelopes whose
`payload` is the existing typed session event union. The `model` field is the
harness-reported applied id after handshake apply, not the task desired pin
([#952](https://github.com/mossipcams/ajax-cli/issues/952)). Every persisted row has a
monotonically increasing absolute cursor. Reconnect supplies the browser's last
applied cursor on `?cursor=` and receives only newer envelopes; invalid or
compacted-away cursors force `reset: true` and bounded full replay from the
store's retained floor. Cross-language JSON fixtures live under
`crates/ajax-web/testdata/web_session/` and `crates/ajax-web/web/testdata/web-session/`.

Prompt frames carry a browser-generated `clientMessageId`. The host records a
`prompt_accepted` event and ignores duplicate IDs, while the browser keeps
unacknowledged prompts in a session-scoped outbox and retries them after a
socket drop. Unsent composer textarea text and the one editable queued
follow-up are stored separately in `localStorage` per task handle for restore
after navigation or tab close; drafts are text-only presentation state, queue
entries require text and may include JSON-serializable content blocks, and both
are cleared on send, queue removal/dispatch, or committed Drop. Each live
`TaskSession` continues draining its ACP child and host
queue after the last browser subscriber detaches until the turn finishes, the
queue empties, or idle retention evicts the slot.

Reconnects do not send the browser `ajax.web.session.model` preference on the
session WebSocket URL; task metadata remains authoritative
([#910](https://github.com/mossipcams/ajax-cli/issues/910)). Connected model
controls send only `set_config_option` with the exact advertised pair; the host
applies ACP `session/set_config_option` and persists the confirmed pipe-form pin
through a core-owned operation. Cross-harness Switch resets backend context on the live slot
instead of dropping it.
Incoming ACP v1 notifications remain typed through the per-task command loop.
Stable message, thought, tool, plan, mode, configuration, session-info, and usage
updates are mapped explicitly; unsupported capability announcements are
dropped, and unknown legacy updates remain generic artifacts. Ajax advertises
no ACP filesystem or terminal client capabilities until worktree-scoped
handlers exist.

From a selected task's terminal view, swipe-left navigation opens Diff Review
(`#/t/<handle>/diff`), a read-only PR/file/hunk viewer with core-projected
orientation, judgment flags, and reading-order guide chips, fed by
`GET /api/tasks/.../pull-requests` and `GET /api/tasks/.../diff`. Swipe
navigation finger-follows: while the finger is down, the page root's `transform` is written
directly to the DOM once per animation frame, with no React render per `touchmove`; React state
changes only when the swipe engages and when it releases. On commit the shell keeps the outgoing workspace
surface mounted (React `Activity`) while the destination slides in beside it as
one continuous transform over roughly `SWIPE_PAGE_COMMIT_MS` (≈220ms),
shortened by the release velocity. The swipe rule lives in
`shared/gestures/navigateSwipe.ts`. A swipe arms after 48px of horizontal
travel, except a back swipe that starts within 50px of the swipe root's left
edge and moves within 300ms of touchstart, which arms after 10px. The
direction is locked when the swipe arms. Surfaces without a left destination
(Chat, Diff Review) never arm a left page swipe. On release it commits when the
release velocity (the last 100ms of touch samples, by event time) is above
0.2px/ms toward that direction, or the page has travelled more than half its
width; a backward flick faster than 0.2px/ms cancels, and anything else
springs back. Button Back
uses the same cross-slide commit path; list-to-task opens still use the
one-shot CSS enter class when no swipe gesture is in flight; other chrome
navigations may stay instant.
Stack navigation between the list route and a task or chat workspace moves both
pages in that one movement. `app/routes/PageStackBelow.tsx` renders an inert,
`aria-hidden` copy of the list route behind `route-scroll`, offset by its saved
scroll position. During a back swipe it sits at `translateX(-30% + 30% *
progress)` under a black scrim fading from 0.1 to 0, and the moving page carries
a leading-edge shadow; on release both finish with the top page's settle
duration and easing. A tap Back pop slides the copy in from -30% the same way.
A list-to-task push (row tap) keeps the copy mounted under the incoming page
while it slides to -30% and dims over `--dur-sheet`, then unmounts on its own
`animationend`. Under reduced motion the global transition and animation
override makes every release and push instant; drags still track the finger.
Diff Review must not steal terminal horizontal pans. The browser submits only an
Ajax task handle; `ajax-web` resolves that handle to the registered
`tmux_session` and attaches to the fixed ` task window` target. The browser
must not accept raw tmux target names or make pane captures, snapshot viewers,
key-send endpoints, or answer routes the default task interaction path.

The browser shell is not an offline-first Ajax client and must not introduce a
second browser-side task model. Git, tmux, SQLite, supervised processes, and
the Ajax backend remain authoritative for task state and operations. The
primary iPhone target is normal iOS Safari; full Cockpit works without Home
Screen install. Web Cockpit does not ship classic PWA packaging — no
`manifest.webmanifest` or service worker. Its one install artifact is a
180x180 apple-touch-icon served at `/icons/apple-touch-icon.png`. Optional Add to Home
Screen (Safari-native; safe `apple-mobile-web-app-*` metadata only) enables
Declarative Web Push phone pings on capable browsers.

**Screen wake lock (iOS auto-lock):** while the Cockpit tab is visible in the
foreground, `App.tsx` mounts `setupScreenWakeLock()` from
`shared/lib/screenWakeLock.ts`, which requests the Screen Wake Lock API
(`navigator.wakeLock.request('screen')`) so the iPhone does not auto-lock
during active operator use. The lock is released when
`document.visibilityState` becomes `hidden` (tab backgrounded, device locked,
or app switched) and re-acquired on `visibilitychange` when the page becomes
visible again. If the API is unsupported, denied, or fails (for example low
battery), Cockpit continues to work without the lock. Platforms that require a
user gesture piggyback on normal Cockpit pointer/touch/keyboard interaction;
there is no Settings toggle. Home Screen web apps support this from iOS 18.4+;
regular Safari on the secure Cockpit origin is the primary target.

Web Cockpit is host-native only. `ajax-cli web` is the live-control backend and
runs with the same host authority as SQLite, configured repos, worktrees, tmux
sessions, agent CLIs, and host process state. Docker is no longer part of the
Ajax Web Cockpit architecture, and no Docker-based web runtime is supported.

### Server supervision (launchd)

Persistent Web Cockpit deployments run the host-native `ajax-cli web` process
as a macOS launchd user agent via `ajax-cli [--profile P] web service
install|uninstall|start|stop|status`. The job is `com.ajax.web.<profile>` in
`~/Library/LaunchAgents`, managed in the `gui/<uid>` domain:

- `RunAtLoad` starts it at login; `KeepAlive` respawns it after any exit,
  including crashes and self-restart. `ThrottleInterval` is 10s.
- `install` is an idempotent replace-and-start using the invoking binary. It
  waits for bootout to finish before bootstrapping. `start` kickstarts a loaded
  job, or bootstraps it if not loaded. `stop` boots the job out, so it stays
  stopped until `start` or the next login. `uninstall` removes the plist.
- Default port is 8788 for `dev` and 8787 otherwise; `--host`/`--port` are
  validated at install time.
- `WorkingDirectory` is the directory `install` was run from. For dev, run it
  from the repo checkout so Restart can find `scripts/dev-web-restart.sh`.
- The plist sets `AJAX_WEB_RESTART_PROFILE` and `AJAX_WEB_RESTART_PORT` from the
  installed profile and port, so restart always targets the installed job.
  `AJAX_WEB_RESTART_SCRIPT` is set only if the script file exists and the
  profile is not `stable`.
- Logs go to `~/Library/Logs/ajax-web-<profile>.log`. Restarts append a marker
  line; they never truncate the log.
- The environment forwards `PATH`, `LANG`, `LC_ALL`, `LC_CTYPE`, `SHELL`,
  `AJAX_SANDBOX`, `AJAX_HOME`, `AJAX_CONFIG`, `AJAX_STATE`, and
  `AJAX_WORKTREE_ROOT` when set, plus explicitly passed global `--home`,
  `--config`, `--state`, and `--worktree-root` flags. Captured at install time,
  so re-run `install` after changing PATH or toolchains.
- `dev-web-restart.sh` holds a per-profile lock (`<run-dir>/<profile>-restart.lock`);
  a concurrent restart for the same profile is refused while the owner pid is
  alive. A lock whose pid is dead is treated as stale and taken over.
- The plist sets `AJAX_WEB_SUPERVISOR=launchd`. With that set and no restart
  script, a self-restart exits and launchd respawns the server rather than
  spawning an unsupervised replacement.

The supervised process remains host-native and retains live-control authority
over the selected Ajax runtime profile. `systemd --user` or another service
manager remains possible for non-macOS hosts; Ajax does not implement its own
daemon manager.

WireGuard or an equivalent private network is the Web Cockpit access boundary.
Mutable routes accept callers that can reach the private listener. Public
internet exposure is unsupported. Operators are responsible for binding the
server to a trusted interface or restricting access at the network layer.

The host-native Web Cockpit server is served by `ajax-cli web` through an
Axum-based HTTP transport. Axum owns routing, request extraction, response
construction, static browser shell serving, TLS wiring, and future stream/WebSocket
endpoints. It does not own task lifecycle, action policy, registry truth, or
substrate interpretation. Route handlers are thin adapters that delegate to the
existing Ajax backend/core operation boundaries.

## Client state ownership

TanStack Query owns transient in-memory HTTP read state for ordinary Cockpit
reads: task detail, diff review (pull requests and selected/local diff), per-harness
session model catalogs, version metadata, and Test-in-Dev deployment status.
Selected mutation lifecycles (`startTask`, harness swap, and `/api/operations`)
also run through Query mutations with retries disabled.

Query does **not** own Cockpit polling or projection ordering (`useCockpitResource`),
hash navigation (`useHashRoute`), ACP/WebSocket session reducers (`useTaskSession`),
or terminal/PTY state. Mutation responses that include a Cockpit projection still
call `applyCockpit` directly; the custom poll gate remains authoritative.

## Speech Input Architecture

Speech input is a host-side dictation capability for Web Cockpit. The iPhone
supplies microphone audio; the MacBook hosting Ajax owns speech recognition.
The browser never downloads a speech model or runs heavy inference locally.
Finalized transcript text is auto-inserted into the active shell line through
the existing paste/PTY input path; Ajax does not auto-press Enter or execute
commands. Partial recognition text is session metadata only and is never
written to the PTY.

```text
iOS Safari / optional standalone shell
  -> user-gesture microphone capture
  -> authenticated task-scoped STT WebSocket
  -> ajax-web STT session service
  -> persistent host-side Moonshine v2 streaming worker
  -> partial/final/VAD/ready/completed events
  -> TaskTerminal auto-insert (paste/PTY input path)
  -> user presses Enter or edits as usual
```

The current Web Cockpit terminal remains a raw xterm.js/tmux terminal. Speech
auto-insert writes finalized text through the same paste/PTY input path the
terminal already uses for manual paste, so dictated text appears on the active
shell line without a separate review composer. This is not a second terminal,
registry, task model, or command workflow. Normal keyboard input, terminal
focus, tmux attachment, and PTY behavior remain unchanged.

### Ownership

- `TaskTerminal.tsx` owns the visible Mic control, transcript auto-insert,
  accessibility, focus, and the single frontend speech state machine. Finalized
  speech pastes into the active shell line in contiguous sequence order;
  partials remain non-visible session metadata.
- A small frontend STT controller (`speechTransport`) owns microphone capture,
  PCM conversion, WebSocket lifecycle, bounded audio backpressure, and
  session-scoped finalization timing. It does not own task truth or PTY input.
  Cancel, finalize-complete, provider error, and visibility interruption share
  one teardown path that stops tracks, closes or suspends the audio context,
  stops processing, clears timers, invalidates the session ID, and ignores
  delayed events.
- `ajax-web` owns authenticated STT routing, session IDs, bounded audio queues,
  provider lifecycle, protocol validation, health reporting, and cleanup.
- The provider adapter owns model-specific startup, a persistent worker
  process, audio ingestion, incremental inference, provider VAD, and provider
  event translation. The rest of Ajax sees only the provider interface and
  versioned STT events.
- `ajax-core` owns durable configuration values only (`[stt]` language, timing,
  provider command). Speech sessions and transcripts are ephemeral
  browser/backend session state, not task records or registry truth.

### Provider abstraction and supervision

The initial provider is a supervised local **Moonshine v2** worker
(`moonshine-voice`, default **Small Streaming**) appropriate for an M1
MacBook Air. Inference runs on the Ajax host, not on the phone. Legacy
`useful-moonshine-onnx` / `moonshine/tiny` batch sidecars are not supported.
Model-specific code and package assumptions stay behind a narrow provider
interface:

- ensure the persistent worker is running and the model is loaded;
- start a session (isolated by session ID);
- push bounded PCM audio;
- receive a session-ready signal only after the worker can accept audio;
- receive partial transcripts;
- receive ordered final transcripts;
- receive speech-started and speech-ended events;
- finalize a session and receive successful completion;
- cancel a session without terminating the worker;
- report provider health and availability;
- shut down the worker cleanly when Ajax exits.

The main Rust process does not import Python internals. Ajax starts one
persistent worker (at provider startup or lazy on first use), loads the
streaming model once, health-checks it, restarts it within configured limits
after crashes, and shuts it down with Ajax. Recognition sessions reuse the
loaded model and remain isolated by session ID; cancelling one session does
not terminate the worker. The worker is isolated from PTY and task-session
failures, binds only to a local/private interface when a socket is required,
and is never exposed as a public STT endpoint. Provider startup or crash
becomes a typed provider error and leaves the rest of Ajax operational. A
future local or remote engine can implement the same interface without
changing the browser state machine, transcript reducer, or WebSocket contract.

Audio ingestion continues while inference runs. The worker must not repeatedly
reprocess the entire accumulated phrase on every frame; it uses Moonshine’s
incremental streaming path (or bounded rolling windows with a documented
reason). Phrase-level VAD behavior is preserved. Audio and transcript buffers
remain bounded.

### Authenticated audio transport

Speech uses a separate authenticated WebSocket rather than the PTY terminal
socket, because terminal binary frames must continue to mean PTY input. The
initial route is task-scoped as `/api/tasks/{handle}/stt`; it uses the existing
HttpOnly same-origin browser-session cookie and the existing same-origin
WebSocket `Origin` check. It never accepts an unauthenticated or public STT
connection, raw tmux target, or browser-supplied provider address.

Protocol messages are versioned and carry the active `sessionId`. JSON control
messages use the existing Ajax WebSocket framing style:

- `stt.start`: session ID, PCM16 encoding, 16 kHz sample rate, mono channel,
  and protocol version (recognition language comes from host `[stt]` config,
  not from the browser start message);
- `stt.stop`: request provider finalization;
- `stt.cancel`: abandon provider work for the session and release session
  resources without killing the persistent worker;
- `stt.ready` (includes `pauseGracePeriodMs` and `finalizationTimeoutMs`) —
  forwarded only after the worker reports the session can accept audio;
- `stt.partial`, `stt.final`, `stt.speech_started`, `stt.speech_ended`,
  `stt.error`, and `stt.closed` server events.

Successful session completion is distinct from failure: after finalize, the
provider drains finals, receives an explicit worker completion signal, and
emits `stt.closed`. Expected completion must not emit `stt.error`. Unexpected
worker or session termination still produces a useful `stt.error`. Delayed
process-exit signals must not overwrite a successfully completed or idle
frontend state.

Audio is bounded binary transport. Each binary frame contains one PCM16 audio
chunk and a monotonically increasing frame sequence in the transport envelope;
JSON/base64 wrapping is not used for every audio chunk. The configured frame
duration and maximum buffered audio duration are shared configuration, not
scattered constants. Client and server apply **observable** backpressure with
bounded queues and a maximum queued audio duration. Sustained backpressure
surfaces a user-visible warning or recoverable error before meaningful speech
is lost; silent frame dropping is not allowed. A session must not finalize as
successful after substantial unreported audio loss. Reconnects reuse the
active browser controller/session identity only when the session is still
valid and never create a duplicate provider session. A failed reconnect enters
an explicit recoverable error state.

### Speech state machine

The frontend has one explicit state, not independent listening/connecting/timer
booleans:

```text
idle -> connecting -> listening -> pause_pending -> listening
                              \\-> finalizing -> idle
idle/connecting/listening/pause_pending/finalizing -> error
connecting/listening/pause_pending/error -> idle  (cancel/recovery)
```

Every session receives a unique ID. Every provider event, browser event, and
timer callback is checked against the active session ID. Invalid transitions
are ignored or rejected without changing the current state. Only one pause
timer can exist per session; cancelled timer callbacks cannot finalize a later
session or a resumed session.

The centralized initial timing and language configuration (host `[stt]` and
`stt.ready`) is:

- `phraseEndSilenceMs = 700` — provider phrase finalization only;
- `pauseGracePeriodMs = 9000` — spoken stop grace period (surfaced on
  `stt.ready`);
- `language = "en-US"` — host config passed into the provider session, not the
  browser `stt.start` body;
- `maxBufferedAudioMs` — bounded transport/provider buffering;
- `finalizationTimeoutMs` — provider finalize deadline and browser stop
  fallback (surfaced on `stt.ready`).

There is no short ordinary-inactivity timeout and no browser STT reconnect
budget yet: a failed socket or capture path enters an explicit recoverable
error and the operator taps Mic again. Any future defensive maximum session
duration or reconnect limit must be generous, configurable, documented, and
visible before it can terminate a session.

### VAD and transcript lifecycle

Voice activity detection is separate from phrase finalization. Provider-side
VAD is authoritative for `speech_started`, `speech_ended`, interruption, and
inactivity events used by the backend/provider contract. The browser does not
run a second energy detector or independent stop policy; `speech_started` is
what cancels `pause_pending`.

Ordinary silence may finalize a phrase and start a new provider segment, but it
does not stop capture, close the session, or finalize the whole dictation.
Final segments carry stable sequence numbers. Duplicates are ignored. Future
segments are buffered until missing earlier sequences arrive; a permanently
missing segment surfaces a recoverable warning and must not cause later text to
be auto-inserted out of order. Contiguous finals paste into the active shell
line as they become applicable.

While listening, `partialTranscript` is kept as session metadata for tests and
control handling; it is not a visible composer and is never written to the PTY.
Partials must not duplicate into finalized text.

The standalone normalized finalized utterance `pause` is the only spoken
control command. Only an utterance whose normalized content is exactly `pause`
(including `Pause.`, `Pause,`, `Pause!`, `Pause?`, and Unicode terminal
punctuation equivalents) triggers it. Partial transcripts never trigger it.
Sentence content such as `Add a pause between retries` remains transcript text.
When triggered, the command is removed from the transcript, `pause_pending`
begins, capture and the provider session remain active, and a monotonic
nine-second countdown is shown. Any provider `speech_started` event cancels the
timer immediately and returns to `listening`, even before a partial or final
transcript arrives. If the full grace period expires, the session enters
`finalizing`, stops accepting new audio, flushes buffered audio, asks the
provider to finalize, waits for pending finals and successful completion,
releases microphone and audio resources, closes the STT session, cancels
timers, and returns to idle without `stt.error`. No automatic Enter, shell
execution, or prompt submission occurs. Standalone spoken `start over` or
`start fresh` (including punctuated forms) clears finalized speech state and
undoes auto-inserted shell text for the active session while capture continues;
sentence uses of those phrases remain dictated text.

Manual cancel and provider failure share the same teardown path. They stop
capture and transport, cancel the session and all timers, release browser audio
resources, invalidate the session ID, ignore delayed events, preserve
already-inserted terminal text, clear unstable partial metadata, and return to a
stable idle or explicit error state. Permission denial, unsupported browser
APIs, unavailable hardware, audio interruption, background/suspension,
WebSocket failure, provider failure, unsupported format, overflow, duplicate or
out-of-order events, stale session events, and finalization timeout all preserve
already-inserted text and expose a useful recovery message.

### Terminal, authentication, and iOS boundaries

Finalized recognition output is auto-inserted into the active shell line via
the existing paste/PTY input path. Ajax does not auto-press Enter or execute
commands. Existing physical/software Ctrl+C continues through the normal
xterm/PTY path. Removing the visible `^C` shortcut only removes that toolbar
button and exclusive UI code; it does not remove the shared control-key
infrastructure or backend SIGINT behavior.

The Mic control is in the existing shortcut bar immediately after Paste, keeps
the visible label `Mic` in every state, and uses the existing key height,
spacing, typography, border, focus, touch, responsive, and disabled-state
styles. Accessible names are state-dependent: idle Start voice input;
connecting Connecting voice input; listening Voice input listening;
pause-pending includes the remaining countdown; finalizing Finalizing voice
input; error describes that voice input failed; disabled exposes why the
provider is unavailable. Error must not visually appear as active listening.
Duplicate activation is prevented while connecting or finalizing. A second Mic
tap while listening or pause-pending finalizes the session and releases the
microphone, keeping already-inserted terminal text; **Cancel voice** remains
the abandon path.

Microphone capture starts only from the Mic user gesture after `stt.ready`
confirms the host model can accept audio. The UI must not claim Listening
before that handshake. The implementation handles permission denial, absent
hardware, audio-route interruption, visibility/background changes, screen lock,
JavaScript suspension, socket interruption, and duplicate-stream prevention. If
iOS cannot guarantee capture continuity, the session becomes an explicit
interrupted/recoverable error and does not claim to still be listening.
Completion, cancellation, and provider errors always stop tracks and release
audio resources.

Web Cockpit remains a live same-origin Safari-first shell. No speech model is
downloaded to the phone, WebGPU is never required, and no service
worker/offline mutation path is introduced. Optional standalone/Home Screen
behavior is treated as an iOS lifecycle variant, not an authentication,
storage, or PWA dependency.

Browser files live under `crates/ajax-web/web`. The install slice owns serving
the HTML shell, the boot client JavaScript (`app.js`), the deferred terminal
chunk (`terminal.js`), and one deterministic stylesheet artifact
(`dist/app.css`) from that directory. Source CSS is authored as
`web/src/styles.css` — the ordered manifest and Tailwind `@theme inline`
bridge — which `@import`s owned modules under `web/src/styles/`; Vite bundles
that graph into the sole shipped CSS file. The manifest is not a second asset.
`ajax-web::runtime` owns HTTP transport wiring, local TLS setup, and shell asset
delivery.
`ajax-web::adapters::browser_session` owns browser-session token persistence,
cookie formatting, `Set-Cookie` application, and request-cookie matching.
`ajax-cli` remains a thin native bridge: it resolves stable/dev context paths,
reloads and saves the authoritative SQLite state, and delegates native command
execution for browser-submitted actions.

Classic PWA packaging surfaces are unsupported: no `manifest.webmanifest`,
service worker, or offline cache. Safe standalone metadata
(`apple-mobile-web-app-*`, theme-color) remains so operators can optionally Add
to Home Screen for Declarative Web Push. The one icon, `/icons/apple-touch-icon.png`
(source `web/public/icons/`, copied by Vite to `dist/icons/`), exists only for
Home Screen. The shell loads `app.js` and `app.css` from a per-build directory,
`/v/<app_version>/`, served with `Cache-Control: public, max-age=31536000,
immutable`. `app_version` hashes every embedded asset, so the URL changes with
the bytes and no cache layer (WebKit memory or disk cache, Cloudflare edge) can
pair a fresh shell with a previous build's bundle. A directory, not a query
string, keeps one module graph: `app.js` and `terminal.js` import each other by
relative specifier, which resolves inside the same `/v/<app_version>/`
directory with no bundle rewriting. The PR #595 and #633 `?v=` query strings
split that graph because relative imports do not inherit a query. A request for
another build's directory returns 404 rather than pairing an old `app.js` with
a new `terminal.js`; the deferred terminal import reloads the document into the
current build when that happens. The bare `/app.js`, `/app.css`,
`/terminal.js`, and the icon remain for shells loaded before this layout, with
`Cache-Control: no-cache` and weak `ETag: W/"<app_version>"`, returning 304 on
`If-None-Match`. The shell `/` and `/api/*` stay `no-store`, so the
`ajax-app-version` meta tag always names the build the page is running. The browser shell must remain a live
same-origin client for the host-native backend.

Web Cockpit syncs server-authoritative Cockpit projections, not browser-owned
task records. `GET /api/cockpit` returns the latest backend projection, but it
may reuse a short-lived in-memory projection cache and single-flight concurrent
refreshes before re-rendering. Mutable operations return typed operation
outcomes, invalidate the cached projection, and either include or cause a
refresh of the latest Cockpit projection. The browser may keep transient UI
state such as "sending" or "failed," but it must not persist pending task
operations or replay mutations after reload.

Web API access follows an explicit adapter-level API access policy. Non-API
shell and asset routes are public, `/api/health` is public for reachability
checks, and `POST /api/session` is public only as a browser-session bootstrap on
the private listener. When Web Cockpit is deliberately placed behind Cloudflare
Access, runtime configuration may require protected routes to validate
`Cf-Access-Jwt-Assertion` against the configured issuer, audience, and JWKS
before accepting the browser-session cookie. Cloudflare Access narrows the
supported external exposure model; it does not make direct origin bypass safe,
so operators must still protect the origin with Cloudflare Tunnel, firewalling,
or equivalent origin access controls. Live-control API routes such as
`/api/cockpit`, `/api/version`, `/api/server/restart`, `/api/update`, `/api/operations`
(alias of `/api/actions`; same handler), `/api/tasks`, and the task terminal
WebSocket route require the server-issued,
HttpOnly, Secure, same-origin browser-session cookie. The HTML shell sets the
cookie on normal loads, and `POST /api/session` exists only to renew or
bootstrap that same cookie when a live browser shell receives a `401` from a
protected API route. Session renewal does not authenticate public clients,
create browser-owned task state, persist pending work, cache operational data,
or replay mutations. It is a transport recovery mechanism for the host-native
private listener.

Protected API requests send `X-Requested-With: XMLHttpRequest` so Cloudflare
Access answers an expired session with a direct error instead of an HTML login
redirect. When `POST /api/session` renewal fails, the retried request is still
unauthorized or redirected, or a protected fetch rejects without an abort or
timeout — an unrecoverable session expiry such as Cloudflare Access expiring
while a Home Screen app stays open — the shared browser API transport performs
a one-shot top-level navigation to the current URL so Cloudflare Access can run
its normal sign-in flow in place, without closing and reopening the app. A
`sessionStorage` flag plus an in-memory guard bound this to at most one
navigation per page load / tab session, so repeated unauthorized responses
cannot cause a reload loop; if navigation does not proceed (storage or
navigation unavailable), the caller retains the stale-session error. Successful
renewal alone does not clear the guard; only a successful protected API
response (completed reauthentication) clears it. The recovery path never
replays failed mutations.
The server keeps `Cf-Access-Jwt-Assertion` verification and the HttpOnly
browser-session cookie authoritative, and the browser stores no Access
tokens.

The app must function correctly without a service worker. If a service worker
is kept, it is non-critical and limited to cleanup or safe static assets. It
must never intercept or cache live Ajax endpoints, including `/api/cockpit`,
`/api/session`, `/api/actions`, health checks, polling endpoints, streaming
endpoints, WebSocket/SSE endpoints, or any future `/api/*` endpoint.

Browser storage is intentionally limited. The browser shell must not use
IndexedDB, background sync, local task queues, offline mutation replay, or
cached operational/API data.

PostHog SDK analytics persistence (localStorage/cookie for distinct id and
related session properties) and telemetry identity keys (`install_id`,
`sequence` in `localStorage`; `session_id` in `sessionStorage`) are allowed as
non-operational observability state alongside other UI prefs. They must not
store prompts, terminal content, tokens, or task truth.

No browser WASM runtime asset is currently shipped; the shell must not add Yew,
Trunk, or a large frontend architecture unless the project explicitly adopts
those elsewhere.

Stable and dev runtime profiles remain separated by the host-native
`ajax-cli web` process and explicit runtime context. Stable uses the stable
state database and default web port, while dev uses the development state
database and dev web port. The browser shell must not merge profile state in
browser storage.

### Stable updates (Test in Stable and releases)

Settings **Stable Cockpit** shows the stable service's installed build
(`<version> (<channel> <commit>)`, where channel is `release`, `dev`, or
`local`) and the newest stable GitHub Release. Both actions install a
prebuilt, CI-published binary through one updater; nothing is built from a
local checkout.

- **Publishing.** The `publish-binary` job in `release-please.yml` runs on
  every push to `main` (which only accepts commits that passed the required CI
  check). It builds `ajax-cli` on macOS with `AJAX_BUILD_COMMIT` and
  `AJAX_BUILD_CHANNEL` embedded, smoke-runs `--version`, and uploads
  `ajax-cli-aarch64-macos` plus `.sha256` (`scripts/publish-binary.sh`). A
  normal push updates the rolling `dev` prerelease and moves the `dev` tag; a
  release-please release uploads to that release's tag with channel `release`.
- **Detection.** `GET /api/update` reads the stable plist
  (`plutil -convert json`), runs its binary with `--version`, and queries
  `releases/latest` (cached 10 minutes). Prereleases, drafts, the `dev` tag,
  and releases without both assets are never offered. **Update to X** appears
  only when that release's version is numerically newer than the installed one.
- **Starting.** `POST /api/update {channel: "release"|"dev"}` writes a
  `checking` status and spawns `ajax-cli [path flags] --profile stable update
  --channel …` in its own process group with stdio sent to
  `~/Library/Logs/ajax-update-stable.log`. Path env (`AJAX_HOME`,
  `AJAX_STATE`, …) comes from the stable plist, not the caller, so a dev
  Cockpit can update stable. Because launchd jobs set `AbandonProcessGroup`, the
  updater survives the service restart it performs.
- **Updater.** Holds `ajax-update-stable.lock`, then: refuses while any task in
  the stable registry is running or waiting for approval; resolves the asset
  (`releases/download/<tag>/…`); downloads next to the target binary; checks
  SHA-256; marks it executable and requires `--version` to succeed; skips when
  the commit is already installed; re-checks for active runs; copies the old
  binary to `<bin>.prev` and renames the new one over it; `launchctl kickstart
  -k`s `com.ajax.web.stable`; and waits up to 90s for a new launchd pid whose
  `/api/health` stays healthy. On failure it renames `.prev` back, restarts,
  and records `rolled_back`. Only the binary is replaced; config, credentials,
  state databases, and session history are untouched.
- **Progress.** Each step rewrites `~/Library/Logs/ajax-update-stable.json`
  (`checking` → `downloading` → `verifying` → `installing` → `restarting` →
  `succeeded`, or `failed` / `rolling_back` → `rolled_back`). An active status
  whose updater pid is gone reads as `failed`. Settings polls `GET /api/update`,
  ignores fetch errors while the server restarts, reloads when this Cockpit is
  the one that was updated, and reports failures as errors.
- **Stable is never built from source.** `dev-web-restart.sh` refuses
  `--profile stable`, and `web service install` does not forward
  `AJAX_WEB_RESTART_SCRIPT` into the stable plist, so Restart on stable is a
  plain launchd respawn of the installed binary.

Test in Dev (`--worktree`) keeps the same slot-binary install under
`.ajax-dev-web/bin` and must never target profile stable.

Operator flow:

1. Task details POST `/api/dev-deploy` with `{ task_handle }` only. The host
   resolves the ajax-cli worktree from registry state, rejects non-ajax tasks and
   unmanaged paths, and spawns `scripts/dev-web-restart.sh --worktree <path>
   --profile dev --port 8788` (never stable).
2. JSON `{ ok: true, deploy }` returns `202 Accepted` while the slot moves through
   `building` → `restarting` → `dev_ready` / `failed`.
3. The browser panel polls `GET /api/dev-deploy` only while `deploy.active` is
   true. After a successful start POST, the client cancels any in-flight status
   read before seeding query cache so a stale ready snapshot cannot hide the run
   (GitHub issue #1035).

Restart-script resolution order: the selected worktree's
`scripts/dev-web-restart.sh`, then `AJAX_WEB_RESTART_SCRIPT`.

### PostHog Cloud telemetry

Web Cockpit may send approved outbound product telemetry to **PostHog Cloud**
via `posthog-js` wrapped by `@/shared/lib/telemetry`. Callers must use the
wrapper — not import `posthog-js` directly. This is an approved **browser egress**
exception: the Ajax Web Cockpit listener remains private (WireGuard / equivalent;
no public-server exposure model). Operators need outbound HTTPS from the browser
to PostHog; blocked egress fails soft and does not change live-control authority.

**CSP allowlist (US hosts only):** Web Cockpit responses set
`Content-Security-Policy` in `crates/ajax-web/src/adapters/http.rs`. PostHog
egress requires exact host entries — no reverse proxy, no `https:` wildcard:

- `connect-src`: `https://us.i.posthog.com` (ingest / `$web_vitals` and other API traffic)
- `script-src`: `https://us-assets.i.posthog.com` (PostHog remote config / assets)

#### Initialization (env-gated)

| Variable | Required | Default | Behavior |
| --- | --- | --- | --- |
| `VITE_POSTHOG_KEY` | no | Ajax project write key in source | Overrides the default browser write key. Set to `off`, `0`, or `disabled` to disable `initTelemetry()` / `track`. |
| `VITE_POSTHOG_HOST` | no | `https://us.i.posthog.com` | PostHog ingest host |

Boot calls `initTelemetry()` once with SDK `defaults: '2026-05-30'`. On success:

- **Identify:** `ajax:${window.location.hostname}` with person properties
  `host`, `origin`, and optional `app_version`.
- **Super-properties:** `posthog.register` with `standalone`, `install_id`, `host`,
  and optional `app_version` so automatic events (`$web_vitals`, `$pageview`) inherit
  Ajax dimensions.
- **Session replay:** off (`disable_session_recording: true`).
- **Exception autocapture:** off.
- **Autocapture:** on with CSS ignorelist for terminal surfaces, sensitive
  attributes, and `.ph-no-autocapture` targets.
- **Web Vitals:** LCP, CLS, FCP, and INP via `capture_performance`
  (`web_vitals_allowed_metrics`).

#### Standalone vs browser tab

`standalone` on every explicit event reflects installed PWA display mode
(`display-mode: standalone` or `navigator.standalone`). It is **observational
only** — Web Cockpit does not require Home Screen install and functions in a
normal Safari tab. `ajax_pwa_launch` and `ajax_pwa_resume` record launch/resume
timing when applicable; they do not gate features.

#### Delivery

Explicit events call `posthog.capture` directly through the typed wrapper after
sanitizing props and merging shared context. There is no IndexedDB or local
event queue — delivery uses the PostHog JS SDK’s normal in-memory/network path
(and its own localStorage/cookie identity persistence). Soft-fail on errors;
never block Cockpit.

#### Common properties (every explicit event)

Merged onto every `track` / `captureEvent` call (context wins over caller props):

| Property | Type | Source |
| --- | --- | --- |
| `event_id` | string | UUID per capture |
| `session_id` | string | `sessionStorage` tab session |
| `install_id` | string | `localStorage` stable install id |
| `sequence` | number | Monotonic counter per install |
| `app_version` | string? | `meta[name="ajax-app-version"]` when set |
| `route` | string | Current `location.hash` |
| `route_kind` | string | `parseRoute(hash).kind` from `@/shared/lib/routes` |
| `host` | string | `location.hostname` |
| `online` | boolean | `navigator.onLine` at capture |
| `visibility` | string | `document.visibilityState` at capture |
| `connection_type` | string? | `navigator.connection.effectiveType` when present |
| `pixel_ratio` | number | `window.devicePixelRatio` rounded to 2 decimals |
| `ios_version` | string? | Parsed from user agent on iOS |
| `viewport_w`, `viewport_h` | number | `window.innerWidth` / `innerHeight` |
| `standalone` | boolean | PWA standalone display mode |

#### Custom event schemas

All events below are emitted via `track` and include the common properties above.
Additional caller properties pass through `sanitizeTelemetryProps` unless noted.

**`ajax_tap_to_feedback`** — tap → first visible feedback

| Property | Type | Required | Notes |
| --- | --- | --- | --- |
| `interaction_id` | string | yes | Id from `beginInteraction` |
| `control` | string | yes | Control identifier from `beginInteraction` |
| `feedback_kind` | string | yes | Feedback classification |
| `duration_ms` | number | yes | Rounded ms from interaction start |

**`ajax_tap_to_operation_complete`** — tap → completed operation

| Property | Type | Required | Notes |
| --- | --- | --- | --- |
| `interaction_id` | string | yes | Id from `beginInteraction` |
| `control` | string | yes | Control identifier |
| `op` | string | yes | Operation name (defaults to `control`) |
| `ok` | boolean | yes | Success flag |
| `outcome` | `"success"` \| `"failed"` \| `"cancelled"` | yes | Derived from `ok` and `error_kind` |
| `error_kind` | string | no | Present when `ok` is false (`confirm_timeout`, `undo`, `unmount`, `operation_failed`, `network`, …) |
| `duration_ms` | number | yes | Rounded ms from interaction start |
| `feedback_ms` | number | no | Rounded ms from interaction start to first feedback when feedback was sent |
| `feedback_kind` | string | no | `feedback_kind` from `endTapToFeedback` when available |

**`ajax_swipe`** — swipe gesture commit

| Property | Type | Required | Notes |
| --- | --- | --- | --- |
| `direction` | `"left"` \| `"right"` | yes | Swipe direction |
| `duration_ms` | number | yes | Gesture duration |
| `distance_px` | number | yes | Travel distance |
| `page_width_px` | number | yes | Page width used for commit threshold |
| `progress` | number | yes | `min(1, distance_px / page_width_px)` rounded to 3 decimals |
| `outcome` | `"completed"` \| `"cancelled"` | yes | Derived from `completed` / `cancelled` |
| `velocity_px_per_ms` | number | yes | Average velocity |
| `completed` | boolean | yes | Reached completion threshold |
| `cancelled` | boolean | yes | Gesture cancelled |
| `settle_ms` | number | yes | Post-release settle time |
| `from_route` | string | no | Origin hash route |
| `to_route` | string | no | Destination hash route |

**`ajax_route_visible`** — navigation → visible content

| Property | Type | Required | Notes |
| --- | --- | --- | --- |
| `duration_ms` | number | yes | From `markNavigationStart` or caller override |
| `route_kind` | string | yes | Destination route kind (`parseRoute(to_route).kind`) |
| `nav_trigger` | string | no | Stored trigger from `markNavigationStart` (`hash`, `swipe`, `open_task`, …) |
| `from_route` | string | no | Origin route |
| `to_route` | string | no | Destination route |

**`ajax_pwa_launch`** — cold launch (once per boot)

| Property | Type | Required | Notes |
| --- | --- | --- | --- |
| `duration_ms` | number | yes | Navigation start → first shell visibility |
| `nav_type` | string | no | `performance.getEntriesByType("navigation")[0].type` when present |
| `dom_interactive_ms` | number | no | Rounded `domInteractive` from navigation timing when present |

**`ajax_pwa_resume`** — resume from background

| Property | Type | Required | Notes |
| --- | --- | --- | --- |
| `hidden_ms` | number | yes | Time document was hidden before this resume |
| `resume_to_visible_ms` | number | yes | Ms from `visibilitychange` → visible until double `requestAnimationFrame` (first paint opportunity) |
| `resume_to_cockpit_ms` | number | yes | Ms from visible until debounced cockpit recovery (`loadCockpit`) finishes |
| `resume_debounce_ms` | number | yes | Debounce constant (`RESUME_DEBOUNCE_MS`, 750) before recovery poll |
| `online` | boolean | yes | `navigator.onLine` at emit |
| `cockpit_ok` | boolean | yes | True when cockpit is `ready` or `stale` with data after `loadCockpit`; false on hard error |

**`ajax_telemetry_diagnostic`** — Settings diagnostics snapshot

| Property | Type | Required | Notes |
| --- | --- | --- | --- |
| `initialized` | boolean | yes | Whether `initTelemetry` succeeded |
| `standalone` | boolean | yes | Current display mode |
| `app_version` | string | no | When available from meta tag |
| `online` | boolean | yes | From shared context |
| `visibility` | string | yes | From shared context |
| `route` | string | yes | From shared context |
| `route_kind` | string | yes | From shared context |
| `sequence` | number | yes | From shared context |
| `host` | string | yes | From shared context |

#### Privacy guardrails

Telemetry must never capture prompts, PTY input, terminal buffer content, or
other operator secrets. Sensitive property keys (terminal, token, password,
command, buffer, diff, etc.) and suspicious string values are stripped before
capture. Terminal surfaces are excluded from autocapture via CSS ignorelist.

Declarative Web Push is the supported attention channel when the operator has
enabled notifications from an installed Home Screen web app on a Declarative
Web Push–capable browser (for example iOS Safari 18.4+). Settings uses
`window.pushManager` (no service worker) with browser-session-protected
`/api/push/vapid`, `/api/push/subscribe`, and `/api/push/test`. The server
persists VAPID keys and subscriptions under `state_dir` and delivers
`web_push: 8030` payloads via encrypted curl. Payloads carry `app_badge`
(NeedsYou count) and `notification.tag` (task handle). Cockpit remains usable without
Home Screen install; without install/subscribe there is no phone ping. This
does not permit service worker registration, offline mutation, or browser-owned
task truth.

The existing server background tick performs a Full refresh every 30 seconds
regardless of browser foreground presence or push subscriptions. Those signals
gate web push only; they never gate task-associated PR/CI discovery or agent
notification delivery. Task details project persisted delivery evidence as
`queued`, `accepted`, or a retained `error`; the browser does not poll GitHub,
select PRs, deduplicate failures, or route prompts.

Attention delivery fires once per actionable episode and only for statuses
the operator can act on. Actionable Waiting is allowlisted to `Waiting for
input` / `Waiting for approval` (structured hooks/lifecycle events, including
Cursor `beforeShellExecution` / `beforeMCPExecution` plus pane fallback; Cursor
`Notification` matchers are best-effort only); all other Waiting explanations
stay inbox-visible but silent. `Error`-class evidence
(CI failed, merge conflict, command failed, blocked, runtime probe failure)
each fire a single push after the same shared 15-second confirmation dwell
(`NOTIFY_CONFIRMATION_DWELL`) for every actionable status, except: GitHub CI
failed while attempt status is still `Pending` (no terminal failure yet) or a
post-failure rerun is in flight until a Full refresh records settled terminal
failure (or cleared); merge conflict not yet confirmed by git status; or merge
conflict during a post-failure CI rerun. First-attempt terminal CI failure with
sibling checks still pending still starts an episode and may deliver the agent
CI prompt and operator Error ping — the reducer does not wait until every check
is green. Task-associated CI probes run on Full refresh when `checks_due` allows
(minimum 10-second gap while pending or failed); the web background tick runs
Full refresh and attention delivery every 30 seconds on the same tick.
Transient `Rate limited` Waiting,
lifecycle-only "Ready for review", turn-settled "Response ready" (`Done` from
Cursor `stop` / Claude·Codex·Pi settle), and auth/context waits do **not**
phone-ping — Pi has no native wait/ask, so settle must not look like
actionable attention. Episode dedup is status-class only; the notification body
includes the agent client and explanation
(`repo/handle: Waiting (codex) — …`). Delivery stays on the web background tick
when subscriptions exist — hooks only write event files and must stay
instant. Returning to `Running`/`Idle` arms the next episode only after a
quiet window (`EPISODE_CLEAR_DWELL`, 30s) of sustained clear evidence, so a
turn boundary inside one episode delivers one ping. Opening a task records
an attention acknowledgment that silences the current episode (the next
actionable evidence re-arms), preventing re-fires while the operator is
already looking. There is no fixed re-arm cooldown — only the quiet-clear
gate plus the acknowledge-suppress path.

Browser validation should check local-only shell assets, stable/dev port
separation, clear browser error states for failed live requests or unsupported
actions, connection recovery, diagnostics, and `/api/*` service-worker bypass
when any service worker is present.

`ajax-web` is organized around vertical browser/operator capabilities inside
the crate:

- `ajax-web::slices::*` owns browser/operator capabilities.
- `ajax-web::adapters::*` owns mechanisms such as HTTP routing, TLS, static
  asset embedding, filesystem persistence, network clients, and browser
  serialization formats.
- `ajax-web::runtime` composes slices and adapters into the Web Cockpit server.
  When at least one push subscription is stored and the operator is not in the
  foreground Cockpit, it also runs a background tick that reuses the
  `/api/cockpit` refresh path (same single-flight lock, cache TTL, and
  revision-checked commit) so attention push fires without a browser poll; the
  interval is 30 seconds. The tick skips while foreground presence is warm
  (45s `BROWSER_CONNECTED_TTL`). Cockpit data polls always run at the same speed; only a poll that
  carries `X-Ajax-Foreground: 1` (SPA sets this when
  `document.visibilityState === "visible"`) refreshes that TTL. Background /
  Simulator / hidden-tab polls refresh projection only and do not suppress
  push. Terminal WebSocket attach, operate/action, and terminal keystrokes
  still count as active use. Browser `/api/cockpit` refreshes pass
  `deliver_notifications=false` (UI update only). When the tick runs it
  refreshes at `RefreshTier::Full` and delivers attention push.
- `ajax-web::slices::actions` owns the shared browser action capability
  vocabulary used by both `cockpit` and `operate` without cross-slice imports.

Slices may call adapter facades, but slices are named after capabilities rather
than mechanisms. New browser features should start as a vertical slice when they
represent an operator or browser capability; add an adapter only when the
feature needs a concrete external mechanism.

### `ajax-web::slices::cockpit`

Owns the browser Cockpit read experience. It builds browser DTOs from the core
Cockpit projection and preserves the same task/action meaning as Native
Cockpit. Cards and details share one status contract (`status`,
`status_explanation`) and one ordered `actions` collection containing only
browser-executable action metadata.

Cards additionally carry `attention`, the operator attention band
(`needs-you`, `review`, `active`, `idle`) derived by
`ajax_core::ui_state::attention_band` from the operator status and lifecycle.
It answers which of the operator's questions a task belongs to — what needs
input, what is ready to review, what is merely active — and is the sole
ordering key for the browser dashboard: `needs-you` and `review` rows list
first in one unlabelled list. Its precedence mirrors
`derive_task_status`: an actionable attention gate is classified before the
lifecycle review boundary, and the band reads lifecycle directly so a task
whose review boundary has been acknowledged stays in `review` rather than
falling through to `idle`. Because this ordering is headline status, the browser
must render this field and must never re-derive it from `status`,
`status_explanation`, or any lifecycle value. Unsupported actions, legacy UI states, and
action support-state records are absent. Raw live, lifecycle, pane, and runtime
values may remain detail diagnostics, but browser JavaScript must not derive or
override headline status from them. The browser may style the first returned
action as prominent; it does not receive or invent a separate `primary_action`
contract. Dashboard task rows (`features/task/TaskList.tsx`,
`styles/task/list.css`) keep the `drop` action behind the full-width
row (with `Repair` excluded from Web Cockpit actions); left swipe exposes `Drop` at `--task-row-reveal-width` (158px) via
`useSwipeReveal` on `.task-row-wrap` (touchstart inside `.task-row-reveal` is
ignored). Swipe right on the wrap closes a revealed row (offset returns to 0);
only one row may be revealed at a time; a settled reveal auto-hides after 10s
unless that row has a pending confirmation (Drop confirm). The resting row shows
status, attention, and relative time only — not Fix CI/Drop/Repair chips.
Confirmation taps use `.task-row.is-revealed { pointer-events: none }` so the
revealed `ActionBar` receives the hit. Close animations honor
`prefers-reduced-motion` via the global motion stylesheet. Drop and other
actions remain on task details/workspace. When a cockpit refresh changes the
row list, `features/task/useRowFlip.ts` animates it with WAAPI (transform and
opacity only, 180ms on the `--ease-spring` curve): an inserted row fades and
slides in, a removed row stays mounted `inert` and `aria-hidden` while it fades
out, and surviving rows FLIP from their previous offsets. The first render,
reduced motion, and rows mid-swipe (`.is-dragging`) are not animated.

### `ajax-web::slices::operate`

Owns browser-submitted operator actions. `POST /api/operations` and
`POST /api/actions` are duplicate public aliases registered in
`ajax-web::runtime` to the same `axum_action` handler; the browser shell posts
to `/api/operations` while legacy tests and CLI web-backend fixtures may still
use `/api/actions`. Both paths must remain until usage is proven zero.

It accepts browser action requests,
checks browser capability limits, delegates valid work to the existing core task
operations, and returns the refreshed Cockpit projection. Unsupported
capabilities return typed adapter capability outcomes rather than duplicated
lifecycle policy. Browser `resume` uses the authenticated task terminal bridge
when the operator needs full interactive attach.

Chat tasks offer chat verbs as remediation IDs, not `OperatorAction`s. Create PR
sends a chat prompt through the chat queue and is offered only when the task has
no open PR, has uncommitted or unpushed work, and the agent is not running.
Create PR and Merge PR both require confirmation; once confirmed, they
open the same short undo window as Drop before the operation is sent. Merge PR
runs `gh pr merge <n> --squash` through the core GitHub adapter, and records the
PR as merged; the lifecycle follows on the next CI-monitor reconcile. Restart
agent detaches the session, acquires it again, and releases it, resuming the
stored session; a missing worktree is an error and is not re-provisioned. Fix CI
and Resolve conflicts are offered only when flagged. Stop is the chat head
control (`LiveHead`), not a remediation. The frozen TUI drawer shows only Fix CI
and Resolve conflicts.

Opening a task in the browser is the resume gesture: entering a task workspace
route dispatches the `resume` operation (acknowledging attention through core,
exactly like Enter in the native Cockpit) before mounting Ajax Chat or Ajax
Terminal. The browser renders no separate resume control; the implicit
open=resume acknowledgment is best-effort and never derives task truth in
JavaScript.

#### Operation failure envelopes

Mutation endpoints such as `POST /api/operations` and `POST /api/tasks` return a
typed failure JSON envelope when the HTTP status is non-success:

```json
{ "ok": false, "error": "human-readable message", "code": "optional_recovery_hint" }
```

The browser parses `error` for operator-facing copy and optional `code` into
`ApiError.code`. `code` is a recovery hint from the backend adapter — not browser
policy and not a second task model. The shared `operatorErrorPresentation`
helper maps codes to toast copy suffixes and telemetry `error_kind` values;
missing `code` preserves legacy kind-based behavior (`conflict`, `stale-session`,
`network`, and so on).

Starter codes: `conflict`, `unsupported_action`, `unknown_action`, `needs_terminal`,
`task_not_found`, `tmux_missing`, `substrate_missing`, `stale_session`,
`rate_limit`, `command_failed`, `internal`, `confirmation_required`.

### `ajax-web::slices::install`

Owns the browser shell. It serves the HTML shell, the boot client JavaScript
(`app.js`), the deferred terminal chunk (`terminal.js`), and one deterministic
stylesheet artifact (`dist/app.css`). Source styling lives in
`web/src/styles.css` (ordered manifest + Tailwind bridge) and owned modules
under `web/src/styles/`; the install slice embeds and serves only the built
`app.css`. It must not serve a web manifest,
service worker, or offline cache surface.

### `ajax-web::slices::terminal`

Owns task-handle-to-terminal attach planning for the browser raw terminal bridge.
The slice resolves a qualified Ajax task handle to the registered
`tmux_session` and fixed ` task window` window target. It does not accept raw
tmux session names from the browser and does not own task lifecycle or registry
truth. The browser task terminal is raw xterm.js/tmux-first on mobile and
desktop; do not reintroduce Live/snapshot/composer as the default terminal mode
without explicit approval. Legacy snapshot, keys, and answer routes are not
supported browser task-control APIs.

`TaskDetail.tsx` mounts one `TaskTerminal.tsx` surface per task route.
The component uses xterm.js for rendering and `terminalConnection.ts` for the
WebSocket lifecycle contract; general viewport helpers remain in `viewport.ts`.
`crates/ajax-web/web/TERMINAL.md` records frontend ownership. The Rust
PTY/WebSocket backend (`/api/tasks/{handle}/terminal` route,
`ajax-web::slices::terminal`, `ajax-web::adapters::terminal_pty`) is unchanged.

Frontend ownership:

- `TaskTerminal.tsx`: lifecycle, DOM, accessibility, composition.
- `terminalConnection.ts`: WebSocket lifecycle/transport.
- `viewport.ts`: document viewport and keyboard truth.
- `terminalGeometry.ts`: pure grid/scale/row/font persistence math.
- `terminalRefit.ts`: frame coalescing, two-frame settling, 100 ms
  PTY debounce, dimension dedupe, and disposal.
- PTY adapter ownership is unchanged.

Both modules exist and are wired into `TaskTerminal.tsx`, and the
mobile-WebKit terminal behavior suite, including the repeated same-dimension
viewport-burst case, passes as of 2026-07-16.

### `ajax-web::slices::training`

Owns the browser Training surface, a browser adapter over a remote GPU host.
Ajax owns no training truth: the host's `gpu` wrapper, its state file, and
SaySo records stay authoritative; the slice must not depend on `ajax_core`
(architecture guard).

Routes: `GET /api/training/status`, `GET /api/training/models`,
`GET /api/training/datasets`, `GET /api/training/evals`,
`POST /api/training/start`, `POST /api/training/stop`, `POST /api/training/serve`,
`POST /api/training/models/switch`, and `POST /api/training/datasets/select`.
Each call runs `ssh -o BatchMode=yes -o ConnectTimeout=5 <host> <verb> [<arg>]`
on `spawn_blocking`; the host defaults to `llm-gpu` (override with env
`AJAX_TRAINING_SSH_HOST`). Verbs are the constants
`status | start <job> | stop | serve | profile-set <name> | datasets | dataset-select <run_id> | evals`;
argv is those constants plus at most one argument, a profile name validated against
`^[a-z0-9][a-z0-9.-]{0,63}$` and the host-reported profile list, or a dataset
`run_id` validated against `^\d{8}T\d{6}Z-[0-9a-f]{8}$` and the host-reported
dataset list. The browser never supplies argv. ssh stderr is discarded; failures
map to generic 502/504 responses without host detail.

All mutating routes require the same browser-session cookie as other live
control routes plus a JSON body `{ "confirm": true }` (400 without it). `start`,
`models/switch`, and `datasets/select` are refused with 409 while a reported state
shows a `train:` status, a running job, or a running generation. `status` reports
`device` (`gpu` when the GPU lock holds `train:`, `cpu` for other running jobs) and
`pipeline` (the current SaySo run's stage flags).

Security assumption: the VM side exposes only a forced-command SSH key
(`command=…`, `restrict`, `from=` pinned) running `/srv/llm/bin/gpu-ctl`, which
allowlists those verbs. Model switching repoints
`/srv/llm/run/llama-compose.active` at a profile compose file and restarts via
the GPU lock; it is refused while training. The host-side forced-command
script is `scripts/llm-host/gpu-ctl` (deployed to `/srv/llm/bin/gpu-ctl`). Its
`status` reports a run for modal-started jobs (`ajax-job.json`) and, when none is
active, for a job the GPU lock holds as `train:<label>` (progress from the newest
`train-<label>-*.log`); generation `running` also reads true while a
`generators.cli` process exists.

### `ajax-web::adapters::terminal_pty`

Owns the PTY/tmux attach mechanism behind the protected task terminal
WebSocket route. It builds attach commands only from registered task evidence
and forwards terminal I/O over bounded WebSocket frames. Each WebSocket owns a
short-lived PTY child (connection-scoped); ajax-web does not keep an in-process
reconnecting-PTY hub or ring buffer across sockets (PWA/companion must stay
reconnect-safe without process-local bridge state).

The browser’s durable viewport is an **isolated grouped tmux session** named
from the task’s registered session plus a stable per-connection `client=` id
(lazily creating the base task `tmux_session` in the task worktree on first terminal attach if it does not yet exist)
(minted once per terminal connection controller, hashed to a 12-hex suffix).
Duplicated browser tabs must not share that id. Setup uses detached `new-session -d` and treats an already-present ephemeral session (`duplicate session`) as success so reconnect reuses the viewport without attaching during setup; disconnect kills the
PTY child but leaves the ephemeral session for reattach. Destroy/reaper paths
kill orphaned ephemeral sessions; on reconnect the per-connect reaper skips the
linger target so setup can reuse it. Auto-reconnect dials `seed=0` and reuses the
client id; full history seed remains for first connect / manual reconnect.
Browser task terminal WebSocket upgrades require a same-origin `Origin` that
matches the request `Host` in addition to the normal protected-route session
and Cloudflare Access checks.

### `ajax-web::runtime`

Owns Web Cockpit runtime wiring and is not itself a slice. It sets up the Axum
HTTP listener, routing, connection handling, local HTTPS identity, graceful
shutdown, and process-level startup by composing `ajax-web::slices::*` with
`ajax-web::adapters::*`. If `ajax-cli` starts Web Cockpit, the CLI launcher
passes resolved runtime context to `ajax-web` explicitly.

`POST /api/state/query` provides host-side, read-only SQLite inspection for
sandboxed agents, which cannot reach `ajax.db`, `ajax.db-wal`, or `ajax.db-shm`
(the state directory is not mounted into agent containers). It requires the same
session-cookie authentication as other protected `/api` routes. The request is `{"sql":"SELECT ..."}`; the response is
`{"columns":[...],"rows":[[...]],"truncated":false}`. SQLite values become JSON
nulls, numbers, or strings, with BLOBs encoded as hexadecimal strings.

Each request opens the server's configured registry database on a fresh
connection with `SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_NO_MUTEX`, enables
`PRAGMA query_only=ON`, and sets `SQLITE_LIMIT_ATTACHED` to 0. Extension loading
stays disabled. Rusqlite preparation rejects multiple statements; statements
whose `readonly()` is false and SQL errors return HTTP 400 with an error message.
Results stop at 1000 rows, with `truncated=true` when another row exists.

Post-startup Web Cockpit routes snapshot registry state under a short mutex
hold, run external tmux/git probes outside the lock, then merge deltas back
under the lock. `/api/cockpit` refresh follows this pattern so lightweight
routes such as `/api/health` and task detail reads stay responsive during
slow substrate work. Task-terminal WebSocket upgrades read the registered
task evidence needed to build an attach plan, then the PTY/tmux bridge runs
outside the shared-state lock.

Runtime coordination contract (implemented):

- One `tokio::sync::Mutex<()>` process-local async control lane (`control_lane`)
  serializes in-process state replacement and persistence: refresh apply,
  notification delivery recording, actions, task start, harness swap, and
  session writes.
- A separate `tokio::sync::Mutex<()>` `refresh_flight` is the cockpit refresh
  single-flight. Refresh probes (reload-if-stale, tmux/git/gh) run under
  `refresh_flight` without `control_lane`; the probe result is then applied
  under `control_lane`, which is released before deliveries.
- Agent-notification and web-push delivery run under `refresh_flight` without
  `control_lane`, on a snapshot of the applied state, and persist nothing. Their
  delivered status is then recorded under `control_lane`: if the shared revision
  is unchanged, the snapshot is swapped in and the revision bumped, and the
  snapshot is persisted; if a brief session write moved it, the snapshot is still
  persisted through the three-way merge and not swapped, and the next probe
  reloads the delivered marks before it computes pending. A persist failure is
  logged as an error; the delivered marks stay in memory, so they are not resent
  until restart.
- Lock order is `refresh_flight` then `control_lane`, everywhere. Non-chat
  actions, task start, and harness swap take `refresh_flight` before the lane, so
  they still wait for an in-flight refresh (#555 action contract: the refresh
  result is committed, not discarded). Chat-task remediation (Fix CI, Resolve
  conflicts) takes neither: it copies the registry under a brief shared-state
  lock and delivers the brief outside the control lane on a spawned task, so the
  operation finishes even if the client disconnects. Session-path writers (activity reports, session
  model persist, attach) take only the lane and never wait on refresh probes.
- Shared `std::sync::Mutex` guards are held only to clone or replace
  in-memory state, never across commands, persistence, probes, or `.await`.
- The CLI bridge and SQLite optimistic revision/merge remain the cross-process
  concurrency authority; the web runtime owns no second merge policy.
- `OperationCoordinator` intentionally admits only one mutation at a time for
  the single-operator / whole-context-snapshot design. Per-task mutation
  concurrency is deferred until task-granular commit semantics exist and
  measurement justifies it.
- Lightweight health/static/detail reads and PTY work remain outside the
  control lane after short snapshot reads.
- Cockpit reads serve the current server-owned projection from shared state
  while a refresh is in flight (`refresh_flight` is held); they do not cache that
  fallback response. Later polls use the normal refresh path when the flight is
  free or the cache TTL expires.
- The apply step holds `control_lane` briefly with a blocking lock. A refresh
  whose base revision moved before apply (a brief session write) is discarded
  and redone by the next poll. Its probe result is never persisted, delivered,
  or swapped in.
- Session activity reports from chat session actors try the control lane
  without waiting. When the lane is busy the report is deferred to a FIFO
  queue that a dedicated thread applies under the lane once it frees; later
  reports queue behind deferred ones so they apply in arrival order (#1472).
  The session actor never waits on the lane (#1083). Non-lane failures
  (missing task, unsaved registry) still fail the report so the chat
  surfaces them.

The control lane (`control_lane`) is acquired by the cockpit refresh apply step
(blocking) and, after `refresh_flight` and operation admission, by the non-chat
action, task-start, and harness-swap handlers (chat-task remediation does not
take it), pinned by runtime concurrency tests. The
refresh probe holds only `refresh_flight`; the browser GET takes `refresh_flight`
with `try_lock` and the push tick with `blocking_lock`.

### Post-startup runtime refresh

`ajax-core::runtime_refresh` owns refresh tiers. Steady-state Cockpit polling
uses `RefreshTier::Live`, which skips default orphan git discovery when runtime
projections are fresh. `RefreshTier::Full` remains available for explicit
recovery and maintenance. Agent status is hydrated once per refresh from the
`AgentStatusSource` (canonical JSONL fold plus wrapper snapshot). Registered
tmux sessions are matched by exact expected
session names, not `ajax-{repo}-{handle}` parsing, so hyphenated repo names do
not trigger false orphan discovery.

External command specs for refresh, status, and pane probes carry bounded
timeouts in `ajax-core::adapters`. `CountingCommandRunner` provides reusable
command-budget fixtures for regression tests.

### Native and Web persistence

`ajax-cli::context` uses an Ajax-owned SQLite revision for optimistic
concurrency. Snapshot saves compare and advance that revision in the same
transaction; stale writers reload and merge independently added durable facts,
while incompatible same-task changes surface an explicit conflict instead of
last-writer-wins overwrite. SQLite mtime remains only a reload optimization.
CLI entry points load through `TrackedContext` so native saves participate in
the same merge contract as Web Cockpit.

The CLI bridge and SQLite optimistic revision/merge are the cross-process
concurrency authority. The web runtime owns no second merge policy; it
delegates commit/reload through the same revision-checked path.

Native Cockpit's interactive loop shares the same reload-on-mtime and
save-on-operator-action contract Web Cockpit uses. Each cockpit refresh checks
the state file mtime and reloads SQLite into the in-memory registry when it
has advanced (typically because the Web Cockpit companion or another writer
has persisted a change), and each pending cockpit action that mutates state is
persisted through `save_context_with_state` before the next iteration. The
exit-time `save_tracked_context` in `run_with_args_to_writer` remains as a
defensive backstop for state that escaped the loop's per-iteration save path.

Start execution exposes persistence checkpoints after provisional intent and
each successful provisioning receipt. The CLI Web adapter persists those
checkpoints before later external effects, so interrupted starts remain
observable and resumable.

Ship, tidy, and drop task operations refresh or re-observe substrates in
`ajax-core::task_operations` before planning destructive work. Web and CLI
surfaces delegate to these core operations rather than duplicating preflight
logic.

The browser shell consumes the same Cockpit view model as the native TUI.
Browser-specific DTOs may be narrower or differently named, but they are
projections of core output contracts, not separate task models. Any
browser-only restriction belongs at the adapter capability boundary; core
remains responsible for deciding which task actions are valid for a task.

Web Cockpit may use HTTP, TLS, filesystem storage for certificates, and static
asset embedding inside `ajax-web`. Those mechanisms must not move into
`ajax-core` or `ajax-tui`.

Web operations are coordinated by request ID and task key. External operation
work runs outside the global shared-state lock, then commits against the
prepared revision; stale commits return conflicts instead of replacing newer
state. When an operate or start reports a durable persist but loses the
process-local revision CAS (for example to a terminal acknowledgment or a
concurrent read-side metadata save), the runtime reloads authoritative SQLite
state into shared memory when present; otherwise it installs the durable operate
clone. The response always includes a fresh cockpit view instead of a false
generic conflict. `/api/cockpit` adds a short refresh TTL and single-flight gate so
near-simultaneous polls reuse the same refreshed projection, and task mutations
invalidate that window. Terminal bridge cleanup and substrate probes are
bounded so browser disconnects, pane probes, or slow external commands do not
starve lightweight routes. Supervisor cancellation terminates and awaits the
child process before reporting completion, with a bounded wait.

The process-local `OperationCoordinator` is an intentional single-operator
ceiling: only one mutation may be in flight at a time, and per-task mutation
concurrency is outside this alignment and deferred until task-granular
commit semantics exist and measurement justifies it.
