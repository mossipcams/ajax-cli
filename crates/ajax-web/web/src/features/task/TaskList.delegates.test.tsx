import { describe, it, expect, vi } from "vitest";
import { render, screen, within, fireEvent } from "@testing-library/react";
import TaskList from "./TaskList";
import type { BrowserCockpitView, BrowserTaskCard } from "@/shared/lib/types";
import { sessionHash } from "@/shared/lib/routes";

const NOW_SECS = Math.floor(Date.now() / 1000);

function parentCard(delegates?: BrowserTaskCard["delegates"]): BrowserTaskCard {
  return {
    id: "web/parent",
    qualified_handle: "web/parent",
    repo: "web",
    title: "Parent task",
    status: "running",
    last_activity_unix_secs: NOW_SECS,
    actions: [],
    delegates,
  };
}

function cockpitWith(cards: BrowserTaskCard[]): BrowserCockpitView {
  return {
    backend: { authority: "host-native", control_enabled: true },
    repos: { repos: [{ name: "web", attention_items: 0 }] },
    inbox: { items: [] },
    cards,
  };
}

describe("TaskList delegates", () => {
  it("renders delegate rows nested under the parent task row", () => {
    const view = cockpitWith([
      parentCard([
        {
          run_id: "run-a",
          session_handle: "web/parent~run-a",
          label: "api polish",
          group_id: "plan-1",
          state: "running",
          updated_unix_ms: Date.now(),
        },
      ]),
    ]);
    render(<TaskList cockpit={view} />);

    const wrap = screen.getByTestId("task-row-wrap-web/parent");
    const list = within(wrap).getByTestId("task-delegate-list-web/parent");
    expect(list).toHaveClass("task-delegate-list");
    expect(list).toHaveAttribute("aria-label", "Delegates for Parent task");
    expect(within(list).getByTestId("task-delegate-row-run-a")).toHaveTextContent("api polish");
    expect(within(list).getByTestId("task-delegate-row-run-a")).toHaveTextContent("Running");
  });

  it("renders no delegate rows when delegates is empty or missing", () => {
    render(<TaskList cockpit={cockpitWith([parentCard([])])} />);
    expect(screen.queryByTestId("task-delegate-list-web/parent")).toBeNull();

    render(<TaskList cockpit={cockpitWith([parentCard(undefined)])} />);
    expect(screen.queryByTestId("task-delegate-list-web/parent")).toBeNull();
  });

  it("navigates to the child session route without opening the parent", () => {
    const onOpenTask = vi.fn();
    const childHandle = "web/parent~run-b";
    const view = cockpitWith([
      parentCard([
        {
          run_id: "run-b",
          session_handle: childHandle,
          label: "child work",
          group_id: null,
          state: "queued",
          updated_unix_ms: Date.now(),
        },
      ]),
    ]);
    render(<TaskList cockpit={view} onOpenTask={onOpenTask} />);

    const link = screen.getByRole("link", { name: "child work, Waiting" });
    expect(link).toHaveAttribute("href", sessionHash(childHandle));
    fireEvent.click(link);
    expect(onOpenTask).not.toHaveBeenCalled();
  });

  it("uses swarm delegate tones and state words", () => {
    const view = cockpitWith([
      parentCard([
        {
          run_id: "run-running",
          session_handle: "web/parent~run-running",
          label: "active",
          group_id: null,
          state: "running",
          updated_unix_ms: Date.now(),
        },
        {
          run_id: "run-queued",
          session_handle: "web/parent~run-queued",
          label: "blocked",
          group_id: null,
          state: "queued",
          updated_unix_ms: Date.now(),
        },
        {
          run_id: "run-failed",
          session_handle: "web/parent~run-failed",
          label: "boom",
          group_id: null,
          state: "failed",
          updated_unix_ms: Date.now(),
        },
        {
          run_id: "run-done",
          session_handle: "web/parent~run-done",
          label: "shipped",
          group_id: null,
          state: "completed",
          updated_unix_ms: Date.now(),
        },
        {
          run_id: "run-cancelled",
          session_handle: "web/parent~run-cancelled",
          label: "stopped",
          group_id: null,
          state: "cancelled",
          updated_unix_ms: Date.now(),
        },
      ]),
    ]);
    render(<TaskList cockpit={view} />);

    expect(screen.getByTestId("task-delegate-dot-run-running")).toHaveClass("tone-running");
    expect(screen.getByTestId("task-delegate-dot-run-queued")).toHaveClass("tone-waiting");
    expect(screen.getByTestId("task-delegate-dot-run-failed")).toHaveClass("tone-error");
    expect(screen.getByTestId("task-delegate-dot-run-done")).toHaveClass("tone-done");
    expect(screen.getByTestId("task-delegate-dot-run-cancelled")).toHaveClass("tone-muted");

    expect(screen.getByRole("link", { name: "active, Running" })).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "blocked, Waiting" })).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "boom, Failed" })).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "shipped, Done" })).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "stopped, Cancelled" })).toBeInTheDocument();

    const mutedStates = ["Running", "Done", "Cancelled"] as const;
    for (const word of mutedStates) {
      const row = screen.getByRole("link", {
        name: new RegExp(`, ${word}$`),
      });
      const state = within(row).getByText(word, { exact: true });
      expect(state).toHaveClass("delegated-run-state");
      expect(state).not.toHaveClass("tone-waiting");
      expect(state).not.toHaveClass("tone-error");
    }

    const waitingRow = screen.getByRole("link", { name: "blocked, Waiting" });
    expect(within(waitingRow).getByText("Waiting")).toHaveClass("tone-waiting");

    const failedRow = screen.getByRole("link", { name: "boom, Failed" });
    expect(within(failedRow).getByText("Failed")).toHaveClass("tone-error");
  });
});