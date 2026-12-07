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