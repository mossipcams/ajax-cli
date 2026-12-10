import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { render, screen } from "@testing-library/react";
import { useRouteFocus } from "./useRouteFocus";
import type { Route } from "@/shared/lib/routes";

function Harness({
  route,
  rows = [],
  transitioning = false,
  taskContent = null,
}: {
  route: Route;
  rows?: string[];
  transitioning?: boolean;
  taskContent?: ReactNode;
}) {
  useRouteFocus(route, transitioning);
  return (
    <>
      <section data-outlet="dashboard" data-testid="dashboard">
        {rows.map((handle) => (
          <div
            key={handle}
            className="task-row"
            role="button"
            tabIndex={0}
            data-handle={handle}
            data-testid={`row-${handle}`}
          />
        ))}
      </section>
      <section data-outlet="task" data-testid="task">{taskContent}</section>
    </>
  );
}

describe("useRouteFocus 1632", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("does not move focus on the initial mount", () => {
    const focus = vi.spyOn(HTMLElement.prototype, "focus");
    render(<Harness route={{ kind: "task", handle: "web/a" }} />);
    expect(focus).not.toHaveBeenCalled();
    expect(document.body).toHaveFocus();
  });

  it("focuses the new route outlet with preventScroll and waits for transition settle", () => {
    const input = <input aria-label="message" />;
    const { rerender } = render(<Harness route={{ kind: "dashboard" }} taskContent={input} />);
    const focusInput = vi.spyOn(screen.getByRole("textbox", { name: "message" }), "focus");
    const focusOutlet = vi.spyOn(screen.getByTestId("task"), "focus");
    rerender(<Harness route={{ kind: "task", handle: "web/a" }} transitioning taskContent={input} />);
    expect(screen.getByTestId("task")).not.toHaveFocus();
    rerender(<Harness route={{ kind: "task", handle: "web/a" }} taskContent={input} />);
    expect(screen.getByTestId("task")).toHaveFocus();
    expect(screen.getByTestId("task")).toHaveAttribute("tabindex", "-1");
    expect(focusInput).not.toHaveBeenCalled();
    expect(screen.getByRole("textbox", { name: "message" })).not.toHaveFocus();
    expect(focusOutlet).toHaveBeenCalledWith({ preventScroll: true });
  });

  it("focuses the dashboard outlet, not the originating task row, when returning", () => {
    const rows = ["web/a", "web/b"];
    const { rerender } = render(<Harness route={{ kind: "dashboard" }} rows={rows} />);
    rerender(<Harness route={{ kind: "task", handle: "web/a" }} rows={rows} />);
    const rowFocus = vi.spyOn(screen.getByTestId("row-web/a"), "focus");
    rerender(<Harness route={{ kind: "dashboard" }} rows={rows} />);
    expect(screen.getByTestId("dashboard")).toHaveFocus();
    expect(rowFocus).not.toHaveBeenCalled();
    expect(screen.getByTestId("row-web/a")).not.toHaveFocus();
  });

  it("focuses the dashboard outlet when the originating row is gone", () => {
    const { rerender } = render(<Harness route={{ kind: "task", handle: "web/gone" }} />);
    rerender(<Harness route={{ kind: "dashboard" }} rows={["web/a"]} />);
    expect(screen.getByTestId("dashboard")).toHaveFocus();
  });

  it("does not steal focus when focus is already inside the new outlet", () => {
    const inside = <button type="button">inside</button>;
    const { rerender } = render(<Harness route={{ kind: "dashboard" }} taskContent={inside} />);
    screen.getByRole("button", { name: "inside" }).focus();
    const focus = vi.spyOn(screen.getByTestId("task"), "focus");
    rerender(<Harness route={{ kind: "task", handle: "web/a" }} taskContent={inside} />);
    expect(focus).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "inside" })).toHaveFocus();
  });
});