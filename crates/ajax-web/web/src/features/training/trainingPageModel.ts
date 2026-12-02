import { useCallback, useEffect, useRef, useState } from "react";
import * as trainingApi from "./trainingApi";

export type PageAction =
  | { kind: "job"; job: trainingApi.TrainingJobKind }
  | { kind: "stop" }
  | { kind: "select"; runId: string };

const CATALOG_POLL_MS = 15000;

export function messageOf(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

export function jobLabel(kind: string): string {
  return trainingApi.TRAINING_JOB_LABELS[kind as trainingApi.TrainingJobKind] ?? kind;
}

export function busyReason(status: trainingApi.TrainingStatus | null): string | null {
  const run = status?.run ?? null;
  if (run?.running) return `${jobLabel(run.kind)} running`;
  const generation = status?.generation ?? null;
  if (generation?.running) return "Data generation running";
  const evals = status?.eval_progress ?? [];
  if (evals.length > 0) {
    const extra = evals.length - 1;
    return `Eval running: ${evals[0].checkpoint_label}${extra > 0 ? ` (+${extra} more)` : ""}`;
  }
  if (status?.state?.startsWith("train:")) return `GPU busy (${status.state})`;
  return null;
}

export function confirmDescription(action: PageAction): string {
  switch (action.kind) {
    case "job":
      return `Start the ${jobLabel(action.job)} job?`;
    case "stop":
      return "Stop the current training run?";
    case "select":
      return `Select ${action.runId} as the current dataset?`;
  }
}

export function busyText(action: PageAction): string {
  switch (action.kind) {
    case "job":
      return `Starting ${jobLabel(action.job)}`;
    case "stop":
      return "Stopping run";
    case "select":
      return `Selecting ${action.runId}`;
  }
}

export function parseStartedMs(started: string | null): number | null {
  if (!started) return null;
  if (/^\d{8}T\d{6}$/.test(started)) {
    const utcMs = Date.UTC(
      Number(started.slice(0, 4)),
      Number(started.slice(4, 6)) - 1,
      Number(started.slice(6, 8)),
      Number(started.slice(9, 11)),
      Number(started.slice(11, 13)),
      Number(started.slice(13, 15)),
    );
    return Number.isFinite(utcMs) ? utcMs : null;
  }
  const iso = Date.parse(started);
  return Number.isFinite(iso) ? iso : null;
}

export function formatEta(seconds: number): string {
  const minutes = Math.round(seconds / 60);
  if (minutes < 1) return `~${Math.max(1, Math.round(seconds))}s`;
  if (minutes < 60) return `~${minutes} min`;
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  return rest === 0 ? `~${hours} h` : `~${hours} h ${rest} min`;
}

export function formatElapsed(started: string | null, nowMs: number = Date.now()): string | null {
  const startedMs = parseStartedMs(started);
  if (startedMs === null) return null;
  const diff = Math.max(0, nowMs - startedMs);
  if (diff <= 5000) return null;
  const seconds = Math.floor(diff / 1000);
  if (seconds < 60) return `${seconds} s`;
  if (seconds < 3600) return `${Math.floor(seconds / 60)} min`;
  return `${Math.floor(seconds / 3600)} h ${Math.floor((seconds % 3600) / 60)} min`;
}

const EVAL_GROUP_RUN_ID_RE = /^\d{8}T\d{6}Z-[0-9a-f]{8}/;

export function evalGroupLabelParts(group: string): { primary: string; qualifier: string | null } {
  if (EVAL_GROUP_RUN_ID_RE.test(group)) {
    const primary = group.slice(0, 25);
    const rest = group.slice(25);
    const qualifier = rest.length > 0 ? rest.replace(/^[-_]/, "") || rest : null;
    return { primary, qualifier };
  }
  return { primary: group, qualifier: null };
}

export function pathBasename(path: string): string {
  const normalized = path.replace(/\\/g, "/");
  const slash = normalized.lastIndexOf("/");
  return slash >= 0 ? normalized.slice(slash + 1) : path;
}

export function shortRunId(runId: string): string {
  const dash = runId.indexOf("-");
  return dash >= 0 ? runId.slice(dash + 1) : runId;
}

export function useTrainingCatalog() {
  const [datasets, setDatasets] = useState<trainingApi.TrainingDataset[] | null>(null);
  const [catalogPromotedRunId, setCatalogPromotedRunId] = useState<string | null>(null);
  const [evals, setEvals] = useState<trainingApi.TrainingEvals | null>(null);
  const [error, setError] = useState<string | null>(null);
  const refreshGenerationRef = useRef(0);

  const refresh = useCallback(async () => {
    const generation = ++refreshGenerationRef.current;
    const [datasetsResult, evalsResult] = await Promise.allSettled([
      trainingApi.fetchTrainingDatasets(),
      trainingApi.fetchTrainingEvals(),
    ]);
    if (generation !== refreshGenerationRef.current) return;
    if (datasetsResult.status === "fulfilled") {
      setDatasets(datasetsResult.value.datasets);
      setCatalogPromotedRunId(datasetsResult.value.promoted_run_id);
    }
    if (evalsResult.status === "fulfilled") setEvals(evalsResult.value);
    const failure = [datasetsResult, evalsResult].find((result) => result.status === "rejected");
    setError(failure?.status === "rejected" ? messageOf(failure.reason) : null);
  }, []);

  useEffect(() => {
    void refresh();
    const timer = window.setInterval(() => void refresh(), CATALOG_POLL_MS);
    return () => window.clearInterval(timer);
  }, [refresh]);

  return { datasets, catalogPromotedRunId, evals, error, refresh };
}


const LOSS_LINE_RE = /['"]loss['"]\s*:\s*['"]?([-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?)/;

export function lossSeries(logTail: string[]): number[] {
  const losses: number[] = [];
  for (const line of logTail) {
    const match = LOSS_LINE_RE.exec(line);
    if (match) losses.push(Number(match[1]));
  }
  return losses;
}

const MIN_RATE_ELAPSED_S = 60;

export function stepsPerMinute(step: number, started: string | null, nowMs: number = Date.now()): number | null {
  const startedMs = parseStartedMs(started);
  if (startedMs === null || step === 0) return null;
  const elapsedS = (nowMs - startedMs) / 1000;
  if (elapsedS < MIN_RATE_ELAPSED_S) return null;
  return step / (elapsedS / 60);
}

export function finishClock(etaSeconds: number | null, nowMs: number = Date.now()): string | null {
  if (etaSeconds === null || !Number.isFinite(etaSeconds)) return null;
  return new Date(nowMs + etaSeconds * 1000).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
}

const WEEKDAY_LABELS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

export function finishLabel(etaSeconds: number | null, nowMs: number = Date.now()): string | null {
  if (etaSeconds === null || !Number.isFinite(etaSeconds)) return null;
  const clock = finishClock(etaSeconds, nowMs);
  if (clock === null) return null;
  const target = new Date(nowMs + etaSeconds * 1000);
  const today = new Date(nowMs);
  const dayStart = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const daysAhead = Math.round((dayStart(target) - dayStart(today)) / 86_400_000);
  if (daysAhead === 1) return `tomorrow ${clock}`;
  if (daysAhead > 1) return `${WEEKDAY_LABELS[target.getDay()]} ${clock}`;
  return clock;
}

export function evalEtaSeconds(progress: trainingApi.TrainingEvalProgress[]): number | null {
  let max: number | null = null;
  for (const entry of progress) {
    const elapsedS = entry.elapsed_s ?? 0;
    if (elapsedS <= 0 || entry.done.length === 0) continue;
    const remaining = (elapsedS / entry.done.length) * (entry.labels.length - entry.done.length);
    max = max === null ? remaining : Math.max(max, remaining);
  }
  return max;
}

export function rowsEtaSeconds(
  first: { rows: number; atMs: number },
  latest: { rows: number; atMs: number },
  target: number | null,
): number | null {
  if (target === null) return null;
  const dtS = (latest.atMs - first.atMs) / 1000;
  if (dtS < MIN_RATE_ELAPSED_S || latest.rows <= first.rows) return null;
  const rate = (latest.rows - first.rows) / dtS;
  return (target - latest.rows) / rate;
}
