import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const script = readFileSync(
  join(dirname(fileURLToPath(import.meta.url)), "dev-web-restart.sh"),
  "utf8",
);

test("default restart path rebuilds web then force-installs ajax-cli into the slot", () => {
  assert.match(script, /rebuild_web\(\)/);
  assert.match(script, /npm --prefix "\$source_root" run web:build/);
  assert.match(script, /touch "\$embed_rs"/);

  assert.match(
    script,
    /cargo install --path "\$SOURCE_ROOT\/crates\/ajax-cli" --locked --root "\$RUN_DIR" --force/,
  );
  assert.doesNotMatch(script, /--locked --force/);
});

test("worktree (Test in Dev) path also force-installs into the slot", () => {
  assert.match(
    script,
    /cargo install --path "\$SOURCE_ROOT\/crates\/ajax-cli" --locked --root "\$RUN_DIR" --force/,
  );
});

test("default restart uses a dedicated main worktree, not the host checkout", () => {
  assert.match(script, /AJAX_STABLE_MAIN_WORKTREE/);
  assert.match(script, /\[\[ ! -e "\$MAIN_WORKTREE\/\.git" \]\]/);
  assert.match(script, /git -C "\$REPO_ROOT" worktree add --detach/);
  assert.match(
    script,
    /git -C "\$MAIN_WORKTREE" reset --hard origin\/main/,
  );
  assert.match(script, /git -C "\$MAIN_WORKTREE" clean -fd/);
  assert.doesNotMatch(
    script,
    /git --git-dir=.*--work-tree=.*reset --hard/,
  );
  assert.doesNotMatch(script, /for-each-ref.*worktreepath.*refs\/heads\/main/);
  assert.doesNotMatch(
    script,
    /git --git-dir="\$GIT_DIR" --work-tree="\$REPO_ROOT" reset --hard/,
  );
});

test("pid files and logs stay on the host clone", () => {
  assert.match(script, /RUN_DIR="\$REPO_ROOT\/\.ajax-dev-web"/);
  assert.match(script, /PID_FILE="\$RUN_DIR/);
  assert.match(script, /LOG_FILE="\$RUN_DIR/);
});

test("stale pid file after tmux stop warns and continues", () => {
  assert.match(script, /warning: stale pid file/);
  assert.match(script, /warning: pid file .* points at non-web process/);
  assert.doesNotMatch(script, /refusing to stop pid-file process/);
});

test("failed default start restores previous dev slot binary", () => {
  assert.match(script, /mv -f "\$SLOT_BIN_PREV" "\$SLOT_BIN"/);
  assert.match(script, /Restoring previous dev slot binary/);
  assert.doesNotMatch(script, /CARGO_BIN_PREV|restore_previous_cargo_bin/);
});

test("first-time dedicated worktree reinstalls agent hooks", () => {
  assert.match(script, /\[\[ -z "\$PREV_HEAD" \]\]/);
  assert.match(script, /HOOKS_CHANGED=1/);
});

test("build and install complete before stop_tmux_session", () => {
  const installBlock = script.indexOf('if [[ "$INSTALL" -eq 1 ]]; then');
  const stopBlock = script.indexOf("stop_tmux_session");
  assert.ok(installBlock >= 0 && stopBlock > installBlock);
});

test("background mode supervises the server via launchd web service install", () => {
  assert.match(
    script,
    /"\$bin_path" --profile "\$PROFILE" web service install --host "\$HOST" --port "\$PORT"/,
  );
  assert.match(script, /LAUNCHD_LABEL="com\.ajax\.web\.\$\{PROFILE\}"/);
  assert.match(
    script,
    /SERVICE_LOG="\$HOME\/Library\/Logs\/ajax-web-\$\{PROFILE\}\.log"/,
  );
  assert.doesNotMatch(script, /tmux new-session/);
  assert.doesNotMatch(script, /tmux is required/);
});

test("launchd job is booted out before the previous pid is killed", () => {
  assert.match(
    script,
    /stop_launchd_job\(\) \{\n  launchctl bootout "gui\/\$\(id -u\)\/\$LAUNCHD_LABEL"/,
  );
  assert.match(script, /stop_tmux_session\nstop_launchd_job\nstop_pid_file\n/);
});

test("stop_tmux_session is a legacy cleanup that tolerates a missing tmux", () => {
  assert.match(
    script,
    /stop_tmux_session\(\) \{\n  if ! command -v tmux >\/dev\/null 2>&1; then\n    return 0\n  fi/,
  );
  assert.match(script, /tmux has-session -t "=\$TMUX_SESSION"/);
  assert.match(script, /tmux kill-session -t "=\$TMUX_SESSION"/);
});

test("background install runs from REPO_ROOT so the job WorkingDirectory is the repo", () => {
  assert.match(
    script,
    /\(cd "\$REPO_ROOT" && "\$bin_path" --profile "\$PROFILE" web service install --host "\$HOST" --port "\$PORT"\)/,
  );
});

test("service log is appended to, never truncated", () => {
  assert.doesNotMatch(script, /: >"\$SERVICE_LOG"/);
  assert.match(script, />>"\$SERVICE_LOG"/);
});

test("per-profile restart lock is taken with mkdir, stale-checked, and trapped", () => {
  assert.match(script, /RESTART_LOCK="\$RUN_DIR\/\$\{PROFILE\}-restart\.lock"/);
  assert.match(script, /mkdir "\$RESTART_LOCK"/);
  assert.match(script, /kill -0 "\$holder"/);
  assert.match(
    script,
    /restart already in progress for \$\{PROFILE\} \(pid \$holder\)/,
  );
  assert.match(script, /trap release_restart_lock EXIT/);
});

test("foreground exec releases the restart lock before replacing the process", () => {
  assert.match(
    script,
    /release_restart_lock\n    exec "\$bin_path"/,
  );
});

test("stable is never built from source; it installs verified CI builds", () => {
  assert.match(script, /if \[\[ "\$PROFILE" == "stable" \]\]; then\n  echo "refusing to build profile=stable from source/);
});
