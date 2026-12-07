import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, waitFor, within } from "@/test/testing-library-shim";
import TrainingPage from "./TrainingPage";
import type { TrainingStatus } from "./trainingApi";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { readOrderedStylesSource } from "@/shared/lib/styleSources";
import * as trainingApi from "./trainingApi";
import { finishLabel, formatEta } from "./trainingPageModel";

const fetchDatasets = vi.spyOn(trainingApi, "fetchTrainingDatasets");
const fetchEvals = vi.spyOn(trainingApi, "fetchTrainingEvals");
const stopTraining = vi.spyOn(trainingApi, "stopTraining");
const refreshStatus = vi.fn();

export function baseStatus(overrides: Partial<TrainingStatus> = {}): TrainingStatus {
  return {
    ok: true, state: "idle", runtime_up: true, active_profile: "atomic", profiles: ["atomic"],
    run: null, generation: null, profile_details: null, device: null, pipeline: null,
    checkpoint_eval: false, eval_progress: [], ...overrides,
  };
}

export const pipeline = {
  run_id: "run-1", validated: true, canary_passed: false, dataset_promoted: false,
  trained: false, final_eval_passed: false, promoted_run_id: null as string | null, promoted_record_present: false,
};

vi.mock("./useTrainingStatus", () => ({
  useTrainingStatus: vi.fn(() => ({ status: baseStatus(), error: null, refresh: refreshStatus })),
}));

import { useTrainingStatus } from "./useTrainingStatus";
const mockedUseTrainingStatus = vi.mocked(useTrainingStatus);

export function mountPage() {
  return render(<TrainingPage onBack={vi.fn()} />);
}

export function mockStatus(status: TrainingStatus) {
  mockedUseTrainingStatus.mockImplementation(() => ({ status, error: null, refresh: refreshStatus }));
}

function runningStatus(logTail: string[]): TrainingStatus {
  return baseStatus({
    pipeline, device: "gpu",
    run: { kind: "canary", started: "", running: true, external: false, progress: null, log_tail: logTail },
  });
}

function runningWithProgress(
  progress: { step: number; total: number; loss: number; eta_s: number },
  log_tail: string[],
): TrainingStatus {
  return baseStatus({
    pipeline, device: "gpu",
    run: {
      kind: "canary",
      started: new Date(Date.now() - 10 * 60 * 1000).toISOString(),
      running: true, external: false, progress, log_tail,
    },
  });
}

async function withStatus(status: TrainingStatus, run: () => Promise<void>) {
  mockStatus(status);
  const view = mountPage();
  await run();
  view.unmount();
}

const lossLines = [
  "{'loss': 0.9012, 'grad_norm': 0.8, 'epoch': 0.1}",
  "{'loss': 0.7345, 'grad_norm': 0.7, 'epoch': 0.2}",
  "{'loss': 0.6101, 'grad_norm': 0.6, 'epoch': 0.3}",
  "{'loss': 0.5523, 'grad_norm': 0.5, 'epoch': 0.4}",
  "{'loss': 0.4710, 'grad_norm': 0.4, 'epoch': 0.5}",
];

export function resetTrainingPageTestState() {
  refreshStatus.mockReset();
  fetchDatasets.mockResolvedValue({ datasets: [], promoted_run_id: null, promoted_record_present: false });
  fetchEvals.mockResolvedValue({ evals: [], champion: null });
  stopTraining.mockResolvedValue();
  mockStatus(baseStatus({ pipeline, device: "gpu" }));
}

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  resetTrainingPageTestState();
});

afterEach(() => {
  vi.runOnlyPendingTimers();
  vi.useRealTimers();
  vi.clearAllMocks();
});

