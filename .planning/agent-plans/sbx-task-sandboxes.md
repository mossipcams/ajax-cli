# One Docker Sandbox (sbx microVM) per Ajax task

Status: **approved 2026-12-30** (Phase 1 audit accepted). Implementation started.

## Decisions
- One sandbox per task. The main agent and its subagents run inside it through `sbx exec`.
- `sbx create --clone` runs from the repo's **main checkout**; the docs reject linked worktrees. The task branch is created inside the sandbox. Commits return through the `sandbox-<name>` remote.
- Check and Test in dev move into the sandbox. Test in dev is opened through a published port.
- `AJAX_SANDBOX=off` and the per-task switch **stay**. They are the only ways to run on the host, always by operator choice.
- One `sbx.Dockerfile`. Base `docker/sandbox-templates:shell` (no Docker engine). Repos with `.devcontainer/` build the same file on `shell-docker`, which has its own engine; the host socket is never shared.
- Defaults: 2 CPUs, 4g, configurable. Up to 3 concurrent subagents.
- Harness homes (`~/.claude`, `~/.codex`, `~/.cursor`) are not mounted. Skills are copied in.
- Playwright browsers are not in the image; install on demand inside the sandbox.

## Non-goals
- Cloud sandboxes, kits, and changes to registry truth or lifecycle states.
- Migrating running tasks. Existing tasks finish on the `docker run` path, which is removed last.

## Evidence
- Flags read from the real v0.57.0 `sbx` help: `create --clone --cpus --memory --template --name --pull --skills`, `exec -i -t -w -e --env-file`, `template load`, `rm --force`, `port publish`, `policy allow network --sandbox`.
- `sbx exec` starts in the primary workspace without `-w`, and exits 125 when the sandbox cannot run the command.
- `sbx` stops a sandbox after its last session and `sbx rm` deletes the clone, so removal needs a guard.
- Host `.git/hooks` and `.git/config` are writable from today's container (`docker_sandbox.rs:221`).

## Checklist
- [x] 0. Probe on the Mac (2026-12-30, see Probe results)
- [x] 1. `adapters/sbx.rs`: names, argv builders, removal guard, resource config
- [x] 2. `adapters/sbx.Dockerfile`
- [x] 3. Image build and `sbx template load`
- [ ] 4. Create or reuse the sandbox at launch; web chat, terminal and supervisor launches through `sbx exec`; fail closed; tasks created from the CLI too
- [x] 5. Task git reads and commit fetch through the sandbox (fetch not yet run against real `sbx`)
- [x] 6. Subagents in the parent sandbox with own worktrees, cap 3; `--isolation sandbox` for a separate one (not yet run against real `sbx`)
- [ ] 7. Secrets and network allowlist (built; real sign-in unproven)
- [x] 8. Cleanup guard in drop, sweep and UI
- [x] 9. Check and Test in dev inside the sandbox (port publish not yet run against real `sbx`)
- [ ] 10. Remove the `docker run` path; update `architecture.md`, README and web docs
- [ ] 11. Live verification on the Mac: 2 subagents, hostname and kernel, hooks write, four harnesses, Qwen, memory, startup

## Open risks
- Tests must never run worktree, branch or ref commands against this repository from a container: a container sees only its own folder, so `git worktree prune` deletes every other task's entry. This happened on 2026-12-30.
- Extra hosts for a separate subagent sandbox come only from the operator's `[sandbox] browse_hosts`, never from a spawn request.
- A separate subagent sandbox can still use the signed-in services that sbx adds credentials for.
- Claude subscription sign-in through the sbx credential proxy is undocumented for scripted use.
- Confirmed: killing an `sbx exec` client (TERM or KILL) leaves the process running inside. Programs reading stdin (`cat`) do exit, because stdin closes. Slice 4 must stop the process group inside the sandbox explicitly.
- 4g may be too small for three subagents plus a Rust build.
- Sandboxes do not share caches, so disk use per task may rise.

