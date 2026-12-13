import { SwarmNodeBar } from "./SwarmStrip";
import {
  buildSwarmView,
  failureDetailIndex,
  swarmSummaryLine,
  type SwarmGroupView,
  type SwarmNodeView,
} from "./swarmView";
import { useTaskRuns } from "./useTaskRuns";

function RunRow({ node }: { node: SwarmNodeView }) {
  const failure = failureDetailIndex(node.detail);
  const stateTone = node.tone === "waiting" || node.tone === "error" ? ` tone-${node.tone}` : "";
  return (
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
  );
}

function GroupBlock({ group }: { group: SwarmGroupView }) {
  return (
    <div className="delegated-run-group" data-testid="delegated-run-group" data-group-id={group.id}>
      <div className="delegated-run-group-header" data-testid="delegated-run-group-header">
        <span className="delegated-run-group-title">{group.title}</span>
        <span className="delegated-run-group-count">{`${group.done} of ${group.total}`}</span>
      </div>
      <SwarmNodeBar nodes={group.nodes} />
      <div className="delegated-run-group-nodes">
        {group.nodes.map((node) => (
          <RunRow key={node.key} node={node} />
        ))}
      </div>
    </div>
  );
}

export default function DelegatedRuns({ handle }: { handle: string }) {
  const { runs, errored } = useTaskRuns(handle);

  if (errored || !runs || runs.length === 0) return null;

  const view = buildSwarmView(runs);

  return (
    <section className="delegated-runs-panel" data-testid="delegated-runs">
      <div className="delegated-runs-header">
        <h3 className="delegated-runs-heading">Delegates</h3>
        <p className="delegated-runs-context" data-testid="delegated-runs-summary">
          {swarmSummaryLine(view.summary)}
        </p>
      </div>
      <div className="delegated-runs-list">
        {view.groups.map((group) => (
          <GroupBlock key={group.id} group={group} />
        ))}
        {view.others.length > 0 ? (
          <div className="delegated-run-others" data-testid="delegated-run-others">
            <div className="delegated-run-others-header">Other delegates</div>
            {view.others.map((node) => (
              <RunRow key={node.key} node={node} />
            ))}
          </div>
        ) : null}
      </div>
    </section>
  );
}
