#!/usr/bin/env python3
"""ajax delegate -- agent-facing client for Ajax delegate-run endpoints.

Usage:
  ajax delegate spawn [--harness H] [--model M] (--prompt TEXT | --prompt-file PATH)
                     [--scope PATH]... [--routing JSON] [--report PATH]
                     [--access {read-only,write}] [--isolation {shared,worktree,sandbox}]
                     [--budget SECONDS] [--group G] [--kind K] [--review RUN]
                     [--wait] [--timeout SECONDS] [--message-out PATH] [--full]
  ajax delegate retry RUN (--prompt TEXT | --prompt-file PATH) [--model M]
                     [--wait] [--timeout SECONDS] [--message-out PATH] [--full]
  ajax delegate status RUN [--full]
  ajax delegate wait RUN [--timeout SECONDS] [--message-out PATH] [--full]
  ajax delegate cancel RUN [--full]
  ajax delegate apply RUN [--allow-out-of-scope] [--full]
  ajax delegate discard RUN [--full]
  ajax delegate list [--full]
  ajax delegate routes
  ajax delegate group open [--title T] [--id G] [--full]
  ajax delegate group status G [--full]
  ajax delegate group cancel G [--full]
  ajax delegate group close G [--full]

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
    if args.group is not None:
        body["group"] = args.group
    if getattr(args, "kind", None) is not None:
        body["kind"] = args.kind
    if getattr(args, "review", None) is not None:
        body["review"] = args.review
    return body

def build_retry(args):
    body = {"run_id": args.run,
            "prompt": read_text(args.prompt, args.prompt_file)}
    if getattr(args, "model", None) is not None:
        body["model"] = args.model
    return body

def compact(run):
    if not isinstance(run, dict):
        return {}
    out = {}
    if run.get("run_id") is not None:
        out["run_id"] = run["run_id"]
    if run.get("state") is not None:
        out["state"] = run["state"]
    for key in ("session_handle", "kind", "harness", "model", "isolation",
                "group_id", "route_reason", "attempts", "retry_of",
                "apply_state", "base_commit"):
        value = run.get(key)
        if value:
            out[key] = value
    art = run.get("artifacts")
    if isinstance(art, dict):
        for key in ("report", "problems", "not_seeded", "apply", "error"):
            value = art.get(key)
            if value:
                out[key] = value
        files = art.get("files")
        if files:
            if len(files) > 40:
                files = list(files[:40]) + ["... %d more" % (len(files) - 40)]
            out["files"] = files
        message = art.get("message")
        if message and not art.get("report"):
            out["message"] = ("..." + message[-2000:] if len(message) > 2000
                               else message)
    return out

def compact_group(response):
    if not isinstance(response, dict):
        return response
    out = {}
    for key in ("group", "counts"):
        if key in response:
            out[key] = response[key]
    if "runs" in response:
        out["runs"] = [compact(run) for run in response.get("runs") or []]
    return out if out else response

def terminal_exit(state):
    return 0 if state == "completed" else 1
def apply_exit(run):
    return 0 if run.get("apply_state") == "applied" else 1

def write_message(run, path):
    art = run.get("artifacts") or {}
    message = "\n\n".join(part for part in (art.get("message"), art.get("error")) if part)
    with open(path, "w") as handle:
        handle.write(message)

def emit(key, response, full=False):
    value = response.get(key)
    if full:
        print(json.dumps(value))
    elif key == "runs":
        print(json.dumps([compact(run) for run in value or []]))
    else:
        print(json.dumps(compact(value or {})))

def wait_once(url, token, run_id, message_out=None):
    response = call(url, token, "wait", {"run_id": run_id, "timeout_seconds": 25})
    run = response.get("run") or {}
    if run.get("state") in TERMINAL_STATES and message_out:
        write_message(run, message_out)
    return run

def loop_wait(url, token, run_id, timeout, message_out=None, full=False):
    deadline = time.monotonic() + timeout if timeout else None
    last_run = {}
    while True:
        try:
            run = wait_once(url, token, run_id, message_out)
        except SystemExit as exc:
            if exc.code != 3:
                raise
            run = {}
        if run:
            last_run = run
        state = run.get("state")
        if state in TERMINAL_STATES:
            emit("run", {"run" : last_run}, full=full)
            return terminal_exit(state)
        if deadline is not None and time.monotonic() >= deadline:
            emit("run", {"run": last_run}, full=full)
            return 124
        time.sleep(2 if not run else 1)


def build_parser():
    parser = argparse.ArgumentParser(prog="ajax delegate")
    sub = parser.add_subparsers(dest="verb", required=True)
    spawn = sub.add_parser("spawn")
    spawn.add_argument("--harness", default=None,
                       choices=["claude", "codex", "cursor", "pi"])
    spawn.add_argument("--model")
    group = spawn.add_mutually_exclusive_group(required=True)
    group.add_argument("--prompt")
    group.add_argument("--prompt-file")
    spawn.add_argument("--scope", action="append", default=[])
    spawn.add_argument("--routing")
    spawn.add_argument("--report")
    spawn.add_argument("--access", choices=["read-only", "write"])
    spawn.add_argument("--isolation", choices=["shared", "worktree", "sandbox"])
    spawn.add_argument("--budget", type=int)
    spawn.add_argument("--group")
    spawn.add_argument("--kind", choices=["investigate", "research", "implement", "test", "review"])
    spawn.add_argument("--review")
    spawn.add_argument("--wait", action="store_true")
    spawn.add_argument("--timeout", type=float)
    spawn.add_argument("--message-out")
    spawn.add_argument("--full", action="store_true")
    retry = sub.add_parser("retry")
    retry.add_argument("run")
    rgroup = retry.add_mutually_exclusive_group(required=True)
    rgroup.add_argument("--prompt")
    rgroup.add_argument("--prompt-file")
    retry.add_argument("--model")
    retry.add_argument("--wait", action="store_true")
    retry.add_argument("--timeout", type=float)
    retry.add_argument("--message-out")
    retry.add_argument("--full", action="store_true")
    for verb in ("status", "cancel"):
        p = sub.add_parser(verb)
        p.add_argument("run")
        p.add_argument("--full", action="store_true")
    apply_parser = sub.add_parser("apply")
    apply_parser.add_argument("run")
    apply_parser.add_argument("--allow-out-of-scope", action="store_true")
    apply_parser.add_argument("--full", action="store_true")
    discard = sub.add_parser("discard")
    discard.add_argument("run")
    discard.add_argument("--full", action="store_true")
    wait = sub.add_parser("wait")
    wait.add_argument("run")
    wait.add_argument("--timeout", type=float)
    wait.add_argument("--message-out")
    wait.add_argument("--full", action="store_true")
    send = sub.add_parser("send")
    send.add_argument("run")
    sgroup = send.add_mutually_exclusive_group(required=True)
    sgroup.add_argument("--text")
    sgroup.add_argument("--text-file")
    list_parser = sub.add_parser("list")
    list_parser.add_argument("--full", action="store_true")
    sub.add_parser("routes")
    group_parser = sub.add_parser("group")
    group_actions = group_parser.add_subparsers(dest="action", required=True)
    gopen = group_actions.add_parser("open")
    gopen.add_argument("--title")
    gopen.add_argument("--id")
    gopen.add_argument("--full", action="store_true")
    for action in ("status", "cancel", "close"):
        p = group_actions.add_parser(action)
        p.add_argument("group")
        p.add_argument("--full", action="store_true")
    return parser

def handle_started(url, token, response, args):
    if args.wait:
        run_id = (response.get("run") or {}).get("run_id")
        if not run_id:
            sys.stderr.write(json.dumps(response) + "\n")
            return 1
        return loop_wait(url, token, run_id, args.timeout, args.message_out, full=args.full)
    emit("run", response, full=args.full)
    return 0

def main(argv):
    if not argv or argv[0] != "delegate":
        sys.stderr.write((__doc__ or "").strip() + "\n")
        return 2
    args = build_parser().parse_args(argv[1:])
    url, token = env_or_exit()
    if args.verb == "spawn":
        return handle_started(url, token, call(url, token, "spawn", build_spawn(args)), args)
    if args.verb == "retry":
        return handle_started(url, token, call(url, token, "retry", build_retry(args)), args)
    if args.verb in ("status", "cancel"):
        emit("run", call(url, token, args.verb, {"run_id": args.run}), full=args.full)
        return 0
    if args.verb == "wait":
        return loop_wait(url, token, args.run, args.timeout, args.message_out, full=args.full)
    if args.verb == "apply":
        body = {"run_id": args.run}
        if args.allow_out_of_scope:
            body["allow_out_of_scope"] = True
        response = call(url, token, "apply", body)
        emit("run", response, full=args.full)
        return apply_exit(response.get("run") or {})
    if args.verb == "discard":
        emit("run", call(url, token, "discard", {"run_id": args.run}), full=args.full)
        return 0
    if args.verb == "routes":
        print(json.dumps(call(url, token, "routes", {})))
        return 0
    if args.verb == "send":
        body = {"run_id": args.run, "text": read_text(args.text, args.text_file)}
        emit("run", call(url, token, "send", body))
        return 0
    if args.verb == "group":
        body = {}
        if args.action == "open":
            if args.title is not None:
                body["title"] = args.title
            if args.id is not None:
                body["group_id"] = args.id
        else:
            body["group_id"] = args.group
        response = call(url, token, "group/" + args.action, body)
        print(json.dumps(response if args.full else compact_group(response)))
        return 0
    emit("runs", call(url, token, "list", {}), full=args.full)
    return 0

def self_test():
    assert build_parser().parse_args(["spawn", "--prompt", "hi"]).harness is None
    args = argparse.Namespace(harness=None, model=None, prompt="hi",
                              prompt_file=None, scope=["a", "b"],
                              routing=None, report="/r.json", access=None,
                              budget=None, group=None, isolation=None, kind=None, review=None)
    body = build_spawn(args)
    assert (body["model"], body["prompt"], body["scope"],
            body["routing"]) == ("auto", "hi", ["a", "b"], {})
    assert body["harness"] is None and "kind" not in body and "review" not in body
    args.kind = "implement"; args.review = "r1"
    body = build_spawn(args)
    assert body["kind"] == "implement" and body["review"] == "r1"
    args.kind = args.review = None
    args = argparse.Namespace(harness="codex", model="m1", prompt=None,
                              prompt_file=None, scope=None,
                              routing='{"k": 1}', report=None, access=None,
                              budget=None, group=None, isolation=None, kind=None, review=None)
    body = build_spawn(args)
    assert body["model"] == "m1" and body["routing"] == {"k": 1}
    assert body["scope"] == []
    assert "isolation" not in body
    args.isolation = "worktree"
    assert build_spawn(args)["isolation"] == "worktree"
    args.isolation = "sandbox"
    assert build_spawn(args)["isolation"] == "sandbox"
    args.isolation = None
    args.group = "g1"
    body = build_spawn(args)
    assert body["group"] == "g1"
    retry_args = argparse.Namespace(run="ab12", prompt="again", prompt_file=None, model=None)
    assert build_retry(retry_args) == {"run_id": "ab12", "prompt": "again"}
    retry_args.model = "m2"
    assert build_retry(retry_args) == {"run_id": "ab12", "prompt": "again", "model": "m2"}
    compacted = compact({"run_id": "ab12", "state": "failed", "prompt": "secret", "kind": "test", "artifacts": {"problems": ["p"], "message": "m", "error": "e"}})
    assert "prompt" not in compacted and compacted["problems"] == ["p"] and compacted["message"] == "m"
    long_msg = "x" * 2500
    assert compact({"run_id": "r", "state": "completed", "artifacts": {"message": long_msg}})["message"] == "..." + long_msg[-2000:]
    reported = compact({"run_id": "r", "state": "completed", "artifacts": {"message": "m", "report": {"status": "ok"}}})
    assert "message" not in reported and reported["report"] == {"status": "ok"}
    many = compact({"run_id": "r", "state": "completed", "artifacts": {"files": [str(i) for i in range(45)]}})
    assert len(many["files"]) == 41 and many["files"][-1] == "... 5 more"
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
        if verb.startswith("group/"):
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
    write_message({"artifacts": {"message": "partial", "error": "boom"}}, out)
    with open(out) as handle:
        assert handle.read() == "partial\n\nboom"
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
                         "--id", "g1"]) == 0
            assert main(["delegate", "group", "status", "g1"]) == 0
            assert main(["delegate", "group", "cancel", "g1"]) == 0
            assert main(["delegate", "group", "close", "g1"]) == 0
    finally:
        globals()["call"] = saved_call
        os.environ["AJAX_DELEGATE_URL"] = saved_env[0] or ""
        os.environ["AJAX_DELEGATE_TOKEN"] = saved_env[1] or ""
    assert calls == [("group/open", {"title": "T", "group_id": "g1"}),
                     ("group/status", {"group_id": "g1"}),
                     ("group/cancel", {"group_id": "g1"}),
                     ("group/close", {"group_id": "g1"})]
    assert json.loads(printed.getvalue().splitlines()[0])["group"]["group_id"] == "g1"
    assert len(printed.getvalue().splitlines()) == 4
    new_calls = []
    wait_seq = [{"run": {"run_id": "ab12", "state": "running", "prompt": "secret"}}, {"run": {"run_id": "ab12", "state": "running", "prompt": "secret"}}, {"run": {"run_id": "ab12", "state": "completed", "prompt": "secret", "artifacts": {"message": "done"}}}]
    def fake_new(url, token, verb, body):
        new_calls.append((verb, body))
        if verb == "wait":
            return wait_seq.pop(0)
        if verb == "routes":
            return {"routes": [{"harness": "pi"}]}
        if verb == "list":
            return {"runs": [{"run_id": "ab12", "state": "running", "prompt": "secret"}]}
        if verb.startswith("group/"):
            return {"ok": True, "group": {"group_id": "g1"}, "runs": [{"run_id": "ab12", "state": "running", "prompt": "secret"}], "counts": {"active": 1}}
        return {"run": {"run_id": "ab12", "state": "running", "prompt": "secret", "artifacts": {"message": "hi"}}}
    globals()["call"] = fake_new
    os.environ["AJAX_DELEGATE_URL"] = "http://127.0.0.1:1"
    os.environ["AJAX_DELEGATE_TOKEN"] = "t"
    saved_sleep2 = time.sleep
    time.sleep = lambda s: None
    try:
        printed2 = io.StringIO()
        with contextlib.redirect_stdout(printed2):
            assert main(["delegate", "spawn", "--kind", "research", "--prompt", "hi"]) == 0
            assert main(["delegate", "spawn", "--prompt", "hi"]) == 0
            assert main(["delegate", "retry", "ab12", "--prompt", "again"]) == 0
            assert main(["delegate", "retry", "ab12", "--prompt", "again", "--model", "m2", "--wait"]) == 0
            assert main(["delegate", "discard", "ab12"]) == 0
            assert main(["delegate", "routes"]) == 0
            assert main(["delegate", "status", "ab12", "--full"]) == 0
            assert main(["delegate", "list"]) == 0
            assert main(["delegate", "group", "status", "g1"]) == 0
            assert main(["delegate", "group", "status", "g1", "--full"]) == 0
        lines = printed2.getvalue().splitlines()
        assert new_calls[0][0] == "spawn" and new_calls[0][1]["harness"] is None and new_calls[0][1]["kind"] == "research" and "review" not in new_calls[0][1]
        assert "kind" not in new_calls[1][1] and "review" not in new_calls[1][1]
        assert new_calls[2] == ("retry", {"run_id": "ab12", "prompt": "again"})
        assert new_calls[3] == ("retry", {"run_id": "ab12", "prompt": "again", "model": "m2"})
        assert new_calls[7] == ("discard", {"run_id": "ab12"})
        assert new_calls[8] == ("routes", {})
        assert "secret" not in lines[0] and "secret" not in lines[1]
        assert json.loads(lines[6])["prompt"] == "secret"
        assert json.loads(lines[7]) == [{"run_id": "ab12", "state": "running"}]
        assert json.loads(lines[8])["counts"] == {"active": 1} and "secret" not in lines[8]
        assert json.loads(lines[9])["ok"] is True
        printed5 = io.StringIO()
        with contextlib.redirect_stdout(printed5):
            assert main(["delegate", "apply", "ab12", "--allow-out-of-scope"]) == 1
        assert new_calls[-1] == ("apply", {"run_id": "ab12", "allow_out_of_scope": True})
        wait_seq = [{"run": {"run_id": "ab12", "state": "running", "prompt": "secret"}}, {"run": {"run_id": "ab12", "state": "running", "prompt": "secret"}}, {"run": {"run_id": "ab12", "state": "completed", "prompt": "secret", "artifacts": {"message": "done"}}}]
        printed3 = io.StringIO()
        with contextlib.redirect_stdout(printed3):
            assert loop_wait("http://127.0.0.1:1", "t", "ab12", None) == 0
        assert len(printed3.getvalue().splitlines()) == 1 and "secret" not in printed3.getvalue()
        wait_seq = [{"run": {"run_id": "ab12", "state": "completed", "prompt": "secret"}}]
        printed4 = io.StringIO()
        with contextlib.redirect_stdout(printed4):
            assert loop_wait("http://127.0.0.1:1", "t", "ab12", None, full=True) == 0
        assert json.loads(printed4.getvalue())["prompt"] == "secret"
    finally:
        time.sleep = saved_sleep2
        globals()["call"] = saved_call
        os.environ["AJAX_DELEGATE_URL"] = saved_env[0] or ""
        os.environ["AJAX_DELEGATE_TOKEN"] = saved_env[1] or ""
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