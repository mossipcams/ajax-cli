import { useEffect, useState } from "react";
import type { SwarmNodeView } from "./swarmView";
import {
  activeGroupCount,
  buildSwarmView,
  swarmStripExpiry,
  swarmStripGroup,
  swarmStripLabel,
  swarmStripVisible,
} from "./swarmView";
import { useTaskRuns } from "./useTaskRuns";

export function SwarmNodeBar({ nodes }: { nodes: SwarmNodeView[] }) {
  return (
    <span className="swarm-bar" aria-hidden="true">
      {nodes.map((node) => (
        <span
          key={node.key}
          className={`swarm-bar-segment tone-${node.tone}${
            node.stateLabel === "Running" ? " is-live" : ""
          }`}
        />
      ))}
    </span>
  );
}

export default function SwarmStrip({ handle, onOpen, watch = false }: { handle: string; onOpen: () => void; watch?: boolean }) {
  const { runs } = useTaskRuns(handle, watch);
  const [now, setNow] = useState(() => Date.now());
  const view = runs && runs.length > 0 ? buildSwarmView(runs) : null;
  const visible = view !== null && swarmStripVisible(view, now);
  const expiry = view !== null && visible ? swarmStripExpiry(view, now) : null;

  useEffect(() => {
    if (expiry === null) return;
    const delay = expiry - Date.now();
    if (delay <= 0) return;
    const timer = setTimeout(() => setNow(Date.now()), delay + 1);
    return () => clearTimeout(timer);
  }, [expiry]);

  if (!view || !visible) return null;

  const group = swarmStripGroup(view);
  const extras = activeGroupCount(view) - (group ? 1 : 0);
  const failed = group ? group.failed : view.summary.failed;
  const headline = group
    ? `${group.title} · ${group.done} of ${group.total} done`
    : `Delegates · ${idleHeadline(view.summary.running, view.summary.queued)}`;

  return (
    <button
      type="button"
      className="swarm-strip"
      data-testid="swarm-strip"
      aria-label={swarmStripLabel(group, view.summary)}
      onClick={onOpen}
    >
      {group ? (
        <span className="swarm-strip-bar">
          <SwarmNodeBar nodes={group.nodes} />
        </span>
      ) : null}
      <span className="swarm-strip-text" data-testid="swarm-strip-text">
        {headline}
        {failed > 0 ? <span className="swarm-strip-flag tone-error">{` · ${failed} failed`}</span> : null}
        {extras > 0 ? <span className="swarm-strip-more">{` · +${extras} group`}</span> : null}
      </span>
      <span className="swarm-strip-view" aria-hidden="true">View</span>
    </button>
  );
}

function idleHeadline(running: number, queued: number): string {
  if (running > 0) return `${running} running`;
  if (queued > 0) return `${queued} queued`;
  return "finishing";
}
