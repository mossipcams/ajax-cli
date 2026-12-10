import { describe, it, expect, beforeEach, afterEach, vi } from "vitest";
import { render, screen, fireEvent, waitFor, within } from "@testing-library/react";
import App from "./App";
import cockpit from "@/fixtures/cockpit.json";

describe("App training modal route coupling", () => {
  beforeEach(() => {
    window.location.hash = "";
    vi.stubGlobal("WebSocket", class { readyState = 1; close() {} addEventListener() {} send() {} });
    vi.stubGlobal("ResizeObserver", class { observe = vi.fn(); disconnect = vi.fn(); });
    vi.stubGlobal("fetch", vi.fn((input: RequestInfo | URL) => {
      const path = String(input);
      if (path === "/api/cockpit") return Promise.resolve({ ok: true, status: 200, text: () => Promise.resolve(JSON.stringify(cockpit)) });
      if (path === "/api/version") return Promise.resolve({ ok: true, status: 200, text: () => Promise.resolve(JSON.stringify({ version: "test" })) });
      if (path === "/api/training/status") return Promise.resolve({ ok: true, status: 200, text: () => Promise.resolve(JSON.stringify({ state: "idle" })) });
      if (path === "/api/training/models") return Promise.resolve({ ok: true, status: 200, text: () => Promise.resolve(JSON.stringify({ profiles: [], active_profile: null, running: false })) });
      return Promise.reject(new Error(`unexpected fetch: ${path}`));
    }));
  });
  afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); });

  it("opens the training modal from the bottom-nav Local button", async () => {
    const fetchMock = globalThis.fetch as ReturnType<typeof vi.fn>;
    const trainingStatusCalls = () =>
      fetchMock.mock.calls.filter(([path]) => String(path) === "/api/training/status").length;
    render(<App />);
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(trainingStatusCalls()).toBe(0);
    fireEvent.click(screen.getByRole("button", { name: "Local" }));
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByRole("heading", { name: "Local" })).toBeInTheDocument();
    await vi.waitFor(() => expect(trainingStatusCalls()).toBeGreaterThan(0));
    fireEvent.keyDown(dialog, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  });
});