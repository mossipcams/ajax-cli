import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, act, fireEvent, waitFor } from "@testing-library/react";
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

const CATALOG = {
  models: [
    { id: "model-0", label: "Model 0" },
    { id: "model-1", label: "Model 1" },
  ],
  default: "model-0",
};

function stubCatalog() {
  vi.stubGlobal("fetch", vi.fn().mockResolvedValue({ ok: true, json: async () => CATALOG }));
}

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
    localStorage.clear();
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
    render(<GlobalBrowserView />);
    act(() => paneOnLock?.({ kind: "agent" }));
    act(() => paneOnStatus?.("connected"));
    expect(mockControl.take).toHaveBeenCalledTimes(1);
  });

  it("does not auto-take when another handle holds the lock", () => {
    render(<GlobalBrowserView />);
    act(() => paneOnLock?.({ kind: "user", handle: "web/other-task" }));
    act(() => paneOnStatus?.("connected"));
    expect(mockControl.take).not.toHaveBeenCalled();
  });

  it("does not auto-take before the socket reports lock", () => {
    render(<GlobalBrowserView />);
    act(() => paneOnStatus?.("connected"));
    expect(mockControl.take).not.toHaveBeenCalled();
  });

  it("shows the mode line in the empty state", () => {
    render(<GlobalBrowserView />);
    act(() => paneOnMode?.("headed", "desktop"));
    expect(screen.getByTestId("browser-mode-line").textContent).toBe("Headed · Desktop");
  });

  it("keeps the address bar enabled and shows the active tab URL", () => {
    render(<GlobalBrowserView />);
    seedConnected();
    const address = screen.getByTestId("browser-address") as HTMLInputElement;
    expect(address).not.toBeDisabled();
    expect(address.value).toBe("https://global.example");
  });

  it("sends take then navigate when not driving", () => {
    render(<GlobalBrowserView />);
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
    render(<GlobalBrowserView />);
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
    render(<GlobalBrowserView />);
    seedConnected();
    act(() => paneOnError?.("Navigation failed"));
    expect(screen.getByTestId("browser-error").textContent).toBe("Navigation failed");
    fireEvent.submit(screen.getByTestId("browser-address-form"));
    expect(screen.queryByTestId("browser-error")).not.toBeInTheDocument();
  });

  it("keeps the error until the active tab URL changes", () => {
    render(<GlobalBrowserView />);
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
    render(<GlobalBrowserView />);
    act(() => paneOnAllTabs?.(allTabs));
    const select = screen.getByTestId("browser-all-tabs") as HTMLSelectElement;
    expect(select.textContent).toContain("Global");
    expect(select.textContent).toContain("web/fix-login");
  });

  it("hides the all-tabs select when only one tab exists", () => {
    render(<GlobalBrowserView />);
    act(() => paneOnAllTabs?.([allTabs[0]]));
    expect(screen.queryByTestId("browser-all-tabs")).not.toBeInTheDocument();
  });

  it("switches global tabs via select", () => {
    render(<GlobalBrowserView />);
    act(() => paneOnAllTabs?.(allTabs));
    act(() => paneOnLock?.({ kind: "user", handle: GLOBAL_BROWSER_HANDLE }));
    mockControl.take.mockReset();
    const select = screen.getByTestId("browser-all-tabs");
    fireEvent.change(select, { target: { value: "g1" } });
    expect(mockControl.switchTab).toHaveBeenCalledWith("g1");
  });

  it("takes before switchTab when not driving", () => {
    render(<GlobalBrowserView />);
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
    render(<GlobalBrowserView />);
    act(() => paneOnAllTabs?.(allTabs));
    const select = screen.getByTestId("browser-all-tabs");
    fireEvent.change(select, { target: { value: "t1" } });
    expect(window.location.hash).toBe("#/t/web%2Ffix-login/browser");
    window.location.hash = originalHash;
  });

  it("shows the browser ask panel from Ask agent", () => {
    stubCatalog();
    render(<GlobalBrowserView />);
    fireEvent.click(screen.getByTestId("browser-ask-agent"));
    expect(screen.getByTestId("browser-ask-panel")).toBeInTheDocument();
  });

  it("keeps the auto-selected model when tapping the already-selected agent", async () => {
    stubCatalog();
    render(<GlobalBrowserView />);
    fireEvent.click(screen.getByTestId("browser-ask-agent"));
    await waitFor(() => expect(screen.getByTestId("browser-ask-model")).toHaveTextContent(/Model 0/));
    fireEvent.click(screen.getByRole("radio", { name: "Claude" }));
    await waitFor(() => expect(screen.getByTestId("browser-ask-model")).toHaveTextContent(/Model 0/));
  });

  it("starts a taskless chat on send and renders the surface for @browser:<agent>", () => {
    stubCatalog();
    localStorage.setItem("ajax.browserChat.agent", "codex");
    localStorage.setItem("ajax.browserChat.model.codex", CATALOG.default);
    const renderChat = vi.fn(() => <div data-testid="chat-surface-mock" />);
    render(<GlobalBrowserView renderChat={renderChat} />);
    fireEvent.click(screen.getByTestId("browser-ask-agent"));
    fireEvent.change(screen.getByTestId("browser-ask-input"), { target: { value: "check the page" } });
    fireEvent.click(screen.getByTestId("browser-ask-send"));
    expect(renderChat).toHaveBeenCalledWith("@browser:codex", expect.any(Function), "check the page", expect.any(Function));
    expect(screen.getByTestId("browser-chat")).toBeInTheDocument();
    const onInitialPromptSent = renderChat.mock.calls[0]?.[3];
    expect(onInitialPromptSent).toBeTypeOf("function");
    act(() => onInitialPromptSent?.());
    expect(renderChat).toHaveBeenLastCalledWith("@browser:codex", expect.any(Function), undefined, expect.any(Function));
  });

  it("returns to the ask panel from New chat", () => {
    stubCatalog();
    localStorage.setItem("ajax.browserChat.model.claude", CATALOG.default);
    render(
      <GlobalBrowserView renderChat={() => <div data-testid="chat-surface-mock" />} />,
    );
    fireEvent.click(screen.getByTestId("browser-ask-agent"));
    fireEvent.change(screen.getByTestId("browser-ask-input"), { target: { value: "hello" } });
    fireEvent.click(screen.getByTestId("browser-ask-send"));
    expect(screen.getByTestId("browser-chat")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("browser-chat-change"));
    expect(screen.queryByTestId("browser-chat")).not.toBeInTheDocument();
    expect(screen.getByTestId("browser-ask-panel")).toBeInTheDocument();
  });

  it("releases the drive when the agent turn starts", () => {
    stubCatalog();
    localStorage.setItem("ajax.browserChat.model.claude", CATALOG.default);
    let onBusyChange: ((busy: boolean) => void) | undefined;
    const renderChat = vi.fn((handle: string, busyChange: (busy: boolean) => void) => {
      onBusyChange = busyChange;
      return <div data-testid="chat-surface-mock" />;
    });
    render(<GlobalBrowserView renderChat={renderChat} />);
    seedConnected();
    act(() => paneOnLock?.({ kind: "user", handle: GLOBAL_BROWSER_HANDLE }));
    mockControl.release.mockReset();
    fireEvent.click(screen.getByTestId("browser-ask-agent"));
    fireEvent.change(screen.getByTestId("browser-ask-input"), { target: { value: "hello" } });
    fireEvent.click(screen.getByTestId("browser-ask-send"));
    act(() => onBusyChange?.(true));
    expect(mockControl.release).toHaveBeenCalledTimes(1);
  });

  it("takes the drive back once when the agent turn ends", () => {
    stubCatalog();
    localStorage.setItem("ajax.browserChat.model.claude", CATALOG.default);
    let onBusyChange: ((busy: boolean) => void) | undefined;
    const renderChat = vi.fn((handle: string, busyChange: (busy: boolean) => void) => {
      onBusyChange = busyChange;
      return <div data-testid="chat-surface-mock" />;
    });
    render(<GlobalBrowserView renderChat={renderChat} />);
    seedConnected();
    act(() => paneOnLock?.({ kind: "user", handle: GLOBAL_BROWSER_HANDLE }));
    mockControl.take.mockReset();
    fireEvent.click(screen.getByTestId("browser-ask-agent"));
    fireEvent.change(screen.getByTestId("browser-ask-input"), { target: { value: "hello" } });
    fireEvent.click(screen.getByTestId("browser-ask-send"));
    act(() => onBusyChange?.(true));
    act(() => paneOnLock?.({ kind: "agent" }));
    expect(mockControl.take).not.toHaveBeenCalled();
    act(() => onBusyChange?.(false));
    expect(mockControl.take).toHaveBeenCalledTimes(1);
  });

  it("does not auto-take again on a repeat agent lock after the turn ends", () => {
    stubCatalog();
    localStorage.setItem("ajax.browserChat.model.claude", CATALOG.default);
    let onBusyChange: ((busy: boolean) => void) | undefined;
    const renderChat = vi.fn((handle: string, busyChange: (busy: boolean) => void) => {
      onBusyChange = busyChange;
      return <div data-testid="chat-surface-mock" />;
    });
    render(<GlobalBrowserView renderChat={renderChat} />);
    seedConnected();
    act(() => paneOnLock?.({ kind: "user", handle: GLOBAL_BROWSER_HANDLE }));
    mockControl.take.mockReset();
    fireEvent.click(screen.getByTestId("browser-ask-agent"));
    fireEvent.change(screen.getByTestId("browser-ask-input"), { target: { value: "hello" } });
    fireEvent.click(screen.getByTestId("browser-ask-send"));
    act(() => onBusyChange?.(true));
    act(() => paneOnLock?.({ kind: "agent" }));
    act(() => onBusyChange?.(false));
    expect(mockControl.take).toHaveBeenCalledTimes(1);
    act(() => paneOnLock?.({ kind: "agent" }));
    expect(mockControl.take).toHaveBeenCalledTimes(1);
  });

  it("does not auto-take when another handle holds the lock after the turn ends", () => {
    stubCatalog();
    localStorage.setItem("ajax.browserChat.model.claude", CATALOG.default);
    let onBusyChange: ((busy: boolean) => void) | undefined;
    const renderChat = vi.fn((handle: string, busyChange: (busy: boolean) => void) => {
      onBusyChange = busyChange;
      return <div data-testid="chat-surface-mock" />;
    });
    render(<GlobalBrowserView renderChat={renderChat} />);
    seedConnected();
    act(() => paneOnLock?.({ kind: "user", handle: "web/other-task" }));
    mockControl.take.mockReset();
    fireEvent.click(screen.getByTestId("browser-ask-agent"));
    fireEvent.change(screen.getByTestId("browser-ask-input"), { target: { value: "hello" } });
    fireEvent.click(screen.getByTestId("browser-ask-send"));
    act(() => onBusyChange?.(true));
    act(() => onBusyChange?.(false));
    expect(mockControl.take).not.toHaveBeenCalled();
  });
});
