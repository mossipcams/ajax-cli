import { describe, it, expect, vi, afterEach } from "vitest";
import { render, screen, fireEvent, act } from "@testing-library/react";
import SwarmStrip from "./SwarmStrip";
import type { TaskRunView } from "@/shared/lib/api";
import * as api from "@/shared/lib/api";

function run(overrides: Partial<TaskRunView> = {}): TaskRunView {
  return {
    run_id: "run-1",
    task_handle: "web/fix-login",
    session_handle: "web/fix-login~run-1",
    harness: "cursor",
    model: "auto",
    state: "running",
    isolation: "shared",
    scope: [],
    artifacts: { prompt: "Implement the login fix" },
    created_unix_ms: 1_700_000_000_000,
    updated_unix_ms: 1_700_000_100_000,
    ...overrides,
  } as TaskRunView;
}

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("SwarmStrip", () => {
  it("renders nothing without runs", async () => {
    vi.spyOn(api, "fetchTaskRuns").mockResolvedValue([]);
    render(<SwarmStrip handle="web/strip-none" onOpen={vi.fn()} />);
    await vi.waitFor(() => expect(api.fetchTaskRuns).toHaveBeenCalled());
    expect(screen.queryByTestId("swarm-strip")).toBeNull();
  });

  it("renders nothing once every group settled more than ten minutes ago", async () => {
    vi.spyOn(api, "fetchTaskRuns").mockResolvedValue([
      run({
        group_id: "plan-old",
        state: "completed",
        updated_unix_ms: Date.now() - 11 * 60_000,
      }),
    ]);
    render(<SwarmStrip handle="web/strip-settled" onOpen={vi.fn()} />);
    await vi.waitFor(() => expect(api.fetchTaskRuns).toHaveBeenCalled());
    expect(screen.queryByTestId("swarm-strip")).toBeNull();
  });

  it("summarises the relevant group with its done count and failures", async () => {
    vi.spyOn(api, "fetchTaskRuns").mockResolvedValue([
      run({ run_id: "a1", group_id: "plan-1", state: "running" }),
      run({ run_id: "a2", group_id: "plan-1", state: "failed" }),
      run({ run_id: "b1", group_id: "plan-2", state: "queued" }),
    ]);
    render(<SwarmStrip handle="web/strip-group" onOpen={vi.fn()} />);

    expect(await screen.findByTestId("swarm-strip")).toBeInTheDocument();
    expect(screen.getByTestId("swarm-strip-text")).toHaveTextContent("plan-1 · 0 of 2 done");
    expect(screen.getByTestId("swarm-strip-text")).toHaveTextContent("· 1 failed");
    expect(screen.getByTestId("swarm-strip-text")).toHaveTextContent("· +1 group");
    expect(screen.getByTestId("swarm-strip")).toHaveAttribute(
      "aria-label",
      expect.stringContaining("plan-1"),
    );
  });

  it("summarises ungrouped runs", async () => {
    vi.spyOn(api, "fetchTaskRuns").mockResolvedValue([
      run({ run_id: "s1", state: "running", created_unix_ms: 1 }),
      run({ run_id: "s2", state: "running", created_unix_ms: 2 }),
    ]);
    render(<SwarmStrip handle="web/strip-solo" onOpen={vi.fn()} />);

    expect(await screen.findByTestId("swarm-strip-text")).toHaveTextContent(
      "Delegates · 2 running",
    );
  });

  it("shows a run started while watching", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.spyOn(api, "fetchTaskRuns")
      .mockResolvedValueOnce([])
      .mockResolvedValueOnce([])
      .mockResolvedValue([run({ run_id: "late-1", state: "running" })]);
    render(<SwarmStrip handle="web/strip-watch" onOpen={vi.fn()} watch />);
    await act(async () => { await Promise.resolve(); });
    expect(screen.queryByTestId("swarm-strip")).toBeNull();
    await act(async () => {
      vi.advanceTimersByTime(5000);
    });
    await act(async () => { await Promise.resolve(); });
    expect(screen.getByTestId("swarm-strip")).toBeInTheDocument();
  });

  it("refreshes once when watching stops then stops polling", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const fetchTaskRuns = vi.spyOn(api, "fetchTaskRuns").mockResolvedValue([]);
    const { rerender } = render(<SwarmStrip handle="web/strip-watch-stop" onOpen={vi.fn()} watch />);
    await act(async () => { await Promise.resolve(); });
    const before = fetchTaskRuns.mock.calls.length;
    rerender(<SwarmStrip handle="web/strip-watch-stop" onOpen={vi.fn()} />);
    await act(async () => { await Promise.resolve(); });
    expect(fetchTaskRuns).toHaveBeenCalledTimes(before + 1);
    await act(async () => {
      vi.advanceTimersByTime(15000);
    });
    await act(async () => { await Promise.resolve(); });
    expect(fetchTaskRuns).toHaveBeenCalledTimes(before + 1);
  });

  it("stops polling on unmount while watching", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const fetchTaskRuns = vi.spyOn(api, "fetchTaskRuns").mockResolvedValue([]);
    const { unmount } = render(<SwarmStrip handle="web/strip-watch-unmount" onOpen={vi.fn()} watch />);
    await act(async () => { await Promise.resolve(); });
    const before = fetchTaskRuns.mock.calls.length;
    unmount();
    await act(async () => { await Promise.resolve(); });
    await act(async () => {
      vi.advanceTimersByTime(15000);
    });
    await act(async () => { await Promise.resolve(); });
    expect(fetchTaskRuns).toHaveBeenCalledTimes(before);
  });

  it("calls the open handler when tapped", async () => {
    vi.spyOn(api, "fetchTaskRuns").mockResolvedValue([
      run({ group_id: "plan-9", state: "running" }),
    ]);
    const onOpen = vi.fn();
    render(<SwarmStrip handle="web/strip-tap" onOpen={onOpen} />);

    fireEvent.click(await screen.findByTestId("swarm-strip"));
    expect(onOpen).toHaveBeenCalledTimes(1);
  });
});
