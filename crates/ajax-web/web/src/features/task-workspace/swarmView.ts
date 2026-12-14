import type { DelegateRunArtifacts, TaskRunView } from "@/shared/lib/api";
import { sessionHash } from "@/shared/lib/routes";

const SWARM_FINISH_WINDOW_MS = 10 * 60 * 1000;

type SwarmStateLabel =
  | "Running"
  | "Queued"
  | "Done"
  | "Failed"
  | "Cancelled"
  | "Conflict";

export interface SwarmNodeView {
  key: string;
  label: string;
  href: string;
  tone: string;
  stateLabel: SwarmStateLabel;
  detail: string[];
}

export interface SwarmGroupView {
  id: string;
  title: string;
  nodes: SwarmNodeView[];
  done: number;
  total: number;
  failed: number;
  running: number;
  queued: number;
  updatedUnixMs: number;
}

interface SwarmSummary {
  running: number;
  queued: number;
  failed: number;
  cancelled: number;
  done: number;
}

interface SwarmView {
  groups: SwarmGroupView[];
  others: SwarmNodeView[];
  summary: SwarmSummary;
}

const TONES: Record<SwarmStateLabel, string> = {
  Running: "running",
  Queued: "muted",
  Done: "done",
  Failed: "error",
  Conflict: "error",
  Cancelled: "muted",
};

const RANKS: Record<SwarmStateLabel, number> = {
  Failed: 0,
  Conflict: 0,
  Running: 1,
  Queued: 3,
  Done: 4,
  Cancelled: 5,
};

const PLACEHOLDER_MODELS = new Set(["", "auto", "current", "default"]);

function shortModel(model?: string | null): string {
  const value = (model ?? "").trim();
  if (PLACEHOLDER_MODELS.has(value.toLowerCase())) return "";
  const segments = value.split("/").filter(Boolean);
  const last = segments[segments.length - 1] ?? "";
  return PLACEHOLDER_MODELS.has(last.toLowerCase()) ? "" : last;
}

function harnessPart(run: TaskRunView): string {
  const harness = run.harness?.trim() || "delegate";
  const model = shortModel(run.model);
  return model ? `${harness} ${model}` : harness;
}

function elapsed(ms: number): string {
  const seconds = Math.max(0, Math.floor(ms / 1000));
  if (seconds < 60) return `${seconds}s`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.floor(minutes / 60);
  const remaining = minutes % 60;
  return remaining > 0 ? `${hours}h ${remaining}m` : `${hours}h`;
}

function applyDetail(run: TaskRunView, apply: DelegateRunArtifacts["apply"]): string | null {
  if (run.apply_state === "applied" && apply?.files) {
    const count = apply.files.length;
    if (count > 0) return `Applied ${count} ${count === 1 ? "file" : "files"}`;
  }
  if (run.apply_state === "conflict" && apply?.conflict_files) {
    const count = apply.conflict_files.length;
    if (count > 0) return `Conflict in ${count} ${count === 1 ? "file" : "files"}`;
  }
  return null;
}

function labelOf(run: TaskRunView): string {
  const firstLine = run.artifacts?.prompt?.split("\n")[0]?.trim() ?? "";
  if (!firstLine) return "Delegated run";
  return firstLine.length > 60 ? firstLine.slice(0, 60) : firstLine;
}

function stateLabelOf(run: TaskRunView): SwarmStateLabel {
  if (run.apply_state === "conflict") return "Conflict";
  if (run.state === "running") return "Running";
  if (run.state === "failed") return "Failed";
  if (run.state === "completed") return "Done";
  if (run.state === "cancelled") return "Cancelled";
  return "Queued";
}

function detailOf(run: TaskRunView, now: number): string[] {
  const detail = [harnessPart(run)];
  if (run.access === "read-only") detail.push("Read-only");
  if (run.state === "running") detail.push(elapsed(now - run.updated_unix_ms));
  const applied = applyDetail(run, run.artifacts?.apply);
  if (applied) detail.push(applied);
  return detail;
}

function buildNode(run: TaskRunView, now: number): SwarmNodeView {
  const stateLabel = stateLabelOf(run);
  return {
    key: run.run_id,
    label: labelOf(run),
    href: sessionHash(run.session_handle),
    tone: TONES[stateLabel],
    stateLabel,
    detail: detailOf(run, now),
  };
}

function nodeOrder(a: SwarmNodeView, b: SwarmNodeView): number {
  return RANKS[a.stateLabel] - RANKS[b.stateLabel] || a.label.localeCompare(b.label);
}

function titleOf(id: string, members: TaskRunView[]): string {
  for (const run of members) {
    const title = run.group_title?.trim();
    if (title) return title;
  }
  return id;
}