## Probe results (Mac, sbx v0.57.0, 2026-12-30)
- Global preset set to `deny-all` (`sbx policy init deny-all`); every host needs a per-sandbox allow rule.
- `--clone` from a linked worktree: rejected (`--clone is not supported when run from a Git worktree`). From the main checkout: works.
- Clone lives at the host repo's absolute path; the host repo is mounted read-only at `/run/sandbox/source`. `touch .git/hooks/x` there: `Read-only file system`, nothing on the host.
- `git worktree add` inside the clone, commit, then `git fetch sandbox-<name>` on the host brings the branch back. `sbx rm` warns about unfetched commits and mirrors fetched branches to `refs/sandboxes/<name>/*`.
- Inside: Linux 7.0.14 arm64 (host Darwin 25.5.0), user `agent`, 2 CPUs, 3979 MiB, 137 MiB used idle, 20G disk.
- Built-in `shell` now resolves to the Debian `docker.io/sbx/shell` kit, with no node or Rust. A custom image `FROM docker/sandbox-templates:shell` loads with `docker save` + `sbx template load` and runs with `create --template <tag> --pull never shell .` (Ubuntu 26.04, node 22).
- Times: create 33 s cold (built-in), 95 s first from a custom template, 5–8 s warm; `sbx exec` under 1 s. Host `docker-docklet` about 450 MB with one sandbox running.
- Network: before rules, Qwen, Anthropic and example.com all 403. After `policy allow network --sandbox <n> localhost:18000,api.anthropic.com`: Qwen reachable at `host.docker.internal:18000` (401, the same as from the host), Anthropic reachable, example.com still 403, Ajax `:8787` 403.

## Validation
Fixed after review and a real build on the Mac (2026-12-30; made in-process, approved by Matt):
- `config.rs` `deserialize_sandbox_memory`: `value[..len-1]` panics when the last character is not ASCII (`"4é"`). Use `strip_suffix`, add that case to the reject test.
- `sbx.Dockerfile`: `find -exec ln -sf "$target" {} +` fails, because the SDK installs a glibc and a musl binary. Working form: `-type f -print0 | xargs -0 -r -n1 ln -sf "$target"`.
- `sbx.Dockerfile`: drop `chown -R agent:agent /opt/cursor`; the files are already agent-owned and the line stores a second 518 MB copy.

Image build with the two Dockerfile fixes (scratch copy, OrbStack): passes. claude 2.1.355, codex 0.172.0, cursor-agent, pi 1.6.0, cargo 1.100.1, clippy, rustfmt, nextest, fallow 0.5.0 and rtk all run; no `dockerd`. 5.58 GB with the `chown` fix (6.1 GB before).

