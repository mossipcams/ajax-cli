import { describe, it, expect, beforeEach, afterEach, vi } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import App from "./App";
import cockpit from "@/fixtures/cockpit.json";
import taskDetail from "@/fixtures/task-detail.json";

globalThis.WebSocket = class { readyState = 1; close() {} addEventListener() {} send() {} } as unknown as typeof WebSocket;
const jsonResponse = (body: unknown, status = 200) => ({
  ok: status >= 200 && status < 300, status, text: () => Promise.resolve(JSON.stringify(body)),
});
const setHash = (hash: string) => { window.location.hash = hash; window.dispatchEvent(new HashChangeEvent("hashchange")); };

function installSheetFetch(opts: { createTask?: boolean; operations?: boolean; health?: boolean } = {}) {
  const handle = "web/chat-route";
  const updatedCockpit = opts.createTask ? {
    ...cockpit,
    cards: [...cockpit.cards, { ...cockpit.cards[0], id: handle, qualified_handle: handle, title: "Chat route", session_capable: true }],
  } : cockpit;
  vi.stubGlobal("fetch", vi.fn((input: RequestInfo | URL) => {
    const path = String(input);
    if (path === "/api/cockpit") return Promise.resolve(jsonResponse(cockpit));
    if (path === "/api/version") return Promise.resolve(jsonResponse({ version: "test" }));
    if (path === "/api/tasks") return Promise.resolve(jsonResponse({ ok: true, cockpit: opts.createTask ? updatedCockpit : cockpit }));
    if (path.startsWith("/api/session/models")) return Promise.resolve(jsonResponse({ models: [], default: "" }));
    if (path.startsWith("/api/tasks/")) {
      return Promise.resolve(jsonResponse(opts.createTask ? { ...taskDetail, qualified_handle: handle, session_capable: true } : taskDetail));
    }
    if (opts.operations && path === "/api/operations") return Promise.resolve(jsonResponse({ ok: true }));
    if (opts.health && path === "/api/health") return Promise.resolve(jsonResponse({ status: "ok" }));
    return Promise.reject(new Error(`unexpected fetch: ${path}`));
  }));
}

async function submitNewTask(title: string) {
  fireEvent.input(screen.getByLabelText("Title"), { target: { value: title } });
  fireEvent.submit(screen.getByRole("form", { name: "New task" }));
  await screen.findByTestId("new-task-model-page");
  fireEvent.submit(screen.getByRole("form", { name: "New task" }));
}

describe("App new-task sheet route coupling", () => {
  beforeEach(() => {
    window.location.hash = "";
    document.title = "";
    Object.defineProperty(document, "hidden", { configurable: true, value: false });
    Object.defineProperty(document, "visibilityState", { configurable: true, value: "visible" });
    vi.stubGlobal("WebSocket", class { readyState = 1; close() {} addEventListener() {} send() {} });
    vi.stubGlobal("ResizeObserver", class { observe = vi.fn(); disconnect = vi.fn(); });
  });
  afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); });

  it("opens the new-task sheet from New even with orchestration chat enabled", async () => {
    localStorage.setItem("ajax.web.session.orchestrationChat", "true");
    installSheetFetch();
    render(<App />);
    await screen.findByText("Fix login");
    fireEvent.click(screen.getByRole("button", { name: "New" }));
    expect(screen.getByTestId("new-task-sheet")).toBeInTheDocument();
    expect(window.location.hash).not.toContain("#/session");
    localStorage.removeItem("ajax.web.session.orchestrationChat");
  });

  it("opens a newly created session-capable task in orchestration chat", async () => {
    localStorage.setItem("ajax.web.session.orchestrationChat", "true");
    installSheetFetch({ createTask: true });
    render(<App />);
    await screen.findByText("Fix login");
    fireEvent.click(screen.getByRole("button", { name: "New" }));
    await submitNewTask("Chat route");
    await waitFor(() => expect(window.location.hash).toBe("#/session/web%2Fchat-route"));
    localStorage.removeItem("ajax.web.session.orchestrationChat");
  });

  it("does not show the new-task sheet after starting a task and navigating back to the dashboard", async () => {
    installSheetFetch({ operations: true });
    render(<App />);
    await screen.findByText("Fix login");
    fireEvent.click(screen.getByRole("button", { name: "New" }));
    await submitNewTask("Swipe back test");
    await screen.findByTestId("outlet-task");
    expect(screen.queryByTestId("new-task-sheet")).not.toBeInTheDocument();
    setHash("#/");
    await screen.findByTestId("outlet-dashboard");
    expect(screen.queryByTestId("new-task-sheet")).not.toBeInTheDocument();
  });

  it("closes the new-task sheet when opening a task route while the sheet is still open", async () => {
    installSheetFetch({ operations: true });
    render(<App />);
    await screen.findByText("Fix login");
    fireEvent.click(screen.getByRole("button", { name: "New" }));
    expect(screen.getByTestId("new-task-sheet")).toBeInTheDocument();
    setHash("#/t/web%2Ffix-login");
    await screen.findByTestId("outlet-task");
    expect(screen.queryByTestId("new-task-sheet")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "New" }));
    expect(screen.queryByTestId("new-task-sheet")).not.toBeInTheDocument();
    setHash("#/");
    await screen.findByTestId("outlet-dashboard");
    expect(screen.queryByTestId("new-task-sheet")).not.toBeInTheDocument();
  });

  it("closes the new-task sheet when navigating to Settings", async () => {
    installSheetFetch({ operations: true, health: true });
    render(<App />);
    await screen.findByText("Fix login");
    fireEvent.click(screen.getByRole("button", { name: "New" }));
    expect(screen.getByTestId("new-task-sheet")).toBeInTheDocument();
    setHash("#/settings");
    await screen.findByTestId("outlet-settings");
    expect(screen.queryByTestId("new-task-sheet")).not.toBeInTheDocument();
  });
});