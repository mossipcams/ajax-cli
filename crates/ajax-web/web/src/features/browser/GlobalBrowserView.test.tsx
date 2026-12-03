import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, act, fireEvent } from "@testing-library/react";
import GlobalBrowserView from "./GlobalBrowserView";
import { GLOBAL_BROWSER_HANDLE } from "./browserConnection";

let paneOnTabs: ((tabs: unknown[]) => void) | undefined;
let paneOnStatus: ((status: string) => void) | undefined;
let paneOnLock: ((holder: unknown) => void) | undefined;
let paneOnMode: ((mode: string, viewport: string) => void) | undefined;
let paneOnAllTabs: ((tabs: unknown[]) => void) | undefined;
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

vi.mock("./BrowserPane", () => ({
  default: ({
    onTabsChange,
    onStatusChange,
    onLockChange,
    onModeChange,
    onAllTabsChange,
    controlRef,
  }: {
    onTabsChange?: (tabs: unknown[]) => void;
    onStatusChange?: (status: string) => void;
    onLockChange?: (holder: unknown) => void;
    onModeChange?: (mode: string, viewport: string) => void;
    onAllTabsChange?: (tabs: unknown[]) => void;
    controlRef?: { current: typeof mockControl | null };
  }) => {
    paneOnTabs = onTabsChange;
    paneOnStatus = onStatusChange;
    paneOnLock = onLockChange;
    paneOnMode = onModeChange;
    paneOnAllTabs = onAllTabsChange;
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

  it("shows the mode line from onMode", () => {
    render(<GlobalBrowserView />);
    act(() => paneOnMode?.("headed", "desktop"));
    expect(screen.getByTestId("browser-mode-line").textContent).toBe("Headed · Desktop");
  });

  it("disables the address bar until the global holder is driving", () => {
    render(<GlobalBrowserView />);
    seedConnected();
    expect(screen.getByTestId("browser-address")).toBeDisabled();
    expect(screen.getByTestId("browser-address-go")).toBeDisabled();
    act(() => paneOnLock?.({ kind: "user", handle: GLOBAL_BROWSER_HANDLE }));
    expect(screen.getByTestId("browser-address")).not.toBeDisabled();
    expect(screen.getByTestId("browser-address-go")).not.toBeDisabled();
  });

  it("normalises addresses and sends navigate", () => {
    render(<GlobalBrowserView />);
    seedConnected();
    act(() => paneOnLock?.({ kind: "user", handle: GLOBAL_BROWSER_HANDLE }));
    fireEvent.change(screen.getByTestId("browser-address"), { target: { value: "example.com" } });
    fireEvent.click(screen.getByTestId("browser-address-go"));
    expect(mockControl.navigate).toHaveBeenCalledWith("https://example.com");
  });

  it("lists tab owners and links task tabs", () => {
    render(<GlobalBrowserView />);
    act(() => paneOnAllTabs?.(allTabs));
    const list = screen.getByTestId("browser-all-tabs");
    expect(list.textContent).toContain("Global");
    expect(list.textContent).toContain("web/fix-login");
    const taskLink = screen.getByRole("link", { name: /task\.example/i });
    expect(taskLink.getAttribute("href")).toBe("#/t/web%2Ffix-login/browser");
  });

  it("switches global tabs while driving", () => {
    render(<GlobalBrowserView />);
    act(() => paneOnAllTabs?.(allTabs));
    const globalTab = screen.getByRole("button", { name: /Global/i });
    expect(globalTab).toBeDisabled();
    act(() => paneOnLock?.({ kind: "user", handle: GLOBAL_BROWSER_HANDLE }));
    expect(globalTab).not.toBeDisabled();
    fireEvent.click(globalTab);
    expect(mockControl.switchTab).toHaveBeenCalledWith("g1");
  });
});