Live sandbox from that image (throwaway repo, Mac, 2026-12-30, host load 35):
- `docker save` 93 s (5.3 GB tar), `sbx template load` 41 s. Building, saving and loading needs roughly 11 GB free.
- First create 69.8 s; `sbx exec` 0.3 s. Idle memory 95 MB of 3979.
- The Slice 1 `create`, `exec`, `policy allow network` and `rm` argument shapes: all but `rm` accepted by the real CLI. Arguments after the program (`-c`, `--help`) pass through untouched and exit codes are returned.
- A missing program exits 127, not 125.
- `create` resolves `docker.io/sbx/shell:latest` on each run even with `--pull never`, so creation needs Docker Hub.
- Host hooks write: `Read-only file system`, nothing on the host. Network before rules: Anthropic, example.com and Ajax `:8787` all 403; after allowing index.crates.io, only that host opens.
- A worktree branch committed inside arrives with `git fetch sandbox-<name>`.
- Killing the sandbox's own `sleep infinity` stops it; the next `sbx exec` starts it again.
- Slice 1 checks run inside the sandbox (2 CPUs, 4g, before the fixes): `cargo fmt --check` ok; `cargo nextest run --locked -p ajax-core sbx config` 49 passed in 73 s cold; `cargo clippy --locked -p ajax-core --all-targets -- -D warnings` clean in 24 s. Peak memory 1091 MB, `target` 1.1 GB. The larger `ajax-web` build is not measured.
- `sbx rm --force` run on the throwaway sandbox; template removed after the test.
- `sbx create` also stores a `sandbox-kit-assembled:<hash>` copy with the template's image ID, and `sbx template rm <tag>` leaves it. Slice 3 must remove the assembled copies of old Ajax images too.
- After the fixes, in a container of the same image with no host mounts: `cargo fmt --check` ok; `cargo nextest run --locked -p ajax-core` 1346 passed; clippy `-D warnings` clean; `cargo check --locked --workspace --all-targets` ok; `cargo fallow check --only parse,deps,files,visibility,boundaries` ok. The `"4é"` case fails on the old code with the char-boundary panic. Not run: `npm run verify` as a whole, `rust:bylaw`, web checks.
- Slice 3 (runs 3040a585, 0d73b1ee, f25525b6, 74ade096), in the task container: `cargo nextest run -p ajax-core -p ajax-web` 3008 passed before the macOS free-space fix; `sandbox_image` 27 passed, clippy and fmt clean, file-size gate ok after it. Not run: fallow and bylaw (tools missing here), the ignored live test.
- Image tags are `ajax-sbx:<Dockerfile+client hash>-<harness hash>-<build time>`. Slice 4 picks one with `template::current_template` and starts `ensure_sbx_template`. The `.devcontainer` variant (`BASE=shell-docker`) is not built yet; slice 4 adds it.

Mac steps for slice 3 (sandbox off for this task):
1. `cargo test --locked -p ajax-web --lib builds_and_loads_the_real_image -- --ignored --nocapture` (compiles on macOS, builds, loads, second call does nothing).
2. Create a sandbox from the listed `ajax-sbx:` tag in a throwaway repo, then `sbx --no-input template rm` (no `--force`) on its `sandbox-kit-assembled` copy and on the `ajax-sbx` tag: both must be refused while the sandbox exists.
3. Run `cargo fallow check --only parse,deps,files,visibility,boundaries --fail-on-issues --locked` in a container of the built image.
4. Remove the throwaway sandbox.

Slice 3 on the Mac (2026-12-30):
- Compiles on macOS. Live test passed: first `ensure_sbx_template` 153 s (harnesses resolved to newer releases, `pi-acp` included), second 4.2 s with no build. Lowest free space 63 GB from 72, no work dir left behind. `cargo fallow check` ok in a container of the image. Bylaw still not run (not installed on the Mac or in the container).
- Wrong assumption: `sbx --no-input template rm` without `--force` refuses every image, in use or not, because it wants a confirmation. The cleanup as written removes nothing.
- `template rm --force` on both the assembled copy and the `ajax-sbx` tag of a live sandbox is safe: the sandbox kept running, and restarted after `sbx stop` and after `sbx daemon restart` with its tools and an uncommitted file intact.
- Fixed in-process (approved by Matt): `template::rm_argv` passes `--force`, and the tests require it. Live rerun: 157 s, then 4.0 s; a superseded `ajax-sbx` tag was removed, a recent tag with another Dockerfile hash was kept. `sbx sandbox_image` tests: 51 passed on macOS.
- `sbx` removes unused `sandbox-kit-assembled` copies itself (`assembled kit image gc` in `daemon.log`, seen about 5 minutes after a daemon start). Ajax's own removal is only faster.
- `sbx inspect --json <name>` gives `image` and `image_digest`; `sbx template ls --json` and `sbx ls --json` exist.

