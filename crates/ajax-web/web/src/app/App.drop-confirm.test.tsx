import { describe, it, expect, beforeEach, afterEach, vi } from "vitest";
import { render, screen, fireEvent, waitFor, within } from "@testing-library/react";
import { act } from "react";
import App from "./App";
import * as telemetry from "@/shared/lib/telemetry";
import { CONFIRM_TIMEOUT_MS, DROP_UNDO_MS, REFRESH_INTERVAL_TERMINAL_MS } from "@/shared/lib/polling";
import { writeOrchestrationChatEnabled } from "@/features/settings/public";
import cockpit from "@/fixtures/cockpit.json";
import taskDetail from "@/fixtures/task-detail.json";
const FIX_LOGIN = "#/t/web%2Ffix-login";
const OTHER_TASK = { ...taskDetail, qualified_handle: "web/other", title: "Other task" };
const SESSION_DETAIL = { ...taskDetail, session_capable: true };
function setHash(hash: string) {
  window.location.hash = hash;
  window.dispatchEvent(new HashChangeEvent("hashchange"));
}
function jsonResponse(body: unknown, status = 200) {
  return { ok: status >= 200 && status < 300, status, text: () => Promise.resolve(JSON.stringify(body)) };
}
function hasAction(operations: unknown[], action: string) {
  return operations.some((op) => (op as { action?: string }).action === action);
}
type Ops = unknown[];
function installFetch(ops: Ops = [], extra: {
  tasks?: Record<string, unknown>;
  cockpitBody?: unknown;
  operationsReject?: boolean;
  taskBody?: unknown;
  reviewActions?: boolean;
  session?: boolean;
} = {}) {
  const taskBody = extra.taskBody ?? (extra.session ? SESSION_DETAIL : taskDetail);
  vi.stubGlobal("fetch", vi.fn((input: RequestInfo | URL, init?: RequestInit) => {
    const path = String(input);
    if (path === "/api/cockpit") return Promise.resolve(jsonResponse(extra.cockpitBody ?? cockpit));
    if (path === "/api/version") return Promise.resolve(jsonResponse({ version: "test" }));
    if (extra.session && path.startsWith("/api/session/models")) return Promise.resolve(jsonResponse({ models: [{ id: "auto", label: "Auto" }] }));
    if (path === "/api/tasks/web%2Ffix-login") return Promise.resolve(jsonResponse(extra.tasks?.fix ?? taskBody));
    if (path === "/api/tasks/web%2Fother") return Promise.resolve(jsonResponse(extra.tasks?.other ?? OTHER_TASK));
    if (path.startsWith("/api/tasks/")) return Promise.resolve(jsonResponse(taskBody));
    if (path === "/api/operations") {
      ops.push(JSON.parse(String(init?.body ?? "{}")));
      if (extra.operationsReject) return Promise.reject(new Error("network down"));
      return Promise.resolve(jsonResponse(extra.reviewActions ? { ok: true, cockpit } : { ok: true }));
    }
    return Promise.reject(new Error(`unexpected fetch: ${path}`));
  }));
}
function swipeRowLeft(row: HTMLElement, distance = 200) {
  fireEvent.touchStart(row, { touches: [{ clientX: 320, clientY: 40 }] });
  fireEvent.touchMove(row, { touches: [{ clientX: 320 - distance, clientY: 40 }] });
  fireEvent.touchEnd(row, { changedTouches: [{ clientX: 320 - distance, clientY: 40 }] });
}

