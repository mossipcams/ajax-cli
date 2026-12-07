import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { StrictMode } from "react";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import mainSource from "@/app/main.tsx?raw";
import App from "@/app/App";
import cockpit from "@/fixtures/cockpit.json";
import {
  ChatWithSheet,
  prepareChatSurface,
  send,
  typeComposer,
  transport,
} from "@/features/chat/ChatSurface.testHarness";
import Skeleton from "./Skeleton";
import { Button } from "./button";

describe("Skeleton", () => {
  it("renders skeleton rows and optional root testid", () => {
    const { rerender } = render(<Skeleton testid="skeleton-under-test" />);
    expect(screen.getByTestId("skeleton-under-test")).toHaveAttribute("aria-hidden", "true");
    expect(screen.getAllByTestId("skeleton-row")).toHaveLength(4);
    rerender(<Skeleton />);
    expect(screen.queryByTestId("skeleton-under-test")).not.toBeInTheDocument();
    expect(screen.getAllByTestId("skeleton-row")).toHaveLength(4);
    rerender(<Skeleton rows={6} testid="task-skeleton" />);
    expect(screen.getByTestId("task-skeleton")).toBeInTheDocument();
    expect(screen.getAllByTestId("skeleton-row")).toHaveLength(6);
  });
});

describe("Button", () => {
  it("renders variants, native props, merged classes, and asChild children", () => {
    for (const [variant, expectedClasses] of [
      ["default", "pill is-primary"],
      ["secondary", "pill"],
      ["destructive", "pill is-danger"],
    ] as const) {
      const view = render(<Button variant={variant}>Action</Button>);
      const button = screen.getByRole("button", { name: "Action" });
      for (const className of expectedClasses.split(" ")) {
        expect(button.classList.contains(className)).toBe(true);
      }
      view.unmount();
    }
    const onClick = vi.fn();
    const { rerender } = render(
      <Button type="submit" disabled aria-label="Start task" onClick={onClick}>
        Start
      </Button>,
    );
    const button = screen.getByRole("button", { name: "Start task" });
    expect(button.tagName).toBe("BUTTON");
    expect(button).toHaveAttribute("data-slot", "button");
    expect(button).toHaveAttribute("type", "submit");
    expect(button).toBeDisabled();
    rerender(
      <Button variant="secondary" size="default" className="settings-back" onClick={onClick}>
        Back
      </Button>,
    );
    const secondary = screen.getByRole("button", { name: "Back" });
    expect(secondary).toHaveAttribute("data-variant", "secondary");
    expect(secondary).toHaveAttribute("data-size", "default");
    expect(secondary.classList.contains("pill")).toBe(true);
    expect(secondary.classList.contains("settings-back")).toBe(true);
    rerender(
      <Button type="submit" aria-label="Start task" onClick={onClick}>
        Start
      </Button>,
    );
    fireEvent.click(screen.getByRole("button", { name: "Start task" }));
    expect(onClick).toHaveBeenCalledOnce();
    render(
      <Button variant="default" asChild>
        <a href="/tasks">Tasks</a>
      </Button>,
    );
    const link = screen.getByRole("link", { name: "Tasks" });
    expect(link.tagName).toBe("A");
    expect(link).toHaveAttribute("data-slot", "button");
    expect(link.classList.contains("pill")).toBe(true);
    expect(link.classList.contains("is-primary")).toBe(true);
  });
});

describe("StrictMode lifecycle safety", () => {
  beforeEach(() => {
    window.location.hash = "";
    vi.stubGlobal("WebSocket", class { readyState = 1; close() {} addEventListener() {} send() {} });
    vi.stubGlobal("ResizeObserver", class { observe = vi.fn(); disconnect = vi.fn(); });
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("mounts inside StrictMode and fetches cockpit once without listener leaks", async () => {
    expect(mainSource).toMatch(/<StrictMode>/);
    expect(mainSource).toMatch(/from "react"/);
    let cockpitCalls = 0;
    vi.stubGlobal(
      "fetch",
      vi.fn((input: RequestInfo | URL) => {
        const path = String(input);
        if (path === "/api/cockpit") {
          cockpitCalls += 1;
          return Promise.resolve({
            ok: true,
            status: 200,
            text: () => Promise.resolve(JSON.stringify(cockpit)),
          });
        }
        if (path === "/api/version") {
          return Promise.resolve({
            ok: true,
            status: 200,
            text: () => Promise.resolve(JSON.stringify({ version: "v1" })),
          });
        }
        return Promise.reject(new Error(`unexpected fetch: ${path}`));
      }),
    );
    const addSpy = vi.spyOn(window, "addEventListener");
    const removeSpy = vi.spyOn(window, "removeEventListener");
    const { unmount } = render(<StrictMode><App /></StrictMode>);
    await waitFor(() => expect(cockpitCalls).toBeGreaterThan(0));
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(cockpitCalls).toBe(1);
    await waitFor(() => expect(addSpy).toHaveBeenCalled());
    unmount();
    const focusAdds = addSpy.mock.calls.filter(([type]) => type === "focus").length;
    const focusRemoves = removeSpy.mock.calls.filter(([type]) => type === "focus").length;
    expect(focusRemoves).toBe(focusAdds);
  });

  it("emits one Stopped note after stop-and-send when the turn ends", () => {
    prepareChatSurface();
    render(<StrictMode><ChatWithSheet /></StrictMode>);
    typeComposer("First");
    transport.sendPrompt.mockClear();
    typeComposer("Next");
    fireEvent.keyDown(screen.getByLabelText("Message"), { key: "Enter", shiftKey: false });
    send({ type: "turn_end", stopReason: "cancelled" });
    expect(screen.getAllByTestId("session-note-info")).toHaveLength(1);
    expect(screen.getByTestId("session-note-info")).toHaveTextContent("Stopped");
    expect(transport.sendPrompt).toHaveBeenCalledExactlyOnceWith("Next", [], undefined);
  });
});