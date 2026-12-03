# Agent browser control with live view and takeover

Approval: APPROVED 2026-12-02 (Pi mcp.json write OK; help = release
re-prompts; implementation via model router). Per-phase review gate holds.

## Scope

One shared Chrome (one persistent profile) driven only by a new `ajax-browser`
crate (chromey + rmcp). Tabs belong to task handles. Agents on all four chat
harnesses get MCP browser tools scoped to their task. The PWA gets a live
screencast view per task, takeover, help requests, and a global browser.

Non-goals: per-task browser contexts, tmux/terminal-agent tasks (frozen),
public network exposure, Node/Playwright/WebRTC/VNC in the control path,
preserving page-only state across restarts.

## Decisions resolved from the code (need sign-off)

1. Crate direction: `ajax-browser` depends on no Ajax crate (task handle is an
   opaque string). `ajax-web` depends on it; `ajax-cli` passes launch config.
   Architecture test: `ajax-browser` must not mention `ajax_core`/`ajax_web`.
2. MCP endpoint: its own plain-HTTP listener on 127.0.0.1 (fixed, configurable
   port), NOT the ajax-web TLS listener (that binds the Tailscale address and
   uses the browser cookie). Agent containers run `--network host` on OrbStack
   and already reach host loopback (SSH agent relay), so this works sandboxed.
3. Task identity: `Authorization: Bearer <token>`, token = sha256(secret file in
   state dir, task worktree path) (changed from handle in 1h: every spawn site
   already has the worktree path; the resolver maps it to the qualified handle). Deterministic, so it survives ajax-web restarts
   (session shims keep harnesses alive across restarts) and a harness switch
   lands on the same tabs automatically. Threat model = accident prevention,
   same as the accepted loopback risk in #1413.
4. Per-harness registration (no user-file writes except Pi):
   - Claude SDK sidecar: `options.mcpServers` (http + headers) at `init`.
   - Cursor SDK sidecar: `Agent.create/resume({ mcpServers })` (SDK type
     `McpServerConfig` has `url` + `headers`).
   - Codex ACP: `mcpServers` on `session/new|load|resume` (Http variant).
     Needs codex-acp to advertise `mcpCapabilities.http` -> SPIKE. Fallback:
     `-c mcp_servers.ajax_browser.*` argv overrides.
   - Pi RPC: no per-session flag. Pi 1.0 reads `~/.pi/agent/mcp.json`
     (mounted RW in containers) and expands `${ENV}` in headers. Ajax ensures an
     `ajax_browser` entry (direct exposure) and sets `AJAX_BROWSER_TOKEN` at
     spawn. This writes a user config file -> needs approval.
5. Help requests reuse the permission pipeline: ajax-web injects a
   `SessionServerEvent::PermissionRequest` with an `ajax-browser:` request id
   into the task's `TaskSession`; the existing reporter already maps it to
   Waiting ("Waiting for approval") so the task sorts into Needs you.
   `answer_permission` routes `ajax-browser:` ids to ajax-browser instead of the
   harness (Claude/Pi/Cursor variants reject permission answers; ACP is
   auto-approved on the host).
