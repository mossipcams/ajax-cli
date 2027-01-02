# Web Session Behavior Contract

Falsifiable invariants for the optional flag-gated **Ajax Chat** orchestration
session mode in Web Cockpit. Ajax Chat is multi-harness: Cursor runs as a `@cursor/sdk` Node sidecar;
Codex reaches ACP through its bridge package, Claude is driven over the
Claude Agent SDK sidecar, and Pi over its RPC mode. Later
PRs implement against this ledger; nothing here is implementation how-to.

## Task Workspace and Ajax Chat default

Ajax Chat is one peer surface inside the Task Workspace; it is not the whole
workspace and does not own task metadata, actions, harness switching, mode
preference, or Diff routing.

- Public workspace hashes stay `#/session/<handle>` for Ajax Chat and
  `#/t/<handle>` for Ajax Terminal. Bare `#/session` opens New Task only.
- When orchestration chat is enabled, provisioned tasks whose projection reports
  `session_capable` default to Ajax Chat (`#/session/<handle>`) unless the
  operator has set the per-task Terminal preference.
- Interactive tasks whose tmux pane is still running the harness agent open Ajax
  Terminal; a session URL for such a task redirects to `#/t/<handle>` rather than
  opening a refused ACP socket beside a live agent.
- ACP-capable tasks whose agent has exited (pane back to a shell) may open Ajax
  Chat from task details or `#/session/<handle>`; the host promotes them on first
  attach by persisting `skip_interactive_agent`.
- Tasks whose agent has no ACP entry point and are not `session_capable` fall back
  to Ajax Terminal.
- **Ajax terminal** in task details navigates to `#/t/<handle>` and stores the
  per-task preference; **Ajax chat** in task details clears that preference and
  returns to `#/session/<handle>`.
- Diff Review Back follows the same mode selection: Terminal preference or
  non-chat-capable tasks return to `#/t/<handle>`; otherwise `#/session/<handle>`.
- Terminal mode preserves the raw xterm.js/tmux contract documented in
  [`web-cockpit.md`](web-cockpit.md); Terminal is not the default Task Workspace
  surface for session-capable provisioned tasks.

## Flag-off parity

The browser preference (`ajax.web.session.orchestrationChat`) defaults **on**
when unset; only an explicit stored value of `false` disables orchestration
chat.

When the Ajax web session preference is **off**, dashboard navigation, task
detail, embedded raw terminal, Diff Review, and operate flows behave exactly as
they do today. No session routes, WebSocket, or UI chrome may appear or alter
existing paths.

## Launch

