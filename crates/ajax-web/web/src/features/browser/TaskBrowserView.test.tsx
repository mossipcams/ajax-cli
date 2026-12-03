import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, act, fireEvent } from "@testing-library/react";
import type { BrowserTaskDetail } from "@/shared/lib/types";
import TaskBrowserView from "./TaskBrowserView";

let paneOnTabs: ((tabs: unknown[]) => void) | undefined;
let paneOnStatus: ((status: string) => void) | undefined;
let paneOnLock: ((holder: unknown) => void) | undefined;
const mockControl: {
  take: ReturnType<typeof vi.fn>;
  release: ReturnType<typeof vi.fn>;
  switchTab: ReturnType<typeof vi.fn>;
} = {
  take: vi.fn(),
  release: vi.fn(),
  switchTab: vi.fn(),
};

vi.mock("./BrowserPane", () => ({
  default: ({
    onTabsChange,
    onStatusChange,
    onLockChange,
    controlRef,
  }: {
    onTabsChange?: (tabs: unknown[]) => void;
    onStatusChange?: (status: string) => void;
    onLockChange?: (holder: unknown) => void;
    controlRef?: { current: typeof mockControl | null };
  }) => {
    paneOnTabs = onTabsChange;
    paneOnStatus = onStatusChange;
    paneOnLock = onLockChange;
    if (controlRef) controlRef.current = mockControl;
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

const tabs = [
  { id: "1", url: "https://example.com/page", title: "Ex", active: true },
  { id: "2", url: "https://other.test", title: "Other", active: false },
];

describe("TaskBrowserView", () => {
  beforeEach(() => {
    paneOnTabs = undefined;
    paneOnStatus = undefined;
    paneOnLock = undefined;
    mockControl.take.mockReset();
    mockControl.release.mockReset();
    mockControl.switchTab.mockReset();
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

  function seedConnected() {
    act(() => {
      paneOnStatus?.("connected");
      paneOnTabs?.(tabs);
    });
  }

  it("shows agent strip with host and Take over", () => {
    render(<TaskBrowserView detail={detail()} />);
    seedConnected();
    expect(screen.getByTestId("browser-strip-label").textContent).toBe(
      "Agent driving · example.com",
    );
    expect(screen.getByTestId("browser-take-over")).toBeInTheDocument();
    expect(screen.queryByTestId("browser-release")).not.toBeInTheDocument();
  });

  it("shows live dot only when connected with a tab and agent holds lock", () => {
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

  it("shows You're driving strip with neutral dot and Release", () => {
    render(<TaskBrowserView detail={detail()} />);
    seedConnected();
    act(() => paneOnLock?.({ kind: "user", handle: "web/fix-login" }));
    expect(screen.getByTestId("browser-strip-label").textContent).toBe("You're driving");
    expect(screen.getByTestId("browser-strip-dot")).toHaveClass("tone-muted");
    expect(screen.getByTestId("browser-strip-dot")).not.toHaveClass("is-live");
    expect(screen.getByTestId("browser-release")).toBeInTheDocument();
    expect(screen.queryByTestId("browser-take-over")).not.toBeInTheDocument();
  });

  it("shows other handle strip without live dot", () => {
    render(<TaskBrowserView detail={detail()} />);
    seedConnected();
    act(() => paneOnLock?.({ kind: "user", handle: "web/other-task" }));
    expect(screen.getByTestId("browser-strip-label").textContent).toBe(
      "web/other-task is driving",
    );
    expect(screen.getByTestId("browser-strip-dot")).not.toHaveClass("is-live");
    expect(screen.getByTestId("browser-strip-dot")).toHaveClass("tone-muted");
    expect(screen.getByTestId("browser-take-over")).toBeInTheDocument();
  });

  it("shows Global browser in use when the global holder drives", () => {
    render(<TaskBrowserView detail={detail()} />);
    seedConnected();
    act(() => paneOnLock?.({ kind: "user", handle: "@global" }));
    expect(screen.getByTestId("browser-strip-label").textContent).toBe("Global browser in use");
    expect(screen.getByTestId("browser-strip-dot")).toHaveClass("tone-muted");
    expect(screen.getByTestId("browser-strip-dot")).not.toHaveClass("is-live");
  });

  it("Take over and Release call the connection", () => {
    render(<TaskBrowserView detail={detail()} />);
    seedConnected();
    fireEvent.click(screen.getByTestId("browser-take-over"));
    expect(mockControl.take).toHaveBeenCalledTimes(1);
    act(() => paneOnLock?.({ kind: "user", handle: "web/fix-login" }));
    fireEvent.click(screen.getByTestId("browser-release"));
    expect(mockControl.release).toHaveBeenCalledTimes(1);
  });

  it("renders the chat slot inside browser-chat and toggles visibility", () => {
    render(
      <TaskBrowserView
        detail={detail()}
        chat={<div data-testid="chat-slot">Chat</div>}
      />,
    );
    expect(screen.getByTestId("browser-chat")).toBeInTheDocument();
    expect(screen.getByTestId("chat-slot")).toBeInTheDocument();
    expect(screen.getByTestId("browser-chat-toggle")).toHaveAttribute("aria-pressed", "true");
    fireEvent.click(screen.getByTestId("browser-chat-toggle"));
    expect(screen.queryByTestId("browser-chat")).not.toBeInTheDocument();
    expect(screen.getByTestId("browser-chat-toggle")).toHaveAttribute("aria-pressed", "false");
    fireEvent.click(screen.getByTestId("browser-chat-toggle"));
    expect(screen.getByTestId("browser-chat")).toBeInTheDocument();
  });

  it("omits chat region and toggle without a chat prop", () => {
    render(<TaskBrowserView detail={detail()} />);
    expect(screen.queryByTestId("browser-chat")).not.toBeInTheDocument();
    expect(screen.queryByTestId("browser-chat-toggle")).not.toBeInTheDocument();
  });

  it("tab select enabled only while driving and sends switchTab", () => {
    render(<TaskBrowserView detail={detail()} />);
    seedConnected();
    const select = screen.getByTestId("browser-tab-select") as HTMLSelectElement;
    expect(select.disabled).toBe(true);
    act(() => paneOnLock?.({ kind: "user", handle: "web/fix-login" }));
    expect(select.disabled).toBe(false);
    fireEvent.change(select, { target: { value: "2" } });
    expect(mockControl.switchTab).toHaveBeenCalledWith("2");
  });
});