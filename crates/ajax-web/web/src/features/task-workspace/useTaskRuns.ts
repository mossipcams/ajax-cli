import { useEffect, useState } from "react";
import { fetchTaskRuns, type TaskRunView } from "@/shared/lib/api";

const POLL_MS = 5000;

interface TaskRunsState {
  runs: TaskRunView[] | null;
  errored: boolean;
}

const EMPTY: TaskRunsState = { runs: null, errored: false };

interface RunsStore {
  handle: string;
  state: TaskRunsState;
  listeners: Set<() => void>;
  interval: ReturnType<typeof setInterval> | null;
  detach: (() => void) | null;
  refs: number;
  watchers: number;
}

const stores = new Map<string, RunsStore>();

function hasActiveRun(runs: TaskRunView[]): boolean {
  return runs.some((run) => run.state === "queued" || run.state === "running");
}

function publish(store: RunsStore, state: TaskRunsState): void {
  store.state = state;
  for (const listener of store.listeners) listener();
}

function stopPolling(store: RunsStore): void {
  if (store.interval === null) return;
  clearInterval(store.interval);
  store.interval = null;
}

function startPolling(store: RunsStore): void {
  if (store.interval !== null) return;
  store.interval = setInterval(() => void refresh(store), POLL_MS);
}

async function refresh(store: RunsStore): Promise<void> {
  let next: TaskRunView[] | null = null;
  try {
    next = await fetchTaskRuns(store.handle);
  } catch {
    if (store.refs === 0) return;
    const lastRuns = store.state.runs;
    publish(store, { runs: lastRuns, errored: true });
    if (store.watchers > 0 || (lastRuns !== null && hasActiveRun(lastRuns))) startPolling(store);
    else stopPolling(store);
    return;
  }
  if (store.refs === 0) return;
  publish(store, { runs: next, errored: false });
  if (hasActiveRun(next) || store.watchers > 0) startPolling(store);
  else stopPolling(store);
}

function watchFocus(store: RunsStore): () => void {
  const onFocus = () => void refresh(store);
  const onVisibility = () => {
    if (document.visibilityState === "visible") void refresh(store);
  };
  window.addEventListener("focus", onFocus);
  document.addEventListener("visibilitychange", onVisibility);
  return () => {
    window.removeEventListener("focus", onFocus);
    document.removeEventListener("visibilitychange", onVisibility);
  };
}

function subscribe(handle: string, listener: () => void): () => void {
  let store = stores.get(handle);
  if (!store) {
    store = { handle, state: EMPTY, listeners: new Set(), interval: null, detach: null, refs: 0, watchers: 0 };
    stores.set(handle, store);
  }
  const active = store;
  active.refs += 1;
  active.listeners.add(listener);
  if (active.refs === 1) {
    active.detach = watchFocus(active);
    void refresh(active);
  }
  return () => {
    active.listeners.delete(listener);
    active.refs -= 1;
    if (active.refs > 0) return;
    active.detach?.();
    active.detach = null;
    stopPolling(active);
    stores.delete(handle);
  };
}

export function useTaskRuns(handle: string, watch = false): TaskRunsState {
  const [state, setState] = useState<TaskRunsState>(() => stores.get(handle)?.state ?? EMPTY);

  useEffect(() => {
    setState(stores.get(handle)?.state ?? EMPTY);
    return subscribe(handle, () => setState(stores.get(handle)?.state ?? EMPTY));
  }, [handle]);

  useEffect(() => {
    if (!watch) return;
    const store = stores.get(handle);
    if (!store) return;
    store.watchers += 1;
    void refresh(store);
    return () => {
      store.watchers -= 1;
      if (store.refs > 0) void refresh(store);
    };
  }, [handle, watch]);

  return state;
}

export function refreshTaskRuns(handle: string): void {
  const store = stores.get(handle);
  if (!store) return;
  void refresh(store);
}