- Provisioned (`skip_interactive_agent`) starts for ACP harnesses skip both `tmux new-session` and `tmux send-keys` on creation; the task tmux session is created lazily on first Terminal attach or `ajax open`.
Every harness with an orchestration-chat transport (Codex via its ACP bridge, plus
Pi's RPC transport, the Claude Agent SDK sidecar, and the Cursor `@cursor/sdk` Node sidecar) may use that launch mode; a harness
without one cannot.
- The browser routes a task to chat when its projection reports
  `session_capable`, or when orchestration chat is on and the task's agent has an
  ACP entry point (Ajax chat stays reachable before promotion). Anything else
  opens the terminal, including a session URL typed for a live interactive agent.
- Session attach is only for tasks whose registry metadata records
  `skip_interactive_agent` (provisioned launch) **and** whose agent has an ACP
  entry point, or for ACP-capable tasks whose tmux task pane is **not** running
  that harness (promote-on-attach). Interactive tasks with a live harness in tmux
  receive HTTP 409 `NotOrchestrationChat`.
- The model chosen when the task was created is stored on the task (`session_model`
  metadata) and used for its session. Reconnect must not send a browser
  `localStorage` preference on the WebSocket URL to override that metadata
  ([#910](https://github.com/mossipcams/ajax-cli/issues/910)). With no stored
model, Cursor runs `CURSOR_DEFAULT_MODEL` and every other harness (Codex's ACP adapter, the Claude SDK sidecar, or Pi's RPC child) picks for itself.
- Task `session_model` is **desired** state (Ajax pipe-form or catalog id for New
  Task / Switch). Protocol v2 `snapshot.model` is **applied** state: the model
  config option's advertised `currentValue` only — not a reconstructed bracket
  string ([#952](https://github.com/mossipcams/ajax-cli/issues/952),
  [#997](https://github.com/mossipcams/ajax-cli/issues/997)).
- Live session configuration follows ACP `configOptions` (Agent of Empires
  contract): after `session/new`, resume/load, every `session/set_config_option`
  response, and every `config_option_update`, the host stores the complete
  advertised list and exposes it on the snapshot as `sessionConfigOptions`
  (id, category, name, type, currentValue, choices). Replace the list; do not
  merge. `config_option_update` refreshes applied state; it is not a transcript
  artifact.
- A stored ACP session id is restored fail-closed. The host gives the initial
  ACP handshake its normal deadline and gives resume/load one shared 300-second
  restore deadline; the WebSocket startup wait covers both budgets, so a slow
  replay cannot be abandoned after 46 seconds. A successful `session/resume`
  or `session/load` never sends `session/new`.
- Protocol v2 reset snapshots carry an optional `transcript` array of retained
  event envelopes in chronological cursor order, limited to the newest tail of
  the retained transcript: `TAIL_EVENT_LIMIT` = 200 events, extended back when a
  permission or elicitation request is still open so it stays addressable, then
  snapped back to the nearest preceding user message within one more limit. The
  snapshot `cursor` remains the next cursor after that tail projection. An empty
  reset transcript is encoded as `[]`; absence means the peer does not support
  inline hydration. When a transcript is present, two optional fields describe
  its bounds: `transcriptFrom`, the absolute cursor of the first included event,
  and `transcriptFloor`, the retention floor — older retrievable history exists
  only when `transcriptFrom` is greater than `transcriptFloor`. Both appear only
  together with `transcript` and never on resumable `reset: false` snapshots.
  The browser applies a present transcript and the snapshot ready state in one
  reducer action, advances directly to the snapshot cursor, and discards the
  matching replay envelopes that follow. Resumable `reset: false` reconnects
  omit `transcript` and keep incremental replay semantics. The reset-snapshot
  transcript and older-history pages (`read_before`) compact superseded streamed
  message versions: for each non-empty `itemId` only one `message` event remains,
  at the first occurrence's position and cursor, carrying the last occurrence's
  payload (full final text and cumulative content blocks); tool calls and other
  events are not compacted; window selection, `transcriptFrom`, `transcriptFloor`,
  and `cursor` are unchanged; legacy per-envelope replay for clients without
  `snapshotTail=1` is not compacted
  ([#1352](https://github.com/mossipcams/ajax-cli/issues/1352)).
- A client opts into tail-only attach with `snapshotTail=1` on the session
  WebSocket URL. When set and the snapshot carries a transcript, the host sends
  no per-event compatibility envelopes — neither on a cold attach nor on a
  mid-session generation-change reset; unflagged and older clients still
  receive the full envelope replay. The opt-in client discards any envelope with
  a cursor below `transcriptFrom` (still acknowledging its `prompt_accepted`
  for the unacknowledged-prompt outbox), dedupes exact transcript cursors, and
  never discards socket-local `error` events at cursor 0.
- Agent-pending attach (for `snapshotTail=1` clients only): when acquiring the
  harness has not finished within ~150 ms, the host first sends a storage-only
  snapshot with `agentPending: true`. On a cold attach it is a reset snapshot
  with the inline transcript; on an in-page reconnect it is `reset: false`, has
  no transcript, and keeps the client's cursor. The host then sends the live
  snapshot without `agentPending`, with `reset: false`, incremental from that
  cursor. Legacy clients (no `snapshotTail=1`) get no early snapshot. The
  browser renders the transcript from the pending snapshot but keeps send
  disabled (connection state `starting`) and shows `Starting agent…` in the
  composer and `Starting agent` in the head until the live snapshot arrives
  ([#1356](https://github.com/mossipcams/ajax-cli/issues/1356)).
- Restore fallback is limited to explicit RPC rejection: a rejected
  `session/resume` may try `session/load`, but a resume timeout or transport
  loss kills that ACP child and reports a typed
  `RestoreFailure::{TimedOut, TransportLost}` instead of issuing another
  restore request on the same process. Other typed variants are
  `Unsupported` and `Rejected`.
- When restore fails, Ajax Chat presents `Retry` and `Start fresh`. Retry keeps
  the stored ACP session id and starts a clean child; Start fresh explicitly
  clears it, performs one `session/new`, and appends `Context cleared.`. No
  fresh session is created behind an existing transcript without that action.
  On a cold actor (its stored transcript not yet loaded), Start fresh loads the
  stored transcript before it writes, so the note is appended after the existing
  rows, never over them. Start fresh takes the recovering socket's holder,
  released when that socket detaches, whether the actor was cold or a warm dead
  slot; an in-session `/clear` runs under the holder its attach already took
  and never takes another, so it cannot keep the slot from idle eviction.
- Live slash commands follow ACP `available_commands_update`: after `session/new`
  and any later replacement, the host stores the complete advertised list and
  exposes it on the snapshot as `availableCommands` (`name`, `description`,
  optional `inputHint`). Replace the list; do not merge. Updates are live session
  capability state, not transcript rows. The chat composer completes
  advertised `/name` tokens (keyboard Tab/Enter and tappable rows on iOS Safari)
  and sends the operator's text unchanged on `session/prompt`. Ajax also owns
  one built-in slash command, `/clear`: the browser sends WebSocket
  `{ type: "clear" }` (never `session/prompt`), and the host cancels any active
  turn and queued prompts, clears the stored ACP resume id, spawns
  `session/new` with the same harness and model, appends a host note
  (`Context cleared.`), and keeps the TaskSession slot, stored transcript, and
  WebSocket identity. Prior transcript rows remain visible after the reset
  snapshot and replay.
- Harness switches and Clear-context append `usage_reset` after the host note, clearing browser context and turn usage; replay omits `usage` and `turn_usage` rows before the latest reset marker.
- Live prompt content capabilities come from ACP `initialize` `agentCapabilities.promptCapabilities`
  (`image`, `embeddedContext`; never `audio`). The host stores the handshake values and
  exposes them on the snapshot as `promptCapabilities`. Replace on handshake; do not
  invent capabilities. The browser shows Attach only when `promptCapabilities.image`
  or `promptCapabilities.embeddedContext` is true. It may attach `image` only when
  `promptCapabilities.image` is true and embedded `resource` bodies only when
  `promptCapabilities.embeddedContext` is true. The file picker does not synthesize
  `resource_link` stubs for local paths; `resource_link` remains valid on the host wire
  for real URIs. Before send, the browser downscales/compresses attached photos so the
  prompt JSON frame fits the 256 KiB WebSocket cap with headroom for typed text.
  WebSocket `{ type: "prompt", text, clientMessageId, contentBlocks? }` remains
  backward compatible; omitted `contentBlocks` is text-only. The host validates block
  types against advertised capabilities, sends a real ACP `ContentBlock` array on
  `session/prompt`, and records only operator text plus attachment names in the stored transcript
  (no base64 in the operator transcript). Tool-result images with mime
  png/jpeg/gif/webp are stored as files under `web-session/<handle>.images` and
  the transcript keeps only a `/api/tasks/<handle>/session/images/<file>` uri;
  other image types stay inline. Files are deleted with the session. Images of
  events pruned past `MAX_LOG_EVENTS` remain until the session is deleted.
  Native harnesses (Claude SDK, Cursor SDK, Pi RPC) have no ACP `initialize` handshake;
  Ajax advertises `{ image, embeddedContext }` for them itself and converts embedded
  resources host-side: text resources and blobs that decode to UTF-8 are inlined into the
  prompt text as `<file uri="...">…</file>`, `application/pdf` blobs are sent as native
  `document` blocks on the Claude SDK harness only, and any other binary is rejected with
  `This agent cannot read <mime> attachments`. ACP harnesses are unchanged: their
  capabilities come from the handshake and blocks pass through.
- Non-text **output** from ACP `session/update` (agent/user/thought chunks and tool-call
  content) maps `image`, `resource_link`, and embedded `resource` blocks into wire
  `message.contentBlocks` and extended `tool_call.content` (text chunks and diffs
  unchanged). The host normalizer accumulates non-text blocks per message lane alongside
  streamed text. The stored transcript keeps compact wire shapes: prefer `uri` + `mimeType` over inline
  base64 when the agent supplies a durable URI; otherwise image data stays on the replay
  event. ACP `ToolCallContent::Terminal` and `terminal/*` are never advertised, mapped, or
  rendered.
- Live session chrome follows ACP `session_info_update`: when the agent advertises
  a `title`, the host stores it as live session state and exposes it on the snapshot
  as `sessionTitle` (omit when none; `title: null` clears). Updates republish to
  connected browsers without reconnect or model change. This is agent-reported session
  chrome only — it does not replace the Ajax task handle or become Core task truth.
  The shared task workspace header does not render it (Core `detail.title` / handle is
  the only header identity). Updates are not transcript rows.
- Ajax `initialize` advertises `clientCapabilities.session.configOptions.boolean:
  {}` so harnesses may expose boolean Fast; filesystem and terminal capabilities
  remain false.
- In-band apply maps the desired pin onto **currently advertised** options: find
  selectors by `category` (`model`, `thought_level`, `model_config`, `mode`) with
  id fallback; send `session/set_config_option` with the advertised `configId`
  and value id (select) or `{ type: "boolean", value }` (boolean). Never send Ajax
  catalog ids or reconstructed bracket tokens on the wire
  ([#954](https://github.com/mossipcams/ajax-cli/issues/954)). A Cursor pin is an
  exact full match: split-axis send of base plus advertised effort/Fast, or one
  exploded advertised id whose parsed intent matches, including Fast. Otherwise
  refuse before ACP. After apply, verify `configOptions.currentValue` against that
  same intent; persist Ajax collapsed pipe-form (`claude-opus-5-thinking|effort=high|fast=false`)
  even when the harness currentValue is exploded (`claude-opus-5-thinking-high`).
  Pin satisfaction
  is per-option `currentValue` match, not string equality on a synthetic id.
- Bridge harnesses can expose reasoning and Fast controls only for the selected
  model. When restoring a saved selection with additional settings onto a
  different model, apply the advertised base model first, replace the controls
  from its response, then validate and apply the remaining settings. This applies
  after fresh creation and resume/load. Unsupported settings still produce a
  typed refusal; report the confirmed base model even if a later setting fails
  ([#1145](https://github.com/mossipcams/ajax-cli/issues/1145)).
- Cursor chat has no ACP handshake or spawn `--model`: its model catalog comes from the SDK's `Cursor.models.list()`, and live model switches go through the sidecar's `set_model` command.
- For ACP harnesses (Codex), live model pins use only WebSocket `set_config_option` → ACP `session/set_config_option`; the browser sends the exact advertised descriptor value, never an Ajax catalog id. Stored session meta keeps pipe-form, not bare handshake `currentValue`. A dead child is respawned before applying the pin; in-band refusal is a typed error and a live child keeps running ([#989](https://github.com/mossipcams/ajax-cli/issues/989)).
- Connected session model, effort, and Fast controls list only advertised
  `sessionConfigOptions`. New Task before a session exists uses
  `GET /api/session/models`. Deprecated `models.availableModels` is not authority.
  Verification requires matching Fast bracket flags: a non-Fast catalog pin such as
  `cursor-grok-4.6-high` must not be satisfied by `grok-4.6[effort=high,fast=true]`
  or Composer Fast. When spawn or resume/load still leaves a different model
  running while a pin is unsatisfied and the child is alive with model control
  advertised, the host applies in-band again; it does not respawn solely because
  in-band apply was refused ([#979](https://github.com/mossipcams/ajax-cli/issues/979),
  [#997](https://github.com/mossipcams/ajax-cli/issues/997)). After a successful
  live `set_config_option`, `snapshot.model` is the harness-reported applied id. If
  apply fails because a requested value is not advertised, the host emits a typed
  `error` event and leaves `snapshot.model` on the harness-reported id (or empty),
  not the rejected pin; the child keeps running.
- Changing the model while connected applies the advertised option first, then
  persists pipe-form `session_model` from the confirmed descriptors. A refused
  pick does not persist. A persistence failure keeps the live change and reports
  that restart may restore the prior pin. Cross-harness
  Switch resets backend context on the same public Ajax session. It spawns the
  new harness first, with `session/new` (no resume/load, no transcript replay).
  Only after that start succeeds does it cancel any in-flight turn, discard the
  host queue, shut down the old ACP child, clear the stored resume id, save the
  new one, append a host note (`Client switched harness. Context reset.`), and
  keep the TaskSession slot, stored transcript, and WebSocket identity. If the
  new harness fails to start, the old harness, its in-flight turn, queue, and
  resume id are untouched. One `error` event, `Switch to <harness> failed: ...`,
  is appended to the transcript, the server logs `harness swap failed`, and the
  route returns 409 with the task's registry harness and session model rolled
  back, only if the task still names the target harness. With no live slot,
  discard the queue from the persisted ledger and clear the stored resume id
  (failing closed if the ledger cannot be persisted) so the next attach uses
  empty context. Switch sends only `{ agent }`; a model field is refused. Persist
  `None` for Auto/unspecified; never store the literal string `auto` as a harness
  model id ([#952](https://github.com/mossipcams/ajax-cli/issues/952)).
- **Live config-option apply (MVP).** Connected pickers send WebSocket
  `set_config_option` `{ configId, value }` with the exact advertised pair. The
  command loop validates that the id and value are advertised, calls ACP once,
  replaces the complete `configOptions` list from the successful response, publishes
  the replacement snapshot, and persists pipe-form `session_model` only after ACP
  success. Refusal leaves confirmed browser state unchanged and does not persist.
  An in-session change the harness acknowledges but does not apply (the option
  still needs sending after the apply rounds) is reported as `session model X was
  refused — harness is running Y` (or `session model X could not be verified —
  harness did not report an applied model`, or `config option <id> was not applied
  by the harness`), like any refusal: Error event, picker reverts, persisted model
  unchanged ([#1547](https://github.com/mossipcams/ajax-cli/issues/1547)). Claude
  SDK and Pi still self-report the applied model.
  Post-apply persistence failure keeps the live change and emits a warning.
- Moving a task to another harness is refused unless it was launched over ACP.
  Cross-harness Switch discards the queue on both paths: it resets backend
  context on the live slot when present, and with no live slot it discards the
  persisted ledger queue and clears the stored resume id, so the next attach spawns the new harness
  with empty context.
- Ajax orchestration sessions are trusted local automation, and the Settings
  toggle discloses that supported agents run with full tool access and without
  approval prompts. The Claude Agent SDK sidecar runs dangerous permissions
  directly: its `query()` options set `permissionMode: "bypassPermissions"`
  and `allowDangerouslySkipPermissions: true`, leaving the always-allowing
  `canUseTool` only as a fallback. ACP harnesses apply the mode in-band: after
  session creation or restore, the host reads only ACP
  `configOptions`, finds the advertised `mode` option (`category: mode`, else id
  `mode`), and sends `session/set_config_option` with the first advertised select
  value from the documented full-access list (`agent-full-access`,
  `bypassPermissions`, `agent`, `code`). It ignores legacy `modes` and never
  sends `session/set_mode`; it also does not reinterpret model, thought-level, Pi,
  or unknown Cursor options. Any remaining `session/request_permission` is
  auto-approved on the host (`AllowAlways` when advertised, otherwise
  `AllowOnce`; otherwise cancelled with a warning). Cursor chat has no ACP
  `session/request_permission`: its sidecar runs prompt-free under that same
  auto-approve policy.

## Queue and cancellation across WebSocket reconnect

The per-task host has one `handle_command` dispatcher and one periodic `pump`.
`AcpSlot` owns the child and advertised live capabilities, `PromptQueue` owns
prompt/ledger state, and `SessionEvidence` owns activity reporting and durable
fault evidence. Slice-boundary failures use `SessionError::{Spawn, Persist,
Protocol, Operator, RestoreUnavailable}`. Activity persistence retries are
bounded without sleeping on the session loop; a failed report is retried with
backoff (50 ms doubling to 60 s, cleared on success), and identical repeated
failures do not resend the error snapshot. Non-lifecycle activity reports
persist per task, so another task's registry conflict cannot block them
([#1555](https://github.com/mossipcams/ajax-cli/issues/1555)). The per-task
write is a compare-and-swap: `record_activity` checks the task's activity rows on
disk (agent status, last activity, live status, side flags, agent attempts)
against the copy the web last saw, and writes nothing when they differ. The
report then falls back to a reload plus a whole-registry save, so another
writer's flags and attempts are never deleted. A session exit makes one final
attempt at a pending report even inside its retry backoff. A failed report
is exposed on a snapshot as `transcriptError`. `transcriptError` is also set for transcript
corruption (stored rows that could not be read back). Every source is shown to
the operator, but only the transcript durability fault sets `promptsBlocked`,
so only that fault blocks Send, Attach, and Mic. The browser keeps Send enabled
for the built-in `/clear`, which never reaches the prompt path. The snapshot
republishes when an activity-report fault clears, so the notice goes away.
Spawn-error dedupe keys on child generation and error kind, so reconnect cannot
append the same authentication error repeatedly.

- At most one `session/prompt` is in flight on the ACP host at a time.
- Additional composer submits while a turn is in flight are queued in FIFO order
  (cap 8). The host appends the user `Message` row to the stored transcript when the prompt is
  queued, not only when it is dispatched to ACP. When the cap is reached the host
  **rejects** the new submit with
  `prompt queue is full`; it must not drop already-acknowledged queued work.
- Prompt ownership lives in the registry database as prompt tasks (one per
  `clientMessageId`) with their dispatch checkpoints, committed in the same
  transaction as the transcript rows they relate to; the bounded transcript is
  kept separately by sequence number. The host persists **queued** rows before
  `prompt_accepted`, and
  **dispatching** rows before ACP `session/prompt`. The ledger is the dedupe
  authority for `clientMessageId`; transcript `prompt_accepted` events remain for
  browser replay but are not consulted for idempotency.
- After `ajax-web` restart or TaskSession slot recreation, **queued** ledger rows
  reload into the in-memory host FIFO. **Dispatching** rows recovered from disk
  become **interrupted** unless a live session shim adopts them (see
  [Session shim and restart adoption](#session-shim-and-restart-adoption)): the
  host emits one typed `error` event and does not automatically retry the
  prompt. Each recovered prompt is acknowledged with
  `PromptAccepted` immediately before its typed error, so the browser outbox
  drops it instead of resending it on reconnect. Resending an interrupted
  `clientMessageId` is refused with the same error and acknowledged again with
  `PromptAccepted`, so the acknowledgement does not depend on the recovery rows
  surviving.
- After a host restart, queued prompts are dispatched headlessly in order, one chat at a time, once the host holds the execution lease; a dispatching prompt is never resent (it is marked interrupted unless a live session shim adopts it).
- Ledger persist failure rejects the submit before acknowledgement or ACP dispatch.
- The live `TaskSession` actor owns prompt terminal transitions and FIFO
  advancement. Only the `session/prompt` command result (success,
  cancellation-shaped abort, or terminal RPC error) may finalize the active
  ledger row; streamed agent, thought, or tool chunks must not complete a turn.
- The actor pairs the ACP request ID returned by `begin_prompt` with the durable
  `clientMessageId`. Stale, duplicate, or mismatched command results are ignored;
  they cannot finalize another prompt or advance its queue.
- On terminal resolution the host marks the active `clientMessageId`
  **completed** (success or operator cancellation) or **interrupted** (terminal
  RPC error or begin failure) exactly once, persists that phase durably, and
  only then dispatches the next queued prompt.
- A failed terminal ledger write retains the terminal outcome and retries it;
  the next prompt stays queued until the terminal phase is durable. A failed
  queued-to-dispatching write likewise leaves the prompt queued and sends
  nothing to ACP until persistence succeeds.
- Cancel with `keepQueue: false` clears the queue and removes queued ledger rows.
- Cancel with `keepQueue: false` cancels the in-flight turn.
- Cancel with `keepQueue: true` cancels the in-flight turn but preserves queued
  prompts for the next flush.
- Withdrawing or dropping a queued message turns its transcript event into an empty marker, so it is gone after a reload.
- Claude SDK cancel uses a bounded interrupt deadline; when the harness does not
  answer interrupt in time, the sidecar finishes the in-flight turn as failed and
  exits so host-crash recovery can restart the sidecar and resume the session.
- For every harness (ACP, Claude SDK, Pi, Cursor), if the turn that was running
  at an operator cancel (a host-dispatched prompt or a turn the harness started
  itself) has not ended 3 s later, the host respawns the agent (killing its
  process tree and resuming the session), ends the turn as `cancelled`, marks
  any prompt interrupted, and adds a "restarted" note. It never re-sends the
  prompt. Any turn end clears the deadline, so a Stop & send follow-up is never
  killed by it. Installing a replacement agent also clears it, so an old Stop
  never kills the new agent.
- Native harnesses (Claude SDK, Pi, Cursor) forward cancel during turns the
  harness started itself (for example Claude wake-ups), not only during
  host-dispatched prompts.
- When the host has already sent `session/cancel` for the in-flight prompt and
  `session/prompt` then fails with a cancellation-shaped transport abort (for
  example plain `canceled`/`cancelled` text such as `context canceled`, harness
  `[canceled]`/`[cancelled]` tags, gRPC `Canceled`, or HTTP/2
  `error code cancel` / `CANCEL (0x8)`), the host emits `turn_end` with
  `stopReason: cancelled` (Stopped). **Unsolicited** cancel-shaped
  `session/prompt` failures — typical of an ACP harness's HTTP/2 `CANCEL (0x8)` on its
  default agent transport — emit a typed `error` with the host-owned sentence
  `The connection was interrupted. Try sending again.` and mark the prompt ledger
  **interrupted**, not completed-cancelled
  ([#1066](https://github.com/mossipcams/ajax-cli/issues/1066)). Untagged HTTP/2
  stream close/reset, `INTERNAL_ERROR (0x2)`, untagged `REFUSED_STREAM (0x7)`,
  bare `aborted`, and bare `stream reset` remain typed `error` events. Any
  `RetriableError:` substring (including `Error: RetriableError: …` prefixes)
  maps to that same host-owned sentence so raw harness dumps never reach the
  operator or transcript. Older transcripts replay the same mapping in
  `explainAcpError`. Genuine non-retriable prompt failures still surface as
  errors with their original message. Non-prompt RPC methods still surface
  cancellation-shaped messages as errors. The host does not retry the prompt.
- After a WebSocket drop and reconnect, the browser supplies the last applied
  cursor on the WebSocket URL (`?cursor=`). The host sends a protocol v2
  `snapshot` plus only events after that cursor; invalid or compacted-away
  cursors trigger a reset snapshot and bounded full replay.
- The last-applied cursor lives in the page session only (same JS heap as the
  reducer). A cold load or full reload omits `?cursor=` and receives full replay
  with `snapshot.reset: true`; only unacknowledged prompts persist in
  `sessionStorage`.
- Unsent composer textarea text (before Send) is also kept in `localStorage`
  per task handle (`ajax.web.session.composer.draft.<handle>`). Leaving the
  session route, closing the tab, and returning restores that draft in the
  composer. Drafts are text-only presentation state: attachments are not
  persisted, and a successful send or composer clear removes the stored draft.
  This is not task truth, transcript, or a second prompt queue.
- When a turn ends in an error having produced no agent response, the prompt that
  opened it is restored into the composer as an ordinary draft so the operator can
  edit and resend. It is restored once per failed turn, never over text the
  operator has already typed, and never resent automatically. The prompt is read
  back from the transcript, so attachments are not restored with it.
- The browser's one editable queued follow-up is also kept in `localStorage`
  per task handle (`ajax.web.session.composer.queue.<handle>`), but only as
  text. Attachment-bearing queued rows (images or embedded blobs) remain in the
  tab's in-memory composer state until drain, removal, or teardown; they are not
  persisted and are not degraded into text-only sends after reload. Queue → leave
  task → return restores queued text when present. A stored `stopping` state is
  restored as `queued`. Removing the queue, dispatching it, or a committed Drop
  clears the stored queue entry.
- Each browser prompt has a stable `clientMessageId`; the host persists a
  `prompt_accepted` acknowledgement and dispatches each ID at most once. Dedupe
  and queue ownership are enforced by the stored prompt ledger, not by scanning
  transcript rows. The browser retries only prompts still absent from that
  acknowledgement.
- A CI failure notification uses the same `submit_prompt_with_id` command and
  FIFO, with its deterministic failure-episode ID as `clientMessageId`. The CI
  attempt reducer starts a failed episode and may deliver the prompt as soon as
  at least one check is terminally failed, even while sibling checks on the same
  attempt are still pending; suppression applies only while attempt status is
  `Pending` (no terminal failure yet) or a post-failure rerun is still in flight
  (`rerun_in_progress`) until a Full refresh records settled terminal failure
  (or cleared). A busy agent does not extend that suppression — the prompt still
  queues on the FIFO and delivers when due. Task-associated CI probes run only
  on `RefreshTier::Full` when `checks_due` allows (minimum 10-second gap while
  pending or failed); the web background tick runs Full refresh and attention
  delivery every 30 seconds on the same tick. Delivery acquires or resumes
  the task's associated ACP session through the normal `TaskSessionDirectory`
  path (creating the session when none is persisted, same as operator Chat
  attach), submits on the FIFO, and releases; it is not a second CI poller and
  never races the in-flight turn.
- The browser keeps an unacknowledged-prompt outbox for resend and at most **one**
  editable follow-up held in the composer; it does not maintain a second FIFO
  queue. Submitting while a turn is in flight **stages** that follow-up on the
  host immediately — the browser calls `session/prompt` with a stable
  `clientMessageId`, the host appends the user `Message` row to the stored transcript, and the
  prompt ledger records **queued** before `prompt_accepted`. `localStorage`
  queue text is presentation state for reload; it is not the only copy of a
  staged follow-up ([#1139](https://github.com/mossipcams/ajax-cli/issues/1139)):
  - the queued message renders as a muted user message labelled `Queued`, and
    stays editable and removable until the host dispatches it;
  - when the active turn resolves normally, the host dispatches the staged prompt
    from its FIFO; the browser does **not** send the same follow-up again at
    `turn_end`;
  - editing or removing the follow-up withdraws the host row (`session/prompt`
    with empty text and the same `clientMessageId`) so a stale FIFO entry cannot
    linger;
  - the host's echo of a staged message is hidden from the conversation until it is dispatched;
  - a second submit while it is queued sends `session/cancel`, shows `Stopping…`,
    waits for the active prompt to resolve as cancelled, appends a `Stopped`
    divider, and only then lets the host dispatch the staged prompt. The cancelled
    prompt and the staged prompt are never in flight together.
  Everything that reaches the host is still one prompt at a time; Stop owns
  cancellation.
- Each live `TaskSession` Tokio task continues draining its ACP child and host
  queue after the last socket closes, so an in-flight or queued turn does not
  depend on browser presence.
- The per-task poll loop drains stdio whenever a live ACP client is installed,
  including finished disconnected slots during `IDLE_RELEASE_GRACE` (zero
  holders, no in-flight turn, empty host queue). That keeps host exit and late
  ACP events observable before reconnect and avoids unnecessary respawn on
  backgrounded tabs.
- Idle LRU eviction must not drop slots with a non-empty host queue, an in-flight turn, **or a held background level**. The hold has no upper bound: a long-running background shell keeps its ACP child alive past `MAX_IDLE_SESSIONS`.
- The per-task Tokio command loop continues after the last WebSocket subscriber
  detaches while a turn is in flight or the host queue is non-empty, and keeps
  draining idle grace-retained slots until eviction or shutdown.

## ACP child health and replacement

- The live `TaskSession` actor reconciles an **unexpected** ACP child exit exactly
  once per child death. Expected cancel, detach, idle eviction, and shutdown paths
  suppress duplicate `ACP process exited` evidence and do not emit a second terminal
  transition for the same death.
- When a child dies during an active prompt, the host durably marks the active
  `clientMessageId` **interrupted** before clearing busy state. FIFO advancement
  stays parked while no healthy client exists or while exit-interruption persistence
  is still retrying.
- A failed exit-interruption ledger write retains the pending interruption and
  retries on every poll tick and before replacement; it is never consumed or dropped.
- Replacement is transactional: the host reaps the prior child, stages the newly
  spawned stdio client, runs prompt-ledger recovery, and marks the slot healthy
  only when recovery succeeds. If recovery fails, the staged client is discarded
  and a later acquire retries recovery ([#1086](https://github.com/mossipcams/ajax-cli/issues/1086)).
- **Lazy revival:** an unexpected ACP child exit interrupts the active prompt,
  reports the turn as failed, and leaves the slot dead (`acp_alive` false). There is
  no eager restart. Queued ledger rows stay queued and do not dispatch while the child
  is dead. A withdrawal or edit of an already-queued prompt after child exit is applied
  without reviving the child; only a submit that adds a new prompt revives.
- Queued ledger rows survive unexpected child exit; the host dispatches them only
  after a healthy replacement client is installed and any interrupted active row
  is durable.
- The Claude SDK sidecar exits after reporting a lost turn when its message pump ends
  or fails ([#1556](https://github.com/mossipcams/ajax-cli/issues/1556)), so pump death
  surfaces as a child exit and the slot moves to `Exited`. After the sidecar exits, the
  next prompt, attach or model change revives the agent with its stored session.
- The child is revived on demand through the dead-slot path, which resumes the stored
  session id. The revival triggers are: a new attach, a submitted prompt that adds a
  new prompt, and a model or config change on the dead child (the change respawns it
  through `apply_config_option`). Poll-driven queued resume (`resume_queued_after_release`)
  revives only a released slot that has no client (for example after a finished adopted
  shim client is released); it does not revive a dead child still held in the slot after
  an unexpected exit, so withdrawals and edits of queued rows never revive it. The
  interrupted prompt is never resent. Queued rows dispatch in order once the revived
  child is healthy.
- Operator **Restart agent** is the `TaskSession` actor command
  `TaskSessionCommand::Restart`, reachable as the WebSocket client message
  `{"type":"restart"}` (`SessionClientMessage::Restart`). The actor replaces the
  harness child with a forced `Resume` replacement of the stored session id. It does
  not detach the actor, and attached subscribers stay attached. The slot generation
  bumps, so clients receive a snapshot resync. While the outgoing child is released,
  queued prompts are held aside so none is dispatched onto it; they dispatch in FIFO
  order on the replacement. A cancel failure on the outgoing child (for example a
  closed command channel) is logged as an error and does not abort teardown.
- When a holder is attached and a prompt was dispatching, the host replaces the
  child first, then marks the original ledger row **interrupted** without a
  not-retried note. It resubmits the same text and content blocks once under a new
  `<clientMessageId>-restart` id through the normal FIFO, so it runs after prompts
  already queued. With no attached holder, or when stored content blocks cannot be
  decoded, nothing is resubmitted. The host appends `Agent restarted.` as a note, and
  also `Re-sent your last prompt.` when a prompt was resubmitted. The cockpit shows
  progress while the restart runs and reports whether the prompt was resubmitted. This is the only
  resubmission path; every other interruption keeps the never-resent rule above.
- Activity after a successful replacement: the host reports `TurnStarted` when a
  prompt was resubmitted or is active after the restart. Otherwise, if the last
  reported activity was `TurnFailed`, it reports `TurnEnded`, which lets Core return
  the task from Blocked to Done, and resets the host's turn reducer
  (`reset_turn`), so later non-turn events do not report the old failure again.
  Otherwise it reports nothing.
- Task details always shows Restart agent in chat mode; it needs one confirm and sends
  the WebSocket `restart` message. Core no longer offers `restart-agent`.
  **Fresh session** in task details is always available in chat
  mode, needs a second tap, and takes the same path as the built-in `/clear`.
- The per-task host holds the harness client in an `AgentSlot` (`agent_slot.rs`):
  `Absent` (never spawned or released), `Spawning` (staged client not yet confirmed),
  `Live`, and `Exited` (host gone; the dead client stays until replaced).
  `slot_must_replace` replaces any slot that is not `Live` or whose host has exited.
  `AgentLifecycle`, in the same file, records whether a release is under way,
  whether the exit was already handled, and the Stop deadline; its fields are
  private, so they change only through its methods.

## Shutdown and slot retention

- Dropping a task or cross-harness Switch shuts down the live ACP child; the
  TaskSession slot and stored transcript stay unless the task is dropped.
- A task owns its orchestration session only while it exists in the registry and
  is not in the `Removed` lifecycle ([#977](https://github.com/mossipcams/ajax-cli/issues/977)).
  Sessions with no such owner are stale: Web Cockpit initialization deletes
  their persisted stored transcript, and a successful Drop performs the same
  cleanup (live ACP slot plus transcript) before the qualified handle can be
  reused. Ownership is derived from registry task handles only, not browser
  routes, `localStorage`, or ACP slot state. Any registry reload that removes
  owned task handles (a Cockpit refresh or a reload after a write) shuts down the
  live sessions for handles the host no longer owns (for example a task dropped
  from the CLI), so the dropped task's agent stops. Ownership is re-checked at
  cleanup time, and stored data is deleted only for handles still unowned with no
  live session, so a task recreated under the same handle keeps its session.
- Idle LRU eviction sends `Shutdown { close: false }` only to **restore-safe**
  slots: zero subscribers, no in-flight turn, empty host queue, a persisted ACP
  session id, and a harness that advertised `session/resume` or `loadSession` at
  spawn ([#1181](https://github.com/mossipcams/ajax-cli/issues/1181)). Slots
  that cannot be restored stay leased under cap pressure; host-caused restore
  failure is a defect, not an operator recovery path.
- After WebSocket detach, finished disconnected slots stay out of the idle-LRU
  pool for **15 minutes** (`IDLE_RELEASE_GRACE`). During that grace window the
  live ACP child is kept and the poll loop keeps draining it so a backgrounded
  PWA or Safari tab can reconnect without paying a full spawn handshake. Once
  grace expires, a restore-safe slot becomes an ordinary idle-LRU candidate
  (oldest released first) and the idle cap can reclaim it. Reattach clears the
  release marker; in-flight turns, queued prompts, held slots, and non-restore
  harnesses are never evicted regardless of grace.
- A successful `POST /api/tasks` with `orchestration_chat` warms the chat slot in
  the background: it prepares the same attach plan as the session route (model
  `auto`, so the stored session model wins), acquires, then releases at once.
  The first open then attaches to the live child instead of paying the spawn.
  The warmed slot is an ordinary released slot under the grace and idle rules
  above; a failed warm spawn is only logged, and the open retries the spawn as
  before ([#1764](https://github.com/mossipcams/ajax-cli/issues/1764)). An
  optional `prompt` field is submitted as the task's first chat turn (client
  message id = the request id) right after the warm acquire and before release,
  so a handoff brief starts at once; a blank prompt is ignored. A prompt without
  `orchestration_chat` is rejected with 400 `prompt requires orchestration_chat`,
  and a failed submit is only logged.
- When a new task's agent cannot start, the first message is kept as a
  queued prompt with an `error` event saying so, and the task is reported
  as failed. The next successful start sends it once; if the agent started
  in the meantime it is sent at once. In the chat, errors that arrive
  before the session first opens are held back. After the last attempt one
  alert shows the first of them with Retry, which reconnects without
  leaving the chat.
- Idle eviction never evicts a session whose transcript backlog is unsaved or
  that has a transcript durability fault
  ([#1558](https://github.com/mossipcams/ajax-cli/issues/1558)).
- On SIGTERM or Ctrl-C the web server flushes each session's transcript backlog
  and pending activity report, waiting at most 5 s (`runtime/shutdown.rs`,
  `TaskSessionDirectory::flush_all`), then exits the process without touching
  harnesses. Shims and in-flight turns survive for adoption (see
  [Session shim and restart adoption](#session-shim-and-restart-adoption)). It
  does not wait for open WebSockets.
  A second Ctrl-C or SIGTERM during the flush exits immediately.
- WebSocket detach releases the directory holder count but does not cancel an
  in-flight turn or clear the host queue.
- `ajax-web` restart reloads stored transcripts and cursors from the registry database. A
  harness child survives process exit only inside its session shim (see
  [Session shim and restart adoption](#session-shim-and-restart-adoption)).

## Model switching on the live ACP session

- `set_config_option` applies an exact advertised model/config value in-band via
  ACP `session/set_config_option`, then persists the confirmed pipe-form model.
  The ACP process, `sessionId`, and stored transcript stay put; `snapshot.model` updates from the harness-reported applied
  id. In-band apply that is unadvertised or refused is a typed error; the child
  keeps running ([#989](https://github.com/mossipcams/ajax-cli/issues/989),
  [#997](https://github.com/mossipcams/ajax-cli/issues/997)). When the child is
  dead and a stored resume id exists, restore that id and apply the pin in-band.
  `session/new` without resume runs only when no stored id exists or the operator
  explicitly starts fresh. Missing model control on a restored or live session
  surfaces as the typed pin-apply error; it does not authorize `session/new`.
- The UI transcript on disk and in replay is unchanged except for host-emitted
  status/note events and typed model-change errors.
- A live `ready` event on an established socket must not reset browser reducer
  state when `reset` is false; only reconnect-after-drop with `reset: true` or a
  generation-change snapshot may clear and replay.
- Cold attach (no browser `?cursor=`) must send protocol v2 `snapshot.reset:
  true` so a reducer that already painted cached stand-in history is cleared
  before the authoritative replay from disk ([#1031](https://github.com/mossipcams/ajax-cli/issues/1031)).
- A later protocol-v2 `snapshot` on an already-ready WebSocket with `reset: true`
  (for example after host generation change) must dispatch `ready` with
  `reset: true` so the browser replaces cached rows instead of appending duplicates
  ([#1031](https://github.com/mossipcams/ajax-cli/issues/1031)).
- Incremental in-page reconnect with a resume cursor stays `reset: false` and
  applies only the tail after the last-applied cursor.
- Each attach delivers one protocol v2 `snapshot` wire frame to the browser
  reducer (as a synthetic `ready` event for turn state), then cursor-bearing
  `event` envelopes for replay/live traffic.
- After the last replay envelope below `snapshot.cursor`, the browser reapplies
  that snapshot's turn state as a non-resetting synthetic `ready`. Historical
  prompt acknowledgements, agent messages, and tool rows therefore cannot
  override an authoritative idle snapshot and disable model/effort controls
  ([#994](https://github.com/mossipcams/ajax-cli/issues/994)).
- The in-session picker reverts only on model-change failures from the host
  (persistence refused, invalid model, refused/unprovable harness pin, and similar).
  Unrelated `error` events during the next prompt must not restore the previous
  picker value ([#942](https://github.com/mossipcams/ajax-cli/issues/942)). The
  picker binds to `snapshot.model` (applied state), not task metadata
  ([#952](https://github.com/mossipcams/ajax-cli/issues/952)).

## ACP conversation continuity

A stored ACP session id, or a live child for that handle, **is the same
conversation** until Drop, cross-harness Switch, `/clear`, or explicit Start
fresh ([#1179](https://github.com/mossipcams/ajax-cli/issues/1179)).

- **Lease:** WebSocket drop, reconnect, and internet blip reattach a live
  healthy child. The host does not replace, resume, `session/close`, or
  `session/new` because `want_model` differs from the slot pin. Model is desired
  config, applied in-band on the leased child.
- **Restore:** When the child is gone (restore-safe idle eviction after grace,
  `ajax-web` restart, unexpected death), the host restores the stored id with
  `session/resume` / `session/load`, then applies the operator pin in-band on
  that session. A stored id never falls through to silent `session/new` behind
  the transcript ([#1151](https://github.com/mossipcams/ajax-cli/issues/1151)).
  Idle LRU evicts only after a **restore-safe detach** (persisted id, restore
  advertised, detach without `session/close`). If restore is impossible, the host
  keeps the live child ([#1181](https://github.com/mossipcams/ajax-cli/issues/1181)).
  Host-caused restore failure is a defect; there is no automatic retry of
  `TimedOut` / `TransportLost` restore errors.
- **Explicit fresh:** Drop, cross-harness Switch, `/clear`, and Start fresh
  clear the stored resume id and perform one documented `session/new` with the
  appropriate host note.

Model pin spelling is not conversation identity and must not drive slot
replacement while the child is healthy.

## Restart and transcript recovery

- UI transcript survives `ajax-web` restart in the registry database; legacy `web-session/<handle>.jsonl` files are imported once on first use.
- On acquire after restart, the host restores the stored ACP session id with
  `session/resume` when advertised, otherwise `session/load`. If resume fails
  and load is advertised, load is attempted before giving up. Restart and idle
  eviction must not send `session/close` for that stored id
  ([#1061](https://github.com/mossipcams/ajax-cli/issues/1061)).
- A stored session id means restore, never a silent fresh session
  ([#1151](https://github.com/mossipcams/ajax-cli/issues/1151)). When the
  harness advertises neither `session/resume` nor `loadSession`, or both
  restore attempts fail or time out, spawn fails with the typed
  `ACP restore unavailable` error carrying the stored session id; the stored
  id stays persisted so a later attach can retry. `session/resume` and
  `session/load` run on a dedicated restore budget (default 5 minutes,
overridable via `AJAX_ACP_RESTORE_TIMEOUT_MS`) because the remaining ACP bridge (Codex) replays the
whole transcript inside `session/load` before responding.
- A restored session is never dropped to satisfy an operator model pin: the
  pin apply runs in-band on the restored session and a refusal surfaces as the
  typed model-apply error while the restored session keeps running. The
  fresh-spawn pin-recovery retry
  ([#989](https://github.com/mossipcams/ajax-cli/issues/989)) runs only when no
  stored id was being restored.
- Cursor may emit `session/update` replay notifications before the load result;
  the host suppresses transcript-shaped replay during `session/resume` and
  `session/load` until the live session is installed on the slot. Capability
  updates (`config_option_update`, `available_commands_update`,
  `session_info_update`) still flow during handshake. Transcript replay must not
  land in the stored transcript even when notifications arrive after spawn returns
  ([#1031](https://github.com/mossipcams/ajax-cli/issues/1031)).
- If restore is unavailable, the stored transcript still reloads and the attach
  surfaces the typed restore error while keeping the WebSocket open. Ajax Chat
  offers explicit `Retry` and `Start fresh` actions: `Retry` retains the stored
  id and repeats restore; `Start fresh` clears that id, creates a new session,
  and appends the normal `Context cleared.` note. Failed restores never create
  a fresh session or append that note.
- Before attach, **Retry** repeats restore through the `acquire` dead-slot Resume path
  that a prompt uses to revive a child after unexpected exit; there is no separate
  restore primitive. After attach (a restore failure surfaced by lazy revival or
  Restart), **Retry** runs the same actor `Restart` command, and **Start fresh** runs
  the same path as `/clear` (Fresh session). A failed revival surfaces the typed
  restore failure again, so Retry and Start fresh stay available.
- A prompt that was dispatching when the host died is shown as interrupted
  (`Prompt <id> was interrupted by host restart and was not retried.`) and is
  never resent automatically, unless a live session shim adopts it (see
  [Session shim and restart adoption](#session-shim-and-restart-adoption)); queued
  prompts survive and dispatch in order. The
  recovery sequence is `PromptAccepted` for the prompt, then the typed error
  note, in that order. See `docs/architecture/durable-execution.md`.
- Transcript events are appended as database rows; the only in-place
  rewrite is a superseded streamed message version becoming an empty marker
  (see `docs/architecture/durable-execution.md`). Bounded retention (20,000
  events) never renumbers or reuses a sequence number, so absolute replay
  cursors stay valid. Streamed agent/thought text is normalized to full-content
  `message` updates with stable host `itemId` values
  before persistence. Agent/thought stream lanes close when a user prompt is
  recorded, on `turn_end`, or on an event that takes a transcript row of its own
  (tool call, plan, permission/elicitation request, error) so the next reply
  cannot upsert into the previous bubble
  ([#1138](https://github.com/mossipcams/ajax-cli/issues/1138),
  [#1141](https://github.com/mossipcams/ajax-cli/issues/1141)). Off-screen
  telemetry — `usage`, `turn_usage`, `status`, `artifact`, `prompt_accepted`,
  resolved permission/elicitation — arrives between token chunks and leaves the
  lane open, so a streamed reply is not cut into bubbles mid-sentence
  ([#1143](https://github.com/mossipcams/ajax-cli/issues/1143)).
  Sentence-boundary chunks without `messageId` stay on the open lane
  (cumulative prefix or delta).
  The browser `MessageBuffer` rAF-coalesces those updates to
  the latest full text per `itemId` during the turn instead of holding them until
  `turn_end`; boundary events still flush pending lanes first so ordering is
  preserved.
- `GET /api/tasks/<handle>/session/transcript?before=<cursor>&limit=<n>` serves
  one page of older retained transcript for the browser's "Load earlier" walk.
  It is read-only and never touches a live session actor; pages come from the
  persisted retained log. `before` is optional (default: newest) and `limit`
  defaults to 300, clamped to 1..=1000; a non-numeric value is a 400. The
  response is `{ protocolVersion: 2, events, from, floor }` with `events` as
  event envelopes in ascending cursor order. A page start snaps back to the
  nearest preceding user-message boundary so a walked page never opens mid-run.
  An empty page reports `from` as the lowered lower bound, so walking back with
  `before = from` always makes progress, and `from == floor` means no older
  history remains. Unknown task handles are 404. Origin policy: same-origin
  fetches send no `Origin` header and are allowed; a present `Origin` must match
  the `Host` authority or the request is refused with 403.

## Transcript backlog retry and shutdown flush

- A transcript append that fails keeps its events in the in-memory backlog,
  oldest first, ahead of the next batch. The backlog is retried on the actor's
  50 ms poll tick, whether or not an ACP client exists, so a session with no
  client still drains it. A retry is skipped while a prompt terminal is pending,
  because the terminal commit owns that flush; a retry mid-turn (active prompt
  with no terminal yet) runs normally.
- Retries back off: the first retry waits 2 s after the failure, each failed
  retry doubles the wait, and the wait caps at 30 s. A successful persist, from
  a retry or a normal batch or a ledger commit, resets the backoff. Events that
  arrive during an outage join the backlog without resetting the schedule.
- A repeated identical failure does not republish the transcript error
  snapshot, and a successful persist clears the transcript durability fault.
- When the actor loop ends with a non-empty backlog, it flushes once before
  close handling. If a prompt terminal is pending, the flush finalizes through
  the prompt ledger so the backlog and the terminal commit together. Events
  still unpersisted after shutdown are dropped and logged as a
  `transcript backlog dropped at shutdown` warning with the handle and count.

## Session shim and restart adoption

- Chat harnesses (ACP, Claude SDK, Pi RPC and the Cursor sidecar) run behind a
  per-session shim, `ajax-cli session-shim`. The web host starts it as a child
  and the shim calls `setsid`, so the shim leaves the web process group and
  outlives the web process. The shim spawns the harness, holds its stdio,
  appends every outbound line with its byte offset to
  `web-session/<encoded-handle>.shim.log`, and serves one client on
  `web-session/s-<fnv1a(handle)>.sock` under the state directory. The handle is
  the task's worktree path.
- Client lines to the shim are `REPLAY <offset>` (first line only: replay
  outbound lines from that byte offset, then relay inbound lines), `SHUTDOWN`
  (stop the harness and the shim), or an inbound line relayed to the harness.
- Restarts stop only the web process. `dev-web-restart.sh` signals the recorded
  web pid and boots out the launchd job (`scripts/dev-web-restart.sh`
  `stop_pid_file`, `stop_launchd_job`); `ajax web service stop`, `uninstall`
  and `install` boot out the job. The launchd job is installed with
  `AbandonProcessGroup` (`crates/ajax-cli/src/web_service/mod.rs`), so launchd
  does not signal the web's process group. The stop paths above never signal a
  shim, and shims keep running the previous binary until their harness ends.
  The next web host's startup orphan sweep (`orphan_sweep.rs`, `sweep_adopting`)
  is the exception: for each previous-boot run whose shim is live and not
  adoptable, it sends TERM to the shim's process group and KILLs it after a
  grace period. An idle shim (no dispatching prompt with recorded offsets) is
  therefore stopped at startup; the next prompt respawns the harness and resumes
  the stored session. Only a task with an in-flight turn is adopted.
- On acquire, and in headless startup, a task is adoptable when its prompt
  ledger has a **dispatching** prompt with a recorded shim offset and transcript
  cursor, its stored ACP session id matches the harness, and its shim socket
  accepts a connection. Adoption then:
  1. attaches to the shim with `REPLAY <shim offset>`, so the in-flight turn is
     replayed read-only from the shim log, and builds the adopted client; an
     attach failure here leaves the committed transcript untouched;
  2. rolls the transcript back to the dispatch cursor, dropping events after it;
  3. installs the adopted client on the slot with the stored session id, without
     `session/new`, `session/resume` or `session/load`;
  4. releases it when the replayed turn finishes: the client writes `SHUTDOWN`
     and drops its handle without waiting, so the shim exits on its own
     schedule. The next spawn in that worktree waits until the old shim has
     exited (its socket stops accepting connections) before it starts a new
     one. The next prompt, whether already queued or newly submitted to the
     attached session, resumes the stored session through the normal acquire
     path with the stored session id, without starting a new session.
- Adopted clients cannot send prompts, answer permission or elicitation
  requests, or apply model pins; those are refused as adopted-turn-busy until
  release. A harness request during replay (a line with an id and a method)
  ends the adopted turn as interrupted with the typed error
  `reconnected agent requested input (<method>); the adopted turn cannot answer it`.
- If the shim answers but adoption fails, the host sends `SHUTDOWN`, then
  interrupts the prompt as in the restart recovery above.
- Adopted clients do not persist `prompt_capabilities` or `close_advertised`.
  Adoption leaves the slot's prompt capabilities unset, so the default
  descriptor applies until a normal spawn, and adoption never sends
  `session/close`.
- Startup recovery skips adoptable tasks. Every other task is handled as before:
  its dispatching prompt is interrupted and its orphan child is swept. The
  orphan sweep signals the recorded child process group (`kill -TERM -- -<pid>`)
  for a previous-boot run whose shim is live but not adoptable, which ends that
  shim and its harness.

## Reconnect model and ACP capabilities

- Reconnect does not read the browser `ajax.web.session.model` preference for the
  WebSocket URL; task `session_model` metadata and the host attach plan decide
  the model. The preference may still be updated from `ready` so it seeds the
  New Task picker for the next task only.
- New Task lists the full harness catalog from `GET /api/session/models`. After
  connect, model / effort / Fast controls bind only to advertised
  `sessionConfigOptions`; there is no separate task-details model picker
  ([#979](https://github.com/mossipcams/ajax-cli/issues/979)). The connected
  model sheet presents those advertised options in New Task's picker vocabulary:
  advertised models as full-width radio rows, then an **Effort** row and a
  **Fast** Off/On row. Only the model list scrolls, so Effort and Fast stay
  reachable under a long catalog. A model the host reports but does not
  advertise renders as a disabled selected row, because the bridge accepts only
  advertised values. New Task shares `ModelPicker` (`features/task`). Bridge harnesses keep the reasoning picker from
  `catalog.reasoning`. Cursor New Task shows one row per model base (Fast catalog
  variants collapsed), an **Effort** row when the catalog encodes multiple levels
  on that base, and a **Fast** Off/On row (default Off). Selection persists as
  pipe-form `session_model` such as `grok-4.6|effort=high|fast=false` or
  `composer-2.5|fast=false`; Auto stays `auto`. ACP bracket-form live snapshots
  such as `gpt-5.6-sol[fast=false]` decode to the matching catalog base and expose
  effort controls; choosing a level emits pipe-form with `effort=`. Legacy exploded
  catalog ids such as `cursor-grok-4.6-high` still decode in the New Task picker
  and apply on the backend. For Cursor, `GET /api/session/models` reads ids and
  effort/fast axes from the SDK's `Cursor.models.list()` catalog — no ACP handshake. **Switch** is harness-only: it opens with the current
  harness disabled, sends `{ agent }` for a different harness, clears the prior
  pin, and resets backend context so the new harness starts with empty context
  while prior chat turns stay visible. A failed catalog read shows an
  operator-visible error with retry; it must not fall back to Auto plus the live
  session model ([#948](https://github.com/mossipcams/ajax-cli/issues/948)).
- The ACP client keeps v1 `SessionNotification` values typed through mapping.
  Message, thought, tool, plan, mode, configuration, session-info, usage,
  turn_usage, and status-like updates have explicit mappings; unsupported
  capability announcements are ignored by the chat projection.
- v1 `sessionUpdate: "status"` and raw `state_update` both map to head-only
  `status` wire events. The browser stores them in `view.status.acpState`, but
  nothing reads it: status events do not drive the live-head primary label. That
  label comes from `headState` in
  `crates/ajax-web/web/src/features/chat/status/headView.ts`, derived from turn
  busy state, pending decisions/elicitations, and task attention. Human `detail`
  is stored but not shown as a quiet line.
  Typed `CurrentModeUpdate` is ignored like capability announcements.
- Tool calls carry their ACP `content` array to the browser as `text` and `diff`
  entries. Dropping it left the browser able to say only that an unnamed edit
  happened. A `tool_call_update` without `content` revises the other fields and
  keeps the content already received.
- `usage_update` is a first-class `usage` event, not an `artifact`. A zero
  window means the harness does not report context and is dropped, so it never
  renders as 0% used. When the harness reports a non-zero window, the live head
  shows the current fraction (`Context N% full`) next to the task state or
  Reconnecting label, before the head controls. When task attention hides the
  head line, the meter appears once at the bottom of the live head instead.
At 90%+ the indicator uses the warning tone. Pi reports context usage from
`get_session_stats` (2 second cap) after each finished prompt; Claude reports it
from the sidecar's `get_context_usage` (the SDK's `getContextUsage()`: totalTokens /
maxTokens, 2 second cap) after each finished prompt, mirroring Pi; the result
message's usage is not used because it sums every API call in the turn
([#1334](https://github.com/mossipcams/ajax-cli/issues/1334)). Zero values are skipped
so a cancelled turn does not reset the meter.
When Claude's post-turn `get_context_usage` query fails, times out, or returns zero
or missing totals, the host emits `usage_reset` instead of keeping the previous
value, so the gauge shows unknown rather than stale
([#1549](https://github.com/mossipcams/ajax-cli/issues/1549)). A successful model
change appends `usage_reset` for every harness, so the gauge clears until the next
turn reports usage; the previous model's window is never shown
([#1548](https://github.com/mossipcams/ajax-cli/issues/1548)). A refused model change
appends nothing.
- Per-turn token usage from `session/prompt` result.usage maps to a separate
  `turn_usage` wire event. Cursor's sidecar reports camelCase fields (`inputTokens`,
  `outputTokens`, `cacheReadTokens` / `cachedReadTokens`, `cacheWriteTokens` /
  `cachedWriteTokens`, `totalTokens`) over JSONL stdio; snake_case equivalents normalize to the
  same shape. Missing fields are omitted from the wire event, never sent as zero.
  When `totalTokens` is absent but component fields are present, the host may
  emit a summed total. Duplicate usage for the same request, generation, or turn
  id is dropped. Cursor does not emit standard `usage_update` events, so context
  pressure stays unknown unless another harness reports it — per-turn tokens must
  not populate the context meter. When the host emits `turn_usage`, the browser
  records it on the session snapshot but the live head does not render it: the
  turn-as-chapter pass removed that line so the head keeps a single context
  indicator at phone width. Any surface that does render these counts lists only
  the counts present on the wire; missing input, output, cache, or total fields
  are omitted rather than shown as zero, which `formatTurnUsage` enforces.
  Context pressure and per-turn tokens stay separate indicators.
- `messageId` is optional in ACP v1. It is carried when present and refines both
  host-side coalescing and browser-side grouping; with it absent, role adjacency
  decides message boundaries as before.
- Ajax advertises neither `fs/*` nor `terminal/*` client capabilities. Agents
  must not depend on those requests until Ajax adds worktree-scoped handlers;
  the ACP protocol's unsupported-method response remains the boundary. This is
  also why `ToolCallContent::Terminal` has no mapping: no agent can create a
  terminal to embed, and execute output arrives as text.

## Native Claude SDK and Pi RPC events

- Session clients yield one `AgentEvent` vocabulary: `Acp(AcpClientEvent)` for
  ACP-over-stdio harnesses (Cursor, Codex) and `Native(NativeEvent)` for the
  Claude Agent SDK sidecar and Pi RPC children.
- `NativeEvent` carries no `agent_client_protocol` types: it covers text and
  thought chunks, tool call open/update (with `raw_input`), plan entries, usage,
  and the run-lifecycle events turn finished (request id plus stop reason or
  rejection text), error and exited. The Claude Agent SDK and Pi RPC code emits
  only `Native(..)`.
- The web slice maps both to its own wire events: `acp_map` for ACP updates and
  `native_map::map_native_event` for native events; the wire output is identical.
- Native events carry no session id.
- Claude failed results display the provider's nonblank `result` text, including
  the session-limit reset time, in one error event after any usage update
  ([#1287](https://github.com/mossipcams/ajax-cli/issues/1287)). An error can have
  subtype `success`; `is_error` determines whether it failed. Missing or blank
  result text falls back to the subtype. The synthetic assistant error is not
  displayed separately, and result completion and cancellation behavior stay
  unchanged.
- Claude and Pi describe their model and effort / thinking options with the
  harness-neutral `NeutralConfigOption`; `SessionClient` hands the slice neutral
  options and takes the wire `SessionConfigValue`, ACP harnesses convert at
  their own edge, and the Claude and Pi model catalog is built from the neutral
  options.
- Native harnesses advertise slash commands at handshake (Claude
  `supportedCommands`, Pi `get_commands`). The client yields that list exactly
  once through `AcpEventSource::take_available_commands`; the drain stores it as
  `availableCommands` with replace semantics, and an ACP
  `available_commands_update` in the same drain replaces it. The list is session
  capability state: it is never delivered as a turn-stream event, so it cannot
  reorder a turn's first event, and a repeated drain produces no
  second snapshot.
- Cursor, Pi and Claude receive images natively: each advertises `promptCapabilities.image`, `SessionClient` splits the slice's content blocks into text and images (resource-link URIs are folded into the text), Pi sends `prompt.images` entries as `{type: "image", data, mimeType}`, and the Claude sidecar turns `images` into base64 image content blocks for the Agent SDK.
- Native tool calls show diffs like ACP ones: `native_map` derives `diff` content from the call's input (`file_path`/`path` with `old_string`/`oldText` and `new_string`/`newText`, `edits` arrays, or a `Write` `content`), and `RpcSession` remembers each call's input by id and re-attaches it to the later result update so the plain-text result does not replace the diff in the browser's per-call content merge. Cursor's edit tool carries only `path` in its args, so its unified diff (`result.value.diffString`) is shown as the update text instead.
- The guard test `native_harness_code_never_names_the_acp_protocol` keeps
  `agent_client_protocol` and `AcpClientEvent` out of the Claude, Pi and shared
  RPC files.
- The opt-in `live_harness_tests::live_harness_parity` test (`#[ignore]`) runs
  the session contract against the real installed Claude SDK, Pi, Cursor SDK
  and Codex (`AJAX_LIVE_HARNESS=claude,pi,cursor,codex cargo test -p ajax-web
  --lib live_harness_parity -- --ignored --nocapture`), because under
  `cfg(test)` the native transports are otherwise only exercised against fake
  fixtures. Parity audits must run it.
- The remaining limit: the slice still builds prompt payloads as ACP content
  blocks before `SessionClient`.
- The adapter layer must not name slice wire types; the guard test
  `web_session_acp_adapter_does_not_import_slice_wire_types` enforces this.
- The Claude sidecar runs the Agent SDK with `systemPrompt: { type: "preset",
  preset: "claude_code" }`; an omitted `systemPrompt` is an empty prompt in the
  SDK, so the preset must be set explicitly
  ([#1333](https://github.com/mossipcams/ajax-cli/issues/1333)).
- Pi run errors: an assistant message ending with stopReason `"error"` is held by
  `RpcSession` and surfaced as one error before the run finishes, unless Pi retries
  it (`auto_retry_start`, or an overflow compaction). `auto_retry_end` with
  `success: false`, a failed non-manual `compaction_end`, and
  `extension_error` each surface one operator-visible error
  ([#1335](https://github.com/mossipcams/ajax-cli/issues/1335)).
- Harness rate or usage limits are not errors. Claude emits one when a result has
  `is_error` with `api_error_status` 429 or an SDK usage-limit prefix; Pi, Cursor
  and Codex use a shared limit-text check, and Cursor also checks the SDK
  `errorName` and `errorCode`. A limit sets the task's live status to
  `RateLimited` (it survives turn end and clears on the next prompt), appends one
  host note `<Harness> usage limit: <message>`, pushes no `error` event, ends the
  turn as failed so the prompt is interrupted rather than completed, and logs
  `harness rate limited`. The log is deliberately not a health-check signature,
  since limits come from outside Ajax. Overload (529) and billing errors are not
  limits and still surface as errors ([#1584](https://github.com/mossipcams/ajax-cli/issues/1584)).
- A native harness exit reports "Agent process exited"; ACP exits keep "ACP
  process exited"; both are deduped by the pump and explained in the browser as a
  stopped agent. A new attach, including a WebSocket reconnect, revives the dead child
  through the same dead-slot Resume path, as does the next submitted prompt or model
  change (see [ACP child health and replacement](#acp-child-health-and-replacement)).
  ([#1336](https://github.com/mossipcams/ajax-cli/issues/1336)).
- The Claude Agent SDK exposes its task tools (`TaskCreate`, `TaskGet`,
  `TaskList`, `TaskUpdate`) only when `CLAUDE_CODE_ENABLE_TODO_TOOLS=1`, which
  the sidecar sets; task ids appear only in the TaskCreate result
  (`tool_use_result.task.id`), so the sidecar tracks main-loop tasks and writes
  an `ajax_plan` line with the full ordered list (`content`, `status`;
  `deleted` removes) whenever it changes, which maps to the plan panel
  ([#1357](https://github.com/mossipcams/ajax-cli/issues/1357)). The TodoWrite
  mapping stays for SDKs that still offer it
  ([#1338](https://github.com/mossipcams/ajax-cli/issues/1338)).
- Native tool titles name their target: Claude re-sends each tool call from the
  assistant message with the complete input and a title like `Bash: ls -la` /
  `Read: <file_path>` (the row opened at `content_block_start` has the bare
  name; the browser keeps the old title only when an incoming one is empty),
  and Pi titles are `<tool>: <command|pattern|path>` with Pi kinds mapping read =>
  read, edit/write => edit, grep/find/ls => search, bash => execute, else other
  ([#1339](https://github.com/mossipcams/ajax-cli/issues/1339)).
- Claude Task sub-agent tool calls and results are shown as flat tool rows beside
  the parent Task row (tool ids are unique, so no parent link is needed), while
  sub-agent text and thinking stay hidden and sub-agent `result` messages never
  finish the run ([#1342](https://github.com/mossipcams/ajax-cli/issues/1342)).
- Claude local slash-command output (e.g. `/context`) arrives as one `assistant`
  message with model `<synthetic>` and no stream deltas; its text blocks map to
  agent text, except messages carrying a top-level `error` (e.g. rate limits),
  whose text the result already surfaces
  ([#1359](https://github.com/mossipcams/ajax-cli/issues/1359)).
- Pi RPC `prompt` only runs extension commands, prompt templates and skills,
  so the Pi client routes the built-ins `/compact [instructions]` to the
  `compact` command (`customInstructions`) and `/name <name>` to
  `set_session_name`; `RpcSession::begin_command` tracks such a command like a
  prompt and its success response (a `command` other than `prompt`) ends the
  turn. A failed manual compaction surfaces once, from the command response;
  a successful one shows `Context compacted: <before> → <after> tokens.`
  ([#1360](https://github.com/mossipcams/ajax-cli/issues/1360)).

## Permission persistence

- Unrecognized ACP `sessionUpdate` kinds (except dropped capability announcements) are
  stored as `artifact` events in the host transcript.
- ACP `session/request_permission` is auto-approved on the host for trusted Ajax
  Chat sessions: the adapter selects an advertised allow option (`AllowAlways`
  when present, otherwise `AllowOnce`) or the standard cancelled outcome when no
  allow option exists. Cancellation via `session/cancel` still resolves any
  still-pending permission with the cancelled outcome before sending cancel; in
  the normal path there should be none because the host answers immediately.
- Operator answers to permission requests that remain pending (tests and legacy
  wire) are recorded as `permission_resolved` in the host transcript. Live Chat
  does not emit `permission_request` for auto-answered asks.
- When the operator answers but the ACP request is already gone (for example
  after host auto-approve), the host still records `permission_resolved` so
  reconnect replay cannot resurrect the prompt
  ([#1018](https://github.com/mossipcams/ajax-cli/issues/1018)).
- Live Chat clears the head permission panel immediately on Approve/Reject;
  it does not wait for a matching `permission_resolved` replay event
  ([#1018](https://github.com/mossipcams/ajax-cli/issues/1018)).
- Reconnect or full page reload replay must not resurrect a permission prompt
  whose `requestId` already has a matching `permission_resolved` entry.

## Form elicitation (slice 4)

- Ajax `initialize` advertises `clientCapabilities.elicitation.form: {}` only.
  URL elicitation is not advertised and requests in URL mode receive JSON-RPC
  invalid params (`-32602`) on the host.
- ACP `elicitation/create` in form mode is held on the host until the browser
  operator answers. Accept sends schema-shaped `content`; Decline and Cancel
  send the standard non-accept outcomes and do not include content.
- Pi RPC extension dialogs (`extension_ui_request` with method `select`, `confirm`, `input` or `editor`) are published as elicitation requests (form schema with a boolean `confirmed` or string `value` property) and answered with `extension_ui_response`; accept sends the chosen `confirmed`/`value`, decline or cancel sends `cancelled`. `notify` is shown in chat (an `error` notifyType as an error, anything else as agent text) ([#1361](https://github.com/mossipcams/ajax-cli/issues/1361)); the other fire-and-forget methods (`setStatus`, `setWidget`, ...) are ignored ([#1306](https://github.com/mossipcams/ajax-cli/issues/1306)).
- Claude MCP form elicitations (SDK `onElicitation`) are forwarded by the sidecar as `elicitation_request` records, published as elicitation requests, and answered with an `elicitation_response` command carrying `accept` (with the form content), `decline` or `cancel`. URL-mode requests and schemas with secret-looking property names (password, secret, token, apiKey, authCode, otp) are declined without asking, and anything still pending when the turn is aborted or the sidecar shuts down resolves as `cancel`.
- Claude `AskUserQuestion` is answered through a sidecar `PreToolUse` hook,
  because under `bypassPermissions` the SDK never consults `canUseTool`; the
  hook forwards the questions as an `elicitation_request` (per question
  `question_N`: single-select `oneOf` of option labels, or a free-text field
  for multi-select, plus an optional `question_N_other` text field) on the same
  pending-elicitation path, injects the answers as `updatedInput.answers` on
  accept, and denies the tool on decline or cancel
  ([#1358](https://github.com/mossipcams/ajax-cli/issues/1358)).
- Form schemas must not collect secrets, passwords, or tokens. The host rejects
  secret-like field names before surfacing a prompt to the browser.
- Live Chat treats elicitation as an agent request in the session head (not task
  registry truth). The head shows a schema-driven form with Accept, Decline, and
  Cancel; elicitation takes precedence over permission when both are pending.
- Operator answers are recorded as `elicitation_resolved` in the host transcript.
  Live Chat clears the head form immediately on answer; it does not wait for a
  matching `elicitation_resolved` replay event.
- Reconnect or full page reload replay includes `pendingElicitation` on the
  session snapshot when an unanswered form elicitation remains open, using the
  same pending-permission snapshot pattern.
- `session/cancel` resolves any still-pending elicitation with the cancelled
  outcome before sending cancel, mirroring permission cleanup.

## Session close (slice 6)

- During ACP `initialize`, the host reads `agentCapabilities.sessionCapabilities.close`
  and stores whether `session/close` is advertised on the live stdio client.
- `session/close` is terminal. The host sends it only when the Ajax session is
  ending for good: task Drop (`drop_session` / `cleanup_session`) and
  cross-harness Switch (`reset_harness_context`). Slot replacement that will
  resume/load the stored id (child death, idle eviction, process restart), and
  accidental `Drop` of the stdio client detach stdio without `session/close`.
  Pin mismatch on a live healthy child does not close or replace the session.
  A terminal Drop also clears the stored resume id, so the next attach starts
  the documented fresh context instead of failing to restore the closed
  session ([#1151](https://github.com/mossipcams/ajax-cli/issues/1151)).
- When close is advertised on a terminal teardown, the host sends ACP
  `session/close` for the current session id and waits for the response (bounded
  timeout) before killing stdio. When close is not advertised, teardown still
  cancels then kills.
- ACP `session/close` ends only the agent-side session on the child. It does not
  Drop the Ajax task, delete the stored transcript, or touch Ajax Terminal/tmux.
- Close failure or timeout still tears down the child; the host appends a typed
  `error` session event rather than hanging the slot.

## In-flight activity freshness

- The host-reported unresolved prompt remains the only authority for whether a
  turn is in flight; browser timers do not alter task or session lifecycle.
- While a turn is in flight, the live head measures time since the most recent
  ACP event. After one minute without an event it says `No recent activity` and
  shows the elapsed minutes while preserving Stop. A later event resets the
  indicator, and turn completion removes it.
- This is a freshness warning, not a claim that the agent is stalled: stable
  ACP v1 has no portable stalled-state signal. The head must not invent
  thinking content from that timer.
- The turn's activity row narrates the operation, in the transcript, where the
  conversation is. The head does not repeat it: printing the running tool and
  active plan step a screen away from the same words gave the operator two live
  regions with a void between them. The head shows `Thinking…` only until the
  turn's first thought, plan or tool arrives — before that the transcript has
  nothing to show — and otherwise carries state, Stop, freshness and context
  usage alone. Tapping Stop immediately shows a disabled `Stopping…` label.
  When a message is staged, Stop withdraws it, cancels with `keepQueue: false`,
  and puts its text and attachments back in the input box unsent, above any
  text already there. With nothing staged, Stop sends one `session/cancel`
  with `keepQueue: true`; repeated taps are ignored. The pending state
  clears when the turn is no longer working or the session disconnects. The
  composer stop-and-send path surfaces the same `Stopping…` state on the
  queued row and live-head Stop control; Stop & send is unchanged.

## ACP run-state as task evidence

A provisioned chat task has no agent pane, so the supervisor's pane classifier
has nothing true to say about it: without this the dashboard, task page, TUI and
`ajax status` read a pane-derived `Waiting` through an entire ACP turn, while
only the chat live head knew a turn was in flight.

- The ACP host is the observer of its own child, so it reports run state on the
  same contract the supervisor uses: a `LiveObservation` applied to the task.
  Status derivation (`ui_state::derive_task_status`) is unchanged — this supplies
  evidence, it does not add a second status vocabulary, and the browser remains a
  projection.
- Transitions are derived from the same session events the host appends to the
  stored transcript, but not by a hand-written table. Each event is translated
  to a neutral fact (`web_session::acp_execution_map`), folded into one
  per-session `ajax_core::acp_execution_state::AcpExecutionState` (root turn,
  open tool calls by `toolCallId`, pending permission/input requests, optional
  children), sampled as `ProviderLifecycle` observations, and reduced by
  `agent_status::reduce_agent_status`. The reducer's projection is what the
  host reports: `prompt_accepted` reports `AgentRunning`; a running `execute`
  tool reports `CommandRunning`, or `TestsRunning` when its title is a test
  command; any other active tool stays `AgentRunning`; `permission_request`
  reports `WaitingForApproval` and `elicitation_request` reports
  `WaitingForInput`; an answered ask resumes the derived active state;
  `turn_end` reports `Done`, `Blocked` when the turn errored, and `Done` (never
  `Blocked`) when it was cancelled. ACP `state_update` is supporting evidence
  only: `running` can start work on a session with no turn recorded but never
  reopens a finished turn, `requires_action` without a pending request projects
  `Unknown`, and `idle` never marks a turn done. Message and thought chunks only
  move the activity timestamp. A reducer result of `Unknown` is not reported, so
  it never overwrites prior live evidence. Child runs come from explicit
  lineage events, which the web session stream carries none of today. Background
  work is one level, not a set of jobs: whether any topmost shell (`sh`, `bash`,
  `zsh`, `dash`, `fish`, with no shell ancestor) under the session's recorded child
  pid is alive. The level is read continuously while the root turn is finished, not
  only after an observed turn end. Claude SDK-initiated turns (turns with no user
  prompt) never reach the reporter as a turn end, so a turn end alone would miss
  background work they start. The reporter still reads the level at each observed
  turn end (`turn_end`, the terminal event), before it reduces the event, so a
  user-prompt turn end reports `Background work running` at once and never `Done`
  first. A `Failed` turn reads the level like a finished turn: while background
  work is alive it reports `Background work running`, and it reports `Agent
  stopped` once the level clears (or at once when no background work is alive).
  An idle, never-run or running root never carries it. No process tree (no client, or no
  child pid) reads as clear, with or without the Docker sandbox. An unavailable
  process-table read is no evidence: it
  never clears a held level and never sets an unheld one. While held, the level is one
  synthetic completion-holding child run (`background`) and reads as `AgentRunning`
  with summary `Background work running` instead of `Done` or `WaitingForInput`.
  The actor ticks while the turn is finished: every 5 s while not held, so a shell
  started after the turn ended is seen, and every 2 s while held. A held level clears
  after 5 s with no shell seen, after 30 s with no successful scan, at once when the
  client is lost, or when the turn is no longer finished. Without the Docker sandbox,
  every session shares one cached process table, read in-process from the kernel (see
  `os_process.rs`): turn-end
  reads accept a table up to 250 ms old, held ticks up to 1 s, and idle ticks up to 5 s,
  so a turn end and a tick close together cost one table read, and idle polling across
  all sessions costs about one table read per 5 s host-wide. With the Docker sandbox
  on (the default), agent processes run in containers the host table cannot see, so each
  read lists the task's containers (`docker ps` filtered by server and task key) and runs
  `docker top` on each one. These reads are neither cached nor shared: every session with
  a finished turn pays one `docker ps` plus one `docker top` per container on each tick.
  Every probe docker call is killed after 2 s (`SANDBOX_PROBE_TIMEOUT` in
  `adapters/program.rs`) and reads as unavailable, so a stalled daemon delays the session
  actor by about 2 s per read instead of freezing it. The scan covers every container
  labelled with the task key, not only the session's own.
  A restored session with background shells is not scanned until a turn finishes.
  Known ceiling: a harness that keeps an idle persistent shell reads as background
  work; only Claude sessions have been verified. A harness without lineage events
  and without background shells still degrades to coarse `AgentRunning`. The host
  applies each transition as task evidence at transcript-append time — not from the
  browser WebSocket flush — so dashboard, TUI, and `ajax status` stay aligned when
  the operator leaves chat mid-turn and the chat head cannot disagree with task truth.
- Only tasks with `skip_interactive_agent()` accept this evidence. An interactive
  tmux task is the supervisor's to observe, and two producers writing one field
  is how a status starts oscillating.
- An actor that ends while its last report was running reports `TurnFailed`
  (`Agent stopped`), so the card does not stay `Agent working`. A drop or remove
  (`Shutdown { close: true }`) reports nothing: the task is being removed.
- Startup settle: a chat whose persisted status reads running and that has no run
  owned by this boot is reported `TurnFailed` once the execution owner is claimed. A
  chat that gains a live actor or a run from this boot before that report is skipped.
- First-attach settle: a fresh actor whose persisted status reads running reports
  `TurnFailed`, unless a deferred report for that chat is still queued in the
  control-lane backlog; the queued report then decides the status.
- Reporting is best-effort and off the turn's critical path: a lost race with
  another writer defers the transition and retries on the session poll tick and
  on outbound collect without blocking the session loop or waiting for another
  transcript append; failures never interrupt the turn it described.
- A runtime refresh must not overwrite this evidence with a shell reading; the
  provisioned task keeps its ACP-reported state.

## Transcript composition

The transcript is a conversation, not the ACP event stream. It contains only
user messages, assistant responses, one activity disclosure per run of adjacent
work,
permission asks the operator still owes an answer to, agent form elicitation
asks still open, errors, and hairline
dividers for cancellations, reconnects, harness switches and context resets.

- A turn chapter is the user message and everything that followed it, **in the
  order it arrived**: an agent that speaks, works, then speaks again reads that
  way. Adjacent work items collapse into one disclosure; prose between them ends
  the run and opens the next. Items are keyed by host `itemId` / `toolCallId`, so
  replay after a reconnect updates existing rows instead of appending duplicates.
- Assistant responses are revealed by completed paragraph, never token by token,
  and never split inside a fenced block. The whole response renders once the turn
  ends. While the live assistant row waits on that gate, a pending indicator at
  the tail shows that writing is in progress without exposing withheld text. The
  paragraph gate applies only to the row still being written: once a
  tool call, an ask or a later message follows a message, that message is
  finished and renders whole, so a one-paragraph "Let me look at the handler."
  is not withheld for the rest of the turn.
- A plan belongs to the turn that produced it; a later turn opens its own plan
  row rather than rewriting the first one.
- A turn that ends settles the tool calls it left open (`cancelled`, or `failed`
  when the turn errored). ACP need not send a terminal update for a call the
  operator stopped, and an unsettled call otherwise reads as in flight for the
  rest of the session.
- A turn reports its failure once: the generic "stopped without a response" note
  is for a turn that produced neither an answer nor a host error, never a second
  line under one the host already explained.
- Permission and elicitation titles are stripped of markdown delimiters at the
  projection boundary, so every reader — approval control and transcript marker
  alike — shows the command as it will run.
- The activity disclosure carries thoughts, plans, tool calls, command output and
  diffs. Tool call rows follow the disclosure: collapsed settled and live turns
  show the summary only (#1180); expanded turns show the full work log. Bodies
  collapse by default only for calls first shown already completed; a body that
  auto-opened while running stays open after completion. Open by default when a
  call is running or failed with content. The row target is the first explicit location
  when present; otherwise the host derives one from `rawInput` path, then
  query/pattern/glob, then tool name, then command, then a diff path in tool
  content; the label strips generic tool titles (`Read File`, `Edit File`,
  `MCP: tool`, …) until a real target arrives. Thoughts, plans and permission
  markers stay behind the disclosure until expanded. Collapsed, the summary row
  shows a counted line while the turn runs once at least one tool row is present
  (`Read 6 files · edited 2 files · searched 3 queries · ran 4 commands · used
  2 tools · 38s`); if the agent is only thinking or planning, the summary shows
  the current operation instead so the turn is not silent. Once the turn
  settles, the summary is always the counted line.
- Each activity disclosure is independent: toggling one never changes another,
  and there is no conversation-wide disclosure preference. It expands itself
  for failed, blocked and approval-required activity; a manual open or close on
  that turn wins from then on.
- Reasoning is a row on the activity grid inside that disclosure, never an italic
  message in the conversation.
- The transcript opens positioned at its latest content (the `scrollTop = 0`
  live edge), follows new content only while the operator is already at the
  bottom, offers `Jump to latest` whenever
  the operator is away from the live edge — not only when new content has arrived
  since — and never animates a scroll.
- First paint of a long in-memory transcript renders only a recent window
  (`DEFAULT_HISTORY_WINDOW` = 150 conversation rows). Older rows remain in the
  session reducer; the browser does not become a second transcript authority.
  Wire replay and stored-transcript attach still deliver the full transcript into reducer
  state; the window only limits what Conversation paints.
- The window start snaps forward to a user-turn boundary within the length cap
  when one exists; otherwise the cap cut applies so a huge agent-only tail never
  paints the full transcript. After first paint the window grows by exactly
  the rows that arrive (live tail append or revealing already-held rows above)
  so on-screen rows do not fold behind `Load earlier`.
- Scrolling near the top auto-reveals earlier already-held rows (overflow gate,
  200px preload band, 500ms cooldown, arm/disarm). Optional `Load earlier`
  appears while older history remains — held locally or on the server
  (`serverHistory.from > floor`). `Load earlier` reveals locally held items
  first; when none are hidden and server history remains it fetches one page
  (single in-flight request, aborted on session change), prepends it by
  projecting the page independently, and reveals at most one batch of the
  prepended rows. A page is discarded if its bounds changed while in flight or
  it makes no progress, and a failed fetch shows a retry label until the next
  attempt; a reset ready clears the history bounds. Prepend growth and other
  layout shifts are settled by the anchor-based scroller:
  `scrolling/readingAnchor.ts` picks the first block that
  starts on screen (or the block that fills the screen) and its row's
  `data-row-id` (a message's item id, or `work:<first item id>` for a work
  group), and the framework-free `scrolling/chatScroll.ts` controller — bound
  to React only by `ChatScroller.tsx` — runs one `settle()` for
  `MutationObserver`, `ResizeObserver` on the thread and its inner column,
  keyboard changes and React commits. If the reader is at the latest (16px
  slop), `settle()` sets `scrollTop = 0`; otherwise it measures how far the
  anchor block moved on screen, subtracts the reader's own scrolling, and
  scrolls by the remainder, so the text being read stays at the same place on
  screen. There is no polling, no `scrollHeight` delta and no ignore flag.
  This holds for content growing or collapsing above or below, late images,
  width changes, head resize
  ([#1636](https://github.com/mossipcams/ajax-cli/issues/1636)), new output
  ([#1716](https://github.com/mossipcams/ajax-cli/issues/1716)) and revealed
  earlier history, with one fill per window generation when the content does
  not overflow. Leaving a session saves the anchor's row id and its offset
  from the thread top in memory per session; returning puts that row back at
  that offset even if output arrived meanwhile
  ([#1629](https://github.com/mossipcams/ajax-cli/issues/1629),
  [#1708](https://github.com/mossipcams/ajax-cli/issues/1708)). If that row
  is not rendered yet the chat opens at the latest and moves when the row
  appears, unless the reader scrolls first. Known limit: opening a block
  while at the latest still pushes it up, because the latest stays pinned.
- Conversation text and tool labels are proportional; monospace is reserved for
  code, commands, paths and output.

## Duplicate process and prompt prevention

- Only one Ajax web host may run chat agents against a registry database. A
  host that holds no lease, or has lost it, refuses to start or respawn an
  agent, admit a prompt or dispatch a queued prompt; queued prompts stay
  queued. Attach and read paths are not gated.
- At most one ACP stdio process may hold a given task session slot; acquire must
  not spawn a second child for the same handle while one is live.
- A second composer submit while a turn is in flight is queued (not a second
  in-flight `session/prompt`). Reconnect and double-Enter must not start a
  parallel prompt against the same slot.

## Terminal and Diff Review view paths

- **Ajax terminal** in Ajax chat task details navigates to `#/t/<handle>` and
  stores a per-task terminal preference in browser localStorage; it is not a
  session overlay or sheet escape hatch.
- While that preference is set, dashboard opens, later visits, and
  `#/session/<handle>` for that handle land on the terminal page until **Ajax
  chat** in terminal task details (header Details sheet pinned primary tools row
  or footer Task details disclosure) clears the preference.
- On `#/t/<handle>`, the header Details sheet pins Ajax chat outside
  `.session-details-body` so it appears in the first viewport; the sheet uses
  contained overflow with the body as the bounded scroller (iOS-safe). While
  `html.terminal-expanded`, the header Details control remains reachable without
  permanently reserving terminal band space.
- Navigating to `#/t/<handle>` is terminal-first host attachment, not ACP chat
  continuation.
- Diff Review back navigation returns to `#/t/<handle>` when the task prefers
  terminal view, otherwise to `#/session/<handle>` for session-capable chat
  tasks.
- Session horizontal gestures must not steal Diff Review panes and vice versa.

## Delegate child runs

A task's chat agent can delegate bounded work to a **child run**. Ajax picks the
model, runs the child, and handles queueing, retries and fallback; the parent
agent decides what to delegate and whether to accept it.

- **Record.** `delegate_runs` (registry DB) holds one row per child: `run_id`, parent
  `task_handle`, `session_handle`, harness, model, scope, routing JSON (client keys
  are opaque; the `ajax` key belongs to the server), `access` (`write` or
  `read-only`), `budget_seconds` (typed per-run budget column), nullable
  `group_id` (the group the parent submitted the run into), isolation
  (`shared|worktree`; default `shared`), `base_commit` and `worktree_path`
  (the child worktree's base commit and path, nullable until a run starts in
  isolation), `apply_state` (`pending|applied|conflict|superseded|discarded`,
  nullable until apply runs), state `queued|running|completed|failed|cancelled`,
  `deadline_unix_ms` (written when the run starts, derived from the
  `budget_seconds` column), and artifacts (`prompt`, then `message` or `error`,
  plus `apply` once the parent applied the child). Only `queued`/`running`
  rows change state; a rerouted run goes from `running` back to `queued`.
- **A child is a chat session.** Its session handle is `<task handle>~<run_id>`. The
  `ajax-web` `delegate_runs` slice acquires it through `TaskSessionDirectory` in the
  child's worktree (the parent's for a shared run), submits the prompt, waits for the turn
  to go idle (the same wait as headless dispatch), stores the last turn's assistant text,
  and releases it. The prompt ledger decides the outcome: a child whose last prompt is
  `Interrupted` (a harness error, a usage limit, an agent exit or a web restart ended
  the turn) is `failed`, and its artifacts keep both `error` and the partial
  `message`. An error the harness recovered from within the turn leaves the prompt
  `Completed` and does not fail the run. So a child has the transcript, permissions,
  sandbox and recovery of
  any chat. Activity reports for child handles are no-ops, because no registry task has
  that handle. Cleanup and startup pruning count a child handle as owned when its parent is.
- **Scheduling.** `delegate_runs::plan_starts` decides which `queued` rows start. At most
  five children run at once per parent task. At most three of them run on a
  `local/` model, because parallel local sessions share one context pool and
  more would overflow it; further local children stay queued while remote children may still
  start. A shared `write` child is the single shared
  writer, one at a time; a `worktree` write child does not take the shared write lane and
  runs concurrently with other children unless their scopes overlap (one scope path is a
  prefix of, or equal to, the other; an empty scope overlaps everything), so two worktree
  writers of the same parent serialize only when their scopes overlap. `read-only` children
  run concurrently. Queued rows start FIFO (created time, then run id), and a candidate that
  breaks a rule is skipped so later candidates can start, letting readers pass a blocked
  writer. A child spawned without a harness and model runs the automatic route, which starts at
  `PI_DEFAULT_MODEL` (`local/current`). Pi named without a model also uses `PI_DEFAULT_MODEL`.
- **Routing.** `delegate_runs/routes.rs` holds the model list and the automatic order:
  local, then `deepseek`, then `cursor`. Use `deepseek` when the local server is down
  or failing. Use `cursor` only when both are unavailable. `codex` and `haiku` are
  by name only. A run is automatic only when the caller names neither harness nor
  model; a named route is never replaced. Health checks, retries, and moves apply
  to automatic runs and runs with a kind. A spawn that names its route and gives
  no kind behaves as it did before. `drive` checks the local server's `/health`
  before starting and every minute while running. `/health` needs no free slot,
  so a busy server queues work and only a dead one moves it. A provider error is
  retried once, then moves to the next route with the partial edits. Quota,
  sign-in, rate-limit and launch failures move to the next route and put the
  failed one on a 15 minute cooldown kept in memory. Losing the local server
  mid-run moves to the next route with the partial edits. A shared writer that
  already changed files does not move on a quota failure. A move closes the child
  session, puts the same row back in the queue with the new harness and model,
  and prefixes the next prompt with `Ajax attempt <n>:`, so the run id, group and
  chat stay the same. Managed runs that start on the local model have any smaller
  `--budget` raised to 45 minutes. Exceeding the budget is final.
- **Work orders.** `--kind` selects default access, isolation, budget, prompt rules
  and checks (`work_order.rs`, `report.rs`). The composed prompt is sent to the child;
  `artifacts.prompt` keeps the original text. When the run ends, Ajax stores the
  parsed report, the changed files and any `problems` in the artifacts. A
  verification line may be `known_fail: <reason>` for a check that already failed
  before the change, needs a missing tool, or was meant to fail. The parent must
  check that claim. A complete report with one also needs a pass. A child may
  switch to a branch the task names. A child must never switch to `main`,
  `master`, or `ajax/*`. Ajax still lists the switch in `problems`. A spawn
  without `--kind` sends its prompt unchanged and gets no checks. Routing state
  is stored under `ajax` in `routing_json`, which clients cannot set.
- **Untracked files.** A run with a kind starts from the parent's tracked edits plus its untracked,
  non-ignored files. Likely secrets (`.env`, keys, credential files) and files over 5 MB are left
  out and listed as `not_seeded`.
- **Retry and discard.** `retry` starts one new run linked by `parent_run_id`,
  seeded with the rejected result, and starts over in the same order. A named
  model stays named. One retry is allowed. The old run becomes `superseded`. A
  retry cannot be retried. `discard` drops a worktree result, or reverses a shared
  writer's edits when nothing else changed those lines since. It also refuses
  when files outside the run's scope changed while a shared run was active.
- **Worktree isolation.** A `worktree` run starts isolated: before acquiring the child
  session, `drive` reads the parent worktree's base commit; a run with a kind also includes the
  untracked files described under "Untracked files". It creates `<parent worktree dir>__delegate-<run_id>`
  beside it on branch `ajax/delegate-<run_id>`, stores `base_commit` and `worktree_path` on the row,
  and acquires the child session in that directory. Any failure fails the run with the error and no
  session is acquired. The parent's tree is untouched until the parent applies the child's patch.
  When the run ends, completed, failed or cancelled, `finish` closes the session. For a shared run
  with a recorded base, it saves the result before the next queued child starts. For a worktree run
  it starts the next queued child, commits the child's tree on top of `base_commit` and stores it at
  `refs/ajax/delegate/<run_id>`, sends the group follow-up, and then removes the worktree, its
  `ajax/delegate-<run_id>` branch and its Docker volumes in a background task that holds the parent's
  apply lock. The
  parent can inspect a result with `git diff <base_commit>
  refs/ajax/delegate/<run_id>`. Gitignored files are not saved. If saving
  fails, the worktree is kept and the failure logged. An existing ref is never
  overwritten, so a half-deleted directory cannot replace a good result.
  Startup finishes the teardown of ended runs, and deletes refs of runs whose
  parent task is gone, but only refs with a row in this server's database,
  because other Ajax servers share the repository.
- **Child build cost.** A worktree child's container gets
  `CARGO_BUILD_JOBS=2` and `CARGO_INCREMENTAL=0`. Before its first launch,
  its `target` and `node_modules` volumes are cloned copy-on-write from the
  parent's (`target/debug` only, without the incremental cache), under a
  shared lock on cargo's own lock files. If the parent is building, has no
  volumes, or the clone fails, the child starts with empty volumes. The
  parent's volumes are mounted read-only for the clone.
- **Channel.** The delegate API is served by a dedicated listener bound to
  127.0.0.1 only (not the web port, so the Cloudflare tunnel and LAN never see
  it), plain HTTP, on a port persisted as `web-delegate-port` in the web state
  dir and reused across restarts (a new port only if the old one is taken).
  Task chat launches (not child launches) get `AJAX_DELEGATE_URL`
  (`http://127.0.0.1:<that port>`) and `AJAX_DELEGATE_TOKEN`; requests need
  `Authorization: Bearer <token>`. The token is an HS256 JWT `{task}` signed
  with a dedicated key persisted as `web-delegate-signing-key` in the web state
  dir. It has no expiry, because agent sessions outlive web restarts. The env
  is attached around the single `spawn_acp` call site; harness transports receive a
  `LaunchPolicy` (read-only vs write) whose env vars and per-harness rules live in
  `crates/ajax-web/src/adapters/web_session_acp/launch_policy.rs`. Unsandboxed sidecar
  transports that spawn without `harness_launch` don't get it and cannot delegate.
- **Routes.** The web port does not route `/api/delegate/*` and the browser
  middleware has no delegate exception; the dedicated listener serves
  `POST /api/delegate/{spawn,status,wait,send,cancel,list,apply,retry,discard,routes}` and
  `POST /api/delegate/group/{open,status,cancel,close}`, requiring
  `Authorization: Bearer <token>`. The browser cookie and Cloudflare checks don't
  apply, and a failed token check is a 401. The server acts only on runs and
  groups of the token's task, so another task's token sees 404 for the group. It
  rejects tokens for child handles, so there is one level of
  children. `wait` long-polls for up to 30 s.
- **Client.** `ajax delegate <verb>` is the stdlib Python script
  `ajax-core/src/adapters/ajax_delegate.py`. It's installed as `/usr/local/bin/ajax` in
  the agent image (the image tag hashes it), and the host binary's hidden `delegate`
  subcommand runs the same script with `python3`. `spawn` requires `--prompt`
  or `--prompt-file`, defaults to the automatic route (no `--harness` or
  `--model`), and accepts optional `--kind`, `--review`, `--full`, `--model`,
  repeatable `--scope`, `--routing` (JSON), `--report`,
  `--access {read-only,write}` (default write on the server when omitted),
  `--budget SECONDS` (1–86400, stored in the `budget_seconds` column and converted
  to `deadline_unix_ms` at start; a smaller value still gives at least 45 minutes for runs on the
  local model with a kind, and for automatic runs), `--isolation {shared,worktree,sandbox}` (`sandbox` =
  the child's own Docker Sandbox, only for parents that run in one; same apply flow as
  `worktree`; counts toward the cap of three subagents per sandbox task; no GitHub; extra
  network hosts only from the operator's `[sandbox] browse_hosts`; anything else is HTTP 400
  `invalid isolation`), and `--group G` (1–64 characters of `[A-Za-z0-9._-]`,
  HTTP 400 otherwise). `apply RUN` prints the run JSON. Output is compact and never
  repeats the prompt; waiting prints one line. Exit codes: 0 completed (apply: applied), 1 failed/cancelled,
  conflict or HTTP error,
  3 delegation is unavailable (not inside Ajax or channel unreachable before a run
  exists); while waiting, an unreachable channel is retried until --timeout. 124 timeout.
- **Group verbs.** `group open [--title T] [--id G]` creates an `open`
  `delegate_groups` row (id generated when `--id` is absent) and returns it;
  `--id G` must be 1–64 characters, HTTP 400 otherwise. `group status G` returns
  the group, its runs and derived counts; `group cancel G` cancels every
  `queued`/`running` run of the group through the ordinary cancel path and sets the
  group `cancelled`; `group close G` sets `done` and is a 400 while any run is still
  queued or running. A group's state is `open|running|done|cancelled`. A spawn whose
  `group` has no row creates it `open` with an empty title; a spawn into a
  `cancelled` or `done` group is a 400 `group closed`, and a group of another task is
  a 404. A group moves `open` to `running` when its first run starts (best effort).
  While any delegate run of a group is `queued` or `running`, ci_monitor holds that
  task's CI FollowUp, so the CI follow-up waits for the group to settle.
- **Restart.** On startup, right after the ownership claim, Ajax re-drives every `running`
  row and starts queued ones. `drive` submits the prompt only when the child session has no
  user message and no unfinished prompt, so a restart never sends a child's work order twice.
- **Fan-in.** A group finishes when its last run reaches a terminal state. `drive` and
  `cancel` then read every run of that `task_handle` + `group_id` and hand one
  `AgentNotification::GroupDone` to the same delivery path CI follow-ups use, so the
  parent chat gets one message listing every run's id, state and report path (no
  collapsing) and telling it to apply the results or Create PR. When the
  group has a non-empty title from `delegate group open --title`, the follow-up says
  ``Delegate group "<title>" (`<id>`) has finished: ...``; otherwise it keeps
  ``Delegate group `<id>` has finished: ...``. The notification always keeps the real
  `group_id` plus an optional `title` field for the stored display name. Delivery
  is claimed once per `group:<task>:<group_id>:<run count>`, so a duplicate notify for the
  same settle is dropped while a retry that adds runs settles as a new episode, and runs
  without a `group_id` never notify.
- **Apply.** `POST /api/delegate/apply {run_id}` lands a completed child worktree's diff in
  the parent worktree. The parent agent calls it after accepting a child's result, only for runs of
  the token's task that are `completed`, `worktree` isolated, and carry `worktree_path` and
  `base_commit`; anything else is a 400 with the reason. Edits outside the scope are a 400 unless
  `allow_out_of_scope` is true. Applies take a per-parent async lock,
  so one parent's working tree is never patched twice at once (a merge queue). The slice
  diffs the saved ref (or the live worktree when no ref exists yet) against
  `base_commit`, runs `child_worktree::apply` (a `git apply --3way
  --check` first, so a conflict changes nothing), unstages exactly the touched files so the
  change stays in the working tree but out of the index, then records `apply_state` and
  `artifacts.apply` (`{ files }` applied, `{ conflict_files }` conflicting). A
  clean apply deletes the ref; a conflict keeps it. An empty diff is
  `applied` with no files. The response is the run JSON; the CLI exits 0 applied, 1
  conflict or error.
- **Opening a child.** A child opens in the normal chat route (`#/session/<task>~<run_id>`).
  `GET /api/tasks/<child>` returns the parent's detail rewritten for the child: title from
  the work order, the child's harness, no actions, `parent_handle` and `run`. The session
  WebSocket, transcript and image routes resolve the child handle through `delegate_runs`
  to the parent's worktree and the child's harness and model. The default
  `GET /api/tasks/<task>/runs` lists queued and running children, children that
  finished in the last ten minutes, conflicts and unapplied worktree results,
  and `?finished=1` returns the rest. Each run object includes `group_title`
  when its `group_id` has a stored title (`null` when the run is ungrouped or
  the group has no title).
- **Phone.** The parent's Task details sheet has a `Delegated runs` panel (status
  dot, title, harness; each row opens the child chat), with a collapsed
  `Finished (N)` row at the bottom listing older finished runs, each linking to
  its chat. The strip above the chat checks for runs while the agent's turn is
  busy and once more when it ends. A child's sheet shows `Delegated by` and
  read-only details, with no task tools. Back from a child returns to the parent
  in its preferred view.
- **Acting on a run.** Task details shows Cancel (a second tap confirms) on
  queued and running runs, and Apply changes on completed `worktree` runs
  with write access that are not applied yet; after a conflict it lists the
  files and offers Try again. The buttons call
  `POST /api/tasks/{handle}/runs/{run_id}/cancel` and `/apply`, which need
  the browser session, reject a foreign `Origin` with 403, act only on that
  task's runs, and otherwise answer like the agent-token routes.
- **Attention.** Child session activity is remapped before it reaches the registry. A child
  awaiting approval or input marks the parent the same way, so the parent lists as needing
  you and the existing attention push fires. Child work in progress marks the parent
  `CommandRunning`, because it is blocked in `ajax delegate wait`. A child's turn end,
  failure and rate limit are dropped, because the parent's wait returns and the parent
  reports its own state.
- **Phone surfaces.** Only decision points push to the parent task's phone, through the
  `ajax-web` `push` slice's `notify` entry point and the existing subscription store (a
  host with no subscriptions delivers nothing). A group settle sends one
  `Delegate group done` push whose body is `<k> of <n> done`, plus `, <f> failed` when any
  run failed, and it rides the same `group:<task>:<group_id>:<run count>` episode as the
  fan-in follow-up, so a duplicate notify pushes nothing while a group that settles with
  every run completed still pushes. Recording an apply conflict sends one
  `Delegate apply conflict` push naming up to three conflicting files. There is no push
  per run, and a clean apply pushes nothing; a child awaiting approval or input still
  pushes through the parent attention path above.
- **Slice boundary.** The `ajax-web` `delegate_runs` slice re-exports its entry points
  from `delegate_runs.rs`, including `activity_target`; its private submodules (`plan`,
  `execute`, `request`, `activity`, `fan_in`, `apply`, `groups`, `isolation`)
  are internal. `cockpit` re-exports the dashboard projection and is likewise
  internal to the slice. No other production source in the crate names
  `delegate_runs::<submodule>::`, and `architecture.rs` enforces that rule over every
  production source. `delegate_runs/plan.rs` is a pure decision over rows: no runtime
  handle, clock, filesystem, process, registry store, or session directory type may appear
  in it, which keeps queue and lane planning testable without a running host.
- **Not yet.** In-place harness swap for fallback is a later phase
  (`.planning/agent-plans/ajax-owned-child-runs.md`).

## Task actions from Ajax chat

- Drop and other destructive actions live in the task details sheet, not the
  session head ActionBar (destructive actions are filtered there).
- Arming Drop confirm closes the details sheet so the shell ResultPanel
  (z-index 40) is usable; ResultPanel must not be raised above NewTaskSheet /
  FullscreenLayer globally.
- `#/session/<handle>` counts as staying on the dropped task for shell confirm,
  the drop leave latch, and post-Drop dismiss — same as `#/t/<handle>` and diff
  review for that handle. Leaving the session route cancels an armed confirm
  without POSTing Drop.

## Mobile keyboard band

- Orchestration session chat owns its mobile layout boundary: a bounded flex
  column (`session-chat-surface`) with LiveHead (`flex: none`), transcript
  scroller (`.session-thread`: `flex: 1 1 0%`, `min-height: 0`,
  `overflow-y: auto`, `flex-direction: column-reverse`), and composer
  (`flex: none`) as siblings. `.session-thread-inner` stays a chronological
  oldest-at-top column (`flex: 0 0 auto; flex-direction: column`) anchored at
  the live edge, so `scrollTop = 0` is Bottom and expected negative `scrollTop`
  values measure distance away from the live edge.
  ancestor from `.app-viewport` through the surface has `min-height: 0`;
  route-scroll does not compete as a vertical scroll owner on `#/session/<handle>`.
- While session chat is mounted, `html[data-session-viewport="owned"]` tells
  global CSS to **not** apply the `position: fixed` visual-viewport pin on
  `.app-viewport`. Task and terminal surfaces still use `html.keyboard-open` /
  `--app-height` / `.app-viewport` fixed pinning. Session chat uses one
  authoritative visible-height calculation via `useMobileKeyboard` +
  `sessionKeyboardPadding`: reserve bottom padding only on iOS regular Safari
  (visualViewport shrinks, innerHeight may not); zero padding when the layout
  viewport already shrank (iOS PWA / Android) so keyboard band geometry is not
  applied twice.
- No nested `position: fixed` pin on `.session-page.session-chat` inside the
  global band — double-applying `--app-top` strands the composer ([#877](https://github.com/mossipcams/ajax-cli/issues/877)).
- Keyboard or composer resize is a layout change, not user scroll-up. The
  same `settle()` handles it: at the latest (16px slop) it sets
  `scrollTop = 0`; otherwise it keeps the anchor block at the same place on
  screen. While the keyboard is open, or within 300ms of it opening or
  closing, a scroll without a touch, wheel, pointer or key gesture (plus
  300ms of momentum) is treated as Safari's and undone
  ([#930](https://github.com/mossipcams/ajax-cli/issues/930)); a scroll with
  a gesture is the reader's and is kept
  ([#1705](https://github.com/mossipcams/ajax-cli/issues/1705)). Live-edge
  intent comes from the reversed scrollTop metrics (zero at Bottom,
  negative away), not layout rects.
- Composer height changes go through the same `settle()`: at the latest
  (16px slop) it sets `scrollTop = 0`; otherwise it keeps the anchor block
  at the same place on screen, so a reader above the live edge is not yanked
  when transcript grows at the bottom. Jump to latest returns the reader to
  the live edge.
  `useMobileKeyboard` clears keyboard geometry immediately on composer blur
  (focusout with no form control focused) and ignores stale visualViewport
  shrinks until a field is focused again, catching up when the viewport grows.
  No stale `keyboard-open`, `--app-height`, bottom padding, or fixed positioning after
  dismissal; safe-area is preserved without a second blank strip below the
  composer.
- Starting a scroll on the transcript does not close the keyboard. A tap on a
  non-interactive area outside the composer controls (textarea, Mic, Send, and
  other interactive targets) still blurs the composer
  ([#877](https://github.com/mossipcams/ajax-cli/issues/877)); a deliberate
  downward drag (~24px, mostly vertical, tracked with touch events) also blurs
  it, while upward or sideways scroll keeps the keyboard open. The web surface
  has no interactive keyboard-dismiss gesture.
- Clearing `keyboard-open` blurs a focused session composer textarea and resets
  document scroll so iOS does not keep `visualViewport.offsetTop` on a
  still-focused input.

## Session composer speech

- The session Mic control keeps the **Mic** text label. At rest it is plain
  Soft Steel Blue text (`--accent` / `--soft-steel-blue`, `#87afd7`): no pill,
  no fill, no border or background (`border-radius: 0` overrides the shared
  composer button pill). Send remains the accent-filled pill CTA
  (`border-radius: 999px`).
- While listening or pause-pending (`is-armed`) and while connecting
  (`is-connecting`), Mic stays text-only; the label may use `--warn` so the
  state change is obvious. Hover and focus must not restore a filled chip.
  Connecting must not look like a disabled no-op at reduced opacity.
