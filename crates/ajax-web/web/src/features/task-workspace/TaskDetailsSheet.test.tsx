import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, fireEvent, screen, waitFor, within } from "@testing-library/react";
import TaskDetailsSheet from "./TaskDetailsSheet";
import taskDetail from "@/fixtures/task-detail.json";
import type { BrowserTaskDetail } from "@/shared/lib/types";
import * as api from "@/shared/lib/api";

function detail(overrides: Partial<BrowserTaskDetail> = {}): BrowserTaskDetail {
  return { ...(taskDetail as BrowserTaskDetail), ...overrides };
}

function sheetProps(
  overrides: Partial<Parameters<typeof TaskDetailsSheet>[0]> = {},
): Parameters<typeof TaskDetailsSheet>[0] {
  return {
    open: true,
    onOpenChange: vi.fn(),
    panelId: "task-panel",
    mode: "chat",
    detail: detail(),
    ...overrides,
  };
}

function renderSheet(overrides: Partial<Parameters<typeof TaskDetailsSheet>[0]> = {}) {
  return render(<TaskDetailsSheet {...sheetProps(overrides)} />);
}

beforeEach(() => {
  vi.stubGlobal(
    "fetch",
    vi.fn().mockResolvedValue({
      ok: true,
      json: async () => ({
        models: [
          { id: "auto", label: "Auto" },
          { id: "composer-2.5", label: "Composer 2.5" },
        ],
      }),
    }),
  );
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("TaskDetailsSheet chat entry", () => {
  it("hides registry-only tools on a delegated child run", () => {
    renderSheet({
      mode: "chat",
      detail: detail({ parent_handle: "web/parent-task" }),
      onOpenTerminal: vi.fn(),
      onOpenDiff: vi.fn(),
    });

    expect(screen.getByTestId("session-delegated-by")).toBeInTheDocument();
    expect(screen.queryByTestId("session-primary-tools")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Ajax terminal" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Show diff" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Restart agent" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Fresh session" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Switch" })).not.toBeInTheDocument();
  });

  it("opens chat mode with identity and terminal tools", () => {
    const onOpenTerminal = vi.fn();
    renderSheet({ mode: "chat", onOpenTerminal, onOpenDiff: vi.fn() });

    const sheet = screen.getByTestId("task-details-sheet");
    expect(within(sheet).getByTestId("session-primary-tools")).toBeInTheDocument();
    const identity = screen.getByTestId("session-task-identity");
    expect(identity).toHaveTextContent("Fix login");
    expect(identity).toHaveTextContent("web/fix-login");
    expect(within(sheet).getByTestId("session-details-body")).toContainElement(identity);
    fireEvent.click(screen.getByTestId("session-ajax-terminal"));
    expect(onOpenTerminal).toHaveBeenCalledOnce();
  });

  it("closes the sheet before opening the diff from chat mode", () => {
    const calls: string[] = [];
    const onOpenChange = vi.fn(() => calls.push("close"));
    const onOpenDiff = vi.fn(() => calls.push("diff"));
    renderSheet({
      mode: "chat",
      onOpenChange,
      onOpenDiff,
      onOpenTerminal: vi.fn(),
    });

    fireEvent.click(screen.getByRole("button", { name: "Show diff" }));
    expect(onOpenChange).toHaveBeenCalledWith(false);
    expect(onOpenDiff).toHaveBeenCalledOnce();
    expect(calls).toEqual(["close", "diff"]);
  });

  it("calls onSwappedAgent and onMutated after a successful harness swap", async () => {
    vi.spyOn(api, "swapTaskAgent").mockResolvedValue({ ok: true, response: {} });
    const onSwappedAgent = vi.fn();
    const onMutated = vi.fn();
    renderSheet({
      mode: "chat",
      detail: detail({ agent: "cursor" }),
      onSwappedAgent,
      onMutated,
    });

    expect(screen.getByTestId("harness-swap")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("harness-swap-open"));
    fireEvent.click(screen.getByRole("radio", { name: "Codex" }));
    fireEvent.click(screen.getByTestId("harness-swap-apply"));

    await waitFor(() => expect(onSwappedAgent).toHaveBeenCalledOnce());
    expect(onMutated).toHaveBeenCalledOnce();
  });

  it("pre-selects the current harness when the payload uses sentence case (#1842)", () => {
    renderSheet({ mode: "chat", detail: detail({ agent: "Claude" }) });
    fireEvent.click(screen.getByTestId("harness-swap-open"));
    expect(screen.getByRole("radio", { name: "Claude" })).toHaveAttribute("aria-checked", "true");
    expect(screen.getByTestId("harness-swap-apply")).toBeDisabled();
    fireEvent.click(screen.getByRole("radio", { name: "Codex" }));
    expect(screen.getByTestId("harness-swap-apply")).toBeEnabled();
  });
});

describe("TaskDetailsSheet restart agent action", () => {
  it("pins Restart agent as a secondary tool without a quick-actions bar", () => {
    renderSheet({ mode: "chat", detail: detail({ actions: [] }) });
    const primaryTools = screen.getByTestId("session-primary-tools");
    expect(
      within(primaryTools).getByRole("button", { name: "Restart agent" }),
    ).toBeInTheDocument();
    expect(within(primaryTools).getAllByRole("button", { name: "Restart agent" })).toHaveLength(1);
    expect(screen.getByTestId("session-fresh-session")).toBeInTheDocument();
    expect(screen.queryByTestId("session-quick-actions")).not.toBeInTheDocument();
  });

  it("shows Restart agent once in primary tools next to other actions in quick actions", () => {
    renderSheet({
      mode: "chat",
      detail: detail({
        actions: [
          {
            action: "fix-ci",
            label: "Fix CI",
            destructive: false,
            confirmation_required: false,
          },
        ],
      }),
    });
    const primaryTools = screen.getByTestId("session-primary-tools");
    expect(within(primaryTools).getAllByRole("button", { name: "Restart agent" })).toHaveLength(1);
    expect(
      within(screen.getByTestId("session-quick-actions")).getByRole("button", { name: "Fix CI" }),
    ).toBeInTheDocument();
  });

  it("asks for one confirmation, then sends the WebSocket restart without posting an operation", () => {
    const postOperation = vi.spyOn(api, "postOperation");
    const onRestartAgent = vi.fn(() => true);
    const onOpenChange = vi.fn();
    const onResult = vi.fn();
    renderSheet({
      mode: "chat",
      detail: detail({ actions: [] }),
      onRestartAgent,
      onOpenChange,
      onResult,
    });

    fireEvent.click(screen.getByTestId("session-restart-agent"));
    expect(onRestartAgent).not.toHaveBeenCalled();
    expect(screen.getByTestId("session-restart-agent")).toHaveTextContent(
      "Confirm restart agent",
    );

    fireEvent.click(screen.getByTestId("session-restart-agent"));
    expect(onRestartAgent).toHaveBeenCalledOnce();
    expect(onOpenChange).toHaveBeenCalledWith(false);
    expect(onResult).not.toHaveBeenCalled();
    expect(postOperation).not.toHaveBeenCalled();
  });

  it("reports not connected when Restart agent cannot run", () => {
    const onRestartAgent = vi.fn(() => false);
    const onOpenChange = vi.fn();
    const onResult = vi.fn();
    const { unmount } = renderSheet({
      mode: "chat",
      detail: detail({ actions: [] }),
      onRestartAgent,
      onOpenChange,
      onResult,
    });
    fireEvent.click(screen.getByTestId("session-restart-agent"));
    fireEvent.click(screen.getByTestId("session-restart-agent"));
    expect(onRestartAgent).toHaveBeenCalledOnce();
    expect(onOpenChange).toHaveBeenCalledWith(false);
    expect(onResult).toHaveBeenCalledWith(
      "Not connected. Try again once the session reconnects.",
      null,
      true,
    );
    expect(screen.getByTestId("session-restart-agent")).toHaveTextContent("Restart agent");
    unmount();

    const onOpenChangeBare = vi.fn();
    const onResultBare = vi.fn();
    renderSheet({
      mode: "chat",
      detail: detail({ actions: [] }),
      onOpenChange: onOpenChangeBare,
      onResult: onResultBare,
    });
    fireEvent.click(screen.getByTestId("session-restart-agent"));
    fireEvent.click(screen.getByTestId("session-restart-agent"));
    expect(onOpenChangeBare).toHaveBeenCalledWith(false);
    expect(onResultBare).toHaveBeenCalledWith(
      "Not connected. Try again once the session reconnects.",
      null,
      true,
    );
    expect(screen.getByTestId("session-restart-agent")).toHaveTextContent("Restart agent");
  });

  it("runs Fresh session only after a second tap", () => {
    const onClearSession = vi.fn(() => true);
    const onOpenChange = vi.fn();
    renderSheet({
      mode: "chat",
      detail: detail({ actions: [] }),
      onClearSession,
      onOpenChange,
    });
    fireEvent.click(screen.getByTestId("session-fresh-session"));
    expect(onClearSession).not.toHaveBeenCalled();
    expect(onOpenChange).not.toHaveBeenCalled();
    const armed = screen.getByTestId("session-fresh-session");
    expect(armed).toHaveTextContent("Confirm fresh session");
    fireEvent.click(armed);
    expect(onClearSession).toHaveBeenCalledOnce();
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it("closes the sheet and reports an error when Fresh session cannot run disconnected", () => {
    const onClearSession = vi.fn(() => false);
    const onOpenChange = vi.fn();
    const onResult = vi.fn();
    renderSheet({
      mode: "chat",
      detail: detail({ actions: [] }),
      onClearSession,
      onOpenChange,
      onResult,
    });
    fireEvent.click(screen.getByTestId("session-fresh-session"));
    fireEvent.click(screen.getByTestId("session-fresh-session"));
    expect(onClearSession).toHaveBeenCalledOnce();
    expect(onOpenChange).toHaveBeenCalledWith(false);
    expect(onResult).toHaveBeenCalledWith(
      "Not connected. Try again once the session reconnects.",
      null,
      true,
    );
    expect(screen.getByTestId("session-fresh-session")).toHaveTextContent("Fresh session");
  });

  it("resets the Fresh session armed state when the sheet closes", () => {
    const onClearSession = vi.fn(() => true);
    const props = sheetProps({
      mode: "chat",
      detail: detail({ actions: [] }),
      onClearSession,
    });
    const { rerender } = render(<TaskDetailsSheet {...props} />);

    fireEvent.click(screen.getByTestId("session-fresh-session"));
    expect(screen.getByTestId("session-fresh-session")).toHaveTextContent(
      "Confirm fresh session",
    );

    rerender(<TaskDetailsSheet {...props} open={false} />);
    rerender(<TaskDetailsSheet {...props} open />);

    expect(screen.getByTestId("session-fresh-session")).toHaveTextContent("Fresh session");
    expect(onClearSession).not.toHaveBeenCalled();
  });

  it("does not add Restart agent in terminal mode", () => {
    renderSheet({ mode: "terminal", detail: detail({ actions: [] }) });

    expect(screen.queryByTestId("session-quick-actions")).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "Restart agent" }),
    ).not.toBeInTheDocument();
  });

  it("replaces Restart and Fresh session with a failed-start note when lifecycle is Error (#1832)", () => {
    renderSheet({
      mode: "chat",
      detail: detail({
        lifecycle: "Error",
        actions: [
          {
            action: "drop",
            label: "Drop",
            destructive: true,
            confirmation_required: true,
          },
        ],
      }),
    });
    expect(screen.getByTestId("session-failed-start-note")).toHaveTextContent(
      "This task failed to start. Drop it and start again.",
    );
    expect(screen.queryByTestId("session-restart-agent")).not.toBeInTheDocument();
    expect(screen.queryByTestId("session-fresh-session")).not.toBeInTheDocument();
    expect(
      within(screen.getByTestId("session-quick-actions")).getByRole("button", { name: "Drop" }),
    ).toBeInTheDocument();
  });
});

describe("TaskDetailsSheet terminal entry", () => {
  it("shows or hides Ajax chat on the terminal sheet (#1092)", () => {
    const onOpenChat = vi.fn();
    const { unmount: unmountEnabled } = renderSheet({
      mode: "terminal",
      detail: detail({ session_capable: true }),
      orchestrationChat: true,
      onOpenChat,
    });
    const sheet = screen.getByTestId("task-details-sheet");
    fireEvent.click(
      within(within(sheet).getByTestId("task-primary-tools")).getByRole("button", {
        name: "Ajax chat",
      }),
    );
    expect(onOpenChat).toHaveBeenCalledOnce();
    unmountEnabled();

    const onOpenChatAcp = vi.fn();
    const { unmount: unmountAcp } = renderSheet({
      mode: "terminal",
      detail: detail({ session_capable: false, agent: "Codex" }),
      orchestrationChat: true,
      onOpenChat: onOpenChatAcp,
    });
    fireEvent.click(screen.getByRole("button", { name: "Ajax chat" }));
    expect(onOpenChatAcp).toHaveBeenCalledOnce();
    unmountAcp();

    const { unmount: unmountOff } = renderSheet({
      mode: "terminal",
      detail: detail({ session_capable: true }),
      orchestrationChat: false,
      onOpenChat: vi.fn(),
    });
    expect(screen.queryByRole("button", { name: "Ajax chat" })).not.toBeInTheDocument();
    unmountOff();

    renderSheet({
      mode: "terminal",
      detail: detail({ session_capable: false, agent: "Other" }),
      orchestrationChat: true,
      onOpenChat: vi.fn(),
    });
    expect(screen.queryByRole("button", { name: "Ajax chat" })).not.toBeInTheDocument();
  });

  it("does not show harness swap on the terminal sheet", () => {
    renderSheet({ mode: "terminal", detail: detail({ agent: "cursor" }) });
    expect(screen.queryByTestId("harness-swap")).not.toBeInTheDocument();
  });
});

describe("TaskDetailsSheet polish", () => {
  it("closes while restoring focus and when drop confirm arms (#1630)", () => {
    const onOpenChange = vi.fn();
    const sheet = (open: boolean, pendingConfirmAction: string | null = null) => (
      <TaskDetailsSheet
        {...sheetProps({ onOpenChange, pendingConfirmAction: pendingConfirmAction as never })}
        open={open}
      />
    );
    const { rerender } = render(
      <>
        <button data-testid="trigger">Task details</button>
        {sheet(false)}
      </>,
    );
    const button = screen.getByTestId("trigger");
    button.focus();

    rerender(
      <>
        <button data-testid="trigger">Task details</button>
        {sheet(true)}
      </>,
    );
    expect(screen.getByTestId("task-details-sheet")).toBeInTheDocument();

    rerender(
      <>
        <button data-testid="trigger">Task details</button>
        {sheet(false)}
      </>,
    );
    expect(button).toHaveFocus();
    expect(screen.queryByTestId("task-details-sheet")).not.toBeInTheDocument();

    rerender(
      <>
        <button data-testid="trigger">Task details</button>
        {sheet(true)}
      </>,
    );
    rerender(
      <>
        <button data-testid="trigger">Task details</button>
        {sheet(false, "drop")}
      </>,
    );
    expect(screen.queryByTestId("task-details-sheet")).not.toBeInTheDocument();
  });
});

describe("TaskDetailsSheet docker sandbox switch", () => {
  it("renders the switch checked from the sandbox GET", async () => {
    const getSpy = vi
      .spyOn(api, "fetchTaskSandbox")
      .mockResolvedValue({ enabled: true, lockedByEnv: false });
    renderSheet({ mode: "chat" });

    const toggle = await screen.findByTestId("task-sandbox-toggle");
    expect(getSpy).toHaveBeenCalledWith(detail().qualified_handle);
    expect(toggle).toBeChecked();
    expect(toggle).toBeEnabled();
    expect(screen.getByLabelText("Docker sandbox")).toBe(toggle);
    expect(screen.queryByTestId("task-sandbox-restart-hint")).not.toBeInTheDocument();
  });

  it("does not render the switch while the sandbox GET is pending or has failed", async () => {
    vi.spyOn(api, "fetchTaskSandbox").mockReturnValue(new Promise(() => {}));
    const { unmount } = renderSheet({ mode: "chat" });
    expect(screen.queryByTestId("task-sandbox-toggle")).not.toBeInTheDocument();
    unmount();

    vi.spyOn(api, "fetchTaskSandbox").mockRejectedValue(new Error("HTTP 500"));
    renderSheet({ mode: "chat" });
    await waitFor(() => expect(api.fetchTaskSandbox).toHaveBeenCalled());
    expect(screen.queryByTestId("task-sandbox-toggle")).not.toBeInTheDocument();
  });

  it("posts the new value on toggle and shows the restart hint", async () => {
    vi.spyOn(api, "fetchTaskSandbox").mockResolvedValue({ enabled: true, lockedByEnv: false });
    const setSpy = vi
      .spyOn(api, "setTaskSandbox")
      .mockResolvedValue({ enabled: false, lockedByEnv: false });
    renderSheet({ mode: "chat" });
    const toggle = await screen.findByTestId("task-sandbox-toggle");
    fireEvent.click(toggle);
    expect(await screen.findByTestId("task-sandbox-restart-hint")).toHaveTextContent(
      "Restart agent to apply",
    );
    expect(setSpy).toHaveBeenCalledWith(detail().qualified_handle, false);
    expect(toggle).not.toBeChecked();
  });

  it("disables the switch and explains the AJAX_SANDBOX override when the env locks it", async () => {
    vi.spyOn(api, "fetchTaskSandbox").mockResolvedValue({ enabled: false, lockedByEnv: true });
    renderSheet({ mode: "chat" });
    const toggle = await screen.findByTestId("task-sandbox-toggle");
    expect(toggle).toBeDisabled();
    expect(toggle).not.toBeChecked();
    expect(screen.getByTestId("task-sandbox-env-note")).toHaveTextContent(
      "Sandbox is off for every task (AJAX_SANDBOX=off)",
    );
  });

  it("reverts the switch and reports the error when the POST fails", async () => {
    vi.spyOn(api, "fetchTaskSandbox").mockResolvedValue({ enabled: true, lockedByEnv: false });
    vi.spyOn(api, "setTaskSandbox").mockRejectedValue(new Error("sandbox settings are locked"));
    const onResult = vi.fn();
    renderSheet({ mode: "chat", onResult });

    const toggle = await screen.findByTestId("task-sandbox-toggle");
    fireEvent.click(toggle);

    await waitFor(() =>
      expect(onResult).toHaveBeenCalledWith("sandbox settings are locked", null, true),
    );
    expect(toggle).toBeChecked();
    expect(screen.queryByTestId("task-sandbox-restart-hint")).not.toBeInTheDocument();
  });
});

describe("TaskDetailsSheet drag dismiss (#1616)", () => {
  const touch = (type: string, clientY: number, timeStamp = 0) => {
    const event = new Event(type, { bubbles: true });
    Object.defineProperty(event, "touches", { value: [{ clientY }] });
    Object.defineProperty(event, "timeStamp", { value: timeStamp });
    return event;
  };

  function header(): HTMLElement {
    return screen.getByRole("heading", { name: "Task details" });
  }

  it("dismisses when the header is dragged down past the threshold (#1616)", () => {
    const onOpenChange = vi.fn();
    renderSheet({ onOpenChange });
    const grab = header();

    grab.dispatchEvent(touch("touchstart", 0));
    grab.dispatchEvent(touch("touchmove", 300));
    grab.dispatchEvent(touch("touchend", 0));

    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it("does not dismiss on a short drag that releases below the threshold (#1616)", () => {
    const onOpenChange = vi.fn();
    renderSheet({ onOpenChange });
    const grab = header();

    grab.dispatchEvent(touch("touchstart", 0, 0));
    grab.dispatchEvent(touch("touchmove", 20, 400));
    grab.dispatchEvent(touch("touchend", 20, 800));

    expect(onOpenChange).not.toHaveBeenCalled();
    expect(screen.getByTestId("task-details-sheet")).toBeInTheDocument();
  });
});