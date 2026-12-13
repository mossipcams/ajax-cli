import { useEffect, useState } from "react";
import { fetchTaskRuns } from "@/shared/lib/api";
import type { DelegateRunView } from "@/shared/lib/types";
import { sessionHash } from "@/shared/lib/routes";

const POLL_MS = 5000;

interface RunVerify {
  exit?: number | null;
  timed_out?: boolean;
  tail?: string | null;
}

type RunView = Omit<DelegateRunView, "artifacts"> & {
  artifacts?: (DelegateRunView["artifacts"] & { verify?: RunVerify | null }) | null;
  access?: string | null;
  group_id?: string | null;
  node_key?: string | null;
  depends_on?: string[] | null;
};

interface RunGroup {
  groupId: string;
  rows: RunView[];
  completed: Set<string>;
  done: number;
  total: number;
  newest: number;
}

function runTone(state: DelegateRunView["state"]): string {
  switch (state) {
    case "queued":
    case "running":
      return "running";
    case "completed":
      return "idle";
    case "failed":
      return "error";
    case "cancelled":
      return "muted";
  }
}

function runLabel(state: DelegateRunView["state"]): string {
  switch (state) {
    case "queued":
      return "Queued";
    case "running":
      return "Running";
    case "completed":
      return "Done";
    case "failed":
      return "Failed";
    case "cancelled":
      return "Cancelled";
  }
}

function runTitle(run: RunView): string {
  const prompt = run.artifacts?.prompt?.trim();
  if (!prompt) return "Delegated run";
  const firstLine = prompt.split("\n")[0] ?? "";
  return firstLine.length > 60 ? firstLine.slice(0, 60) : firstLine;
}

function nodeOf(run: RunView): string {
  return run.node_key ?? run.run_id;
}

function byCreated(a: RunView, b: RunView): number {
  return a.created_unix_ms - b.created_unix_ms || a.run_id.localeCompare(b.run_id);
}

function verifyOk(verify: RunVerify): boolean {
  return !verify.timed_out && verify.exit === 0;
}

function verifyLabel(verify: RunVerify): string {
  if (verifyOk(verify)) return "verify ✓";
  return `verify ✗ ${verify.exit ?? "timeout"}`;
}

function buildGroups(runs: RunView[]): { groups: RunGroup[]; ungrouped: RunView[] } {
  const buckets = new Map<string, RunView[]>();
  const ungrouped: RunView[] = [];
  for (const run of runs) {
    const groupId = run.group_id;
    if (!groupId) {
      ungrouped.push(run);
      continue;
    }
    const bucket = buckets.get(groupId);
    if (bucket) bucket.push(run);
    else buckets.set(groupId, [run]);
  }
  const groups: RunGroup[] = [];
  for (const [groupId, members] of buckets) {
    const rows = [...members].sort(byCreated);
    const latest = new Map<string, RunView>();
    for (const run of rows) latest.set(nodeOf(run), run);
    groups.push({
      groupId,
      rows,
      completed: new Set(
        rows.filter((run) => run.state === "completed").map((run) => nodeOf(run)),
      ),
      done: [...latest.values()].filter((run) => run.state === "completed").length,
      total: latest.size,
      newest: rows.reduce((max, run) => Math.max(max, run.created_unix_ms), 0),
    });
  }
  groups.sort((a, b) => b.newest - a.newest || a.groupId.localeCompare(b.groupId));
  return { groups, ungrouped };
}

function hasActiveRun(runs: RunView[]): boolean {
  return runs.some((run) => run.state === "queued" || run.state === "running");
}

function GroupedRunRow({ run, completed }: { run: RunView; completed: Set<string> }) {
  const verify = run.artifacts?.verify;
  const waiting =
    run.state === "queued" ? (run.depends_on ?? []).filter((key) => !completed.has(key)) : [];
  return (
    <a
      className="delegated-run-row"
      data-testid="delegated-run-row"
      href={sessionHash(run.session_handle)}
    >
      <span className={`status-dot tone-${runTone(run.state)}`} aria-hidden="true" />
      <span className="delegated-run-main">
        <span className="delegated-run-title">{nodeOf(run)}</span>
        <span className="delegated-run-meta">
          {runLabel(run.state)} · {run.harness}
          {run.access === "read-only" ? (
            <>
              {" "}
              <span className="interact-pill" data-testid="delegated-run-read-only">
                read-only
              </span>
            </>
          ) : null}
          {verify ? (
            <>
              {" "}
              <span
                className={`interact-pill tone-${verifyOk(verify) ? "done" : "error"}`}
                data-testid="delegated-run-verify"
              >
                {verifyLabel(verify)}
              </span>
            </>
          ) : null}
          {waiting.length > 0 ? (
            <>
              {" "}
              <span className="interact-pill tone-attention" data-testid="delegated-run-waits">
                {`waits on ${waiting.join(", ")}`}
              </span>
            </>
          ) : null}
        </span>
      </span>
    </a>
  );
}

export default function DelegatedRuns({ handle }: { handle: string }) {
  const [runs, setRuns] = useState<RunView[] | null>(null);
  const [errored, setErrored] = useState(false);

  useEffect(() => {
    let current = true;
    let interval: ReturnType<typeof setInterval> | null = null;

    async function load() {
      try {
        const next = await fetchTaskRuns(handle);
        if (!current) return;
        setRuns(next);
        setErrored(false);
        if (hasActiveRun(next)) {
          if (!interval) {
            interval = setInterval(() => void load(), POLL_MS);
          }
        } else if (interval) {
          clearInterval(interval);
          interval = null;
        }
      } catch {
        if (current) {
          setErrored(true);
          if (interval) {
            clearInterval(interval);
            interval = null;
          }
        }
      }
    }

    setRuns(null);
    setErrored(false);
    void load();

    return () => {
      current = false;
      if (interval) clearInterval(interval);
    };
  }, [handle]);

  if (errored || runs === null || runs.length === 0) return null;

  const { groups, ungrouped } = buildGroups(runs);
  const singles = [...ungrouped].sort((a, b) => b.created_unix_ms - a.created_unix_ms);

  return (
    <section className="delegated-runs-panel" data-testid="delegated-runs">
      <h3 className="delegated-runs-heading">Delegated runs</h3>
      <p className="delegated-runs-context">
        Work this task&apos;s agent handed to child agents.
      </p>
      <div className="delegated-runs-list">
        {groups.map((group) => (
          <div
            key={group.groupId}
            className="delegated-run-group"
            data-testid="delegated-run-group"
            data-group-id={group.groupId}
          >
            <div className="delegated-run-group-header" data-testid="delegated-run-group-header">
              <span className="delegated-run-group-id">{group.groupId}</span>
              {" · "}
              <span className="delegated-run-meta">
                {`${group.done} of ${group.total} done`}
              </span>
            </div>
            {group.rows.map((run) => (
              <GroupedRunRow key={run.run_id} run={run} completed={group.completed} />
            ))}
          </div>
        ))}
        {singles.map((run) => (
          <a
            key={run.run_id}
            className="delegated-run-row"
            data-testid="delegated-run-row"
            href={sessionHash(run.session_handle)}
          >
            <span className={`status-dot tone-${runTone(run.state)}`} aria-hidden="true" />
            <span className="delegated-run-main">
              <span className="delegated-run-title">{runTitle(run)}</span>
              <span className="delegated-run-meta">
                {runLabel(run.state)} · {run.harness}
              </span>
            </span>
          </a>
        ))}
      </div>
    </section>
  );
}
