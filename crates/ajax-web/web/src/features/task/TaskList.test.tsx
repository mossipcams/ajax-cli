import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Profiler } from "react";
import { describe, it, expect, vi, afterEach, beforeEach } from "vitest";
import { act, render, fireEvent, screen, within, waitFor } from "@testing-library/react";
import * as api from "@/shared/lib/api";
import { readOrderedStylesSource } from "@/shared/lib/styleSources";
import TaskList from "./TaskList";
import type { BrowserCockpitView, BrowserTaskCard } from "@/shared/lib/types";

const stylesSource = readOrderedStylesSource(
  join(dirname(fileURLToPath(import.meta.url)), "../.."),
);

const NOW_SECS = Math.floor(Date.now() / 1000);

const frames = new Map<number, FrameRequestCallback>();
let nextFrameId = 1;

function flushFrames() {
  const pending = [...frames.values()];
  frames.clear();
  pending.forEach((callback) => callback(0));
}

function swipeRowLeft(row: HTMLElement, distance = 200) {
  fireEvent.touchStart(row, { touches: [{ clientX: 320, clientY: 40 }] });
  fireEvent.touchMove(row, { touches: [{ clientX: 320 - distance, clientY: 40 }] });
  fireEvent.touchEnd(row, { changedTouches: [{ clientX: 320 - distance, clientY: 40 }] });
}

function swipeWrapRight(wrap: HTMLElement, distance = 200) {
  fireEvent.touchStart(wrap, { touches: [{ clientX: 120, clientY: 40 }] });
  fireEvent.touchMove(wrap, { touches: [{ clientX: 120 + distance, clientY: 40 }] });
  fireEvent.touchEnd(wrap, { changedTouches: [{ clientX: 120 + distance, clientY: 40 }] });
}

const cockpit: BrowserCockpitView = {
  backend: { authority: "host-native", control_enabled: true },
  repos: {
    repos: [
      { name: "web", attention_items: 2 },
      { name: "api", attention_items: 0 },
    ],
  },
  inbox: { items: [] },
  cards: [
    {
      id: "web/a",
      qualified_handle: "web/a",
      repo: "web",
      title: "A",
      status: "error",
      status_explanation: "CI failed",
      last_activity_unix_secs: NOW_SECS - 60,
      actions: [
        { action: "resume", label: "Resume", destructive: false, confirmation_required: false },
        { action: "fix-ci", label: "Fix CI", destructive: false, confirmation_required: false },
        { action: "drop", label: "Drop", destructive: true, confirmation_required: true },
      ],
    },
    {
      id: "web/b",
      qualified_handle: "web/b",
      repo: "web",
      title: "B",
      status: "running",
      status_explanation: "Agent working",
      last_activity_unix_secs: NOW_SECS - 300,
      actions: [
        { action: "resume", label: "Resume", destructive: false, confirmation_required: false },
      ],
    },
    {
      id: "api/c",
      qualified_handle: "api/c",
      repo: "api",
      title: "C",
      status: "idle",
      last_activity_unix_secs: 0,
      actions: [],
    },
  ],
};

function rowCard(
  handle: string,
  status: BrowserTaskCard["status"],
  lastActivity: number,
  actions: BrowserTaskCard["actions"] = [],
): BrowserTaskCard {
  return {
    id: handle,
    qualified_handle: handle,
    repo: "web",
    title: handle,
    status,
    last_activity_unix_secs: lastActivity,
    actions,
  };
}

function cockpitWith(cards: BrowserTaskCard[]): BrowserCockpitView {
  return { ...cockpit, cards };
}

function rowOrder() {
  return screen
    .getAllByRole("button")
    .filter((element) => element.classList.contains("task-row"))
    .map((row) => row.getAttribute("data-handle"));
}

const dropAction: BrowserTaskCard["actions"] = [
  { action: "drop", label: "Drop", destructive: true, confirmation_required: true },
];

function revealWebA(view: BrowserCockpitView = cockpit) {
  render(<TaskList cockpit={view} />);
  const wrap = screen.getByTestId("task-row-wrap-web/a");
  const row = screen.getByRole("button", { name: /web\/a/ });
  swipeRowLeft(row);
  expect(wrap).toHaveClass("is-revealed-wrap");
  return { wrap, row };
}

function dropOnlyCockpit(
  handle: string,
  title: string,
  status: BrowserTaskCard["status"] = "idle",
  lastActivity = 0,
): BrowserCockpitView {
  return {
    ...cockpit,
    cards: [
      {
        id: handle,
        qualified_handle: handle,
        repo: "web",
        title,
        status,
        last_activity_unix_secs: lastActivity,
        actions: dropAction,
      },
    ],
  };
}

const sortInitial = [
  rowCard("web/x", "running", NOW_SECS - 60),
  rowCard("web/y", "idle", NOW_SECS - 30),
  rowCard("web/z", "running", NOW_SECS - 120),
];
const sortReshuffled = [
  rowCard("web/x", "idle", NOW_SECS - 60),
  rowCard("web/y", "running", NOW_SECS - 30),
  rowCard("web/z", "running", NOW_SECS - 120),
];

