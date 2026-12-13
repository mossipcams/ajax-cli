import { describe, it, expect, vi, afterEach } from "vitest";
import { render, screen, act, within } from "@testing-library/react";
import DelegatedRuns from "./DelegatedRuns";
import { sessionHash } from "@/shared/lib/routes";
import type { DelegateRunView } from "@/shared/lib/types";
import * as api from "@/shared/lib/api";

type RunFixture = Omit<DelegateRunView, "artifacts"> & {
  artifacts: DelegateRunView["artifacts"] & {
    verify?: { exit: number | null; timed_out: boolean; tail: string };
  };
  access?: "write" | "read-only";
  group_id?: string | null;
  node_key?: string | null;
  depends_on?: string[];
};

function run(overrides: Partial<RunFixture> = {}): RunFixture {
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

  it("groups runs by group_id with a k of n done header", async () => {
    vi.spyOn(api, "fetchTaskRuns").mockResolvedValue([
      run({
        run_id: "run-a",
        session_handle: "web/fix-login~run-a",
        node_key: "a",
        group_id: "plan-1",
        state: "completed",
        created_unix_ms: 100,
      }),
      run({
        run_id: "run-b-1",
        node_key: "b",
        group_id: "plan-1",
        state: "failed",
        created_unix_ms: 200,
      }),
      run({
        run_id: "run-b-2",
        node_key: "b",
        group_id: "plan-1",
        state: "completed",
        created_unix_ms: 300,
      }),
      run({
        run_id: "run-c",
        node_key: "c",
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
    expect(screen.getByTestId("delegated-run-group-header")).toHaveTextContent("2 of 3 done");

    const rows = within(group).getAllByTestId("delegated-run-row");
    expect(rows).toHaveLength(4);
    expect(rows[0]).toHaveAttribute("href", sessionHash("web/fix-login~run-a"));
    expect(within(rows[0]).getByText("a")).toBeInTheDocument();
    expect(within(rows[2]).getByText("b")).toBeInTheDocument();
    expect(within(rows[3]).getByText("c")).toBeInTheDocument();

    expect(screen.getAllByTestId("delegated-run-row")).toHaveLength(5);
    expect(screen.getByText("Solo delegation")).toBeInTheDocument();
  });

  it("shows read-only and verify badges on grouped rows", async () => {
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

    expect(within(rows[0]).getByTestId("delegated-run-read-only")).toHaveTextContent("read-only");
    expect(within(rows[0]).getByTestId("delegated-run-verify")).toHaveTextContent("verify ✓");
    expect(within(rows[1]).queryByTestId("delegated-run-read-only")).toBeNull();
    expect(within(rows[1]).getByTestId("delegated-run-verify")).toHaveTextContent("verify ✗ 2");
  });

  it("lists unmet dependencies for queued grouped runs", async () => {
    vi.spyOn(api, "fetchTaskRuns").mockResolvedValue([
      run({
        run_id: "run-a",
        node_key: "a",
        group_id: "plan-3",
        state: "running",
        created_unix_ms: 100,
      }),
      run({
        run_id: "run-e",
        node_key: "e",
        group_id: "plan-3",
        state: "completed",
        created_unix_ms: 150,
      }),
      run({
        run_id: "run-b",
        node_key: "b",
        group_id: "plan-3",
        state: "queued",
        depends_on: ["a", "c"],
        created_unix_ms: 200,
      }),
      run({
        run_id: "run-d",
        node_key: "d",
        group_id: "plan-3",
        state: "queued",
        depends_on: ["a"],
        created_unix_ms: 300,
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

    expect(within(rows[2]).getByTestId("delegated-run-waits")).toHaveTextContent("waits on a, c");
    expect(within(rows[3]).getByTestId("delegated-run-waits")).toHaveTextContent("waits on a");
    expect(within(rows[4]).queryByTestId("delegated-run-waits")).toBeNull();
    expect(within(rows[0]).queryByTestId("delegated-run-waits")).toBeNull();
  });
});
