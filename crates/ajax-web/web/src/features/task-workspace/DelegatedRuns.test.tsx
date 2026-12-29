import { describe, it, expect, vi, afterEach } from "vitest";
import { render, screen, act, within } from "@testing-library/react";
import DelegatedRuns from "./DelegatedRuns";
import { sessionHash } from "@/shared/lib/routes";
import type { TaskRunView } from "@/shared/lib/api";
import * as api from "@/shared/lib/api";

function run(overrides: Partial<TaskRunView> = {}): TaskRunView {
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
  } as TaskRunView;
}

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("DelegatedRuns", () => {
  it("renders grouped rows with hrefs, labels, state words and the group count", async () => {
    vi.spyOn(api, "fetchTaskRuns").mockResolvedValue([
      run({
        run_id: "run-a",
        session_handle: "web/fix-login~run-a",
        group_id: "plan-1",
        state: "completed",
        artifacts: { prompt: "Polish the api" },
        created_unix_ms: 100,
      }),
      run({
        run_id: "run-b-1",
        group_id: "plan-1",
        state: "failed",
        artifacts: { prompt: "Build the web UI" },
        created_unix_ms: 200,
      }),
      run({
        run_id: "run-b-2",
        session_handle: "web/fix-login~run-b-2",
        group_id: "plan-1",
        state: "completed",
        artifacts: { prompt: "Retry the web UI" },
        created_unix_ms: 300,
      }),
      run({
        run_id: "run-c",
        group_id: "plan-1",
        state: "running",
        artifacts: { prompt: "Write docs" },
        created_unix_ms: 400,
      }),
      run({
        run_id: "run-solo",
        state: "running",
        artifacts: { prompt: "Solo delegation" },
        created_unix_ms: 500,
      }),
    ]);

    render(<DelegatedRuns handle="web/fix-login" />);

    const group = await screen.findByTestId("delegated-run-group");
    expect(group).toHaveAttribute("data-group-id", "plan-1");
    expect(screen.getByTestId("delegated-run-group-header")).toHaveTextContent("plan-1");
    expect(screen.getByTestId("delegated-run-group-header")).toHaveTextContent("2 of 4");

    const rows = within(group).getAllByTestId("delegated-run-row");
    expect(rows).toHaveLength(4);
    expect(within(rows[0]).getByText("Build the web UI")).toBeInTheDocument();
    expect(within(rows[0]).getByText("Failed")).toBeInTheDocument();
    expect(within(rows[1]).getByText("Write docs")).toBeInTheDocument();
    expect(within(rows[1]).getByText("Running")).toBeInTheDocument();
    expect(rows[1]).toHaveAttribute("href", sessionHash("web/fix-login~run-1"));
    expect(within(rows[2]).getByText("Polish the api")).toBeInTheDocument();
    expect(within(rows[2]).getByText("Done")).toBeInTheDocument();
    expect(within(rows[3]).getByText("Retry the web UI")).toBeInTheDocument();
    expect(rows[3]).toHaveAttribute("href", sessionHash("web/fix-login~run-b-2"));

    expect(screen.getAllByTestId("delegated-run-row")).toHaveLength(5);
    expect(screen.getByText("Solo delegation")).toBeInTheDocument();
    expect(screen.getByTestId("delegated-run-others")).toHaveTextContent("Other delegates");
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
    expect(screen.getByTestId("delegated-run-row")).toHaveTextContent("Done");

    await act(async () => {
      await vi.advanceTimersByTimeAsync(15000);
    });
    expect(fetchSpy).toHaveBeenCalledTimes(2);
  });

  it("states read-only in the detail line", async () => {
    vi.spyOn(api, "fetchTaskRuns").mockResolvedValue([
      run({
        run_id: "run-read",
        group_id: "plan-2",
        state: "completed",
        access: "read-only",
        artifacts: { prompt: "Survey" },
        created_unix_ms: 100,
      }),
      run({
        run_id: "run-write",
        group_id: "plan-2",
        state: "failed",
        access: "write",
        artifacts: { prompt: "Fix" },
        created_unix_ms: 200,
      }),
    ]);

    render(<DelegatedRuns handle="web/fix-login" />);

    const group = await screen.findByTestId("delegated-run-group");
    const rows = within(group).getAllByTestId("delegated-run-row");

    expect(within(rows[0]).getByText("Failed")).toHaveClass("tone-error");
    expect(within(rows[0]).getByTestId("delegated-run-detail")).toHaveTextContent(
      "cursor composer-2.5",
    );
    expect(within(rows[1]).getByText("Done")).not.toHaveClass("tone-error");
    expect(within(rows[1]).getByTestId("delegated-run-detail")).toHaveTextContent(
      "cursor composer-2.5 · Read-only",
    );
  });

  it("heads the panel with one live summary line", async () => {
    vi.spyOn(api, "fetchTaskRuns").mockResolvedValue([
      run({ run_id: "run-1", group_id: "plan-4", state: "running", created_unix_ms: 100 }),
      run({ run_id: "run-2", group_id: "plan-4", state: "completed", created_unix_ms: 200 }),
      run({ run_id: "run-3", group_id: "plan-4", state: "failed", created_unix_ms: 300 }),
      run({ run_id: "run-4", group_id: "plan-4", state: "queued", created_unix_ms: 400 }),
    ]);

    render(<DelegatedRuns handle="web/fix-login" />);

    expect(await screen.findByText("Delegates")).toBeInTheDocument();
    expect(screen.getByTestId("delegated-runs-summary")).toHaveTextContent(
      "1 running · 1 queued · 1 failed · 1 done",
    );
  });

  it("shows finished runs collapsed when there are no current runs", async () => {
    vi.spyOn(api, "fetchTaskRuns").mockResolvedValue([]);
    vi.spyOn(api, "fetchFinishedTaskRuns").mockResolvedValue([
      run({
        run_id: "old-1",
        session_handle: "web/fix-login~old-1",
        state: "completed",
        artifacts: { prompt: "Old finished work" },
        created_unix_ms: 100,
      }),
      run({
        run_id: "old-2",
        session_handle: "web/fix-login~old-2",
        state: "failed",
        artifacts: { prompt: "Older finished work" },
        created_unix_ms: 200,
      }),
    ]);

    render(<DelegatedRuns handle="web/fix-login" />);

    const finishedDetails = await screen.findByTestId("delegated-runs-finished");
    expect(screen.getByText("Finished (2)")).toBeInTheDocument();
    expect(finishedDetails).not.toHaveAttribute("open");
    const rows = within(finishedDetails).getAllByTestId("delegated-run-row");
    expect(rows).toHaveLength(2);
    const rowFor = (prompt: string) => rows.find((row) => within(row).queryByText(prompt));
    expect(rowFor("Old finished work")).toHaveAttribute("href", sessionHash("web/fix-login~old-1"));
    expect(rowFor("Older finished work")).toHaveAttribute("href", sessionHash("web/fix-login~old-2"));
  });

  it("keeps finished runs inside the collapsed row and the summary on current runs", async () => {
    vi.spyOn(api, "fetchTaskRuns").mockResolvedValue([
      run({ run_id: "live-1", state: "running", artifacts: { prompt: "Live work" }, created_unix_ms: 100 }),
    ]);
    vi.spyOn(api, "fetchFinishedTaskRuns").mockResolvedValue([
      run({
        run_id: "old-1",
        session_handle: "web/fix-login~old-1",
        state: "completed",
        artifacts: { prompt: "Finished work" },
        created_unix_ms: 200,
      }),
    ]);

    render(<DelegatedRuns handle="web/fix-login" />);

    const finishedDetails = await screen.findByTestId("delegated-runs-finished");
    expect(screen.getByTestId("delegated-runs-summary")).toHaveTextContent("1 running");
    expect(within(finishedDetails).getByText("Finished work")).toBeInTheDocument();
    expect(within(finishedDetails).queryByText("Live work")).not.toBeInTheDocument();
    expect(screen.getByText("Live work")).toBeInTheDocument();
  });

  it("still shows finished runs when the current fetch fails", async () => {
    vi.spyOn(api, "fetchTaskRuns").mockRejectedValue(new Error("boom"));
    vi.spyOn(api, "fetchFinishedTaskRuns").mockResolvedValue([
      run({
        run_id: "old-1",
        session_handle: "web/fix-login~old-1",
        state: "completed",
        artifacts: { prompt: "Surviving finished work" },
        created_unix_ms: 100,
      }),
    ]);

    render(<DelegatedRuns handle="web/fix-login" />);

    const finishedDetails = await screen.findByTestId("delegated-runs-finished");
    expect(screen.getByText("Finished (1)")).toBeInTheDocument();
    expect(within(finishedDetails).getByText("Surviving finished work")).toBeInTheDocument();
  });

  it("refetches finished runs when a current run drops out", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.spyOn(api, "fetchTaskRuns")
      .mockResolvedValueOnce([run({ run_id: "run-1", state: "running", created_unix_ms: 2 })])
      .mockResolvedValue([]);
    const finishedSpy = vi.spyOn(api, "fetchFinishedTaskRuns").mockResolvedValue([]);

    render(<DelegatedRuns handle="web/fix-login" />);

    await vi.waitFor(() => expect(finishedSpy).toHaveBeenCalled());
    const callsBeforeDrop = finishedSpy.mock.calls.length;
    await screen.findByTestId("delegated-runs");

    await act(async () => {
      await vi.advanceTimersByTimeAsync(5000);
    });
    await vi.waitFor(() => expect(finishedSpy.mock.calls.length).toBeGreaterThan(callsBeforeDrop));
  });
});