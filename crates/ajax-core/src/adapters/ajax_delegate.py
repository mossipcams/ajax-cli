#!/usr/bin/env python3
"""ajax delegate -- agent-facing client for Ajax delegate-run endpoints.

Usage:
  ajax delegate spawn --harness H [--model M] (--prompt TEXT | --prompt-file PATH)
                      [--scope PATH]... [--routing JSON] [--report PATH]
                      [--access {read-only,write}] [--isolation {shared,worktree}]
                      [--budget SECONDS]
                      [--resource NAME]...
                      [--group G [--node K] [--after K]...]
                      [--wait] [--timeout SECONDS] [--message-out PATH]
  ajax delegate status RUN
  ajax delegate wait RUN [--timeout SECONDS] [--message-out PATH]
  ajax delegate cancel RUN
  ajax delegate apply RUN
  ajax delegate list
  ajax delegate group open [--title T] [--id G] [--budget S] [--max-attempts N]
  ajax delegate group status G
  ajax delegate group cancel G
  ajax delegate group close G
  ajax delegate fail-node G K

Environment: AJAX_DELEGATE_URL, AJAX_DELEGATE_TOKEN.
Exit codes: 0 completed (apply: applied), 1 failed/cancelled, conflict or HTTP
error, 3 not inside Ajax or channel unreachable before a run exists (callers
fall back); while waiting, an unreachable channel is retried until --timeout.
124 timed out.
"""
import argparse
import contextlib
import io
import json
import os
import sys
import time
import urllib.error
import urllib.request

TERMINAL_STATES = ("completed", "failed", "cancelled")

def env_or_exit():
    url = os.environ.get("AJAX_DELEGATE_URL")
    token = os.environ.get("AJAX_DELEGATE_TOKEN")
    if not url or not token:
        sys.stderr.write("ajax delegate: not running inside an Ajax task (AJAX_DELEGATE_TOKEN unset)\n")
        sys.exit(3)
    return url.rstrip("/"), token

def call(url, token, verb, body):
    req = urllib.request.Request(
        url + "/api/delegate/" + verb, data=json.dumps(body).encode(),
        headers={"Authorization": "Bearer " + token,
                 "content-type": "application/json"}, method="POST")
    try:
        with urllib.request.urlopen(req) as resp:
            return json.loads(resp.read().decode())
    except urllib.error.HTTPError as exc:
        try:
            detail = json.loads(exc.read().decode()).get("error")
        except Exception:
            detail = None
        sys.stderr.write("ajax delegate: %s\n" % (detail or exc.code))
        sys.exit(1)
    except (urllib.error.URLError, OSError) as exc:
        reason = getattr(exc, "reason", exc)
        sys.stderr.write("ajax delegate: Ajax delegate channel unreachable (%s)\n" % reason)
        sys.exit(3)

def read_text(value, file_path):
    if file_path is not None:
        with open(file_path) as handle:
            return handle.read()
    return value

def build_spawn(args):
    body = {"harness": args.harness, "model": args.model or "auto",
            "prompt": read_text(args.prompt, args.prompt_file),
            "scope": args.scope or [],
            "routing": json.loads(args.routing) if args.routing else {},
            "report_path": args.report}
    if args.access is not None:
        body["access"] = args.access
    if args.isolation is not None:
        body["isolation"] = args.isolation
    if args.budget is not None:
        body["budget_seconds"] = args.budget
    if args.resource:
        body["resources"] = args.resource
    if args.verify is not None:
        body["verify"] = args.verify
    if args.group is not None:
        body["group"] = args.group
    if args.node is not None:
        body["node"] = args.node
    if args.after:
        body["after"] = args.after
    return body

def terminal_exit(state):
    return 0 if state == "completed" else 1
def apply_exit(run):
    return 0 if run.get("apply_state") == "applied" else 1

def write_message(run, path):
    art = run.get("artifacts") or {}
    message = art["message"] if art.get("message") is not None else (
        art["error"] if art.get("error") is not None else "")
    with open(path, "w") as handle:
        handle.write(message)

def emit(key, response):
    print(json.dumps(response.get(key)))

def wait_once(url, token, run_id, message_out=None):
    response = call(url, token, "wait", {"run_id": run_id, "timeout_seconds": 25})
    run = response.get("run") or {}
    if run.get("state") in TERMINAL_STATES and message_out:
        write_message(run, message_out)
    emit("run", response)
    return run

def loop_wait(url, token, run_id, timeout, message_out=None):
    deadline = time.monotonic() + timeout if timeout else None
    while True:
        try:
            run = wait_once(url, token, run_id, message_out)
        except SystemExit as exc:  # unreachable: retry; HTTP errors keep 1
            if exc.code != 3:
                raise
            run = {}
        state = run.get("state")
        if state in TERMINAL_STATES:
            return terminal_exit(state)
        if deadline is not None and time.monotonic() >= deadline:
            return 124
        time.sleep(2 if not run else 1)

