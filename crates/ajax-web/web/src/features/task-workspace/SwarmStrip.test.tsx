import { describe, it, expect, vi, afterEach } from "vitest";
import { render, screen, fireEvent } from "@testing-library/react";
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
        node_key: "api",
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
      run({ run_id: "a1", group_id: "plan-1", node_key: "api", state: "running" }),
      run({ run_id: "a2", group_id: "plan-1", node_key: "web", state: "failed" }),
      run({ run_id: "b1", group_id: "plan-2", node_key: "docs", state: "queued" }),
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

  it("calls the open handler when tapped", async () => {
    vi.spyOn(api, "fetchTaskRuns").mockResolvedValue([
      run({ group_id: "plan-9", node_key: "api", state: "running" }),
    ]);
    const onOpen = vi.fn();
    render(<SwarmStrip handle="web/strip-tap" onOpen={onOpen} />);

    fireEvent.click(await screen.findByTestId("swarm-strip"));
    expect(onOpen).toHaveBeenCalledTimes(1);
  });
});
