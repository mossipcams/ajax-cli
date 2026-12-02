import { describe, it, expect } from "vitest";
import { render, screen, within } from "@testing-library/react";
import TaskList from "./TaskList";
import type { BrowserCockpitView, BrowserTaskCard } from "@/shared/lib/types";

const NOW_SECS = Math.floor(Date.now() / 1000);

function card(
  handle: string,
  status: string,
  attention?: BrowserTaskCard["attention"],
): BrowserTaskCard {
  return {
    id: handle,
    qualified_handle: handle,
    repo: handle.split("/")[0],
    title: handle,
    status,
    attention,
    last_activity_unix_secs: NOW_SECS - 60,
    actions: [],
  } as BrowserTaskCard;
}

function cockpitWith(cards: BrowserTaskCard[]): BrowserCockpitView {
  return {
    backend: { authority: "host-native", control_enabled: true },
    repos: { repos: [] },
    inbox: { items: [] },
    cards,
  } as unknown as BrowserCockpitView;
}

function listSequence(): string[] {
  const headings = screen
    .queryAllByRole("heading")
    .map((el) => ({ el, label: `heading:${el.textContent}` }));
  const rows = screen
    .queryAllByRole("button", { name: /^(web|api)\// })
    .map((el) => ({ el, label: `row:${el.getAttribute("data-handle")}` }));
  return [...headings, ...rows]
    .sort((a, b) =>
      a.el.compareDocumentPosition(b.el) & Node.DOCUMENT_POSITION_FOLLOWING
        ? -1
        : 1,
    )
    .map((item) => item.label);
}

describe("TaskList attention order", () => {
  it("lists needs-you and review rows first with no group headings, keeping sort order within each band", () => {
    render(
      <TaskList
        cockpit={cockpitWith([
          card("web/review", "idle", "review"),
          card("web/error", "error", "needs-you"),
          card("web/run", "running", "active"),
          card("api/wait", "waiting", "needs-you"),
          card("web/wait-active", "waiting", "active"),
          card("api/idle", "idle", "idle"),
        ])}
      />,
    );

    expect(listSequence()).toEqual([
      "row:api/wait",
      "row:web/error",
      "row:web/review",
      "row:web/run",
      "row:web/wait-active",
      "row:api/idle",
    ]);

    const tasks = screen.getByRole("region", { name: "Tasks" });
    expect(within(tasks).queryAllByRole("heading")).toEqual([]);
  });

  it("keeps a waiting task with active attention below needs-you rows", () => {
    render(
      <TaskList
        cockpit={cockpitWith([
          card("api/wait", "waiting", "needs-you"),
          card("web/wait-active", "waiting", "active"),
        ])}
      />,
    );

    expect(listSequence()).toEqual([
      "row:api/wait",
      "row:web/wait-active",
    ]);
  });

  it("lists cards without an attention field after needs-you rows", () => {
    render(
      <TaskList
        cockpit={cockpitWith([
          card("web/plain", "running"),
          card("api/wait", "waiting", "needs-you"),
        ])}
      />,
    );

    expect(listSequence()).toEqual([
      "row:api/wait",
      "row:web/plain",
    ]);
  });

  it("renders no headings when every row needs the operator", () => {
    render(
      <TaskList
        cockpit={cockpitWith([
          card("web/error", "error", "needs-you"),
          card("api/review", "idle", "review"),
        ])}
      />,
    );

    expect(screen.queryAllByRole("heading")).toEqual([]);
    expect(listSequence()).toEqual([
      "row:web/error",
      "row:api/review",
    ]);
  });

  it("shows no headings when no row needs the operator", () => {
    render(
      <TaskList
        cockpit={cockpitWith([
          card("web/run", "running", "active"),
          card("api/idle", "idle", "idle"),
        ])}
      />,
    );

    expect(screen.queryByRole("heading")).toBeNull();
    expect(listSequence()).toEqual(["row:web/run", "row:api/idle"]);
  });

  it("keeps running cards in calm order when attention shifts between active and review", () => {
    const { rerender } = render(
      <TaskList
        cockpit={cockpitWith([
          card("web/a", "running", "active"),
          card("web/b", "running", "review"),
        ])}
      />,
    );

    expect(listSequence()).toEqual(["row:web/a", "row:web/b"]);

    rerender(
      <TaskList
        cockpit={cockpitWith([
          card("web/a", "running", "review"),
          card("web/b", "running", "active"),
        ])}
      />,
    );

    expect(listSequence()).toEqual(["row:web/a", "row:web/b"]);
  });
});