def build_parser():
    parser = argparse.ArgumentParser(prog="ajax delegate")
    sub = parser.add_subparsers(dest="verb", required=True)
    spawn = sub.add_parser("spawn")
    spawn.add_argument("--harness", required=True,
                       choices=["claude", "codex", "cursor", "pi"])
    spawn.add_argument("--model")
    group = spawn.add_mutually_exclusive_group(required=True)
    group.add_argument("--prompt")
    group.add_argument("--prompt-file")
    spawn.add_argument("--scope", action="append", default=[])
    spawn.add_argument("--routing")
    spawn.add_argument("--report")
    spawn.add_argument("--access", choices=["read-only", "write"])
    spawn.add_argument("--isolation", choices=["shared", "worktree"])
    spawn.add_argument("--budget", type=int)
    spawn.add_argument("--resource", action="append")
    spawn.add_argument("--verify")
    spawn.add_argument("--group")
    spawn.add_argument("--node")
    spawn.add_argument("--after", action="append")
    spawn.add_argument("--wait", action="store_true")
    spawn.add_argument("--timeout", type=float)
    spawn.add_argument("--message-out")
    for verb in ("status", "cancel", "apply"):
        sub.add_parser(verb).add_argument("run")
    wait = sub.add_parser("wait")
    wait.add_argument("run")
    wait.add_argument("--timeout", type=float)
    wait.add_argument("--message-out")
    send = sub.add_parser("send")
    send.add_argument("run")
    sgroup = send.add_mutually_exclusive_group(required=True)
    sgroup.add_argument("--text")
    sgroup.add_argument("--text-file")
    sub.add_parser("list")
    group_parser = sub.add_parser("group")
    group_actions = group_parser.add_subparsers(dest="action", required=True)
    gopen = group_actions.add_parser("open")
    gopen.add_argument("--title")
    gopen.add_argument("--id")
    gopen.add_argument("--budget", type=int)
    gopen.add_argument("--max-attempts", type=int, dest="max_attempts")
    for action in ("status", "cancel", "close"):
        group_actions.add_parser(action).add_argument("group")
    fail = sub.add_parser("fail-node")
    fail.add_argument("group")
    fail.add_argument("node")
    return parser

def main(argv):
    if not argv or argv[0] != "delegate":
        sys.stderr.write((__doc__ or "").strip() + "\n")
        return 2
    args = build_parser().parse_args(argv[1:])
    url, token = env_or_exit()
    if args.verb == "spawn":
        response = call(url, token, "spawn", build_spawn(args))
        if args.wait:
            run_id = (response.get("run") or {}).get("run_id")
            if not run_id:
                sys.stderr.write(json.dumps(response) + "\n")
                return 1
            return loop_wait(url, token, run_id, args.timeout, args.message_out)
        emit("run", response)
        return 0
    if args.verb in ("status", "cancel"):
        emit("run", call(url, token, args.verb, {"run_id": args.run}))
        return 0
    if args.verb == "wait":
        return loop_wait(url, token, args.run, args.timeout, args.message_out)
    if args.verb == "apply":
        response = call(url, token, "apply", {"run_id": args.run})
        emit("run", response)
        return apply_exit(response.get("run") or {})
    if args.verb == "send":
        body = {"run_id": args.run, "text": read_text(args.text,
                                                      args.text_file)}
        emit("run", call(url, token, "send", body))
        return 0
    if args.verb == "group":
        body = {}
        if args.action == "open":
            if args.title is not None:
                body["title"] = args.title
            if args.id is not None:
                body["group_id"] = args.id
            if args.budget is not None:
                body["budget_seconds"] = args.budget
            if args.max_attempts is not None:
                body["max_attempts"] = args.max_attempts
        else:
            body["group_id"] = args.group
        print(json.dumps(call(url, token, "group/" + args.action, body)))
        return 0
    if args.verb == "fail-node":
        body = {"group_id": args.group, "node_key": args.node}
        print(json.dumps(call(url, token, "fail-node", body)))
        return 0
    emit("runs", call(url, token, "list", {}))
    return 0

