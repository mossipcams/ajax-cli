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
        node_key: "api",
        group_id: "plan-1",
        state: "completed",
        created_unix_ms: 100,
      }),
      run({
        run_id: "run-b-1",
        node_key: "web",
        group_id: "plan-1",
        state: "failed",
        created_unix_ms: 200,
      }),
      run({
        run_id: "run-b-2",
        session_handle: "web/fix-login~run-b-2",
        node_key: "web",
        group_id: "plan-1",
        state: "completed",
        created_unix_ms: 300,
      }),
      run({
        run_id: "run-c",
        node_key: "docs",
        group_id: "plan-1",
        state: "running",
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
    expect(screen.getByTestId("delegated-run-group-header")).toHaveTextContent("2 of 3");

    const rows = within(group).getAllByTestId("delegated-run-row");
    expect(rows).toHaveLength(3);
    expect(rows[0]).toHaveAttribute("href", sessionHash("web/fix-login~run-1"));
    expect(within(rows[0]).getByText("docs")).toBeInTheDocument();
    expect(within(rows[0]).getByText("Running")).toBeInTheDocument();
    expect(within(rows[1]).getByText("api")).toBeInTheDocument();
    expect(within(rows[1]).getByText("Done")).toBeInTheDocument();
    expect(within(rows[2]).getByText("web")).toBeInTheDocument();
    expect(rows[2]).toHaveAttribute("href", sessionHash("web/fix-login~run-b-2"));

    expect(screen.getAllByTestId("delegated-run-row")).toHaveLength(4);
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

  it("states read-only and verify outcome in the detail line instead of pills", async () => {
    vi.spyOn(api, "fetchTaskRuns").mockResolvedValue([
      run({
        run_id: "run-read",
        node_key: "survey",
        group_id: "plan-2",
        state: "completed",
        access: "read-only",
        artifacts: { prompt: "Survey", verify: { exit: 0, timed_out: false, tail: "ok" } },
        created_unix_ms: 100,
      }),
      run({
        run_id: "run-write",
        node_key: "fix",
        group_id: "plan-2",
        state: "failed",
        access: "write",
        artifacts: { prompt: "Fix", verify: { exit: 2, timed_out: false, tail: "boom" } },
        created_unix_ms: 200,
      }),
    ]);

    render(<DelegatedRuns handle="web/fix-login" />);

    const group = await screen.findByTestId("delegated-run-group");
    const rows = within(group).getAllByTestId("delegated-run-row");

    expect(within(rows[0]).getByText("Failed")).toHaveClass("tone-error");
    expect(within(rows[0]).getByTestId("delegated-run-detail")).toHaveTextContent(
      "cursor composer-2.5 · Verify failed (2)",
    );
    expect(within(rows[1]).getByText("Done")).not.toHaveClass("tone-error");
    expect(within(rows[1]).getByTestId("delegated-run-detail")).toHaveTextContent(
      "cursor composer-2.5 · Read-only · Verify passed",
    );
    expect(screen.queryByTestId("delegated-run-verify")).toBeNull();
    expect(screen.queryByTestId("delegated-run-read-only")).toBeNull();
  });

  it("names the dependencies a waiting node still waits on", async () => {
    vi.spyOn(api, "fetchTaskRuns").mockResolvedValue([
      run({ run_id: "run-a", node_key: "a", group_id: "plan-3", state: "running", created_unix_ms: 100 }),
      run({ run_id: "run-e", node_key: "e", group_id: "plan-3", state: "completed", created_unix_ms: 150 }),
      run({
        run_id: "run-b",
        node_key: "b",
        group_id: "plan-3",
        state: "queued",
        depends_on: ["a", "c"],
        created_unix_ms: 200,
      }),
      run({
        run_id: "run-f",
        node_key: "f",
        group_id: "plan-3",
        state: "queued",
        depends_on: ["e"],
        created_unix_ms: 400,
      }),
    ]);

    render(<DelegatedRuns handle="web/fix-login" />);

    const group = await screen.findByTestId("delegated-run-group");
    const rows = within(group).getAllByTestId("delegated-run-row");

    expect(within(rows[1]).getByText("Waiting")).toBeInTheDocument();
    expect(within(rows[1]).getByTestId("delegated-run-detail")).toHaveTextContent("After a, c");
    expect(within(rows[2]).getByText("Queued")).toBeInTheDocument();
    expect(within(rows[2]).getByTestId("delegated-run-detail")).not.toHaveTextContent("After");
  });

  it("heads the panel with one live summary line", async () => {
    vi.spyOn(api, "fetchTaskRuns").mockResolvedValue([
      run({ run_id: "run-1", group_id: "plan-4", node_key: "a", state: "running", created_unix_ms: 100 }),
      run({ run_id: "run-2", group_id: "plan-4", node_key: "b", state: "completed", created_unix_ms: 200 }),
      run({ run_id: "run-3", group_id: "plan-4", node_key: "c", state: "failed", created_unix_ms: 300 }),
      run({
        run_id: "run-4",
        group_id: "plan-4",
        node_key: "d",
        state: "queued",
        depends_on: ["a"],
        created_unix_ms: 400,
      }),
    ]);

    render(<DelegatedRuns handle="web/fix-login" />);

    expect(await screen.findByText("Delegates")).toBeInTheDocument();
    expect(screen.getByTestId("delegated-runs-summary")).toHaveTextContent(
      "1 running · 1 waiting · 1 failed · 1 done",
    );
  });
});
