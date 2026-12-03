import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import type { BrowserAllTabInfo, BrowserTabInfo } from "./browserConnection";
import { GLOBAL_BROWSER_HANDLE, normalizeNavigateUrl } from "./browserConnection";
import BrowserToolbar, { browserStripState } from "./BrowserToolbar";

const mockControl: {
  take: ReturnType<typeof vi.fn>;
  release: ReturnType<typeof vi.fn>;
  switchTab: ReturnType<typeof vi.fn>;
  navigate: ReturnType<typeof vi.fn>;
  history: ReturnType<typeof vi.fn>;
} = {
  take: vi.fn(),
  release: vi.fn(),
  switchTab: vi.fn(),
  navigate: vi.fn(),
  history: vi.fn(),
};

const controlRef = { current: mockControl };
const keyboardInputRef = { current: document.createElement("input") };
const addressInputRef = { current: document.createElement("input") };

const tabs: BrowserTabInfo[] = [
  { id: "1", url: "https://example.com", title: "Example", active: true },
  { id: "2", url: "https://other.test", title: "Other", active: false },
];

const allTabs: BrowserAllTabInfo[] = [
  { id: "g1", url: "https://global.example", title: "Global", active: true, owner: GLOBAL_BROWSER_HANDLE },
  { id: "t1", url: "https://task.example", title: "Task", active: false, owner: "web/fix-login" },
];

describe("browserStripState", () => {
  it("labels agent driving with host", () => {
    const state = browserStripState({ kind: "agent" }, "web/fix-login", "connected", tabs);
    expect(state.stripLabel).toBe("Agent driving · example.com");
    expect(state.driving).toBe(false);
  });
});

