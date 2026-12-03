import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, act } from "@testing-library/react";
import type { BrowserTaskDetail } from "@/shared/lib/types";
import TaskBrowserView from "./TaskBrowserView";

let paneOnTabs: ((tabs: unknown[]) => void) | undefined;
let paneOnStatus: ((status: string) => void) | undefined;

vi.mock("./BrowserPane", () => ({
  default: ({
    onTabsChange,
    onStatusChange,
  }: {
    onTabsChange?: (tabs: unknown[]) => void;
    onStatusChange?: (status: string) => void;
  }) => {
    paneOnTabs = onTabsChange;
    paneOnStatus = onStatusChange;
    return <div data-testid="browser-pane-mock" />;
  },
}));

vi.mock("@/shared/hooks/useSwipePageTransition", () => ({
  useSwipePageTransition: () => ({ swiping: false, style: undefined, commit: vi.fn() }),
}));

function detail(overrides: Partial<BrowserTaskDetail> = {}): BrowserTaskDetail {
  return {
    qualified_handle: "web/fix-login",
    repo: "web",
    title: "Fix login",
    branch: "ajax/fix-login",
    base_branch: "main",
    worktree_path: "/repo/web__worktrees/ajax-fix-login",
    tmux_session: "ajax-web-fix-login",
    lifecycle: "Reviewable",
    agent: "Codex",
    agent_status: "Idle",
    status: "waiting",
    status_explanation: "Ready for review",
    actions: [],
    live_status_kind: "WaitingForApproval",
    live_status_summary: "waiting",
    annotations: [],
    created_unix_secs: 0,
    last_activity_unix_secs: 0,
    agent_attempts: [],
    ...overrides,
  };
}

describe("TaskBrowserView", () => {
  beforeEach(() => {
    paneOnTabs = undefined;
    paneOnStatus = undefined;
    vi.stubGlobal(
      "ResizeObserver",
      class MockResizeObserver {
        observe = vi.fn();
        disconnect = vi.fn();
      },
    );
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("shows strip text with host and tab count", () => {
    render(<TaskBrowserView detail={detail()} />);
    act(() => {
      paneOnStatus?.("connected");
      paneOnTabs?.([
        { id: "1", url: "https://example.com/page", title: "Ex", active: true },
        { id: "2", url: "https://other.test", title: "Other", active: false },
      ]);
    });
    expect(screen.getByTestId("browser-strip-label").textContent).toBe(
      "Agent driving · example.com",
    );
    expect(screen.getByTestId("browser-strip-tab-count").textContent).toBe("2 tabs");
  });

  it("shows live dot only when connected with a tab", () => {
    render(<TaskBrowserView detail={detail()} />);
    act(() => {
      paneOnStatus?.("connected");
      paneOnTabs?.([]);
    });
    expect(screen.getByTestId("browser-strip-dot")).not.toHaveClass("is-live");
    act(() => {
      paneOnTabs?.([{ id: "1", url: "https://example.com", title: "Ex", active: true }]);
    });
    expect(screen.getByTestId("browser-strip-dot")).toHaveClass("is-live");
    act(() => paneOnStatus?.("reconnecting"));
    expect(screen.getByTestId("browser-strip-dot")).not.toHaveClass("is-live");
  });
});