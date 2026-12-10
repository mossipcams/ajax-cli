import { describe, it, expect, beforeEach, afterEach, vi } from "vitest";
import { render, screen, act } from "@testing-library/react";
import App from "./App";
import cockpit from "@/fixtures/cockpit.json";
import taskDetail from "@/fixtures/task-detail.json";
import { taskHash } from "@/shared/lib/routes";
import { ERROR_HOLD_MS } from "@/shared/ui/ConnectionStatus";
function setHash(hash: string) {
  window.location.hash = hash;
  window.dispatchEvent(new HashChangeEvent("hashchange"));
}
function jsonResponse(body: unknown, status = 200) {
  return { ok: status >= 200 && status < 300, status, text: () => Promise.resolve(JSON.stringify(body)) };
}
function installShell() {
  window.location.hash = "";
  document.title = "";
  Object.defineProperty(document, "hidden", { configurable: true, value: false });
  Object.defineProperty(document, "visibilityState", { configurable: true, value: "visible" });
  vi.stubGlobal("WebSocket", class { readyState = 1; close() {} addEventListener() {} send() {} });
  vi.stubGlobal("ResizeObserver", class { observe = vi.fn(); disconnect = vi.fn(); });
}
function installFetch(onCockpit: (calls: number) => ReturnType<typeof jsonResponse> | Promise<ReturnType<typeof jsonResponse>>, onOps?: (body: string) => void) {
  let cockpitCalls = 0;
  const fetchMock = vi.fn((input: RequestInfo | URL, init?: RequestInit) => {
    const path = String(input);
    if (path === "/api/cockpit") { cockpitCalls += 1; return Promise.resolve(onCockpit(cockpitCalls)); }
    if (path === "/api/version") return Promise.resolve(jsonResponse({ version: "v1" }));
    if (path.startsWith("/api/tasks/")) return Promise.resolve(jsonResponse(taskDetail));
    if (path === "/api/operations") { onOps?.(String(init?.body ?? "")); return Promise.resolve(jsonResponse(onOps ? { ok: true } : {})); }
    return Promise.reject(new Error(`unexpected fetch: ${path}`));
  });
  vi.stubGlobal("fetch", fetchMock);
  return { cockpitCalls: () => cockpitCalls };
}
describe("App polling cadence", () => {
  beforeEach(() => installShell());
  afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); });
  it("polls the cockpit on the dashboard cadence", async () => {
    vi.useFakeTimers();
    const { cockpitCalls } = installFetch(() => jsonResponse(cockpit));
    render(<App />);
    await vi.waitFor(() => expect(cockpitCalls()).toBe(1));
    await vi.advanceTimersByTimeAsync(9000);
    await vi.waitFor(() => expect(cockpitCalls()).toBe(4));
  });
  it("#1612 holds the banner when a background poll fails once and recovers", async () => {
    vi.useFakeTimers();
    const { cockpitCalls } = installFetch((n) => (n === 2 ? Promise.reject(new Error("network error")) : jsonResponse(cockpit)));
    render(<App />);
    await vi.waitFor(() => expect(cockpitCalls()).toBe(1));
    await vi.advanceTimersByTimeAsync(3000);
    await vi.waitFor(() => expect(cockpitCalls()).toBe(2));
    const status = screen.getByTestId("connection-status");
    await vi.waitFor(() => expect(status).toHaveAttribute("data-state", "reconnecting"));
    expect(status).not.toHaveAttribute("data-state", "backend unreachable");
    await vi.advanceTimersByTimeAsync(3000);
    await vi.waitFor(() => expect(cockpitCalls()).toBe(3));
    await vi.waitFor(() => expect(status).toHaveAttribute("data-state", "connected"));
  });
  it("#1612 shows the banner after the hold when every background poll keeps failing", async () => {
    vi.useFakeTimers();
    const { cockpitCalls } = installFetch((n) => (n === 1 ? jsonResponse(cockpit) : Promise.reject(new Error("network error"))));
    render(<App />);
    await vi.waitFor(() => expect(cockpitCalls()).toBe(1));
    await vi.advanceTimersByTimeAsync(3000);
    await vi.waitFor(() => expect(cockpitCalls()).toBe(2));
    await vi.waitFor(() => expect(screen.getByTestId("connection-status")).toHaveAttribute("data-state", "reconnecting"));
    await vi.advanceTimersByTimeAsync(ERROR_HOLD_MS);
    await vi.waitFor(() => expect(screen.getByTestId("connection-status")).toHaveAttribute("data-state", "backend unreachable"));
  });
  it("polls the cockpit on the idle cadence when every card is idle", async () => {
    vi.useFakeTimers();
    const quiet = { ...cockpit, cards: cockpit.cards.map((card) => ({ ...card, status: "idle" })) };
    const { cockpitCalls } = installFetch(() => jsonResponse(quiet));
    render(<App />);
    await vi.waitFor(() => expect(cockpitCalls()).toBe(1));
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    await vi.advanceTimersByTimeAsync(3000);
    expect(cockpitCalls()).toBe(1);
    await vi.advanceTimersByTimeAsync(7000);
    await vi.waitFor(() => expect(cockpitCalls()).toBe(2));
  });
  it("reschedules the cockpit interval when the route cadence changes", async () => {
    vi.useFakeTimers();
    const { cockpitCalls } = installFetch(() => jsonResponse(cockpit));
    render(<App />);
    await vi.waitFor(() => expect(cockpitCalls()).toBe(1));
    await act(async () => { setHash(taskHash("web/a")); });
    expect(screen.getByTestId("outlet-task")).toBeInTheDocument();
    const afterRouteChange = cockpitCalls();
    await vi.advanceTimersByTimeAsync(9000);
    expect(cockpitCalls()).toBe(afterRouteChange);
    await vi.advanceTimersByTimeAsync(1000);
    await vi.waitFor(() => expect(cockpitCalls()).toBe(afterRouteChange + 1));
  });
  it("refreshes the cockpit when returning from a failed task route", async () => {
    vi.useFakeTimers();
    let cockpitCalls = 0;
    vi.stubGlobal("fetch", vi.fn((input: RequestInfo | URL) => {
      const path = String(input);
      if (path === "/api/cockpit") { cockpitCalls += 1; return Promise.resolve(jsonResponse(cockpit)); }
      if (path === "/api/version") return Promise.resolve(jsonResponse({ version: "v1" }));
      if (path.startsWith("/api/tasks/")) return Promise.resolve(jsonResponse({}, 404));
      if (path === "/api/operations") return Promise.resolve(jsonResponse({}));
      return Promise.reject(new Error(`unexpected fetch: ${path}`));
    }));
    render(<App />);
    await vi.waitFor(() => expect(cockpitCalls).toBe(1));
    await act(async () => { setHash(taskHash("web/missing")); });
    await vi.waitFor(() => expect(screen.getByTestId("task-load-error")).toBeInTheDocument());
    expect(screen.getByTestId("connection-status")).toHaveAttribute("data-state", "connected");
    const beforeReturn = cockpitCalls;
    await act(async () => { setHash(""); });
    await vi.waitFor(() => expect(cockpitCalls).toBeGreaterThan(beforeReturn));
    expect(screen.getByTestId("connection-status")).toHaveAttribute("data-state", "connected");
  });
  it("keeps one focus listener across re-renders", async () => {
    vi.useFakeTimers();
    const { cockpitCalls } = installFetch(() => jsonResponse(cockpit));
    const addSpy = vi.spyOn(window, "addEventListener");
    render(<App />);
    await vi.waitFor(() => expect(cockpitCalls()).toBe(1));
    expect(addSpy.mock.calls.filter(([type]) => type === "focus").length).toBe(1);
    const beforeFocus = cockpitCalls();
    window.dispatchEvent(new Event("focus"));
    await vi.advanceTimersByTimeAsync(750);
    await vi.waitFor(() => expect(cockpitCalls()).toBe(beforeFocus + 1));
    await vi.advanceTimersByTimeAsync(0);
    expect(cockpitCalls()).toBe(beforeFocus + 1);
  });
  it("coalesces overlapping shell recovery signals into one trailing cockpit load", async () => {
    vi.useFakeTimers();
    let cockpitCalls = 0;
    let rejectFirst!: (reason?: unknown) => void;
    let resolveSecond!: (value: ReturnType<typeof jsonResponse>) => void;
    const firstPending = new Promise<ReturnType<typeof jsonResponse>>((_, reject) => { rejectFirst = reject; });
    const secondPending = new Promise<ReturnType<typeof jsonResponse>>((resolve) => { resolveSecond = resolve; });
    const flush = async () => { await Promise.resolve(); await Promise.resolve(); await Promise.resolve(); };
    vi.stubGlobal("fetch", vi.fn((input: RequestInfo | URL) => {
      const path = String(input);
      if (path === "/api/cockpit") {
        cockpitCalls += 1;
        if (cockpitCalls === 1) return firstPending;
        if (cockpitCalls === 2) return secondPending;
        return Promise.reject(new Error(`unexpected extra cockpit call: ${cockpitCalls}`));
      }
      if (path === "/api/version") return Promise.resolve(jsonResponse({ version: "v1" }));
      if (path.startsWith("/api/tasks/")) return Promise.resolve(jsonResponse(taskDetail));
      if (path === "/api/operations") return Promise.resolve(jsonResponse({}));
      return Promise.reject(new Error(`unexpected fetch: ${path}`));
    }));
    render(<App />);
    await act(async () => { await Promise.resolve(); });
    expect(cockpitCalls).toBe(1);
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
      window.dispatchEvent(new Event("pageshow"));
      window.dispatchEvent(new Event("online"));
      Object.defineProperty(document, "visibilityState", { configurable: true, value: "visible" });
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(cockpitCalls).toBe(1);
    await vi.advanceTimersByTimeAsync(750);
    await act(async () => { rejectFirst(new Error("network error")); await flush(); });
    expect(cockpitCalls).toBe(2);
    await act(async () => { resolveSecond(jsonResponse(cockpit)); await flush(); });
    await vi.waitFor(() => expect(screen.getByTestId("connection-status")).toHaveAttribute("data-state", "connected"));
    expect(cockpitCalls).toBe(2);
  });
  it("does not re-resume an open task when the cockpit projection changes", async () => {
    let cockpitCalls = 0;
    let resumeCalls = 0;
    vi.stubGlobal("fetch", vi.fn((input: RequestInfo | URL, init?: RequestInit) => {
      const path = String(input);
      if (path === "/api/cockpit") {
        cockpitCalls += 1;
        return Promise.resolve(jsonResponse({ ...cockpit, cards: cockpit.cards.map((card, index) => (index === 0 ? { ...card, title: `Changed ${cockpitCalls}` } : card)) }));
      }
      if (path === "/api/version") return Promise.resolve(jsonResponse({ version: "test" }));
      if (path.startsWith("/api/tasks/")) return Promise.resolve(jsonResponse(taskDetail));
      if (path === "/api/operations") {
        if (String(init?.body ?? "").includes('"resume"')) resumeCalls += 1;
        return Promise.resolve(jsonResponse({ ok: true }));
      }
      return Promise.reject(new Error(`unexpected fetch: ${path}`));
    }));
    vi.useFakeTimers();
    render(<App />);
    await act(async () => { setHash(taskHash("web/a")); });
    expect(screen.getByTestId("outlet-task")).toBeInTheDocument();
    await vi.waitFor(() => expect(resumeCalls).toBe(1));
    const pollsAtStart = cockpitCalls;
    await act(async () => { await vi.advanceTimersByTimeAsync(15000); });
    expect(cockpitCalls).toBeGreaterThan(pollsAtStart);
    expect(resumeCalls).toBe(1);
  });
  it("removes shell listeners on unmount", async () => {
    vi.useFakeTimers();
    const { cockpitCalls } = installFetch(() => jsonResponse(cockpit));
    const { unmount } = render(<App />);
    await vi.waitFor(() => expect(cockpitCalls()).toBe(1));
    unmount();
    const afterUnmount = cockpitCalls();
    window.dispatchEvent(new Event("focus"));
    await vi.advanceTimersByTimeAsync(5000);
    expect(cockpitCalls()).toBe(afterUnmount);
  });
});