describe("BrowserToolbar task variant", () => {
  beforeEach(() => {
    mockControl.take.mockReset();
    mockControl.release.mockReset();
    mockControl.switchTab.mockReset();
    mockControl.history.mockReset();
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  function renderTask(overrides: { driving?: boolean; agentDriving?: boolean } = {}) {
    const driving = overrides.driving ?? false;
    const agentDriving = overrides.agentDriving ?? !driving;
    const { stripLabel, dotClass } = browserStripState(
      driving ? { kind: "user", handle: "web/fix-login" } : { kind: "agent" },
      "web/fix-login",
      "connected",
      tabs,
    );
    return render(
      <BrowserToolbar
        variant="task"
        driving={driving}
        controlRef={controlRef}
        keyboardInputRef={keyboardInputRef}
        onDone={vi.fn()}
        stripLabel={stripLabel}
        dotClass={dotClass}
        agentDriving={agentDriving}
        tabs={tabs}
        activeTabId="1"
        onOpenDetails={vi.fn()}
        detailsOpen={false}
        detailsPanelId="task-details-panel"
      />,
    );
  }

  it("shows take over when not driving and disables history controls", () => {
    renderTask();
    expect(screen.getByTestId("browser-take-over")).toBeInTheDocument();
    expect(screen.getByTestId("browser-back")).toBeDisabled();
    expect(screen.getByTestId("browser-forward")).toBeDisabled();
    expect(screen.getByTestId("browser-reload")).toBeDisabled();
    expect(screen.getByTestId("browser-keyboard")).toBeDisabled();
    expect(screen.getByTestId("browser-live-line")).toBeInTheDocument();
  });

  it("shows release when driving and calls history", () => {
    renderTask({ driving: true, agentDriving: false });
    expect(screen.getByTestId("browser-release")).toBeInTheDocument();
    expect(screen.getByTestId("browser-back")).toBeEnabled();
    fireEvent.click(screen.getByTestId("browser-back"));
    expect(mockControl.history).toHaveBeenCalledWith("back");
    fireEvent.click(screen.getByTestId("browser-forward"));
    expect(mockControl.history).toHaveBeenCalledWith("forward");
    fireEvent.click(screen.getByTestId("browser-reload"));
    expect(mockControl.history).toHaveBeenCalledWith("reload");
  });

  it("focuses keyboard input when enabled", () => {
    const focus = vi.spyOn(keyboardInputRef.current!, "focus");
    renderTask({ driving: true, agentDriving: false });
    fireEvent.click(screen.getByTestId("browser-keyboard"));
    expect(focus).toHaveBeenCalled();
  });

  it("switches tabs when driving", () => {
    renderTask({ driving: true, agentDriving: false });
    const select = screen.getByTestId("browser-tab-select") as HTMLSelectElement;
    expect(select.disabled).toBe(false);
    fireEvent.change(select, { target: { value: "2" } });
    expect(mockControl.switchTab).toHaveBeenCalledWith("2");
  });

  it("renders the task details trigger", () => {
    renderTask();
    const trigger = screen.getByTestId("task-meta-details-trigger");
    expect(trigger).toHaveAttribute("aria-label", "Task details");
    expect(trigger).toHaveAttribute("aria-controls", "task-details-panel");
  });

  it("omits Ask agent in the task variant", () => {
    renderTask();
    expect(screen.queryByTestId("browser-ask-agent")).not.toBeInTheDocument();
  });

  it("toggles chat with aria-pressed and callback", () => {
    const onToggleChat = vi.fn();
    const { stripLabel, dotClass } = browserStripState(
      { kind: "agent" },
      "web/fix-login",
      "connected",
      tabs,
    );
    render(
      <BrowserToolbar
        variant="task"
        driving={false}
        controlRef={controlRef}
        keyboardInputRef={keyboardInputRef}
        onDone={vi.fn()}
        stripLabel={stripLabel}
        dotClass={dotClass}
        agentDriving
        tabs={tabs}
        activeTabId="1"
        chatOpen
        onToggleChat={onToggleChat}
      />,
    );
    const toggle = screen.getByTestId("browser-chat-toggle");
    expect(toggle).toHaveAttribute("aria-pressed", "true");
    fireEvent.click(toggle);
    expect(onToggleChat).toHaveBeenCalledTimes(1);
  });
});

describe("BrowserToolbar global variant", () => {
  beforeEach(() => {
    mockControl.take.mockReset();
    mockControl.switchTab.mockReset();
  });

  it("submits address on enter and shows all-tabs options", () => {
    const onSubmit = vi.fn((event: { preventDefault(): void }) => event.preventDefault());
    render(
      <BrowserToolbar
        variant="global"
        driving={true}
        controlRef={controlRef}
        keyboardInputRef={keyboardInputRef}
        onDone={vi.fn()}
        addressDraft="https://example.com"
        addressInputRef={addressInputRef}
        onAddressChange={vi.fn()}
        onAddressFocus={vi.fn()}
        onAddressBlur={vi.fn()}
        onAddressSubmit={onSubmit}
        activeHost="example.com"
        activeTitle="Example"
        otherDrivingHandle={null}
        errorMessage=""
        allTabs={allTabs}
        activeGlobalTabId="g1"
        onAllTabSelect={vi.fn()}
      />,
    );
    fireEvent.submit(screen.getByTestId("browser-address-form"));
    expect(onSubmit).toHaveBeenCalled();
    const select = screen.getByTestId("browser-all-tabs");
    expect(select.textContent).toContain("Global");
    expect(select.textContent).toContain("web/fix-login");
  });

  it("uses a text input with url inputmode and a novalidate form", () => {
    render(
      <BrowserToolbar
        variant="global"
        driving={true}
        controlRef={controlRef}
        keyboardInputRef={keyboardInputRef}
        onDone={vi.fn()}
        addressDraft="localhost:3000/login"
        addressInputRef={addressInputRef}
        onAddressChange={vi.fn()}
        onAddressFocus={vi.fn()}
        onAddressBlur={vi.fn()}
        onAddressSubmit={(event) => event.preventDefault()}
        activeHost="localhost"
        activeTitle=""
        otherDrivingHandle={null}
        errorMessage=""
        allTabs={allTabs}
        activeGlobalTabId="g1"
        onAllTabSelect={vi.fn()}
      />,
    );
    const input = screen.getByTestId("browser-address") as HTMLInputElement;
    expect(input).toHaveAttribute("type", "text");
    expect(input).toHaveAttribute("inputmode", "url");
    expect(screen.getByTestId("browser-address-form")).toHaveAttribute("novalidate");
  });

  it("submits a scheme-less address through navigate as an http url", () => {
    const onAddressSubmit = vi.fn((event: { preventDefault(): void }) => {
      event.preventDefault();
      controlRef.current?.navigate(normalizeNavigateUrl("localhost:3000/login"));
    });
    render(
      <BrowserToolbar
        variant="global"
        driving={true}
        controlRef={controlRef}
        keyboardInputRef={keyboardInputRef}
        onDone={vi.fn()}
        addressDraft="localhost:3000/login"
        addressInputRef={addressInputRef}
        onAddressChange={vi.fn()}
        onAddressFocus={vi.fn()}
        onAddressBlur={vi.fn()}
        onAddressSubmit={onAddressSubmit}
        activeHost="localhost"
        activeTitle=""
        otherDrivingHandle={null}
        errorMessage=""
        allTabs={allTabs}
        activeGlobalTabId="g1"
        onAllTabSelect={vi.fn()}
      />,
    );
    fireEvent.submit(screen.getByTestId("browser-address-form"));
    expect(mockControl.navigate).toHaveBeenCalledWith("http://localhost:3000/login");
  });

  it("shows take over beside disabled address when another handle drives", () => {
    render(
      <BrowserToolbar
        variant="global"
        driving={false}
        controlRef={controlRef}
        keyboardInputRef={keyboardInputRef}
        onDone={vi.fn()}
        addressDraft=""
        addressInputRef={addressInputRef}
        onAddressChange={vi.fn()}
        onAddressFocus={vi.fn()}
        onAddressBlur={vi.fn()}
        onAddressSubmit={vi.fn()}
        activeHost={null}
        activeTitle=""
        otherDrivingHandle="web/other"
        errorMessage=""
        allTabs={[]}
        activeGlobalTabId=""
        onAllTabSelect={vi.fn()}
      />,
    );
    expect(screen.getByTestId("browser-address")).toBeDisabled();
    expect(screen.getByPlaceholderText("web/other is driving")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("browser-take-over"));
    expect(mockControl.take).toHaveBeenCalled();
  });

  it("shows Ask agent and wires the callback", () => {
    const onAskAgent = vi.fn();
    render(
      <BrowserToolbar
        variant="global"
        driving={true}
        controlRef={controlRef}
        keyboardInputRef={keyboardInputRef}
        onDone={vi.fn()}
        addressDraft=""
        addressInputRef={addressInputRef}
        onAddressChange={vi.fn()}
        onAddressFocus={vi.fn()}
        onAddressBlur={vi.fn()}
        onAddressSubmit={vi.fn()}
        activeHost={null}
        activeTitle=""
        otherDrivingHandle={null}
        errorMessage=""
        allTabs={[]}
        activeGlobalTabId=""
        onAllTabSelect={vi.fn()}
        onAskAgent={onAskAgent}
      />,
    );
    fireEvent.click(screen.getByTestId("browser-ask-agent"));
    expect(onAskAgent).toHaveBeenCalledTimes(1);
  });
});
