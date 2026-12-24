import { describe, it, expect, beforeEach, afterEach, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import App from "./App";
import cockpit from "@/fixtures/cockpit.json";
import taskDetail from "@/fixtures/task-detail.json";
import { writeOrchestrationChatEnabled } from "@/features/settings/public";
import { taskHash } from "@/shared/lib/routes";

globalThis.WebSocket = class { readyState = 1; close() {} addEventListener() {} send() {} } as unknown as typeof WebSocket;
const jsonResponse = (body: unknown, status = 200) => ({
  ok: status >= 200 && status < 300, status, text: () => Promise.resolve(JSON.stringify(body)),
});
const setHash = (hash: string) => {
  window.location.hash = hash;
  window.dispatchEvent(new HashChangeEvent("hashchange"));
};

function installFetch(task?: { session_capable: boolean; agent?: string }) {
  vi.stubGlobal("fetch", vi.fn((input: RequestInfo | URL) => {
    const path = String(input);
    if (path === "/api/cockpit") return Promise.resolve(jsonResponse(cockpit));
    if (path === "/api/version") return Promise.resolve(jsonResponse({ version: "test" }));
    if (path.startsWith("/api/session/models")) return Promise.resolve(jsonResponse({ models: [{ id: "auto", label: "Auto" }] }));
    if (path.startsWith("/api/tasks/")) {
      if (!task) return Promise.reject(new Error(`unexpected task fetch: ${path}`));
      return Promise.resolve(jsonResponse({ ...taskDetail, ...task }));
    }
    return Promise.reject(new Error(`unexpected fetch: ${path}`));
  }));
}

describe("App session routing", () => {
  beforeEach(() => {
    window.location.hash = "";
    localStorage.clear();
    Object.defineProperty(document, "hidden", { configurable: true, value: false });
    Object.defineProperty(document, "visibilityState", { configurable: true, value: "visible" });
    vi.stubGlobal("WebSocket", class { readyState = 1; close() {} addEventListener() {} send() {} });
    vi.stubGlobal("ResizeObserver", class { observe = vi.fn(); disconnect = vi.fn(); });
  });
  afterEach(() => vi.unstubAllGlobals());

  it("redirects #/session/<handle> to the task when orchestration chat is off", async () => {
    writeOrchestrationChatEnabled(false);
    let wsConstructCount = 0;
    vi.stubGlobal("WebSocket", class {
      readyState = 1;
      constructor() { wsConstructCount += 1; }
      close() {}
      addEventListener() {}
      send() {}
    });
    installFetch({ session_capable: true });
    render(<App />);
    await screen.findByText("Fix login");
    setHash("#/session/web/fix-login");
    await waitFor(() => expect(window.location.hash).toBe(taskHash("web/fix-login")));
    expect(screen.queryByTestId("session-chat")).not.toBeInTheDocument();
    expect(wsConstructCount).toBe(0);
  });

  it("redirects #/session to the dashboard when orchestration chat is off", async () => {
    writeOrchestrationChatEnabled(false);
    installFetch();
    render(<App />);
    await screen.findByText("Fix login");
    setHash("#/session");
    await waitFor(() => expect(window.location.hash).toBe("#/"));
    expect(screen.getByTestId("outlet-dashboard")).toBeInTheDocument();
    expect(screen.queryByTestId("session-starter")).not.toBeInTheDocument();
  });

  it("opens the New Task sheet when orchestration chat is enabled (#911)", async () => {
    writeOrchestrationChatEnabled(true);
    installFetch();
    render(<App />);
    await screen.findByText("Fix login");
    setHash("#/session");
    expect(await screen.findByTestId("new-task-sheet")).toBeInTheDocument();
    expect(window.location.hash).toBe("#/session");
    expect(screen.queryByTestId("session-starter")).not.toBeInTheDocument();
  });

  it("sends a non-acp task that cannot hold a session back to the terminal", async () => {
    writeOrchestrationChatEnabled(true);
    installFetch({ session_capable: false, agent: "Other" });
    render(<App />);
    await screen.findByText("Fix login");
    setHash("#/session/web/fix-login");
    await waitFor(() => expect(window.location.hash).toBe(taskHash("web/fix-login")));
  });

  it("keeps acp-capable session URLs on chat when not yet provisioned (#1092)", async () => {
    writeOrchestrationChatEnabled(true);
    installFetch({ session_capable: false, agent: "Codex" });
    render(<App />);
    await screen.findByText("Fix login");
    setHash("#/session/web/fix-login");
    expect(await screen.findByTestId("session-chat")).toBeInTheDocument();
    expect(window.location.hash).toBe("#/session/web/fix-login");
  });

  it("renders ChatSurface on #/session/<handle> when orchestration chat is enabled", async () => {
    writeOrchestrationChatEnabled(true);
    installFetch({ session_capable: true });
    render(<App />);
    await screen.findByText("Fix login");
    setHash("#/session/web/fix-login");
    expect(await screen.findByTestId("session-chat")).toBeInTheDocument();
    expect(await screen.findByTestId("session-head")).toBeInTheDocument();
    expect(screen.getByTestId("mobile-chrome-header")).toBeInTheDocument();
    expect(window.location.hash).toBe("#/session/web/fix-login");
    expect(screen.queryByTestId("outlet-task")).not.toBeInTheDocument();
  });

  it("shows the sign-in prompt in chat when the cockpit fetch reports an expired sign-in", async () => {
    writeOrchestrationChatEnabled(true);
    let cockpitCalls = 0;
    vi.stubGlobal(
      "fetch",
      vi.fn((input: RequestInfo | URL) => {
        const path = String(input);
        if (path === "/api/cockpit") {
          cockpitCalls += 1;
          return cockpitCalls === 1
            ? Promise.resolve(jsonResponse(cockpit))
            : Promise.resolve({ type: "opaqueredirect", status: 0, ok: false } as Response);
        }
        if (path === "/api/version") return Promise.resolve(jsonResponse({ version: "test" }));
        if (path.startsWith("/api/session/models")) return Promise.resolve(jsonResponse({ models: [{ id: "auto", label: "Auto" }] }));
        if (path.startsWith("/api/tasks/")) return Promise.resolve(jsonResponse({ ...taskDetail, session_capable: true }));
        return Promise.reject(new Error(`unexpected fetch: ${path}`));
      }),
    );
    render(<App />);
    await screen.findByText("Fix login");
    setHash("#/session/web/fix-login");
    expect(await screen.findByTestId("session-chat")).toBeInTheDocument();
    window.dispatchEvent(new Event("focus"));
    await waitFor(
      () =>
        expect(screen.getByTestId("connection-status")).toHaveAttribute("data-state", "sign-in expired"),
      { timeout: 5000 },
    );
    expect(screen.getByRole("button", { name: "Sign-in expired. Tap to sign in." })).toBeInTheDocument();
  });

  it("shows no connection-status in chat when connected", async () => {
    writeOrchestrationChatEnabled(true);
    installFetch({ session_capable: true });
    render(<App />);
    await screen.findByText("Fix login");
    setHash("#/session/web/fix-login");
    expect(await screen.findByTestId("session-chat")).toBeInTheDocument();
    expect(screen.queryByTestId("connection-status")).not.toBeInTheDocument();
  });
});