function installShell(session = false) {
  window.location.hash = "";
  document.title = "";
  localStorage.clear();
  if (session) writeOrchestrationChatEnabled(true);
  Object.defineProperty(document, "hidden", { configurable: true, value: false });
  Object.defineProperty(document, "visibilityState", { configurable: true, value: "visible" });
  vi.stubGlobal("WebSocket", class { readyState = 1; close() {} addEventListener() {} send() {} });
  vi.stubGlobal("ResizeObserver", class { observe = vi.fn(); disconnect = vi.fn(); });
}
async function openDrop(hash = FIX_LOGIN, dropLabel = "Drop") {
  setHash(hash);
  fireEvent.click(await screen.findByText(dropLabel));
  expect(await screen.findByTestId("result-panel-confirm")).toBeInTheDocument();
}
async function confirmDropping() {
  fireEvent.click(await screen.findByText("Confirm"));
  expect(await screen.findByTestId("result-panel")).toHaveTextContent(/Dropping/);
}
async function beginDropping(ops: Ops = [], extra: Parameters<typeof installFetch>[1] = {}) {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  installFetch(ops, extra);
  render(<App />);
  await openDrop();
  await confirmDropping();
}
describe("App drop shell confirm", () => {
  beforeEach(() => installShell());
  afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); });
  it("#1831 warns on cold dashboard Drop from cockpit card git without task detail", async () => {
    const cockpitWithGit = {
      ...cockpit,
      cards: [
        {
          ...cockpit.cards[0],
          git: { unpushed_commits: 3, dirty: true },
        },
      ],
    };
    installFetch([], { cockpitBody: cockpitWithGit });
    render(<App />);
    await screen.findByTestId("outlet-dashboard");
    const wrap = await screen.findByTestId("task-row-wrap-web/fix-login");
    const row = await screen.findByRole("button", { name: /Fix login/ });
    swipeRowLeft(row);
    fireEvent.click(within(wrap).getByRole("button", { name: "Drop" }));
    const panel = await screen.findByTestId("result-panel-confirm");
    expect(panel).toHaveTextContent(
      "Drop web/fix-login? 3 unpushed commits will be deleted; uncommitted changes will be deleted.",
    );
  });
  it("#1831 warns when Drop confirms unpushed commits on task details", async () => {
    installFetch([], {
      taskBody: {
        ...taskDetail,
        git: { unpushed_commits: 1, dirty: false },
      },
    });
    render(<App />);
    setHash(FIX_LOGIN);
    fireEvent.click(await screen.findByText("Drop"));
    const panel = await screen.findByTestId("result-panel-confirm");
    expect(panel).toHaveTextContent("Drop web/fix-login? 1 unpushed commit will be deleted.");
  });
  it("cancels shell confirm after navigating away from the task", async () => {
    const completeSpy = vi.spyOn(telemetry, "endTapToOperationComplete");
    installFetch();
    render(<App />);
    await openDrop();
    setHash("#/");
    expect(await screen.findByTestId("outlet-dashboard")).toBeInTheDocument();
    await waitFor(() => expect(screen.queryByTestId("result-panel-confirm")).not.toBeInTheDocument());
    expect(completeSpy).toHaveBeenCalledWith(expect.any(String), expect.objectContaining({ ok: false, op: "drop", error_kind: "undo" }));
  });
  it("cancels Drop confirmation when navigating to Settings", async () => {
    const ops: Ops = [];
    installFetch(ops);
    render(<App />);
    await openDrop();
    setHash("#/settings");
    expect(await screen.findByTestId("outlet-settings")).toBeInTheDocument();
    await waitFor(() => expect(screen.queryByTestId("result-panel-confirm")).not.toBeInTheDocument());
    expect(hasAction(ops, "drop")).toBe(false);
  });
  it.each([
    ["keeps the switched-to task after Drop finishes for the previous task", async () => undefined],
    ["stays on the other task after Drop via dashboard intermediate", async () => {
      setHash("#/");
      await screen.findByTestId("outlet-dashboard");
    }],
  ] as const)("%s", async (_title, midNav) => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const ops: Ops = [];
    installFetch(ops);
    render(<App />);
    await openDrop();
    await confirmDropping();
    await midNav();
    setHash("#/t/web%2Fother");
    await screen.findByText("Other task");
    await act(async () => { await vi.advanceTimersByTimeAsync(DROP_UNDO_MS); });
    await waitFor(() => expect(hasAction(ops, "drop")).toBe(true));
    expect(window.location.hash).toBe("#/t/web%2Fother");
    expect(screen.getByText("Other task")).toBeInTheDocument();
    expect(screen.queryByTestId("outlet-dashboard")).not.toBeInTheDocument();
  });
  it("cancels shell confirm before it can target another task", async () => {
    const ops: Ops = [];
    installFetch(ops);
    render(<App />);
    await openDrop();
    setHash("#/");
    expect(await screen.findByTestId("outlet-dashboard")).toBeInTheDocument();
    setHash("#/t/web%2Fother");
    expect(await screen.findByText("Other task")).toBeInTheDocument();
    await waitFor(() => expect(screen.queryByTestId("result-panel-confirm")).not.toBeInTheDocument());
    expect(hasAction(ops, "drop")).toBe(false);
    expect(window.location.hash).toBe("#/t/web%2Fother");
    expect(screen.getByText("Other task")).toBeInTheDocument();
  });
  it("leaves the dropped task detail for the dashboard when Drop finishes in place", async () => {
    await beginDropping();
    await act(async () => { await vi.advanceTimersByTimeAsync(DROP_UNDO_MS); });
    await waitFor(() => expect(window.location.hash).toBe("#/"));
    expect(await screen.findByTestId("outlet-dashboard")).toBeInTheDocument();
  });
  it("does not POST Review while Drop confirm is open, and cancels the confirm", async () => {
    const ops: Ops = [];
    installFetch(ops, {
      taskBody: { ...taskDetail, actions: [{ action: "review", label: "Review", destructive: false, confirmation_required: false }, ...taskDetail.actions] },
      reviewActions: true,
    });
    render(<App />);
    setHash(FIX_LOGIN);
    fireEvent.click(await screen.findByRole("button", { name: /^Drop$/ }));
    expect(await screen.findByTestId("result-panel-confirm")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /^Review$/ }));
    await waitFor(() => expect(screen.queryByTestId("result-panel-confirm")).not.toBeInTheDocument());
    await act(async () => { await new Promise((r) => setTimeout(r, 80)); });
    expect(ops.filter((op) => (op as { action?: string }).action === "review")).toHaveLength(0);
    expect(ops.filter((op) => (op as { action?: string }).action === "drop")).toHaveLength(0);
  });
  it("Dismiss on the Dropping banner posts exactly one drop, with or without a route change", async () => {
    const ops: Array<{ action?: string }> = [];
    await beginDropping(ops);
    setHash("#/");
    expect(await screen.findByTestId("outlet-dashboard")).toBeInTheDocument();
    fireEvent.click(within(screen.getByTestId("result-panel")).getByText("Dismiss"));
    await act(async () => { await vi.advanceTimersByTimeAsync(DROP_UNDO_MS * 3); });
    await waitFor(() => expect(ops.filter((op) => op.action === "drop")).toHaveLength(1));
    expect(screen.queryByTestId("result-panel")).not.toBeInTheDocument();
  });
  it("commits the pending Drop once when the page is hidden during the undo window", async () => {
    const ops: Array<{ action?: string }> = [];
    await beginDropping(ops);
    Object.defineProperty(document, "visibilityState", { configurable: true, value: "hidden" });
    await act(async () => { document.dispatchEvent(new Event("visibilitychange")); await vi.advanceTimersByTimeAsync(DROP_UNDO_MS * 3); });
    Object.defineProperty(document, "visibilityState", { configurable: true, value: "visible" });
    await waitFor(() => expect(ops.filter((op) => op.action === "drop")).toHaveLength(1));
  });
  it("keeps a failed Drop error visible when the undo timer also dismisses the undo banner", async () => {
    await beginDropping([], { operationsReject: true });
    await act(async () => { await vi.advanceTimersByTimeAsync(DROP_UNDO_MS); });
    expect(screen.getByTestId("result-panel")).toHaveTextContent("Action failed — network error");
  });
  it("cancels Drop confirm when a cockpit refresh removes its task", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let cockpitBody: unknown = cockpit;
    vi.stubGlobal("fetch", vi.fn((input: RequestInfo | URL) => {
      const path = String(input);
      if (path === "/api/cockpit") return Promise.resolve(jsonResponse(cockpitBody));
      if (path === "/api/version") return Promise.resolve(jsonResponse({ version: "test" }));
      if (path.startsWith("/api/tasks/")) return Promise.resolve(jsonResponse(taskDetail));
      if (path === "/api/operations") return Promise.resolve(jsonResponse({ ok: true }));
      return Promise.reject(new Error(`unexpected fetch: ${path}`));
    }));
    render(<App />);
    setHash(FIX_LOGIN);
    await act(async () => { await vi.advanceTimersByTimeAsync(REFRESH_INTERVAL_TERMINAL_MS - CONFIRM_TIMEOUT_MS / 2); });
    fireEvent.click(await screen.findByText("Drop"));
    expect(await screen.findByTestId("result-panel-confirm")).toBeInTheDocument();
    cockpitBody = { ...cockpit, cards: [] };
    await act(async () => { await vi.advanceTimersByTimeAsync(CONFIRM_TIMEOUT_MS / 2 + 500); });
    expect(screen.queryByTestId("result-panel-confirm")).not.toBeInTheDocument();
  });
  describe("on session chat (#947)", () => {
    beforeEach(() => installShell(true));
    async function openSessionDrop(ops: Ops = []) {
      installFetch(ops, { session: true });
      render(<App />);
      setHash("#/session/web/fix-login");
      expect(await screen.findByTestId("session-chat")).toBeInTheDocument();
      fireEvent.click(screen.getByTestId("session-details"));
      fireEvent.click(await screen.findByRole("button", { name: /^Drop$/ }));
      expect(await screen.findByTestId("result-panel-confirm")).toBeInTheDocument();
    }
    it("shows Confirm from session details, posts Drop, and dismisses to dashboard", async () => {
      vi.useFakeTimers({ shouldAdvanceTime: true });
      const ops: Ops = [];
      installFetch(ops, { session: true });
      render(<App />);
      setHash("#/session/web/fix-login");
      expect(await screen.findByTestId("session-chat")).toBeInTheDocument();
      fireEvent.click(screen.getByTestId("session-details"));
      expect(await screen.findByTestId("task-details-sheet")).toBeInTheDocument();
      fireEvent.click(await screen.findByRole("button", { name: /^Drop$/ }));
      expect(await screen.findByTestId("result-panel-confirm")).toBeInTheDocument();
      await waitFor(() => expect(screen.queryByTestId("task-details-sheet")).not.toBeInTheDocument());
      fireEvent.click(screen.getByText("Confirm"));
      expect(await screen.findByTestId("result-panel")).toHaveTextContent(/Dropping/);
      await act(async () => { await vi.advanceTimersByTimeAsync(DROP_UNDO_MS); });
      await waitFor(() => { expect(hasAction(ops, "drop")).toBe(true); expect(window.location.hash).toBe("#/"); });
      expect(await screen.findByTestId("outlet-dashboard")).toBeInTheDocument();
    });
    it("keeps Drop confirm while staying on the same session handle", async () => {
      await openSessionDrop();
      setHash("#/session/web/fix-login");
      expect(await screen.findByTestId("session-chat")).toBeInTheDocument();
      expect(screen.getByTestId("result-panel-confirm")).toBeInTheDocument();
    });
    it("cancels Drop confirm when navigating away from the session", async () => {
      const ops: Ops = [];
      await openSessionDrop(ops);
      setHash("#/");
      expect(await screen.findByTestId("outlet-dashboard")).toBeInTheDocument();
      await waitFor(() => expect(screen.queryByTestId("result-panel-confirm")).not.toBeInTheDocument());
      expect(hasAction(ops, "drop")).toBe(false);
    });
    it("restarts the agent over the session socket after one confirm, posting no operation", async () => {
      const ops: Ops = [];
      installFetch(ops, { session: true });
      render(<App />);
      setHash("#/session/web/fix-login");
      expect(await screen.findByTestId("session-chat")).toBeInTheDocument();
      fireEvent.click(await screen.findByTestId("session-details"));
      fireEvent.click(await screen.findByTestId("session-restart-agent"));
      expect(screen.getByTestId("session-restart-agent")).toHaveTextContent("Confirm restart agent");
      fireEvent.click(screen.getByTestId("session-restart-agent"));
      await waitFor(() => expect(screen.queryByTestId("task-details-sheet")).not.toBeInTheDocument());
      expect(hasAction(ops, "restart-agent")).toBe(false);
    });
  });
});