6. Help completion: `browser_request_help` returns immediately and tells the
   agent to end its turn. On Release, ajax-web queues a chat prompt ("User is
   done in the browser. Re-snapshot and continue.") through the TaskSession
   FIFO, same path as CI remediation delivery. Avoids 60s MCP tool timeouts
   (Pi and Codex defaults). Alternative: block with progress notifications.
7. Tab persistence across ajax-web restarts: tab registry (handle -> URLs)
   saved to a JSON file in the state dir and restored on launch with the same
   code path as a mode switch. Logins survive via the profile.
8. Frame thumbnails: in-memory ring per task (last 50 JPEGs), lost on restart.
   Each tool result text carries `frame: <id>`; ToolCard fetches
   `/api/tasks/<h>/browser/frames/<id>`. SPIKE: confirm MCP result text reaches
   `ToolCall.content` for all four harnesses.

## Spikes (before or inside Phase 1)

- S1 codex-acp `mcpCapabilities.http` + mcpServers on resume/load.
- S2 sandboxed container -> host 127.0.0.1 MCP port (OrbStack host net).
- S3 macOS headed: `Target.createTarget{background:true}` and new windows do
  not steal focus; screencast frames for non-active tabs (may need one window
  per task tab, occluded rendering flags). Matt runs on the Mac.
- S4 mobile viewport: `setDeviceMetricsOverride{mobile:true}` +
  `setTouchEmulationEnabled`; whether taps need `dispatchTouchEvent`.
- S5 headless screencast for multiple concurrent background targets.
- S6 Pi MCP tool exposure default (direct vs deferred) for cheap models.

## Phase 1 contract (delegates read this)

`crates/ajax-browser` (workspace member; no dependency on any Ajax crate):

- `lib.rs` - `BrowserConfig { chrome_path: Option<PathBuf>, profile_dir:
  PathBuf, extra_args: Vec<String> }` and `BrowserHub` (cheap `Clone`, Arc
  inside). Chrome launches lazily on first use. Default chrome path on macOS:
  `/Applications/Google Chrome.app/Contents/MacOS/Google Chrome`.
- `chrome.rs` - spawn Chrome ourselves (not chromey's launcher defaults):
  `--headless=new`, `--remote-debugging-port=0`,
  `--remote-debugging-address=127.0.0.1`, `--user-data-dir=<profile>`,
  `--no-first-run --no-default-browser-check`, plus `extra_args`. Never
  `--enable-automation`. Read the port from `<profile>/DevToolsActivePort`,
  connect with chromey. Override UA: `Browser.getVersion` UA with
  `HeadlessChrome` -> `Chrome`. Chrome exit -> next call relaunches and
  reopens tabs from the registry; calls during relaunch get
  `browser restarting`.
- `tabs.rs` - registry: task handle -> ordered targets + active target;
  reverse map target -> handle so one target has exactly one owner. Create
  with `Target.createTarget { url, background: true }`; popups (opener in
  that task) join the opener's task. Apply
  `Emulation.setDeviceMetricsOverride` (mobile default 390x844, dpr 3,
  mobile true) on every new target. Registry snapshot (handle -> URLs)
  persists to `<state_dir>/browser-tabs.json` and restores on launch.
- `snapshot.rs` - `Accessibility.getFullAXTree` -> compact indented text,
  one node per line `[ref] role "name" value`, ignored/generic nodes
  collapsed. Refs are stable per target (backendDOMNodeId based). Delta mode
  returns only added/removed/changed lines since the last snapshot of that
  target.
- `actions.rs` - navigate, click(ref), fill(ref, text), press(key),
  scroll(dx, dy), screenshot. Real CDP input only: `DOM.getBoxModel` center
  -> `Input.dispatchMouseEvent` press/release; fill = click + select-all +
  `Input.insertText`; keys via `Input.dispatchKeyEvent`. Never
  `element.click()` or JS value setting. Unknown ref -> `unknown ref; call
  browser_snapshot`.
- `token.rs` - secret `<state_dir>/browser-mcp-secret` (0600, random 32 B);
  `task_token(handle) = hex(sha256(secret || 0x00 || handle))`; lookup token
  -> handle among known handles supplied by the caller.
- `mcp.rs` - rmcp streamable-HTTP server on `127.0.0.1:<port>` (default
  8797, env `AJAX_BROWSER_MCP_PORT`); bearer token -> handle; unknown token
  -> 401. Tools: `browser_snapshot {delta?}`, `browser_navigate {url}`,
  `browser_click {ref}`, `browser_fill {ref,text}`, `browser_press {key}`,
  `browser_scroll {dx,dy}`, `browser_tabs {action: list|open|close, url?,
  tab?}`, `browser_screenshot {}`. One-line descriptions. Bind failure logs
  and disables tools (dev + stable both running).
- Chrome-needing integration tests are `#[ignore]` and run with
  `AJAX_BROWSER_TEST_CHROME=<path>` (sandbox:
  `/ms-playwright/chromium-1255/chrome-linux-arm64/chrome`, needs
  `--no-sandbox` via `extra_args`); serve test pages from a local tokio
  listener.

ajax-web wiring (later slices): own one `BrowserHub` in `WebAppState`;
MCP server starts with the web runtime; known handles come from the
registry. Harness registration: Claude sidecar `init.mcpServers`, Cursor
sidecar `mcpServers`, Codex ACP `mcpServers` (Http), Pi `~/.pi/agent/mcp.json`
entry `ajax_browser` + `AJAX_BROWSER_TOKEN` env.

## Phase 1 slices

- [x] 1a crate skeleton + chrome.rs launch/connect/relaunch + test
- [x] 1b tabs.rs registry, viewport, popups, persistence + tests
- [x] 1c snapshot.rs + delta + tests
- [x] 1d actions.rs + tests (click/fill/navigate on local page)
- [x] 1e token.rs
- [x] 1e2 mcp.rs + tests (two tokens -> isolated tabs)
- [x] 1f ajax-web owns hub + MCP listener; architecture test
- [x] 1g harness registration: Claude + Cursor sidecars
- [x] 1h harness registration: Codex ACP (after S1) + Pi
- [x] 1i docs: architecture.md crates row, web-cockpit.md section


## Phase 2 contract (read-only live view; delegates read this)

Spike results (2026-12-03, headless Chromium 159): two background targets
screencast concurrently at ~20 fps each; without `Page.screencastFrameAck`
Chrome stops after ~3 frames; a 500 ms ack delay gives ~2 fps with no queue.
Frame metadata reports the 390x844 device viewport, the same CSS-px space
`DOM.getBoxModel` and our input events use.

ajax-browser:
- Hub events: `BrowserHub::subscribe() -> tokio::sync::broadcast::Receiver<HubEvent>`
  with `HubEvent::Tabs { handle }` (tab opened/closed/activated, popup joined,
  tabs restored after relaunch, URL/title changed by an action) and
  `HubEvent::Action { handle, kind: ActionKind, rect: Option<Rect> }`
  (`Rect { x, y, width, height }` in viewport CSS px; click and fill carry the
  element box, navigate/press/scroll carry None).
- `live.rs`: `BrowserHub::live(handle, max_width, max_height) -> LiveView`.
  `LiveView::next() -> Option<LiveEvent>` yields `Frame { jpeg: Vec<u8>,
  width, height }` (device size from metadata), `Tabs(Vec<TabInfo>)` and
  `Action { kind, rect }`. `LiveView::ack()` acks the last frame to CDP; no
  further frame is produced until then. It follows the task's active tab
  (restart screencast on tab change and after relaunch), never launches
  Chrome and never creates a tab (task with no tab -> `Tabs(vec![])` and wait),
  and stops the screencast on drop. One live view per task: a new one ends
  the previous one's stream.
- Frame ring: after each action tool (navigate, click, fill, press, scroll,
  tabs open/switch) the hub stores a JPEG of the page (quality 50) in a
  per-task ring of 50; the MCP result text gains a last line `frame: <id>`.
  `frame(handle, id)` and `latest_frame(handle)` return the bytes.

ajax-web (runtime, next to the terminal socket):
- `GET /api/tasks/<handle>/browser` WebSocket (same upgrade, Origin and cookie
  checks as `/terminal`). Client text JSON: `{"type":"hello","width","height",
  "dpr"}` (canvas CSS size; server asks for width*dpr x height*dpr) and
  `{"type":"ack"}` after drawing. Server: binary message = one JPEG; text JSON
  `{"type":"tabs","tabs":[{id,url,title,active}]}`,
  `{"type":"viewport","width","height"}` (when it changes),
  `{"type":"action","kind","rect"}`. At most one frame in flight: the next
  binary frame is sent, and CDP acked, only after the client ack.
- `GET /api/tasks/<handle>/browser/frames/<id|latest>` -> image/jpeg,
  `Cache-Control: private, max-age=31536000, immutable` for ids, `no-store`
  for latest; 404 when absent. Same auth as session images.

Frontend (`features/browser/`, route `#/t/<handle>/browser`, RouteKind
`browser`, a WorkspaceStack surface like diff):
- `TaskBrowserView`: TaskWorkspaceHeader identity, the pane owns the band,
  canvas renderer (binary -> createImageBitmap -> contain-fit draw -> ack),
  ripple at each action rect scaled by drawnWidth/viewportWidth, flat hairline
  strip under the pane reading "Agent driving" + active tab host (read-only in
  P2; Take over arrives in P3), empty state when the task has no tab,
  reconnect with backoff like terminalConnection.
- Entry points: Task details sheet pinned tools row "Browser" (chat and
  terminal modes), chat head browsing row, browser tool cards.
- Chat head: while the latest in-progress tool is a browser tool, LiveHead
  shows a row "Browsing <host>…" with a small thumbnail
  (`frames/<id>` from the latest browser result, else `frames/latest`) and the
  running live dot; tap opens the Browser view. No video in the column.
- Browser tool detection: title matches `browser_<verb>` optionally prefixed
  (`mcp__ajax_browser__`, `ajax_browser.`, `MCP: `). Row label from the verb
  (Opened/Clicked/Filled/Pressed/Scrolled/Read page/Tabs/Screenshot) and host
  from the result's `url:` line. ToolCard shows a static thumbnail from the
  result's `frame: <id>`; tap opens it full screen with "Open live view".
  `activitySummary` counts browser work ("visited N pages · filled N forms").
- Known gap: the Cursor mapper drops array-shaped MCP results, so Cursor
  tool cards may lack thumbnails (head row still works).

Phase 2 slices:
- [x] 2a ajax-browser hub events + live.rs + tests
- [x] 2b ajax-browser frame ring + MCP frame lines + action rects
- [x] 2c ajax-web browser socket + frames endpoint + tests
- [x] 2d web route `#/t/<h>/browser` plumbing
- [x] 2e web features/browser view (canvas, ripples, strip)
- [x] 2f web entry points: details sheet, chat head row
- [x] 2g web ToolCard thumbnails + activity summary
- [x] 2h docs (web-cockpit.md, DESIGN.md browser pane note)

## Phase 3 contract (takeover + help; delegates read this)

Defaults taken without asking (flag in the review): the takeover lock is one
per browser as specified (while the user drives any task's tab, every agent's
action tools fail fast); "Switch to headed" on help asks waits for P4 because
headed mode does not exist yet (needs_headed is shown in the ask's detail).

ajax-browser:
- Lock: `LockHolder { Agent, User(handle) }`, one per hub, initially Agent.
  `take(handle)` sets `User(handle)` (taking from another task marks that task
  stale); `release(handle) -> bool` only when that handle holds it, then Agent
  and the handle is marked stale. `lock() -> LockHolder`. Every change emits
  `HubEvent::Lock`; live views forward `LiveEvent::Lock(LockHolder)` and send
  the current holder when they start.
- Fail fast: navigate, click, fill, press, scroll and tabs open/close/switch
  return `user has control of the browser. Stop and end your turn; you will
  get a message when they are done.` while the holder is User. Snapshot,
  screenshot and tabs list stay allowed.
- Re-snapshot: while a handle is stale those same action tools return `The
  user changed the page. Call browser_snapshot first.`; a successful
  browser_snapshot clears stale.
- User input (only when `User(handle)` holds the lock, else an error), to the
  handle's active tab with real CDP input: `user_tap(handle, x, y)` (mouse
  press+release at viewport CSS px), `user_scroll(handle, x, y, dx, dy)`
  (mouseWheel), `user_text(handle, text)` (Input.insertText), `user_key(handle,
  key)` (same key names as browser_press), `user_switch_tab(handle, tab_id)`.
- `browser_request_help {reason, needs_headed?}`: calls a `Help` callback
  passed to `serve_mcp` (ajax-browser still depends on no Ajax crate) and
  returns `Asked the user for help. End your turn now; you will get a message
  when they are done.` (error text if the callback fails).

ajax-core: new `AcpExecutionEvent::HelpRequested { request_id }`. Help ids are
kept apart from permission/elicitation requests: RequestResolved removes them;
PromptAccepted/TurnEnded/Failed/Cancelled do NOT clear them. Observe: Failed
wins; while the turn is Running the existing order applies; when the turn is
Idle/Settled/Cancelled and a help id is pending the status is WaitingInput
("Waiting for input", Needs input on the dashboard).

ajax-web:
- Prefix `ajax-browser:` (one constant in slices/web_session). Help injection:
  a production `TaskSessionDirectory::inject_help(handle, title, detail) ->
  Result<String, String>` appends `PermissionRequest { request_id:
  "ajax-browser:help:<nanos>", title: "Help in the browser", detail: reason
  (+ " · needs a visible browser" when needs_headed) }` through append_to_log.
  `acp_execution_map` maps prefixed PermissionRequest to HelpRequested.
- Answer: `task_session_answers::answer_permission` handles prefixed ids
  without the harness: append `PermissionResolved` and return Ok. After Ok,
  the runtime hook (installed by runtime/browser.rs, no slice -> runtime
  import) runs: approved -> `hub.take(handle)` and remember help_active for
  the handle; rejected -> queue the prompt `The user declined the browser help
  request. Continue without it, or end your turn.`
- Release with help_active -> queue `The user finished in the browser and
  released control. Call browser_snapshot, then continue.` Prompts go through
  the TaskSession FIFO with the CI delivery path (acquire, submit_prompt_with_id,
  release), client ids `browser-help:<handle>:<nanos>`.
- Every agent refused with user-has-control while the user drove also gets the continue prompt on release (`BrowserHub::drain_refused`). The lock is not released when the socket drops.
- Browser socket client messages: `take`, `release`, `tap {x,y}`, `scroll
  {x,y,dx,dy}` (client coalesces per frame), `text {text}`, `key {key}`, `tab
  {id}`; coordinates are viewport CSS px. Server adds `{"type":"lock",
  "holder":"agent"}` / `{"type":"lock","holder":"user","handle":<h>}`.
  Input errors are ignored (logged), never close the socket.

Frontend:
- Strip: `Agent driving · <host>` + `Take over` (blue live dot) or `You're
  driving` + `Release` (neutral ink, no hue); when another task holds the
  lock: `<handle> is driving` + Take over. Tab switcher (select of this task's
  tabs) when >1 tab, enabled only while driving.
- While driving: tap on canvas -> `tap` at `(cssX - offsetX) / scale`;
  one-finger drag -> `scroll` coalesced per rAF; a `Keyboard` button focuses a
  hidden 16px input (iOS keyboard); `input` events send `text`, Enter/
  Backspace/Tab/arrows send `key`. Keyboard-open collapses chrome like the
  terminal (`html.keyboard-open` rules in browser.css).
- Head: a permission whose requestId starts with `ajax-browser:` renders
  PermissionPanel with `Open browser` (approve, then navigate to
  `#/t/<h>/browser`) and `Not now` (reject). The reducer's turn_end must not
  clear a pending `ajax-browser:` decision. Amber (waiting tone) as today.

Phase 3 slices:
- [x] 3a ajax-browser lock, fail-fast, stale, user input + Chrome tests
- [x] 3b ajax-core HelpRequested + ajax-web acp_execution_map mapping + tests
- [x] 3c ajax-browser browser_request_help + ajax-web inject_help, answer
      intercept, hook, prompts, socket input/lock messages + tests
- [x] 3d web: connection input + lock, pane input, strip, keyboard, head
      Open browser, reducer turn_end, vitest + Playwright e2e
- [x] 3e docs (web-cockpit.md, DESIGN.md driving state)

## Phase 4 contract (headed + global browser; delegates read this)

Defaults taken without asking (flag in the review): any settings change
(mode or viewport) relaunches Chrome through the existing restore path; the
global browser is the reserved owner handle `@global`; the optional top
status-line indicator is skipped; macOS headed focus (S3) cannot be checked in
the Linux sandbox and needs a host run.

ajax-browser:
- `BrowserSettings { mode: BrowserMode { Headless, Headed }, viewport:
  Viewport { Mobile, Desktop } }` (serde lowercase, default headless +
  mobile). `BrowserConfig.settings_file: Option<PathBuf>` is loaded in
  `BrowserHub::new` (missing or invalid -> default) and saved on change.
- argv: headless keeps `--headless=new` and the UA override. Headed drops the
  headless flag and adds `--disable-backgrounding-occluded-windows
  --disable-renderer-backgrounding --disable-background-timer-throttling
  --no-startup-window`; no UA override. Tabs keep `Target.createTarget
  { background: true }`; never `Page.bringToFront`.
- Viewport: mobile = today's 390x844 dpr 3 mobile + touch; desktop = 1280x800
  dpr 1, mobile false, no touch emulation, no innerWidth patch. The chromey
  handler config viewport follows the setting.
- `settings()`, `set_settings(s)`: unchanged -> no-op; else save settings,
  persist tabs, tear down Chrome, emit `HubEvent::Mode`, relaunch through the
  existing launch + restore path (tabs reopen for their owners, active tab
  kept) and emit Tabs for every restored handle so live views reattach.
  `restart()` = same without a settings change. `reset_profile()` = tear
  down, delete the profile dir contents, relaunch with tabs restored. Calls
  during a relaunch get `browser restarting` (existing).
- `LiveEvent::Mode(BrowserSettings)`: live views send the current settings at
  start and on change, and keep streaming frames after a relaunch.
- `all_tabs() -> Vec<(String, TabInfo)>` (owner, info) across all handles.
- `user_navigate(handle, url)` (requires the user lock for that handle):
  navigates the handle's active tab, opening one owned by that handle when it
  has none.

ajax-web:
- `GLOBAL_BROWSER_HANDLE = "@global"`; settings file
  `<state_dir>/browser-settings.json`.
- HTTP behind the same auth and Origin checks as existing POST routes:
  `GET /api/browser/settings` -> `{mode, viewport}`; `POST
  /api/browser/settings {mode?, viewport?}` -> new settings; `POST
  /api/browser/restart`; `POST /api/browser/reset-profile`.
- Global socket `GET /api/browser` (WebSocket, same auth as the task socket):
  the task protocol with handle `@global`, plus client `navigate {url}` (only
  here) and server `{"type":"all_tabs","tabs":[{id,url,title,active,owner}]}`
  at start and on every Tabs event.
- Both sockets send `{"type":"mode","mode":"headless|headed",
  "viewport":"mobile|desktop"}` at start and on change.
- Help with `needs_headed` uses request id `ajax-browser:headed:<nanos>`.

Frontend:
- Settings gets a Browser section: Mode (Headless / Headed) and Viewport
  (Mobile / Desktop) with arm-then-confirm `This will reload open tabs`;
  `Restart browser`; `Reset profile` (destructive, arm-then-confirm `Signs you
  out of every site`); `Open browser` -> `#/browser`.
- `#/browser` (no bottom nav item): back to Settings, address bar (enabled
  only while driving the global browser; adds https:// when no scheme), the
  same BrowserPane + strip on the global socket, a mode line `Headless ·
  Mobile`, and a tab list of all tabs with their owner: `Global` tabs switch
  while driving, task tabs open `#/t/<handle>/browser`.
- Task strip: holder `@global` reads `Global browser in use`.
- Help panel: requestId starting `ajax-browser:headed:` adds `Switch to
  headed` (arm-then-confirm `This will reload open tabs`) that POSTs mode
  headed and does not answer the ask.
- App.tsx must stay below 990 lines; route `#/browser` through
  shared/lib/routes.ts and app/routes/TaskBrowserRoute.tsx.

Phase 4 slices:
- [x] 4a ajax-browser settings, modes, viewport, relaunch, restart, reset,
      all_tabs, user_navigate + tests
- [x] 4b ajax-web settings routes, global socket, mode/all_tabs, headed ids
- [x] 4c web: global view + route, Settings section, help Switch to headed,
      vitest + Playwright e2e
- [x] 4d docs (web-cockpit.md, DESIGN.md, architecture.md if needed)

## Phases

- [x] P1 ajax-browser core + MCP, headless only (PRs #1737-#1740, open)
- [x] P2 read-only live view (PRs #1742-#1745, open)
- [x] P3 takeover + help requests (PRs #1746-#1748, open)
- [x] P4 headed mode + global browser + Settings (stacked on #1748, open)
- [x] P4-fit viewport follows the pane, usable global page (PR #1753, open)
- [ ] P5 iOS PWA browser UX, direction A "Safari" (user picked from the 2026-12-03 contact sheet,
      target/ux/mocks/sheet.png). The page fills the screen with no app header or bottom nav, and
      one bottom toolbar:
      - row 1: the global address field, or task status + Take over/Release
      - row 2: Done ‹ › ⟳ ⌨ and a tabs count, which is a native select
  - [ ] B1 backend: socket `history {action: back|forward|reload}` on both sockets; `fields {rects}`
        (visible editable elements, CSS px) sent while the user drives; screencast JPEG quality 80
  - [ ] F1 web connection + pane:
        - a tap inside a field rect focuses the hidden input in the same gesture, so the iOS keyboard opens
        - a tap outside one blurs it
        - the global pane takes over on first touch
        - adds history()
  - [ ] F2 web toolbar (direction A) for the global and task views; chrome-less browser routes;
        BrowserInteractStrip replaced; CSS, tests, e2e, ledger, docs

Each phase updates `architecture.md` (crates table), `web-cockpit.md`, and
`DESIGN.md` where it changes their contracts.

## Risks

- `App.tsx` is 955 lines; the LOC gate fails any edit at >=1000. Browser
  surface wiring goes into `WorkspaceStack`/`TaskWorkspaceRoute`.
- This agent sandbox is Linux: integration tests run against Linux Chromium
  here and in CI; macOS Chrome behavior (S3) needs a host run.

## Validation log

- S1 resolved 2026-12-03: codex-acp 2.12.0 initialize advertises
  `mcpCapabilities {acp: true, http: true, sse: false}`; no `-c` overrides.
- S2 resolved: docker `--network host` reaches host 127.0.0.1:8797.
- S4 resolved in 1b/1d: HandlerConfig viewport + mouse events work on the
  mobile viewport; background tabs need `Emulation.setFocusEmulationEnabled`.
- S6 resolved: Pi 1.0 supports `exposure: "direct"`; `${ENV}` expands in
  headers but not in `url`, so ajax-web writes the bound port into the entry.
- S3 (macOS headed focus) and S5 (multi-target screencast) remain for P2/P4.
- Phase 1 harness end-to-end (agent actually calls browser tools on each of
  the four harnesses) is a manual check on the user's host.
