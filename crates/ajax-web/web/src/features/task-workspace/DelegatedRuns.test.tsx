import { describe, it, expect, vi, afterEach } from "vitest";
import { render, screen, act } from "@testing-library/react";
import DelegatedRuns from "./DelegatedRuns";
import { sessionHash } from "@/shared/lib/routes";
import type { DelegateRunView } from "@/shared/lib/types";
import * as api from "@/shared/lib/api";

function run(overrides: Partial<DelegateRunView> = {}): DelegateRunView {
  return {
    run_id: "run-1",
    task_handle: "web/fix-login",
    session_handle: "web/fix-login~run-1",
    harness: "cursor",
    model: "composer-2.5",
    state: "running",
    isolation: "shared",
    scope: [],
    artifacts: { prompt: "Implement the login fix\nand add tests" },
    created_unix_ms: 1_700_000_000_000,
    updated_unix_ms: 1_700_000_100_000,
    ...overrides,
  };
}

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("DelegatedRuns", () => {
  it("renders rows with correct hrefs, labels and tones for running and failed runs", async () => {
    vi.spyOn(api, "fetchTaskRuns").mockResolvedValue([
      run({
        run_id: "run-a",
        session_handle: "web/fix-login~run-a",
        state: "running",
        harness: "cursor",
        artifacts: { prompt: "Fix the auth bug" },
        created_unix_ms: 2,
      }),
      run({
        run_id: "run-b",
        session_handle: "web/fix-login~run-b",
        state: "failed",
        harness: "codex",
        artifacts: { prompt: "Retry CI" },
        created_unix_ms: 1,
      }),
    ]);

    render(<DelegatedRuns handle="web/fix-login" />);

    await screen.findByTestId("delegated-runs");

    const rows = screen.getAllByTestId("delegated-run-row");
    expect(rows).toHaveLength(2);

    expect(rows[0]).toHaveAttribute("href", sessionHash("web/fix-login~run-a"));
    expect(rows[0]).toContainHTML('class="status-dot tone-running"');
    expect(rows[0]).toHaveTextContent("Fix the auth bug");
    expect(rows[0]).toHaveTextContent("Running · cursor");

    expect(rows[1]).toHaveAttribute("href", sessionHash("web/fix-login~run-b"));
    expect(rows[1]).toContainHTML('class="status-dot tone-error"');
    expect(rows[1]).toHaveTextContent("Retry CI");
    expect(rows[1]).toHaveTextContent("Failed · codex");
  });

  it("renders nothing when runs is empty", async () => {
    vi.spyOn(api, "fetchTaskRuns").mockResolvedValue([]);
    const { container } = render(<DelegatedRuns handle="web/fix-login" />);
    await vi.waitFor(() => expect(api.fetchTaskRuns).toHaveBeenCalled());
    expect(container).toBeEmptyDOMElement();
  });

  it("stops polling after all runs are terminal", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const fetchSpy = vi
      .spyOn(api, "fetchTaskRuns")
      .mockResolvedValueOnce([run({ state: "running", created_unix_ms: 2 })])
      .mockResolvedValueOnce([run({ state: "completed", created_unix_ms: 2 })]);

    render(<DelegatedRuns handle="web/fix-login" />);

    await vi.waitFor(() => expect(fetchSpy).toHaveBeenCalledTimes(1));
    await screen.findByTestId("delegated-runs");

    await act(async () => {
      await vi.advanceTimersByTimeAsync(5000);
    });
    await vi.waitFor(() => expect(fetchSpy).toHaveBeenCalledTimes(2));
    expect(screen.getByTestId("delegated-run-row")).toHaveTextContent("Done · cursor");

    await act(async () => {
      await vi.advanceTimersByTimeAsync(15000);
    });
    expect(fetchSpy).toHaveBeenCalledTimes(2);
  });
});