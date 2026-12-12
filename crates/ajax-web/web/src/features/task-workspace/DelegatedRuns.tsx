import { useEffect, useState } from "react";
import { fetchTaskRuns } from "@/shared/lib/api";
import type { DelegateRunView } from "@/shared/lib/types";
import { sessionHash } from "@/shared/lib/routes";

const POLL_MS = 5000;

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

function runTitle(run: DelegateRunView): string {
  const prompt = run.artifacts?.prompt?.trim();
  if (!prompt) return "Delegated run";
  const firstLine = prompt.split("\n")[0] ?? "";
  return firstLine.length > 60 ? firstLine.slice(0, 60) : firstLine;
}

function hasActiveRun(runs: DelegateRunView[]): boolean {
  return runs.some((run) => run.state === "queued" || run.state === "running");
}

export default function DelegatedRuns({ handle }: { handle: string }) {
  const [runs, setRuns] = useState<DelegateRunView[] | null>(null);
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

  const sorted = [...runs].sort((a, b) => b.created_unix_ms - a.created_unix_ms);

  return (
    <section className="delegated-runs-panel" data-testid="delegated-runs">
      <h3 className="delegated-runs-heading">Delegated runs</h3>
      <p className="delegated-runs-context">
        Work this task&apos;s agent handed to child agents.
      </p>
      <div className="delegated-runs-list">
        {sorted.map((run) => (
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