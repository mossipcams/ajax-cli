import { describe, it, expect, beforeEach, afterEach, vi } from "vitest";
import { render, screen, fireEvent, waitFor, within } from "@testing-library/react";
import App from "./App";
import appSource from "./App.tsx?raw";
import routingSource from "@/features/task-workspace/taskWorkspaceRouting.ts?raw";
import cockpit from "@/fixtures/cockpit.json";
import taskDetail from "@/fixtures/task-detail.json";
import { writeOrchestrationChatEnabled } from "@/features/settings/public";
import { readTaskTerminalPreferred, TASK_TERMINAL_PREFERENCE_STORAGE_KEY } from "@/features/task-workspace/public";
import { sessionHash, taskHash } from "@/shared/lib/routes";

globalThis.WebSocket = class { readyState = 1; close() {} addEventListener() {} send() {} } as unknown as typeof WebSocket;

function setHash(hash: string) {
  window.location.hash = hash;
  window.dispatchEvent(new HashChangeEvent("hashchange"));
}

function jsonResponse(body: unknown, status = 200) {
  return { ok: status >= 200 && status < 300, status, text: () => Promise.resolve(JSON.stringify(body)) };
}

const sessionCapableCockpit = {
  ...cockpit,
  cards: cockpit.cards.map((card) =>
    card.qualified_handle === "web/fix-login" ? { ...card, session_capable: true } : card,
  ),
};

function installTaskViewFetch() {
  vi.stubGlobal(
    "fetch",
    vi.fn((input: RequestInfo | URL) => {
      const path = String(input);
      if (path === "/api/cockpit") return Promise.resolve(jsonResponse(sessionCapableCockpit));
      if (path === "/api/version") return Promise.resolve(jsonResponse({ version: "test" }));
      if (path.startsWith("/api/session/models")) {
        return Promise.resolve(jsonResponse({ models: [{ id: "auto", label: "Auto" }] }));
      }
      if (path.startsWith("/api/tasks/")) return Promise.resolve(jsonResponse({ ...taskDetail, session_capable: true }));
      return Promise.reject(new Error(`unexpected fetch: ${path}`));
    }),
  );
}

function installShell() {
  window.location.hash = "";
  localStorage.clear();
  writeOrchestrationChatEnabled(true);
  Object.defineProperty(document, "hidden", { configurable: true, value: false });
  Object.defineProperty(document, "visibilityState", { configurable: true, value: "visible" });
  vi.stubGlobal("WebSocket", class { readyState = 1; close() {} addEventListener() {} send() {} });
  vi.stubGlobal("ResizeObserver", class { observe = vi.fn(); disconnect = vi.fn(); });
}

async function seedTerminalPreference() {
  localStorage.setItem(TASK_TERMINAL_PREFERENCE_STORAGE_KEY, JSON.stringify(["web/fix-login"]));
  installTaskViewFetch();
  render(<App />);
  await screen.findByText("Fix login");
}

describe("App task view preference", () => {
  beforeEach(() => installShell());
  afterEach(() => { vi.unstubAllGlobals(); localStorage.clear(); });

  it("opens Ajax terminal from session task details, persists preference, and lands on #/t/", async () => {
    installTaskViewFetch();
    render(<App />);
    await screen.findByText("Fix login");
    setHash("#/session/web/fix-login");
    await screen.findByTestId("session-chat");
    fireEvent.click(screen.getByTestId("session-details"));
    fireEvent.click(screen.getByTestId("session-ajax-terminal"));
    await waitFor(() => expect(window.location.hash).toBe(taskHash("web/fix-login")));
    expect(readTaskTerminalPreferred("web/fix-login")).toBe(true);
    expect(screen.getByTestId("outlet-task")).toBeInTheDocument();
    expect(screen.queryByTestId("session-terminal-sheet")).not.toBeInTheDocument();
  });

  it.each([
    ["dashboard list click", () => fireEvent.click(screen.getByText("Fix login"))],
    ["#/session/<handle>", () => setHash("#/session/web/fix-login")],
  ])("opens terminal from %s when terminal preference is set", async (_label, open) => {
    await seedTerminalPreference();
    open();
    await waitFor(() => expect(window.location.hash).toBe(taskHash("web/fix-login")));
    expect(screen.getByTestId("outlet-task")).toBeInTheDocument();
  });

  async function returnToChatFrom(trigger: string) {
    await seedTerminalPreference();
    setHash(taskHash("web/fix-login"));
    await screen.findByTestId("outlet-task");
    fireEvent.click(screen.getByTestId(trigger));
    fireEvent.click(within(screen.getByTestId("task-details-sheet")).getByRole("button", { name: "Ajax chat" }));
    await waitFor(() => expect(window.location.hash).toBe(sessionHash("web/fix-login")));
    expect(readTaskTerminalPreferred("web/fix-login")).toBe(false);
    expect(screen.getByTestId("session-chat")).toBeInTheDocument();
  }

  it("returns to Ajax chat from the footer Task details affordance and clears terminal preference", async () => {
    await returnToChatFrom("task-meta-details-trigger");
    expect(readTaskTerminalPreferred("web/fix-login")).toBe(false);
  });

  it("returns to Ajax chat from the header Details sheet and clears terminal preference", async () => {
    await returnToChatFrom("task-details");
    expect(screen.queryByTestId("task-details-sheet")).not.toBeInTheDocument();
  });

  it("routes Diff Review back through terminal preference in task workspace routing", () => {
    expect(routingSource).toMatch(/readTaskTerminalPreferred/);
    expect(routingSource).toMatch(
      /orchestrationChat && options\.sessionCapable && !terminalPreferred[\s\S]*?sessionHash\(handle\)/,
    );
    expect(routingSource).toMatch(/taskHash\(handle\)/);
    const diffBlock = appSource.match(/<DiffReview[\s\S]*?\/>/)?.[0] ?? "";
    expect(diffBlock).toMatch(/resolveTaskWorkspaceHash\(handle/);
    expect(diffBlock).toMatch(/detailSessionCapable\(/);
  });
});