describe("TrainingPage", () => {
  it.each([["lfm-eval", "Unsloth eval"], ["Eval", "Eval"]] as const)(
    "shows an external %s run with its label and no Stop",
    async (kind, label) => {
      mockStatus(baseStatus({
        device: "cpu", pipeline,
        run: { kind, started: "", running: true, external: true, progress: null, log_tail: [] },
      }));
      mountPage();
      expect(await screen.findByTestId("training-page-run")).toHaveTextContent(`${label} running`);
      expect(screen.getByText(/started outside Ajax/)).toHaveClass("training-muted");
      expect(screen.getByTestId("training-device")).toHaveTextContent("CPU");
      expect(screen.queryByRole("button", { name: "Stop" })).toBeNull();
      expect(screen.getByRole("button", { name: "Generate data" })).toBeDisabled();
      expect(screen.getByRole("button", { name: "Start canary" })).toBeDisabled();
    },
  );

  it("shows GPU and CPU device badges from status", async () => {
    const view = mountPage();
    expect(await screen.findByTestId("training-device")).toHaveTextContent("GPU");
    view.unmount();
    mockStatus(baseStatus({ device: "cpu" }));
    mountPage();
    expect(await screen.findByTestId("training-device")).toHaveTextContent("CPU");
  });

  it("calls stopTraining once when Confirm is double-clicked", async () => {
    let resolveStop: () => void = () => {};
    stopTraining.mockImplementation(() => new Promise<void>((resolve) => { resolveStop = resolve; }));
    mockStatus(baseStatus({
      pipeline, device: "gpu",
      run: { kind: "canary", started: "2026-01-01T00:00:00Z", running: true, external: false, progress: null, log_tail: [] },
    }));
    mountPage();
    fireEvent.click(await screen.findByRole("button", { name: "Stop" }));
    const confirm = await screen.findByRole("button", { name: "Confirm" });
    fireEvent.click(confirm);
    fireEvent.click(confirm);
    expect(stopTraining).toHaveBeenCalledTimes(1);
    resolveStop();
    await waitFor(() => expect(stopTraining).toHaveBeenCalledTimes(1));
  });

  it("clears the catalog polling interval on unmount", async () => {
    const setIntervalSpy = vi.spyOn(window, "setInterval");
    const clearIntervalSpy = vi.spyOn(window, "clearInterval");
    const view = mountPage();
    await screen.findByTestId("training-page");
    expect(setIntervalSpy.mock.calls.some((call) => call[1] === 15000)).toBe(true);
    const clearsBefore = clearIntervalSpy.mock.calls.length;
    view.unmount();
    expect(clearIntervalSpy.mock.calls.length).toBeGreaterThan(clearsBefore);
    setIntervalSpy.mockRestore();
    clearIntervalSpy.mockRestore();
  });

  it("keeps confirm and action error together in the sticky dock", async () => {
    let rejectStop: (err: unknown) => void = () => {};
    stopTraining.mockReturnValue(new Promise<void>((_resolve, reject) => { rejectStop = reject; }));
    mockStatus(runningStatus([]));
    mountPage();
    fireEvent.click(await screen.findByRole("button", { name: "Stop" }));
    const confirm = await screen.findByRole("button", { name: "Confirm" });
    expect(screen.getByTestId("training-page-dock")).toContainElement(screen.getByTestId("training-page-confirm"));
    fireEvent.click(confirm);
    rejectStop(new Error("boom"));
    const actionError = await screen.findByTestId("training-page-action-error");
    expect(screen.getByTestId("training-page-dock")).toContainElement(screen.getByTestId("training-page-confirm"));
    expect(screen.getByTestId("training-page-dock")).toContainElement(actionError);
  });

  it.each([[0, 200], [50, 50]] as const)(
    "log tail scrollTop=%i stays %i when lines update",
    async (initialScroll, expectedScroll) => {
      const lines = initialScroll === 0 ? ["one", "two"] : ["one", "two"];
      mockStatus(runningStatus([lines[0]]));
      const view = mountPage();
      const pre = (await screen.findByTestId("training-page-log")) as HTMLPreElement;
      Object.defineProperty(pre, "scrollHeight", { value: 200, configurable: true });
      Object.defineProperty(pre, "clientHeight", { value: 100, configurable: true });
      Object.defineProperty(pre, "scrollTop", { value: initialScroll, configurable: true, writable: true });
      if (initialScroll > 0) fireEvent.scroll(pre);
      mockStatus(runningStatus(lines));
      view.rerender(<TrainingPage onBack={vi.fn()} />);
      expect(pre.scrollTop).toBe(expectedScroll);
    },
  );

  it("shows generation progress, outside-Ajax rows, and omits step progress", async () => {
    mockStatus(baseStatus({
      device: "gpu", pipeline,
      run: { kind: "generate", started: "", running: true, external: false, progress: null, log_tail: [] },
      generation: { rows: 5, target: 10, phase: "synthetic", running: true },
    }));
    const view = mountPage();
    const block = await screen.findByTestId("training-page-generation");
    expect(block).toHaveTextContent("Rows 5 of 10 · synthetic");
    const progressEl = block.querySelector('progress[aria-label="Data generation progress"]') as HTMLProgressElement;
    expect(progressEl).not.toBeNull();
    expect(progressEl.max).toBe(10);
    expect(screen.queryByTestId("training-page-progress")).toBeNull();
    view.unmount();

    mockStatus(baseStatus({ device: "gpu", pipeline, generation: { rows: 2, target: null, phase: null, running: true } }));
    mountPage();
    expect(await screen.findByText("Data generation running · started outside Ajax")).toHaveClass("training-muted");
    expect(screen.getByTestId("training-page-generation")).toHaveTextContent("2 rows");
    expect(screen.queryByText("No run in progress.")).toBeNull();
  });

  it("shows a busy line only while eval work is active", async () => {
    const view = mountPage();
    await screen.findByTestId("training-device");
    expect(screen.queryByTestId("training-page-busy")).toBeNull();
    view.unmount();
    mockStatus(baseStatus({
      device: "cpu", pipeline,
      eval_progress: [{ checkpoint_label: "step-100", group: "g1", labels: [], done: [], current: null, elapsed_s: null }],
    }));
    mountPage();
    expect(await screen.findByTestId("training-page-busy"))
      .toHaveTextContent("Jobs unavailable: Eval running: step-100");
  });

  it("shows elapsed time on the running job step line", async () => {
    mockStatus(baseStatus({
      device: "gpu", pipeline,
      run: {
        kind: "canary",
        started: new Date(Date.now() - 3600_000).toISOString(),
        running: true, external: false, progress: null, log_tail: [],
      },
    }));
    mountPage();
    expect(await screen.findByText(/elapsed/)).toHaveClass("training-muted");
  });

  it("does not pad the page on top of route-scroll (#1402)", () => {
    const block = readOrderedStylesSource(join(dirname(fileURLToPath(import.meta.url)), "../.."))
      .match(/(?:^|\n)\.training-page\s*\{([^}]*)\}/)?.[1];
    expect(block).toBeDefined();
    expect(block).not.toMatch(/\bpadding\s*:/);
  });

  it("renders run stats, finish time, and keeps disclosures collapsed", async () => {
    await withStatus(runningWithProgress({ step: 1240, total: 3000, loss: 0.47, eta_s: 3410 }, lossLines), async () => {
      const stats = await screen.findByLabelText("Run stats");
      expect(within(stats).getByText("41%")).toBeTruthy();
      expect(within(stats).getByText("steps/min", { exact: false })).toBeTruthy();
      expect(within(stats).getByText(/^~/)).toBeTruthy();
      expect(screen.getByRole("figure", { name: "Loss trend" })).toBeTruthy();
      expect(screen.getByTestId("training-disclosure-pipeline")).toHaveProperty("open", false);
    });
    await withStatus(runningWithProgress({ step: 100, total: 400, loss: 0.47, eta_s: 600 }, []), async () => {
      const stats = await screen.findByLabelText("Run stats");
      expect(within(stats).getByText("30.0")).toBeTruthy();
      expect(screen.queryByRole("figure", { name: "Loss trend" })).toBeNull();
    });
    await withStatus(runningWithProgress({ step: 1240, total: 3000, loss: 0.47, eta_s: 3410 }, lossLines.slice(0, 2)), async () => {
      await screen.findByLabelText("Run stats");
      expect(screen.queryByRole("figure", { name: "Loss trend" })).toBeNull();
    });
    vi.setSystemTime(new Date("2026-01-15T12:00:00Z"));
    await withStatus(runningWithProgress({ step: 1240, total: 3000, loss: 0.47, eta_s: 3410 }, []), async () => {
      const block = await screen.findByTestId("training-page-eta");
      expect(within(block).getByText(`Done around ${finishLabel(3410)}`)).toBeTruthy();
      expect(within(block).getByText(`${formatEta(3410)} left`)).toBeTruthy();
    });
    await withStatus(baseStatus({
      device: "cpu", pipeline,
      eval_progress: [{ checkpoint_label: "step-100", group: "g1", labels: ["a", "b", "c", "d"], done: ["a", "b"], current: null, elapsed_s: 60 }],
    }), async () => {
      const block = await screen.findByTestId("training-page-eta");
      expect(within(block).getByText(`Done around ${finishLabel(60)}`)).toBeTruthy();
      expect(within(block).getByText(`${formatEta(60)} left`)).toBeTruthy();
    });
    await withStatus(baseStatus({
      device: "gpu", pipeline,
      run: { kind: "canary", started: "", running: true, external: false, progress: null, log_tail: [] },
    }), async () => {
      expect(await screen.findByTestId("training-page-eta")).toHaveTextContent("Estimating finish time…");
    });
    mockStatus(baseStatus({ pipeline, device: "gpu" }));
    const view = mountPage();
    await screen.findByTestId("training-device");
    expect(screen.queryByTestId("training-page-eta")).toBeNull();
    mockStatus(runningStatus([]));
    view.rerender(<TrainingPage onBack={vi.fn()} />);
    expect(screen.getByTestId("training-disclosure-pipeline")).toHaveProperty("open", false);
    for (const id of ["training-disclosure-datasets", "training-disclosure-evals", "training-disclosure-log"]) {
      expect(screen.getByTestId(id)).toHaveProperty("open", false);
    }
  });
});