Slice 4, launch and stop (2026-12-30):
- A task with a record at `~/.config/ajax/sbx/<task key>` launches through `sbx exec`; `docker_command` checks for it first, so web, terminal and supervisor launches share it. A damaged record, missing `sbx` or failed create is an error, never a Docker or host launch. Nothing writes records yet, so every task still uses `docker run`.
- Stop kills every process tagged with that launch's `AJAX_SBX_RUN` inside the sandbox.
- Task container: ajax-core and ajax-supervisor 1518 passed, ajax-web and ajax-cli 2043 passed, clippy and fmt clean. Kill test 150/150 under parallel stress.
- Mac live test (`a_task_runs_and_stops_inside_its_sandbox`) passed: first launch 89.9 s including create, second 0.87 s. Linux, same path as the host worktree, task branch, hooks read-only, background processes gone after stop, uncommitted file kept and absent on the host. With no sandboxes `sbx ls --json` prints `[]`.
- Open: `sbx/run.rs` tests have imports unused on macOS (warning only). Still to do in slice 4: create at task creation, start `ensure_sbx_template` from the web server and on launch errors, old-run sweep after a web restart, read-only runs, the `.devcontainer` image. Agent events from the Terminal tab are dropped: today's container has no `ajax-cli`, so those hooks already do nothing there.

Network, leftover runs, removal (2026-12-30):
- Commits 11191741, e63a297d, 559f2b7b, dcc5870d. Task container: 3577 tests passed in the four crates before the live test was corrected; clippy and fmt clean.
- Both Mac live tests passed (14 s; first launch 6 s with a warm host, 90 s earlier). crates.io 200, example.com 403, Ajax `:8787` 403, a stand-in delegate server on the host reached. An old boot's run stopped and the current one kept. Removal refused for an unsaved file; after a commit the sandbox was removed and the commit is on the host under `refs/sandboxes/<name>/`.
- macOS builds warn about unused test code in `sbx/leftovers.rs`; gate it for Linux.

Sign-in (throwaway sandbox, fake values only, all removed afterwards):
- The `ajax-sbx` image on the `shell` agent gets proxy credential injection. With a stored `anthropic` or `openai` secret the proxy decrypts that host's traffic and adds the key; without one traffic passes through untouched. The value never appeared in the sandbox's environment, home or `/etc`.
- The `anthropic` service secret is sent as an API key. For a subscription use `sbx secret set-custom --host api.anthropic.com --env CLAUDE_CODE_OAUTH_TOKEN --placeholder <p> --value-stdin` with a token from `claude setup-token`. In a running sandbox the variable is not set by sbx, so the launch must pass the placeholder. Claude Code then reports `loggedIn: true, authMethod: oauth_token`.
- `claude auth login` in the sandbox also needs `claude.com`, probably `platform.claude.com`. Whether sbx keeps that login outside the sandbox is unknown; not used.
- `GH_TOKEN` in a sandbox is a placeholder from sbx, not the host token (GitHub answers 401).
- `sbx secret ls` prints parts of custom secrets: never log its output.
- Not proven: a real Claude, Codex, Cursor or Pi sign-in. Matt chose to skip the trial and assume it works. Cursor injection was not exercised, Qwen was down.

## Wiring design (2026-12-31)

- **Host folder stays as an empty anchor.** For a sandbox task Ajax makes an empty directory at the task's worktree path. The existing `exists()` checks, `current_dir` calls and tmux start folders keep working, and no task files are on the Mac. The task branch is made on the host with `git branch <branch> origin/<default>`; the prepare script fetches it into the sandbox and adds the worktree there.
- **One routing point.** `ProcessCommandRunner::run` (`adapters/process.rs`) runs every host command. If the target folder (`-C` or cwd) is in a task that has a sandbox record, the command runs through `sbx exec`. This covers git status, Diff and Check. Commands on the main checkout stay on the host.
- `git worktree list` on the main checkout does not show a sandbox task, so the drop observation and the state refresh must treat a recorded task as present.
- **Record** (`sbx::task::save`) is written at task creation when the sandbox is on, with the CPU and memory settings.
- **Drop**: call `remove_sandbox` before any other drop step; blockers go to the UI and the drop stops.
- **Per-task switch off** for a sandbox task: only when nothing would be lost. Fetch the branch, add a host worktree, then remove the sandbox and the record. Until this exists the switch must refuse for recorded tasks, because the agent would start in an empty folder.
- **Settings**: a cleaned tar goes in with `sbx cp`, then a script unpacks it and links `~/.claude` and the others to the Mac paths. MCP servers are left out, because their config holds tokens.
- **Create PR** is done by the agent inside the sandbox, so it needs `sbx secret set github` and a GitHub `origin` in the clone.

