import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, act, fireEvent } from "@testing-library/react";
import GlobalBrowserView from "./GlobalBrowserView";
import { GLOBAL_BROWSER_HANDLE } from "./browserConnection";

let paneOnTabs: ((tabs: unknown[]) => void) | undefined;
let paneOnStatus: ((status: string) => void) | undefined;
let paneOnLock: ((holder: unknown) => void) | undefined;
let paneOnMode: ((mode: string, viewport: string) => void) | undefined;
let paneOnAllTabs: ((tabs: unknown[]) => void) | undefined;
let paneOnError: ((message: string) => void) | undefined;
const mockControl: {
  take: ReturnType<typeof vi.fn>;
  release: ReturnType<typeof vi.fn>;
  switchTab: ReturnType<typeof vi.fn>;
  navigate: ReturnType<typeof vi.fn>;
} = {
  take: vi.fn(),
  release: vi.fn(),
  switchTab: vi.fn(),
  navigate: vi.fn(),
};

vi.mock("@/features/task/public", () => ({
  NewTaskSheet: ({
    onOpenTask,
    onClose,
  }: {
    onOpenTask?: (handle: string) => void;
    onClose?: () => void;
  }) => (
    <div data-testid="new-task-sheet-mock">
      <button type="button" data-testid="new-task-open" onClick={() => onOpenTask?.("web/new-task")} />
      <button type="button" data-testid="new-task-close" onClick={() => onClose?.()} />
    </div>
  ),
}));

vi.mock("./BrowserPane", () => ({
  default: ({
    onTabsChange,
    onStatusChange,
    onLockChange,
    onModeChange,
    onAllTabsChange,
    onError,
    controlRef,
  }: {
    onTabsChange?: (tabs: unknown[]) => void;
    onStatusChange?: (status: string) => void;
    onLockChange?: (holder: unknown) => void;
    onModeChange?: (mode: string, viewport: string) => void;
    onAllTabsChange?: (tabs: unknown[]) => void;
    onError?: (message: string) => void;
    controlRef?: { current: typeof mockControl | null };
  }) => {
    paneOnTabs = onTabsChange;
    paneOnStatus = onStatusChange;
    paneOnLock = onLockChange;
    paneOnMode = onModeChange;
    paneOnAllTabs = onAllTabsChange;
    paneOnError = onError;
    if (controlRef) controlRef.current = mockControl;
    return <div data-testid="browser-pane-mock" />;
  },
}));

const tabs = [
  { id: "g1", url: "https://global.example", title: "Global", active: true },
];

const allTabs = [
  {
    id: "g1",
    url: "https://global.example",
    title: "Global",
    active: true,
    owner: GLOBAL_BROWSER_HANDLE,
  },
  {
    id: "t1",
    url: "https://task.example",
    title: "",
    active: false,
    owner: "web/fix-login",
  },
];

