import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, fireEvent, screen } from "@testing-library/react";
import ResultPanel from "./ResultPanel";
import { CONFIRM_TIMEOUT_MS, DROP_UNDO_MS } from "@/shared/lib/polling";

const CONFIRM_MSG = "Confirm Drop for web/x?";
const UNDO_MSG = "Dropping web/x…";

describe("ResultPanel", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("renders content, error chrome, and live-region roles", () => {
    const { rerender } = render(
      <ResultPanel message="Review completed" output="logs here" isError={false} />,
    );
    expect(screen.getByText("Review completed")).toBeInTheDocument();
    expect(screen.getByText("logs here").textContent).toContain("logs here");
    rerender(<ResultPanel message="Action failed" isError={true} />);
    expect(screen.getByRole("alert").classList.contains("is-error")).toBe(true);
    const panel = screen.getByRole("alert");
    expect(panel).toHaveAttribute("role", "alert");
    expect(panel).toHaveAttribute("aria-live", "assertive");
    rerender(<ResultPanel message="ok" isError={false} />);
    expect(panel).toHaveAttribute("role", "status");
    expect(panel).toHaveAttribute("aria-live", "polite");
  });

  it("routes Dismiss to commit handlers or onDismiss only", () => {
    const onCommit = vi.fn();
    const onUndo = vi.fn();
    const onDismiss = vi.fn();
    const view = render(
      <ResultPanel message={UNDO_MSG} onCommit={onCommit} onUndo={onUndo} onDismiss={onDismiss} />,
    );
    fireEvent.click(screen.getByText("Dismiss"));
    expect(onCommit).toHaveBeenCalledOnce();
    expect(onUndo).not.toHaveBeenCalled();
    expect(onDismiss).toHaveBeenCalledOnce();
    view.unmount();

    const idleCommit = vi.fn();
    const idleUndo = vi.fn();
    const idleDismiss = vi.fn();
    render(<ResultPanel message="Done" isError={false} onDismiss={idleDismiss} />);
    fireEvent.click(screen.getByText("Dismiss"));
    expect(idleDismiss).toHaveBeenCalledOnce();
    expect(idleCommit).not.toHaveBeenCalled();
    expect(idleUndo).not.toHaveBeenCalled();
  });

  it("auto-dismisses success and error toasts on schedule", () => {
    const successDismiss = vi.fn();
    render(<ResultPanel message="Done" isError={false} onDismiss={successDismiss} />);
    expect(successDismiss).not.toHaveBeenCalled();
    vi.advanceTimersByTime(4000);
    expect(successDismiss).toHaveBeenCalledOnce();

    const errorDismiss = vi.fn();
    render(<ResultPanel message="Boom" isError={true} onDismiss={errorDismiss} />);
    vi.advanceTimersByTime(4000);
    expect(errorDismiss).not.toHaveBeenCalled();
    vi.advanceTimersByTime(8000);
    expect(errorDismiss).toHaveBeenCalledOnce();
  });

  it("Undo click, undo timer survival, and undo window commit", () => {
    const onUndo = vi.fn();
    const onDismiss = vi.fn();
    const view = render(<ResultPanel message={UNDO_MSG} onUndo={onUndo} onDismiss={onDismiss} />);
    expect(screen.getByText("Undo")).toBeInTheDocument();
    fireEvent.click(screen.getByText("Undo"));
    expect(onUndo).toHaveBeenCalledOnce();
    expect(onDismiss).toHaveBeenCalledOnce();
    view.unmount();

    const commitSpy = vi.fn();
    const { rerender, unmount } = render(
      <ResultPanel message={UNDO_MSG} onCommit={() => commitSpy()} onDismiss={vi.fn()} />,
    );
    vi.advanceTimersByTime(DROP_UNDO_MS / 2);
    rerender(
      <ResultPanel message={UNDO_MSG} onCommit={() => commitSpy()} onDismiss={vi.fn()} />,
    );
    vi.advanceTimersByTime(DROP_UNDO_MS / 2);
    expect(commitSpy).toHaveBeenCalledOnce();
    unmount();

    const onCommit = vi.fn();
    const undoDismiss = vi.fn();
    render(<ResultPanel message={UNDO_MSG} onCommit={onCommit} onDismiss={undoDismiss} />);
    expect(onCommit).not.toHaveBeenCalled();
    vi.advanceTimersByTime(DROP_UNDO_MS);
    expect(onCommit).toHaveBeenCalledOnce();
    expect(undoDismiss).toHaveBeenCalledOnce();
  });

  it("groups confirm actions and focuses Cancel when confirm mode starts (1630)", () => {
    render(<ResultPanel message={CONFIRM_MSG} onConfirm={vi.fn()} onDismiss={vi.fn()} />);
    const actions = screen.getByTestId("result-actions");
    expect(actions).toContainElement(screen.getByRole("button", { name: "Confirm" }));
    expect(actions).toContainElement(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.getByRole("button", { name: "Cancel" })).toHaveFocus();
  });

  it.each([
    ["Confirm", "onConfirm", "onDismiss"],
    ["Cancel", "onCancelConfirm", "onDismiss"],
  ] as const)("%s click in confirm mode", (button, handler, alsoHandler) => {
    const spies = {
      onConfirm: vi.fn(),
      onCancelConfirm: vi.fn(),
      onDismiss: vi.fn(),
    };
    render(
      <ResultPanel
        message={CONFIRM_MSG}
        onConfirm={spies.onConfirm}
        onCancelConfirm={spies.onCancelConfirm}
        onDismiss={spies.onDismiss}
      />,
    );
    fireEvent.click(screen.getByText(button));
    expect(spies[handler]).toHaveBeenCalledOnce();
    expect(spies[alsoHandler]).toHaveBeenCalledOnce();
  });

  it("confirm mode Escape, double-click, and timeout (1630)", () => {
    const onConfirm = vi.fn();
    const onCancelConfirm = vi.fn();
    const view = render(
      <ResultPanel
        message={CONFIRM_MSG}
        onConfirm={onConfirm}
        onCancelConfirm={onCancelConfirm}
        onDismiss={vi.fn()}
      />,
    );
    fireEvent.keyDown(screen.getByText(CONFIRM_MSG), { key: "Escape" });
    expect(onCancelConfirm).toHaveBeenCalledOnce();
    expect(onConfirm).not.toHaveBeenCalled();
    view.unmount();

    const doubleConfirm = vi.fn();
    render(<ResultPanel message={CONFIRM_MSG} onConfirm={doubleConfirm} onDismiss={vi.fn()} />);
    const confirm = screen.getByText("Confirm");
    confirm.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    confirm.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    expect(doubleConfirm).toHaveBeenCalledOnce();
    render(
      <ResultPanel message={CONFIRM_MSG} onConfirm={doubleConfirm} onDismiss={vi.fn()} />,
    ).unmount();

    const onConfirmTimeout = vi.fn();
    const timeoutDismiss = vi.fn();
    render(
      <ResultPanel
        message={CONFIRM_MSG}
        onConfirm={vi.fn()}
        onConfirmTimeout={onConfirmTimeout}
        onDismiss={timeoutDismiss}
      />,
    );
    vi.advanceTimersByTime(CONFIRM_TIMEOUT_MS);
    expect(onConfirmTimeout).toHaveBeenCalledOnce();
    expect(timeoutDismiss).toHaveBeenCalledOnce();
  });
});