def self_test():
    args = argparse.Namespace(harness="pi", model=None, prompt="hi",
                              prompt_file=None, scope=["a", "b"],
                              routing=None, report="/r.json", access=None,
                              budget=None, resource=None, verify=None,
                              group=None, node=None, after=None, isolation=None)
    body = build_spawn(args)
    assert (body["model"], body["prompt"], body["scope"],
            body["routing"]) == ("auto", "hi", ["a", "b"], {})
    args = argparse.Namespace(harness="codex", model="m1", prompt=None,
                              prompt_file=None, scope=None,
                              routing='{"k": 1}', report=None, access=None,
                              budget=None, resource=None, verify="make test",
                              group=None, node=None, after=None, isolation=None)
    body = build_spawn(args)
    assert body["model"] == "m1" and body["routing"] == {"k": 1}
    assert body["scope"] == []
    assert body["verify"] == "make test"
    assert "isolation" not in body
    args.isolation = "worktree"
    assert build_spawn(args)["isolation"] == "worktree"
    args.isolation = None
    args.group, args.node, args.after = "g1", "b", ["a"]
    body = build_spawn(args)
    assert (body["group"], body["node"], body["after"]) == ("g1", "b", ["a"])
    assert terminal_exit("completed") == 0
    assert terminal_exit("failed") == 1 and terminal_exit("cancelled") == 1
    assert apply_exit({"apply_state": "applied"}) == 0
    assert apply_exit({"apply_state": "conflict"}) == 1
    assert apply_exit({}) == 1
    saved_call = globals()["call"]
    saved_env = (os.environ.get("AJAX_DELEGATE_URL"), os.environ.get("AJAX_DELEGATE_TOKEN"))
    os.environ["AJAX_DELEGATE_URL"] = "http://127.0.0.1:1"
    os.environ["AJAX_DELEGATE_TOKEN"] = "t"
    calls, out = [], ".ajax-delegate-selftest.out"
    def fake(url, token, verb, body):
        calls.append((verb, body))
        if verb == "spawn":
            return {"run": {"run_id": "ab12", "state": "running"}}
        if verb.startswith("group/") or verb == "fail-node":
            return {"ok": True, "group": {"group_id": "g1", "state": "open"},
                    "runs": [], "counts": {"active": 0}}
        return {"run": {"run_id": "ab12", "state": "completed",
                        "artifacts": {"message": "done"}}}
    globals()["call"] = fake
    try:
        code = main(["delegate", "spawn", "--harness", "pi", "--prompt",
                     "hi", "--wait", "--message-out", out])
    finally:
        globals()["call"] = saved_call
        os.environ["AJAX_DELEGATE_URL"] = saved_env[0] or ""
        os.environ["AJAX_DELEGATE_TOKEN"] = saved_env[1] or ""
    assert code == 0 and calls[-1][0] == "wait"
    assert calls[-1][1]["run_id"] == "ab12"
    with open(out) as handle:
        assert handle.read() == "done"
    os.remove(out)
    apply_calls, apply_state = [], {"value": "applied"}
    def fake_apply(url, token, verb, body):
        apply_calls.append((verb, body))
        return {"run": {"run_id": "ab12", "apply_state": apply_state["value"]}}
    globals()["call"] = fake_apply
    os.environ["AJAX_DELEGATE_URL"] = "http://127.0.0.1:1"
    os.environ["AJAX_DELEGATE_TOKEN"] = "t"
    saved_stdout = sys.stdout
    sys.stdout = open(os.devnull, "w")
    try:
        assert main(["delegate", "apply", "ab12"]) == 0
        apply_state["value"] = "conflict"
        assert main(["delegate", "apply", "ab12"]) == 1
    finally:
        sys.stdout.close()
        sys.stdout = saved_stdout
        globals()["call"] = saved_call
    assert apply_calls == [("apply", {"run_id": "ab12"})] * 2
    calls.clear()
    globals()["call"] = fake
    os.environ["AJAX_DELEGATE_URL"] = "http://127.0.0.1:1"
    os.environ["AJAX_DELEGATE_TOKEN"] = "t"
    printed = io.StringIO()
    try:
        with contextlib.redirect_stdout(printed):
            assert main(["delegate", "group", "open", "--title", "T",
                         "--id", "g1", "--budget", "60",
                         "--max-attempts", "2"]) == 0
            assert main(["delegate", "group", "status", "g1"]) == 0
            assert main(["delegate", "group", "cancel", "g1"]) == 0
            assert main(["delegate", "group", "close", "g1"]) == 0
            assert main(["delegate", "fail-node", "g1", "a"]) == 0
    finally:
        globals()["call"] = saved_call
        os.environ["AJAX_DELEGATE_URL"] = saved_env[0] or ""
        os.environ["AJAX_DELEGATE_TOKEN"] = saved_env[1] or ""
    assert calls == [("group/open", {"title": "T", "group_id": "g1",
                                   "budget_seconds": 60, "max_attempts": 2}),
                     ("group/status", {"group_id": "g1"}),
                     ("group/cancel", {"group_id": "g1"}),
                     ("group/close", {"group_id": "g1"}),
                     ("fail-node", {"group_id": "g1", "node_key": "a"})]
    assert json.loads(printed.getvalue().splitlines()[0])["group"]["group_id"] == "g1"
    assert len(printed.getvalue().splitlines()) == 5
    os.environ["AJAX_DELEGATE_URL"] = "http://127.0.0.1:9"
    os.environ["AJAX_DELEGATE_TOKEN"] = "t"
    try:
        main(["delegate", "list"])
        raise AssertionError("expected SystemExit(3)")
    except SystemExit as exc:
        assert exc.code == 3
    saved_sleep, saved_mono = time.sleep, time.monotonic
    clock = [0.0]
    time.monotonic = lambda: clock[0]
    time.sleep = lambda s: clock.__setitem__(0, clock[0] + float(s))
    try:
        assert loop_wait("http://127.0.0.1:9", "t", "ab12", 3.0) == 124
    finally:
        time.sleep, time.monotonic = saved_sleep, saved_mono
    print("ok")
    return 0

if __name__ == "__main__":
    sys.exit(self_test() if sys.argv[1:2] == ["--self-test"]
             else main(sys.argv[1:]))