describe("GlobalBrowserView", () => {
  beforeEach(() => {
    paneOnTabs = undefined;
    paneOnStatus = undefined;
    paneOnLock = undefined;
    paneOnMode = undefined;
    paneOnAllTabs = undefined;
    paneOnError = undefined;
    mockControl.take.mockReset();
    mockControl.release.mockReset();
    mockControl.switchTab.mockReset();
    mockControl.navigate.mockReset();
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

  it("auto-takes once when the agent holds the lock", () => {
    render(<GlobalBrowserView repos={[]} />);
    act(() => paneOnLock?.({ kind: "agent" }));
    act(() => paneOnStatus?.("connected"));
    expect(mockControl.take).toHaveBeenCalledTimes(1);
  });

  it("does not auto-take when another handle holds the lock", () => {
    render(<GlobalBrowserView repos={[]} />);
    act(() => paneOnLock?.({ kind: "user", handle: "web/other-task" }));
    act(() => paneOnStatus?.("connected"));
    expect(mockControl.take).not.toHaveBeenCalled();
  });

  it("does not auto-take before the socket reports lock", () => {
    render(<GlobalBrowserView repos={[]} />);
    act(() => paneOnStatus?.("connected"));
    expect(mockControl.take).not.toHaveBeenCalled();
  });

  it("shows the mode line in the empty state", () => {
    render(<GlobalBrowserView repos={[]} />);
    act(() => paneOnMode?.("headed", "desktop"));
    expect(screen.getByTestId("browser-mode-line").textContent).toBe("Headed · Desktop");
  });

  it("keeps the address bar enabled and shows the active tab URL", () => {
    render(<GlobalBrowserView repos={[]} />);
    seedConnected();
    const address = screen.getByTestId("browser-address") as HTMLInputElement;
    expect(address).not.toBeDisabled();
    expect(address.value).toBe("https://global.example");
  });

  it("sends take then navigate when not driving", () => {
    render(<GlobalBrowserView repos={[]} />);
    seedConnected();
    mockControl.take.mockReset();
    act(() => paneOnLock?.({ kind: "user", handle: "web/other-task" }));
    const address = screen.getByTestId("browser-address");
    fireEvent.focus(address);
    fireEvent.change(address, { target: { value: "example.com" } });
    fireEvent.submit(screen.getByTestId("browser-address-form"));
    expect(mockControl.take).toHaveBeenCalledTimes(1);
    expect(mockControl.navigate).toHaveBeenCalledWith("https://example.com");
  });

  it("uses http for localhost and skip take when already driving", () => {
    render(<GlobalBrowserView repos={[]} />);
    seedConnected();
    mockControl.take.mockReset();
    act(() => paneOnLock?.({ kind: "user", handle: GLOBAL_BROWSER_HANDLE }));
    const address = screen.getByTestId("browser-address");
    fireEvent.focus(address);
    fireEvent.change(address, { target: { value: "localhost:3000" } });
    fireEvent.submit(screen.getByTestId("browser-address-form"));
    expect(mockControl.take).not.toHaveBeenCalled();
    expect(mockControl.navigate).toHaveBeenCalledWith("http://localhost:3000");
  });

  it("shows error from socket and clears on submit", () => {
    render(<GlobalBrowserView repos={[]} />);
    seedConnected();
    act(() => paneOnError?.("Navigation failed"));
    expect(screen.getByTestId("browser-error").textContent).toBe("Navigation failed");
    fireEvent.submit(screen.getByTestId("browser-address-form"));
    expect(screen.queryByTestId("browser-error")).not.toBeInTheDocument();
  });

  it("keeps the error until the active tab URL changes", () => {
    render(<GlobalBrowserView repos={[]} />);
    seedConnected();
    act(() => paneOnError?.("Navigation failed"));
    act(() => paneOnTabs?.(tabs));
    expect(screen.getByTestId("browser-error").textContent).toBe("Navigation failed");
    act(() => paneOnTabs?.([]));
    expect(screen.getByTestId("browser-error").textContent).toBe("Navigation failed");
    act(() =>
      paneOnTabs?.([{ id: "g2", url: "https://other.example", title: "Other", active: true }]),
    );
    expect(screen.queryByTestId("browser-error")).not.toBeInTheDocument();
  });

  it("lists tab owners in the all-tabs select", () => {
    render(<GlobalBrowserView repos={[]} />);
    act(() => paneOnAllTabs?.(allTabs));
    const select = screen.getByTestId("browser-all-tabs") as HTMLSelectElement;
    expect(select.textContent).toContain("Global");
    expect(select.textContent).toContain("web/fix-login");
  });

  it("hides the all-tabs select when only one tab exists", () => {
    render(<GlobalBrowserView repos={[]} />);
    act(() => paneOnAllTabs?.([allTabs[0]]));
    expect(screen.queryByTestId("browser-all-tabs")).not.toBeInTheDocument();
  });

  it("switches global tabs via select", () => {
    render(<GlobalBrowserView repos={[]} />);
    act(() => paneOnAllTabs?.(allTabs));
    act(() => paneOnLock?.({ kind: "user", handle: GLOBAL_BROWSER_HANDLE }));
    mockControl.take.mockReset();
    const select = screen.getByTestId("browser-all-tabs");
    fireEvent.change(select, { target: { value: "g1" } });
    expect(mockControl.switchTab).toHaveBeenCalledWith("g1");
  });

  it("takes before switchTab when not driving", () => {
    render(<GlobalBrowserView repos={[]} />);
    act(() => paneOnAllTabs?.(allTabs));
    mockControl.take.mockReset();
    act(() => paneOnLock?.({ kind: "user", handle: "web/other-task" }));
    const select = screen.getByTestId("browser-all-tabs");
    fireEvent.change(select, { target: { value: "g1" } });
    expect(mockControl.take).toHaveBeenCalledTimes(1);
    expect(mockControl.switchTab).toHaveBeenCalledWith("g1");
  });

  it("navigates to task browser when selecting a task tab", () => {
    const originalHash = window.location.hash;
    render(<GlobalBrowserView repos={[]} />);
    act(() => paneOnAllTabs?.(allTabs));
    const select = screen.getByTestId("browser-all-tabs");
    fireEvent.change(select, { target: { value: "t1" } });
    expect(window.location.hash).toBe("#/t/web%2Ffix-login/browser");
    window.location.hash = originalHash;
  });

  it("opens NewTaskSheet from Ask agent and navigates on open task", () => {
    const originalHash = window.location.hash;
    render(<GlobalBrowserView repos={[{ name: "web" }]} />);
    fireEvent.click(screen.getByTestId("browser-ask-agent"));
    expect(screen.getByTestId("new-task-sheet-mock")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("new-task-open"));
    expect(window.location.hash).toBe("#/t/web%2Fnew-task/browser");
    window.location.hash = originalHash;
  });
});