function buildGroup(id: string, members: TaskRunView[], now: number): SwarmGroupView {
  const rows = members.map((run) => ({
    created: run.created_unix_ms,
    node: buildNode(run, now),
  }));
  rows.sort((a, b) => nodeOrder(a.node, b.node) || a.created - b.created);
  const nodes = rows.map((row) => row.node);
  return {
    id,
    title: titleOf(id, members),
    nodes,
    done: nodes.filter((node) => node.stateLabel === "Done").length,
    total: nodes.length,
    failed: nodes.filter((node) => node.stateLabel === "Failed" || node.stateLabel === "Conflict")
      .length,
    running: nodes.filter((node) => node.stateLabel === "Running").length,
    queued: nodes.filter((node) => node.stateLabel === "Queued").length,
    updatedUnixMs: members.reduce((max, run) => Math.max(max, run.updated_unix_ms), 0),
  };
}

function summarize(nodes: SwarmNodeView[]): SwarmSummary {
  const count = (label: SwarmStateLabel) =>
    nodes.filter((node) => node.stateLabel === label).length;
  return {
    running: count("Running"),
    queued: count("Queued"),
    failed: count("Failed") + count("Conflict"),
    cancelled: count("Cancelled"),
    done: count("Done"),
  };
}

export function buildSwarmView(runs: TaskRunView[], now: number = Date.now()): SwarmView {
  const buckets = new Map<string, TaskRunView[]>();
  const ungrouped: TaskRunView[] = [];
  for (const run of runs) {
    const groupId = run.group_id;
    if (groupId) {
      const bucket = buckets.get(groupId);
      if (bucket) bucket.push(run);
      else buckets.set(groupId, [run]);
    } else {
      ungrouped.push(run);
    }
  }
  const groups = [...buckets.entries()].map(([id, members]) => buildGroup(id, members, now));
  groups.sort((a, b) => b.updatedUnixMs - a.updatedUnixMs || a.id.localeCompare(b.id));
  const others = [...ungrouped]
    .sort(
      (a, b) => b.created_unix_ms - a.created_unix_ms || a.run_id.localeCompare(b.run_id),
    )
    .map((run) => buildNode(run, now));
  const nodes = [...groups.flatMap((group) => group.nodes), ...others];
  return { groups, others, summary: summarize(nodes) };
}

export function swarmSummaryLine(summary: SwarmSummary): string {
  const parts: string[] = [];
  if (summary.running > 0) parts.push(`${summary.running} running`);
  if (summary.queued > 0) parts.push(`${summary.queued} queued`);
  if (summary.failed > 0) parts.push(`${summary.failed} failed`);
  if (summary.cancelled > 0) parts.push(`${summary.cancelled} cancelled`);
  if (summary.done > 0) parts.push(`${summary.done} done`);
  return parts.length > 0 ? parts.join(" · ") : "No active delegates";
}

function allSwarmNodes(view: SwarmView): SwarmNodeView[] {
  return [...view.groups.flatMap((group) => group.nodes), ...view.others];
}

function isPendingNode(node: SwarmNodeView): boolean {
  return node.stateLabel === "Running" || node.stateLabel === "Queued";
}

export function swarmStripGroup(view: SwarmView): SwarmGroupView | null {
  const active = view.groups.find((group) => group.running > 0 || group.queued > 0);
  return active ?? view.groups.find((group) => group.failed > 0) ?? view.groups[0] ?? null;
}

export function activeGroupCount(view: SwarmView): number {
  return view.groups.filter((group) => group.nodes.some(isPendingNode)).length;
}

export function swarmStripVisible(view: SwarmView, now: number): boolean {
  if (allSwarmNodes(view).some(isPendingNode)) return true;
  return view.groups.some((group) => now - group.updatedUnixMs < SWARM_FINISH_WINDOW_MS);
}

export function swarmStripExpiry(view: SwarmView, now: number): number | null {
  if (allSwarmNodes(view).some(isPendingNode)) return null;
  const deadlines = view.groups
    .map((group) => group.updatedUnixMs + SWARM_FINISH_WINDOW_MS)
    .filter((deadline) => deadline > now);
  return deadlines.length > 0 ? Math.max(...deadlines) : null;
}

export function swarmStripLabel(group: SwarmGroupView | null, summary: SwarmSummary): string {
  if (!group) return `Delegates: ${swarmSummaryLine(summary)}`;
  const parts = [`${group.title}: ${group.done} of ${group.total} done`];
  if (group.running > 0) parts.push(`${group.running} running`);
  if (group.queued > 0) parts.push(`${group.queued} queued`);
  if (group.failed > 0) parts.push(`${group.failed} failed`);
  return `Delegates: ${parts.join(", ")}`;
}

export function failureDetailIndex(detail: string[]): number {
  return detail.findIndex((part) => part.startsWith("Conflict in"));
}