function stubAnimate() {
  const proto = Element.prototype as unknown as { animate?: unknown };
  const animations = new Map<Element, { onfinish: (() => void) | null }>();
  const originalAnimate = proto.animate;
  proto.animate = vi.fn(function (this: Element) {
    const animation = { onfinish: null as (() => void) | null };
    animations.set(this, animation);
    return animation;
  });
  return {
    animations,
    restore() {
      if (originalAnimate === undefined) delete proto.animate;
      else proto.animate = originalAnimate;
    },
  };
}

const filterCockpit: BrowserCockpitView = {
  ...cockpit,
  cards: [
    { id: "web/x", qualified_handle: "web/x", repo: "web", title: "X", status: "running", attention: "active", last_activity_unix_secs: 0, actions: [] },
    { id: "api/w", qualified_handle: "api/w", repo: "api", title: "W", status: "waiting", attention: "needs-you", last_activity_unix_secs: 0, actions: [] },
    { id: "api/i", qualified_handle: "api/i", repo: "api", title: "I", status: "idle", attention: "idle", last_activity_unix_secs: 0, actions: [] },
  ],
};

describe("TaskList", () => {
  afterEach(() => {
    vi.useRealTimers();
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      value: "visible",
    });
  });

  it("pauses the relative-time ticker while the document is hidden", () => {
    vi.useFakeTimers();
    const baseSecs = Math.floor(Date.now() / 1000);
    vi.setSystemTime(baseSecs * 1000);

    render(<TaskList cockpit={cockpit} />);
    const rowB = screen.getByRole("button", { name: /web\/b/ });
    expect(rowB).toHaveTextContent("5m ago");

    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      value: "hidden",
    });
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });

    act(() => {
      vi.advanceTimersByTime(65 * 60_000);
    });
    expect(rowB).toHaveTextContent("5m ago");

    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      value: "visible",
    });
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(rowB).toHaveTextContent("1h ago");
  });

  it("shows relative last-activity time on task rows and omits it when unset", () => {
    render(<TaskList cockpit={cockpit} />);
    const rowB = screen.getByRole("button", { name: /web\/b/ });
    expect(rowB).toHaveTextContent("5m ago");
    const rowC = screen.getByRole("button", { name: /api\/c/ });
    expect(rowC).not.toHaveTextContent("ago");
  });

  it("renders every card as a calm row with inline non-destructive actions only", () => {
    render(<TaskList cockpit={cockpit} />);
    expect(screen.queryByRole("region", { name: "Needs you" })).toBeNull();
    const wrap = screen.getByTestId("task-row-wrap-web/a");
    const webARow = screen.getByRole("button", { name: /web\/a/ });
    expect(webARow).toHaveClass("task-row");
    expect(webARow).not.toHaveClass("is-inbox");
    expect(webARow).not.toHaveClass("is-next");
    expect(webARow).toHaveAttribute("data-handle", "web/a");
    expect(screen.getByText("CI failed")).toBeInTheDocument();
    expect(wrap).not.toHaveClass("is-revealed-wrap");
    expect(within(wrap).getByRole("button", { name: "Fix CI" })).toBeInTheDocument();
    expect(within(webARow).getByRole("button", { name: "Fix CI" })).toBeInTheDocument();
    expect(screen.queryByText("Open")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Resume" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Drop" })).not.toBeInTheDocument();
    expect(wrap).not.toHaveClass("is-revealed-wrap");
  });

  it("exposes Drop after a left swipe even when non-drop actions precede it", () => {
    const { wrap, row } = revealWebA();
    expect(row).toHaveClass("is-revealed");
    expect(within(wrap).getByRole("button", { name: "Drop" })).toBeInTheDocument();
    expect(within(wrap).getByRole("button", { name: "Fix CI" })).toBeInTheDocument();
  });

  it("closes a revealed row on swipe right", () => {
    const { wrap, row } = revealWebA();
    swipeWrapRight(wrap);
    expect(wrap).not.toHaveClass("is-revealed-wrap");
    expect(row).not.toHaveClass("is-revealed");
    expect(row.style.transform).toBe("translateX(0px)");
  });

  it("closes the previously revealed row when another row is revealed", () => {
    const twoReveal: BrowserCockpitView = {
      ...cockpit,
      cards: [
        cockpit.cards[0],
        {
          ...cockpit.cards[1],
          actions: [
            {
              action: "drop",
              label: "Drop",
              destructive: true,
              confirmation_required: true,
            },
          ],
        },
        cockpit.cards[2],
      ],
    };
    render(<TaskList cockpit={twoReveal} />);
    const wrapA = screen.getByTestId("task-row-wrap-web/a");
    const rowA = screen.getByRole("button", { name: /web\/a/ });
    const wrapB = screen.getByTestId("task-row-wrap-web/b");
    const rowB = screen.getByRole("button", { name: /web\/b/ });

    swipeRowLeft(rowA);
    expect(wrapA).toHaveClass("is-revealed-wrap");

    swipeRowLeft(rowB);
    expect(wrapA).not.toHaveClass("is-revealed-wrap");
    expect(wrapB).toHaveClass("is-revealed-wrap");
  });

  it("1630 closes a revealed row when a pointer goes down outside the row", () => {
    const { wrap, row } = revealWebA();
    fireEvent.pointerDown(document.body);
    expect(wrap).not.toHaveClass("is-revealed-wrap");
    expect(row).not.toHaveClass("is-revealed");
    expect(row.style.transform).toBe("translateX(0px)");
  });

  it("1630 closes a revealed row on a tap outside the row", () => {
    const { wrap, row } = revealWebA();
    fireEvent.click(screen.getByRole("region", { name: "Tasks" }));
    expect(wrap).not.toHaveClass("is-revealed-wrap");
    expect(row).not.toHaveClass("is-revealed");
  });

  it("1612 tapping another row closes the revealed row instead of opening the tapped task", () => {
    const onOpenTask = vi.fn();
    render(<TaskList cockpit={cockpit} onOpenTask={onOpenTask} />);
    const wrapA = screen.getByTestId("task-row-wrap-web/a");
    const rowA = screen.getByRole("button", { name: /web\/a/ });
    const rowB = screen.getByRole("button", { name: /web\/b/ });
    swipeRowLeft(rowA);
    expect(wrapA).toHaveClass("is-revealed-wrap");

    fireEvent.click(rowB);
    expect(wrapA).not.toHaveClass("is-revealed-wrap");
    expect(rowA).not.toHaveClass("is-revealed");
    expect(onOpenTask).not.toHaveBeenCalled();

    fireEvent.click(rowB);
    expect(onOpenTask).toHaveBeenCalledWith("web/b");
  });

  it("#1831 cold dashboard row Drop uses cockpit card git for confirm", () => {
    const dropOnly = {
      ...cockpit,
      cards: [{ ...cockpit.cards[0], git: { unpushed_commits: 2, dirty: false } }],
    };
    const onResult = vi.fn();
    render(<TaskList cockpit={dropOnly} onResult={onResult} />);
    const wrap = screen.getByTestId("task-row-wrap-web/a");
    const row = screen.getByRole("button", { name: /web\/a/ });
    swipeRowLeft(row);
    fireEvent.click(within(wrap).getByRole("button", { name: "Drop" }));
    expect(onResult).toHaveBeenCalledWith(
      "Drop web/a? 2 unpushed commits will be deleted.",
      null,
      false,
      expect.objectContaining({ pendingConfirm: expect.anything() }),
    );
  });

  it("1630 cancelling the inline Drop confirmation closes the revealed row", () => {
    const dropOnly = { ...cockpit, cards: [cockpit.cards[0]] };
    const onResult = vi.fn();
    const view = (pendingConfirmAction: string | null) => (
      <TaskList
        cockpit={dropOnly}
        onResult={onResult}
        pendingConfirmAction={pendingConfirmAction}
      />
    );
    const { rerender } = render(view(null));
    const wrap = screen.getByTestId("task-row-wrap-web/a");
    const row = screen.getByRole("button", { name: /web\/a/ });
    swipeRowLeft(row);
    fireEvent.click(within(wrap).getByRole("button", { name: "Drop" }));
    expect(onResult).toHaveBeenCalledWith(
      "Confirm Drop for web/a?",
      null,
      false,
      expect.objectContaining({ pendingConfirm: expect.anything() }),
    );

    rerender(view("drop"));
    expect(wrap).toHaveClass("is-revealed-wrap");

    rerender(view(null));
    expect(wrap).not.toHaveClass("is-revealed-wrap");
    expect(row).not.toHaveClass("is-revealed");
  });

  it("auto-hides a settled reveal after ten seconds", () => {
    vi.useFakeTimers();
    const { wrap, row } = revealWebA();
    act(() => {
      vi.advanceTimersByTime(10_000);
    });
    expect(wrap).not.toHaveClass("is-revealed-wrap");
    expect(row).not.toHaveClass("is-revealed");
  });

  it("does not auto-hide while drop confirm is pending for that row", () => {
    vi.useFakeTimers();
    const onResult = vi.fn();
    render(
      <TaskList cockpit={dropOnlyCockpit("web/drop", "Drop me", "error", NOW_SECS)} onResult={onResult} />,
    );
    const wrap = screen.getByTestId("task-row-wrap-web/drop");
    swipeRowLeft(screen.getByRole("button", { name: /web\/drop/ }));
    fireEvent.click(within(wrap).getByRole("button", { name: "Drop" }));
    expect(onResult).toHaveBeenCalled();

    act(() => {
      vi.advanceTimersByTime(10_000);
    });
    expect(wrap).toHaveClass("is-revealed-wrap");
  });

  it("renders one unified task list without an Active/Idle split", () => {
    render(<TaskList cockpit={cockpit} />);
    const tasks = screen.getByRole("region", { name: "Tasks" });
    expect(within(tasks).queryByRole("group")).toBeNull();
    expect(within(tasks).queryByText("Active")).toBeNull();
    expect(within(tasks).getByRole("button", { name: /web\/a/ })).toBeInTheDocument();
    expect(within(tasks).getByRole("button", { name: /web\/b/ })).toBeInTheDocument();
    expect(within(tasks).getByRole("button", { name: /api\/c/ })).toBeInTheDocument();
    expect(screen.queryByRole("navigation")).toBeNull();
    expect(screen.queryByRole("button", { name: "All" })).toBeNull();
  });

  it("filters the list with live counts and says so when nothing matches", () => {
    const { rerender } = render(<TaskList cockpit={filterCockpit} />);
    const option = (name: string) => screen.getByRole("radio", { name });
    expect(option("All 3")).toBeChecked();

    fireEvent.click(option("Needs you 1"));
    expect(screen.getByTestId("task-row-wrap-api/w")).toBeInTheDocument();
    expect(screen.queryByTestId("task-row-wrap-web/x")).toBeNull();

    fireEvent.click(option("Running 1"));
    expect(screen.getByTestId("task-row-wrap-web/x")).toBeInTheDocument();
    expect(screen.queryByTestId("task-row-wrap-api/w")).toBeNull();

    rerender(<TaskList cockpit={{ ...filterCockpit, cards: filterCockpit.cards.slice(1) }} />);
    expect(screen.getByText("Nothing is running.")).toBeInTheDocument();
  });

  it("shows every task and no filter when only one task is left", () => {
    const { rerender } = render(<TaskList cockpit={filterCockpit} />);
    fireEvent.click(screen.getByRole("radio", { name: "Running 1" }));
    rerender(<TaskList cockpit={{ ...filterCockpit, cards: [filterCockpit.cards[1]] }} />);
    expect(screen.queryByRole("radio")).toBeNull();
    expect(screen.getByTestId("task-row-wrap-api/w")).toBeInTheDocument();
  });

  it("offers Drop from the row menu and arms the confirm without opening the task", () => {
    const onOpenTask = vi.fn();
    const onResult = vi.fn();
    render(<TaskList cockpit={cockpit} onOpenTask={onOpenTask} onResult={onResult} />);
    const wrap = screen.getByTestId("task-row-wrap-web/a");
    fireEvent.click(within(wrap).getByRole("button", { name: "More actions" }));
    expect(screen.getByRole("menuitem", { name: "Fix CI" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("menuitem", { name: "Drop" }));
    expect(onResult).toHaveBeenCalledWith(
      expect.stringContaining("web/a"),
      null,
      false,
      expect.objectContaining({
        pendingConfirm: expect.objectContaining({ handle: "web/a" }),
      }),
    );
    expect(onOpenTask).not.toHaveBeenCalled();
  });

  it("shows the concrete status_explanation on active rows (Option A)", () => {
    render(<TaskList cockpit={cockpit} />);
    const rowA = screen.getByRole("button", { name: /web\/a/ });
    expect(within(rowA).getByText("CI failed")).toHaveClass("task-row-status");
    expect(rowA).toHaveClass("tone-error");
    const rowB = screen.getByRole("button", { name: /web\/b/ });
    expect(within(rowB).getByText("Agent working")).toHaveClass("task-row-status");
    expect(rowB).toHaveClass("tone-running");
  });

  it("shows last_reply under the status line when present and omits it when absent", () => {
    const withReply: BrowserCockpitView = {
      ...cockpit,
      cards: [
        { ...cockpit.cards[0], last_reply: "Fixed the failing test and updated the docs." },
        cockpit.cards[2],
      ],
    };
    render(<TaskList cockpit={withReply} />);
    const rowA = screen.getByRole("button", { name: /web\/a/ });
    const reply = within(rowA).getByText("Fixed the failing test and updated the docs.");
    expect(reply).toHaveClass("task-row-reply");
    expect(within(rowA).getByText("CI failed")).toHaveClass("task-row-status");
    const rowC = screen.getByRole("button", { name: /api\/c/ });
    expect(within(rowC).queryByText("Fixed the failing test and updated the docs.")).toBeNull();
    expect(reply).toHaveAttribute("data-line-clamp", "true");
    expect(reply.style.getPropertyValue("--text-line-clamp")).toBe("2");
  });

  it("falls back to Working/Waiting/Error labels and hides the label for idle rows", () => {
    const noExplain: BrowserCockpitView = {
      ...cockpit,
      cards: [
        { id: "web/x", qualified_handle: "web/x", repo: "web", title: "X", status: "running", last_activity_unix_secs: 0, actions: [] },
        { id: "api/w", qualified_handle: "api/w", repo: "api", title: "W", status: "waiting", last_activity_unix_secs: 0, actions: [] },
        { id: "api/e", qualified_handle: "api/e", repo: "api", title: "E", status: "error", last_activity_unix_secs: 0, actions: [] },
        cockpit.cards[2],
      ],
    };
    render(<TaskList cockpit={noExplain} />);
    expect(within(screen.getByRole("button", { name: /web\/x/ })).getByText("Working")).toHaveClass("task-row-status");
    expect(within(screen.getByRole("button", { name: /api\/w/ })).getByText("Waiting")).toHaveClass("task-row-status");
    expect(within(screen.getByRole("button", { name: /api\/e/ })).getByText("Error")).toHaveClass("task-row-status");
    const rowC = screen.getByRole("button", { name: /api\/c/ });
    expect(rowC).not.toHaveTextContent(/Working|Waiting|Error|Ready for review/);
  });

  it("labels review-attention idle rows Ready for review with the done tone", () => {
    const review: BrowserCockpitView = {
      ...cockpit,
      cards: [
        { id: "web/r", qualified_handle: "web/r", repo: "web", title: "R", status: "idle", attention: "review", last_activity_unix_secs: 0, actions: [] },
      ],
    };
    render(<TaskList cockpit={review} />);
    const row = screen.getByRole("button", { name: /web\/r/ });
    expect(within(row).getByText("Ready for review")).toHaveClass("task-row-status");
    expect(row).toHaveClass("tone-done");
  });

  it("filters by the selected project", () => {
    render(<TaskList cockpit={cockpit} selectedProject="api" />);
    expect(screen.getByRole("button", { name: /api\/c/ })).toHaveAttribute("data-handle", "api/c");
    expect(screen.queryByRole("button", { name: /web\/b/ })).not.toBeInTheDocument();
  });

  it("empty state points at the new-task CTA", () => {
    const docsCockpit: BrowserCockpitView = {
      ...cockpit,
      repos: { repos: [...cockpit.repos.repos, { name: "docs" }] },
    };
    render(<TaskList cockpit={docsCockpit} selectedProject="docs" />);
    expect(screen.getByText("No tasks in docs yet — start one below.")).toBeInTheDocument();

    const emptyCockpit: BrowserCockpitView = { ...cockpit, cards: [] };
    render(<TaskList cockpit={emptyCockpit} />);
    expect(screen.getByText("All quiet — start a new task below.")).toBeInTheDocument();
  });

  it("says an unknown project does not exist instead of offering a new task", () => {
    render(<TaskList cockpit={cockpit} selectedProject="does-not-exist" />);
    expect(screen.getByText("Project does-not-exist doesn't exist.")).toBeInTheDocument();
    expect(screen.queryByText(/start one below/)).not.toBeInTheDocument();
  });

  it("opens a task when a row is tapped", () => {
    const onOpenTask = vi.fn();
    render(<TaskList cockpit={cockpit} onOpenTask={onOpenTask} />);
    fireEvent.click(screen.getByRole("button", { name: /api\/c/ }));
    expect(onOpenTask).toHaveBeenCalledWith("api/c");
    fireEvent.click(screen.getByRole("button", { name: /web\/a/ }));
    expect(onOpenTask).toHaveBeenCalledWith("web/a");
  });

  it("runs the inline action without opening the task", async () => {
    const spy = vi.spyOn(api, "postOperation").mockResolvedValue({ ok: true, response: {} });
    const onOpenTask = vi.fn();
    render(<TaskList cockpit={cockpit} onOpenTask={onOpenTask} />);
    fireEvent.click(
      within(screen.getByTestId("task-row-wrap-web/a")).getByRole("button", { name: "Fix CI" }),
    );
    await waitFor(() => expect(spy).toHaveBeenCalled());
    expect(onOpenTask).not.toHaveBeenCalled();
    spy.mockRestore();
  });

  it("reveals a swipe action behind a row that has actions", () => {
    const withAction: BrowserCockpitView = {
      ...cockpit,
      cards: [
        {
          id: "web/b",
          qualified_handle: "web/b",
          repo: "web",
          title: "B",
          status: "idle",
          last_activity_unix_secs: 0,
          actions: [
            { action: "review", label: "Review", destructive: false, confirmation_required: false },
          ],
        },
      ],
    };
    render(<TaskList cockpit={withAction} />);
    const wrap = screen.getByTestId("task-row-wrap-web/b");
    const webBRow = screen.getByRole("button", { name: /web\/b/ });
    expect(wrap).not.toHaveClass("is-revealed-wrap");
    expect(within(webBRow).getByRole("button", { name: "Review" })).toBeInTheDocument();
    expect(webBRow).toHaveAttribute("data-handle", "web/b");
  });

  it("renders no reveal for a row without non-resume actions", () => {
    const onlyIdle: BrowserCockpitView = {
      ...cockpit,
      cards: [
        {
          id: "api/c",
          qualified_handle: "api/c",
          repo: "api",
          title: "C",
          status: "idle",
          last_activity_unix_secs: 0,
          actions: [],
        },
      ],
    };
    render(<TaskList cockpit={onlyIdle} />);
    expect(screen.getByRole("button", { name: /api\/c/ })).toHaveAttribute("data-handle", "api/c");
    expect(screen.queryByRole("button", { name: "Review" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Fix CI" })).not.toBeInTheDocument();
  });

  it("renders the human-readable title as the row's primary line", () => {
    render(<TaskList cockpit={cockpit} />);
    const rowB = screen.getByRole("button", { name: /web\/b/ });
    expect(within(rowB).getByText("B")).toHaveClass("task-row-title");
    expect(within(rowB).getByText("web/b")).toHaveClass("task-row-handle");
  });

  it("revealed Drop receives taps instead of the full-row opener (#1038)", () => {
    const onOpenTask = vi.fn();
    const onResult = vi.fn();
    render(
      <TaskList
        cockpit={dropOnlyCockpit("web/drop", "Drop me")}
        onOpenTask={onOpenTask}
        onResult={onResult}
      />,
    );
    const row = screen.getByRole("button", { name: /web\/drop/ });
    swipeRowLeft(row);
    expect(row).toHaveClass("is-revealed");

    fireEvent.click(screen.getByRole("button", { name: "Drop" }));
    expect(onResult).toHaveBeenCalledWith(
      "Confirm Drop for web/drop?",
      null,
      false,
      expect.objectContaining({
        pendingConfirm: expect.objectContaining({ action: expect.objectContaining({ action: "drop" }) }),
      }),
    );
    expect(onOpenTask).not.toHaveBeenCalled();
  });

  it("styles rows, list shell, and swipe reveal layout from CSS", () => {
    render(<TaskList cockpit={cockpit} />);
    const badge = screen.getByTestId("task-status-web/a");
    expect(badge).toHaveTextContent("CI failed");
    expect(badge.style.getPropertyValue("--badge-color")).toBe("var(--tone)");
    expect(badge.style.fontSize).toBe("var(--mantine-font-size-xs)");
    expect(badge.style.fontWeight).toBe("500");
    expect(badge.style.textTransform).toBe("none");

    const listRule = stylesSource.match(/\.task-list\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(listRule).toMatch(/border-radius:\s*var\(--radius\)/);
    expect(listRule).not.toMatch(/box-shadow/);

    const idleDotRule = stylesSource.match(/\.status-dot\.tone-idle\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(idleDotRule).toMatch(/background:\s*transparent/);

    const revealRule = stylesSource.match(/\.task-row-reveal\s*\{([^}]*)\}/)?.[1] ?? "";
    const restingRevealRule =
      stylesSource.match(
        /\.task-row-wrap\.has-reveal:not\(\.is-revealed-wrap\) \.task-row-reveal\s*\{([^}]*)\}/,
      )?.[1] ?? "";
    const revealedRule = stylesSource.match(/\.task-row\.is-revealed\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(revealRule).toMatch(/position:\s*absolute/);
    expect(revealRule).toMatch(/width:\s*var\(--task-row-reveal-width/);
    expect(restingRevealRule).toMatch(/visibility:\s*hidden/);
    expect(restingRevealRule).toMatch(/pointer-events:\s*none/);
    expect(stylesSource).not.toMatch(
      /\.task-row-wrap\.has-reveal\s*\{[^}]*grid-template-columns/,
    );
    expect(revealedRule).toMatch(/pointer-events:\s*none/);
  });

  it("marks rows with swipe reveal and sets the reveal width CSS var", () => {
    render(<TaskList cockpit={cockpit} />);
    const wrap = screen.getByTestId("task-row-wrap-web/a");
    expect(wrap).toHaveClass("has-reveal");
    expect(wrap).toHaveStyle({ "--task-row-reveal-width": "158px" });
    expect(screen.getByTestId("task-row-wrap-api/c")).not.toHaveClass("has-reveal");
  });

  it("keeps Create PR and Merge PR off the dashboard row while other actions stay inline", () => {
    const prCard: BrowserCockpitView = {
      ...cockpit,
      cards: [
        {
          id: "web/pr",
          qualified_handle: "web/pr",
          repo: "web",
          title: "PR",
          status: "idle",
          last_activity_unix_secs: 0,
          actions: [
            { action: "create-pr", label: "Create PR", destructive: false, confirmation_required: false },
            { action: "merge-pr", label: "Merge PR", destructive: false, confirmation_required: false },
            { action: "review", label: "Review", destructive: false, confirmation_required: false },
          ],
        },
      ],
    };
    render(<TaskList cockpit={prCard} />);
    const row = screen.getByRole("button", { name: /web\/pr/ });
    expect(within(row).getByRole("button", { name: "Review" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Create PR" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Merge PR" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Restart agent" })).not.toBeInTheDocument();
  });

  it("drops the row transform transition only while a touch drag is held", () => {
    render(<TaskList cockpit={cockpit} />);
    const wrap = screen.getByTestId("task-row-wrap-web/a");
    const row = within(wrap).getByRole("button", { name: /A/ });

    fireEvent.touchStart(row, { touches: [{ clientX: 320, clientY: 40 }] });
    fireEvent.touchMove(row, { touches: [{ clientX: 300, clientY: 40 }] });
    expect(row.style.transition).toBe("background 120ms var(--ease)");
    fireEvent.touchEnd(row, { changedTouches: [{ clientX: 300, clientY: 40 }] });
    expect(row.style.transition).toBe("");

    const rowRule = stylesSource.match(/\.task-row\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(rowRule).toMatch(/transform 220ms/);
  });

  describe("#1648 drag tracking", () => {
    beforeEach(() => {
      frames.clear();
      nextFrameId = 1;
      vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
        const id = nextFrameId++;
        frames.set(id, callback);
        return id;
      });
      vi.stubGlobal("cancelAnimationFrame", (id: number) => {
        frames.delete(id);
      });
    });

    it("#1648 engaged drag moves cause no TaskList or TaskRow render and track the finger on the next frame", () => {
      const onRender = vi.fn();
      render(
        <Profiler id="task-list" onRender={onRender}>
          <TaskList cockpit={cockpit} />
        </Profiler>,
      );
      const row = screen.getByRole("button", { name: /web\/a/ });

      fireEvent.touchStart(row, { touches: [{ clientX: 320, clientY: 40 }] });
      const rendersAfterStart = onRender.mock.calls.length;
      fireEvent.touchMove(row, { touches: [{ clientX: 300, clientY: 40 }] });
      fireEvent.touchMove(row, { touches: [{ clientX: 280, clientY: 40 }] });
      fireEvent.touchMove(row, { touches: [{ clientX: 250, clientY: 40 }] });
      expect(onRender.mock.calls.length).toBe(rendersAfterStart);

      flushFrames();
      expect(row.style.transform).toBe("translateX(-62px)");
      expect(onRender.mock.calls.length).toBe(rendersAfterStart);

      fireEvent.touchEnd(row, { changedTouches: [{ clientX: 250, clientY: 40 }] });
    });

    it("#1648 default-prevents an engaged horizontal drag so the page does not scroll, but not an unengaged vertical move", () => {
      render(<TaskList cockpit={cockpit} />);
      const row = screen.getByRole("button", { name: /web\/a/ });

      fireEvent.touchStart(row, { touches: [{ clientX: 320, clientY: 40 }] });
      expect(fireEvent.touchMove(row, { touches: [{ clientX: 320, clientY: 200 }] })).toBe(true);
      fireEvent.touchEnd(row, { changedTouches: [{ clientX: 320, clientY: 200 }] });

      fireEvent.touchStart(row, { touches: [{ clientX: 320, clientY: 40 }] });
      expect(fireEvent.touchMove(row, { touches: [{ clientX: 300, clientY: 40 }] })).toBe(false);
      fireEvent.touchEnd(row, { changedTouches: [{ clientX: 300, clientY: 40 }] });
    });

    it("#1648 keeps the reveal underlay visible while the row is held and dragged", () => {
      render(<TaskList cockpit={cockpit} />);
      const wrap = screen.getByTestId("task-row-wrap-web/a");
      const row = screen.getByRole("button", { name: /web\/a/ });

      expect(wrap).not.toHaveClass("is-dragging");
      fireEvent.touchStart(row, { touches: [{ clientX: 320, clientY: 40 }] });
      fireEvent.touchMove(row, { touches: [{ clientX: 300, clientY: 40 }] });
      expect(wrap).toHaveClass("is-dragging");
      expect(wrap).not.toHaveClass("is-revealed-wrap");
      expect(screen.getByTestId("task-row-reveal-web/a")).toHaveStyle({ visibility: "visible" });
      fireEvent.touchEnd(row, { changedTouches: [{ clientX: 300, clientY: 40 }] });
      expect(wrap).not.toHaveClass("is-dragging");
    });
  });
  it("closes a removed row's swipe reveal so the same handle reappears closed", () => {
    const { rerender } = render(<TaskList cockpit={cockpit} />);
    const row = screen.getByRole("button", { name: /web\/a/ });
    swipeRowLeft(row);
    expect(screen.getByTestId("task-row-wrap-web/a")).toHaveClass("is-revealed-wrap");

    const withoutA = {
      ...cockpit,
      cards: cockpit.cards.filter((card) => card.qualified_handle !== "web/a"),
    };
    rerender(<TaskList cockpit={withoutA} />);
    expect(screen.queryByTestId("task-row-wrap-web/a")).not.toBeInTheDocument();

    rerender(<TaskList cockpit={cockpit} />);
    expect(screen.getByTestId("task-row-wrap-web/a")).not.toHaveClass("is-revealed-wrap");
    expect(screen.getByRole("button", { name: /web\/a/ })).not.toHaveClass("is-revealed");
  });

  it("1634 keeps on-screen order while a pointer is held on the list, then re-sorts on release", () => {
    const { rerender } = render(<TaskList cockpit={cockpitWith(sortInitial)} />);
    expect(rowOrder()).toEqual(["web/x", "web/z", "web/y"]);
    const list = screen.getByRole("region", { name: "Tasks" });

    fireEvent.pointerDown(list);
    rerender(<TaskList cockpit={cockpitWith(sortReshuffled)} />);
    expect(rowOrder()).toEqual(["web/x", "web/z", "web/y"]);

    fireEvent.pointerUp(list);
    expect(rowOrder()).toEqual(["web/z", "web/y", "web/x"]);
  });

  it("1634 keeps a touch scroll frozen through its pointercancel, then re-sorts on touchend", () => {
    const { rerender } = render(<TaskList cockpit={cockpitWith(sortInitial)} />);
    expect(rowOrder()).toEqual(["web/x", "web/z", "web/y"]);
    const list = screen.getByRole("region", { name: "Tasks" });

    fireEvent.pointerDown(list, { pointerType: "touch" });
    rerender(<TaskList cockpit={cockpitWith(sortReshuffled)} />);
    expect(rowOrder()).toEqual(["web/x", "web/z", "web/y"]);

    fireEvent.pointerCancel(list, { pointerType: "touch" });
    expect(rowOrder()).toEqual(["web/x", "web/z", "web/y"]);

    fireEvent.touchEnd(list);
    expect(rowOrder()).toEqual(["web/z", "web/y", "web/x"]);
  });

  it("1634 keeps on-screen order while a row is swipe-revealed, then re-sorts once it closes", () => {
    const initial = [
      rowCard("web/x", "running", NOW_SECS - 60, dropAction),
      rowCard("web/y", "idle", NOW_SECS - 30),
      rowCard("web/z", "running", NOW_SECS - 120),
    ];
    const reshuffled = [
      rowCard("web/x", "idle", NOW_SECS - 60, dropAction),
      rowCard("web/y", "running", NOW_SECS - 30),
      rowCard("web/z", "running", NOW_SECS - 120),
    ];
    const { rerender } = render(<TaskList cockpit={cockpitWith(initial)} />);
    swipeRowLeft(screen.getByRole("button", { name: /web\/x/ }));
    rerender(<TaskList cockpit={cockpitWith(reshuffled)} />);
    expect(rowOrder()).toEqual(["web/x", "web/z", "web/y"]);

    fireEvent.click(screen.getByTestId("task-row-wrap-web/x"));
    expect(rowOrder()).toEqual(["web/z", "web/y", "web/x"]);
  });

  it("1634 keeps on-screen order while a Drop confirmation is pending, then re-sorts after it clears", () => {
    const onResult = vi.fn();
    const initial = [
      rowCard("web/x", "running", NOW_SECS - 60, dropAction),
      rowCard("web/y", "idle", NOW_SECS - 30),
      rowCard("web/z", "running", NOW_SECS - 120),
    ];
    const reshuffled = [
      rowCard("web/x", "idle", NOW_SECS - 60, dropAction),
      rowCard("web/y", "running", NOW_SECS - 30),
      rowCard("web/z", "running", NOW_SECS - 120),
    ];
    const { rerender } = render(
      <TaskList cockpit={cockpitWith(initial)} onResult={onResult} />,
    );
    swipeRowLeft(screen.getByRole("button", { name: /web\/x/ }));
    fireEvent.click(within(screen.getByTestId("task-row-wrap-web/x")).getByRole("button", { name: "Drop" }));
    expect(onResult).toHaveBeenCalled();
    fireEvent.pointerDown(document.body);

    rerender(<TaskList cockpit={cockpitWith(reshuffled)} onResult={onResult} />);
    expect(rowOrder()).toEqual(["web/x", "web/z", "web/y"]);

    rerender(
      <TaskList
        cockpit={cockpitWith(reshuffled)}
        onResult={onResult}
        pendingConfirmAction="drop"
      />,
    );
    rerender(
      <TaskList
        cockpit={cockpitWith(reshuffled)}
        onResult={onResult}
        pendingConfirmAction={null}
      />,
    );
    expect(rowOrder()).toEqual(["web/z", "web/y", "web/x"]);
  });

  it("#1617 animates inserted rows in and removed rows out", () => {
    const { animations, restore } = stubAnimate();
    try {
      const cards = [
        ...cockpit.cards,
        rowCard("web/d", "idle", NOW_SECS - 5),
      ].filter((card) => card.qualified_handle !== "api/c");
      const rerenderCockpit = { ...cockpit, cards };

      const { rerender } = render(<TaskList cockpit={cockpit} />);
      rerender(<TaskList cockpit={rerenderCockpit} />);

      const inserted = screen.getByTestId("task-row-wrap-web/d");
      expect(animations.has(inserted)).toBe(true);

      const removed = screen.getByTestId("task-row-wrap-api/c");
      expect(animations.has(removed)).toBe(true);
      expect(removed).toHaveAttribute("inert");
      act(() => {
        animations.get(removed)?.onfinish?.();
      });
      expect(screen.queryByTestId("task-row-wrap-api/c")).not.toBeInTheDocument();
    } finally {
      restore();
    }
  });

  it("#1617 restores a row removed then re-added before its animation finishes", () => {
    const { animations, restore } = stubAnimate();
    try {
      const withoutApiC = {
        ...cockpit,
        cards: cockpit.cards.filter((card) => card.qualified_handle !== "api/c"),
      };
      const { rerender } = render(<TaskList cockpit={cockpit} />);
      rerender(<TaskList cockpit={withoutApiC} />);

      const removed = screen.getByTestId("task-row-wrap-api/c");
      expect(animations.has(removed)).toBe(true);
      expect(removed).toHaveAttribute("inert");

      rerender(<TaskList cockpit={cockpit} />);

      const restored = screen.getAllByTestId("task-row-wrap-api/c");
      expect(restored).toHaveLength(1);
      expect(restored[0]).not.toHaveAttribute("inert");
    } finally {
      restore();
    }
  });
});