Still to check on the Mac: `sbx cp` with one tar file, Codex with `sbx secret set openai --oauth` on our image, Cursor and OpenCode placeholders, plain HTTP for the local model, `origin` in the clone, Pi installing its packages, `sbx secret ls --json` fields.

## Mac session steps (sandbox off for this task)

1. Build, load and live tests, in this worktree:
   - `cargo test --locked -p ajax-web --lib builds_and_loads_the_real_image -- --ignored --nocapture`
   - `cargo test --locked -p ajax-core --lib sbx::live_tests -- --ignored --nocapture --test-threads=1`
2. Sign-in, typed by Matt in their own terminal, never through an agent. Check scope flags with `sbx secret set-custom --help` first. `sbx secret ls` prints parts of the values.
   - `add() { read -rs v; printf %s "$v" | sbx secret set-custom --host "$1" --env "$2" --placeholder "$3" --value-stdin; unset v; }` keeps the value off the command line and out of shell history.
   - Claude: `claude setup-token`, then `add api.anthropic.com CLAUDE_CODE_OAUTH_TOKEN sk-ant-oat01-ajax-sandbox-placeholder`
   - Cursor, one entry for both hosts because an `--env` name must be unique: `read -rs v; printf %s "$v" | sbx secret set-custom --host api2.cursor.sh --host api3.cursor.sh --env CURSOR_API_KEY --placeholder ajax-sandbox-cursor-placeholder --value-stdin; unset v`
   - Pi with OpenCode: `add opencode.ai OPENCODE_API_KEY ajax-sandbox-opencode-placeholder`
   - Codex: `sbx secret set openai --oauth`
   - GitHub, for Create PR: `sbx secret set github`
   - Local model: placeholder `ajax-sandbox-local-placeholder`, host `host.docker.internal:18000`; may need `secret.allowPlaintextHTTP`. Untested.
3. Real task from the dev web app: start a task, one message in each harness, Diff, Check, drop with an unsaved file (must refuse), commit, drop again (must remove).
4. Record: hostname and kernel inside and on the Mac, hooks write, idle and peak memory, startup time.
5. Two concurrent write subagents from that task: both show the sandbox's hostname and kernel, each has its own worktree, the results apply. One read-only subagent: `touch` in the project fails.
6. After a turn with a commit, `git log <task branch>` on the Mac shows it.
7. Test in dev from the task opens the page through the published port; a second task takes the port over; stopping removes it (`sbx port ls`).
8. `ajax delegate spawn --isolation sandbox`: `sbx ls` shows a second sandbox, the result applies in the task, the second sandbox and its `ajax/delegate-*` branch are gone afterwards. With `[sandbox] browse_hosts` set, only that sandbox opens the host.
9. A repo with `.devcontainer`: the `ajax-sbx-docker` image builds, `docker run hello-world` works inside, and `/var/run/docker.sock` is not the Mac's.

State on 2026-12-31, commit after ab749782, in the task container: 3837 Rust tests, 1916 web tests, clippy, `rust:fallow` (cargo-fallow 0.5.0), web check, lint, sg, fallow and `ci:verify` pass. After the later visibility-only change: 1492 ajax-core tests, clippy and `rust:fallow`. Not run: `rust:bylaw`, web smoke tests, anything against real `sbx`.

