import { SwarmNodeBar } from "./SwarmStrip";
import {
  buildSwarmView,
  failureDetailIndex,
  swarmSummaryLine,
  type SwarmGroupView,
  type SwarmNodeView,
} from "./swarmView";
import { refreshTaskRuns, useTaskRuns } from "./useTaskRuns";
import { useEffect, useState } from "react";
import { applyTaskRun, cancelTaskRun, fetchFinishedTaskRuns, type TaskRunView } from "@/shared/lib/api";

function RunRow({ node, run, handle }: { node: SwarmNodeView; run?: TaskRunView; handle: string }) {
  const [confirmingCancel, setConfirmingCancel] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const failure = failureDetailIndex(node.detail);
  const stateTone = node.tone === "error" ? ` tone-${node.tone}` : "";
  const canCancel = run?.state === "queued" || run?.state === "running";
  const canApply =
    run?.state === "completed" &&
    (run.isolation === "worktree" || run.isolation === "sandbox") &&
    run.access !== "read-only" &&
    (run.apply_state === "pending" || run.apply_state === "conflict" || run.apply_state == null);
  const conflictFiles = run?.artifacts?.apply?.conflict_files ?? [];
  async function handleCancel() {
    if (!run) return;
    if (!confirmingCancel) {
      setConfirmingCancel(true);
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await cancelTaskRun(handle, run.run_id);
      setConfirmingCancel(false);
      refreshTaskRuns(handle);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not cancel run");
      setConfirmingCancel(false);
    } finally {
      setBusy(false);
    }
  }
  async function handleApply() {
    if (!run) return;
    setBusy(true);
    setError(null);
    try {
      await applyTaskRun(handle, run.run_id);
      refreshTaskRuns(handle);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not apply changes");
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="delegated-run-entry">
      <a className="delegated-run-row" data-testid="delegated-run-row" href={node.href}>
        <span className={`status-dot tone-${node.tone}`} aria-hidden="true" />
        <span className="delegated-run-main">
          <span className="delegated-run-line">
            <span className="delegated-run-title">{node.label}</span>
            <span className={`delegated-run-state${stateTone}`}>{node.stateLabel}</span>
          </span>
          {node.detail.length > 0 ? (
            <span className="delegated-run-meta" data-testid="delegated-run-detail">
              {node.detail.map((part, index) => (
                <span key={part}>
                  {index > 0 ? " · " : ""}
                  {index === failure ? <span className="tone-error">{part}</span> : part}
                </span>
              ))}
            </span>
          ) : null}
        </span>
      </a>
      {canCancel ? (
        <button type="button" className="action" aria-label={confirmingCancel ? `Cancel run? ${node.label}` : `Cancel ${node.label}`} disabled={busy} onClick={() => void handleCancel()}>
          {confirmingCancel ? "Cancel run?" : "Cancel"}
        </button>
      ) : null}
      {canApply ? (
        <button type="button" className="action" aria-label={`${run.apply_state === "conflict" ? "Try again" : "Apply changes"} for ${node.label}`} disabled={busy} onClick={() => void handleApply()}>
          {run.apply_state === "conflict" ? "Try again" : "Apply changes"}
        </button>
      ) : null}
      {conflictFiles.length > 0 ? (
        <p className="delegated-run-conflicts">{"These files conflict: "}{conflictFiles.join(", ")}</p>
      ) : null}
      {error ? <p role="alert">{error}</p> : null}
    </div>
  );
}

function GroupBlock({ group, runs, handle }: { group: SwarmGroupView; runs: TaskRunView[]; handle: string }) {
  return (
    <div className="delegated-run-group" data-testid="delegated-run-group" data-group-id={group.id}>
      <div className="delegated-run-group-header" data-testid="delegated-run-group-header">
        <span className="delegated-run-group-title">{group.title}</span>
        <span className="delegated-run-group-count">{`${group.done} of ${group.total}`}</span>
      </div>
      <SwarmNodeBar nodes={group.nodes} />
      <div className="delegated-run-group-nodes">
        {group.nodes.map((node) => (
          <RunRow key={node.key} node={node} run={runs.find((candidate) => candidate.run_id === node.key)} handle={handle} />
        ))}
      </div>
    </div>
  );
}

function RunsList({ view, runs, handle }: { view: ReturnType<typeof buildSwarmView>; runs: TaskRunView[]; handle: string }) {
  return (
    <div className="delegated-runs-list">
      {view.groups.map((group) => (
        <GroupBlock key={group.id} group={group} runs={runs} handle={handle} />
      ))}
      {view.others.length > 0 ? (
        <div className="delegated-run-others" data-testid="delegated-run-others">
          <div className="delegated-run-others-header">Other delegates</div>
          {view.others.map((node) => (
            <RunRow key={node.key} node={node} run={runs.find((candidate) => candidate.run_id === node.key)} handle={handle} />
          ))}
        </div>
      ) : null}
    </div>
  );
}

export default function DelegatedRuns({ handle }: { handle: string }) {
  const { runs, errored } = useTaskRuns(handle);
  const [finished, setFinished] = useState<TaskRunView[]>([]);
  const currentRuns = errored ? [] : (runs ?? []);
  const currentIdsKey = currentRuns.map((run) => run.run_id).join(",");

  useEffect(() => {
    setFinished([]);
  }, [handle]);

  useEffect(() => {
    let cancelled = false;
    fetchFinishedTaskRuns(handle)
      .then((value) => {
        if (!cancelled) setFinished(value);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [handle, currentIdsKey]);

  if (currentRuns.length === 0 && finished.length === 0) return null;

  const view = buildSwarmView(currentRuns);

  return (
    <section className="delegated-runs-panel" data-testid="delegated-runs">
      <div className="delegated-runs-header">
        <h3 className="delegated-runs-heading">Delegates</h3>
        <p className="delegated-runs-context" data-testid="delegated-runs-summary">
          {swarmSummaryLine(view.summary)}
        </p>
      </div>
      {currentRuns.length > 0 ? <RunsList view={view} runs={currentRuns} handle={handle} /> : null}
      {finished.length > 0 ? (
        <details className="meta-details" data-testid="delegated-runs-finished">
          <summary>{`Finished (${finished.length})`}</summary>
          <RunsList view={buildSwarmView(finished)} runs={finished} handle={handle} />
        </details>
      ) : null}
    </section>
  );
}
