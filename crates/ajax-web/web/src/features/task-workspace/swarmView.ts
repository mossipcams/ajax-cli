import type { DelegateRunArtifacts, DelegateRunVerify, TaskRunView } from "@/shared/lib/api";
import { sessionHash } from "@/shared/lib/routes";

const SWARM_FINISH_WINDOW_MS = 10 * 60 * 1000;

type SwarmStateLabel =
  | "Running"
  | "Waiting"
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
  waiting: number;
  updatedUnixMs: number;
}

interface SwarmSummary {
  running: number;
  waiting: number;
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
  Waiting: "waiting",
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
  Waiting: 2,
  Queued: 3,
  Done: 4,
  Cancelled: 5,
};

const PLACEHOLDER_MODELS = new Set(["", "auto", "current", "default"]);

interface Attempt {
  run: TaskRunView;
  attempts: number;
  created: number;
}

function keyOf(run: TaskRunView): string {
  return run.node_key?.trim() || run.run_id;
}

function latestAttempts(members: TaskRunView[]): Map<string, Attempt> {
  const ordered = [...members].sort(
    (a, b) =>
      a.created_unix_ms - b.created_unix_ms ||
      a.updated_unix_ms - b.updated_unix_ms ||
      a.run_id.localeCompare(b.run_id),
  );
  const attempts = new Map<string, Attempt>();
  for (const run of ordered) {
    const key = keyOf(run);
    const seen = attempts.get(key);
    attempts.set(key, {
      run,
      attempts: (seen?.attempts ?? 0) + 1,
      created: seen?.created ?? run.created_unix_ms,
    });
  }
  return attempts;
}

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

function verifyDetail(verify: DelegateRunVerify): string {
  if (verify.timed_out) return "Verify timed out";
  if (verify.exit === 0) return "Verify passed";
  return `Verify failed (${verify.exit ?? "unknown"})`;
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
  const nodeKey = run.node_key?.trim();
  if (nodeKey) return nodeKey;
  const firstLine = run.artifacts?.prompt?.split("\n")[0]?.trim() ?? "";
  if (!firstLine) return "Delegated run";
  return firstLine.length > 60 ? firstLine.slice(0, 60) : firstLine;
}

function unmetDependencies(run: TaskRunView, completed: Set<string>): string[] {
  if (run.state !== "queued") return [];
  return (run.depends_on ?? []).filter((dependency) => !completed.has(dependency));
}

function stateLabelOf(run: TaskRunView, unmet: string[]): SwarmStateLabel {
  if (run.apply_state === "conflict") return "Conflict";
  if (run.state === "running") return "Running";
  if (run.state === "failed") return "Failed";
  if (run.state === "completed") return "Done";
  if (run.state === "cancelled") return "Cancelled";
  return unmet.length > 0 ? "Waiting" : "Queued";
}

function detailOf(run: TaskRunView, attempts: number, unmet: string[], now: number): string[] {
  const detail = [harnessPart(run)];
  if (run.access === "read-only") detail.push("Read-only");
  if (run.state === "running") detail.push(elapsed(now - run.updated_unix_ms));
  if (unmet.length > 0) detail.push(`After ${unmet.join(", ")}`);
  const verify = run.artifacts?.verify;
  if (verify) detail.push(verifyDetail(verify));
  const applied = applyDetail(run, run.artifacts?.apply);
  if (applied) detail.push(applied);
  if (attempts > 1) detail.push(`Attempt ${attempts}`);
  return detail;
}

function buildNode(attempt: Attempt, completed: Set<string>, now: number): SwarmNodeView {
  const run = attempt.run;
  const unmet = unmetDependencies(run, completed);
  const stateLabel = stateLabelOf(run, unmet);
  return {
    key: keyOf(run),
    label: labelOf(run),
    href: sessionHash(run.session_handle),
    tone: TONES[stateLabel],
    stateLabel,
    detail: detailOf(run, attempt.attempts, unmet, now),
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
  const attempts = latestAttempts(members);
  const completed = new Set<string>();
  for (const attempt of attempts.values()) {
    if (attempt.run.state === "completed") completed.add(keyOf(attempt.run));
  }
  const rows = [...attempts.values()].map((attempt) => ({
    created: attempt.created,
    node: buildNode(attempt, completed, now),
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
    waiting: nodes.filter((node) => node.stateLabel === "Waiting").length,
    updatedUnixMs: members.reduce((max, run) => Math.max(max, run.updated_unix_ms), 0),
  };
}

function summarize(nodes: SwarmNodeView[]): SwarmSummary {
  const count = (label: SwarmStateLabel) =>
    nodes.filter((node) => node.stateLabel === label).length;
  return {
    running: count("Running"),
    waiting: count("Waiting"),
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
    .map((run) => buildNode({ run, attempts: 1, created: run.created_unix_ms }, new Set(), now));
  const nodes = [...groups.flatMap((group) => group.nodes), ...others];
  return { groups, others, summary: summarize(nodes) };
}

export function swarmSummaryLine(summary: SwarmSummary): string {
  const parts: string[] = [];
  if (summary.running > 0) parts.push(`${summary.running} running`);
  if (summary.waiting > 0) parts.push(`${summary.waiting} waiting`);
  if (summary.failed > 0) parts.push(`${summary.failed} failed`);
  if (summary.cancelled > 0) parts.push(`${summary.cancelled} cancelled`);
  if (summary.done > 0) parts.push(`${summary.done} done`);
  return parts.length > 0 ? parts.join(" · ") : "No active delegates";
}

function allSwarmNodes(view: SwarmView): SwarmNodeView[] {
  return [...view.groups.flatMap((group) => group.nodes), ...view.others];
}

function isPendingNode(node: SwarmNodeView): boolean {
  return node.stateLabel === "Running" || node.stateLabel === "Queued" || node.stateLabel === "Waiting";
}

export function swarmStripGroup(view: SwarmView): SwarmGroupView | null {
  const active = view.groups.find((group) => group.running > 0 || group.waiting > 0);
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
  if (group.waiting > 0) parts.push(`${group.waiting} waiting`);
  if (group.failed > 0) parts.push(`${group.failed} failed`);
  return `Delegates: ${parts.join(", ")}`;
}

export function failureDetailIndex(detail: string[]): number {
  return detail.findIndex(
    (part) =>
      part.startsWith("Verify failed") ||
      part.startsWith("Verify timed out") ||
      part.startsWith("Conflict in"),
  );
}