Mac results (2026-12-31, commits up to 05335bc0, throwaway repos, no sign-ins):
- Image build and load 253 s, second call 7.6 s. Both `sbx::live_tests` pass: first launch 9.6 s, second 1.4 s.
- Two subagents at once in one sandbox: same hostname as the task and kernel Linux 7.0.14 (Mac: Darwin 25.5.0), each in its own worktree, both results applied, both worktrees removed.
- Read-only run: writes, `git` and `sudo` refused; a later normal run writes again.
- Commit fetched to the Mac in 0.2 s. Port publish: page 200, after unpublish no answer.
- `--isolation sandbox` core: second sandbox in 7-8 s, `browse_hosts` host 200, another host 403, the task itself 403 for both; result applied; sandbox, record, folder and branch gone.
- claude, codex, cursor-agent and pi start; 98 MB used idle; no Docker socket.
- Found and fixed: `sbx cp` keeps the Mac's owner and mode, so the settings archive was unreadable and no task could start; `USER` is unset in `sbx exec`; SSH GitHub addresses do not work inside.
- Linux container, no real repo mounted: 3839 tests pass, clippy clean.
- Left: sign-ins and a real chat per harness, Create PR, Test in dev (stops the dev server on 8788), the `.devcontainer` image, peak memory of a web build.
- Open: stored secrets are global, so a separate sandbox for untrusted code can use them too, GitHub included. Drop the GitHub hosts from its network list.

Dev app trial (2027-01-01, commits up to fd6b29b1, server on 8788 built from this branch):
- Task created in 0.5 s, agent up after 25-29 s with the repo's setup run inside; host folder stays empty; chat reaches Claude and gets 401 (no sign-in yet).
- Found and fixed: Terminal tab opened a Mac shell; origin/main in the clone was the Mac's old local main; `.git/info/exclude` missing, so setup links blocked every drop; drop message listed full paths.
- Drop with unsaved files refused; after a commit it goes through and the commit stays under refs/sandboxes/. sbx also leaves a ref there for the branch the Mac has checked out.
- Test in dev: built and serving on 8788 after 81 s, reachable from the network address; dropping the task frees the port. `cargo build` of ajax-cli with 2 CPUs and 4g: 73 s, peak 1456 MB.
- Test safety: two test runs sharing a scratch folder under `target/` made git switch branches in the real checkout. Scratch folders now hold a `.git` file that stops git there.
- 3856 tests pass on Linux, clippy clean.

Real chat (2027-01-02):
- Claude sign-in without a new token: `sbx secret set-custom --host api.anthropic.com --env CLAUDE_CODE_OAUTH_TOKEN --placeholder sk-ant-oat01-ajax-sandbox-placeholder --command "/usr/bin/plutil -extract claudeAiOauth.accessToken raw -o - $HOME/.claude/.credentials.json"`. It reads the login of today's Docker sandbox on each use. Keep the command inline: a helper file could be changed by an agent that can write it.
- Open: that access token lives about 8 hours and is renewed only when Claude runs in a Docker sandbox. Something must renew it before the Docker path goes.
- Claude chat answered with the sandbox's hostname. From that chat, two Claude write subagents ran at once (14 s overlap) in the same sandbox, own worktrees, results applied, parent got the group message. Peak 418 MB.
- Pi: `opencode-go.key` and `local.key` from `~/.pi/agent/auth.json`, same inline plutil form (hosts opencode.ai; host.docker.internal and localhost with `secret.allowPlaintextHTTP localhost`). Chat on local/current and a DeepSeek prompt both worked; the local model answers 401 without the stand-in.
- GitHub: `sbx secret set github --command "/opt/homebrew/bin/gh auth token"`. Inside: `gh api user`, `gh pr list`, clone and `git push --dry-run` work. Separate sandboxes do not get github.com or *.github.com.
- Decided: no renewal code for the Claude token. Docker sandboxes renew it today; after they are gone, use `claude setup-token`.
- Left: Codex and Cursor sign-in, then remove the Docker path, docs, PR split. `.devcontainer` matters only for autosnooze.
